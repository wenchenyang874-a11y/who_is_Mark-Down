//! Manual or explicitly enabled startup checks. The published digest comes from the official
//! release metadata; no filename or destination is accepted from a redirect.
use crate::{app, remote_image, wide};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    ffi::OsStr,
    io::Write,
    sync::atomic::{AtomicBool, Ordering},
};
use url::Url;
use windows::{
    Win32::UI::WindowsAndMessaging::*,
    core::{PCWSTR, w},
};

const API: &str =
    "https://api.github.com/repos/wenchenyang874-a11y/who_is_Mark-Down/releases/latest";
const REPO: &str = "https://github.com/wenchenyang874-a11y/who_is_Mark-Down/releases/download";
static BUSY: AtomicBool = AtomicBool::new(false);
pub fn trusted(u: &Url) -> bool {
    u.scheme() == "https"
        && u.username().is_empty()
        && u.password().is_none()
        && u.port().is_none()
        && matches!(
            u.host_str(),
            Some(
                "github.com"
                    | "api.github.com"
                    | "release-assets.githubusercontent.com"
                    | "objects.githubusercontent.com"
            )
        )
}
struct Asset {
    url: Url,
    name: String,
    size: usize,
    hash: String,
}
fn version(s: &str) -> Option<[u32; 3]> {
    let mut parts = s.split('.');
    let mut next = || {
        let n = parts.next()?;
        let value = n.parse::<u32>().ok()?;
        (value.to_string() == n).then_some(value)
    };
    let v = [next()?, next()?, next()?];
    parts.next().is_none().then_some(v)
}
fn parse(v: &Value) -> Option<Option<Asset>> {
    if v["draft"].as_bool()? || v["prerelease"].as_bool()? {
        return None;
    }
    let tag = v["tag_name"].as_str()?;
    let ver = version(tag.strip_prefix('v')?)?;
    if ver <= version(env!("CARGO_PKG_VERSION"))? {
        return Some(None);
    }
    let name = format!("WIMD-Setup-{tag}-win-x64.exe");
    let mut matches = v["assets"].as_array()?.iter().filter(|x| x["name"] == name);
    let a = matches.next()?;
    if matches.next().is_some() || a["browser_download_url"] != format!("{REPO}/{tag}/{name}") {
        return None;
    }
    let size = usize::try_from(a["size"].as_u64()?).ok()?;
    let hash = a["digest"].as_str()?.strip_prefix("sha256:")?;
    if !(1..=256 * 1024 * 1024).contains(&size)
        || hash.len() != 64
        || !hash.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    Some(Some(Asset {
        url: Url::parse(a["browser_download_url"].as_str()?).ok()?,
        name,
        size,
        hash: hash.to_ascii_lowercase(),
    }))
}
fn valid(a: &Asset, bytes: &[u8]) -> bool {
    a.size == bytes.len() && format!("{:x}", Sha256::digest(bytes)) == a.hash
}
fn prompt(text: &str, style: MESSAGEBOX_STYLE) -> bool {
    let msg = wide(OsStr::new(text));
    unsafe { MessageBoxW(None, PCWSTR(msg.as_ptr()), w!("WIMD 更新"), style) == IDYES }
}
fn lookup() -> Result<Option<Asset>, &'static str> {
    let bytes = remote_image::release(&Url::parse(API).unwrap(), 1024 * 1024)
        .map_err(|_| "无法连接 GitHub，请稍后重试。")?;
    serde_json::from_slice(&bytes)
        .ok()
        .and_then(|v| parse(&v))
        .ok_or("发布信息无效或缺少可信校验值。")
}
fn handle_check(
    automatic: bool,
    result: Result<Option<Asset>, &'static str>,
    offer: impl FnOnce(Asset) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    // Silence only background discovery. After consent, failures are interactive.
    let Some(asset) = (match result {
        Err(_) if automatic => return Ok(()),
        result => result?,
    }) else {
        if !automatic {
            prompt("当前没有更高版本的正式发布。", MB_OK | MB_ICONINFORMATION);
        }
        return Ok(());
    };
    offer(asset)
}

fn offer_update(asset: Asset) -> Result<(), &'static str> {
    if !prompt(
        &format!(
            "发现 {}（{:.1} MiB）。现在下载吗？",
            asset.name,
            asset.size as f64 / 1048576.
        ),
        MB_YESNO | MB_DEFBUTTON2,
    ) {
        return Ok(());
    }
    let data =
        remote_image::release(&asset.url, asset.size).map_err(|_| "下载失败或地址不受信任。")?;
    if !valid(&asset, &data) {
        return Err("安装包大小或 SHA-256 不匹配，已停止更新。");
    }
    if !prompt(
        "安装包校验通过。是否启动安装器？安装器可能要求关闭 WIMD。",
        MB_YESNO | MB_DEFBUTTON2,
    ) {
        return Ok(());
    }
    let dir = tempfile::Builder::new()
        .prefix("WIMD-update-")
        .tempdir()
        .map_err(|_| "无法创建更新目录。")?;
    let path = dir.path().join(asset.name);
    // Hold a non-writable share until CreateProcess has mapped the verified image.
    use std::os::windows::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&path)
        .map_err(|_| "无法创建安装文件。")?;
    file.write_all(&data)
        .and_then(|_| file.sync_all())
        .map_err(|_| "无法写入安装包。")?;
    drop(file);
    let mut locked = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&path)
        .map_err(|_| "无法重新校验安装包。")?;
    let mut hash = Sha256::new();
    if std::io::copy(&mut locked, &mut hash).map_err(|_| "读取安装包失败。")? != asset.size as u64
        || format!("{:x}", hash.finalize()) != asset.hash
    {
        return Err("安装文件发生变化。");
    }
    std::process::Command::new(&path)
        .current_dir(dir.path())
        .spawn()
        .map_err(|_| "安装器启动失败。")?;
    let _ = dir.keep();
    Ok(())
}
pub fn check(automatic: bool) {
    if BUSY.swap(true, Ordering::AcqRel) {
        if !automatic {
            app::status("正在检查更新。");
        }
        return;
    }
    if !automatic {
        app::status("已发起更新检查，结果将在单独的窗口显示。");
    }
    std::thread::spawn(move || {
        if let Err(e) = handle_check(automatic, lookup(), offer_update) {
            prompt(e, MB_ICONERROR | MB_OK);
        }
        BUSY.store(false, Ordering::Release);
    });
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn only_automatic_discovery_errors_are_silent() {
        assert_eq!(
            handle_check(true, Err("offline"), |_| unreachable!()),
            Ok(())
        );
        assert_eq!(
            handle_check(false, Err("offline"), |_| unreachable!()),
            Err("offline")
        );
        for automatic in [false, true] {
            let asset = Asset {
                name: "fixture.exe".into(),
                size: 3,
                hash: String::new(),
                url: Url::parse(API).unwrap(),
            };
            assert_eq!(
                handle_check(automatic, Ok(Some(asset)), |_| Err("download failed")),
                Err("download failed")
            );
        }
    }

    #[test]
    fn reject_untrusted_or_mismatched_updates() {
        for u in [
            "http://github.com",
            "https://github.com.invalid",
            "https://github.com:444",
            "https://user@github.com",
        ] {
            assert!(!trusted(&Url::parse(u).unwrap()))
        }
        let name = "WIMD-Setup-v9.0.0-win-x64.exe";
        let mut v = json!({"tag_name":"v9.0.0","draft":false,"prerelease":false,"assets":[{"name":name,"size":3,"digest":format!("sha256:{:x}",Sha256::digest(b"abc")),"browser_download_url":format!("{REPO}/v9.0.0/{name}")}]});
        let a = parse(&v).unwrap().unwrap();
        assert!(valid(&a, b"abc"));
        assert!(!valid(&a, b"xyz"));
        assert!(!valid(&a, b"ab"));
        v["assets"][0]["digest"] = Value::Null;
        assert!(parse(&v).is_none());
        v["tag_name"] = json!("v1.9.5");
        assert!(parse(&v).unwrap().is_none());
        v["tag_name"] = json!("v2.1.0-beta");
        assert!(parse(&v).is_none());
    }
}
