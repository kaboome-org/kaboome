//! The MCP server from the installed app: `<app> mcp --dir <folder>` is `kb mcp`
//! without `kb` (#153), and the settings show how to add it to a client.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use kaboome_agent::mcp::{Server, allowed, set_allowed};
use kaboome_core::t;
use serde::Serialize;
use serde_json::json;
use tauri::State;

use crate::{AppState, Res, err, with_vault_wait};

/// Runs the server if the program was started with `mcp`, and returns when the
/// client is done. Otherwise `None`: the app starts as usual. Nothing of the app
/// (window, sync, reminders) runs meanwhile.
pub fn from_args(args: impl IntoIterator<Item = OsString>) -> Option<ExitCode> {
    let mut args = args.into_iter().skip(1);
    if args.next()? != "mcp" {
        return None;
    }
    Some(match serve(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            // The client shows it; stdout belongs to the protocol.
            eprintln!("Error: {e}");
            ExitCode::FAILURE
        }
    })
}

fn serve(mut args: impl Iterator<Item = OsString>) -> Res<()> {
    let (mut dir, mut proposals) = (None, false);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--dir") => dir = args.next().map(PathBuf::from),
            Some("--allow-proposals") => proposals = true,
            _ => return Err("usage: mcp --dir <folder> [--allow-proposals]".into()),
        }
    }
    let dir = dir.ok_or("usage: mcp --dir <folder> [--allow-proposals]")?;
    Server::new(std::path::absolute(dir).map_err(err)?, proposals)?
        .serve(std::io::stdin().lock(), std::io::stdout().lock())
        .map_err(err)
}

#[derive(Serialize)]
pub struct McpInfo {
    allowed: bool,
    /// For a terminal: adds Kaboome to Claude Code.
    claude: String,
    /// For the configuration file of Claude Desktop and most others.
    config: String,
    /// The app runs from a place that is gone later, so neither would keep working.
    temporary: bool,
}

/// Whether clients may read this folder, and how to add it to one.
#[tauri::command(async)]
pub fn mcp_info(state: State<AppState>, proposals: bool) -> Res<McpInfo> {
    let (allowed, folder) = with_vault_wait(&state, |v| {
        Ok((allowed(v), v.data_dir().parent().map(Path::to_path_buf).unwrap_or_default()))
    })?;
    let program = program().map_err(err)?;
    let mut args = vec!["mcp".to_owned(), "--dir".into(), folder.to_string_lossy().into_owned()];
    if proposals {
        args.push("--allow-proposals".into());
    }
    let temporary = is_temporary(&program);
    let program = program.to_string_lossy();
    Ok(McpInfo {
        allowed,
        claude: claude_command(&program, &args, cfg!(windows)),
        config: config(&program, &args),
        temporary,
    })
}

/// Allows or forbids MCP clients on this device. Allowing needs `consent`: the user
/// has just been told who then sees what, and agreed.
#[tauri::command(async)]
pub fn mcp_allow(state: State<AppState>, allow: bool, consent: bool) -> Res<()> {
    if allow && !consent {
        return Err(t!("app.mcpConsent"));
    }
    with_vault_wait(&state, |v| set_allowed(v, allow))
}

/// The program a client has to start. An AppImage runs from a mount that is gone
/// afterwards, so there it is the AppImage file. `$APPIMAGE` alone does not say that
/// it is ours: whatever another AppImage starts inherits it.
fn program() -> std::io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let var = |name| std::env::var_os(name).map(PathBuf::from);
    Ok(app_image(&exe, var("APPDIR"), var("APPIMAGE")).unwrap_or(exe))
}

fn app_image(exe: &Path, mount: Option<PathBuf>, file: Option<PathBuf>) -> Option<PathBuf> {
    mount.filter(|m| exe.starts_with(m)).and(file)
}

/// macOS runs a quarantined app from a random path, and the disk image is only
/// there until it is ejected.
fn is_temporary(program: &Path) -> bool {
    program.components().any(|c| c.as_os_str() == "AppTranslocation") || program.starts_with("/Volumes")
}

fn claude_command(program: &str, args: &[String], windows: bool) -> String {
    // PowerShell drops a bare `--` before it reaches a script such as `claude.ps1`.
    let (quote, dashes): (fn(&str) -> String, _) = if windows { (quote_windows, "\"--\"") } else { (quote_unix, "--") };
    let parts: Vec<String> = std::iter::once(program).chain(args.iter().map(String::as_str)).map(quote).collect();
    format!("claude mcp add --scope user kaboome {dashes} {}", parts.join(" "))
}

fn plain(s: &str, more: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c) || more.contains(c))
}

/// For sh, bash and zsh.
fn quote_unix(s: &str) -> String {
    if plain(s, "") { s.to_owned() } else { format!("'{}'", s.replace('\'', r"'\''")) }
}

/// For cmd and PowerShell. A path contains no `"` there. PowerShell expands `$` and
/// a backtick inside `"…"`; such a path gets its `'…'`, which cmd does not know.
fn quote_windows(s: &str) -> String {
    let path = s.trim_end_matches('\\');
    match () {
        () if plain(s, r":\") => s.to_owned(),
        () if s.contains(['$', '`']) => format!("'{}'", path.replace('\'', "''")),
        () => format!("\"{path}\""),
    }
}

fn config(program: &str, args: &[String]) -> String {
    let v = json!({ "mcpServers": { "kaboome": { "command": program, "args": args } } });
    serde_json::to_string_pretty(&v).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(dir: &str) -> Vec<String> {
        ["mcp", "--dir", dir].map(String::from).into()
    }

    #[test]
    fn the_app_starts_as_usual_without_mcp() {
        let run = |a: &[&str]| from_args(a.iter().map(OsString::from)).is_none();
        assert!(run(&["kaboome"]) && run(&["kaboome", "kaboome://open/x"]) && run(&["mcp"]));
    }

    #[test]
    fn the_command_survives_blanks_and_quotes() {
        assert_eq!(
            claude_command("/usr/bin/kaboome-desktop", &args("/home/me/Kaboome"), false),
            "claude mcp add --scope user kaboome -- /usr/bin/kaboome-desktop mcp --dir /home/me/Kaboome"
        );
        assert_eq!(
            claude_command("/Applications/My Apps/Kaboome", &args("/Users/me/Zoe's $x"), false),
            r"claude mcp add --scope user kaboome -- '/Applications/My Apps/Kaboome' mcp --dir '/Users/me/Zoe'\''s $x'"
        );
        assert_eq!(
            claude_command(r"C:\Users\A B\Kaboome\kaboome-desktop.exe", &args(r"D:\Kaboome"), true),
            r#"claude mcp add --scope user kaboome "--" "C:\Users\A B\Kaboome\kaboome-desktop.exe" mcp --dir D:\Kaboome"#
        );
        assert_eq!(quote_windows(r"C:\Zoe's $x"), r"'C:\Zoe''s $x'");
    }

    /// A shell must hand over exactly the arguments we mean.
    #[cfg(unix)]
    #[test]
    fn a_shell_reads_the_command_as_meant() {
        let (program, dir) = ("/a b/Kaboome", "/x/it's \"$HOME\" `id` \\ ü");
        let line = claude_command(program, &args(dir), false);
        let out = std::process::Command::new("sh")
            .args(["-c", &format!("claude() {{ printf '%s\\n' \"$@\"; }}; {line}")])
            .output()
            .unwrap();
        let got = String::from_utf8(out.stdout).unwrap();
        assert_eq!(
            got.lines().collect::<Vec<_>>(),
            ["mcp", "add", "--scope", "user", "kaboome", "--", program, "mcp", "--dir", dir]
        );
    }

    #[test]
    fn the_configuration_is_valid_json() {
        let v: serde_json::Value = serde_json::from_str(&config(r"C:\a b\k.exe", &args(r"C:\K"))).unwrap();
        assert_eq!(v["mcpServers"]["kaboome"]["command"], r"C:\a b\k.exe");
        assert_eq!(v["mcpServers"]["kaboome"]["args"], json!(["mcp", "--dir", r"C:\K"]));
    }

    #[test]
    fn an_app_image_is_started_by_its_file() {
        let (exe, file) = (Path::new("/tmp/.mount_K/usr/bin/kaboome-desktop"), PathBuf::from("/home/me/K.AppImage"));
        assert_eq!(app_image(exe, Some("/tmp/.mount_K".into()), Some(file.clone())), Some(file.clone()));
        assert_eq!(app_image(exe, Some("/tmp/.mount_other".into()), Some(file.clone())), None, "another AppImage's");
        assert_eq!(app_image(exe, None, Some(file)), None);
    }

    #[test]
    fn temporary_places_on_macos_are_noticed() {
        let at = |p: &str| is_temporary(Path::new(p));
        assert!(at("/private/var/folders/x/T/AppTranslocation/1/d/Kaboome.app/Contents/MacOS/kaboome-desktop"));
        assert!(at("/Volumes/Kaboome/Kaboome.app/Contents/MacOS/kaboome-desktop"));
        assert!(!at("/Applications/Kaboome.app/Contents/MacOS/kaboome-desktop"));
    }
}
