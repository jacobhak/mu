//! ACP JSON-RPC 2.0 wire types and parsers for `antigravity acp`.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fmt;

/// JSON-RPC 2.0 error object returned by the ACP server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JsonRpcError {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl fmt::Display for JsonRpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ACP error {}: {}", self.code, self.message)
    }
}

impl std::error::Error for JsonRpcError {}

/// Returns `true` when an ACP JSON-RPC error indicates missing or expired authentication.
///
/// Antigravity ACP returns `{"code": -32000, "message": "Authentication required"}` on
/// unauthenticated `session/new`.
pub fn is_auth_error(err: &JsonRpcError) -> bool {
    if err.code == -32000 {
        return true;
    }
    let lower = err.message.to_ascii_lowercase();
    lower.contains("authentication required")
        || lower.contains("not authenticated")
        || lower.contains("unauthorized")
        || lower.contains("login required")
        || lower.contains("not logged in")
}

/// Server identity returned by `initialize`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentInfo {
    pub name: String,
    pub version: String,
}

/// Authentication method advertised by `initialize`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthMethod {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
}

/// Parsed `initialize` response from `antigravity acp`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InitializeResult {
    pub protocol_version: u64,
    pub agent_info: AgentInfo,
    pub supports_system_prompt_append: bool,
    pub supports_tier: bool,
    pub supports_resume: bool,
    pub supports_close: bool,
    pub supports_list: bool,
    pub auth_methods: Vec<AuthMethod>,
}

/// Parse an `initialize` RPC `result` object.
pub fn parse_initialize_result(v: &Value) -> InitializeResult {
    let protocol_version = v.get("protocolVersion").and_then(Value::as_u64).unwrap_or(1);
    let agent_info = AgentInfo {
        name: v.pointer("/agentInfo/name").and_then(Value::as_str).unwrap_or("Antigravity ACP Server").to_string(),
        version: v.pointer("/agentInfo/version").and_then(Value::as_str).unwrap_or_default().to_string(),
    };
    let caps = v.get("agentCapabilities").unwrap_or(&Value::Null);
    let supports_system_prompt_append =
        caps.pointer("/_meta/antigravity/systemPrompt/append").and_then(Value::as_bool).unwrap_or(false);
    let supports_tier = caps.pointer("/_meta/antigravity/tier").and_then(Value::as_bool).unwrap_or(false);
    let session_caps = caps.get("sessionCapabilities").unwrap_or(&Value::Null);
    let supports_resume = session_caps.get("resume").is_some_and(|x| !x.is_null());
    let supports_close = session_caps.get("close").is_some_and(|x| !x.is_null());
    let supports_list = session_caps.get("list").is_some_and(|x| !x.is_null());

    let auth_methods = v
        .get("authMethods")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|m| {
                    let id = m.get("id").and_then(Value::as_str)?.to_string();
                    let name = m.get("name").and_then(Value::as_str).unwrap_or(&id).to_string();
                    let description = m.get("description").and_then(Value::as_str).map(String::from);
                    Some(AuthMethod { id, name, description })
                })
                .collect()
        })
        .unwrap_or_default();

    InitializeResult {
        protocol_version,
        agent_info,
        supports_system_prompt_append,
        supports_tier,
        supports_resume,
        supports_close,
        supports_list,
        auth_methods,
    }
}

/// Model entry advertised by `session/new` (`models.availableModels`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelInfo {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
}

/// One selectable value of a `ConfigOption`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigOptionValue {
    pub value: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
}

/// One ACP session configuration option (e.g. `model`, `thought_level`, `mode`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigOption {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub category: Option<String>,
    pub current_value: String,
    #[serde(default)]
    pub options: Vec<ConfigOptionValue>,
}

/// Subscription tier metadata returned in `_meta.antigravity.tier`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TierInfo {
    pub name: String,
    pub id: String,
    #[serde(default)]
    pub upgrade_uri: Option<String>,
}

/// Parsed `session/new` or `session/resume` response.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionNewResult {
    pub session_id: String,
    pub current_model_id: Option<String>,
    pub available_models: Vec<ModelInfo>,
    pub config_options: Vec<ConfigOption>,
    pub tier: Option<TierInfo>,
}

/// Parse a `configOptions` JSON array.
pub fn parse_config_options(v: &Value) -> Vec<ConfigOption> {
    v.as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|opt| {
                    let id = opt.get("id").and_then(Value::as_str)?.to_string();
                    let name = opt.get("name").and_then(Value::as_str).unwrap_or(&id).to_string();
                    let category = opt.get("category").and_then(Value::as_str).map(String::from);
                    let current_value = opt.get("currentValue").and_then(Value::as_str).unwrap_or_default().to_string();
                    let options = opt
                        .get("options")
                        .and_then(Value::as_array)
                        .map(|vals| {
                            vals.iter()
                                .filter_map(|item| {
                                    let value = item.get("value").and_then(Value::as_str)?.to_string();
                                    let label = item.get("name").and_then(Value::as_str).unwrap_or(&value).to_string();
                                    let description = item.get("description").and_then(Value::as_str).map(String::from);
                                    Some(ConfigOptionValue { value, name: label, description })
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    Some(ConfigOption { id, name, category, current_value, options })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Parse a `session/new` or `session/resume` RPC `result` object.
pub fn parse_session_new_result(v: &Value) -> SessionNewResult {
    let session_id = v.get("sessionId").and_then(Value::as_str).unwrap_or_default().to_string();
    let config_options = v.get("configOptions").map(parse_config_options).unwrap_or_default();

    // Prefer `configOptions[id == "model"]` over the legacy `/models/availableModels` list:
    // Antigravity flattens effort variants (`gemini-4-neon-high`, `gemini-4-neon-low`, ...) into
    // `availableModels`, whereas `configOptions` separates base model IDs from `thought_level`.
    let model_opt = config_options.iter().find(|c| c.id == "model" || c.category.as_deref() == Some("model"));
    let current_model_id = model_opt
        .map(|c| c.current_value.as_str())
        .filter(|s| !s.is_empty())
        .map(String::from)
        .or_else(|| v.pointer("/models/currentModelId").and_then(Value::as_str).map(String::from));
    let available_models = model_opt
        .filter(|c| !c.options.is_empty())
        .map(|c| {
            c.options
                .iter()
                .map(|o| ModelInfo { id: o.value.clone(), name: o.name.clone(), description: o.description.clone() })
                .collect()
        })
        .unwrap_or_else(|| {
            v.pointer("/models/availableModels")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|m| {
                            let id = m.get("modelId").and_then(Value::as_str)?.to_string();
                            let name = m.get("name").and_then(Value::as_str).unwrap_or(&id).to_string();
                            let description = m.get("description").and_then(Value::as_str).map(String::from);
                            Some(ModelInfo { id, name, description })
                        })
                        .collect()
                })
                .unwrap_or_default()
        });

    let tier = v.pointer("/_meta/antigravity/tier").and_then(|t| {
        let name = t.get("name").and_then(Value::as_str)?.to_string();
        let id = t.get("id").and_then(Value::as_str).unwrap_or_default().to_string();
        let upgrade_uri = t.get("upgradeUri").and_then(Value::as_str).map(String::from);
        Some(TierInfo { name, id, upgrade_uri })
    });

    SessionNewResult { session_id, current_model_id, available_models, config_options, tier }
}

/// Header pair for an HTTP MCP server entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpHeader {
    pub name: String,
    pub value: String,
}

/// Environment variable pair for a stdio MCP server entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvVar {
    pub name: String,
    pub value: String,
}

/// MCP server attachment passed to `session/new` or `session/resume`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpServerConfig {
    Http { name: String, url: String, headers: Vec<HttpHeader> },
    Stdio { name: String, command: String, args: Vec<String>, env: Vec<EnvVar> },
}

impl McpServerConfig {
    pub fn to_wire(&self) -> Value {
        match self {
            Self::Http { name, url, headers } => json!({
                "type": "http",
                "name": name,
                "url": url,
                "headers": headers,
            }),
            Self::Stdio { name, command, args, env } => json!({
                "name": name,
                "command": command,
                "args": args,
                "env": env,
            }),
        }
    }
}

/// Content block passed in `session/prompt.params.prompt`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentBlock {
    Text { text: String },
    Image { data: String, mime_type: String },
}

impl ContentBlock {
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text { text: text.into() }
    }

    pub fn image(data: impl Into<String>, mime_type: impl Into<String>) -> Self {
        Self::Image { data: data.into(), mime_type: mime_type.into() }
    }

    pub fn to_wire(&self) -> Value {
        match self {
            Self::Text { text } => json!({ "type": "text", "text": text }),
            Self::Image { data, mime_type } => json!({
                "type": "image",
                "data": data,
                "mimeType": mime_type,
            }),
        }
    }
}

/// Token usage reported at the end of `session/prompt`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_read_tokens: u64,
    pub cached_write_tokens: u64,
    pub thought_tokens: u64,
    pub total_tokens: u64,
}

/// Parsed `session/prompt` response.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptResult {
    pub stop_reason: String,
    pub usage: Option<PromptUsage>,
}

pub fn parse_prompt_result(v: &Value) -> PromptResult {
    let stop_reason = v.get("stopReason").and_then(Value::as_str).unwrap_or("end_turn").to_string();
    let usage = v.get("usage").map(|u| PromptUsage {
        input_tokens: u.get("inputTokens").and_then(Value::as_u64).unwrap_or(0),
        output_tokens: u.get("outputTokens").and_then(Value::as_u64).unwrap_or(0),
        cached_read_tokens: u.get("cachedReadTokens").and_then(Value::as_u64).unwrap_or(0),
        cached_write_tokens: u.get("cachedWriteTokens").and_then(Value::as_u64).unwrap_or(0),
        thought_tokens: u.get("thoughtTokens").and_then(Value::as_u64).unwrap_or(0),
        total_tokens: u.get("totalTokens").and_then(Value::as_u64).unwrap_or(0),
    });
    PromptResult { stop_reason, usage }
}

/// One `session/update` notification payload.
#[derive(Debug, Clone, PartialEq)]
pub enum SessionUpdate {
    AgentMessageChunk {
        text: String,
    },
    AgentThoughtChunk {
        text: String,
    },
    ToolCall {
        tool_call_id: String,
        title: String,
        kind: Option<String>,
        status: Option<String>,
        raw_input: Option<Value>,
        raw_output: Option<Value>,
    },
    ToolCallUpdate {
        tool_call_id: String,
        title: Option<String>,
        kind: Option<String>,
        status: Option<String>,
        raw_input: Option<Value>,
        raw_output: Option<Value>,
        content: Option<Value>,
    },
    UsageUpdate {
        used: u64,
        size: u64,
    },
    SessionInfoUpdate {
        title: Option<String>,
    },
    ConfigOptionUpdate {
        config_options: Vec<ConfigOption>,
    },
    Other {
        kind: String,
        raw: Value,
    },
}

/// Parse the `params.update` object of a `session/update` notification.
pub fn parse_session_update(update: &Value) -> SessionUpdate {
    let kind = update.get("sessionUpdate").and_then(Value::as_str).unwrap_or_default();
    match kind {
        "agent_message_chunk" => {
            let text = update.pointer("/content/text").and_then(Value::as_str).unwrap_or_default().to_string();
            SessionUpdate::AgentMessageChunk { text }
        }
        "agent_thought_chunk" => {
            let text = update.pointer("/content/text").and_then(Value::as_str).unwrap_or_default().to_string();
            SessionUpdate::AgentThoughtChunk { text }
        }
        "tool_call" => SessionUpdate::ToolCall {
            tool_call_id: update.get("toolCallId").and_then(Value::as_str).unwrap_or_default().to_string(),
            title: update.get("title").and_then(Value::as_str).unwrap_or_default().to_string(),
            kind: update.get("kind").and_then(Value::as_str).map(String::from),
            status: update.get("status").and_then(Value::as_str).map(String::from),
            raw_input: update.get("rawInput").cloned(),
            raw_output: update.get("rawOutput").cloned(),
        },
        "tool_call_update" => SessionUpdate::ToolCallUpdate {
            tool_call_id: update.get("toolCallId").and_then(Value::as_str).unwrap_or_default().to_string(),
            title: update.get("title").and_then(Value::as_str).map(String::from),
            kind: update.get("kind").and_then(Value::as_str).map(String::from),
            status: update.get("status").and_then(Value::as_str).map(String::from),
            raw_input: update.get("rawInput").cloned(),
            raw_output: update.get("rawOutput").cloned(),
            content: update.get("content").cloned(),
        },
        "usage_update" => SessionUpdate::UsageUpdate {
            used: update.get("used").and_then(Value::as_u64).unwrap_or(0),
            size: update.get("size").and_then(Value::as_u64).unwrap_or(0),
        },
        "session_info_update" => {
            SessionUpdate::SessionInfoUpdate { title: update.get("title").and_then(Value::as_str).map(String::from) }
        }
        "config_option_update" => SessionUpdate::ConfigOptionUpdate {
            config_options: update.get("configOptions").map(parse_config_options).unwrap_or_default(),
        },
        other => SessionUpdate::Other { kind: other.to_string(), raw: update.clone() },
    }
}

/// Permission choice offered by `session/request_permission`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionOption {
    pub option_id: String,
    pub name: String,
    pub kind: String,
}

/// Server-initiated `session/request_permission` request.
#[derive(Debug, Clone, PartialEq)]
pub struct PermissionRequest {
    pub rpc_id: Value,
    pub session_id: String,
    pub tool_call_id: String,
    pub name: Option<String>,
    pub title: String,
    pub kind: Option<String>,
    pub raw_input: Option<Value>,
    pub options: Vec<PermissionOption>,
}

impl PermissionRequest {
    /// Pick the first option matching any of the preferred `kind`s (e.g. `["allow_once", "allow_always"]`).
    pub fn find_option(&self, preferred_kinds: &[&str]) -> Option<&str> {
        for wanted in preferred_kinds {
            if let Some(opt) = self.options.iter().find(|o| o.kind == *wanted) {
                return Some(opt.option_id.as_str());
            }
        }
        None
    }
}

/// Parse a server-initiated `session/request_permission` request.
pub fn parse_permission_request(rpc_id: Value, params: &Value) -> PermissionRequest {
    let session_id = params.get("sessionId").and_then(Value::as_str).unwrap_or_default().to_string();
    let tc = params.get("toolCall").unwrap_or(&Value::Null);
    let tool_call_id = tc.get("toolCallId").and_then(Value::as_str).unwrap_or_default().to_string();
    let name = tc.get("name").and_then(Value::as_str).map(String::from);
    let title = tc.get("title").and_then(Value::as_str).unwrap_or_default().to_string();
    let kind = tc.get("kind").and_then(Value::as_str).map(String::from);
    let raw_input = tc.get("rawInput").cloned();
    let options = params
        .get("options")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|o| {
                    let option_id = o.get("optionId").and_then(Value::as_str)?.to_string();
                    let name = o.get("name").and_then(Value::as_str).unwrap_or(&option_id).to_string();
                    let kind = o.get("kind").and_then(Value::as_str).unwrap_or_default().to_string();
                    Some(PermissionOption { option_id, name, kind })
                })
                .collect()
        })
        .unwrap_or_default();

    PermissionRequest { rpc_id, session_id, tool_call_id, name, title, kind, raw_input, options }
}

/// Reply payload for `session/request_permission`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionDecision {
    Selected(String),
    Cancelled,
}

impl PermissionDecision {
    pub fn to_wire(&self) -> Value {
        match self {
            Self::Selected(option_id) => json!({
                "outcome": {
                    "outcome": "selected",
                    "optionId": option_id,
                }
            }),
            Self::Cancelled => json!({
                "outcome": {
                    "outcome": "cancelled",
                }
            }),
        }
    }
}

/// Events delivered from the ACP stdout reader to the caller.
#[derive(Debug)]
pub enum Inbound {
    Update { session_id: String, update: SessionUpdate },
    PermissionRequest(PermissionRequest),
    ServerRequest { rpc_id: Value, method: String, params: Value },
    Eof { exit_code: Option<i32>, stderr_tail: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_initialize_and_capabilities() {
        let v = json!({
            "protocolVersion": 1,
            "agentInfo": { "name": "Antigravity ACP Server", "version": "1.5.20" },
            "agentCapabilities": {
                "_meta": { "antigravity": { "tier": true, "systemPrompt": { "append": true } } },
                "sessionCapabilities": { "resume": {}, "close": {}, "list": {} }
            },
            "authMethods": [
                { "id": "oauth-personal", "name": "Google Account" }
            ]
        });
        let init = parse_initialize_result(&v);
        assert_eq!(init.protocol_version, 1);
        assert_eq!(init.agent_info.version, "1.5.20");
        assert!(init.supports_system_prompt_append);
        assert!(init.supports_tier);
        assert!(init.supports_resume);
        assert!(init.supports_close);
        assert!(init.supports_list);
        assert_eq!(init.auth_methods.len(), 1);
    }

    #[test]
    fn parses_session_new_and_tier() {
        let v = json!({
            "sessionId": "sess-1",
            "models": {
                "currentModelId": "gemini-4-neon-low",
                "availableModels": [
                    { "modelId": "gemini-4-neon-low", "name": "Gemini 4 Neon (Low)" }
                ]
            },
            "configOptions": [
                {
                    "id": "thought_level",
                    "name": "Thought Level",
                    "category": "thought_level",
                    "currentValue": "low",
                    "options": [{ "value": "low", "name": "Low" }, { "value": "high", "name": "High" }]
                }
            ],
            "_meta": {
                "antigravity": {
                    "tier": { "name": "Google AI Pro", "id": "g1-pro-tier" }
                }
            }
        });
        let res = parse_session_new_result(&v);
        assert_eq!(res.session_id, "sess-1");
        assert_eq!(res.current_model_id.as_deref(), Some("gemini-4-neon-low"));
        assert_eq!(res.available_models.len(), 1);
        assert_eq!(res.config_options.len(), 1);
        assert_eq!(res.tier.as_ref().map(|t| t.name.as_str()), Some("Google AI Pro"));
    }

    #[test]
    fn prefers_config_option_models_over_flattened_available_models() {
        let v = json!({
            "sessionId": "sess-2",
            "models": {
                "currentModelId": "gemini-4-neon-high",
                "availableModels": [
                    { "modelId": "gemini-4-neon-low", "name": "Gemini 4 Neon (Low)" },
                    { "modelId": "gemini-4-neon-high", "name": "Gemini 4 Neon (High)" }
                ]
            },
            "configOptions": [
                {
                    "id": "model",
                    "name": "Model",
                    "category": "model",
                    "currentValue": "gemini-4-neon",
                    "options": [
                        { "value": "gemini-4-neon", "name": "Gemini 4 Neon" },
                        { "value": "claude-opus-5-5", "name": "Claude Opus 5.5" }
                    ]
                },
                {
                    "id": "thought_level",
                    "name": "Thought Level",
                    "category": "thought_level",
                    "currentValue": "high",
                    "options": [{ "value": "low", "name": "Low" }, { "value": "high", "name": "High" }]
                }
            ]
        });
        let res = parse_session_new_result(&v);
        assert_eq!(res.current_model_id.as_deref(), Some("gemini-4-neon"));
        let ids: Vec<&str> = res.available_models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["gemini-4-neon", "claude-opus-5-5"]);
        assert_eq!(res.available_models[0].name, "Gemini 4 Neon");
    }

    #[test]
    fn classifies_auth_errors() {
        assert!(is_auth_error(&JsonRpcError { code: -32000, message: "Authentication required".into(), data: None }));
        assert!(!is_auth_error(&JsonRpcError { code: -32602, message: "Invalid params".into(), data: None }));
    }
}
