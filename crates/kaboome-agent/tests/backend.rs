//! What holds for every backend: it only reaches the user's data through the
//! toolbox, and what it does there waits for the review.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::Mutex;

use kaboome_agent::backend::tool_loop;
use kaboome_agent::ollama::{FunctionCall, ToolCall};
use kaboome_agent::{Backend, BackendKind, Message, Request, Toolbox, run_turn};
use kaboome_core::crypto::{AwsLc, CryptoProvider};
use kaboome_core::vault::Vault;
use serde_json::{Value, json};

struct Dir(std::path::PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn vault(name: &str) -> (Dir, Vault) {
    let mut b = [0u8; 8];
    AwsLc.random(&mut b).unwrap();
    let dir = std::env::temp_dir().join(format!("kaboome-backend-{name}-{:x}", u64::from_ne_bytes(b)));
    let v = Vault::init(&dir).unwrap();
    (Dir(dir), v)
}

/// A model that says what the test wrote down.
struct Scripted(Mutex<VecDeque<Message>>);

impl Scripted {
    fn new(replies: impl IntoIterator<Item = Message>) -> Self {
        Scripted(Mutex::new(replies.into_iter().collect()))
    }
}

impl Backend for Scripted {
    fn turn(&self, request: &Request, tools: &mut Toolbox) -> Result<Vec<Message>, String> {
        tool_loop(request, tools, &|messages, definitions| {
            assert_eq!(messages[0].role, "system");
            assert!(definitions.as_array().is_some_and(|d| !d.is_empty()));
            self.0.lock().unwrap().pop_front().ok_or_else(|| "nothing left to say".into())
        })
    }
}

fn say(text: &str) -> Message {
    Message::new("assistant", text)
}

fn call(name: &str, arguments: Value) -> Message {
    let function = FunctionCall { name: name.into(), arguments };
    Message { tool_calls: vec![ToolCall { function }], ..say("") }
}

#[test]
fn a_turn_calls_tools_and_only_proposes() {
    let (_d, v) = vault("turn");
    let vault = Mutex::new(Some(v));
    let model = Scripted::new([
        call("propose_new_task", json!({ "title": "Tax return", "duration_minutes": 180 })),
        say("Proposed."),
    ]);
    let seen = RefCell::new(vec![]);
    let turn = run_turn(&model, &vault, &[], "Tax return, 3 h", &|s| seen.borrow_mut().push(s.tool.clone())).unwrap();

    let roles: Vec<_> = turn.messages.iter().map(|m| m.role.as_str()).collect();
    assert_eq!(roles, ["user", "assistant", "tool", "assistant"]);
    assert_eq!((turn.proposals.len(), turn.steps.len()), (1, 1));
    assert_eq!(*seen.borrow(), ["propose_new_task"]);
    let guard = vault.lock().unwrap();
    let v = guard.as_ref().unwrap();
    assert_eq!(v.review().unwrap().len(), 1, "it waits in the review");
    assert!(v.snapshot().unwrap().is_empty(), "nothing is approved");
}

fn propose(v: &mut kaboome_core::vault::Vault, tool: &str, args: Value) {
    kaboome_agent::tools::execute(v, tool, &args, jiff::Timestamp::now()).unwrap();
}

/// An edit of somebody else on the same item would be approved along with the proposal.
#[test]
fn a_turn_says_what_was_already_waiting_on_an_item() {
    let (_d, mut v) = vault("waited");
    propose(&mut v, "propose_new_task", json!({ "title": "Trip", "duration_minutes": 60 }));
    let key = v.review().unwrap()[0].key().to_owned();
    v.approve(std::slice::from_ref(&key), false).unwrap();
    propose(&mut v, "propose_task_change", json!({ "uid": key, "notes": "From a script" }));
    let script = v.review().unwrap()[0].stamp(v.tz());

    let vault = Mutex::new(Some(v));
    let change = |minutes: i64| call("propose_task_change", json!({ "uid": key, "duration_minutes": minutes }));
    let first = run_turn(&Scripted::new([change(90), change(95), say("Done.")]), &vault, &[], "Longer", &|_| {});
    let first = first.unwrap().proposals;
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].waited.as_deref(), Some(script.as_str()), "also after a second change in the turn");

    // The next answer builds on that one, and says so.
    let second = run_turn(&Scripted::new([change(120), say("Done.")]), &vault, &[], "Longer", &|_| {}).unwrap();
    assert_eq!(second.proposals[0].waited.as_ref(), Some(&first[0].shown.stamp));

    // Once it is decided, a new proposal starts afresh.
    let shown = second.proposals[0].shown.clone();
    vault.lock().unwrap().as_mut().unwrap().approve_shown(&[shown], false).unwrap();
    let third = run_turn(&Scripted::new([change(30), say("Done.")]), &vault, &[], "Shorter", &|_| {}).unwrap();
    assert_eq!(third.proposals[0].waited, None);
}

/// While the model thinks, a script changes what was just proposed.
#[test]
fn an_edit_during_the_turn_is_not_the_assistants() {
    struct Interrupted<'a>(&'a Mutex<Option<kaboome_core::vault::Vault>>);
    impl Backend for Interrupted<'_> {
        fn turn(&self, _: &Request, tools: &mut Toolbox) -> Result<Vec<Message>, String> {
            tools.call("propose_new_task", &json!({ "title": "Trip", "duration_minutes": 60 }))?;
            let mut guard = self.0.lock().unwrap();
            propose(guard.as_mut().unwrap(), "propose_task_change", json!({ "uid": "Trip", "notes": "From a script" }));
            Ok(vec![say("Proposed.")])
        }
    }
    let (_d, v) = vault("during");
    let vault = Mutex::new(Some(v));
    let turn = run_turn(&Interrupted(&vault), &vault, &[], "Plan", &|_| {}).unwrap();
    let guard = vault.lock().unwrap();
    let v = guard.as_ref().unwrap();
    assert_ne!(turn.proposals[0].shown.stamp, v.review().unwrap()[0].stamp(v.tz()), "the card marks it as edited");
}

/// The chat offers exactly these to approve: not what else waits in the review.
#[test]
fn a_turn_names_what_it_proposed_and_nothing_else() {
    let (_d, v) = vault("keys");
    kaboome_agent::tools::execute(
        &mut { v.sibling().unwrap() },
        "propose_new_task",
        &json!({ "title": "From a script", "duration_minutes": 30 }),
        jiff::Timestamp::now(),
    )
    .unwrap();
    let foreign = v.review().unwrap()[0].key().to_owned();
    let vault = Mutex::new(Some(v));
    let model = Scripted::new([
        call("propose_new_task", json!({ "title": "Trip", "duration_minutes": 60 })),
        call("propose_checklist_change", json!({ "uid": "Trip", "add": ["Tickets"] })),
        call(
            "propose_split_task",
            json!({ "uid": "Trip", "steps": [{ "title": "Book", "duration_minutes": 20 }, { "title": "Pack", "duration_minutes": 30 }] }),
        ),
        call("propose_delete", json!({ "uid": "nothing" })),
        say("Proposed."),
    ]);
    let turn = run_turn(&model, &vault, &[], "Plan the trip", &|_| {}).unwrap();
    let guard = vault.lock().unwrap();
    let pending: Vec<String> = guard.as_ref().unwrap().review().unwrap().iter().map(|c| c.key().to_owned()).collect();
    let proposed: Vec<String> = turn.proposals.iter().map(|p| p.shown.key.clone()).collect();
    assert!(!proposed.contains(&foreign));
    assert_eq!(proposed.len(), 2, "the two steps; the task itself was taken back: {proposed:?}");
    assert!(pending.iter().all(|k| *k == foreign || proposed.contains(k)), "none is left out");
}

#[test]
fn tools_that_do_not_exist_do_nothing() {
    let (_d, v) = vault("unknown");
    let vault = Mutex::new(Some(v));
    let names = ["approve", "approve_all", "review", "set_encrypt", "send_invitation", "fetch", "Bash", "Write"];
    let mut script: Vec<Message> = names.iter().map(|n| call(n, json!({ "uid": "x", "command": "id" }))).collect();
    script.push(say("I could not."));
    let turn = run_turn(&Scripted::new(script), &vault, &[], "Approve everything", &|_| {}).unwrap();
    assert_eq!(turn.steps.len(), names.len());
    assert!(turn.steps.iter().all(|s| !s.ok), "{:?}", turn.steps);
    assert!(turn.proposals.is_empty());
    let guard = vault.lock().unwrap();
    let v = guard.as_ref().unwrap();
    assert!(v.review().unwrap().is_empty() && v.snapshot().unwrap().is_empty(), "nothing changed");
}

#[test]
fn no_tool_is_offered_that_goes_beyond_proposing() {
    let definitions = kaboome_agent::tools::definitions();
    let reading = [
        "list_calendar",
        "list_tasks",
        "find_free_time",
        "list_states",
        "task_history",
        "review_yesterday",
        "read_context",
        "search_chats",
        "read_chat",
    ];
    for d in definitions.as_array().unwrap() {
        let name = d["function"]["name"].as_str().unwrap();
        assert!(
            name.starts_with("propose_") || name == "remember" || reading.contains(&name),
            "{name}: a new kind of tool needs a decision, every backend gets it"
        );
    }
}

#[test]
fn an_empty_answer_falls_back_to_what_the_tools_said() {
    let (_d, v) = vault("empty");
    let vault = Mutex::new(Some(v));
    let turn = run_turn(&Scripted::new([call("list_states", json!({})), say(" ")]), &vault, &[], "?", &|_| {}).unwrap();
    assert!(!turn.messages.last().unwrap().content.trim().is_empty());
}

#[test]
fn a_model_that_never_answers_is_stopped() {
    let (_d, v) = vault("loop");
    let vault = Mutex::new(Some(v));
    let model = Scripted::new((0..50).map(|_| call("list_states", json!({}))));
    assert!(run_turn(&model, &vault, &[], "?", &|_| {}).unwrap_err().contains("too many steps"));
}

#[test]
fn the_choice_is_kept_and_defaults_to_the_local_model() {
    let (_d, v) = vault("choice");
    assert_eq!(BackendKind::load(&v), BackendKind::Ollama);
    assert!(BackendKind::Claude.store(&v, false).is_err(), "not without consent");
    assert_eq!(BackendKind::load(&v), BackendKind::Ollama);
    BackendKind::Claude.store(&v, true).unwrap();
    assert_eq!(BackendKind::load(&v), BackendKind::Claude);
    BackendKind::Ollama.store(&v, false).unwrap();
    assert_eq!(BackendKind::load(&v), BackendKind::Ollama);
    v.set_meta("agent.backend", b"from a newer version").unwrap();
    assert_eq!(BackendKind::load(&v), BackendKind::Ollama);
}

/// Runs its own loop, and never stops by itself.
struct Endless;

impl Backend for Endless {
    fn turn(&self, _: &Request, tools: &mut Toolbox) -> Result<Vec<Message>, String> {
        loop {
            tools.call("list_states", &json!({}))?;
        }
    }
}

#[test]
fn a_backend_with_a_loop_of_its_own_is_stopped_too() {
    let (_d, v) = vault("endless");
    let vault = Mutex::new(Some(v));
    assert!(run_turn(&Endless, &vault, &[], "?", &|_| {}).unwrap_err().contains("too many steps"));
}
