// Windows: embeds the app icon (assets/eufyx.ico) as resource 1: Explorer, the taskbar and the window use it. Compiled
// with the Windows SDK's rc.exe (installed with the MSVC Build Tools) and handed to the linker as a .res. (macOS: the
// icon is the app bundle's, see macos/bundle.sh.)
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/eufyx.rc");
    println!("cargo:rerun-if-changed=assets/eufyx.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let Some(rc) = find_rc() else {
        println!("cargo:warning=rc.exe not found (Windows SDK): the exe is built without its icon");
        return;
    };
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("eufyx.res");
    let ok = Command::new(rc).args(["/nologo", "/fo"]).arg(&out).arg("assets/eufyx.rc").status().map(|s| s.success()).unwrap_or(false);
    if !ok {
        println!("cargo:warning=rc.exe failed: the exe is built without its icon");
        return;
    }
    println!("cargo:rustc-link-arg-bins={}", out.display());
}

fn find_rc() -> Option<PathBuf> {
    let arch = match std::env::var("CARGO_CFG_TARGET_ARCH").ok()?.as_str() { "aarch64" => "arm64", "x86" => "x86", _ => "x64" };
    let base = PathBuf::from(std::env::var("ProgramFiles(x86)").unwrap_or_else(|_| r"C:\Program Files (x86)".into())).join(r"Windows Kits\10\bin");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(&base).ok()?.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.join(arch).join("rc.exe").exists()).collect();
    versions.sort();
    versions.pop().map(|v| v.join(arch).join("rc.exe"))
}
