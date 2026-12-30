//! Desktop entry point; the app itself is in `lib.rs` (shared with Android).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::process::ExitCode;

fn main() -> ExitCode {
    // An MCP client started us: no window (see `mcp.rs`).
    if let Some(code) = kaboome_desktop_lib::mcp_from_args(std::env::args_os()) {
        return code;
    }
    kaboome_desktop_lib::run();
    ExitCode::SUCCESS
}
