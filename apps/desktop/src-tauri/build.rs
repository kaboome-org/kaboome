//! Builds the OAuth clients into the app:
//! - Google: `$KABOOME_GOOGLE_CLIENT`, else the `client_secret_*.json` in the
//!   repository root. Without one, the app asks for the file at the first sign-in
//!   (or finds it in the Kaboome folder or next to the program, see `client_dirs`).
//! - Microsoft (Outlook): `$KABOOME_OUTLOOK_CLIENT` (a file, or just the client
//!   ID), else an `outlook_client*.json` (`{"client_id": …, "tenant": …}`) in the
//!   repository root. Without one, the app asks for the file like for Google.
//!
//! And the commit of a nightly, see `commit`.

use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    println!("cargo:rerun-if-changed={}", root.display());
    root
}

fn find(prefix: &str) -> Option<PathBuf> {
    std::fs::read_dir(root())
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .find(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(prefix) && n.ends_with(".json")))
}

fn read(p: &Path) -> Vec<u8> {
    println!("cargo:rerun-if-changed={}", p.display());
    std::fs::read(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn google() -> Vec<u8> {
    println!("cargo:rerun-if-env-changed=KABOOME_GOOGLE_CLIENT");
    match std::env::var_os("KABOOME_GOOGLE_CLIENT").map(PathBuf::from).or_else(|| find("client_secret_")) {
        Some(p) => read(&p),
        None => Vec::new(),
    }
}

fn outlook() -> Vec<u8> {
    println!("cargo:rerun-if-env-changed=KABOOME_OUTLOOK_CLIENT");
    if let Some(v) = std::env::var_os("KABOOME_OUTLOOK_CLIENT") {
        let p = PathBuf::from(&v);
        if p.is_file() {
            return read(&p);
        }
        // Just the client ID (not a secret: public client).
        return format!("{{\"client_id\": \"{}\"}}", v.to_string_lossy().trim().replace(['"', '\\'], "")).into_bytes();
    }
    find("outlook_client").map(|p| read(&p)).unwrap_or_default()
}

/// The short commit of an automatic build ("nightly"), which has the version of the release before
/// it. Empty for a release (built from a tag) and for a build of one's own. GitHub sets both variables.
fn commit() -> String {
    println!("cargo:rerun-if-env-changed=GITHUB_SHA");
    println!("cargo:rerun-if-env-changed=GITHUB_REF_TYPE");
    let sha = std::env::var("GITHUB_SHA").unwrap_or_default();
    let release = std::env::var("GITHUB_REF_TYPE").is_ok_and(|t| t == "tag");
    let ok = !release && sha.len() >= 7 && sha.bytes().all(|b| b.is_ascii_hexdigit());
    if ok { sha[..7].to_owned() } else { String::new() }
}

fn main() {
    println!("cargo:rustc-env=KABOOME_COMMIT={}", commit());
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    std::fs::write(out.join("google_client.json"), google()).expect("google_client.json schreiben");
    std::fs::write(out.join("outlook_client.json"), outlook()).expect("outlook_client.json schreiben");
    tauri_build::build()
}
