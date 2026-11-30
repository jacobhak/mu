//! Typed NDJSON protocol messages exchanged with `claude -p` in stream-json mode.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Minimum tested Claude Code version.
pub const MIN_CLAUDE_VERSION: (u32, u32, u32) = (2, 1, 332);

/// Parse a `claude --version` string (e.g. `"2.1.332 (Claude Code)"` or `"2.1.332"`) into `(major, minor, patch)`.
pub fn parse_version(raw: &str) -> Option<(u32, u32, u32)> {
    let token = raw.split_whitespace().next()?;
    let token = token.strip_prefix('v').unwrap_or(token);
    let mut parts = token.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch_str = parts.next()?;
    let patch_digits: String = patch_str.chars().take_while(|c| c.is_ascii_digit()).collect();
    if patch_digits.is_empty() {
        return None;
    }
    let patch = patch_digits.parse().ok()?;
    Some((major, minor, patch))
}

pub fn version_supported(v: (u32, u32, u32)) -> bool {
    v >= MIN_CLAUDE_VERSION
}

/// Priority hint for a stdin user message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PromptPriority {
    Next,
    Later,
    Now,
}

/// A user message written to Claude Code's stdin.
#[derive(Debug, Clone)]
pub struct UserMessage {
    /// String or array of content blocks.
    pub content: Value,
    pub uuid: Option<String>,
    pub priority: Option<PromptPriority>,
    pub client_composed: bool,
    pub should_query: Option<bool>,
    pub session_id: String,
    pub parent_tool_use_id: Option<String>,
}

impl UserMessage {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            content: Value::String(text.into()),
            uuid: None,
            priority: None,
            client_composed: true,
            should_query: None,
            session_id: "default".to_string(),
            parent_tool_use_id: None,
        }
    }

    pub fn blocks(blocks: Vec<Value>) -> Self {
        Self {
            content: Value::Array(blocks),
            uuid: None,
            priority: None,
            client_composed: true,
            should_query: None,
            session_id: "default".to_string(),
            parent_tool_use_id: None,
        }
    }

    pub fn with_uuid(mut self, uuid: impl Into<String>) -> Self {
        self.uuid = Some(uuid.into());
        self
    }

    pub fn with_priority(mut self, priority: PromptPriority) -> Self {
        self.priority = Some(priority);
        self
    }

    pub fn with_should_query(mut self, should_query: bool) -> Self {
        self.should_query = Some(should_query);
        self
    }

    pub fn with_session_id(mut self, session_id: impl Into<String>) -> Self {
        self.session_id = session_id.into();
        self
    }

    pub fn to_wire(&self) -> Value {
        let mut obj = json!({
            "type": "user",
            "message": {
                "role": "user",
                "content": self.content,
            },
            "parent_tool_use_id": self.parent_tool_use_id,
            "session_id": self.session_id,
        });
        if let Some(map) = obj.as_object_mut() {
            if let Some(uuid) = &self.uuid {
                map.insert("uuid".to_string(), Value::String(uuid.clone()));
            }
            if let Some(priority) = self.priority {
                map.insert("priority".to_string(), serde_json::to_value(priority).unwrap_or(Value::Null));
            }
            if self.client_composed {
                map.insert("client_composed".to_string(), Value::Bool(true));
            }
            if let Some(sq) = self.should_query {
                map.insert("shouldQuery".to_string(), Value::Bool(sq));
            }
        }
        obj
    }
}

/// Model metadata advertised by `initialize`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelInfo {
    /// Selector value passed to `--model` (e.g. `"sonnet"`, `"haiku"`, `"claude-sonnet-4-6"`).
    pub value: String,
    #[serde(default, alias = "displayName")]
    pub display_name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, alias = "supportsEffort")]
    pub supports_effort: Option<bool>,
}

/// Parse models from an `initialize` control response.
pub fn parse_init_models(init_response: &Value) -> Vec<ModelInfo> {
    let Some(arr) = init_response.get("models").and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|item| {
            let value = item.get("value").or_else(|| item.get("id")).and_then(Value::as_str)?.trim().to_string();
            if value.is_empty() {
                return None;
            }
            let display_name = item
                .get("displayName")
                .or_else(|| item.get("display_name"))
                .and_then(Value::as_str)
                .unwrap_or(&value)
                .to_string();
            let description = item.get("description").and_then(Value::as_str).unwrap_or("").to_string();
            let supports_effort = item.get("supportsEffort").and_then(Value::as_bool);
            Some(ModelInfo { value, display_name, description, supports_effort })
        })
        .collect()
}

/// Parsed `system` / `init` event.
#[derive(Debug, Clone)]
pub struct SystemInit {
    pub session_id: String,
    pub model: String,
    pub tools: Vec<String>,
    pub mcp_servers: Vec<McpServerStatus>,
    pub raw: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServerStatus {
    pub name: String,
    pub status: String,
    pub source: Option<String>,
}

/// Parsed `result` event at the end of a turn.
#[derive(Debug, Clone)]
pub struct ResultFrame {
    pub subtype: String,
    pub is_error: bool,
    pub num_turns: u64,
    pub total_cost_usd: Option<f64>,
    pub usage: Value,
    pub model_usage: Value,
    pub session_id: Option<String>,
    pub stop_reason: Option<String>,
    pub result_text: Option<String>,
    pub errors: Vec<String>,
    pub raw: Value,
}

/// Non-control events emitted by Claude Code on stdout.
#[derive(Debug, Clone)]
pub enum StreamFrame {
    SystemInit(SystemInit),
    StreamEvent { event: Value, parent_tool_use_id: Option<String> },
    Assistant { message: Value, parent_tool_use_id: Option<String>, uuid: Option<String> },
    User { message: Value, parent_tool_use_id: Option<String>, uuid: Option<String>, is_replay: bool },
    Result(ResultFrame),
    TaskStarted(Value),
    TaskProgress(Value),
    TaskNotification(Value),
    CompactBoundary(Value),
    Other { kind: String, raw: Value },
}

/// CLI-initiated `control_request` that requires a host reply (unless cancelled).
#[derive(Debug, Clone)]
pub struct HostRequest {
    pub request_id: String,
    pub epoch: u64,
    pub kind: HostRequestKind,
}

#[derive(Debug, Clone)]
pub enum HostRequestKind {
    McpMessage { server_name: String, message: Value },
    CanUseTool { tool_name: String, input: Value, tool_use_id: Option<String>, agent_id: Option<String>, raw: Value },
    HookCallback { callback_id: String, tool_use_id: Option<String>, input: Value },
    Unknown { subtype: String, raw: Value },
}

/// Host reply to a `HostRequest`.
#[derive(Debug, Clone)]
pub enum HostReply {
    Success(Value),
    Error(String),
}

/// Every inbound item delivered by `Client` to its owner.
#[derive(Debug, Clone)]
pub enum Inbound {
    Event(StreamFrame),
    HostRequest(HostRequest),
    HostCancel { request_id: String, epoch: u64 },
    Exited { epoch: u64, status: Option<i32>, stderr_tail: String },
}

pub(crate) fn parse_host_request(v: &Value, epoch: u64) -> HostRequest {
    let request_id = v.get("request_id").and_then(Value::as_str).unwrap_or("").to_string();
    let body = v.get("request").cloned().unwrap_or(Value::Null);
    let subtype = body.get("subtype").and_then(Value::as_str).unwrap_or("");
    let kind = match subtype {
        "mcp_message" => HostRequestKind::McpMessage {
            server_name: body.get("server_name").and_then(Value::as_str).unwrap_or("").to_string(),
            message: body.get("message").cloned().unwrap_or(Value::Null),
        },
        "can_use_tool" => HostRequestKind::CanUseTool {
            tool_name: body.get("tool_name").and_then(Value::as_str).unwrap_or("").to_string(),
            input: body.get("input").cloned().unwrap_or_else(|| json!({})),
            tool_use_id: body.get("tool_use_id").and_then(Value::as_str).map(String::from),
            agent_id: body.get("agent_id").and_then(Value::as_str).map(String::from),
            raw: body,
        },
        "hook_callback" => HostRequestKind::HookCallback {
            callback_id: body.get("callback_id").and_then(Value::as_str).unwrap_or("").to_string(),
            tool_use_id: body.get("tool_use_id").and_then(Value::as_str).map(String::from),
            input: body.get("input").cloned().unwrap_or(Value::Null),
        },
        other => HostRequestKind::Unknown { subtype: other.to_string(), raw: body },
    };
    HostRequest { request_id, epoch, kind }
}

pub(crate) fn parse_stream_frame(v: Value) -> StreamFrame {
    let kind = v.get("type").and_then(Value::as_str).unwrap_or("").to_string();
    match kind.as_str() {
        "system" => {
            let subtype = v.get("subtype").and_then(Value::as_str).unwrap_or("");
            match subtype {
                "init" => {
                    let session_id = v.get("session_id").and_then(Value::as_str).unwrap_or("").to_string();
                    let model = v.get("model").and_then(Value::as_str).unwrap_or("").to_string();
                    let tools = v
                        .get("tools")
                        .and_then(Value::as_array)
                        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                        .unwrap_or_default();
                    let mcp_servers = v
                        .get("mcp_servers")
                        .and_then(Value::as_array)
                        .map(|a| {
                            a.iter()
                                .filter_map(|x| {
                                    Some(McpServerStatus {
                                        name: x.get("name").and_then(Value::as_str)?.to_string(),
                                        status: x.get("status").and_then(Value::as_str).unwrap_or("").to_string(),
                                        source: x.get("source").and_then(Value::as_str).map(String::from),
                                    })
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    StreamFrame::SystemInit(SystemInit { session_id, model, tools, mcp_servers, raw: v })
                }
                "task_started" => StreamFrame::TaskStarted(v),
                "task_progress" => StreamFrame::TaskProgress(v),
                "task_notification" => StreamFrame::TaskNotification(v),
                "compact_boundary" => StreamFrame::CompactBoundary(v),
                _ => StreamFrame::Other { kind: format!("system/{subtype}"), raw: v },
            }
        }
        "stream_event" => {
            let parent_tool_use_id = v.get("parent_tool_use_id").and_then(Value::as_str).map(String::from);
            let event = v.get("event").cloned().unwrap_or(Value::Null);
            StreamFrame::StreamEvent { event, parent_tool_use_id }
        }
        "assistant" => {
            let parent_tool_use_id = v.get("parent_tool_use_id").and_then(Value::as_str).map(String::from);
            let uuid = v.get("uuid").and_then(Value::as_str).map(String::from);
            let message = v.get("message").cloned().unwrap_or(Value::Null);
            StreamFrame::Assistant { message, parent_tool_use_id, uuid }
        }
        "user" => {
            let parent_tool_use_id = v.get("parent_tool_use_id").and_then(Value::as_str).map(String::from);
            let uuid = v.get("uuid").and_then(Value::as_str).map(String::from);
            let is_replay = v.get("isReplay").and_then(Value::as_bool).unwrap_or(false);
            let message = v.get("message").cloned().unwrap_or(Value::Null);
            StreamFrame::User { message, parent_tool_use_id, uuid, is_replay }
        }
        "result" => {
            let subtype = v.get("subtype").and_then(Value::as_str).unwrap_or("").to_string();
            let is_error = v.get("is_error").and_then(Value::as_bool).unwrap_or(false);
            let num_turns = v.get("num_turns").and_then(Value::as_u64).unwrap_or(0);
            let total_cost_usd = v.get("total_cost_usd").and_then(Value::as_f64);
            let usage = v.get("usage").cloned().unwrap_or(Value::Null);
            let model_usage = v.get("modelUsage").cloned().unwrap_or(Value::Null);
            let session_id = v.get("session_id").and_then(Value::as_str).map(String::from);
            let stop_reason = v.get("stop_reason").and_then(Value::as_str).map(String::from);
            let result_text = v.get("result").and_then(Value::as_str).map(String::from);
            let errors = v
                .get("errors")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                .unwrap_or_default();
            StreamFrame::Result(ResultFrame {
                subtype,
                is_error,
                num_turns,
                total_cost_usd,
                usage,
                model_usage,
                session_id,
                stop_reason,
                result_text,
                errors,
                raw: v,
            })
        }
        _ => StreamFrame::Other { kind, raw: v },
    }
}

/// Detect auth/login error messages even when the CLI reports them in a success-shaped result.
pub fn classify_auth_error(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("not logged in")
        || lower.contains("please run /login")
        || lower.contains("claude auth login")
        || lower.contains("invalid api key")
        || lower.contains("authentication_error")
        || lower.contains("oauth token has expired")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_versions() {
        assert_eq!(parse_version("2.1.332 (Claude Code)"), Some((2, 1, 332)));
        assert_eq!(parse_version("v2.2.0-beta.1"), Some((2, 2, 0)));
        assert!(version_supported((2, 1, 332)));
        assert!(version_supported((2, 2, 0)));
        assert!(!version_supported((2, 1, 331)));
        assert_eq!(parse_version("garbage"), None);
    }

    #[test]
    fn user_message_wire_format() {
        let msg = UserMessage::text("hi").with_uuid("u-1").with_priority(PromptPriority::Next).with_should_query(false);
        let wire = msg.to_wire();
        assert_eq!(wire["type"], "user");
        assert_eq!(wire["message"]["content"], "hi");
        assert_eq!(wire["uuid"], "u-1");
        assert_eq!(wire["priority"], "next");
        assert_eq!(wire["client_composed"], true);
        assert_eq!(wire["shouldQuery"], false);
    }

    #[test]
    fn classifies_auth_errors() {
        assert!(classify_auth_error("Not logged in · Please run /login"));
        assert!(classify_auth_error("Error: Invalid API key"));
        assert!(!classify_auth_error("OK"));
    }
}
