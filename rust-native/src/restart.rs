//! WPF and Inno share a token for time-limited capture and deferred restore. No command-line
//! argument is interpreted as a snapshot path.
use super::*;
use serde_json::Value;
use std::{
    cell::RefCell,
    fs,
    io::{self, Write},
    path::Path,
    time::Duration,
};
use windows::Win32::System::Threading::CreateMutexW;
thread_local! {
    static LOCAL:RefCell<Option<PathBuf>>=const{RefCell::new(None)};
    static PENDING:RefCell<Option<(PathBuf,Value,fs::File)>>=const{RefCell::new(None)};
    static SAVED:RefCell<Option<PathBuf>>=const{RefCell::new(None)};
}
pub fn installed() -> bool {
    std::env::current_exe().is_ok_and(|p| {
        p.file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("WIMD.exe"))
    })
}
pub fn active() -> bool {
    LOCAL.with_borrow(Option::is_some)
}
pub fn pending() -> bool {
    PENDING.with_borrow(Option::is_some)
}
pub fn captured() -> bool {
    SAVED.with_borrow(Option::is_some)
}
pub fn cancel() {
    // Restart Manager may cancel after all applications acknowledged the
    // query. The original editor is still open, so do not duplicate it.
    if let Some(path) = SAVED.take() {
        let _ = fs::remove_file(path);
    }
}
fn request(local: &Path, phase: &str) -> Option<String> {
    let legacy = local.join("WIMD");
    migration::directory(&legacy).ok()?;
    let path = legacy.join("update-restart.request");
    settings::safe_entry(&path).ok()?;
    let m = path.metadata().ok()?;
    // Expire only permission to capture. A user may defer the next
    // launch overnight. Restore is limited to unconsumed local snapshots.
    if m.len() > 256
        || (phase == "capture" && m.modified().ok()?.elapsed().ok()? > Duration::from_secs(7200))
    {
        return None;
    }
    let token = fs::read_to_string(path).ok()?;
    let (part, t) = token.trim().split_once(':')?;
    (part == phase
        && (8..=80).contains(&t.len())
        && t.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
    .then(|| t.to_owned())
}
fn folder(base: &Path, token: &str, create: bool) -> io::Result<PathBuf> {
    migration::directory(base)?;
    let mut path = base.to_owned();
    for part in ["UpdateRestart", token] {
        path.push(part);
        if create
            && let Err(e) = fs::create_dir(&path)
            && e.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(e);
        }
        migration::directory(&path)?;
    }
    Ok(path)
}
pub fn capture() -> Option<bool> {
    SAVED.take();
    let local = LOCAL.with_borrow(Clone::clone)?;
    let token = request(&local, "capture")?;
    let Some(snapshot) = app::session_snapshot() else {
        return Some(false);
    };
    let save = || -> io::Result<PathBuf> {
        let dir = folder(&local.join("WIMD.v2"), &token, true)?;
        let target = dir.join(format!("{:032x}.json", std::process::id()));
        let mut f = tempfile::NamedTempFile::new_in(&dir)?;
        serde_json::to_writer(&mut f, &snapshot)?;
        f.flush()?;
        if f.as_file().metadata()?.len() > 128 * 1024 * 1024 {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        f.as_file().sync_all()?;
        f.persist(&target)?;
        Ok(target)
    };
    SAVED.replace(save().ok());
    Some(captured())
}
pub fn start(
    local: &Path,
    resume: Option<String>,
    document: &mut Option<PathBuf>,
    workspace: &mut Option<PathBuf>,
) {
    // Process lifetime marker used by the existing 1.x installer protocol.
    unsafe {
        let _ = CreateMutexW(
            None,
            false,
            w!("Local\\WIMD.UpdateRestart.A278F55A4D4146B4A1D9DA41D8C7D655"),
        );
    }
    LOCAL.replace(Some(local.to_owned()));
    if document.is_some() || workspace.is_some() {
        return;
    }
    let Some(token) = request(local, "restore") else {
        return;
    };
    let mut list = vec![];
    for base in ["WIMD", "WIMD.v2"] {
        let Ok(dir) = folder(&local.join(base), &token, false) else {
            continue;
        };
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten().take(128) {
            let p = entry.path();
            let Some(id) = p.file_stem().and_then(OsStr::to_str) else {
                continue;
            };
            if id.len() != 32
                || !id.bytes().all(|b| b.is_ascii_hexdigit())
                || p.extension() != Some(OsStr::new("json"))
                || resume.as_ref().is_some_and(|r| r != id)
            {
                continue;
            }
            if settings::safe_entry(&p).is_err()
                || p.metadata().map_or(true, |m| m.len() > 128 * 1024 * 1024)
            {
                continue;
            }
            list.push((id.to_owned(), p));
        }
    }
    list.sort();
    let Some((_, path)) = list.pop() else { return };
    // Keep at most one owner of each snapshot during concurrent launches.
    let Ok(locks) = folder(&local.join("WIMD.v2"), &token, true) else {
        return;
    };
    let Some(name) = path.file_name() else { return };
    let Ok(lock) = settings::lock_entry(&locks.join(name).with_extension("lock")) else {
        return;
    };
    if !path.exists() {
        return;
    }
    if resume.is_none()
        && let Ok(exe) = std::env::current_exe()
    {
        for (id, _) in list.into_iter().take(31) {
            if let Err(error) = std::process::Command::new(&exe)
                .arg("--resume-id")
                .arg(id)
                .spawn()
            {
                eprintln!("WIMD session launch failed: {:?}", error.kind());
            }
        }
    }
    let Ok(bytes) = fs::read(&path) else { return };
    let Ok(v) = serde_json::from_slice::<Value>(&bytes) else {
        return;
    };
    if !v.is_object()
        || !v["DocumentText"].is_null()
            && v["DocumentText"].as_str().is_none_or(|s| s.contains('\0'))
    {
        return;
    }
    let absolute = |s: &str| {
        // Scintilla's loader receives canonical Windows paths. Only allow
        // local drive roots, including their extended-length representation.
        use std::path::{Component, Prefix};
        let path = Path::new(s);
        path.is_absolute()
            && !s.contains('\0')
            && matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_)))
    };
    if v["DocumentText"].is_null()
        && let Some(name) = v["DocumentPath"].as_str()
    {
        if !absolute(name) {
            return;
        }
        *document = Some(name.into());
    }
    *workspace = v["WorkspacePath"]
        .as_str()
        .filter(|s| absolute(s))
        .map(PathBuf::from);
    PENDING.replace(Some((path, v, lock)));
}
pub fn finish(host: HWND) {
    // Applying a draft before presentation would consume a snapshot even
    // if startup subsequently failed while creating the rendering device.
    if !unsafe { IsWindowVisible(host).as_bool() } {
        return;
    }
    let ready = PENDING.with_borrow(|s| {
        let (_, v, _) = s.as_ref()?;
        let path = if v["DocumentText"].is_null() {
            v["DocumentPath"].as_str().map(Path::new)
        } else {
            None
        };
        app::restore_ready(path)
    });
    let Some(ed) = ready else { return };
    let Some((path, v, lock)) = PENDING.take() else {
        return;
    };
    if let Some(text) = v["DocumentText"].as_str() {
        if editor::is_dirty(ed) {
            return;
        }
        app::restore_draft(text);
        if editor::snapshot(ed) != text {
            return;
        }
        // Transfer the lock with the path. Queuing a write is not a durable checkpoint.
        app::protect_restart(path.clone(), lock);
        app::backup_tick(host);
    }
    let pos = v["CaretOffset"].as_u64().unwrap_or(0).min(i32::MAX as u64) as isize;
    let byte = editor::call(ed, 2716, 0, pos).max(0) as usize;
    editor::call(ed, 2025, byte, 0);
    app::set_mode(match v["ViewMode"].as_str() {
        Some("PreviewOnly") => Mode::Preview,
        Some("EditorOnly") => Mode::Editor,
        _ => Mode::Split,
    });
    if v["IsMaximized"] == true {
        unsafe {
            let _ = ShowWindow(host, SW_MAXIMIZE);
        }
    }
    // Preserve the snapshot until its replacement is actually present.
    if !v["DocumentText"].is_string()
        && let Err(e) = fs::remove_file(path)
    {
        app::log_event("snapshot_cleanup_failed", json!({"error":e.raw_os_error()}));
    }
}

pub fn same_file_name(actual: &Path, requested: &Path) -> bool {
    fn normalized(p: &Path) -> String {
        let s = p.to_string_lossy();
        s.strip_prefix(r"\\?\")
            .unwrap_or(&s)
            .replace('/', "\\")
            .to_lowercase()
    }
    normalized(actual) == normalized(requested)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn request_phase_and_token_are_bounded() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("WIMD");
        fs::create_dir(&dir).unwrap();
        let file = dir.join("update-restart.request");
        for token in ["restore:../../escape", "capture:12345678", "restore:short"] {
            fs::write(&file, token).unwrap();
            assert_eq!(request(tmp.path(), "restore"), None);
        }
        fs::write(&file, "capture:20261221-42").unwrap();
        assert!(request(tmp.path(), "capture").is_some());
        fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - Duration::from_secs(86400))
            .unwrap();
        assert!(request(tmp.path(), "capture").is_none());
        fs::write(&file, "restore:20261221-42\r\n").unwrap();
        assert_eq!(
            request(tmp.path(), "restore").as_deref(),
            Some("20261221-42")
        );
    }
}
