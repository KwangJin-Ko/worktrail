use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-env-changed=WORKTRAIL_APP_PUBKEY");
    println!("cargo:rerun-if-env-changed=WORKTRAIL_APP_SERVER");
    println!("cargo:rerun-if-env-changed=WORKTRAIL_WINDRES");
    println!("cargo:rerun-if-changed=assets/app.ico");
    println!("cargo:rustc-check-cfg=cfg(has_icon)");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    // The WebView2 loader is a DLL. It is carried inside the program and put on disk at the
    // start, so it must not be asked for before `main` runs: load it at its first use.
    println!("cargo:rustc-link-arg-bins=-Wl,--delayload=WebView2Loader.dll");

    // The icon of the program file (Explorer, taskbar): resource 1. Needs a resource compiler
    // (`WORKTRAIL_WINDRES`, set by scripts/build-windows-app.sh); without one the program has no icon.
    let Some(windres) = std::env::var_os("WORKTRAIL_WINDRES") else {
        println!("cargo:warning=WORKTRAIL_WINDRES is not set: the program is built without its icon");
        return;
    };
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let dir = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("assets");
    let rc = out.join("app.rc");
    std::fs::write(&rc, "1 ICON \"app.ico\"\n").unwrap();
    let obj = out.join("app-resource.o");
    let status = Command::new(windres).arg("-I").arg(&dir).arg("-O").arg("coff").arg("-i").arg(&rc).arg("-o").arg(&obj).status();
    match status {
        Ok(s) if s.success() => {
            println!("cargo:rustc-link-arg-bins={}", obj.display());
            println!("cargo:rustc-cfg=has_icon");
        }
        other => println!("cargo:warning=the icon was not built: {other:?}"),
    }
}
