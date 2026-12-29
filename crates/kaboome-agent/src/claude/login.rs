//! Signing in through `claude auth login`.
//!
//! The CLI opens the browser, prints the address and then waits: either the browser
//! comes back to it by itself, or the user pastes the code the page shows. The code
//! goes from the text field to the CLI's stdin and nowhere else.

use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use kaboome_core::t;

use super::cli::command;

/// Where the sign-in page may be. Anything else the CLI prints is not opened.
const HOSTS: [&str; 5] =
    ["claude.ai", "claude.com", "console.anthropic.com", "platform.claude.com", "auth.anthropic.com"];

/// A sign-in under way. Dropping it cancels it.
pub struct Login {
    child: Child,
    stdin: Option<ChildStdin>,
    pub url: String,
}

impl Login {
    /// Starts the sign-in and waits until the CLI says where to go.
    pub fn start(cli: &Path) -> Result<Self, String> {
        let mut child = command(cli)
            .args(["auth", "login", "--claudeai"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| t!("agent.claudeStart", error = e))?;
        let stdin = child.stdin.take();
        let out = child.stdout.take();
        let mut login = Login { child, stdin, url: String::new() };
        let lines = read_lines(out.ok_or_else(|| t!("agent.claudeLogin"))?);
        let until = Instant::now() + Duration::from_secs(30);
        while let Ok(line) = lines.recv_timeout(until.saturating_duration_since(Instant::now())) {
            if let Some(url) = sign_in_url(&line) {
                login.url = url;
                // Keep reading, so the CLI never blocks on a full pipe.
                std::thread::spawn(move || for _ in lines {});
                return Ok(login);
            }
        }
        Err(t!("agent.claudeLogin"))
    }

    /// Hands over the code the user pasted.
    pub fn submit(&mut self, code: &str) -> Result<(), String> {
        let code = code.trim();
        if code.is_empty() || code.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err(t!("agent.claudeCode"));
        }
        let stdin = self.stdin.as_mut().ok_or_else(|| t!("agent.claudeLogin"))?;
        writeln!(stdin, "{code}").and_then(|()| stdin.flush()).map_err(|_| t!("agent.claudeLogin"))
    }

    /// `None` while it goes on, then whether it worked. What the CLI says about a
    /// failure is not passed on: it might repeat the code.
    pub fn finished(&mut self) -> Option<Result<(), String>> {
        match self.child.try_wait() {
            Ok(None) => None,
            Ok(Some(s)) if s.success() => Some(Ok(())),
            _ => Some(Err(t!("agent.claudeCode"))),
        }
    }
}

impl Drop for Login {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Lines as they come, also when the last one (the prompt for the code) has no end.
fn read_lines(mut out: impl Read + Send + 'static) -> Receiver<String> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let (mut buf, mut chunk) = (Vec::new(), [0u8; 1024]);
        while let Ok(n @ 1..) = out.read(&mut chunk) {
            buf.extend_from_slice(&chunk[..n]);
            while let Some(end) = buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = buf.drain(..=end).collect();
                if tx.send(String::from_utf8_lossy(&line).trim().to_owned()).is_err() {
                    // Nobody asks any more; go on emptying the pipe.
                    buf.clear();
                }
            }
        }
    });
    rx
}

fn sign_in_url(line: &str) -> Option<String> {
    let url = line.split_whitespace().find(|w| w.starts_with("https://"))?;
    let host = url.strip_prefix("https://")?.split(['/', '?', '#']).next()?;
    HOSTS.contains(&host).then(|| url.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_real_sign_in_page_is_opened() {
        assert_eq!(
            sign_in_url("https://claude.ai/oauth/authorize?code=true&state=x").as_deref(),
            Some("https://claude.ai/oauth/authorize?code=true&state=x")
        );
        assert_eq!(sign_in_url("If the browser didn't open, visit:"), None);
        for bad in [
            "https://claude.ai.evil.example/oauth",
            "https://claude.ai@evil.example/oauth",
            "http://claude.ai/oauth",
            "https://evil.example/?https://claude.ai/",
        ] {
            assert_eq!(sign_in_url(bad), None, "{bad}");
        }
    }
}
