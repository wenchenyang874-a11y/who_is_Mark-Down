use std::{
    fs, io,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
};

use crate::{
    document::{self, Failure},
    settings,
};

const RECENT_LIMIT: usize = 40;
pub const WORKSPACE_LIMIT: usize = 1500;

pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub directory: bool,
}

pub struct Listing {
    pub directory: PathBuf,
    pub entries: Vec<Entry>,
    pub limited: bool,
}

/// Enumerate only the expanded directory. Ignore reparse entries and verify a
/// previously listed node is still inside this workspace when it is expanded.
pub fn list(root: &Path, directory: &Path) -> Result<Listing, Failure> {
    let root = root
        .canonicalize()
        .map_err(|error| Failure::at("workspace_root", error))?;
    if !root.is_dir() {
        return Err(Failure::at(
            "workspace_root",
            io::ErrorKind::NotADirectory.into(),
        ));
    }
    let selected = directory
        .canonicalize()
        .map_err(|error| Failure::at("workspace_path", error))?;
    if !selected.starts_with(&root) {
        return Err(Failure::at(
            "workspace_boundary",
            io::ErrorKind::PermissionDenied.into(),
        ));
    }
    let contents = fs::read_dir(&selected).map_err(|error| Failure::at("workspace_list", error))?;
    let mut entries = Vec::new();
    let mut limited = false;
    for result in contents {
        let Ok(item) = result else { continue };
        let Ok(metadata) = item.metadata() else {
            continue;
        };
        if metadata.file_attributes() & 0x400 != 0 {
            continue;
        }
        let path = item.path();
        let directory = metadata.is_dir();
        if !directory && !is_markdown(&path) {
            continue;
        }
        if entries.len() == WORKSPACE_LIMIT {
            limited = true;
            break;
        }
        entries.push(Entry {
            name: item.file_name().to_string_lossy().into_owned(),
            path,
            directory,
        });
    }
    entries.sort_by_cached_key(|entry| {
        (
            !entry.directory,
            entry.name.to_lowercase(),
            entry.name.clone(),
        )
    });
    Ok(Listing {
        directory: selected,
        entries,
        limited,
    })
}

pub fn inside(root: &Path, target: &Path) -> Result<PathBuf, Failure> {
    let candidate = target
        .canonicalize()
        .map_err(|error| Failure::at("workspace_open", error))?;
    if !candidate.starts_with(root) || !is_markdown(&candidate) {
        return Err(Failure::at(
            "workspace_boundary",
            io::ErrorKind::PermissionDenied.into(),
        ));
    }
    Ok(candidate)
}

fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|value| value.to_str())
        .is_some_and(|extension| {
            ["md", "markdown", "mdown", "mkd"]
                .iter()
                .any(|valid| extension.eq_ignore_ascii_case(valid))
        })
}

// Legacy paths use DOS/UNC spelling. canonicalize() returns verbatim paths.
// Compare components without probing the disk, rewriting the stored path, or
// folding case-sensitive names in directories that support them.
pub fn same_recent(a: &Path, b: &Path) -> bool {
    use std::path::{Component::Prefix, Prefix::*};
    if a == b {
        return true;
    }
    let (mut left, mut right) = (a.components(), b.components());
    let (Some(Prefix(x)), Some(Prefix(y))) = (left.next(), right.next()) else {
        return false;
    };
    let root = match (x.kind(), y.kind()) {
        (Disk(a), VerbatimDisk(b)) | (VerbatimDisk(a), Disk(b)) => a == b,
        (UNC(a, b), VerbatimUNC(c, d)) | (VerbatimUNC(a, b), UNC(c, d)) => a == c && b == d,
        _ => false,
    };
    root && left.eq(right)
}

fn decode(bytes: &[u8]) -> Vec<PathBuf> {
    let mut seen = Vec::<PathBuf>::new();
    for path in serde_json::from_slice::<Vec<String>>(bytes)
        .unwrap_or_default()
        .into_iter()
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
    {
        if !seen.iter().any(|p| same_recent(p, &path)) {
            seen.push(path);
            if seen.len() == RECENT_LIMIT {
                break;
            }
        }
    }
    seen
}

pub fn recent(root: &Path, opened: Option<PathBuf>, remove: bool) -> Result<Vec<PathBuf>, Failure> {
    let root = settings::guard(root).map_err(|error| Failure::at("recent_root", error))?;
    let file = root.join("recent.json");
    let _lock = opened
        .as_ref()
        .map(|_| settings::lock_entry(&root.join("recent.lock")))
        .transpose()?;
    settings::safe_entry(&file).map_err(|error| Failure::at("recent_file", error))?;
    let before = document::read_existing(&file)?;
    let mut files = before.as_deref().map(decode).unwrap_or_default();
    if let Some(path) = opened {
        files.retain(|existing| !same_recent(existing, &path));
        if !remove {
            files.insert(0, path);
        }
        files.truncate(RECENT_LIMIT);
        let data: Vec<_> = files.iter().map(|entry| entry.to_string_lossy()).collect();
        let encoded = serde_json::to_vec(&data).expect("strings serialize as JSON");
        document::replace(&file, &encoded, before.as_deref(), |_| {})?;
    }
    Ok(files)
}

fn valid_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_uppercase();
    !name.is_empty()
        && !name.ends_with([' ', '.'])
        && !name
            .chars()
            .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
        && !matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
        && !["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(prefix)
                .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))
        })
}
pub fn relative_folder(value: &str) -> Option<String> {
    let path = value.replace('\\', "/");
    let path = path.strip_prefix("./").unwrap_or(&path);
    path.split('/').all(valid_name).then(|| path.to_owned())
}
pub enum Change {
    File(String),
    Directory(String),
    Rename(String),
    Delete,
}

// Never accept a path from the name dialog. Recheck every component of a
// previously enumerated path: a directory may now be a junction.
pub fn change(
    root: &Path,
    path: &Path,
    dir: bool,
    action: Change,
    active: Option<&Path>,
) -> io::Result<()> {
    let deny = || io::Error::from(io::ErrorKind::PermissionDenied);
    if root.canonicalize()? != root {
        return Err(deny());
    }
    let mut cursor = root.to_owned();
    for part in path.strip_prefix(root).map_err(|_| deny())?.components() {
        if !matches!(part, std::path::Component::Normal(_)) {
            return Err(deny());
        }
        cursor.push(part);
        if cursor.symlink_metadata()?.file_attributes() & 0x400 != 0 {
            return Err(deny());
        }
    }
    if path.canonicalize()? != path || path.metadata()?.is_dir() != dir {
        return Err(deny());
    }
    let child = |name: String| {
        if valid_name(&name) {
            Ok(path.join(name))
        } else {
            Err(io::Error::from(io::ErrorKind::InvalidInput))
        }
    };
    match action {
        Change::File(mut name) if dir => {
            if name.is_empty() {
                return Err(deny());
            }
            if !is_markdown(Path::new(&name)) {
                name.push_str(".md");
            }
            fs::File::create_new(child(name)?)?;
            Ok(())
        }
        Change::Directory(name) if dir => fs::create_dir(child(name)?),
        _ if root == path || active.is_some_and(|a| a.starts_with(path)) => Err(deny()),
        Change::Rename(name) if valid_name(&name) && (dir || is_markdown(Path::new(&name))) => {
            use windows::{Win32::Storage::FileSystem::MoveFileW, core::PCWSTR};
            // MoveFileW fails on collision, unlike std::fs::rename on Windows.
            unsafe {
                MoveFileW(
                    PCWSTR(crate::wide(path.as_os_str()).as_ptr()),
                    PCWSTR(crate::wide(path.with_file_name(name).as_os_str()).as_ptr()),
                )
            }
            .map_err(|_| io::Error::last_os_error())
        }
        Change::Delete if dir => fs::remove_dir_all(path),
        Change::Delete => fs::remove_file(path),
        _ => Err(deny()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn workspace_boundaries_collisions_and_removal() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        for bad in [
            "../x",
            r"C:\files",
            "a:stream",
            "aux.txt",
            "NUL",
            r"\\server\folder",
            "folder/..",
            "a//b",
            "a.",
        ] {
            assert!(relative_folder(bad).is_none(), "{bad}");
        }
        assert!(change(&root, &root, true, Change::Delete, None).is_err());
        assert!(
            change(
                &root,
                &root,
                true,
                Change::Directory("../other".into()),
                None
            )
            .is_err()
        );
        change(&root, &root, true, Change::Directory("子目录".into()), None).unwrap();
        let dir = root.join("子目录");
        change(&root, &dir, true, Change::File("文档".into()), None).unwrap();
        let doc = dir.join("文档.md");
        fs::write(&doc, b"keep").unwrap();
        let b = dir.join("b.md");
        fs::write(&b, b"other").unwrap();
        assert!(change(&root, &dir, true, Change::File("文档".into()), None).is_err());
        assert!(change(&root, &doc, false, Change::Rename("b.md".into()), None).is_err());
        assert!(change(&root, &dir, true, Change::Delete, Some(&doc)).is_err());
        assert!(
            change(
                &root,
                &doc,
                false,
                Change::Rename("c.md".into()),
                Some(&doc)
            )
            .is_err()
        );
        change(&root, &b, false, Change::Rename("c.md".into()), Some(&doc)).unwrap();
        assert_eq!(fs::read(dir.join("c.md")).unwrap(), b"other");
        assert_eq!(fs::read(&doc).unwrap(), b"keep");
        change(&root, &dir, true, Change::Delete, None).unwrap();
        assert!(!dir.exists());
    }
}

#[cfg(test)]
mod recent_tests {
    use super::*;
    #[test]
    fn migrated_paths_share_one_row_without_merging_distinct_files() {
        let names = [
            r"Z:\资料\a.md",
            r"\\?\Z:\资料\a.md",
            r"\\?\UNC\server\share\b.md",
            r"\\server\share\b.md",
            r"Z:\other\a.md",
            r"Z:\资料\A.md",
        ];
        let decoded = decode(&serde_json::to_vec(&names).unwrap());
        assert_eq!(
            decoded,
            [names[0], names[2], names[4], names[5]].map(PathBuf::from)
        );
    }
}
