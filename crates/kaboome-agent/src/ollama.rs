//! Minimal Ollama client (`/api/chat` with tools). Only loopback addresses are
//! accepted, so the agent cannot send calendar contents anywhere else.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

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

pub struct Ollama {
    base: String,
    agent: ureq::Agent,
}

impl Ollama {
    pub fn new(base: &str) -> Result<Self, String> {
        let host = base
            .strip_prefix("http://")
            .and_then(|rest| rest.split(['/', ':']).next())
            .ok_or("Ollama address must start with http://")?;
        if !matches!(host, "127.0.0.1" | "localhost" | "[::1]") {
            return Err(format!("Ollama is only allowed locally, not {host}"));
        }
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            // Local models can take a while for long answers.
            .timeout_global(Some(Duration::from_secs(600)))
            .build()
            .into();
        Ok(Ollama { base: base.trim_end_matches('/').to_owned(), agent })
    }

    /// Installed models that can call tools.
    pub fn tool_models(&self) -> Result<Vec<String>, String> {
        let tags: Value = self.get("/api/tags")?;
        let mut out = Vec::new();
        for m in tags["models"].as_array().into_iter().flatten() {
            let Some(name) = m["name"].as_str() else { continue };
            let show = self.post("/api/show", &serde_json::json!({ "model": name }))?;
            if show["capabilities"].as_array().is_some_and(|c| c.iter().any(|x| x == "tools")) {
                out.push(name.to_owned());
            }
        }
        out.sort();
        Ok(out)
    }

    pub fn chat(&self, model: &str, messages: &[Message], tools: &Value) -> Result<Message, String> {
        let body = serde_json::json!({
            "model": model,
            "messages": messages,
            "tools": tools,
            "stream": false,
            "think": false,
            "options": { "temperature": 0.2 },
        });
        let v = self.post("/api/chat", &body)?;
        serde_json::from_value(v["message"].clone()).map_err(|e| format!("unexpected answer from Ollama: {e}"))
    }

    fn get(&self, path: &str) -> Result<Value, String> {
        let resp = self.agent.get(format!("{}{path}", self.base)).call();
        Self::json(resp)
    }

    fn post(&self, path: &str, body: &Value) -> Result<Value, String> {
        let resp = self.agent.post(format!("{}{path}", self.base)).send_json(body);
        Self::json(resp)
    }

    fn json(resp: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<Value, String> {
        let mut resp = resp.map_err(|e| format!("Ollama not reachable ({e}). Is `ollama serve` running?"))?;
        let status = resp.status().as_u16();
        let v: Value = resp.body_mut().read_json().map_err(|e| format!("Ollama: {e}"))?;
        if status != 200 {
            return Err(format!("Ollama {status}: {}", v["error"].as_str().unwrap_or("unknown error")));
        }
        Ok(v)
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
    }
}
