//! Finding and starting a local Ollama, so the app can offer "Start Ollama"
//! instead of asking people to open a terminal.
//!
//! Where the installers put it:
//! - Windows (x64 and ARM64): `%LOCALAPPDATA%\Programs\Ollama\ollama app.exe`, the
//!   tray app that runs the server; normally started at sign-in, gone once quit.
//! - macOS: `Ollama.app` in `/Applications` (or `~/Applications`), or Homebrew's CLI.
//! - Linux: the `ollama` CLI, usually run as a systemd service.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::Ollama;

/// How a found Ollama is started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Launcher {
    /// The desktop app (Windows tray app, macOS Ollama.app); it starts the server.
    App(PathBuf),
    /// Only the command line program: `ollama serve`.
    Cli(PathBuf),
}

/// What the assistant needs next, for the chat to show the matching help.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum OllamaState {
    /// Answers.
    Running,
    /// Installed, but nothing answers: it can be started.
    Stopped,
    /// Not found on this computer.
    Missing,
}

/// Running, stopped or missing.
pub fn state(ollama: &Ollama) -> OllamaState {
    if ollama.running() {
        OllamaState::Running
    } else if find().is_some() {
        OllamaState::Stopped
    } else {
        OllamaState::Missing
    }
}

/// The installed Ollama, if any.
pub fn find() -> Option<Launcher> {
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    candidates(cfg!(windows), cfg!(target_os = "macos"), env("LOCALAPPDATA"), env("HOME"), std::env::var_os("PATH"))
        .into_iter()
        .find(|l| match l {
            Launcher::App(p) | Launcher::Cli(p) => p.exists(),
        })
}

/// Places to look, best first (the desktop app before the bare CLI).
fn candidates(
    windows: bool,
    macos: bool,
    local_app_data: Option<PathBuf>,
    home: Option<PathBuf>,
    path: Option<std::ffi::OsString>,
) -> Vec<Launcher> {
    let mut out = Vec::new();
    let exe = if windows { "ollama.exe" } else { "ollama" };
    if let Some(dir) = local_app_data.filter(|_| windows) {
        let dir = dir.join("Programs").join("Ollama");
        out.push(Launcher::App(dir.join("ollama app.exe")));
        out.push(Launcher::Cli(dir.join(exe)));
    }
    if macos {
        out.push(Launcher::App(PathBuf::from("/Applications/Ollama.app")));
        if let Some(home) = &home {
            out.push(Launcher::App(home.join("Applications").join("Ollama.app")));
        }
    }
    // Apps started from the Dock or Start menu get a short PATH; add the usual places.
    let mut dirs: Vec<PathBuf> = path.as_deref().map(|p| std::env::split_paths(p).collect()).unwrap_or_default();
    if !windows {
        dirs.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].map(PathBuf::from));
    }
    for d in dirs {
        let l = Launcher::Cli(d.join(exe));
        if !out.contains(&l) {
            out.push(l);
        }
    }
    out
}

/// Starts Ollama in the background and waits until it answers (at most `wait`).
pub fn start(ollama: &Ollama, wait: Duration) -> OllamaState {
    if ollama.running() {
        return OllamaState::Running;
    }
    let Some(launcher) = find() else { return OllamaState::Missing };
    if spawn(&launcher).is_err() {
        return OllamaState::Stopped;
    }
    let until = Instant::now() + wait;
    while Instant::now() < until {
        std::thread::sleep(Duration::from_millis(500));
        if ollama.running() {
            return OllamaState::Running;
        }
    }
    OllamaState::Stopped
}

fn spawn(launcher: &Launcher) -> std::io::Result<()> {
    let mut cmd = match launcher {
        #[cfg(target_os = "macos")]
        Launcher::App(app) => {
            let mut c = Command::new("/usr/bin/open");
            c.arg("-a").arg(app);
            c
        }
        #[cfg(not(target_os = "macos"))]
        Launcher::App(app) => Command::new(app),
        Launcher::Cli(cli) => {
            let mut c = Command::new(cli);
            c.arg("serve");
            c
        }
    };
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if let Some(dir) = launcher_dir(launcher) {
        cmd.current_dir(dir);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        cmd.creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS);
    }
    cmd.spawn().map(drop)
}

fn launcher_dir(l: &Launcher) -> Option<&Path> {
    match l {
        Launcher::App(p) | Launcher::Cli(p) => p.parent().filter(|d| d.is_dir()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_looks_for_the_tray_app_first() {
        let c = candidates(true, false, Some(PathBuf::from(r"C:\Users\a\AppData\Local")), None, None);
        let dir = PathBuf::from(r"C:\Users\a\AppData\Local").join("Programs").join("Ollama");
        assert_eq!(c[0], Launcher::App(dir.join("ollama app.exe")));
        assert_eq!(c[1], Launcher::Cli(dir.join("ollama.exe")));
    }

    #[test]
    fn macos_prefers_the_app_and_knows_homebrew() {
        let c = candidates(false, true, None, Some(PathBuf::from("/Users/a")), None);
        assert_eq!(c[0], Launcher::App(PathBuf::from("/Applications/Ollama.app")));
        assert!(c.contains(&Launcher::Cli(PathBuf::from("/opt/homebrew/bin/ollama"))));
    }

    #[test]
    fn path_is_searched_without_duplicates() {
        let path = std::env::join_paths(["/usr/local/bin", "/home/a/bin"]).unwrap();
        let c = candidates(false, false, None, None, Some(path));
        let n = c.iter().filter(|l| **l == Launcher::Cli(PathBuf::from("/usr/local/bin/ollama"))).count();
        assert_eq!(n, 1);
        assert!(c.contains(&Launcher::Cli(PathBuf::from("/home/a/bin/ollama"))));
    }
}
