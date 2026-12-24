//! Private recovery copies. Only the background writer touches the file system.
//! A sidecar lease survives atomic replacement of the text and is released
//! by Windows on a crash. Never derive a write destination from the document.
use crate::{migration, settings};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};

pub const TIMER: usize = 0x4452;
pub const INTERVAL: u32 = 5000;
pub const LIMIT: u64 = 128 * 1024 * 1024;

pub struct Lease {
    _lock: File,
    path: PathBuf,
}

pub enum Job {
    Write(PathBuf, std::sync::Arc<String>, u64),
    Retire(PathBuf, File),
    Adopt(Lease),
    Clear,
}

fn directory(root: &Path) -> io::Result<PathBuf> {
    let path = settings::guard(root)?.join("Drafts");
    match fs::create_dir(&path) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    migration::directory(&path)?;
    Ok(path)
}
impl Lease {
    fn new(root: &Path) -> io::Result<Self> {
        let dir = directory(root)?;
        let tmp = tempfile::Builder::new()
            .prefix("draft-")
            .suffix(".lock")
            .tempfile_in(dir)?;
        tmp.as_file().try_lock()?;
        let (lock, path) = tmp.keep()?;
        Ok(Self {
            _lock: lock,
            path: path.with_extension("txt"),
        })
    }
    fn write(&self, text: &str) -> io::Result<()> {
        if text.len() as u64 > LIMIT {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        let dir = self.path.parent().unwrap();
        migration::directory(dir)?;
        settings::safe_entry(&self.path)?;
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        temp.write_all(text.as_bytes())?;
        temp.as_file().sync_all()?;
        temp.persist(&self.path)?;
        Ok(())
    }
    fn clear(&self) -> io::Result<()> {
        migration::directory(self.path.parent().unwrap())?;
        settings::safe_entry(&self.path)?;
        match fs::remove_file(&self.path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let _ = fs::remove_file(self.path.with_extension("lock"));
        Ok(())
    }
}

pub fn process(slot: &mut Option<Lease>, job: Job) -> io::Result<()> {
    match job {
        Job::Retire(path, _lock) => fs::remove_file(path),
        Job::Write(root, text, _) => {
            if slot.is_none() {
                *slot = Some(Lease::new(&root)?);
            }
            slot.as_ref().unwrap().write(&text)
        }
        Job::Adopt(lease) => {
            *slot = Some(lease);
            Ok(())
        }
        Job::Clear => {
            // A failed unlink must never let the next document overwrite this lease.
            if let Some(old) = slot.take() {
                old.clear()?;
            }
            Ok(())
        }
    }
}

pub fn claim(root: &Path) -> io::Result<Option<(Lease, String)>> {
    let dir = directory(root)?;
    let mut candidates = Vec::new();
    for entry in fs::read_dir(&dir)?.flatten() {
        let path = entry.path();
        if !path
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|n| n.starts_with("draft-") && n.ends_with(".txt"))
            || settings::safe_entry(&path).is_err()
        {
            continue;
        }
        if let Ok(meta) = entry.metadata()
            && meta.len() <= LIMIT
        {
            candidates.push((meta.modified().ok(), path));
        }
    }
    candidates.sort_unstable();
    for (_, path) in candidates.into_iter().rev() {
        let sidecar = path.with_extension("lock");
        if settings::safe_entry(&sidecar).is_err() {
            continue;
        }
        let Ok(lock) = File::options().read(true).write(true).open(sidecar) else {
            continue;
        };
        if lock.try_lock().is_err() {
            continue;
        }
        if let Ok(text) = fs::read_to_string(&path)
            && !text.contains('\0')
        {
            return Ok(Some((Lease { _lock: lock, path }, text)));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_cleanup_detaches_the_previous_document() {
        use std::os::windows::fs::OpenOptionsExt;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("state");
        let mut slot = None;
        let write = |s: &str| Job::Write(root.clone(), s.to_owned().into(), 1);
        process(&mut slot, write("first")).unwrap();
        let path = slot.as_ref().unwrap().path.clone();
        let lock = File::options()
            .read(true)
            .share_mode(1)
            .open(&path)
            .unwrap();
        assert!(process(&mut slot, Job::Clear).is_err());
        drop(lock);
        process(&mut slot, write("second")).unwrap();
        assert_eq!(fs::read_to_string(path).unwrap(), "first");
    }

    #[test]
    fn only_orphaned_copies_are_claimed_and_they_survive_another_crash() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("state");
        let mut slot = None;
        for text in ["first", "你好\r\n🙂"] {
            process(
                &mut slot,
                Job::Write(root.clone(), text.to_owned().into(), 0),
            )
            .unwrap();
            assert!(claim(&root).unwrap().is_none());
        }
        drop(slot);
        let (lease, text) = claim(&root).unwrap().unwrap();
        assert_eq!(text, "你好\r\n🙂");
        assert!(claim(&root).unwrap().is_none());
        drop(lease);
        let mut slot = Some(claim(&root).unwrap().unwrap().0);
        process(&mut slot, Job::Clear).unwrap();
        assert!(claim(&root).unwrap().is_none());
    }
}
