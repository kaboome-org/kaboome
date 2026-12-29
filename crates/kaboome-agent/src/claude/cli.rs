//! Finding the CLI and asking who is signed in.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Serialize;
use serde_json::Value;

/// What the assistant needs next, for the chat to show the matching help.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    SignedIn,
    SignedOut,
    /// No Claude Code on this computer, or not where the user said.
    Missing,
}

/// The CLI: where the user said, else on `PATH` and where its installers put it.
pub fn find(chosen: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = chosen {
        return p.is_file().then(|| p.to_owned());
    }
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    candidates(
        cfg!(windows),
        env(if cfg!(windows) { "USERPROFILE" } else { "HOME" }),
        env("APPDATA"),
        std::env::var_os("PATH"),
    )
    .into_iter()
    .find(|p| p.is_file())
}

fn candidates(windows: bool, home: Option<PathBuf>, app_data: Option<PathBuf>, path: Option<OsString>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = path.as_deref().map(|p| std::env::split_paths(p).collect()).unwrap_or_default();
    // Apps started from the Dock or Start menu get a short PATH; add the usual places.
    if let Some(home) = home {
        dirs.push(home.join(".local").join("bin"));
        dirs.push(home.join(".claude").join("local"));
    }
    if windows {
        dirs.extend(app_data.map(|d| d.join("npm")));
    } else {
        dirs.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].map(PathBuf::from));
    }
    let names: &[&str] = if windows { &["claude.exe", "claude.cmd"] } else { &["claude"] };
    dirs.iter().filter(|d| d.is_absolute()).flat_map(|d| names.iter().map(move |n| d.join(n))).collect()
}

/// Runs `claude auth status`. It reads what the CLI has stored and prints whether
/// somebody is signed in; whether the sign-in still works shows at the next turn.
pub fn status(chosen: Option<&Path>) -> Status {
    let Some(cli) = find(chosen) else { return Status::Missing };
    let Ok(out) = command(&cli).args(["auth", "status"]).stdin(Stdio::null()).output() else { return Status::Missing };
    // Exit code 1 when signed out, with the same JSON.
    match serde_json::from_slice::<Value>(&out.stdout) {
        Ok(v) if v["loggedIn"] == true => Status::SignedIn,
        _ => Status::SignedOut,
    }
}

/// The CLI without telemetry and update checks, and without a console window.
pub(super) fn command(cli: &Path) -> Command {
    let mut cmd = Command::new(cli);
    for (name, _) in std::env::vars_os().filter(|(name, _)| changes_the_cli(&name.to_string_lossy())) {
        cmd.env_remove(name);
    }
    cmd.env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Inherited variables that would send the data somewhere else than the user agreed
/// to (`ANTHROPIC_BASE_URL`, `CLAUDE_CODE_USE_BEDROCK` …), use another account than the
/// one signed in (`ANTHROPIC_API_KEY`), or change the CLI in other ways. Where its
/// sign-in lies stays, and so do the usual proxy variables.
fn changes_the_cli(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    (name.starts_with("ANTHROPIC_") || name.starts_with("CLAUDE") || name == "NODE_OPTIONS")
        && name != "CLAUDE_CONFIG_DIR"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variables_that_redirect_the_cli_are_known() {
        for name in [
            "ANTHROPIC_BASE_URL",
            "anthropic_base_url",
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_CUSTOM_HEADERS",
            "CLAUDE_CODE_USE_BEDROCK",
            "CLAUDE_CODE_USE_VERTEX",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "CLAUDECODE",
            "NODE_OPTIONS",
        ] {
            assert!(changes_the_cli(name), "{name}");
        }
        for name in ["CLAUDE_CONFIG_DIR", "HTTPS_PROXY", "NODE_EXTRA_CA_CERTS", "PATH", "HOME"] {
            assert!(!changes_the_cli(name), "{name}");
        }
    }

    #[test]
    fn looks_on_the_path_first_and_where_the_installers_put_it() {
        let path = std::env::join_paths(["/home/a/tools", "relative"]).unwrap();
        let c = candidates(false, Some("/home/a".into()), None, Some(path));
        assert_eq!(c[0], Path::new("/home/a/tools/claude"));
        assert!(c.contains(&PathBuf::from("/home/a/.local/bin/claude")));
        assert!(c.contains(&PathBuf::from("/opt/homebrew/bin/claude")));
        assert!(!c.iter().any(|p| p.starts_with("relative")), "never from the current directory");
    }

    #[test]
    fn a_chosen_path_that_is_gone_is_missing() {
        assert_eq!(find(Some(Path::new("/nonexistent/claude"))), None);
        assert_eq!(status(Some(Path::new("/nonexistent/claude"))), Status::Missing);
    }
}
