//! Past conversations with the assistant, kept as plain files in
//! `data/chats/<id>.json` (one per chat): the user can search and reopen them,
//! and the assistant can look up what was said before (`search_chats`,
//! `read_chat`). They stay on this device, like the rest of `data/context/`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use jiff::Timestamp;
use kaboome_core::vault::Vault;
use serde::{Deserialize, Serialize};

use crate::{Message, Proposal};

/// Folder below `data/`.
pub const DIR: &str = "chats";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Chat {
    pub id: String,
    pub title: String,
    pub started: Timestamp,
    pub updated: Timestamp,
    /// What the model saw (user, assistant and tool messages; no system prompt).
    pub messages: Vec<Message>,
    /// What an answer proposed: index of the message → the changes. Kept beside the
    /// messages, which go to the model.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub proposals: BTreeMap<usize, Vec<Proposal>>,
}

/// One entry of a list or search.
#[derive(Debug, Clone, Serialize)]
pub struct Summary {
    pub id: String,
    pub title: String,
    pub started: Timestamp,
    pub updated: Timestamp,
    /// Where the search matched (or the last answer), one line.
    pub snippet: String,
}

fn dir(v: &Vault) -> PathBuf {
    v.data_dir().join(DIR)
}

/// Chat IDs are file names Kaboome made: nothing else is read or written.
fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn path(v: &Vault, id: &str) -> Result<PathBuf, String> {
    if !valid_id(id) {
        return Err(format!("no chat {id:?}"));
    }
    Ok(dir(v).join(format!("{id}.json")))
}

/// Title of a chat: its first user message, shortened.
fn title_of(messages: &[Message]) -> String {
    let first = messages.iter().find(|m| m.role == "user").map(|m| m.content.trim()).unwrap_or_default();
    shorten(first.lines().next().unwrap_or_default(), 70)
}

fn shorten(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_owned();
    }
    let cut: String = s.chars().take(max - 1).collect();
    format!("{}…", cut.trim_end())
}

/// Saves the conversation as chat `id` (a new one when `None`) and returns its ID.
/// `proposed`: the changes the last message proposed.
pub fn save(
    v: &Vault,
    id: Option<&str>,
    messages: &[Message],
    proposed: &[Proposal],
    now: Timestamp,
) -> Result<String, String> {
    let messages: Vec<Message> = messages.iter().filter(|m| m.role != "system").cloned().collect();
    let existing = id.and_then(|id| load(v, id).ok());
    let id = match (id, &existing) {
        (Some(id), _) if valid_id(id) => id.to_owned(),
        _ => {
            let stamp = now.to_zoned_datetime(v.tz().clone()).strftime("%Y-%m-%d-%H%M%S").to_string();
            let mut b = [0u8; 3];
            kaboome_core::crypto::CryptoProvider::random(&kaboome_core::crypto::AwsLc, &mut b)
                .map_err(|e| e.to_string())?;
            format!("{stamp}-{:02x}{:02x}{:02x}", b[0], b[1], b[2])
        }
    };
    let mut proposals = existing.as_ref().map(|c| c.proposals.clone()).unwrap_or_default();
    if !proposed.is_empty() {
        proposals.insert(messages.len().saturating_sub(1), proposed.to_vec());
    }
    let chat = Chat {
        proposals,
        title: existing.as_ref().map(|c| c.title.clone()).unwrap_or_else(|| title_of(&messages)),
        started: existing.as_ref().map_or(now, |c| c.started),
        updated: now,
        messages,
        id: id.clone(),
    };
    std::fs::create_dir_all(dir(v)).map_err(|e| e.to_string())?;
    let json = serde_json::to_string_pretty(&chat).map_err(|e| e.to_string())?;
    let p = path(v, &id)?;
    let tmp = p.with_extension("json.tmp");
    std::fs::write(&tmp, json).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &p).map_err(|e| e.to_string())?;
    Ok(id)
}

pub fn load(v: &Vault, id: &str) -> Result<Chat, String> {
    let text = std::fs::read_to_string(path(v, id)?).map_err(|_| format!("no chat {id:?}"))?;
    serde_json::from_str(&text).map_err(|e| format!("chat {id}: {e}"))
}

pub fn delete(v: &Vault, id: &str) -> Result<(), String> {
    std::fs::remove_file(path(v, id)?).map_err(|e| e.to_string())
}

fn all(v: &Vault) -> Vec<Chat> {
    let Ok(entries) = std::fs::read_dir(dir(v)) else { return vec![] };
    let mut out: Vec<Chat> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let id = name.strip_suffix(".json")?;
            load(v, id).ok()
        })
        .collect();
    out.sort_by_key(|c| std::cmp::Reverse(c.updated));
    out
}

/// The line around the first match of `words` (all must occur in the chat).
fn matching(chat: &Chat, words: &[String]) -> Option<String> {
    let texts: Vec<&str> = std::iter::once(chat.title.as_str())
        .chain(chat.messages.iter().filter(|m| m.role == "user" || m.role == "assistant").map(|m| m.content.as_str()))
        .collect();
    let all = texts.join("\n").to_lowercase();
    if !words.iter().all(|w| all.contains(w.as_str())) {
        return None;
    }
    let Some(first) = words.first() else {
        let last = chat.messages.iter().rev().find(|m| m.role == "assistant" && !m.content.trim().is_empty());
        return Some(shorten(last.map_or("", |m| m.content.lines().next().unwrap_or_default()), 120));
    };
    texts
        .iter()
        .flat_map(|t| t.lines())
        .find(|l| l.to_lowercase().contains(first.as_str()))
        .map(|l| shorten(l.trim(), 120))
}

/// Chats, newest first; with a query only those containing every word of it.
pub fn search(v: &Vault, query: &str, limit: usize) -> Vec<Summary> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    all(v)
        .into_iter()
        .filter_map(|c| {
            let snippet = matching(&c, &words)?;
            Some(Summary { id: c.id, title: c.title, started: c.started, updated: c.updated, snippet })
        })
        .take(limit)
        .collect()
}

/// A chat as text for the assistant: what was said, without tool results.
pub fn transcript(chat: &Chat, max: usize) -> String {
    let mut out = format!("Chat {} “{}”, started {}\n", chat.id, chat.title, chat.started);
    for m in &chat.messages {
        let who = match m.role.as_str() {
            "user" => "User",
            "assistant" if !m.content.trim().is_empty() => "Assistant",
            _ => continue,
        };
        let line = format!("\n{who}: {}\n", m.content.trim());
        if out.len() + line.len() > max {
            out.push_str("\n… (shortened)");
            break;
        }
        out.push_str(&line);
    }
    out
}
