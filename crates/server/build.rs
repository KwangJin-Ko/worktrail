//! Embeds the built web UI (`web/dist`) into the binary.
//!
//! Generates `$OUT_DIR/embedded_web.rs` with one `include_bytes!` per file. The folder may
//! be missing (UI not built yet): the list is then empty and the server shows a plain
//! fallback page. No third-party crates are needed for this.

use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

fn collect(dir: &Path, base: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(read) = fs::read_dir(dir) else { return };
    for entry in read.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, base, out);
        } else if let Ok(rel) = path.strip_prefix(base) {
            let rel = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            out.push((rel, path));
        }
    }
}

/// FNV-1a, enough for an ETag.
fn fnv1a(data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in data {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let web = manifest.join("../../web");
    let dist = web.join("dist");
    let mut files = Vec::new();
    if dist.is_dir() {
        collect(&dist, &dist, &mut files);
        println!("cargo:rerun-if-changed={}", dist.display());
    } else if web.is_dir() {
        // Re-run when `web/dist` appears.
        println!("cargo:rerun-if-changed={}", web.display());
    }
    println!("cargo:rerun-if-changed=build.rs");
    // `sqlx::migrate!` embeds the folder at compile time; a new migration file must trigger a rebuild.
    println!("cargo:rerun-if-changed=migrations");
    files.sort();

    let mut code = String::from("pub static EMBEDDED: &[(&str, &[u8], &str)] = &[\n");
    for (rel, path) in &files {
        let Ok(bytes) = fs::read(path) else { continue };
        let abs = path.canonicalize().unwrap_or_else(|_| path.clone());
        writeln!(
            code,
            "    ({:?}, include_bytes!({:?}), \"\\\"{:016x}\\\"\"),",
            rel,
            abs.display().to_string(),
            fnv1a(&bytes)
        )
        .unwrap();
    }
    code.push_str("];\n");
    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("embedded_web.rs");
    fs::write(out, code).unwrap();
}
