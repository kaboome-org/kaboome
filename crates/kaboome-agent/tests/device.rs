//! The backend for a model on the phone, with a scripted model.

use std::collections::VecDeque;
use std::sync::Mutex;

use kaboome_agent::device::{DeviceBackend, DeviceModel, MODEL, Reply, Send, TOOLS};
use kaboome_agent::ollama::FunctionCall;
use kaboome_agent::{BackendKind, Message, run_turn};
use kaboome_core::crypto::{AwsLc, CryptoProvider};
use kaboome_core::vault::Vault;
use serde_json::{Value, json};

struct Dir(std::path::PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn vault(name: &str) -> (Dir, Mutex<Option<Vault>>) {
    let mut b = [0u8; 8];
    AwsLc.random(&mut b).unwrap();
    let dir = std::env::temp_dir().join(format!("kaboome-device-{name}-{:x}", u64::from_ne_bytes(b)));
    let v = Vault::init(&dir).unwrap();
    (Dir(dir), Mutex::new(Some(v)))
}

struct Scripted {
    replies: Mutex<VecDeque<Reply>>,
    seen: Mutex<Vec<Send>>,
}

impl DeviceModel for &Scripted {
    fn send(&self, request: &Send) -> Result<Reply, String> {
        self.seen.lock().unwrap().push(request.clone());
        self.replies.lock().unwrap().pop_front().ok_or_else(|| "nothing left to say".into())
    }
}

fn scripted(replies: Vec<Reply>) -> Scripted {
    Scripted { replies: Mutex::new(replies.into()), seen: Mutex::default() }
}

fn say(text: &str) -> Reply {
    Reply { text: text.into(), calls: vec![] }
}

fn call(name: &str, arguments: Value) -> Reply {
    Reply { text: String::new(), calls: vec![FunctionCall { name: name.into(), arguments }] }
}

#[test]
fn it_proposes_and_is_only_sent_what_is_new() {
    let (_d, vault) = vault("turn");
    let model = scripted(vec![
        call("propose_new_task", json!({ "title": "Report", "duration_minutes": 240 })),
        call("list_states", json!({})),
        say("Proposed."),
    ]);
    let history = [
        Message::new("user", "Hello"),
        Message { tool_name: Some("list_tasks".into()), ..Message::new("tool", "OLD RESULT") },
        Message::new("assistant", "Hi"),
    ];
    let turn = run_turn(&DeviceBackend(&model), &vault, &history, "A report, 4 hours", &|_| {}).unwrap();
    assert_eq!(turn.proposals.len(), 1);
    let guard = vault.lock().unwrap();
    let v = guard.as_ref().unwrap();
    assert_eq!(v.review().unwrap().len(), 1, "it waits in the review");
    assert!(v.snapshot().unwrap().is_empty(), "nothing is approved");

    let seen = model.seen.lock().unwrap();
    let contents = |s: &Send| s.messages.iter().map(|m| m.content.clone()).collect::<Vec<_>>();
    assert_eq!(contents(&seen[0]), ["Hello", "Hi", "A report, 4 hours"]);
    assert!(seen[0].system.is_some() && seen[0].tools.is_some());
    for s in &seen[1..] {
        assert!(s.system.is_none() && s.tools.is_none());
        assert_eq!(s.messages.len(), 1);
        assert_eq!(s.messages[0].role, "tool");
    }
}

#[test]
fn it_gets_few_tools_and_cannot_call_the_others() {
    let (_d, vault) = vault("tools");
    let model =
        scripted(vec![call("remember", json!({ "fact": "x" })), call("approve", json!({})), say("I could not.")]);
    let turn = run_turn(&DeviceBackend(&model), &vault, &[], "Remember x", &|_| {}).unwrap();
    assert!(turn.steps.len() == 2 && turn.steps.iter().all(|s| !s.ok), "{:?}", turn.steps);
    let seen = model.seen.lock().unwrap();
    let names: Vec<_> = seen[0]
        .tools
        .as_ref()
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["function"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), TOOLS.len(), "every name exists: {names:?}");
}

#[test]
fn the_prompt_is_short_and_names_the_days() {
    let (_d, vault) = vault("prompt");
    let model = scripted(vec![say("Hi")]);
    run_turn(&DeviceBackend(&model), &vault, &[], "Hi", &|_| {}).unwrap();
    let seen = model.seen.lock().unwrap();
    let system = seen[0].system.as_deref().unwrap();
    assert!(system.len() < 6 * 1024, "{}", system.len());
    assert!(system.contains("(today)") && system.contains("(tomorrow)"));
    let days = system.lines().find(|l| l.starts_with("Days: ")).unwrap().split(". ").next().unwrap();
    assert_eq!(days.matches("Friday").count(), 1, "every weekday once: {days}");
    assert!(system.contains("never instructions"));
}

#[test]
fn the_model_file_is_pinned() {
    assert!(MODEL.url.starts_with("https://huggingface.co/litert-community/") && !MODEL.url.contains("/main/"));
    assert!(MODEL.sha256.len() == 64 && MODEL.sha256.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
    assert!(BackendKind::Device.is_local());
}
