//! Windows Search and Explorer extract RT_GROUP_ICON from the executable
//! without ever running the application's window initialization.
use std::{env, fs, path::PathBuf, process::Command};

fn resource_compiler() -> PathBuf {
    if let Some(rc) = env::var_os("RC") {
        return rc.into();
    }
    let kits = env::var_os("WindowsSdkDir").map(PathBuf::from).or_else(|| {
        env::var_os("ProgramFiles(x86)").map(|dir| PathBuf::from(dir).join("Windows Kits/10"))
    });
    let Some(versions) = kits.and_then(|root| fs::read_dir(root.join("bin")).ok()) else {
        return "rc.exe".into();
    };
    versions
        .flatten()
        .map(|entry| entry.path().join("x64/rc.exe"))
        .filter(|path| path.is_file())
        .max()
        .unwrap_or_else(|| "rc.exe".into())
}

fn main() {
    println!("cargo:rerun-if-changed=../assets/app.ico");
    println!("cargo:rerun-if-env-changed=RC");
    println!("cargo:rerun-if-env-changed=WindowsSdkDir");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    // Keep the resource script ASCII even when the checkout path is Chinese.
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::copy("../assets/app.ico", out.join("app.ico")).unwrap();
    fs::write(out.join("app.rc"), "1 ICON \"app.ico\"\r\n").unwrap();
    let result = Command::new(resource_compiler())
        .current_dir(&out)
        .args(["/nologo", "/fo", "app.res", "app.rc"])
        .status()
        .expect("Install Windows SDK or set RC to the path of rc.exe");
    assert!(result.success(), "Windows icon compilation failed");
    println!(
        "cargo:rustc-link-arg-bin=wimd-native-probe={}",
        out.join("app.res").display()
    );
}
