//! Codex CLI (`codex app-server --listen stdio://`) runtime integration for `Agent`.
//!
//! Branches from `Agent::run_loop` when `self.model.model.is_codex()`. Codex runs the model/tool
//! loop over JSON-RPC 2.0 stdio while `mu` exposes the session's tools
//! over its loopback Streamable HTTP MCP server and bridges approvals, user questions, steering,
//! quota limits, and the canonical v3 JSONL transcript.

use super::mcp_http_loopback::{LoopbackMcpServer, McpHttpEvent};
use super::*;
use mu_base::events::{Answer, AskOption, AskQuestion, ProviderUsage, QuotaWindow};
use mu_base::message::Usage;
use mu_base::models::Thinking;
use mu_base::permissions::{
    ApprovalDecision as MuApprovalDecision, ApprovalRequest as MuApprovalRequest, ApprovalScope,
};
use mu_base::tool::{BashMeta, ToolMeta};
use mu_codex::protocol::{
    ApprovalDecision, ApprovalRequest, Notification, ThreadResumeParams, ThreadStartParams, TurnStartParams, UserInput,
};
use mu_codex::{Client, ClientHandle, Event as CodexEvent, SpawnOpts, resolve_command, usage};
use mu_provider::gateway::quota::LocalFn as LocalQuotaFn;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use tokio::sync::{mpsc, oneshot};

pub(super) const CODEX_CHECKPOINT_TYPE: &str = "codex_runtime_v1";
const CODEX_QUOTA_KEY: &str = "codex";
const MCP_SERVER_NAME: &str = "mu";
const HANDOFF_MAX_CHARS: usize = 24_000;
const HANDOFF_MSG_CHARS: usize = 4_000;

fn native_tool(item: &Value) -> Option<(&str, &'static str)> {
    let name = match item["type"].as_str()? {
        "commandExecution" => "bash",
        "fileChange" => "edit",
        "webSearch" => "web_search",
        _ => return None,
    };
    Some((item["id"].as_str().unwrap_or("codex_item"), name))
}

fn command_output(item: &Value) -> ToolOutput {
    let mut out = ToolOutput::ok(item["aggregatedOutput"].as_str().unwrap_or_default());
    let meta = BashMeta {
        output_end: out.text.len(),
        exit_code: item["exitCode"].as_i64().and_then(|code| i32::try_from(code).ok()),
        wall_secs: item["durationMs"].as_u64().map(|ms| ms as f64 / 1000.0),
        cancelled: item["status"] == "declined",
        ..Default::default()
    };
    out.is_error = item["status"] == "failed" || meta.failed();
    out.meta = Some(ToolMeta::Bash(meta));
    out
}

fn clip(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((end, _)) => format!("{}…[cut]", &s[..end]),
        None => s.to_string(),
    }
}

/// Convert Codex rate-limit buckets into `mu` status-line `QuotaWindow`s.
fn usage_windows(buckets: &[usage::Bucket], now_secs: i64) -> Vec<QuotaWindow> {
    let mut windows: Vec<QuotaWindow> = buckets
        .iter()
        .map(|b| {
            let label = match b.window.as_str() {
                "weekly" => "7d".to_string(),
                other => other.to_string(),
            };
            let resets_in = b
                .resets_at
                .map_or(std::time::Duration::ZERO, |t| std::time::Duration::from_secs((t - now_secs).max(0) as u64));
            QuotaWindow { label, used_percent: b.used_percent, resets_in }
        })
        .collect();
    windows.sort_by_key(|w| w.label != "5h");
    windows
}

/// Local quota source for `QuotaTracker`, backed by `codex app-server`'s `account/rateLimits/read`.
pub(super) fn quota_source(command: Option<String>, base_dir: PathBuf, enabled: bool) -> (String, LocalQuotaFn) {
    let read: LocalQuotaFn = Rc::new(move |key: String| {
        let command = command.clone();
        let base_dir = base_dir.clone();
        Box::pin(async move {
            if !enabled {
                return None;
            }
            let path = resolve_command(command.as_deref(), &base_dir)?;
            let report = usage::fetch(&path).await.ok()??;
            let windows = usage_windows(&report.buckets, jiff::Timestamp::now().as_second());
            (!windows.is_empty()).then_some(ProviderUsage { provider: key, windows })
        })
    });
    (CODEX_QUOTA_KEY.to_string(), read)
}

/// Persisted via `SessionFile::custom("codex_runtime_v1", ...)` at settled turn boundaries.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct CodexCheckpoint {
    pub thread_id: String,
    pub last_entry_id: Option<String>,
    pub command: String,
    pub epoch: u64,
}

/// Warm Codex `app-server` subprocess + loopback HTTP MCP server owned by `Agent`.
pub(super) struct CodexRuntime {
    client: Client,
    handle: ClientHandle,
    events: mpsc::Receiver<CodexEvent>,
    mcp_server: LoopbackMcpServer,
    mcp_rx: mpsc::Receiver<McpHttpEvent>,
    thread_id: String,
    model: String,
    cwd: PathBuf,
    command: PathBuf,
    native_web_search: bool,
    /// Latest context occupancy reported by `thread/tokenUsage/updated`, paired with `messages.len()`.
    context_used: Option<(u64, usize)>,
    /// Latest context window size reported by `thread/tokenUsage/updated`.
    context_window: Option<u32>,
}

impl CodexRuntime {
    fn matches_model(&self, model: &ModelSpec) -> bool {
        model.is_codex() && !self.model.is_empty() && self.model == model.wire_id
    }
}

/// Map `mu`'s `Thinking` level to Codex's `reasoningEffort` string.
fn codex_effort(level: Thinking, supported: &[String]) -> Option<String> {
    let raw = match level {
        Thinking::Off => return None,
        Thinking::Low => "low",
        Thinking::Medium => "medium",
        Thinking::High => "high",
        Thinking::XHigh => "xhigh",
        Thinking::Max => "max",
        Thinking::Persistent => "persistent",
    };
    if supported.iter().any(|s| s == raw) {
        return Some(raw.to_string());
    }
    let level = level.effective(false).as_str();
    if supported.is_empty() {
        return Some(level.to_string());
    }
    supported.iter().rfind(|s| *s != "persistent").cloned()
}

fn stored_paste_path(local_root: &Path, name: &str) -> Option<PathBuf> {
    let stem = name.strip_suffix(".txt")?;
    let id = uuid::Uuid::parse_str(stem).ok()?;
    if id.get_version_num() != 4 || id.to_string() != stem {
        return None;
    }
    let path = local_root.canonicalize().ok()?.join("pastes").join(name);
    // Reject links out of the paste directory, including a symlinked `pastes` directory.
    (path.is_file() && path.canonicalize().ok()? == path).then_some(path)
}

/// Codex's native tools need host paths. Translate only mu's stored-paste markers on the wire.
fn codex_prompt_text(text: &str, local_root: &Path) -> String {
    let mut out = String::new();
    for part in text.split_inclusive(']') {
        if let Some((before, marker)) = part.rsplit_once("[Pasted text, ")
            && let Some((lines, name)) = marker.strip_suffix(']').and_then(|s| s.split_once(" lines: local://pastes/"))
            && lines.parse::<usize>().is_ok()
            && let Some(path) = stored_paste_path(local_root, name)
            && let Some(path) = path.to_str()
        {
            out.push_str(before);
            out.push_str(&format!("[Pasted text, {lines} lines: {}]", json!(path)));
        } else {
            out.push_str(part);
        }
    }
    out
}

/// Convert a `mu` user message into Codex `UserInput` items.
fn user_message_to_codex_inputs(msg: &Message, local_root: &Path) -> Vec<UserInput> {
    let Message::User { content, .. } = msg else { return Vec::new() };
    let mut out = Vec::new();
    for b in content {
        match b {
            Block::Text { text } if !text.is_empty() => out.push(UserInput::Text(codex_prompt_text(text, local_root))),
            Block::Image(img) => {
                if let Some(data) = mu_base::image::resolve(&img.data) {
                    out.push(UserInput::ImageUrl(format!("data:{};base64,{data}", img.mime_type)));
                }
            }
            _ => {}
        }
    }
    out
}

/// Build a compact transcript handoff when entering Codex mid-session after another provider.
fn handoff_prompt(prior: Vec<&Message>, local_root: &Path) -> Option<String> {
    if prior.is_empty() {
        return None;
    }
    let mut lines = Vec::new();
    let mut total = 0usize;
    for m in prior.into_iter().rev() {
        let (who, text) = match m {
            Message::User { content, .. } => {
                let t = content
                    .iter()
                    .filter_map(|b| match b {
                        Block::Text { text } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                ("User", t)
            }
            Message::Assistant { content, .. } => {
                let t = content
                    .iter()
                    .filter_map(|b| match b {
                        Block::Text { text } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                ("Assistant", t)
            }
            Message::ToolResult { .. } => continue,
        };
        if text.trim().is_empty() {
            continue;
        }
        let mut clipped = clip(text.trim(), HANDOFF_MSG_CHARS);
        if matches!(m, Message::User { .. }) {
            clipped = codex_prompt_text(&clipped, local_root);
        }
        let entry = format!("{who}: {clipped}");
        if total + entry.len() > HANDOFF_MAX_CHARS {
            break;
        }
        total += entry.len();
        lines.push(entry);
    }
    if lines.is_empty() {
        return None;
    }
    lines.reverse();
    Some(format!("<prior-conversation-context>\n{}\n</prior-conversation-context>", lines.join("\n\n")))
}

impl Agent {
    /// Register the Codex local quota fetcher on `self.costs.quota`.
    pub(super) fn install_codex_quota(&self) {
        let cfg = self.ports.providers.cfg();
        let enabled = cfg.mu.codex.enabled;
        let cmd = cfg.mu.codex.command.clone();
        let base_dir = mu_common::paths::Home::from_env().profile_home();
        let (key, f) = quota_source(cmd, base_dir, enabled);
        self.costs.quota.borrow_mut().add_local(key, f);
    }

    pub(super) fn drop_codex(&mut self) {
        self.codex = None;
    }

    pub(super) async fn shutdown_codex(&mut self) {
        if let Some(rt) = self.codex.take() {
            let _ = rt.client.close().await;
        }
    }

    pub(super) fn codex_context_tokens(&self) -> Option<u64> {
        let (used, at_len) = self.codex.as_ref().filter(|rt| rt.matches_model(&self.model.model))?.context_used?;
        let entries = self.messages.entries();
        if at_len > entries.len() || at_len < self.compaction.fresh_from {
            return None;
        }
        let trailing: u64 = entries[at_len..].iter().map(|e| e.msg.estimate_tokens(&self.model.model)).sum();
        Some(used.saturating_add(trailing))
    }

    pub(super) fn codex_context_window(&self, model: &ModelSpec) -> Option<u32> {
        self.codex.as_ref().filter(|rt| rt.matches_model(model))?.context_window
    }

    pub(super) fn codex_mcp_tool_defs(&self) -> Vec<Value> {
        self.cli_mcp_defs()
            .into_iter()
            .map(|d| {
                json!({
                    "name": d.name,
                    "description": d.description,
                    "inputSchema": d.schema,
                })
            })
            .collect()
    }

    fn codex_approval_policy(&self) -> &'static str {
        match self.tools.permissions.mode() {
            mu_base::permissions::PermissionMode::Yolo => "never",
            _ => "on-request",
        }
    }

    fn codex_sandbox(&self) -> &'static str {
        match self.tools.permissions.mode() {
            mu_base::permissions::PermissionMode::Yolo => "danger-full-access",
            _ => "workspace-write",
        }
    }

    fn resolve_codex_command(&self) -> Result<PathBuf, String> {
        let cfg = self.ports.providers.cfg();
        if !cfg.mu.codex.enabled {
            return Err("Codex runtime is disabled (`[codex] enabled = false` in config.toml).".into());
        }
        let base_dir = mu_common::paths::Home::from_env().profile_home();
        resolve_command(cfg.mu.codex.command.as_deref(), &base_dir).ok_or_else(|| {
            let cmd = cfg.mu.codex.command.as_deref().unwrap_or("codex");
            format!("Codex CLI `{cmd}` not found. Install `@openai/codex` or set `[codex] command` in config.toml.")
        })
    }

    pub(super) fn codex_developer_instructions(&self) -> String {
        let prompt = self.system();
        format!(
            "Use the `mu` MCP server for its tools, including file operations, file search and shell commands. For live user keyboard input use `mu`'s `bash` with `pty: true`.\n\n{prompt}"
        )
    }

    async fn ensure_codex_runtime(&mut self) -> Result<bool, String> {
        let command = self.resolve_codex_command()?;
        let cwd = self.cwd.clone();
        let desired_model = self.model.model.wire_id.clone();
        let native_web_search = self.native_web_search();
        let tool_defs = self.codex_mcp_tool_defs();

        if let Some(rt) = self.codex.as_ref()
            && rt.command == command
            && rt.cwd == cwd
            && rt.native_web_search == native_web_search
        {
            rt.mcp_server.set_tools(tool_defs);
            return Ok(false);
        }

        // A warm thread retains its runtime config even if thread/resume supplies new overrides.
        self.shutdown_codex().await;

        let (mcp_server, mcp_rx) =
            LoopbackMcpServer::start(tool_defs).await.map_err(|e| format!("failed to start loopback MCP: {e:#}"))?;
        let thread_config = json!({
            "features": {"shell_tool": false},
            "web_search": if native_web_search { "live" } else { "disabled" },
            "mcp_servers": {
                MCP_SERVER_NAME: {
                    "url": mcp_server.url(),
                    "http_headers": {
                        "Authorization": mcp_server.auth_header_value()
                    }
                }
            }
        });

        let opts = SpawnOpts::new(command.clone(), cwd.clone());
        let mut client = Client::spawn(opts).await.map_err(|e| format!("failed to start `codex app-server`: {e:#}"))?;
        let events = client.take_events().ok_or_else(|| "codex event receiver missing".to_string())?;
        let handle = client.handle();

        // A fresh `--thinking persistent` invocation may not have opened the model picker.
        if self.model.live_thinking.get() == Thinking::Persistent
            && let Ok(Ok(models)) =
                tokio::time::timeout(std::time::Duration::from_secs(2), handle.model_list(true)).await
            && !models.is_empty()
        {
            mu_provider::model::codex_models::save_models(&self.ports.providers.cfg().mu.codex, &models);
            self.refresh_model_meta();
        }

        let dev_instructions = self.codex_developer_instructions();
        let approval_policy = self.codex_approval_policy().to_string();
        let sandbox = self.codex_sandbox().to_string();

        let prev_entry_id = if self.messages.len() >= 2 { self.messages.id(self.messages.len() - 2) } else { None };
        let resume_id = self.codex_checkpoint.as_ref().and_then(|ck| {
            let same_cmd = std::path::Path::new(&ck.command) == command;
            let same_chain = ck.last_entry_id.as_deref() == prev_entry_id;
            (same_cmd && same_chain).then(|| ck.thread_id.clone())
        });

        let mut fresh_thread = true;
        let thread_id = if let Some(tid) = resume_id {
            match handle
                .thread_resume(&ThreadResumeParams {
                    thread_id: tid,
                    model: Some(desired_model.clone()),
                    cwd: Some(cwd.display().to_string()),
                    approval_policy: Some(approval_policy.clone()),
                    sandbox: Some(sandbox.clone()),
                    developer_instructions: Some(dev_instructions.clone()),
                    config: Some(thread_config.clone()),
                })
                .await
            {
                Ok(resumed) => {
                    fresh_thread = false;
                    resumed
                }
                Err(_) => handle
                    .thread_start(&ThreadStartParams {
                        model: Some(desired_model.clone()),
                        cwd: Some(cwd.display().to_string()),
                        approval_policy: Some(approval_policy),
                        sandbox: Some(sandbox),
                        developer_instructions: Some(dev_instructions),
                        config: Some(thread_config),
                    })
                    .await
                    .map_err(|e| format!("codex thread/start failed: {e}"))?,
            }
        } else {
            handle
                .thread_start(&ThreadStartParams {
                    model: Some(desired_model.clone()),
                    cwd: Some(cwd.display().to_string()),
                    approval_policy: Some(approval_policy),
                    sandbox: Some(sandbox),
                    developer_instructions: Some(dev_instructions),
                    config: Some(thread_config),
                })
                .await
                .map_err(|e| format!("codex thread/start failed: {e}"))?
        };

        self.codex = Some(CodexRuntime {
            client,
            handle,
            events,
            mcp_server,
            mcp_rx,
            thread_id,
            model: desired_model,
            cwd,
            command,
            native_web_search,
            context_used: None,
            context_window: None,
        });
        Ok(fresh_thread)
    }

    async fn handle_codex_approval(&mut self, handle: &ClientHandle, req: ApprovalRequest, cancel: &CancellationToken) {
        match req {
            ApprovalRequest::CommandExecution { id, item_id, command, cwd, reason, .. } => {
                let body = match cwd {
                    Some(dir) => format!("cwd: {dir}\n{command}"),
                    None => command.clone(),
                };
                let decision = self
                    .prompt_codex_approval(
                        "bash",
                        &item_id,
                        format!("codex bash: {}", clip(&command, 60)),
                        reason.unwrap_or_else(|| "Codex requests command execution approval".into()),
                        body,
                        cancel,
                    )
                    .await;
                let _ = handle.reply_approval(id, decision).await;
            }
            ApprovalRequest::FileChange { id, item_id, reason, grant_root, .. } => {
                let body = grant_root.unwrap_or_else(|| "Apply file changes".into());
                let decision = self
                    .prompt_codex_approval(
                        "edit",
                        &item_id,
                        "codex edit: file changes".into(),
                        reason.unwrap_or_else(|| "Codex requests file change approval".into()),
                        body,
                        cancel,
                    )
                    .await;
                let _ = handle.reply_approval(id, decision).await;
            }
            ApprovalRequest::Permissions { id, item_id, reason, permissions, .. } => {
                let body = serde_json::to_string_pretty(&permissions).unwrap_or_default();
                let decision = self
                    .prompt_codex_approval(
                        "permissions",
                        &item_id,
                        "codex permissions".into(),
                        reason.unwrap_or_else(|| "Codex requests additional permissions".into()),
                        body,
                        cancel,
                    )
                    .await;
                let granted = match decision {
                    ApprovalDecision::Accept => (permissions, Some("turn")),
                    ApprovalDecision::AcceptForSession => (permissions, Some("session")),
                    ApprovalDecision::Decline | ApprovalDecision::Cancel => (json!({}), None),
                };
                let _ = handle.reply_permissions(id, granted.0, granted.1).await;
            }
            ApprovalRequest::RequestUserInput { id, questions, .. } => {
                let mu_questions: Vec<AskQuestion> = questions
                    .iter()
                    .map(|q| AskQuestion {
                        question: q.question.clone(),
                        context: None,
                        header: (!q.header.is_empty()).then(|| q.header.clone()),
                        options: q
                            .options
                            .clone()
                            .unwrap_or_default()
                            .into_iter()
                            .map(|o| AskOption {
                                label: o.label,
                                description: (!o.description.is_empty()).then_some(o.description),
                                preview: None,
                                kind: None,
                                artifact: None,
                            })
                            .collect(),
                        multi: false,
                        recommended: None,
                        confirm: false,
                        skippable: true,
                    })
                    .collect();
                let (tx, rx) = oneshot::channel();
                self.emit(AgentEvent::Ask { questions: mu_questions, reply: tx });
                let answers_opt = tokio::select! {
                    biased;
                    _ = cancel.cancelled() => None,
                    r = rx => r.ok().flatten(),
                };
                let mut map = BTreeMap::new();
                if let Some(answers) = answers_opt {
                    for (q, a) in questions.iter().zip(answers) {
                        let vals = match a {
                            Answer::Options(v) => v,
                            Answer::Noted { mut picks, note } => {
                                if !note.is_empty() {
                                    picks.push(note);
                                }
                                picks
                            }
                            Answer::Custom(s) => vec![s],
                            Answer::Skipped | Answer::Cancelled => Vec::new(),
                        };
                        map.insert(q.id.clone(), vals);
                    }
                }
                let _ = handle.reply_user_input(id, map).await;
            }
            ApprovalRequest::Unknown { id, method, .. } => {
                let _ = handle.reply_error(id, -32601, &format!("unsupported server request: {method}")).await;
            }
        }
    }

    async fn prompt_codex_approval(
        &self,
        tool: &str,
        call_id: &str,
        title: String,
        reason: String,
        body: String,
        cancel: &CancellationToken,
    ) -> ApprovalDecision {
        let req = MuApprovalRequest {
            tool: tool.into(),
            call_id: call_id.into(),
            title,
            reason,
            body,
            from: None,
            grant: None,
            models: Vec::new(),
            secret: None,
        };
        let (tx, rx) = oneshot::channel();
        self.emit(AgentEvent::Approve { request: req, reply: tx });
        let ans = tokio::select! {
            biased;
            _ = cancel.cancelled() => MuApprovalDecision::Deny { note: None },
            r = rx => r.unwrap_or(MuApprovalDecision::Deny { note: None }),
        };
        match ans {
            MuApprovalDecision::Allow { scope: ApprovalScope::Once, .. } => ApprovalDecision::Accept,
            MuApprovalDecision::Allow { .. } => ApprovalDecision::AcceptForSession,
            MuApprovalDecision::Deny { .. } | MuApprovalDecision::Unavailable => ApprovalDecision::Decline,
        }
    }

    /// Execute one turn on the Codex app-server runtime.
    pub(super) async fn run_codex_loop(&mut self, cancel: &CancellationToken) -> Flow {
        if let Some(_focus) = self.take_compact() {
            if let Some(rt) = self.codex.as_ref() {
                let _ = rt.handle.thread_compact_start(&rt.thread_id).await;
            } else {
                self.codex_checkpoint = None;
            }
            if cancel.is_cancelled() {
                return Flow::Aborted;
            }
        }

        let fresh_thread = match self.ensure_codex_runtime().await {
            Ok(fresh) => fresh,
            Err(e) => {
                self.emit(AgentEvent::Error(e));
                return Flow::Done;
            }
        };

        let local_root = self.tools.local_root();
        let mut inputs =
            self.messages.runtime_prompt().map(|m| user_message_to_codex_inputs(m, &local_root)).unwrap_or_default();
        if fresh_thread && let Some(handoff) = handoff_prompt(self.messages.runtime_prior(), &local_root) {
            inputs.insert(0, UserInput::Text(handoff));
        }
        if inputs.is_empty() {
            inputs.push(UserInput::Text(String::new()));
        }

        let desired_model = self.model.model.wire_id.clone();
        let effort = codex_effort(self.model.live_thinking.get(), &self.model.model.thinking.efforts);
        let approval_policy = self.codex_approval_policy().to_string();
        let cwd_str = self.cwd.display().to_string();

        let (handle, thread_id) = match self.codex.as_ref() {
            Some(rt) => (rt.handle.clone(), rt.thread_id.clone()),
            None => return Flow::Done,
        };

        let turn_id = match handle
            .turn_start(&TurnStartParams {
                thread_id: thread_id.clone(),
                input: inputs,
                model: Some(desired_model.clone()),
                effort,
                cwd: Some(cwd_str),
                approval_policy: Some(approval_policy),
            })
            .await
        {
            Ok(id) => id,
            Err(e) => {
                self.emit(AgentEvent::Error(format!("codex turn/start failed: {e}")));
                self.drop_codex();
                return Flow::Done;
            }
        };

        let (mut codex_rx, mut mcp_rx) = {
            let Some(rt) = self.codex.as_mut() else { return Flow::Done };
            if rt.model != desired_model {
                rt.model = desired_model;
                rt.context_used = None;
                rt.context_window = None;
            }
            let dummy_c = mpsc::channel(1).1;
            let dummy_m = mpsc::channel(1).1;
            (std::mem::replace(&mut rt.events, dummy_c), std::mem::replace(&mut rt.mcp_rx, dummy_m))
        };

        let mut streamed_text = String::new();
        let mut streamed_thinking = String::new();
        let mut turn_usage = Usage::default();
        let mut aborted = false;
        let mut interrupt_sent = false;
        let mut turn_error: Option<String> = None;

        loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled(), if !interrupt_sent => {
                    interrupt_sent = true;
                    aborted = true;
                    let _ = handle.turn_interrupt(&thread_id, &turn_id).await;
                }
                ev = mcp_rx.recv() => {
                    if let Some(McpHttpEvent::Call { rpc_id, name, args, reply_tx, cancel: call_cancel }) = ev {
                        if name == "web_search" {
                            let _ = reply_tx.send(json!({
                                "jsonrpc": "2.0",
                                "id": rpc_id,
                                "error": { "code": -32602, "message": "Use Codex's native web search." }
                            }));
                            continue;
                        }
                        let tool_use_id = format!("codex_mcp_{rpc_id}");
                        let mut blocks = Vec::new();
                        if !streamed_thinking.is_empty() {
                            blocks.push(Block::Thinking {
                                thinking: std::mem::take(&mut streamed_thinking),
                                thinking_signature: None,
                                secs: None,
                            });
                        }
                        if !streamed_text.is_empty() {
                            blocks.push(Block::Text { text: std::mem::take(&mut streamed_text) });
                        }
                        if !blocks.is_empty() {
                            self.emit(AgentEvent::BlockEnd);
                        }
                        blocks.push(Block::ToolCall {
                            id: tool_use_id.clone(),
                            name: name.clone(),
                            arguments: args.clone(),
                        });
                        let call_msg = Message::Assistant {
                            content: blocks,
                            api: self.model.model.api.as_str().into(),
                            provider: self.model.model.provider.clone(),
                            model: self.model.model.id.clone(),
                            usage: Usage::default(),
                            stop_reason: StopReason::ToolUse,
                            error_message: None,
                            response_id: None,
                            timestamp: now_ms(),
                        };
                        self.record_reply(call_msg, StopReason::ToolUse);

                        let (args, stop) = self.open_tool(&tool_use_id, &name, args).await;
                        let out = self.run_opened(&tool_use_id, &name, args, stop, None, &call_cancel).await;
                        self.push_result(&tool_use_id, &name, &out);

                        let _ = reply_tx.send(json!({
                            "jsonrpc": "2.0",
                            "id": rpc_id,
                            "result": {
                                "content": [{ "type": "text", "text": out.text }],
                                "isError": out.is_error,
                            }
                        }));
                        let has_steer = !self.ports.inbox.borrow().steer.is_empty();
                        if has_steer && !interrupt_sent {
                            let before = self.messages.len();
                            self.take_steer();
                            let local_root = self.tools.local_root();
                            let steer_inputs: Vec<UserInput> = self.messages.to_vec()[before..]
                                .iter()
                                .flat_map(|m| user_message_to_codex_inputs(m, &local_root))
                                .collect();
                            if !steer_inputs.is_empty() {
                                let _ = handle.turn_steer(&thread_id, &turn_id, &steer_inputs).await;
                            }
                        }
                    }
                }
                ev = codex_rx.recv() => {
                    let Some(ev) = ev else {
                        turn_error = Some("codex app-server exited unexpectedly".into());
                        break;
                    };
                    match ev {
                        CodexEvent::Approval(req) => {
                            self.handle_codex_approval(&handle, req, cancel).await;
                        }
                        CodexEvent::Notification(notif) => match notif {
                            Notification::AgentMessageDelta { delta, .. } => {
                                if !delta.is_empty() {
                                    streamed_text.push_str(&delta);
                                    self.emit(AgentEvent::Text(delta));
                                }
                            }
                            Notification::ReasoningDelta { delta, .. } => {
                                if !delta.is_empty() {
                                    streamed_thinking.push_str(&delta);
                                    self.emit(AgentEvent::Thinking(delta));
                                }
                            }
                            Notification::TokenUsageUpdated { thread_id: usage_thread, turn_id: usage_turn, usage: tu }
                                if usage_thread == thread_id && usage_turn == turn_id =>
                            {
                                let last = &tu.last;
                                let cached = last.cached_input_tokens.max(0) as u64;
                                let cw = last.cache_write_input_tokens.max(0) as u64;
                                let total_in = last.input_tokens.max(0) as u64;
                                let uncached = total_in.saturating_sub(cached).saturating_sub(cw);
                                let out = last.output_tokens.max(0) as u64;
                                turn_usage = Usage {
                                    input: uncached,
                                    output: out,
                                    cache_read: cached,
                                    cache_write: cw,
                                    total_tokens: total_in.saturating_add(out),
                                    ..Usage::default()
                                };
                                if let Some(rt) = self.codex.as_mut() {
                                    rt.context_used = Some((total_in.saturating_add(out), self.messages.len()));
                                    if let Some(cw_size) = tu.model_context_window.filter(|&w| w > 0) {
                                        rt.context_window = Some(cw_size.min(u32::MAX as i64) as u32);
                                    }
                                }
                                self.emit_status();
                            }
                            Notification::RateLimitsUpdated { params } => {
                                if let Some(report) = usage::parse_rate_limits(&params, None) {
                                    let windows = usage_windows(&report.buckets, jiff::Timestamp::now().as_second());
                                    if !windows.is_empty() {
                                        self.costs.quota.borrow_mut().deliver(ProviderUsage {
                                            provider: CODEX_QUOTA_KEY.into(),
                                            windows,
                                        });
                                        self.emit_status();
                                    }
                                }
                            }
                            Notification::ItemStarted { item, .. } => {
                                if let Some((id, name)) = native_tool(&item) {
                                    // Codex's own tools are work after `archive` too.
                                    self.lifecycle.tool_called();
                                    if name == "web_search" {
                                        // Codex can send the query only on item/completed.
                                        let clock = Clock::start();
                                        let started_ms = clock.started_ms;
                                        self.tool_clocks.insert(id.into(), (clock, None));
                                        self.emit(AgentEvent::ToolCallStart {
                                            id: id.into(),
                                            name: name.into(),
                                            builtin: true,
                                        });
                                        self.emit(AgentEvent::Timing(Timing::Tool {
                                            id: id.into(),
                                            started_ms,
                                            duration_ms: None,
                                        }));
                                        if let Some(query) = item["query"].as_str().filter(|q| !q.is_empty()) {
                                            self.emit(AgentEvent::ToolCallDelta {
                                                id: id.into(),
                                                json: json!({"query": query}).to_string(),
                                            });
                                        }
                                    } else {
                                        let args = if name == "bash" {
                                            json!({"command": item["command"]})
                                        } else {
                                            json!({})
                                        };
                                        self.emit_tool_start(id, name, args, true);
                                    }
                                }
                            }
                            Notification::CommandOutputDelta { item_id, delta, .. } => {
                                self.emit(AgentEvent::ToolOutput { id: item_id, chunk: delta });
                            }
                            Notification::ItemCompleted { item, .. } => {
                                if let Some((id, name)) = native_tool(&item) {
                                    let output = if name == "bash" {
                                        command_output(&item)
                                    } else {
                                        let summary = if name == "web_search" {
                                            let query = item["query"].as_str().unwrap_or_default();
                                            let args = json!({"query": query});
                                            if matches!(self.tool_clocks.get(id), Some((_, None))) {
                                                self.emit(AgentEvent::ToolStart {
                                                    id: id.into(),
                                                    name: name.into(),
                                                    args,
                                                    builtin: true,
                                                });
                                            } else {
                                                self.emit_tool_start(id, name, args, true);
                                            }
                                            query
                                        } else {
                                            item["command"].as_str().unwrap_or_default()
                                        };
                                        let mut out = ToolOutput::ok(summary);
                                        out.is_error = item["status"] == "failed"
                                            || item["exitCode"].as_i64().is_some_and(|c| c != 0);
                                        out
                                    };
                                    self.emit_tool_end(id, name, output, Instant::now());
                                }
                            }
                            Notification::TurnCompleted(done) => {
                                if done.status == "interrupted" {
                                    aborted = true;
                                } else if done.status == "failed" {
                                    turn_error = Some(
                                        done.error_message.unwrap_or_else(|| "codex turn failed".into()),
                                    );
                                }
                                break;
                            }
                            _ => {}
                        },
                        CodexEvent::Closed(tail) => {
                            if !aborted {
                                let detail = tail.map(|t| format!(": {t}")).unwrap_or_default();
                                turn_error = Some(format!("codex app-server closed unexpectedly{detail}"));
                            }
                            break;
                        }
                    }
                }
            }
        }

        if let Some(rt) = self.codex.as_mut() {
            rt.events = codex_rx;
            rt.mcp_rx = mcp_rx;
        }

        let mut blocks = Vec::new();
        if !streamed_thinking.is_empty() {
            blocks.push(Block::Thinking { thinking: streamed_thinking, thinking_signature: None, secs: None });
        }
        if !streamed_text.is_empty() {
            blocks.push(Block::Text { text: streamed_text });
        }
        if !blocks.is_empty() {
            self.emit(AgentEvent::BlockEnd);
        }

        if let Some(cost) = mu_provider::model::pricing::cost(&self.model.model.id, &turn_usage) {
            turn_usage.cost = cost;
        }

        let stop = if aborted {
            StopReason::Aborted
        } else if turn_error.is_some() {
            StopReason::Error
        } else {
            StopReason::Stop
        };

        if !blocks.is_empty() || turn_usage.total_tokens > 0 || turn_error.is_some() {
            let msg = Message::Assistant {
                content: blocks,
                api: self.model.model.api.as_str().into(),
                provider: self.model.model.provider.clone(),
                model: self.model.model.id.clone(),
                usage: turn_usage,
                stop_reason: stop,
                error_message: turn_error.clone(),
                response_id: None,
                timestamp: now_ms(),
            };
            self.record_reply(msg, stop);
        }

        if let Some(rt) = self.codex.as_ref() {
            let ck = CodexCheckpoint {
                thread_id: rt.thread_id.clone(),
                last_entry_id: self.messages.last_id().map(String::from),
                command: rt.command.display().to_string(),
                epoch: rt.handle.epoch(),
            };
            if let Some(s) = &mut self.session
                && let Ok(val) = serde_json::to_value(&ck)
            {
                s.custom(CODEX_CHECKPOINT_TYPE, val);
            }
            self.codex_checkpoint = Some(ck);
        }

        if let Some(err) = turn_error {
            self.emit(AgentEvent::Error(err));
            self.drop_codex();
        }
        self.emit_status();
        if aborted { Flow::Aborted } else { Flow::Done }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_base::web_search::WebSearch;
    use mu_provider::provider::{client::Providers, endpoint::GatewaySource};
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn fake_agent(dir: &Path, notifications: &str) -> (Agent, mpsc::UnboundedReceiver<AgentEvent>) {
        let codex = dir.join("fake-codex");
        mu_testutil::write_executable(
            &codex,
            format!(
                r#"#!/bin/sh
turns=0
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*) printf '{{"jsonrpc":"2.0","id":%s,"result":{{}}}}\n' "$id" ;;
    *'"method":"model/list"'*) printf '{{"jsonrpc":"2.0","id":%s,"result":{{"data":[{{"id":"gpt-6.3-astra","supportedReasoningEfforts":[{{"reasoningEffort":"max"}},{{"reasoningEffort":"persistent"}}]}}]}}}}\n' "$id" ;;
    *'"method":"thread/start"'*|*'"method":"thread/resume"'*)
      printf '%s\n' "$line" >> '{threads}'
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"thread":{{"id":"t"}}}}}}\n' "$id" ;;
    *'"method":"turn/start"'*)
      turns=$((turns + 1))
      turn=turn
      if [ "$turns" -gt 1 ]; then turn=turn$turns; fi
      printf '%s\n' "$line" > '{turn}'
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"turn":{{"id":"%s"}}}}}}\n' "$id" "$turn"
      printf '%s\n' '{notifications}'
      printf '{{"method":"turn/completed","params":{{"threadId":"t","turn":{{"id":"%s","status":"completed"}}}}}}\n' "$turn" ;;
  esac
done
"#,
                threads = dir.join("threads").display(),
                turn = dir.join("turn").display(),
            ),
        );
        let mut cfg = Configs::default();
        cfg.mu.codex.enabled = true;
        cfg.mu.codex.command = Some(codex.display().to_string());
        let (mut agent, events) = crate::testing::agent_with(Vec::new(), cfg);
        agent.model.model = ModelSpec::codex("gpt-6.3-astra");
        agent.set_thinking(Thinking::Persistent);
        (agent, events)
    }

    async fn fake_turn(dir: &Path, notifications: &str) -> (Agent, mpsc::UnboundedReceiver<AgentEvent>) {
        let (mut agent, events) = fake_agent(dir, notifications);
        agent.turn(Some("hi".into())).await;
        (agent, events)
    }

    #[test]
    fn codex_receives_the_full_mu_tool_set_including_interactive_bash() {
        mu_testutil::block_on_local(async {
            let (mut agent, _events) = crate::testing::agent_with(Vec::new(), Configs::default());
            agent.model.model = mu_base::models::ModelSpec::codex("gpt-6.3-astra");
            let tools = agent.codex_mcp_tool_defs();
            let bash = tools.iter().find(|t| t["name"] == "bash").expect("missing bash");
            assert_eq!(bash["inputSchema"]["properties"]["pty"]["type"], "boolean");
            for def in agent.tool_defs() {
                assert!(tools.iter().any(|t| t["name"] == def.name), "missing {}", def.name);
            }
        });
    }

    #[test]
    fn codex_native_web_search_follows_tool_policy_not_plugin_settings() {
        mu_testutil::block_on_local(async {
            let dir = mu_testutil::tmp();
            let notifications = r#"{"method":"item/agentMessage/delta","params":{"threadId":"t","turnId":"turn","itemId":"msg","delta":"OK"}}"#;
            let (mut agent, _events) = fake_agent(dir.path(), notifications);
            agent.ports.providers = Rc::new(Providers::for_tests_with_auth(
                agent.ports.providers.cfg(),
                GatewaySource::new(agent.ports.plugins.gateway_start()),
                dir.path().join("auth.json"),
            ));
            agent.turn(Some("native search without plugin or setup".into())).await;
            agent.ports.providers.store().set_web(Some(WebSearch::off())).unwrap();
            agent.turn(Some("plugin off does not disable native search".into())).await;

            agent.run.allow = Some(vec!["read".into()]);
            agent.turn(Some("no search tool in this turn".into())).await;
            agent.run.allow = None;
            agent.turn(Some("native search again".into())).await;

            let thread_requests = std::fs::read_to_string(dir.path().join("threads")).unwrap();
            let requests: Vec<Value> =
                thread_requests.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
            assert_eq!(requests.len(), 3);
            assert_eq!(requests[0]["method"], "thread/start");
            for (request, mode) in requests.iter().zip(["live", "disabled", "live"]) {
                assert_eq!(request["params"]["config"]["web_search"], mode);
            }
            for request in &requests[1..] {
                assert_eq!(request["method"], "thread/resume");
                assert_eq!(request["params"]["threadId"], "t");
            }
            agent.shutdown_codex().await;
        });
    }

    #[test]
    fn codex_web_search_starts_timing_before_the_query_arrives_on_completion() {
        mu_testutil::block_on_local(async {
            let dir = mu_testutil::tmp();
            let notifications = r#"{"method":"item/started","params":{"threadId":"t","turnId":"turn","item":{"id":"w","type":"webSearch","query":"","action":null}}}
{"method":"item/completed","params":{"threadId":"t","turnId":"turn","item":{"id":"w","type":"webSearch","query":"weather seattle","action":{"type":"search","query":"weather seattle"}}}}"#;
            let (mut agent, mut events) = fake_turn(dir.path(), notifications).await;
            let calls: Vec<_> = crate::testing::drain(&mut events)
                .into_iter()
                .filter(|e| {
                    matches!(
                        e,
                        AgentEvent::ToolCallStart { .. }
                            | AgentEvent::Timing(Timing::Tool { .. })
                            | AgentEvent::ToolStart { .. }
                            | AgentEvent::ToolEnd { .. }
                    )
                })
                .collect();
            assert!(matches!(
                &calls[..],
                [AgentEvent::ToolCallStart { id, name, builtin: true },
                 AgentEvent::Timing(Timing::Tool { id: clock, started_ms, duration_ms: None }),
                 AgentEvent::ToolStart { id: started, args, .. },
                 AgentEvent::ToolEnd { id: ended, output, .. },
                 AgentEvent::Timing(Timing::Tool { id: timed, started_ms: finished_start, duration_ms: Some(_) })]
                    if id == "w" && name == "web_search" && clock == id && started == id && ended == id && timed == id
                        && started_ms == finished_start && args["query"] == "weather seattle"
                        && output.text == "weather seattle" && !output.is_error
            ));
            agent.shutdown_codex().await;
        });
    }

    #[test]
    fn declined_command_is_not_a_silent_success() {
        let output = command_output(&json!({"status":"declined"}));
        assert!(output.is_error);
        assert!(matches!(output.meta, Some(ToolMeta::Bash(meta)) if meta.cancelled && meta.exit_code.is_none()));
    }

    #[test]
    fn codex_command_reports_the_live_command_and_finished_output() {
        mu_testutil::block_on_local(async {
            let dir = crate::testing::tmp_dir();
            let (_agent, mut events) = fake_turn(&dir, r#"{"method":"item/started","params":{"threadId":"t","turnId":"turn","item":{"id":"c","type":"commandExecution","command":"cargo test"}}}
{"method":"item/commandExecution/outputDelta","params":{"threadId":"t","turnId":"turn","itemId":"c","delta":"running"}}
{"method":"item/completed","params":{"threadId":"t","turnId":"turn","item":{"id":"c","type":"commandExecution","command":"cargo test","status":"failed","aggregatedOutput":"running λ\nFAILED","exitCode":101,"durationMs":1250}}}"#).await;
            std::fs::remove_dir_all(dir).unwrap();
            let mut calls = std::iter::from_fn(|| events.try_recv().ok()).filter(|e| {
                matches!(e, AgentEvent::ToolStart { .. } | AgentEvent::ToolOutput { .. } | AgentEvent::ToolEnd { .. })
            });
            let Some(AgentEvent::ToolStart { args, .. }) = calls.next() else { panic!("missing command") };
            assert_eq!(args["command"], "cargo test");
            assert!(
                matches!(calls.next(), Some(AgentEvent::ToolOutput { id, chunk }) if id == "c" && chunk == "running")
            );
            let Some(AgentEvent::ToolEnd { output, .. }) = calls.next() else { panic!("missing result") };
            assert!(output.is_error);
            assert_eq!(output.text, "running λ\nFAILED");
            let Some(ToolMeta::Bash(meta)) = output.meta else { panic!("missing bash metadata") };
            assert_eq!(meta.output_end, output.text.len());
            assert_eq!(meta.exit_code, Some(101));
            assert_eq!(meta.wall_secs, Some(1.25));
        });
    }

    #[test]
    fn turn_start_carries_persistent_as_the_effort() {
        mu_testutil::block_on_local(async {
            let dir = crate::testing::tmp_dir();
            fake_turn(&dir, "").await;
            let log = dir.join("turn");
            let sent: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&log).unwrap()).unwrap();
            assert_eq!(sent["params"]["effort"], "persistent");
            std::fs::remove_dir_all(dir).unwrap();
        });
    }

    #[test]
    fn codex_context_window_tracks_the_model_of_the_active_turn() {
        mu_testutil::block_on_local(async {
            let dir = crate::testing::tmp_dir();
            let notifications = r#"{"method":"thread/tokenUsage/updated","params":{"threadId":"t","turnId":"turn","tokenUsage":{"last":{"inputTokens":100},"modelContextWindow":320000}}}
{"method":"thread/tokenUsage/updated","params":{"threadId":"t","turnId":"turn3","tokenUsage":{"last":{"inputTokens":200},"modelContextWindow":640000}}}"#;
            let (mut agent, _events) = fake_turn(&dir, notifications).await;
            let first = agent.model.model.clone();
            let second = ModelSpec::codex("gpt-6.3-terra");
            assert_eq!(agent.codex_context_window(&first), Some(320_000));
            assert_eq!(agent.codex_context_window(&second), None);
            assert_eq!(agent.codex_context_window(&ModelSpec::antigravity(&first.wire_id)), None);

            agent.set_model(&second.id);
            assert_eq!(agent.codex_context_tokens(), None);
            agent.turn(Some("no usage for this turn".into())).await;
            assert_eq!(agent.codex_context_window(&first), None);
            assert_eq!(agent.codex_context_window(&second), None, "ignore usage for other turns");
            assert_eq!(agent.codex_context_tokens(), None);

            agent.turn(Some("usage for this turn".into())).await;
            assert_eq!(agent.codex_context_window(&second), Some(640_000));
            agent.shutdown_codex().await;
            std::fs::remove_dir_all(dir).unwrap();
        });
    }

    #[test]
    fn codex_receives_the_host_path_to_a_stored_paste() {
        mu_testutil::block_on_local(async {
            let mut cfg = Configs::default();
            cfg.mu.paste.auto_file_threshold = 1;
            let (mut agent, _events) = crate::testing::agent_with(Vec::new(), cfg);
            assert!(agent.ensure_session().await);
            let body = "λ\nβ";
            let mut input = mu_base::message::UserInput::from(format!("before {body} after"));
            let start = input.text.find(body).unwrap();
            input.pasted.push(start..start + body.len());
            assert!(agent.prepare_pastes(&mut input));

            let root = agent.tools.local_root();
            let path = std::fs::read_dir(root.join("pastes")).unwrap().next().unwrap().unwrap().path();
            let path = path.canonicalize().unwrap();
            let uri = format!("local://pastes/{}", path.file_name().unwrap().to_str().unwrap());
            assert_eq!(input.text, format!("before [Pasted text, 2 lines: {uri}] after"));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), body);
            assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);

            let msg = Message::user_input(&input);
            let expected = format!("before [Pasted text, 2 lines: {}] after", json!(path.to_str().unwrap()));
            assert_eq!(user_message_to_codex_inputs(&msg, &root), vec![UserInput::Text(expected.clone())]);
            assert!(matches!(&msg, Message::User { content, .. } if text_of(content) == input.text));
            assert_eq!(
                handoff_prompt(vec![&msg], &root).unwrap(),
                format!("<prior-conversation-context>\nUser: {expected}\n</prior-conversation-context>")
            );
        });
    }

    #[test]
    fn codex_leaves_other_local_references_and_missing_or_symlinked_pastes_unchanged() {
        let dir = crate::testing::tmp_dir();
        let root = dir.join("session");
        let name = format!("{}.txt", uuid::Uuid::new_v4());
        let missing = format!("{}.txt", uuid::Uuid::new_v4());
        mu_common::fs::write_private(&root.join("plan.md"), b"plan").unwrap();
        mu_common::fs::write_private(&root.join("pastes").join(&name), b"paste").unwrap();
        mu_common::fs::write_private(&root.join("pastes").join("ordinary.txt"), b"ordinary").unwrap();
        let linked = format!("{}.txt", uuid::Uuid::new_v4());
        let outside = dir.join(&linked);
        mu_common::fs::write_private(&outside, b"outside").unwrap();
        symlink(&outside, root.join("pastes").join(&linked)).unwrap();
        let text = format!(
            "local://pastes/{name}\n\
             [Pasted text, 2 lines: local://plan.md]\n\
             [Pasted text, 2 lines: local://pastes/ordinary.txt]\n\
             [Pasted text, 2 lines: local://pastes/{linked}]\n\
             [Pasted text, 2 lines: local://pastes/../../{linked}]\n\
             [Pasted text, 2 lines: local://pastes/{missing}]"
        );
        assert_eq!(user_message_to_codex_inputs(&Message::user(&text), &root), vec![UserInput::Text(text)]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn maps_codex_efforts() {
        let supported = vec!["low".into(), "medium".into(), "high".into(), "xhigh".into()];
        assert_eq!(codex_effort(Thinking::Off, &supported), None);
        assert_eq!(codex_effort(Thinking::Low, &supported).as_deref(), Some("low"));
        assert_eq!(codex_effort(Thinking::Medium, &supported).as_deref(), Some("medium"));
        assert_eq!(codex_effort(Thinking::High, &supported).as_deref(), Some("high"));
        assert_eq!(codex_effort(Thinking::XHigh, &supported).as_deref(), Some("xhigh"));
        assert_eq!(codex_effort(Thinking::Persistent, &supported).as_deref(), Some("xhigh"));
        assert_eq!(codex_effort(Thinking::Persistent, &[]).as_deref(), Some("max"));
        let long: Vec<String> = vec!["low".into(), "high".into(), "persistent".into()];
        assert_eq!(codex_effort(Thinking::Persistent, &long).as_deref(), Some("persistent"));
        assert_eq!(codex_effort(Thinking::Max, &long).as_deref(), Some("high"));
    }

    #[test]
    fn maps_rate_limit_buckets_to_quota_windows() {
        let buckets = vec![
            usage::Bucket { window: "weekly".into(), used_percent: 80.0, resets_at: Some(2000) },
            usage::Bucket { window: "5h".into(), used_percent: 25.0, resets_at: Some(1500) },
        ];
        let wins = usage_windows(&buckets, 1000);
        assert_eq!(wins.len(), 2);
        assert_eq!(wins[0].label, "5h");
        assert_eq!(wins[0].resets_in.as_secs(), 500);
        assert_eq!(wins[1].label, "7d");
        assert_eq!(wins[1].resets_in.as_secs(), 1000);
    }
}
