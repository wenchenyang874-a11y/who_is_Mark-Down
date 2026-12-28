use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use crate::document::{self, Failure};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Mode {
    #[default]
    Split,
    Editor,
    Preview,
}

impl Mode {
    pub fn next(self) -> Self {
        match self {
            Self::Split => Self::Editor,
            Self::Editor => Self::Preview,
            Self::Preview => Self::Split,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Split => "split",
            Self::Editor => "editor",
            Self::Preview => "preview",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SidebarMode {
    Workspace,
    #[default]
    Recent,
    Outline,
}

impl SidebarMode {
    pub fn key(self) -> &'static str {
        match self {
            Self::Workspace => "workspace",
            Self::Recent => "recent",
            Self::Outline => "outline",
        }
    }
}

// Store only path fingerprints, source lines and caret offsets. Avoid another
// plaintext path list and never carry a selection into a newly opened file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reading(Vec<(String, usize, usize, u64)>);
impl Reading {
    fn key(path: &Path) -> String {
        use sha2::{Digest, Sha256};
        format!(
            "{:x}",
            Sha256::digest(path.to_string_lossy().to_lowercase().as_bytes())
        )
    }
    pub fn get(&self, path: &Path) -> Option<(usize, usize)> {
        let key = Self::key(path);
        self.0.iter().find(|v| v.0 == key).map(|v| (v.1, v.2))
    }
    pub fn remember(&mut self, path: &Path, line: usize, caret: usize) {
        let key = Self::key(path);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_micros() as u64;
        self.0.retain(|v| v.0 != key);
        self.0.insert(0, (key, line, caret, stamp));
        self.0.truncate(40);
    }
    fn merge(&mut self, prior: &Self, changed: &Self) {
        for row in &changed.0 {
            if prior.0.contains(row) || self.0.iter().any(|v| v.0 == row.0 && v.3 > row.3) {
                continue;
            }
            self.0.retain(|v| v.0 != row.0);
            self.0.push(row.clone());
        }
        self.0.sort_by_key(|v| std::cmp::Reverse(v.3));
        self.0.truncate(40);
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub mode: Mode,
    pub open_mode: Option<Mode>,
    pub bindings: crate::keys::Bindings,
    pub ratio: u32,
    pub width: i32,
    pub height: i32,
    pub sidebar: SidebarMode,
    pub sidebar_visible: bool,
    pub formats: bool,
    pub number_style: u8,
    pub image_dir: String,
    pub reading: Reading,
    pub startup_updates: bool,
    pub auto_reload: bool,
    pub file_reload: std::collections::BTreeMap<String, bool>,
    pub file_styles: std::collections::BTreeMap<String, u8>,
    pub sidebar_width: i32,
    pub picture_window: PictureWindow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PictureWindow {
    pub width: i32,
    pub height: i32,
    pub maximized: bool,
}

impl Default for PictureWindow {
    fn default() -> Self {
        Self {
            width: 820,
            height: 630,
            maximized: false,
        }
    }
}

impl PictureWindow {
    pub const MIN_WIDTH: i32 = 500;
    pub const MIN_HEIGHT: i32 = 250;
    const MAX_SIZE: i32 = 8192;

    pub fn resize(&mut self, width: i32, height: i32) {
        self.width = width.clamp(Self::MIN_WIDTH, Self::MAX_SIZE);
        self.height = height.clamp(Self::MIN_HEIGHT, Self::MAX_SIZE);
    }
}

pub const SPLIT_RATIO_DEFAULT: u32 = 500;
pub const SIDEBAR_MIN: i32 = 204;
pub const SIDEBAR_MAX: i32 = 440;
pub const SIDEBAR_DEFAULT: i32 = 232;

impl Default for Settings {
    fn default() -> Self {
        Self {
            mode: Mode::Split,
            open_mode: None,
            bindings: Default::default(),
            ratio: SPLIT_RATIO_DEFAULT,
            width: 1100,
            height: 730,
            sidebar: SidebarMode::Recent,
            sidebar_visible: true,
            formats: true,
            image_dir: "img".into(),
            reading: Reading::default(),
            startup_updates: false,
            auto_reload: false,
            file_reload: Default::default(),
            number_style: 0,
            file_styles: Default::default(),
            sidebar_width: SIDEBAR_DEFAULT,
            picture_window: PictureWindow::default(),
        }
    }
}

pub fn default_root() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|path| PathBuf::from(path).join("WIMD.NativePreview"))
}

/// Refuse reparse points on the app's own state directory and entries. The
/// canonical parent is compared to the production data root before writing.
pub fn guard(root: &Path) -> io::Result<PathBuf> {
    let parent = root
        .parent()
        .ok_or(io::ErrorKind::InvalidInput)?
        .canonicalize()?;
    let name = root.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let target = parent.join(name);
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let local = PathBuf::from(local).canonicalize()?;
        for legacy in ["WIMD", "WhoIsMarkdown"] {
            let legacy = local.join(legacy);
            let canonical = legacy.canonicalize().unwrap_or(legacy);
            let matches = |item: &Path, protected: &Path| {
                item.to_string_lossy()
                    .to_lowercase()
                    .starts_with(&(protected.to_string_lossy().to_lowercase() + "\\"))
                    || item
                        .as_os_str()
                        .to_string_lossy()
                        .eq_ignore_ascii_case(&protected.to_string_lossy())
            };
            if matches(&target, &canonical) || matches(&canonical, &target) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Production profile boundary",
                ));
            }
        }
    }
    match fs::create_dir(&target) {
        Ok(()) => (),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
        Err(error) => return Err(error),
    }
    let info = fs::symlink_metadata(&target)?;
    if !info.is_dir() || info.file_attributes() & 0x400 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "State directory is a reparse point",
        ));
    }
    Ok(target)
}

pub fn safe_entry(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(value) if !value.is_file() || value.file_attributes() & 0x400 != 0 => {
            Err(io::ErrorKind::PermissionDenied.into())
        }
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

fn decode(bytes: &[u8]) -> Option<Settings> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    let number = |name: &str, fallback: i64| value[name].as_i64().unwrap_or(fallback);
    let picture = &value["picture_window"];
    let mut picture_window = PictureWindow::default();
    let dimension = |key: &str, fallback: i32| {
        picture[key]
            .as_i64()
            .and_then(|value| i32::try_from(value).ok())
            .unwrap_or(fallback)
    };
    picture_window.resize(
        dimension("width", picture_window.width),
        dimension("height", picture_window.height),
    );
    picture_window.maximized = picture["maximized"].as_bool().unwrap_or(false);
    Some(Settings {
        open_mode: match value["open_mode"].as_str() {
            Some("editor") => Some(Mode::Editor),
            Some("preview") => Some(Mode::Preview),
            Some("split") => Some(Mode::Split),
            _ => None,
        },
        bindings: crate::keys::decode(&value["bindings"]),
        mode: match value["mode"].as_str() {
            Some("editor") => Mode::Editor,
            Some("preview") => Mode::Preview,
            _ => Mode::Split,
        },
        ratio: number("ratio", i64::from(SPLIT_RATIO_DEFAULT)).clamp(180, 820) as u32,
        width: number("width", 1100).clamp(500, 3200) as i32,
        height: number("height", 730).clamp(360, 2200) as i32,
        sidebar: match value["sidebar"].as_str() {
            Some("workspace") => SidebarMode::Workspace,
            Some("outline") => SidebarMode::Outline,
            _ => SidebarMode::Recent,
        },
        sidebar_visible: value["sidebar_visible"].as_bool().unwrap_or(true),
        formats: value["formats"].as_bool().unwrap_or(true),
        image_dir: value["image_dir"]
            .as_str()
            .and_then(crate::navigation::relative_folder)
            .unwrap_or_else(|| "img".into()),
        reading: {
            let mut r =
                Reading(serde_json::from_value(value["reading"].clone()).unwrap_or_default());
            r.0.truncate(40);
            r
        },
        startup_updates: value["startup_updates"].as_bool().unwrap_or(false),
        auto_reload: value["auto_reload"].as_bool().unwrap_or(false),
        file_reload: serde_json::from_value(value["file_reload"].clone()).unwrap_or_default(),
        file_styles: value["file_styles"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(key, v)| {
                let n = v.as_u64()?;
                (n <= 3).then(|| (key.clone(), n as u8))
            })
            .collect(),
        number_style: number("number_style", 0).clamp(0, 3) as u8,
        sidebar_width: number("sidebar_width", i64::from(SIDEBAR_DEFAULT))
            .clamp(i64::from(SIDEBAR_MIN), i64::from(SIDEBAR_MAX)) as i32,
        picture_window,
    })
}

pub fn load(root: &Path) -> Result<(Settings, bool), Failure> {
    let root = guard(root).map_err(|error| Failure::at("settings_root", error))?;
    let file = root.join("window.json");
    safe_entry(&file).map_err(|error| Failure::at("settings_path", error))?;
    Ok(match document::read_existing(&file)? {
        Some(bytes) => match decode(&bytes) {
            Some(settings) => (settings, false),
            None => (Settings::default(), true),
        },
        None => (Settings::default(), false),
    })
}

pub fn save(root: &Path, previous: Settings, changed: Settings) -> Result<(), Failure> {
    let root = guard(root).map_err(|error| Failure::at("settings_root", error))?;
    let _lock = lock_entry(&root.join("window.lock"))?;
    let destination = root.join("window.json");
    safe_entry(&destination).map_err(|error| Failure::at("settings_path", error))?;
    let bytes = document::read_existing(&destination)?;
    let mut combined = bytes.as_deref().and_then(decode).unwrap_or_default();
    if changed.open_mode != previous.open_mode {
        combined.open_mode = changed.open_mode;
    }
    if changed.bindings != previous.bindings {
        // Each process edits a snapshot. Replacing the full map silently
        // drops other windows' edits. Validate only after applying all deltas
        // so that swapping two keys in a single dialog remains possible.
        for id in previous.bindings.keys() {
            if !changed.bindings.contains_key(id) {
                combined.bindings.remove(id);
            }
        }
        for (id, binding) in changed.bindings {
            if previous.bindings.get(&id) != Some(&binding) {
                combined.bindings.insert(id, binding);
            }
        }
        if crate::keys::has_conflict(&combined.bindings) {
            return Err(Failure::at(
                "shortcut_conflict",
                io::Error::other("其他窗口已占用该快捷键"),
            ));
        }
    }
    if changed.mode != previous.mode {
        combined.mode = changed.mode;
    }
    if changed.ratio != previous.ratio {
        combined.ratio = changed.ratio;
    }
    if changed.width != previous.width {
        combined.width = changed.width;
    }
    if changed.height != previous.height {
        combined.height = changed.height;
    }
    if changed.sidebar != previous.sidebar {
        combined.sidebar = changed.sidebar;
    }
    if changed.sidebar_visible != previous.sidebar_visible {
        combined.sidebar_visible = changed.sidebar_visible;
    }
    if changed.formats != previous.formats {
        combined.formats = changed.formats;
    }
    if changed.image_dir != previous.image_dir {
        combined.image_dir = changed.image_dir;
    }
    combined.reading.merge(&previous.reading, &changed.reading);
    if changed.startup_updates != previous.startup_updates {
        combined.startup_updates = changed.startup_updates;
    }
    if changed.auto_reload != previous.auto_reload {
        combined.auto_reload = changed.auto_reload;
    }
    for key in previous
        .file_reload
        .keys()
        .chain(changed.file_reload.keys())
    {
        if previous.file_reload.get(key) != changed.file_reload.get(key) {
            if let Some(v) = changed.file_reload.get(key) {
                combined.file_reload.insert(key.clone(), *v);
            } else {
                combined.file_reload.remove(key);
            }
        }
    }
    if changed.number_style != previous.number_style {
        combined.number_style = changed.number_style;
    }
    // Merge only paths touched here. Other windows may save unrelated files.
    for key in previous.file_styles.keys() {
        if !changed.file_styles.contains_key(key) {
            combined.file_styles.remove(key);
        }
    }
    for (key, style) in &changed.file_styles {
        if previous.file_styles.get(key) != Some(style) {
            combined.file_styles.insert(key.clone(), *style);
        }
    }
    if changed.sidebar_width != previous.sidebar_width {
        combined.sidebar_width = changed.sidebar_width;
    }
    if changed.picture_window != previous.picture_window {
        combined.picture_window = changed.picture_window;
    }
    let picture = combined.picture_window;
    let encoded = json!({"reading":combined.reading.0,"startup_updates":combined.startup_updates,"open_mode":combined.open_mode.map(Mode::key),"bindings":combined.bindings,"mode": combined.mode.key(), "ratio": combined.ratio, "width": combined.width, "height": combined.height,
        "sidebar": combined.sidebar.key(), "sidebar_visible": combined.sidebar_visible,
        "image_dir":combined.image_dir,"auto_reload":combined.auto_reload,"file_reload":combined.file_reload,"file_styles":combined.file_styles,"formats":combined.formats,"number_style":combined.number_style,"sidebar_width": combined.sidebar_width, "picture_window": {
            "width": picture.width, "height": picture.height, "maximized": picture.maximized,
        }}).to_string();
    document::replace(&destination, encoded.as_bytes(), bytes.as_deref(), |_| {})
}

pub fn lock_entry(lock_path: &Path) -> Result<File, Failure> {
    safe_entry(lock_path).map_err(|error| Failure::at("settings_lock", error))?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(lock_path)
        .map_err(|error| Failure::at("settings_lock", error))?;
    let limit = Instant::now() + Duration::from_secs(1);
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(lock),
            Err(TryLockError::WouldBlock) if Instant::now() < limit => {
                thread::sleep(Duration::from_millis(20))
            }
            Err(error) => return Err(Failure::at("settings_lock", error.into())),
        }
    }
}

#[cfg(test)]
mod numbering_tests {
    use super::*;
    #[test]
    fn reading_and_update_preference_merge_across_windows() {
        let root = tempfile::tempdir().unwrap();
        let before = Settings::default();
        assert!(!before.startup_updates);
        let mut a = before.clone();
        a.startup_updates = true;
        a.reading.remember(Path::new("甲.md"), 42, 128);
        save(root.path(), before.clone(), a).unwrap();
        let mut b = before.clone();
        b.reading.remember(Path::new("乙.md"), 15, 8);
        save(root.path(), before, b).unwrap();
        let (mut actual, _) = load(root.path()).unwrap();
        assert!(actual.startup_updates);
        assert_eq!(actual.reading.get(Path::new("甲.md")), Some((42, 128)));
        assert_eq!(actual.reading.get(Path::new("乙.md")), Some((15, 8)));
        for i in 0..60 {
            actual.reading.remember(Path::new(&i.to_string()), i, 0);
        }
        assert_eq!(actual.reading.0.len(), 40);
    }
    #[test]
    fn independent_shortcuts_survive_reset_and_conflict() {
        let dir = tempfile::tempdir().unwrap();
        let base = Settings::default();
        let mut a = base.clone();
        a.bindings.insert(crate::SAVE, 0x71);
        save(dir.path(), base.clone(), a.clone()).unwrap();
        let mut b = base.clone();
        b.bindings.insert(crate::OPEN, 0x71);
        let error = save(dir.path(), base.clone(), b.clone()).unwrap_err();
        assert_eq!(error.phase, "shortcut_conflict");
        assert_eq!(load(dir.path()).unwrap().0, a);
        b.bindings.insert(crate::OPEN, 0x73);
        save(dir.path(), base.clone(), b.clone()).unwrap();
        assert_eq!(load(dir.path()).unwrap().0.bindings.len(), 2);
        save(dir.path(), a, base).unwrap();
        assert_eq!(load(dir.path()).unwrap().0, b);
    }

    #[test]
    fn file_styles_merge_independent_windows_and_remove_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let base = Settings::default();
        let mut a = base.clone();
        let mut b = base.clone();
        a.file_styles.insert("甲.md".into(), 3);
        b.file_styles.insert("乙.md".into(), 2);
        b.number_style = 1;
        save(dir.path(), base.clone(), a.clone()).unwrap();
        save(dir.path(), base.clone(), b.clone()).unwrap();
        let (both, fallback) = load(dir.path()).unwrap();
        assert!(!fallback);
        assert_eq!(both.file_styles.len(), 2);
        save(dir.path(), a, base).unwrap();
        assert_eq!(load(dir.path()).unwrap().0, b);
    }
}
