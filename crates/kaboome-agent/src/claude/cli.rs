//! Finding the CLI, asking which version it is and who is signed in.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::sync::mpsc::channel;
use std::time::{Duration, SystemTime};

use serde::Serialize;
use serde_json::Value;

/// `2.1.295`
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u32, pub u32, pub u32);

/// The oldest Claude Code a turn is started with. 2.1.259 is the first to know every option
/// (`arguments` in `turn`), but only since this one do `--tools` and `--restricted` also
/// cover built-in tools that register after the start, when [`super::turn`] has already
/// looked at the list.
pub const REQUIRED: Version = Version(2, 1, 295);

/// How long `claude --version` may take: the first start after an update is slow.
const VERSION_TIMEOUT: Duration = Duration::from_secs(10);

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

impl Version {
    /// From what `claude --version` prints: `2.1.358 (Claude Code)`.
    fn parse(output: &str) -> Option<Self> {
        output.lines().find_map(|line| {
            let mut parts = line.split_whitespace().next()?.splitn(3, '.');
            let (major, minor, rest) = (parts.next()?, parts.next()?, parts.next()?);
            let patch = rest.split(|c: char| !c.is_ascii_digit()).next()?;
            Some(Version(major.parse().ok()?, minor.parse().ok()?, patch.parse().ok()?))
        })
    }
}

/// What the assistant needs next, for the chat to show the matching help.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    SignedIn,
    SignedOut,
    /// Older than [`REQUIRED`].
    Outdated,
    /// It does not say which version it is, so it is not used either.
    Unknown,
    /// No Claude Code on this computer, or not where the user said.
    Missing,
}

/// Which program is used, for the help to name it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Info {
    pub path: String,
    /// `None`: it did not say.
    pub version: Option<String>,
    pub required: String,
    /// The user entered the path.
    pub chosen: bool,
}

/// The CLI: where the user said, else the newest on `PATH` and where its installers put
/// it. The first one is not enough: an old `claude.cmd` of npm may hide a newer install.
///
/// This may start every `claude` there is and wait for it: never call it with the vault
/// locked. The one found is kept while it stays as it is, if it is new enough, so that
/// others that are slow or broken do not hold up every message.
pub fn find(chosen: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = chosen {
        return p.is_file().then(|| p.to_owned());
    }
    static PICKED: Mutex<Option<PathBuf>> = Mutex::new(None);
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    pick(&PICKED, || {
        candidates(
            cfg!(windows),
            env(if cfg!(windows) { "USERPROFILE" } else { "HOME" }),
            env("APPDATA"),
            std::env::var_os("PATH"),
        )
    })
}

fn pick(picked: &Mutex<Option<PathBuf>>, candidates: impl FnOnce() -> Vec<PathBuf>) -> Option<PathBuf> {
    let last = || picked.lock().unwrap_or_else(|e| e.into_inner());
    let kept = last().clone();
    if let Some(p) = kept.filter(|p| known(p).is_some()) {
        return Some(p);
    }
    let found = newest_of(candidates());
    *last() = found.clone().filter(|p| known(p).is_some());
    found
}

/// The newest program of these that exists; the first of several equal ones, and one that
/// does not tell its version only if none does.
fn newest_of(candidates: Vec<PathBuf>) -> Option<PathBuf> {
    let mut seen = Vec::new();
    let mut found: Vec<PathBuf> = Vec::new();
    for p in candidates.into_iter().filter(|p| p.is_file()) {
        // The same one again, by another way.
        let real = p.canonicalize().unwrap_or_else(|_| p.clone());
        if !seen.contains(&real) {
            seen.push(real);
            found.push(p);
        }
    }
    if found.len() < 2 {
        return found.pop();
    }
    let versions: Vec<Option<Version>> = std::thread::scope(|s| {
        let asked: Vec<_> = found.iter().map(|p| s.spawn(|| version(p))).collect();
        asked.into_iter().map(|a| a.join().unwrap_or(None)).collect()
    });
    // `max_by_key` takes the last of equal ones.
    found.into_iter().zip(versions).rev().max_by_key(|(_, v)| *v).map(|(p, _)| p)
}

/// Versions that are new enough, by path, size and time of the file.
type Known = HashMap<(PathBuf, u64, Option<SystemTime>), Version>;
static KNOWN: Mutex<Option<Known>> = Mutex::new(None);

fn known_key(cli: &Path) -> Option<(PathBuf, u64, Option<SystemTime>)> {
    let meta = std::fs::metadata(cli).ok()?;
    Some((cli.to_owned(), meta.len(), meta.modified().ok()))
}

/// The version `cli` said before, without asking.
fn known(cli: &Path) -> Option<Version> {
    let key = known_key(cli)?;
    KNOWN.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(&key).copied()
}

/// What `claude --version` says; `None` if nothing usable, or not in time. A version that is
/// new enough is remembered until the file changes. One that is not is asked again: npm
/// updates the program behind `claude.cmd` without touching that file.
pub fn version(cli: &Path) -> Option<Version> {
    if let Some(v) = known(cli) {
        return Some(v);
    }
    let key = known_key(cli)?;
    let v = ask_version(cli, VERSION_TIMEOUT)?;
    if v >= REQUIRED {
        KNOWN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().insert(key, v);
    }
    Some(v)
}

fn ask_version(cli: &Path, timeout: Duration) -> Option<Version> {
    let mut child =
        command(cli).arg("--version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let out = child.stdout.take()?;
    let _child = Kill(child);
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = out.take(4096).read_to_end(&mut text);
        let _ = tx.send(text);
    });
    Version::parse(&String::from_utf8_lossy(&rx.recv_timeout(timeout).ok()?))
}

/// Ends the CLI with whatever waits for it, however that ends.
pub(super) struct Kill(pub(super) Child);

impl Drop for Kill {
    fn drop(&mut self) {
        // `claude.cmd` is only a wrapper: end what it started as well.
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let _ = std::process::Command::new("taskkill")
                .args(["/T", "/F", "/PID", &self.0.id().to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW)
                .status();
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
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

/// Whether Claude can answer, and with which program. The version comes first: an old CLI
/// may not even know how to say who is signed in.
pub fn status(chosen: Option<&Path>) -> (Status, Option<Info>) {
    let Some(cli) = find(chosen) else { return (Status::Missing, None) };
    let version = version(&cli);
    let info = Info {
        path: cli.display().to_string(),
        version: version.map(|v| v.to_string()),
        required: REQUIRED.to_string(),
        chosen: chosen.is_some(),
    };
    let status = match version {
        None => Status::Unknown,
        Some(v) if v < REQUIRED => Status::Outdated,
        Some(_) => signed_in(&cli),
    };
    (status, Some(info))
}

/// Runs `claude auth status`. It reads what the CLI has stored and prints whether
/// somebody is signed in; whether the sign-in still works shows at the next turn.
fn signed_in(cli: &Path) -> Status {
    let Ok(out) = command(cli).args(["auth", "status"]).stdin(Stdio::null()).output() else { return Status::Missing };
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
        assert_eq!(status(Some(Path::new("/nonexistent/claude"))), (Status::Missing, None));
    }

    #[test]
    fn versions_are_read_and_compared_as_numbers() {
        assert_eq!(Version::parse("2.1.358 (Claude Code)\n"), Some(Version(2, 1, 358)));
        assert_eq!(Version::parse("note: something\r\n1.0.44-beta.2 (Claude Code)\r\n"), Some(Version(1, 0, 44)));
        for none in ["", "claude", "2.1", "v2.1.3", "2.x.1", "2.1.99999999999"] {
            assert_eq!(Version::parse(none), None, "{none:?}");
        }
        assert!(Version(2, 1, 1000) > REQUIRED && Version(2, 1, 99) < REQUIRED && Version(10, 0, 0) > REQUIRED);
        assert_eq!(REQUIRED.to_string(), "2.1.295");
    }

    #[test]
    fn windows_knows_both_installers() {
        let c = candidates(true, Some("/u".into()), Some("/u/roaming".into()), None);
        assert!(c.contains(&PathBuf::from("/u/.local/bin/claude.exe")), "the installer's");
        assert!(c.contains(&PathBuf::from("/u/roaming/npm/claude.cmd")), "npm's");
    }

    #[cfg(unix)]
    mod programs {
        use super::*;
        use kaboome_core::crypto::{AwsLc, CryptoProvider};

        /// A folder with programs that answer `--version` with a script of their own.
        struct Bin(PathBuf);

        impl Bin {
            fn new() -> Self {
                let mut b = [0u8; 8];
                AwsLc.random(&mut b).unwrap();
                let d = std::env::temp_dir().join(format!("kaboome-cli-test-{:x}", u64::from_ne_bytes(b)));
                std::fs::create_dir_all(&d).unwrap();
                Bin(d)
            }

            /// Written by another process, see `fake` in `tests/claude.rs`.
            fn add(&self, name: &str, body: &str) -> PathBuf {
                let p = self.0.join(name);
                let script = format!("#!/bin/sh\n{body}\n");
                let done = Command::new("sh")
                    .args(["-c", "printf %s \"$1\" > \"$0\" && chmod 755 \"$0\""])
                    .arg(&p)
                    .arg(script)
                    .status();
                assert!(done.unwrap().success());
                p
            }
        }

        impl Drop for Bin {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        #[test]
        fn the_newest_program_is_used_not_the_first() {
            let d = Bin::new();
            let old = d.add("npm", "echo '1.0.44 (Claude Code)'");
            let silent = d.add("silent", "exit 1");
            let new = d.add("native", "echo '2.1.358 (Claude Code)'");
            let same = d.add("same", "echo '2.1.358 (Claude Code)'");
            let gone = d.0.join("gone");
            let newest = |list: &[&PathBuf]| newest_of(list.iter().map(|p| (*p).clone()).collect());
            assert_eq!(newest(&[&gone, &old, &silent, &new, &same]), Some(new.clone()));
            assert_eq!(newest(&[&silent, &old]), Some(old.clone()), "one that says its version comes first");
            assert_eq!(newest(&[&gone]), None);
            // The only one is taken without asking it.
            assert_eq!(newest(&[&silent]), Some(silent.clone()));
        }

        #[test]
        fn the_program_found_is_kept_while_it_is_good() {
            let d = Bin::new();
            // Each notes how often it was asked.
            let count = |name: &str| std::fs::read_to_string(d.0.join(name)).unwrap_or_default().lines().count();
            let body =
                |n: &str, version: &str| format!("echo x >> \"$(dirname \"$0\")/{n}\"; echo '{version} (Claude Code)'");
            let old = d.add("old", &body("old-asked", "1.0.44"));
            let new = d.add("new", &body("new-asked", "2.1.358"));
            let picked = Mutex::new(None);
            let find = || pick(&picked, || vec![old.clone(), new.clone()]);
            assert_eq!((find(), find(), find()), (Some(new.clone()), Some(new.clone()), Some(new.clone())));
            assert_eq!((count("old-asked"), count("new-asked")), (1, 1), "others do not hold up every message");
            // Replaced by an old one: looked for again, and an old one is not kept. Of another
            // length, as the file's time may be the same: both are written within one tick.
            d.add("new", &body("new-asked", "2.1.99"));
            assert_eq!((find(), find()), (Some(new.clone()), Some(new.clone())));
            assert_eq!(count("old-asked"), 3);
        }

        #[test]
        fn a_program_that_hangs_is_given_up_on() {
            let d = Bin::new();
            let start = std::time::Instant::now();
            assert_eq!(ask_version(&d.add("claude", "exec sleep 30"), Duration::from_millis(200)), None);
            assert!(start.elapsed() < Duration::from_secs(10));
        }

        #[test]
        fn an_update_behind_the_same_file_is_noticed() {
            let d = Bin::new();
            // Like npm's `claude.cmd`: the file stays, what it starts changes.
            let cli = d.add("claude", "cat \"$(dirname \"$0\")/version\"");
            std::fs::write(d.0.join("version"), "2.1.258 (Claude Code)").unwrap();
            assert_eq!(version(&cli), Some(Version(2, 1, 258)));
            std::fs::write(d.0.join("version"), "2.1.358 (Claude Code)").unwrap();
            assert_eq!(version(&cli), Some(Version(2, 1, 358)));
        }
    }
}
