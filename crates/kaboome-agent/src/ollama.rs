//! Minimal Ollama client (`/api/chat` with tools). Only loopback addresses are
//! accepted, without a proxy and without redirects, so the agent cannot send calendar
//! contents anywhere else.
//!
//! A loopback address alone is not enough: Ollama also has **cloud models**, which it
//! passes on to ollama.com. They are not offered, and [`Ollama::chat`] refuses them
//! before anything of the conversation is sent.
//!
//! The address is `OLLAMA_HOST` when it points to this computer (the same
//! variable `ollama serve` listens on), else 127.0.0.1:11434. When nothing
//! listens there, the other loopback address (IPv4/IPv6) is tried. Another Ollama may
//! listen there, so a conversation only goes to the address where its model was checked.

use std::io::ErrorKind;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use kaboome_core::t;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::backend::{Backend, Request, Toolbox, tool_loop};

pub const DEFAULT_URL: &str = "http://127.0.0.1:11434";
pub const DEFAULT_MODEL: &str = "gemma4-26b-64k:latest";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Message {
    pub role: String,
    #[serde(default)]
    pub content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    /// For `role: "tool"`: which tool produced this result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
}

impl Message {
    pub fn new(role: &str, content: impl Into<String>) -> Self {
        Message { role: role.into(), content: content.into(), tool_calls: vec![], tool_name: None }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolCall {
    pub function: FunctionCall,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FunctionCall {
    pub name: String,
    #[serde(default)]
    pub arguments: Value,
}

/// The models Ollama has that can call tools.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Models {
    /// Run on this computer.
    pub local: Vec<String>,
    /// Run elsewhere (all of them, with tools or without): never offered.
    pub cloud: Vec<String>,
}

/// Whether Ollama itself takes the name for a cloud model: tag `cloud` or `…-cloud`
/// (`internal/modelref` in Ollama).
pub fn is_cloud_name(model: &str) -> bool {
    let Some((_, tag)) = model.trim().rsplit_once(':') else { return false };
    let tag = tag.trim().to_ascii_lowercase();
    tag == "cloud" || (tag.ends_with("-cloud") && !tag.contains('/'))
}

/// Whether `/api/tags` or `/api/show` says that a model runs on another host. This also
/// finds a cloud model under a name of its own.
fn runs_elsewhere(model: &Value) -> bool {
    ["remote_host", "remote_model"].iter().any(|k| match &model[*k] {
        Value::Null => false,
        Value::String(s) => !s.is_empty(),
        _ => true,
    })
}

/// Where Ollama answers: `OLLAMA_HOST` when it names this computer, else the
/// default. `ollama serve` reads the same variable, so a changed port is
/// followed; an address on another machine is ignored (local only).
pub fn local_url() -> String {
    url_from_host(std::env::var("OLLAMA_HOST").ok().as_deref())
}

/// `OLLAMA_HOST` forms: `host`, `host:port`, `:port`, `http://host:port`,
/// `[::1]:port`. The listen-everywhere addresses `0.0.0.0` and `::` are reached
/// through loopback.
fn url_from_host(value: Option<&str>) -> String {
    let Some(v) = value.map(str::trim).filter(|v| !v.is_empty()) else { return DEFAULT_URL.into() };
    if v.starts_with("https://") {
        return DEFAULT_URL.into();
    }
    let v = v.strip_prefix("http://").unwrap_or(v);
    let v = v.split('/').next().unwrap_or_default();
    let (host, port) = if let Some(rest) = v.strip_prefix('[') {
        let Some((h, after)) = rest.split_once(']') else { return DEFAULT_URL.into() };
        (h, after.strip_prefix(':').unwrap_or_default())
    } else if v.matches(':').count() > 1 {
        (v, "") // bare IPv6 address without port
    } else {
        v.split_once(':').unwrap_or((v, ""))
    };
    let port = if port.is_empty() { 11434 } else { port.parse::<u16>().unwrap_or(0) };
    let host = match host {
        "" | "0.0.0.0" | "127.0.0.1" => "127.0.0.1",
        "::" | "::1" => "[::1]",
        h if h.eq_ignore_ascii_case("localhost") => "localhost",
        _ => return DEFAULT_URL.into(),
    };
    if port == 0 {
        return DEFAULT_URL.into();
    }
    format!("http://{host}:{port}")
}

/// The loopback addresses to try, `base` first: Ollama may listen on IPv4 or IPv6
/// only. "localhost" is not among them, as it may lead to another one each time.
fn alternatives(base: &str) -> Vec<String> {
    const V4: &str = "http://127.0.0.1";
    const V6: &str = "http://[::1]";
    let (hosts, port) = match base.strip_prefix(V6) {
        Some(port) => ([V6, V4], port),
        None => ([V4, V6], base.strip_prefix(V4).or(base.strip_prefix("http://localhost")).unwrap_or_default()),
    };
    hosts.map(|h| format!("{h}{port}")).to_vec()
}

pub struct Ollama {
    /// Addresses to try, in order; `current` is the one that answered last.
    bases: Vec<String>,
    current: AtomicUsize,
    agent: ureq::Agent,
}

/// Errors that mean nothing is listening there (as opposed to Ollama answering
/// badly, or a slow model).
fn unreachable(e: &ureq::Error) -> bool {
    match e {
        ureq::Error::ConnectionFailed | ureq::Error::HostNotFound => true,
        ureq::Error::Timeout(t) => matches!(t, ureq::Timeout::Resolve | ureq::Timeout::Connect),
        ureq::Error::Io(io) => matches!(
            io.kind(),
            ErrorKind::ConnectionRefused
                | ErrorKind::AddrNotAvailable
                | ErrorKind::HostUnreachable
                | ErrorKind::NetworkUnreachable
        ),
        _ => false,
    }
}

impl Ollama {
    /// The local Ollama, at `OLLAMA_HOST` if set (see [`local_url`]).
    pub fn local() -> Self {
        Self::new(&local_url()).expect("local_url is always loopback")
    }

    pub fn new(base: &str) -> Result<Self, String> {
        let base = base.trim_end_matches('/');
        let rest = base.strip_prefix("http://").ok_or("Ollama address must start with http://")?;
        let port = ["127.0.0.1", "localhost", "[::1]"].iter().find_map(|host| rest.strip_prefix(host));
        // Nothing but a port: with `127.0.0.1:80@example.org` the host is example.org.
        let is_port = |p: &str| p.strip_prefix(':').is_some_and(|n| n.parse::<u16>().is_ok());
        if !port.is_some_and(|p| p.is_empty() || is_port(p)) {
            return Err(format!("Ollama is only allowed locally, not {rest}"));
        }
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            // By default `HTTP_PROXY` and the like would count for loopback as well.
            .proxy(None)
            .max_redirects(0)
            // Loopback answers at once; a missing server should not keep the UI waiting.
            .timeout_connect(Some(Duration::from_secs(3)))
            // Local models can take a while for long answers.
            .timeout_global(Some(Duration::from_secs(600)))
            .build()
            .into();
        Ok(Ollama { bases: alternatives(base), current: AtomicUsize::new(0), agent })
    }

    /// The address in use (the last one that answered).
    pub fn url(&self) -> &str {
        &self.bases[self.current.load(Ordering::Relaxed)]
    }

    /// Whether Ollama answers at all (`/api/version`).
    pub fn running(&self) -> bool {
        self.get("/api/version").is_ok()
    }

    /// Installed models that can call tools, and those that do not run here.
    pub fn tool_models(&self) -> Result<Models, String> {
        let tags: Value = self.get("/api/tags")?;
        let mut out = Models::default();
        for m in tags["models"].as_array().into_iter().flatten() {
            let Some(name) = m["name"].as_str() else { continue };
            // Not asked about: Ollama passes even that question on.
            if runs_elsewhere(m) || is_cloud_name(name) {
                out.cloud.push(name.to_owned());
                continue;
            }
            let show = self.show(name)?;
            if runs_elsewhere(&show) {
                out.cloud.push(name.to_owned());
            } else if show["capabilities"].as_array().is_some_and(|c| c.iter().any(|x| x == "tools")) {
                out.local.push(name.to_owned());
            }
        }
        out.local.sort();
        out.cloud.sort();
        Ok(out)
    }

    fn show(&self, model: &str) -> Result<Value, String> {
        Ok(self.show_at(model)?.1)
    }

    /// With the address that answered.
    fn show_at(&self, model: &str) -> Result<(&str, Value), String> {
        let body = serde_json::json!({ "model": model });
        self.call(|base| self.agent.post(format!("{base}/api/show")).send_json(&body))
    }

    /// Asks `model`, if it runs on this computer. Checked every time: the name may come
    /// from an old setting, and what is behind a name can change. Sent only to the
    /// address that was checked: at the other one the name may mean a cloud model.
    pub fn chat(&self, model: &str, messages: &[Message], tools: &Value) -> Result<Message, String> {
        let cloud = || t!("agent.cloudModel", model = model);
        if is_cloud_name(model) {
            return Err(cloud());
        }
        let (base, show) = self.show_at(model)?;
        if runs_elsewhere(&show) {
            return Err(cloud());
        }
        let body = serde_json::json!({
            "model": model,
            "messages": messages,
            "tools": tools,
            "stream": false,
            "think": false,
            "options": { "temperature": 0.2 },
        });
        let v = match self.agent.post(format!("{base}/api/chat")).send_json(&body) {
            Err(e) if unreachable(&e) => return Err(t!("agent.ollamaUnreachable", address = base, error = e)),
            resp => Self::json(resp)?,
        };
        serde_json::from_value(v["message"].clone()).map_err(|e| format!("unexpected answer from Ollama: {e}"))
    }

    fn get(&self, path: &str) -> Result<Value, String> {
        Ok(self.call(|base| self.agent.get(format!("{base}{path}")).call())?.1)
    }

    /// Sends to the address that answered last; if nothing listens there, to the
    /// other loopback addresses. Only a refused connection moves on, so a
    /// request is never sent twice to a running Ollama. Returns the address too.
    fn call(
        &self,
        send: impl Fn(&str) -> Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    ) -> Result<(&str, Value), String> {
        let first = self.current.load(Ordering::Relaxed);
        let mut last = None;
        for i in (0..self.bases.len()).map(|k| (first + k) % self.bases.len()) {
            match send(&self.bases[i]) {
                Err(e) if unreachable(&e) => last = Some(e),
                resp => {
                    self.current.store(i, Ordering::Relaxed);
                    return Ok((&self.bases[i], Self::json(resp)?));
                }
            }
        }
        let error = last.map(|e| e.to_string()).unwrap_or_default();
        Err(t!("agent.ollamaUnreachable", address = self.bases[first], error = error))
    }

    fn json(resp: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<Value, String> {
        let mut resp = resp.map_err(|e| format!("Ollama: {e}"))?;
        let status = resp.status().as_u16();
        let v: Value = resp.body_mut().read_json().map_err(|e| format!("Ollama: {e}"))?;
        if status == 404 && v["error"].as_str().is_some_and(|e| e.contains("not found")) {
            return Err(t!("agent.modelMissing", error = v["error"].as_str().unwrap_or_default()));
        }
        if status != 200 {
            return Err(format!("Ollama {status}: {}", v["error"].as_str().unwrap_or("unknown error")));
        }
        Ok(v)
    }
}

/// The assistant on one of Ollama's models.
pub struct OllamaBackend {
    pub ollama: Ollama,
    pub model: String,
}

impl Backend for OllamaBackend {
    fn turn(&self, request: &Request, tools: &mut Toolbox) -> Result<Vec<Message>, String> {
        tool_loop(request, tools, &|messages, definitions| self.ollama.chat(&self.model, messages, definitions))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_loopback_is_allowed() {
        assert!(Ollama::new("http://127.0.0.1:11434").is_ok());
        assert!(Ollama::new("http://localhost:11434").is_ok());
        assert!(Ollama::new("http://example.com:11434").is_err());
        assert!(Ollama::new("http://127.0.0.1.evil.example:11434").is_err());
        assert!(Ollama::new("https://127.0.0.1:11434").is_err());
        assert!(Ollama::new("http://[::1]:11434").is_ok());
        assert!(Ollama::new("http://[::1].evil.example:11434").is_err());
        // Only a port may follow the host: before an "@" all of it would be a user name.
        for rest in [":80@evil.example:1", "@evil.example", ":80:1", ":", ":x", ":65536", ":80/x", "?@evil.example"] {
            for host in ["127.0.0.1", "localhost", "[::1]"] {
                assert!(Ollama::new(&format!("http://{host}{rest}")).is_err(), "{host}{rest}");
            }
        }
        assert!(Ollama::new("http://127.0.0.1:11434/").is_ok());
    }

    #[test]
    fn ollama_host_is_followed_on_this_computer_only() {
        assert_eq!(url_from_host(None), DEFAULT_URL);
        assert_eq!(url_from_host(Some("")), DEFAULT_URL);
        assert_eq!(url_from_host(Some("0.0.0.0")), "http://127.0.0.1:11434");
        assert_eq!(url_from_host(Some("0.0.0.0:11500")), "http://127.0.0.1:11500");
        assert_eq!(url_from_host(Some(":11500")), "http://127.0.0.1:11500");
        assert_eq!(url_from_host(Some("http://localhost:8080/")), "http://localhost:8080");
        assert_eq!(url_from_host(Some("[::]:11434")), "http://[::1]:11434");
        assert_eq!(url_from_host(Some("::1")), "http://[::1]:11434");
        assert_eq!(url_from_host(Some("LOCALHOST")), "http://localhost:11434");
        // Elsewhere, or unreadable: the default, never another machine.
        assert_eq!(url_from_host(Some("192.168.1.20:11434")), DEFAULT_URL);
        assert_eq!(url_from_host(Some("https://127.0.0.1:11434")), DEFAULT_URL);
        assert_eq!(url_from_host(Some("127.0.0.1:99999")), DEFAULT_URL);
        for host in ["", "0.0.0.0:1", "[::]:2", "localhost:3"] {
            assert!(Ollama::new(&url_from_host(Some(host))).is_ok(), "{host}");
        }
    }

    #[test]
    fn cloud_models_are_known_by_their_name() {
        for cloud in ["glm-4.6:cloud", "gpt-oss:120b-cloud", "me/x:Cloud", "host:5000/x:7b-CLOUD", " a:cloud "] {
            assert!(is_cloud_name(cloud), "{cloud}");
        }
        for local in ["qwen3:8b", "my-cloud:latest", "cloud", "cloud:7b", "x:cloudy", "x-cloud", "a:5000/my-cloud"] {
            assert!(!is_cloud_name(local), "{local}");
        }
    }

    #[test]
    fn both_loopback_addresses_are_tried() {
        assert_eq!(alternatives("http://127.0.0.1:11434"), ["http://127.0.0.1:11434", "http://[::1]:11434"]);
        assert_eq!(alternatives("http://[::1]:11434"), ["http://[::1]:11434", "http://127.0.0.1:11434"]);
        assert_eq!(alternatives("http://[::1]"), ["http://[::1]", "http://127.0.0.1"]);
        assert_eq!(alternatives("http://localhost"), ["http://127.0.0.1", "http://[::1]"]);
        assert_eq!(alternatives("http://localhost:9"), ["http://127.0.0.1:9", "http://[::1]:9"]);
    }

    #[test]
    fn nothing_listening_is_reported_as_not_running() {
        // A port nobody listens on: bind, note the port, close.
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let o = Ollama::new(&format!("http://127.0.0.1:{port}")).unwrap();
        assert!(!o.running());
        let e = o.tool_models().unwrap_err();
        assert!(e.contains(&format!("127.0.0.1:{port}")), "{e}");
    }

    #[test]
    fn falls_back_to_the_address_that_answers() {
        use std::io::{Read, Write};
        let Ok(listener) = std::net::TcpListener::bind("[::1]:0") else { return }; // no IPv6 here
        let port = listener.local_addr().unwrap().port();
        // Only if IPv4 is free on that port, so the first try is refused.
        if std::net::TcpListener::bind(("127.0.0.1", port)).is_err() {
            return;
        }
        std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0; 1024];
            let _ = s.read(&mut buf);
            let body = r#"{"version":"0.0.0"}"#;
            let _ = write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        });
        let o = Ollama::new(&format!("http://127.0.0.1:{port}")).unwrap();
        assert!(o.running());
        assert_eq!(o.url(), format!("http://[::1]:{port}"));
    }
}
