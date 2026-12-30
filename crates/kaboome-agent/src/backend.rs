//! Which model answers, and the one door to the user's data.
//!
//! A [`Backend`] runs one user turn. It gets the conversation and a [`Toolbox`];
//! it never sees the vault. Whatever the model behind it is, it can only call
//! Kaboome's assistant tools, and those only propose (see `tools`).
//!
//! A model that answers one request at a time (Ollama, a model on the device)
//! uses [`tool_loop`]; a backend that runs the loop itself only calls the toolbox.

use std::collections::HashMap;
use std::sync::Mutex;

use jiff::Timestamp;
use kaboome_core::t;
use kaboome_core::vault::{Shown, Vault};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Message, Step, tools};

const MAX_TOOL_ROUNDS: usize = 12;
/// Tool calls in one turn, whoever runs the loop. A round may hold several.
const MAX_TOOL_CALLS: usize = 60;
const TOO_MANY_STEPS: &str = "The agent needed too many steps and was stopped.";
/// Where this device keeps its choice (`.kaboome`, never synced).
const META_KEY: &str = "agent.backend";

/// The backends a device can choose from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BackendKind {
    /// Ollama on this computer.
    Ollama,
    /// A small model on the phone itself.
    Device,
    /// Claude through the Claude Code CLI. Conversation and context go to Anthropic,
    /// so it needs the user's consent.
    Claude,
}

/// The local model: on a phone there is no Ollama.
impl Default for BackendKind {
    fn default() -> Self {
        if cfg!(any(target_os = "android", target_os = "ios")) { BackendKind::Device } else { BackendKind::Ollama }
    }
}

impl BackendKind {
    pub fn id(self) -> &'static str {
        match self {
            BackendKind::Ollama => "ollama",
            BackendKind::Device => "device",
            BackendKind::Claude => "claude",
        }
    }

    /// This device's choice. Nothing stored, or a value this version does not
    /// know, means the local model.
    pub fn load(v: &Vault) -> Self {
        match v.meta(META_KEY).ok().flatten().as_deref() {
            Some(b"claude") => BackendKind::Claude,
            _ => BackendKind::default(),
        }
    }

    /// Whether what the assistant sees stays on this device.
    pub fn is_local(self) -> bool {
        match self {
            BackendKind::Ollama | BackendKind::Device => true,
            BackendKind::Claude => false,
        }
    }

    /// Keeps the choice. A backend that is not local is only taken with `consent`:
    /// the user has just been told what is sent to whom, and agreed.
    pub fn store(self, v: &Vault, consent: bool) -> Result<(), String> {
        if !self.is_local() && !consent {
            return Err(t!("agent.claudeConsent"));
        }
        v.set_meta(META_KEY, self.id().as_bytes()).map_err(|e| e.to_string())
    }
}

/// What a backend is asked: the system prompt, what was said before, the new message.
pub struct Request<'a> {
    pub system: &'a str,
    /// Without system messages.
    pub history: &'a [Message],
    pub user: &'a str,
}

pub trait Backend: Send + Sync {
    /// Whether it needs the short system prompt.
    fn small(&self) -> bool {
        false
    }

    /// Answers `request`, calling tools through `tools`. Returns the messages that
    /// follow the user's, the last one being the answer.
    fn turn(&self, request: &Request, tools: &mut Toolbox) -> Result<Vec<Message>, String>;
}

/// A change the assistant proposed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proposal {
    /// As it waited in the review right after the tool that proposed it.
    #[serde(flatten)]
    pub shown: Shown,
    /// The stamp of a change that was already waiting on the same item. It is part of this
    /// one now, and somebody else may have made it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waited: Option<String>,
}

/// Key → stamp of everything that waits in the review.
fn waiting(v: &Vault) -> HashMap<String, String> {
    v.review().unwrap_or_default().iter().map(|c| c.shown(v.tz())).map(|s| (s.key, s.stamp)).collect()
}

/// Kaboome's assistant tools for one turn. The vault is locked per call only, not
/// while the model is thinking.
pub struct Toolbox<'a> {
    vault: &'a Mutex<Option<Vault>>,
    on_step: &'a dyn Fn(&Step),
    steps: Vec<Step>,
    /// What was proposed, in order, each item once.
    proposals: Vec<Proposal>,
    /// Only these, for a model that cannot cope with all of them.
    only: Option<&'a [&'a str]>,
    /// Whether `read_context` includes what the assistant noted from the chats.
    learned: bool,
}

impl<'a> Toolbox<'a> {
    pub fn new(vault: &'a Mutex<Option<Vault>>, on_step: &'a dyn Fn(&Step)) -> Self {
        Toolbox { vault, on_step, steps: vec![], proposals: vec![], only: None, learned: true }
    }

    /// The tools there are, in Ollama's format. There are no others.
    pub fn definitions(&self) -> Value {
        let mut all = tools::definitions();
        if let (Some(only), Some(list)) = (self.only, all.as_array_mut()) {
            list.retain(|d| d["function"]["name"].as_str().is_some_and(|n| only.contains(&n)));
        }
        all
    }

    /// Leaves only these tools. The others are not offered and do not run.
    pub fn only(&mut self, names: &'a [&'a str]) {
        self.only = Some(names);
    }

    /// Leaves out what the assistant noted from the chats (`tools::LEARNED`): like the
    /// chats, that may have been meant for the local model only.
    pub fn without_learned(&mut self) {
        self.learned = false;
    }

    pub fn steps(&self) -> &[Step] {
        &self.steps
    }

    pub(crate) fn finish(self) -> (Vec<Step>, Vec<Proposal>) {
        (self.steps, self.proposals)
    }

    /// Notes what a tool proposed, between the review `before` and `after` it.
    fn note(&mut self, keys: Vec<String>, before: &HashMap<String, String>, after: &HashMap<String, String>) {
        for key in keys {
            let known = self.proposals.iter().position(|p| p.shown.key == key);
            let old = before.get(&key);
            let waited = match known.map(|i| &self.proposals[i]) {
                // Nobody touched it since our own change.
                Some(p) if old == Some(&p.shown.stamp) => p.waited.clone(),
                _ => old.cloned(),
            };
            let new = after.get(&key).map(|stamp| Proposal { shown: Shown { key, stamp: stamp.clone() }, waited });
            match (known, new) {
                (Some(i), Some(p)) => self.proposals[i] = p,
                (None, Some(p)) => self.proposals.push(p),
                // The model took its proposal back.
                (Some(i), None) => drop(self.proposals.remove(i)),
                (None, None) => {}
            }
        }
    }

    /// Runs one tool and returns what the model gets to see. `false`: it failed,
    /// and the text says why. An `Err` ends the turn.
    pub fn call(&mut self, name: &str, args: &Value) -> Result<(String, bool), String> {
        if self.steps.len() >= MAX_TOOL_CALLS {
            return Err(TOO_MANY_STEPS.into());
        }
        let (mut before, mut after) = (HashMap::new(), HashMap::new());
        let result = if self.only.is_some_and(|only| !only.contains(&name)) {
            Err(format!("unknown tool {name}"))
        } else {
            let mut guard = self.vault.lock().map_err(|_| "internal error")?;
            let v = guard.as_mut().ok_or("No Kaboome folder open")?;
            let proposing = tools::PROPOSING.contains(&name);
            if proposing {
                before = waiting(v);
            }
            let result = if name == "read_context" && !self.learned {
                Ok(tools::Outcome { text: tools::read_context(v, usize::MAX, false), proposals: vec![] })
            } else {
                tools::execute(v, name, args, Timestamp::now())
            };
            if proposing {
                after = waiting(v);
            }
            result
        };
        let (text, ok) = match result {
            Ok(o) => {
                self.note(o.proposals, &before, &after);
                (o.text, true)
            }
            Err(e) => (format!("Error: {e}"), false),
        };
        let step = Step {
            tool: name.to_owned(),
            args: args.clone(),
            ok,
            summary: text.lines().take(3).collect::<Vec<_>>().join(" · "),
        };
        (self.on_step)(&step);
        self.steps.push(step);
        Ok((text, ok))
    }
}

/// Asks a model once: the conversation and the tool definitions in, its next message out.
pub type Chat<'a> = dyn Fn(&[Message], &Value) -> Result<Message, String> + 'a;

/// Model ↔ tools until the model answers in text.
pub fn tool_loop(request: &Request, tools: &mut Toolbox, chat: &Chat) -> Result<Vec<Message>, String> {
    let definitions = tools.definitions();
    let mut convo = vec![Message::new("system", request.system)];
    convo.extend(request.history.iter().cloned());
    convo.push(Message::new("user", request.user));
    let start = convo.len();

    for _ in 0..MAX_TOOL_ROUNDS {
        let mut reply = chat(&convo, &definitions)?;
        let calls = reply.tool_calls.clone();
        // Small models sometimes end with an empty answer after proposing: then
        // the tool results say what happened.
        if calls.is_empty() && reply.content.trim().is_empty() && !tools.steps().is_empty() {
            reply.content =
                tools.steps().iter().filter(|s| s.ok).map(|s| s.summary.clone()).collect::<Vec<_>>().join("\n");
        }
        convo.push(reply);
        if calls.is_empty() {
            return Ok(convo.split_off(start));
        }
        for call in calls {
            let name = call.function.name;
            let (text, _) = tools.call(&name, &call.function.arguments)?;
            convo.push(Message { tool_name: Some(name), ..Message::new("tool", text) });
        }
    }
    Err(TOO_MANY_STEPS.into())
}
