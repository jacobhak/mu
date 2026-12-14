//! Typed JSON-RPC 2.0 wire types and parsers for `codex app-server --listen stdio://`.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// A JSON-RPC 2.0 error object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JsonRpcError {
    pub code: i64,
    pub message: String,
    #[serde(default)]
    pub data: Option<Value>,
}

impl std::fmt::Display for JsonRpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "JSON-RPC error {}: {}", self.code, self.message)
    }
}

/// Top-level inbound line from `codex app-server`.
#[derive(Debug, Clone)]
pub enum Inbound {
    /// Reply to a client-initiated request.
    Response { id: u64, result: Result<Value, JsonRpcError> },
    /// Server-initiated request requiring a JSON-RPC reply (approvals, user input, etc.).
    ServerRequest { id: Value, method: String, params: Value },
    /// Server notification (no reply).
    Notification { method: String, params: Value },
}

pub fn parse_inbound(line: &str) -> Result<Inbound, serde_json::Error> {
    let v: Value = serde_json::from_str(line)?;
    let has_method = v.get("method").and_then(Value::as_str).is_some();
    let id = v.get("id").cloned();

    if has_method {
        let method = v["method"].as_str().unwrap_or_default().to_string();
        let params = v.get("params").cloned().unwrap_or(Value::Null);
        if let Some(id) = id.filter(|v| !v.is_null()) {
            return Ok(Inbound::ServerRequest { id, method, params });
        }
        return Ok(Inbound::Notification { method, params });
    }

    let id_num = id.as_ref().and_then(Value::as_u64).unwrap_or(0);
    if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
        let parsed: JsonRpcError = serde_json::from_value(err.clone()).unwrap_or_else(|_| JsonRpcError {
            code: -32000,
            message: err.to_string(),
            data: None,
        });
        return Ok(Inbound::Response { id: id_num, result: Err(parsed) });
    }
    Ok(Inbound::Response { id: id_num, result: Ok(v.get("result").cloned().unwrap_or(Value::Null)) })
}

/// Result of `initialize`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeResult {
    #[serde(default)]
    pub user_agent: String,
    #[serde(default)]
    pub codex_home: String,
    #[serde(default)]
    pub platform_family: String,
    #[serde(default)]
    pub platform_os: String,
}

impl InitializeResult {
    /// Extract the CLI version from `userAgent` (e.g. `"mu/0.177.4 (...)" -> "0.177.4"`).
    pub fn version(&self) -> String {
        self.user_agent
            .split_whitespace()
            .next()
            .and_then(|head| head.split_once('/').map(|(_, v)| v.to_string()))
            .unwrap_or_else(|| self.user_agent.clone())
    }
}

/// Account metadata from `account/read`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountInfo {
    #[serde(rename = "type", default)]
    pub account_type: String,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub plan_type: Option<String>,
    #[serde(default)]
    pub workspace_name: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountReadResult {
    #[serde(default)]
    pub account: Option<AccountInfo>,
    #[serde(default)]
    pub user_id: Option<String>,
    #[serde(default)]
    pub requires_openai_auth: bool,
}

/// One model entry from `model/list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub id: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub supported_reasoning_efforts: Vec<ReasoningEffortInfo>,
    #[serde(default)]
    pub default_reasoning_effort: Option<String>,
    #[serde(default)]
    pub input_modalities: Vec<String>,
}

impl ModelInfo {
    pub fn supports_images(&self) -> bool {
        self.input_modalities.iter().any(|m| m.eq_ignore_ascii_case("image"))
    }

    pub fn efforts(&self) -> Vec<String> {
        self.supported_reasoning_efforts.iter().map(|e| e.reasoning_effort.clone()).collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReasoningEffortInfo {
    pub reasoning_effort: String,
    #[serde(default)]
    pub description: String,
}

/// Token usage breakdown from `thread/tokenUsage/updated`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenUsageBreakdown {
    #[serde(default)]
    pub input_tokens: i64,
    #[serde(default)]
    pub cached_input_tokens: i64,
    #[serde(default)]
    pub cache_write_input_tokens: i64,
    #[serde(default)]
    pub output_tokens: i64,
    #[serde(default)]
    pub reasoning_output_tokens: i64,
    #[serde(default)]
    pub total_tokens: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadTokenUsage {
    #[serde(default)]
    pub total: TokenUsageBreakdown,
    #[serde(default)]
    pub last: TokenUsageBreakdown,
    #[serde(default)]
    pub model_context_window: Option<i64>,
}

/// User input items sent in `turn/start` and `turn/steer`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserInput {
    Text(String),
    ImageUrl(String),
}

impl UserInput {
    pub fn to_wire(&self) -> Value {
        match self {
            Self::Text(text) => json!({ "type": "text", "text": text }),
            Self::ImageUrl(url) => json!({ "type": "image", "url": url }),
        }
    }
}

/// Parameters for `thread/start`.
#[derive(Debug, Clone, Default)]
pub struct ThreadStartParams {
    pub model: Option<String>,
    pub cwd: Option<String>,
    pub approval_policy: Option<String>,
    pub sandbox: Option<String>,
    pub developer_instructions: Option<String>,
    pub config: Option<Value>,
}

impl ThreadStartParams {
    pub fn to_wire(&self) -> Value {
        let mut map = serde_json::Map::new();
        if let Some(m) = &self.model {
            map.insert("model".into(), json!(m));
        }
        if let Some(cwd) = &self.cwd {
            map.insert("cwd".into(), json!(cwd));
        }
        if let Some(ap) = &self.approval_policy {
            map.insert("approvalPolicy".into(), json!(ap));
        }
        if let Some(sb) = &self.sandbox {
            map.insert("sandbox".into(), json!(sb));
        }
        if let Some(dev) = &self.developer_instructions {
            map.insert("developerInstructions".into(), json!(dev));
        }
        if let Some(cfg) = &self.config {
            map.insert("config".into(), cfg.clone());
        }
        Value::Object(map)
    }
}

/// Parameters for `thread/resume`.
#[derive(Debug, Clone)]
pub struct ThreadResumeParams {
    pub thread_id: String,
    pub model: Option<String>,
    pub cwd: Option<String>,
    pub approval_policy: Option<String>,
    pub sandbox: Option<String>,
    pub developer_instructions: Option<String>,
    pub config: Option<Value>,
}

impl ThreadResumeParams {
    pub fn to_wire(&self) -> Value {
        let mut map = serde_json::Map::new();
        map.insert("threadId".into(), json!(self.thread_id));
        if let Some(m) = &self.model {
            map.insert("model".into(), json!(m));
        }
        if let Some(cwd) = &self.cwd {
            map.insert("cwd".into(), json!(cwd));
        }
        if let Some(ap) = &self.approval_policy {
            map.insert("approvalPolicy".into(), json!(ap));
        }
        if let Some(sb) = &self.sandbox {
            map.insert("sandbox".into(), json!(sb));
        }
        if let Some(dev) = &self.developer_instructions {
            map.insert("developerInstructions".into(), json!(dev));
        }
        if let Some(cfg) = &self.config {
            map.insert("config".into(), cfg.clone());
        }
        Value::Object(map)
    }
}

/// Parameters for `turn/start`.
#[derive(Debug, Clone)]
pub struct TurnStartParams {
    pub thread_id: String,
    pub input: Vec<UserInput>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub cwd: Option<String>,
    pub approval_policy: Option<String>,
}

impl TurnStartParams {
    pub fn to_wire(&self) -> Value {
        let mut map = serde_json::Map::new();
        map.insert("threadId".into(), json!(self.thread_id));
        map.insert("input".into(), Value::Array(self.input.iter().map(UserInput::to_wire).collect()));
        if let Some(m) = &self.model {
            map.insert("model".into(), json!(m));
        }
        if let Some(e) = &self.effort {
            map.insert("effort".into(), json!(e));
        }
        if let Some(cwd) = &self.cwd {
            map.insert("cwd".into(), json!(cwd));
        }
        if let Some(ap) = &self.approval_policy {
            map.insert("approvalPolicy".into(), json!(ap));
        }
        Value::Object(map)
    }
}

/// Terminal turn info from `turn/completed`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnCompleted {
    pub thread_id: String,
    pub turn_id: String,
    pub status: String,
    pub error_message: Option<String>,
}

/// Server-initiated approval / user-input requests.
#[derive(Debug, Clone)]
pub enum ApprovalRequest {
    CommandExecution {
        id: Value,
        thread_id: String,
        turn_id: String,
        item_id: String,
        command: String,
        cwd: Option<String>,
        reason: Option<String>,
    },
    FileChange {
        id: Value,
        thread_id: String,
        turn_id: String,
        item_id: String,
        reason: Option<String>,
        grant_root: Option<String>,
    },
    Permissions {
        id: Value,
        thread_id: String,
        turn_id: String,
        item_id: String,
        reason: Option<String>,
        permissions: Value,
    },
    RequestUserInput {
        id: Value,
        thread_id: String,
        turn_id: String,
        item_id: String,
        questions: Vec<UserInputQuestion>,
    },
    Unknown {
        id: Value,
        method: String,
        params: Value,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserInputQuestion {
    pub id: String,
    #[serde(default)]
    pub header: String,
    pub question: String,
    #[serde(default)]
    pub is_other: bool,
    #[serde(default)]
    pub is_secret: bool,
    #[serde(default)]
    pub options: Option<Vec<UserInputOption>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserInputOption {
    pub label: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalDecision {
    Accept,
    AcceptForSession,
    Decline,
    Cancel,
}

impl ApprovalDecision {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Accept => "accept",
            Self::AcceptForSession => "acceptForSession",
            Self::Decline => "decline",
            Self::Cancel => "cancel",
        }
    }
}

pub fn parse_server_request(id: Value, method: &str, params: Value) -> ApprovalRequest {
    let str_field = |k: &str| params.get(k).and_then(Value::as_str).map(str::to_string);
    match method {
        "item/commandExecution/requestApproval" => ApprovalRequest::CommandExecution {
            id,
            thread_id: str_field("threadId").unwrap_or_default(),
            turn_id: str_field("turnId").unwrap_or_default(),
            item_id: str_field("itemId").unwrap_or_default(),
            command: str_field("command").unwrap_or_default(),
            cwd: str_field("cwd"),
            reason: str_field("reason"),
        },
        "item/fileChange/requestApproval" => ApprovalRequest::FileChange {
            id,
            thread_id: str_field("threadId").unwrap_or_default(),
            turn_id: str_field("turnId").unwrap_or_default(),
            item_id: str_field("itemId").unwrap_or_default(),
            reason: str_field("reason"),
            grant_root: str_field("grantRoot"),
        },
        "item/permissions/requestApproval" => ApprovalRequest::Permissions {
            id,
            thread_id: str_field("threadId").unwrap_or_default(),
            turn_id: str_field("turnId").unwrap_or_default(),
            item_id: str_field("itemId").unwrap_or_default(),
            reason: str_field("reason"),
            permissions: params.get("permissions").cloned().unwrap_or(json!({})),
        },
        "item/tool/requestUserInput" => {
            let questions =
                params.get("questions").cloned().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
            ApprovalRequest::RequestUserInput {
                id,
                thread_id: str_field("threadId").unwrap_or_default(),
                turn_id: str_field("turnId").unwrap_or_default(),
                item_id: str_field("itemId").unwrap_or_default(),
                questions,
            }
        }
        _ => ApprovalRequest::Unknown { id, method: method.to_string(), params },
    }
}

/// Build the JSON-RPC result payload for `item/tool/requestUserInput`.
pub fn user_input_response(answers: BTreeMap<String, Vec<String>>) -> Value {
    let mut map = serde_json::Map::new();
    for (qid, vals) in answers {
        map.insert(qid, json!({ "answers": vals }));
    }
    json!({ "answers": map })
}

/// Parsed server notification relevant to turn streaming & state.
#[derive(Debug, Clone)]
pub enum Notification {
    TurnStarted { thread_id: String, turn_id: String },
    TurnCompleted(TurnCompleted),
    AgentMessageDelta { thread_id: String, turn_id: String, item_id: String, delta: String },
    ReasoningDelta { thread_id: String, turn_id: String, item_id: String, delta: String },
    CommandOutputDelta { thread_id: String, turn_id: String, item_id: String, delta: String },
    FileChangeOutputDelta { thread_id: String, turn_id: String, item_id: String, delta: String },
    ItemStarted { thread_id: String, turn_id: String, item: Value },
    ItemCompleted { thread_id: String, turn_id: String, item: Value },
    TokenUsageUpdated { thread_id: String, turn_id: String, usage: ThreadTokenUsage },
    RateLimitsUpdated { params: Value },
    PlanUpdated { thread_id: String, turn_id: String, params: Value },
    ContextCompacted { thread_id: String },
    Other { method: String, params: Value },
}

pub fn parse_notification(method: &str, params: Value) -> Notification {
    let s = |k: &str| params.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    match method {
        "turn/started" => Notification::TurnStarted {
            thread_id: s("threadId"),
            turn_id: params.pointer("/turn/id").and_then(Value::as_str).unwrap_or_default().to_string(),
        },
        "turn/completed" => {
            let turn = params.get("turn").unwrap_or(&Value::Null);
            let turn_id = turn.get("id").and_then(Value::as_str).unwrap_or_default().to_string();
            let status = turn.get("status").and_then(Value::as_str).unwrap_or("completed").to_string();
            let error_message = turn
                .pointer("/error/message")
                .and_then(Value::as_str)
                .or_else(|| turn.get("error").and_then(Value::as_str))
                .map(str::to_string);
            Notification::TurnCompleted(TurnCompleted { thread_id: s("threadId"), turn_id, status, error_message })
        }
        "item/agentMessage/delta" => Notification::AgentMessageDelta {
            thread_id: s("threadId"),
            turn_id: s("turnId"),
            item_id: s("itemId"),
            delta: s("delta"),
        },
        "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => Notification::ReasoningDelta {
            thread_id: s("threadId"),
            turn_id: s("turnId"),
            item_id: s("itemId"),
            delta: s("delta"),
        },
        "item/commandExecution/outputDelta" => Notification::CommandOutputDelta {
            thread_id: s("threadId"),
            turn_id: s("turnId"),
            item_id: s("itemId"),
            delta: s("delta"),
        },
        "item/fileChange/outputDelta" => Notification::FileChangeOutputDelta {
            thread_id: s("threadId"),
            turn_id: s("turnId"),
            item_id: s("itemId"),
            delta: s("delta"),
        },
        "item/started" => Notification::ItemStarted {
            thread_id: s("threadId"),
            turn_id: s("turnId"),
            item: params.get("item").cloned().unwrap_or(Value::Null),
        },
        "item/completed" => Notification::ItemCompleted {
            thread_id: s("threadId"),
            turn_id: s("turnId"),
            item: params.get("item").cloned().unwrap_or(Value::Null),
        },
        "thread/tokenUsage/updated" => {
            let usage =
                params.get("tokenUsage").cloned().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
            Notification::TokenUsageUpdated { thread_id: s("threadId"), turn_id: s("turnId"), usage }
        }
        "account/rateLimits/updated" => Notification::RateLimitsUpdated { params },
        "turn/plan/updated" => Notification::PlanUpdated { thread_id: s("threadId"), turn_id: s("turnId"), params },
        "thread/compacted" => Notification::ContextCompacted { thread_id: s("threadId") },
        _ => Notification::Other { method: method.to_string(), params },
    }
}

/// Extract `thread.id` from a `thread/start`, `thread/resume`, or `thread/fork` result.
pub fn parse_thread_id(result: &Value) -> Option<String> {
    result.pointer("/thread/id").and_then(Value::as_str).map(str::to_string)
}

/// Extract `turn.id` from a `turn/start` result.
pub fn parse_turn_id(result: &Value) -> Option<String> {
    result.pointer("/turn/id").or_else(|| result.get("turnId")).and_then(Value::as_str).map(str::to_string)
}

pub fn parse_model_list(result: &Value) -> Vec<ModelInfo> {
    result.get("data").cloned().and_then(|v| serde_json::from_value::<Vec<ModelInfo>>(v).ok()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_initialize_version_from_user_agent() {
        let init = InitializeResult {
            user_agent: "mu/0.177.4 (Ubuntu 26.4.0; x86_64) unknown (mu; 0.1.0)".into(),
            ..Default::default()
        };
        assert_eq!(init.version(), "0.177.4");
    }

    #[test]
    fn parses_inbound_variants() {
        let resp = parse_inbound(r#"{"id":1,"result":{"ok":true}}"#).unwrap();
        assert!(matches!(resp, Inbound::Response { id: 1, result: Ok(_) }));

        let req =
            parse_inbound(r#"{"id":42,"method":"item/commandExecution/requestApproval","params":{"command":"ls"}}"#)
                .unwrap();
        assert!(
            matches!(req, Inbound::ServerRequest { method, .. } if method == "item/commandExecution/requestApproval")
        );

        let notif = parse_inbound(r#"{"method":"item/agentMessage/delta","params":{"delta":"hi"}}"#).unwrap();
        assert!(matches!(notif, Inbound::Notification { method, .. } if method == "item/agentMessage/delta"));
    }

    #[test]
    fn parses_token_usage_notification() {
        let raw = json!({
            "threadId": "thr_1",
            "turnId": "turn_1",
            "tokenUsage": {
                "total": {"inputTokens": 1000, "cachedInputTokens": 800, "outputTokens": 50, "reasoningOutputTokens": 20, "totalTokens": 1050},
                "last": {"inputTokens": 500, "cachedInputTokens": 400, "outputTokens": 25, "reasoningOutputTokens": 10, "totalTokens": 525},
                "modelContextWindow": 272000
            }
        });
        let Notification::TokenUsageUpdated { thread_id, turn_id, usage } =
            parse_notification("thread/tokenUsage/updated", raw)
        else {
            panic!("expected TokenUsageUpdated");
        };
        assert_eq!((thread_id.as_str(), turn_id.as_str()), ("thr_1", "turn_1"));
        assert_eq!(usage.total.input_tokens, 1000);
        assert_eq!(usage.total.cached_input_tokens, 800);
        assert_eq!(usage.model_context_window, Some(272000));
    }
}
