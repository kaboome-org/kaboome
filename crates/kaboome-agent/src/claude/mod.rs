//! Claude through the Claude Code CLI: an explicit opt-in that leaves this computer.
//!
//! The CLI runs as a subprocess, one per turn, and talks JSON lines over stdin and
//! stdout. Kaboome's assistant tools are an MCP server inside this process, reached
//! over the same two pipes: no port, no second program. What keeps "the assistant
//! only proposes" true with a program that could normally run commands:
//!
//! - `--tools=` takes away every built-in tool, `--strict-mcp-config` every other MCP
//!   server (also the user's claude.ai connectors), `--allowedTools` lists ours by name.
//! - `--restricted` ignores the user's settings (hooks, permissions) and keeps file
//!   mentions (`@path` in a calendar entry!) inside the working directory, which is
//!   a new, empty one for every turn. A CLI older than [`REQUIRED`] is refused.
//! - Before the model gets to see anything of a turn's tools, the CLI reports the
//!   tools it has. One that is not ours ends the turn ([`only_our_tools`]).
//! - The system prompt goes through stdin, not the command line, where every program
//!   on the computer could read it. The CLI saves no transcript.
//!
//! Credentials are the CLI's business: it stores and refreshes them. Kaboome neither
//! reads nor stores nor logs them.

mod cli;
mod login;
mod turn;

pub use cli::{Info, REQUIRED, Status, Version, find, status, version};
pub use login::Login;
pub use turn::ClaudeBackend;

/// The error of a turn when nobody is signed in (or no longer): the app then offers
/// the sign-in instead of showing it.
pub const SIGNED_OUT: &str = "claude-signed-out";

/// What the user can choose: the CLI's names for the latest model of each size.
pub const MODELS: [&str; 4] = ["default", "opus", "sonnet", "haiku"];
