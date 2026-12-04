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

fn decode(bytes: &[u8]) -> Vec<PathBuf> {
    serde_json::from_slice::<Vec<String>>(bytes)
        .unwrap_or_default()
        .into_iter()
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .take(RECENT_LIMIT)
        .collect()
}

pub fn recent(root: &Path, opened: Option<PathBuf>) -> Result<Vec<PathBuf>, Failure> {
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
        files.retain(|existing| *existing != path);
        files.insert(0, path);
        files.truncate(RECENT_LIMIT);
        let data: Vec<_> = files.iter().map(|entry| entry.to_string_lossy()).collect();
        let encoded = serde_json::to_vec(&data).expect("strings serialize as JSON");
        document::replace(&file, &encoded, before.as_deref(), |_| {})?;
    }
    Ok(files)
}
