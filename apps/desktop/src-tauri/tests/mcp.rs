//! The built app as an MCP server, the way a client starts it.
#![cfg(desktop)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use kaboome_core::vault::Vault;
use serde_json::{Value, json};

fn folder(name: &str) -> (PathBuf, Vault) {
    let dir = std::env::temp_dir().join(format!("kaboome-app-mcp-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let v = Vault::init(&dir).unwrap();
    (dir, v)
}

/// Without a display: a window would fail.
fn run(dir: &Path, input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_kaboome-desktop"))
        .args(["mcp", "--dir"])
        .arg(dir)
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("KABOOME_DIR")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Refused without consent, it may be gone before it reads.
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    child.wait_with_output().unwrap()
}

#[test]
fn the_app_serves_mcp_without_a_window() {
    let (dir, v) = folder("serve");
    kaboome_agent::mcp::set_allowed(&v, true).unwrap();
    let ask = |id: u64, method: &str, params: Value| {
        json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string() + "\n"
    };
    let input = ask(1, "initialize", json!({ "protocolVersion": "2025-11-25" }))
        + &ask(2, "tools/call", json!({ "name": "list_tasks", "arguments": {} }))
        + &ask(
            3,
            "tools/call",
            json!({ "name": "propose_new_task", "arguments": { "title": "X", "duration_minutes": 30 } }),
        );
    let out = run(&dir, &input);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let answers: Vec<Value> =
        String::from_utf8(out.stdout).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(answers.len(), 3);
    assert_eq!(answers[0]["result"]["serverInfo"]["name"], "kaboome");
    assert_eq!(answers[1]["result"]["isError"], false);
    assert_eq!(answers[2]["error"]["code"], -32602, "only reads");
    assert!(v.review().unwrap().is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn without_consent_it_says_where_to_give_it() {
    let (dir, _v) = folder("refuse");
    let out = run(&dir, "");
    assert!(!out.status.success() && out.stdout.is_empty());
    let error = String::from_utf8(out.stderr).unwrap();
    assert!(error.contains("settings"), "{error}");
    let _ = std::fs::remove_dir_all(dir);
}
