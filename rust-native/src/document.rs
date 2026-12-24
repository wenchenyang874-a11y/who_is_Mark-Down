use std::{
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use windows::{
    Win32::Storage::FileSystem::{MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW},
    core::PCWSTR,
};

use crate::wide;

static TEMP_ID: AtomicU64 = AtomicU64::new(0);
const BOM: &[u8] = b"\xef\xbb\xbf";

#[derive(Clone)]
pub struct FileVersion {
    pub path: PathBuf,
    bytes: Arc<[u8]>,
    pub bom: bool,
}

impl FileVersion {
    // Suppress repeat prompts for the same bytes only. The fingerprint is
    // never logged and never authorizes a write (save compares actual bytes).
    pub fn changed_on_disk(&self) -> Option<u64> {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let bytes = read_existing(&self.path).ok()?;
        if bytes.as_deref() == Some(self.bytes.as_ref()) {
            return None;
        }
        let mut h = DefaultHasher::new();
        bytes.hash(&mut h);
        Some(h.finish())
    }
}

pub struct Loaded {
    pub text: String,
    pub version: FileVersion,
}

#[derive(Debug)]
pub struct Failure {
    pub phase: &'static str,
    pub error: io::Error,
    pub cleanup_error: Option<i32>,
}

impl Failure {
    pub fn at(phase: &'static str, error: io::Error) -> Self {
        Self {
            phase,
            error,
            cleanup_error: None,
        }
    }

    pub fn conflict(&self) -> bool {
        self.phase == "conflict"
    }
}

pub fn load(path: &Path) -> Result<Loaded, Failure> {
    let path = path
        .canonicalize()
        .map_err(|error| Failure::at("resolve", error))?;
    let bytes: Arc<[u8]> = fs::read(&path)
        .map_err(|error| Failure::at("read", error))?
        .into();
    let bom = bytes.starts_with(BOM);
    let text = std::str::from_utf8(bytes.strip_prefix(BOM).unwrap_or(&bytes))
        .map_err(|error| Failure::at("utf8", io::Error::new(io::ErrorKind::InvalidData, error)))?;
    if text.contains('\0') {
        return Err(Failure::at(
            "nul",
            io::Error::new(io::ErrorKind::InvalidData, "NUL in Markdown file"),
        ));
    }
    Ok(Loaded {
        text: text.to_owned(),
        version: FileVersion { path, bytes, bom },
    })
}

pub fn save(
    chosen: &Path,
    text: String,
    saved: Option<&FileVersion>,
    allow_overwrite: bool,
    mark: impl Fn(&'static str),
) -> Result<FileVersion, Failure> {
    let parent = chosen
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = chosen
        .file_name()
        .ok_or_else(|| Failure::at("resolve", io::ErrorKind::InvalidInput.into()))?;
    let target = parent
        .canonicalize()
        .map_err(|error| Failure::at("resolve", error))?
        .join(name);
    let target = match target.canonicalize() {
        Ok(path) => path,
        Err(error) if error.kind() == io::ErrorKind::NotFound => target,
        Err(error) => return Err(Failure::at("resolve", error)),
    };
    let current = read_existing(&target)?;
    let original = saved.filter(|version| version.path == target);
    if let Some(original) = original {
        if current.as_deref() != Some(original.bytes.as_ref()) {
            return Err(conflict());
        }
    } else if current.is_some() && !allow_overwrite {
        return Err(conflict());
    }
    let bom = saved.is_some_and(|version| version.bom);
    let bytes: Arc<[u8]> = if bom {
        [BOM, text.as_bytes()].concat().into()
    } else {
        text.into_bytes().into()
    };
    replace(&target, &bytes, current.as_deref(), mark)?;
    Ok(FileVersion {
        path: target,
        bytes,
        bom,
    })
}

pub(crate) fn read_existing(path: &Path) -> Result<Option<Vec<u8>>, Failure> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Failure::at("read_existing", error)),
    }
}

fn conflict() -> Failure {
    Failure::at(
        "conflict",
        io::Error::new(
            io::ErrorKind::AlreadyExists,
            "The file changed outside the editor",
        ),
    )
}

fn destination_matches(path: &Path, expected: Option<&[u8]>) -> io::Result<bool> {
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(expected.is_none()),
        Err(error) => return Err(error),
    };
    let Some(expected) = expected else {
        return Ok(false);
    };
    let mut buffer = [0; 32 * 1024];
    for chunk in expected.chunks(buffer.len()) {
        let actual = &mut buffer[..chunk.len()];
        match file.read_exact(actual) {
            Ok(()) if actual == chunk => continue,
            Ok(()) => return Ok(false),
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(false),
            Err(error) => return Err(error),
        }
    }
    Ok(file.read(&mut buffer[..1])? == 0)
}

/// Prepare and sync a fresh sibling before touching the destination. Check its
/// contents again at the last possible point. Windows's path replacement is
/// atomic, but this check cannot act as a cross-process compare-and-swap.
pub(crate) fn replace(
    target: &Path,
    bytes: &[u8],
    expected: Option<&[u8]>,
    mark: impl Fn(&'static str),
) -> Result<(), Failure> {
    let parent = target
        .parent()
        .ok_or_else(|| Failure::at("resolve", io::ErrorKind::InvalidInput.into()))?;
    mark("temporary_open");
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temporary = parent.join(format!(
        ".wimd-native-{}-{stamp}-{}.tmp",
        std::process::id(),
        TEMP_ID.fetch_add(1, Ordering::Relaxed)
    ));
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(|error| Failure::at("temporary_open", error))?;
    let written = (|| {
        mark("write");
        output
            .write_all(bytes)
            .map_err(|error| Failure::at("write", error))?;
        mark("flush");
        output
            .flush()
            .map_err(|error| Failure::at("flush", error))?;
        mark("sync");
        output
            .sync_all()
            .map_err(|error| Failure::at("sync", error))
    })();
    mark("close");
    drop(output);
    let committed = written.and_then(|()| {
        let mut flags = MOVEFILE_WRITE_THROUGH;
        if expected.is_some() {
            flags |= MOVEFILE_REPLACE_EXISTING;
        }
        let from = wide(temporary.as_os_str());
        let to = wide(target.as_os_str());
        // Short-lived readers may deny delete sharing. Never retry a stale
        // replacement after another writer has changed the destination.
        for delay in [0, 20, 60, 120] {
            if delay != 0 {
                mark("replace_retry");
                std::thread::sleep(std::time::Duration::from_millis(delay));
            }
            mark("recheck");
            if !destination_matches(target, expected)
                .map_err(|error| Failure::at("recheck", error))?
            {
                return Err(conflict());
            }
            mark("replace");
            match unsafe { MoveFileExW(PCWSTR(from.as_ptr()), PCWSTR(to.as_ptr()), flags) } {
                Ok(()) => return Ok(()),
                Err(error) => {
                    let code = error.code().0 & 0xffff;
                    if delay == 120
                        || expected.is_none()
                        || !matches!(code, 5 | 32 | 33)
                        || target.metadata().is_ok_and(|m| m.permissions().readonly())
                    {
                        return Err(Failure::at("replace", io::Error::from_raw_os_error(code)));
                    }
                    mark(if code == 5 {
                        "replace_access_denied"
                    } else {
                        "replace_locked"
                    });
                }
            }
        }
        unreachable!()
    });
    committed.map_err(|mut failure| {
        mark("cleanup");
        if let Err(error) = fs::remove_file(&temporary)
            && error.kind() != io::ErrorKind::NotFound
        {
            failure.cleanup_error = error.raw_os_error();
        }
        failure
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "wimd-native-document-{}-{}",
                std::process::id(),
                TEMP_ID.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&root).unwrap();
            Self(root)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn save_preserves_bom_and_existing_crlf() {
        let fixture = Fixture::new();
        let path = fixture.0.join("中文.md");
        fs::write(&path, [BOM, "# 标题\r\n正文\r\n".as_bytes()].concat()).unwrap();
        let loaded = load(&path).unwrap();
        assert!(loaded.version.bom);
        assert!(loaded.text.ends_with("\r\n"));
        save(
            &path,
            loaded.text + "更新\r\n",
            Some(&loaded.version),
            false,
            |_| {},
        )
        .unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            [BOM, "# 标题\r\n正文\r\n更新\r\n".as_bytes()].concat()
        );
    }

    #[test]
    fn read_only_destination_is_not_retried() {
        let fixture = Fixture::new();
        let path = fixture.0.join("protected.md");
        fs::write(&path, "original").unwrap();
        let permissions = path.metadata().unwrap().permissions();
        let mut locked = permissions.clone();
        locked.set_readonly(true);
        fs::set_permissions(&path, locked).unwrap();
        let retry = std::cell::Cell::new(false);
        let result = replace(&path, b"edit", Some(b"original"), |phase| {
            if phase == "replace_retry" {
                retry.set(true);
            }
        });
        fs::set_permissions(&path, permissions).unwrap();
        assert!(result.is_err() && !retry.get());
        assert_eq!(fs::read(&path).unwrap(), b"original");
    }

    #[test]
    fn retry_rechecks_external_edits_after_a_transient_lock() {
        use std::cell::RefCell;
        let fixture = Fixture::new();
        let path = fixture.0.join("retry.md");
        for changed in [false, true] {
            fs::write(&path, "old").unwrap();
            let lock = RefCell::new(Some(
                OpenOptions::new()
                    .read(true)
                    .share_mode(1)
                    .open(&path)
                    .unwrap(),
            ));
            let result = replace(&path, b"new", Some(b"old"), |phase| {
                if phase == "replace_retry" {
                    drop(lock.take());
                    if changed {
                        fs::write(&path, "other").unwrap();
                    }
                }
            });
            assert!(lock.borrow().is_none());
            if changed {
                assert!(result.unwrap_err().conflict());
            } else {
                result.unwrap();
            }
            assert_eq!(
                fs::read_to_string(&path).unwrap(),
                if changed { "other" } else { "new" }
            );
        }
    }

    #[test]
    fn external_update_and_locked_destination_keep_their_bytes() {
        let fixture = Fixture::new();
        let path = fixture.0.join("locked.md");
        fs::write(&path, "original").unwrap();
        let first = load(&path).unwrap();
        fs::write(&path, "external change").unwrap();
        assert!(
            save(
                &path,
                "editor".to_owned(),
                Some(&first.version),
                false,
                |_| {}
            )
            .err()
            .unwrap()
            .conflict()
        );
        let read_only_share = OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&path)
            .unwrap();
        let version = load(&path).unwrap().version;
        let result = save(&path, "editor".to_owned(), Some(&version), false, |_| {});
        assert_eq!(result.err().unwrap().phase, "replace");
        drop(read_only_share);
        assert_eq!(fs::read_to_string(&path).unwrap(), "external change");
        assert_eq!(fs::read_dir(&fixture.0).unwrap().count(), 1);
    }
}
