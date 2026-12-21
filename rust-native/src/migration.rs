//! One-way import. Never pass the WPF profile to native settings writers.
use crate::{appearance::Theme, background, keys, settings};
use serde_json::{Value, json};
use std::{fs, io, os::windows::fs::MetadataExt, path::Path};

pub fn directory(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() || meta.file_attributes() & 0x400 != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

pub fn import(local: &Path) -> io::Result<()> {
    let dest = local.join("WIMD.v2");
    if dest.try_exists()? {
        return directory(&dest);
    }
    let old = local.join("WIMD");
    if !old.try_exists()? {
        return Ok(());
    }
    directory(&old)?;
    let file = old.join("settings.json");
    if !file.try_exists()? {
        return Ok(());
    }
    settings::safe_entry(&file)?;
    if file.metadata()?.len() > 8 * 1024 * 1024 {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    let bytes = fs::read(&file)?;
    let v: Value = serde_json::from_slice(bytes.strip_prefix(&[239, 187, 191]).unwrap_or(&bytes))?;
    if !v.is_object() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let temp = tempfile::Builder::new()
        .prefix("WIMD-migration-")
        .tempdir_in(local)?;
    let root = temp.path();
    fs::write(root.join("settings.v1.bak"), bytes)?;
    let a = &v["Appearance"];
    let theme = a["Theme"]
        .as_u64()
        .and_then(|i| Theme::ALL.get(i as usize))
        .copied()
        .unwrap_or_default();
    let font = |name: &str, default: f64| {
        json!({
            "family":a[format!("{name}FontFamily")],
            "points":(a[format!("{name}FontSize")].as_f64().unwrap_or(default)*0.75).round().clamp(8.,48.) as u32
        })
    };
    // Never follow an arbitrary path (especially a network share) in legacy JSON.
    let asset = v["BackgroundImagePath"].as_str().and_then(|p| {
        let source = Path::new(p);
        let images = old.join("Backgrounds");
        if source.parent() != Some(images.as_path()) {
            return None;
        }
        directory(&images).ok()?;
        settings::safe_entry(source).ok()?;
        let (staged, _) = background::stage(root, source, &|_| {}).ok()?;
        let name = staged.name().to_owned();
        staged.commit();
        Some(name)
    });
    let appearance = json!({"theme":theme.key(),"editor":font("Editor",15.),"preview":font("Preview",16.),
       "background":{"asset":asset,"opacity":(v["BackgroundOpacity"].as_f64().unwrap_or(0.18)*100.).round().clamp(0.,100.) as u32}});
    let recent: Vec<_> = v["RecentFiles"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x["Path"].as_str())
        .filter(|x| !x.contains('\0') && Path::new(x).is_absolute())
        .take(100)
        .collect();
    let mut bindings = keys::Bindings::new();
    if let Some(map) = v["ShortcutOverrides"].as_object() {
        for (name, g) in map {
            let id = match name.as_str() {
                "file.new" => crate::NEW,
                "file.open" => crate::OPEN,
                "file.save" => crate::SAVE,
                "file.save-as" => crate::SAVE_AS,
                "file.reload" => crate::RELOAD,
                "view.cycle" => crate::CYCLE,
                "heading.1" => 300,
                "heading.2" => 301,
                "heading.3" => 302,
                "heading.4" => 303,
                "heading.5" => 304,
                "heading.6" => 305,
                "format.bold" => 306,
                "format.italic" => 307,
                "format.strike" => 308,
                "format.quote" => 309,
                "format.inline-code" => 310,
                "format.code-block" => 311,
                "format.link" => 312,
                "format.image" => 313,
                "format.unordered-list" => 314,
                "format.ordered-list" => 315,
                "format.task-list" => 317,
                _ => continue,
            };
            if g["Alt"] == true {
                continue;
            }
            let Some(key) = g["Key"].as_str() else {
                continue;
            };
            let vk = match key.as_bytes() {
                [k @ b'A'..=b'Z'] | [b'D', k @ b'0'..=b'9'] => u16::from(*k),
                _ => match key.strip_prefix('F').and_then(|x| x.parse::<u16>().ok()) {
                    Some(n @ 1..=12) => 111 + n,
                    _ => continue,
                },
            };
            bindings.insert(
                id,
                vk | if g["Control"] == true { 256 } else { 0 }
                    | if g["Shift"] == true { 512 } else { 0 },
            );
        }
    }
    let mut styles = json!({});
    let mut reload = json!({});
    if let Some(map) = v["PreviewStyleFiles"]["FileOverrides"].as_object() {
        for (file, entry) in map {
            if entry["OrderedList"].as_u64().is_some_and(|i| i < 4) {
                styles[file] = entry["OrderedList"].clone();
            }
        }
    }
    if let Some(map) = v["ExternalFileChanges"]["FileOverrides"].as_object() {
        for (file, entry) in map {
            if let Some(i @ 0..=1) = entry.as_u64() {
                reload[file] = json!(i == 1);
            }
        }
    }
    let window = json!({"mode":match v["LastViewMode"].as_u64(){Some(0)=>"preview",Some(2)=>"editor",_=>"split"},
        "open_mode":match v["FileOpenViewMode"].as_u64(){Some(1)=>Some("editor"),Some(2)=>Some("split"),Some(3)=>Some("preview"),_=>None},
        "number_style":v["PreviewStyles"]["OrderedList"],"file_styles":styles,
        "auto_reload":v["ExternalFileChanges"]["DefaultBehavior"]==1,"file_reload":reload,
        "sidebar_visible":v["IsRecentPaneExpanded"],"image_dir":v["ImageInsertion"]["LocalDirectory"],
        "bindings":keys::decode(&json!(bindings))});
    for (name, data) in [
        ("recent", json!(recent)),
        ("window", window),
        ("appearance", appearance),
    ] {
        fs::write(
            root.join(format!("{name}.json")),
            serde_json::to_vec(&data)?,
        )?;
    }
    // A simultaneous first launch can win. Never replace a populated profile.
    match fs::rename(root, &dest) {
        Ok(()) => Ok(()),
        Err(_) if dest.is_dir() => directory(&dest),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_import_can_retry_and_never_replaces_v2() {
        let local = tempfile::tempdir().unwrap();
        let old = local.path().join("WIMD");
        fs::create_dir(&old).unwrap();
        let settings = old.join("settings.json");
        fs::write(&settings, b"{").unwrap();
        assert!(import(local.path()).is_err());
        let root = local.path().join("WIMD.v2");
        assert!(!root.exists());
        let v = json!({"Appearance":{"Theme":4},"PreviewStyles":{"OrderedList":3},
            "ExternalFileChanges":{"DefaultBehavior":1},"FileOpenViewMode":3,
            "ShortcutOverrides":{"file.open":{"Key":"F2"}}});
        fs::write(&settings, v.to_string()).unwrap();
        import(local.path()).unwrap();
        let (profile, _) = settings::load(&root).unwrap();
        assert_eq!(profile.open_mode, Some(crate::Mode::Preview));
        assert_eq!(profile.number_style, 3);
        assert!(profile.auto_reload);
        assert_eq!(profile.bindings.get(&crate::OPEN), Some(&113));
        assert_eq!(
            fs::read(root.join("settings.v1.bak")).unwrap(),
            fs::read(&settings).unwrap()
        );
        fs::write(&settings, b"{}").unwrap();
        import(local.path()).unwrap();
        assert_eq!(settings::load(&root).unwrap().0, profile);
    }
}
