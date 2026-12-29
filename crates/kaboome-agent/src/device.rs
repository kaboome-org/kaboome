//! A small model on the phone itself, fully offline.
//!
//! The runtime (LiteRT-LM) is an Android library, so the app hands over a
//! [`DeviceModel`]; this module decides what the model gets to see. It is much smaller
//! than the ones on a desktop and reads slowly, so it gets a short prompt (see
//! `compact_prompt`), fewer tools and only the last part of the conversation.
//! What it may do is the same as everywhere: call the `Toolbox`, which only proposes.

use std::cell::Cell;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Message;
use crate::backend::{Backend, Request, Toolbox, tool_loop};
use crate::ollama::{FunctionCall, ToolCall};

/// The model file the app downloads when the user asks for it.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelFile {
    pub name: &'static str,
    pub url: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
}

/// Gemma 4 E2B for LiteRT-LM (Apache-2.0). The address names a fixed revision, and the
/// checksum is compared after the download: another file is never loaded.
pub const MODEL: ModelFile = ModelFile {
    name: "Gemma 4 E2B",
    url: "https://huggingface.co/litert-community/gemma-4-E2B-it-litert-lm/resolve/c6a1202a829ddd234650c1adaebfa7215c935c8b/gemma-4-E2B-it.litertlm",
    bytes: 2_481_831_936,
    sha256: "3bbd6af6e175fec302cf1a0ebbbf13a0dd15a446215e20abec980042d9f27415",
};

/// The tools it gets: the common requests. More of them only make it slower and choose
/// worse.
pub const TOOLS: [&str; 12] = [
    "list_calendar",
    "list_tasks",
    "find_free_time",
    "list_states",
    "review_yesterday",
    "propose_new_task",
    "propose_task_change",
    "propose_checklist_change",
    "propose_new_event",
    "propose_log_work",
    "propose_state",
    "propose_delete",
];

/// How much of the conversation so far goes along, newest first.
const MAX_HISTORY_BYTES: usize = 4 * 1024;
/// A tool result longer than this would fill the model's window.
const MAX_RESULT_BYTES: usize = 6 * 1024;

/// What the model is sent. `system` and `tools` come with the first request of a turn
/// and start a new conversation; later ones only add the results of its tool calls.
#[derive(Debug, Clone, Serialize)]
pub struct Send {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<Value>,
    pub messages: Vec<Message>,
}

/// What it answers.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Reply {
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub calls: Vec<FunctionCall>,
}

/// The runtime on the device.
pub trait DeviceModel: std::marker::Send + Sync {
    fn send(&self, request: &Send) -> Result<Reply, String>;
}

/// The assistant on a model on this device.
pub struct DeviceBackend<M>(pub M);

impl<M: DeviceModel> Backend for DeviceBackend<M> {
    fn small(&self) -> bool {
        true
    }

    fn turn(&self, request: &Request, tools: &mut Toolbox) -> Result<Vec<Message>, String> {
        tools.only(&TOOLS);
        let history = recent(request.history);
        let request = Request { history: &history, ..*request };
        // How much of the conversation the model already has.
        let sent = Cell::new(0);
        tool_loop(&request, tools, &|messages, definitions| {
            let first = sent.get() == 0;
            let new = if first { &messages[1..] } else { &messages[sent.get()..] };
            let reply = self.0.send(&Send {
                system: first.then(|| messages[0].content.clone()),
                tools: first.then(|| definitions.clone()),
                messages: new.iter().map(shortened).collect(),
            })?;
            // Its own answer is the next message; it knows that one.
            sent.set(messages.len() + 1);
            let tool_calls = reply.calls.into_iter().map(|function| ToolCall { function }).collect();
            Ok(Message { tool_calls, ..Message::new("assistant", reply.text) })
        })
    }
}

/// The last messages that fit, without old tool calls and results: the answers say
/// what came of them.
fn recent(history: &[Message]) -> Vec<Message> {
    let mut size = 0;
    let mut out: Vec<Message> = history
        .iter()
        .rev()
        .filter(|m| m.role != "tool" && !m.content.trim().is_empty())
        .take_while(|m| {
            size += m.content.len();
            size <= MAX_HISTORY_BYTES
        })
        .map(|m| Message::new(&m.role, m.content.clone()))
        .collect();
    out.reverse();
    out
}

fn shortened(m: &Message) -> Message {
    let mut m = m.clone();
    if m.role == "tool" && m.content.len() > MAX_RESULT_BYTES {
        let end = m.content.floor_char_boundary(MAX_RESULT_BYTES);
        m.content.truncate(end);
        m.content.push_str("\n… (more; ask for fewer days)");
    }
    m
}
