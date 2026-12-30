//! Ollama's cloud models against a stand-in for Ollama that notes every request.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use kaboome_agent::{Models, Ollama, OllamaBackend, run_turn};
use kaboome_core::crypto::{AwsLc, CryptoProvider};
use kaboome_core::vault::Vault;
use serde_json::{Value, json};

const LOCAL: &str = "qwen3:8b";
/// A cloud model by its fields and its name.
const CLOUD: &str = "gpt-oss:120b-cloud";
/// Under a name of its own; the list says where it runs.
const RENAMED: &str = "helper:latest";
/// The same, but only `/api/show` says so.
const HIDDEN: &str = "quiet:latest";
/// Without the fields (an older Ollama): only the name tells.
const BY_NAME: &str = "glm-4.6:cloud";

struct Fake {
    url: String,
    seen: Arc<Mutex<Vec<(String, String)>>>,
}

impl Fake {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let notes = seen.clone();
        std::thread::spawn(move || {
            for s in listener.incoming().flatten() {
                answer(s, &notes);
            }
        });
        Fake { url, seen }
    }

    fn requests(&self) -> Vec<(String, String)> {
        std::mem::take(&mut self.seen.lock().unwrap())
    }
}

fn answer(mut s: TcpStream, notes: &Mutex<Vec<(String, String)>>) {
    let mut r = BufReader::new(s.try_clone().unwrap());
    let mut first = String::new();
    r.read_line(&mut first).unwrap();
    let mut len = 0;
    loop {
        let mut h = String::new();
        r.read_line(&mut h).unwrap();
        if h.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
        {
            len = v.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; len];
    r.read_exact(&mut body).unwrap();
    let path = first.split_whitespace().nth(1).unwrap_or_default().to_owned();
    notes.lock().unwrap().push((path.clone(), String::from_utf8_lossy(&body).into_owned()));

    let asked: Value = serde_json::from_slice(&body).unwrap_or_default();
    let (status, reply) = match (path.as_str(), asked["model"].as_str()) {
        ("/api/tags", _) => {
            let far =
                |name| json!({ "name": name, "remote_model": "gpt-oss:120b", "remote_host": "https://ollama.com:443" });
            let plain = |name| json!({ "name": name });
            ("200 OK", json!({ "models": [far(CLOUD), plain(LOCAL), far(RENAMED), plain(HIDDEN), plain(BY_NAME)] }))
        }
        ("/api/show", Some(LOCAL)) => ("200 OK", json!({ "capabilities": ["completion", "tools"] })),
        ("/api/show", Some(RENAMED | HIDDEN)) => {
            ("200 OK", json!({ "capabilities": ["tools"], "remote_host": "https://ollama.com:443" }))
        }
        ("/api/show", _) => ("404 Not Found", json!({ "error": "model not found" })),
        _ => ("200 OK", json!({ "message": { "role": "assistant", "content": "Hello." } })),
    };
    let reply = reply.to_string();
    let _ = write!(
        s,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
        reply.len()
    );
}

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn turn(fake: &Fake, model: &str) -> Result<String, String> {
    let mut b = [0u8; 8];
    AwsLc.random(&mut b).unwrap();
    let d = Dir(std::env::temp_dir().join(format!("kaboome-ollama-test-{:x}", u64::from_ne_bytes(b))));
    let vault = Mutex::new(Some(Vault::init(&d.0).unwrap()));
    let backend = OllamaBackend { ollama: Ollama::new(&fake.url).unwrap(), model: model.into() };
    run_turn(&backend, &vault, &[], "Dentist-4711", &|_| {}).map(|t| t.messages.last().unwrap().content.clone())
}

#[test]
fn only_models_on_this_computer_are_offered() {
    let fake = Fake::start();
    let models = Ollama::new(&fake.url).unwrap().tool_models().unwrap();
    let cloud = [BY_NAME, CLOUD, RENAMED, HIDDEN].map(String::from).to_vec();
    assert_eq!(models, Models { local: vec![LOCAL.into()], cloud });
}

#[test]
fn a_cloud_model_gets_nothing_of_the_conversation() {
    let fake = Fake::start();
    // As from an old setting: nobody asked for the list first.
    for model in [CLOUD, RENAMED, HIDDEN, BY_NAME] {
        let e = turn(&fake, model).unwrap_err();
        assert!(e.contains(model) && e.contains("ollama.com"), "{e}");
        let seen = fake.requests();
        assert!(seen.iter().all(|(path, _)| path == "/api/show"), "{model}: {seen:?}");
        assert!(!format!("{seen:?}").contains("Dentist-4711"));
    }
    // One that Ollama says nothing about is not asked either.
    assert!(turn(&fake, "gone:latest").is_err());
    assert!(fake.requests().iter().all(|(path, _)| path == "/api/show"));

    assert_eq!(turn(&fake, LOCAL).unwrap(), "Hello.");
    let seen = fake.requests();
    assert!(seen.iter().any(|(path, body)| path == "/api/chat" && body.contains("Dentist-4711")));
}

/// The model was checked at one address, and that Ollama is gone before the chat. What
/// listens at the other loopback address was not checked and gets nothing.
#[test]
fn the_conversation_goes_only_to_the_address_that_was_checked() {
    let Ok(other) = TcpListener::bind("[::1]:0") else { return }; // no IPv6 here
    let port = other.local_addr().unwrap().port();
    // Only if IPv4 is free on that port as well.
    let Ok(checked) = TcpListener::bind(("127.0.0.1", port)) else { return };
    let notes = Arc::new(Mutex::new(Vec::new()));
    let seen = notes.clone();
    std::thread::spawn(move || other.incoming().flatten().for_each(|s| answer(s, &seen)));
    let at_checked = Arc::new(Mutex::new(Vec::new()));
    let seen = at_checked.clone();
    std::thread::spawn(move || {
        let (s, _) = checked.accept().unwrap();
        drop(checked);
        answer(s, &seen);
    });
    let fake = Fake { url: format!("http://127.0.0.1:{port}"), seen: notes };
    let e = turn(&fake, LOCAL).unwrap_err();
    assert_eq!(at_checked.lock().unwrap()[0].0, "/api/show");
    assert!(fake.requests().is_empty(), "the other one was asked");
    assert!(e.contains(&fake.url), "{e}");

    // Asked again, the other one is checked first, and then used.
    assert_eq!(turn(&fake, LOCAL).unwrap(), "Hello.");
    let paths: Vec<String> = fake.requests().into_iter().map(|(path, _)| path).collect();
    assert_eq!(paths, ["/api/show", "/api/chat"]);
}

const FAKE: &str = "KABOOME_TEST_OLLAMA";

/// The environment counts for a whole process, so this runs in one of its own.
#[test]
fn a_proxy_from_the_environment_is_not_used() {
    if let Ok(url) = std::env::var(FAKE) {
        assert!(Ollama::new(&url).unwrap().running());
        return;
    }
    let (ollama, proxy) = (Fake::start(), Fake::start());
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    child.args(["--exact", "a_proxy_from_the_environment_is_not_used"]).env(FAKE, &ollama.url);
    child.env_remove("NO_PROXY").env_remove("no_proxy");
    for name in ["ALL_PROXY", "HTTPS_PROXY", "HTTP_PROXY", "http_proxy"] {
        child.env(name, &proxy.url);
    }
    assert!(child.output().unwrap().status.success());
    assert!(proxy.requests().is_empty(), "nothing goes to the proxy");
    assert_eq!(ollama.requests()[0].0, "/api/version");
}
