//! Antigravity CLI over ACP runtime integration for `Agent`.
//!
//! Branches from `Agent::run_loop` when `self.model.model.is_antigravity()`. Antigravity runs the
//! model/tool loop over ACP JSON-RPC 2.0 while `mu` owns the UI, tool execution/permissions
//! (`tool_exec.rs` via an in-process loopback HTTP MCP server), background jobs, and canonical
//! v3 JSONL transcript.
//!
//! Uses `_meta.antigravity.systemPrompt.append` on `session/new` (verified 1.0x quota; never passes
//! `--agent`), and enforces Option B: `mcp_mu_*` permission requests are allowed (subject to `mu`'s
//! own policy/approval gate inside the MCP handler) while non-`mcp_mu_*` permission requests are
//! denied.

use super::mcp_http_loopback::{LoopbackMcpServer, McpHttpEvent};
use super::*;
use mu_antigravity::{
    Client, ClientHandle, ConfigOption, ContentBlock, Inbound, McpServerConfig, PermissionDecision, PermissionRequest,
    RpcCallError, SessionUpdate, SpawnOpts, complete_once, is_auth_error, resolve_command,
};
use mu_base::message::Usage;
use mu_base::models::Thinking;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::mpsc;

pub(super) const ANTIGRAVITY_CHECKPOINT_TYPE: &str = "antigravity_runtime_v1";
const MCP_SERVER_NAME: &str = "mu";
const MCP_TOOL_PREFIX: &str = "mcp_mu_";
const HANDOFF_MAX_CHARS: usize = 24_000;
/// One user or assistant message in a handoff is cut to this, so one long message cannot take the whole budget.
const HANDOFF_MSG_CHARS: usize = 4_000;

/// `s` cut to `max` characters, with a mark when it was cut.
fn clip(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((end, _)) => format!("{}…[cut]", &s[..end]),
        None => s.to_string(),
    }
}

/// Persisted via `SessionFile::custom("antigravity_runtime_v1", ...)` at settled turn boundaries.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct AntigravityCheckpoint {
    pub session_id: String,
    pub last_entry_id: Option<String>,
    pub command: String,
    pub gemini_dir: Option<String>,
    pub app_data_dir: Option<String>,
    pub epoch: u64,
}

/// Warm Antigravity ACP subprocess + loopback HTTP MCP server owned by `Agent`.
pub(super) struct AntigravityRuntime {
    client: Client,
    handle: ClientHandle,
    mcp_server: LoopbackMcpServer,
    mcp_rx: mpsc::Receiver<McpHttpEvent>,
    session_id: String,
    model: String,
    thought_level: Option<String>,
    config_options: Vec<ConfigOption>,
    cwd: PathBuf,
    mode_name: Option<String>,
    command: PathBuf,
    gemini_dir: Option<PathBuf>,
    app_data_dir: Option<String>,
    inflight_cancels: HashMap<String, CancellationToken>,
    /// Latest context occupancy reported by `usage_update`, paired with `messages.len()` at that moment.
    context_used: Option<(u64, usize)>,
    /// Latest context window size reported by `usage_update`.
    context_window: Option<u32>,
}

impl AntigravityRuntime {
    pub(super) fn matches_config(
        &self,
        cwd: &Path,
        mode_name: Option<&str>,
        command: &Path,
        gemini_dir: Option<&Path>,
        app_data_dir: Option<&str>,
    ) -> bool {
        self.cwd == cwd
            && self.mode_name.as_deref() == mode_name
            && self.command == command
            && self.gemini_dir.as_deref() == gemini_dir
            && self.app_data_dir.as_deref() == app_data_dir
    }
}

fn rpc_key(v: &Value) -> String {
    v.as_str().map(String::from).unwrap_or_else(|| v.to_string())
}

fn tool_output_to_mcp(out: &ToolOutput) -> Value {
    let mut content = Vec::new();
    if !out.text.is_empty() || out.images.is_empty() {
        content.push(json!({"type": "text", "text": out.text}));
    }
    for img in &out.images {
        content.push(match images::base64_of(img) {
            Some(data) => json!({"type": "image", "data": data, "mimeType": img.mime_type}),
            None => json!({"type": "text", "text": images::unavailable(img)}),
        });
    }
    json!({"content": content, "isError": out.is_error})
}

pub(super) fn user_message_to_acp_blocks(msg: &Message) -> Vec<ContentBlock> {
    match msg {
        Message::User { content, .. } => {
            let mut blocks = Vec::new();
            for part in content {
                match part {
                    Block::Text { text } if !text.is_empty() => {
                        blocks.push(ContentBlock::text(text.clone()));
                    }
                    Block::Image(img) => blocks.push(match images::base64_of(img) {
                        Some(data) => ContentBlock::image(data, img.mime_type.clone()),
                        None => ContentBlock::text(images::unavailable(img)),
                    }),
                    _ => {}
                }
            }
            if blocks.is_empty() {
                blocks.push(ContentBlock::text(String::new()));
            }
            blocks
        }
        other => vec![ContentBlock::text(format!("{other:?}"))],
    }
}

fn messages_to_acp_blocks(msgs: &[Message]) -> Vec<ContentBlock> {
    let mut blocks = Vec::new();
    for msg in msgs {
        for block in user_message_to_acp_blocks(msg) {
            match (blocks.last_mut(), block) {
                (Some(ContentBlock::Text { text: prev }), ContentBlock::Text { text }) => {
                    if !prev.is_empty() && !text.is_empty() {
                        prev.push_str("\n\n");
                    }
                    prev.push_str(&text);
                }
                (_, b) => blocks.push(b),
            }
        }
    }
    if blocks.is_empty() {
        blocks.push(ContentBlock::text(String::new()));
    }
    blocks
}

fn prompt_usage_to_mu(u: &mu_antigravity::PromptUsage) -> Usage {
    // Antigravity ACP normally includes `thoughtTokens` inside `outputTokens` (so
    // `input + output + cached == total`). Only add `thoughtTokens` when `total_tokens`
    // confirms it was reported separately, and strip `cached_read_tokens` from `input_tokens`
    // if `total_tokens` confirms `input_tokens` already included cached reads.
    let base = u.input_tokens + u.output_tokens + u.cached_read_tokens + u.cached_write_tokens;
    let output = if u.total_tokens > 0 && base + u.thought_tokens == u.total_tokens {
        u.output_tokens + u.thought_tokens
    } else {
        u.output_tokens
    };
    let input = if u.total_tokens > 0
        && u.cached_read_tokens > 0
        && u.cached_read_tokens <= u.input_tokens
        && u.input_tokens + output + u.cached_write_tokens == u.total_tokens
    {
        u.input_tokens - u.cached_read_tokens
    } else {
        u.input_tokens
    };
    Usage { input, output, cache_read: u.cached_read_tokens, cache_write: u.cached_write_tokens, ..Usage::default() }
}

fn prepend_handoff(mut blocks: Vec<ContentBlock>, handoff: &str) -> Vec<ContentBlock> {
    if let Some(ContentBlock::Text { text }) = blocks.first_mut() {
        *text = format!("{handoff}\n\n{text}");
    } else {
        blocks.insert(0, ContentBlock::text(handoff));
    }
    blocks
}

/// Map `mu`'s `Thinking` level to an ACP `thought_level` value supported by the current session.
fn map_thought_level(thinking: Thinking, config_options: &[ConfigOption]) -> Option<String> {
    let opt = config_options.iter().find(|c| c.id == "thought_level" || c.category.as_deref() == Some("thought_level"));
    let offered: Vec<&str> = opt.map(|o| o.options.iter().map(|v| v.value.as_str()).collect()).unwrap_or_default();

    let candidates: &[&str] = match thinking {
        Thinking::Off => &["off", "none", "low"],
        Thinking::Low => &["low"],
        Thinking::Medium => &["medium", "low"],
        Thinking::High => &["high", "medium"],
        Thinking::XHigh => &["xhigh", "high"],
        Thinking::Max => &["max", "xhigh", "high"],
    };

    if offered.is_empty() {
        // Session didn't advertise explicit options; send standard level if not Off.
        return match thinking {
            Thinking::Off => None,
            _ => Some(candidates[0].to_string()),
        };
    }

    for c in candidates {
        if offered.contains(c) {
            return Some((*c).to_string());
        }
    }
    None
}

/// Extract the `mu` tool name if a `session/request_permission` targets our loopback MCP server.
fn extract_mu_mcp_tool_name(req: &PermissionRequest) -> Option<&str> {
    fn parse(raw: &str) -> Option<&str> {
        let s = raw.trim();
        let rest = s
            .strip_prefix(MCP_TOOL_PREFIX)
            .or_else(|| s.strip_prefix("Run ").and_then(|r| r.strip_prefix(MCP_TOOL_PREFIX)))
            .or_else(|| s.strip_prefix("mu/"))
            .or_else(|| s.strip_prefix("mu:"))
            .or_else(|| s.strip_prefix("mcp(mu/"))
            .or_else(|| s.strip_prefix("mcp(mu:"))
            .or_else(|| s.strip_prefix("mcp \"mu/"))
            .or_else(|| s.strip_prefix("mcp \"mu:"))?;
        let name = rest.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '"' | '\'' | ',')).next()?;
        (!name.is_empty()).then_some(name)
    }
    if let Some(name) = req.name.as_deref() {
        return parse(name);
    }
    parse(&req.title)
}

impl Agent {
    /// Tear down any live Antigravity ACP subprocess and loopback HTTP MCP server.
    pub(super) async fn shutdown_antigravity(&mut self) {
        if let Some(rt) = self.antigravity.take() {
            let _ = rt.handle.session_close(&rt.session_id).await;
            let _ = rt.client.close().await;
            drop(rt.mcp_server);
        }
    }

    /// Synchronously drop the Antigravity ACP subprocess and loopback MCP server.
    pub(super) fn drop_antigravity(&mut self) {
        self.antigravity = None;
    }

    /// Build the redacted Antigravity system prompt addendum (`_meta.antigravity.systemPrompt.append`).
    fn system_antigravity(&self) -> String {
        let mcp = self.ports.plugins.mcp_instructions();
        let roles = self.delegated_roles();
        let mode = self.active_mode().map(|m| {
            let mut text = m.render(&m.prompt);
            if self.run.headless_modes {
                text.push_str("\n\n");
                text.push_str(&m.render(&m.exit.headless));
            }
            text
        });
        let prompt = prompt::system_prompt_antigravity(&PromptInput {
            ctx: &self.ctx,
            cwd: &self.cwd,
            model: &self.model.model.id,
            agent_prompt: self.run.agent_prompt.as_deref(),
            mode: mode.as_deref(),
            plugin_ctx: &self.plugin_ctx,
            mcp_instructions: mcp.as_deref(),
            hashline: mu_tools::tools::edit::is_hashline(),
            bash: self.policy().permits("bash"),
            jobs: self.tools.jobs.is_some(),
            ask: self.policy().permits("ask"),
            task: self.policy().permits("task"),
            subagent: self.run.subagent,
            roles: &roles,
        });
        secrets::redact(&prompt, &self.cwd).text
    }

    fn antigravity_mcp_tool_defs(&self) -> Vec<Value> {
        self.tool_defs()
            .into_iter()
            .map(|d| json!({"name": d.name, "description": d.description, "inputSchema": d.schema}))
            .collect()
    }

    pub(super) fn resolve_antigravity_env(&self) -> Result<(PathBuf, Option<PathBuf>, Option<String>), String> {
        let cfg = &self.ports.providers.cfg.mu.antigravity;
        if !cfg.enabled {
            return Err("Antigravity runtime is disabled (`[antigravity] enabled = false` in config.toml)".into());
        }
        let base_dir = mu_common::paths::Home::from_env().profile_home();
        let cmd = resolve_command(cfg.command.as_deref(), &base_dir).ok_or_else(|| {
            let name = cfg.command.as_deref().unwrap_or("antigravity");
            format!(
                "Antigravity CLI `{name}` not found. Install Antigravity or set `[antigravity] command` in ~/.mu/config.toml."
            )
        })?;
        Ok((cmd, cfg.gemini_dir.clone(), cfg.app_data_dir.clone()))
    }

    /// One-shot tool-free completion via `antigravity acp` (for compaction summaries and titles).
    pub(super) async fn complete_via_antigravity(
        &self,
        model: &str,
        system_append: &str,
        prompt_text: &str,
        cancel: &CancellationToken,
    ) -> Result<String, String> {
        let (cmd, gemini_dir, app_data_dir) = self.resolve_antigravity_env()?;
        let mut opts = SpawnOpts::new(cmd, self.cwd.clone());
        opts.gemini_dir = gemini_dir;
        opts.app_data_dir = app_data_dir;
        opts.init_timeout = Duration::from_secs(30);
        opts.request_timeout = Duration::from_secs(120);
        let (text, _res) = complete_once(opts, Some(model), Some(system_append), prompt_text, cancel.clone())
            .await
            .map_err(|e| e.to_string())?;
        Ok(text)
    }

    /// Build a bounded text handoff of prior `self.messages` (excluding the latest user prompt)
    /// when starting a fresh ACP session in an existing conversation.
    fn build_antigravity_handoff(&self) -> Option<String> {
        let count = self.messages.len().saturating_sub(1);
        if count == 0 {
            return None;
        }
        let mut out = String::from("<prior-conversation>\n");
        if let Some(c) = &self.compaction.state {
            out.push_str("Summary of the earliest part:\n");
            out.push_str(c.summary.trim());
            out.push('\n');
        }
        // Newest first, so what fits is the end of the conversation, which is what the next prompt continues.
        let prior = &self.messages.to_vec()[..count];
        let mut kept: Vec<String> = Vec::new();
        let mut used = out.len();
        let mut omitted = false;
        for m in prior.iter().rev() {
            let line = match m {
                Message::User { content, .. } => format!("User: {}\n", clip(&text_of(content), HANDOFF_MSG_CHARS)),
                Message::Assistant { content, .. } => {
                    let t = text_of(content);
                    if t.is_empty() {
                        continue;
                    }
                    format!("Assistant: {}\n", clip(&t, HANDOFF_MSG_CHARS))
                }
                Message::ToolResult { tool_name, content, is_error, .. } => {
                    let status = if *is_error { "error" } else { "ok" };
                    format!("Tool({tool_name}, {status}): {}\n", clip(&text_of(content), 400))
                }
            };
            if used + line.len() > HANDOFF_MAX_CHARS {
                omitted = true;
                break;
            }
            used += line.len();
            kept.push(line);
        }
        if omitted {
            out.push_str("...(earlier messages omitted)...\n");
        }
        out.extend(kept.iter().rev().map(String::as_str));
        out.push_str("</prior-conversation>");
        Some(secrets::redact(&out, &self.cwd).text)
    }

    /// Ensure a live `AntigravityRuntime` is running and synchronized with model/thinking/tools.
    /// Returns `true` when a fresh ACP session was started (and may need a handoff prefix).
    async fn ensure_antigravity_runtime(&mut self) -> Result<bool, String> {
        let (cmd, gemini_dir, app_data_dir) = self.resolve_antigravity_env()?;
        let mode_name = self.active_mode().map(|m| m.name.clone());
        let desired_model = self.model.model.wire_id.clone();

        let reuse = self.antigravity.as_ref().is_some_and(|rt| {
            rt.matches_config(&self.cwd, mode_name.as_deref(), &cmd, gemini_dir.as_deref(), app_data_dir.as_deref())
        });

        let fresh_session = if reuse {
            if let Some(rt) = self.antigravity.as_ref() {
                rt.mcp_server.set_tools(self.antigravity_mcp_tool_defs());
            }
            false
        } else {
            self.shutdown_antigravity().await;

            let initial_tools = self.antigravity_mcp_tool_defs();
            let (mcp_server, mcp_rx) = LoopbackMcpServer::start(initial_tools)
                .await
                .map_err(|e| format!("failed to start loopback MCP server: {e}"))?;

            let mcp_cfg = McpServerConfig::Http {
                name: MCP_SERVER_NAME.to_string(),
                url: mcp_server.url(),
                headers: vec![mcp_server.bearer_header()],
            };

            let mut opts = SpawnOpts::new(cmd.clone(), self.cwd.clone());
            opts.gemini_dir = gemini_dir.clone();
            opts.app_data_dir = app_data_dir.clone();

            let client = Client::spawn(opts).await.map_err(|e| format!("failed to start antigravity acp: {e}"))?;
            let handle = client.handle();

            // Attempt exact cross-restart `session/resume` only if the checkpoint matches the
            // exact last entry before the new user prompt.
            let prev_entry_id = if self.messages.len() >= 2 { self.messages.id(self.messages.len() - 2) } else { None };
            let resume_sid = self.antigravity_checkpoint.as_ref().and_then(|ck| {
                let same_env = ck.command == cmd.display().to_string()
                    && ck.gemini_dir.as_deref() == gemini_dir.as_ref().map(|p| p.to_string_lossy()).as_deref()
                    && ck.app_data_dir == app_data_dir;
                let same_chain = ck.last_entry_id.as_deref() == prev_entry_id;
                (same_env && same_chain).then(|| ck.session_id.clone())
            });

            let (sess_res, resumed) = if let Some(sid) = resume_sid {
                match handle.session_resume(&sid, &self.cwd, std::slice::from_ref(&mcp_cfg)).await {
                    Ok(res) => (res, true),
                    Err(_) => {
                        let append = self.system_antigravity();
                        let res = handle
                            .session_new(&self.cwd, std::slice::from_ref(&mcp_cfg), Some(&append))
                            .await
                            .map_err(format_acp_session_error)?;
                        (res, false)
                    }
                }
            } else {
                let append = self.system_antigravity();
                let res = handle
                    .session_new(&self.cwd, std::slice::from_ref(&mcp_cfg), Some(&append))
                    .await
                    .map_err(format_acp_session_error)?;
                (res, false)
            };

            let current_model = sess_res.current_model_id.clone().unwrap_or_default();
            let current_thought = sess_res
                .config_options
                .iter()
                .find(|c| c.id == "thought_level" || c.category.as_deref() == Some("thought_level"))
                .map(|c| c.current_value.clone());

            self.antigravity = Some(AntigravityRuntime {
                client,
                handle,
                mcp_server,
                mcp_rx,
                session_id: sess_res.session_id,
                model: current_model,
                thought_level: current_thought,
                config_options: sess_res.config_options,
                cwd: self.cwd.clone(),
                mode_name,
                command: cmd,
                gemini_dir,
                app_data_dir,
                inflight_cancels: HashMap::new(),
                context_used: None,
                context_window: None,
            });
            !resumed
        };

        // Sync model and thought_level if they differ from the active session settings.
        if let Some(rt) = self.antigravity.as_mut()
            && !desired_model.is_empty()
            && rt.model != desired_model
        {
            match rt.handle.session_set_config_option(&rt.session_id, "model", &desired_model).await {
                Ok(opts) => {
                    if !opts.is_empty() {
                        rt.thought_level = opts
                            .iter()
                            .find(|c| c.id == "thought_level" || c.category.as_deref() == Some("thought_level"))
                            .map(|c| c.current_value.clone());
                        rt.config_options = opts;
                    }
                    rt.model = desired_model;
                    rt.context_used = None;
                    rt.context_window = None;
                }
                Err(_) => {
                    if rt.handle.session_set_model(&rt.session_id, &desired_model).await.is_ok() {
                        rt.model = desired_model;
                        rt.context_used = None;
                        rt.context_window = None;
                    }
                }
            }
        }

        self.sync_antigravity_thought_level().await;

        Ok(fresh_session)
    }

    async fn sync_antigravity_thought_level(&mut self) {
        let thinking = self.model.live_thinking.get();
        if let Some(rt) = self.antigravity.as_mut()
            && let Some(desired_thought) = map_thought_level(thinking, &rt.config_options)
            && rt.thought_level.as_deref() != Some(desired_thought.as_str())
            && let Ok(opts) =
                rt.handle.session_set_config_option(&rt.session_id, "thought_level", &desired_thought).await
        {
            if !opts.is_empty() {
                rt.config_options = opts;
            }
            rt.thought_level = Some(desired_thought);
        }
    }

    /// Context occupancy reported by Antigravity's `usage_update`, plus estimates of any messages
    /// appended after it.
    pub(super) fn antigravity_context_tokens(&self) -> Option<u64> {
        if !self.model.model.is_antigravity() {
            return None;
        }
        let (used, at_len) = self.antigravity.as_ref()?.context_used?;
        let entries = self.messages.entries();
        if at_len > entries.len() || at_len < self.compaction.fresh_from {
            return None;
        }
        let trailing: u64 = entries[at_len..].iter().map(|e| e.msg.estimate_tokens(&self.model.model)).sum();
        Some(used.saturating_add(trailing))
    }

    /// Context window size last reported by Antigravity's `usage_update`.
    pub(super) fn antigravity_context_window(&self) -> Option<u32> {
        self.antigravity.as_ref()?.context_window
    }

    /// Main turn loop for `RuntimeKind::Antigravity` models.
    pub(super) async fn run_antigravity_loop(&mut self, cancel: &CancellationToken) -> Flow {
        let fresh_session = match self.ensure_antigravity_runtime().await {
            Ok(fresh) => fresh,
            Err(e) => {
                self.error(format!("error: {e}"));
                return Flow::Failed;
            }
        };

        let Some(last_msg) = self.messages.last().cloned() else {
            return Flow::Done;
        };
        let mut prompt_blocks = user_message_to_acp_blocks(&last_msg);
        if fresh_session && let Some(handoff) = self.build_antigravity_handoff() {
            prompt_blocks = prepend_handoff(prompt_blocks, &handoff);
        }

        let (handle, session_id) = match self.antigravity.as_ref() {
            Some(rt) => (rt.handle.clone(), rt.session_id.clone()),
            None => return Flow::Failed,
        };

        loop {
            let mut prompt_rx = match handle.session_prompt_start(&session_id, &prompt_blocks).await {
                Ok(rx) => rx,
                Err(e) => {
                    self.drop_antigravity();
                    self.error(format!("error: failed to send prompt to antigravity acp: {e}"));
                    return Flow::Failed;
                }
            };

            let mut streamed_text = String::new();
            let mut streamed_thinking = String::new();
            let mut cancel_sent = false;
            let mut urgent_sent = false;
            let mut got_usage_update = false;
            let mut urgent_tok = self.call_token(cancel);

            let prompt_res = loop {
                enum Event {
                    Cancelled,
                    UrgentInterrupt,
                    Mcp(Option<McpHttpEvent>),
                    Acp(Option<Inbound>),
                    PromptDone(
                        Result<Result<Value, mu_antigravity::JsonRpcError>, tokio::sync::oneshot::error::RecvError>,
                    ),
                }

                let ev = {
                    let Some(rt) = self.antigravity.as_mut() else {
                        return Flow::Failed;
                    };
                    tokio::select! {
                        biased;
                        _ = cancel.cancelled(), if !cancel_sent => Event::Cancelled,
                        _ = urgent_tok.cancelled(), if !cancel_sent && !urgent_sent => Event::UrgentInterrupt,
                        m = rt.mcp_rx.recv() => Event::Mcp(m),
                        a = rt.client.recv() => Event::Acp(a),
                        p = &mut prompt_rx => Event::PromptDone(p),
                    }
                };

                match ev {
                    Event::Cancelled => {
                        cancel_sent = true;
                        let _ = handle.session_cancel(&session_id).await;
                        if let Some(rt) = self.antigravity.as_mut() {
                            for tok in rt.inflight_cancels.values() {
                                tok.cancel();
                            }
                        }
                    }
                    Event::UrgentInterrupt => {
                        urgent_sent = true;
                        let _ = handle.session_cancel(&session_id).await;
                        if let Some(rt) = self.antigravity.as_mut() {
                            for tok in rt.inflight_cancels.values() {
                                tok.cancel();
                            }
                        }
                    }
                    Event::Mcp(Some(McpHttpEvent::Call { rpc_id, name, args, reply_tx, cancel: http_cancel })) => {
                        let tool_use_id = format!("ag-mcp-{}", rpc_key(&rpc_id));
                        let call_cancel = cancel.child_token();
                        // Also cancel if HTTP client drops the connection.
                        let linked_cancel = call_cancel.clone();
                        let watcher = tokio::spawn(async move {
                            http_cancel.cancelled().await;
                            linked_cancel.cancel();
                        });

                        let rk = rpc_key(&rpc_id);
                        if let Some(rt) = self.antigravity.as_mut() {
                            rt.inflight_cancels.insert(rk.clone(), call_cancel.clone());
                        }

                        // The call is stored before its result, with what the model said up to it, so the history
                        // stays paired for whichever model answers next.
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
                        let call = Message::Assistant {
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
                        self.record_reply(call, StopReason::ToolUse);

                        let (args, stop) = self.open_tool(&tool_use_id, &name, args).await;
                        let out = self.run_opened(&tool_use_id, &name, args, stop, None, &call_cancel).await;
                        self.push_result(&tool_use_id, &name, &out);

                        watcher.abort();
                        if let Some(rt) = self.antigravity.as_mut() {
                            rt.inflight_cancels.remove(&rk);
                        }

                        let mcp_val = tool_output_to_mcp(&out);
                        let _ = reply_tx.send(json!({
                            "jsonrpc": "2.0",
                            "id": rpc_id,
                            "result": mcp_val,
                        }));

                        // `run_opened` replaced `inbox.tool_cancel`; re-arm our urgent listener.
                        urgent_tok = self.call_token(cancel);
                        if !cancel_sent && !urgent_sent && self.ports.inbox.borrow().urgent {
                            urgent_sent = true;
                            let _ = handle.session_cancel(&session_id).await;
                        }
                    }
                    Event::Mcp(Some(McpHttpEvent::Cancel { request_id })) => {
                        let rk = rpc_key(&request_id);
                        if let Some(rt) = self.antigravity.as_mut()
                            && let Some(tok) = rt.inflight_cancels.remove(&rk)
                        {
                            tok.cancel();
                        }
                    }
                    Event::Mcp(None) => {}
                    Event::Acp(Some(Inbound::Update { update, .. })) => {
                        if matches!(update, SessionUpdate::UsageUpdate { used, .. } if used > 0) {
                            got_usage_update = true;
                        }
                        self.handle_antigravity_update(update, &mut streamed_text, &mut streamed_thinking);
                    }
                    Event::Acp(Some(Inbound::PermissionRequest(req))) => {
                        let decision = self.decide_antigravity_permission(&req);
                        let _ = handle.reply_permission(req.rpc_id, decision).await;
                    }
                    Event::Acp(Some(Inbound::ServerRequest { rpc_id, method, .. })) => {
                        let _ = handle.reply_error(rpc_id, -32601, &format!("unsupported method: {method}")).await;
                    }
                    Event::Acp(Some(Inbound::Eof { stderr_tail, .. })) => {
                        self.antigravity = None;
                        if cancel.is_cancelled() {
                            return Flow::Aborted;
                        }
                        let tail = stderr_tail_str(Some(&stderr_tail), &handle);
                        let msg = if tail.is_empty() {
                            "Antigravity ACP exited unexpectedly".to_string()
                        } else {
                            format!("Antigravity ACP exited: {}", secrets::redact(&tail, &self.cwd).text)
                        };
                        self.error(format!("error: {msg}"));
                        return Flow::Failed;
                    }
                    Event::Acp(None) => {
                        self.antigravity = None;
                        if cancel.is_cancelled() {
                            return Flow::Aborted;
                        }
                        let tail = handle.stderr_tail();
                        let msg = if tail.is_empty() {
                            "Antigravity ACP exited unexpectedly".to_string()
                        } else {
                            format!("Antigravity ACP exited: {}", secrets::redact(&tail, &self.cwd).text)
                        };
                        self.error(format!("error: {msg}"));
                        return Flow::Failed;
                    }
                    Event::PromptDone(res) => break res,
                }
            };

            // Drain any session/update notifications queued before the prompt RPC response.
            let mut pending_updates = Vec::new();
            if let Some(rt) = self.antigravity.as_mut() {
                while let Some(ev) = rt.client.try_recv() {
                    if let Inbound::Update { update, .. } = ev {
                        pending_updates.push(update);
                    }
                }
            }
            for u in pending_updates {
                if matches!(u, SessionUpdate::UsageUpdate { used, .. } if used > 0) {
                    got_usage_update = true;
                }
                self.handle_antigravity_update(u, &mut streamed_text, &mut streamed_thinking);
            }

            if !streamed_text.is_empty() || !streamed_thinking.is_empty() {
                self.emit(AgentEvent::BlockEnd);
            }

            let prompt_res = match prompt_res {
                Ok(Ok(v)) => mu_antigravity::protocol::parse_prompt_result(&v),
                Ok(Err(rpc_err)) => {
                    if cancel.is_cancelled() {
                        return Flow::Aborted;
                    }
                    let msg = if is_auth_error(&rpc_err) {
                        format!(
                            "Antigravity authentication required ({}). Run `antigravity` to sign in, then retry.",
                            rpc_err.message
                        )
                    } else {
                        format!("Antigravity ACP error: {rpc_err}")
                    };
                    self.error(format!("error: {}", secrets::redact(&msg, &self.cwd).text));
                    return Flow::Failed;
                }
                Err(_) => {
                    self.antigravity = None;
                    if cancel.is_cancelled() {
                        return Flow::Aborted;
                    }
                    let tail = handle.stderr_tail();
                    let msg = if tail.is_empty() {
                        "Antigravity ACP exited during prompt".to_string()
                    } else {
                        format!("Antigravity ACP exited: {}", secrets::redact(&tail, &self.cwd).text)
                    };
                    self.error(format!("error: {msg}"));
                    return Flow::Failed;
                }
            };

            let mut assistant_blocks = Vec::new();
            if !streamed_thinking.is_empty() {
                assistant_blocks.push(Block::Thinking {
                    thinking: streamed_thinking,
                    thinking_signature: None,
                    secs: None,
                });
            }
            if !streamed_text.is_empty() {
                assistant_blocks.push(Block::Text { text: streamed_text });
            }

            let mut usage = prompt_res.usage.as_ref().map(prompt_usage_to_mu).unwrap_or_default();

            let stop = if cancel.is_cancelled() || (prompt_res.stop_reason == "cancelled" && !urgent_sent) {
                StopReason::Aborted
            } else {
                StopReason::Stop
            };

            if !assistant_blocks.is_empty() {
                // `usage_update` already includes this reply; advance its anchor so `record_reply`'s
                // status emission does not add this reply's estimate on top of `used`.
                if got_usage_update
                    && let Some(rt) = self.antigravity.as_mut()
                    && let Some((used, _)) = rt.context_used
                {
                    rt.context_used = Some((used, self.messages.len() + 1));
                }
                let msg = Message::Assistant {
                    content: assistant_blocks,
                    api: self.model.model.api.as_str().into(),
                    provider: self.model.model.provider.clone(),
                    model: self.model.model.id.clone(),
                    usage,
                    stop_reason: stop,
                    error_message: None,
                    response_id: None,
                    timestamp: now_ms(),
                };
                self.record_reply(msg, stop);
            } else if usage.input + usage.output + usage.cache_read + usage.cache_write > 0 {
                self.costs.cost.record(&self.model.model.provider, &self.model.model.id, &mut usage);
                self.emit_status();
            }

            // Persist resumable checkpoint at settled boundary.
            if !cancel.is_cancelled()
                && let Some(rt) = self.antigravity.as_ref()
            {
                let ck = AntigravityCheckpoint {
                    session_id: rt.session_id.clone(),
                    last_entry_id: self.messages.last_id().map(String::from),
                    command: rt.command.display().to_string(),
                    gemini_dir: rt.gemini_dir.as_ref().map(|p| p.display().to_string()),
                    app_data_dir: rt.app_data_dir.clone(),
                    epoch: rt.handle.epoch(),
                };
                if let Some(s) = self.session.as_mut()
                    && let Ok(v) = serde_json::to_value(&ck)
                {
                    s.custom(ANTIGRAVITY_CHECKPOINT_TYPE, v);
                }
                self.antigravity_checkpoint = Some(ck);
            }

            if cancel.is_cancelled() {
                return Flow::Aborted;
            }
            if self.ports.inbox.borrow().stop {
                return Flow::Stopped;
            }

            // Deliver any queued steering messages, finished background jobs, or `mu notify` notes
            // on the same live ACP session — matching `Agent::run_loop`'s `settle_pass`.
            let before = self.messages.len();
            let steered = self.take_steer();
            let delivered = self.take_jobs() | self.take_notify();
            if steered || delivered {
                let added = &self.messages.to_vec()[before..];
                prompt_blocks = messages_to_acp_blocks(added);
                self.sync_antigravity_thought_level().await;
                continue;
            }

            if prompt_res.stop_reason == "cancelled" {
                return Flow::Aborted;
            }
            return Flow::Done;
        }
    }

    fn handle_antigravity_update(
        &mut self,
        update: SessionUpdate,
        streamed_text: &mut String,
        streamed_thinking: &mut String,
    ) {
        match update {
            SessionUpdate::AgentMessageChunk { text } if !text.is_empty() => {
                streamed_text.push_str(&text);
                self.emit(AgentEvent::Text(text));
            }
            SessionUpdate::AgentThoughtChunk { text } if !text.is_empty() => {
                streamed_thinking.push_str(&text);
                self.emit(AgentEvent::Thinking(text));
            }
            SessionUpdate::UsageUpdate { used, size } => {
                let mut changed = false;
                let msg_len = self.messages.len();
                let explicit_window =
                    self.ports.providers.cfg.model_limits(&self.model.model.id).and_then(|l| l.context_window);
                if let Some(rt) = self.antigravity.as_mut() {
                    if used > 0 {
                        rt.context_used = Some((used, msg_len));
                        changed = true;
                    }
                    if size > 0 {
                        let sz = u32::try_from(size).unwrap_or(u32::MAX);
                        rt.context_window = Some(sz);
                        if explicit_window.is_none() && self.model.model.context_window != sz {
                            self.model.model.context_window = sz;
                        }
                        changed = true;
                    }
                }
                if changed {
                    self.emit_status();
                }
            }
            SessionUpdate::ConfigOptionUpdate { config_options } => {
                if let Some(rt) = self.antigravity.as_mut() {
                    rt.config_options = config_options;
                }
            }
            _ => {}
        }
    }

    /// Option B permission bridge: allow `mcp_mu_*` (subject to `mu` policy; `mu` runs its own
    /// approval/sandbox gate in `open_tool`/`run_opened`), and deny all non-`mcp_mu_*` built-ins.
    fn decide_antigravity_permission(&self, req: &PermissionRequest) -> PermissionDecision {
        if let Some(mu_name) = extract_mu_mcp_tool_name(req)
            && self.policy().permits(mu_name)
            && let Some(opt_id) = req.find_option(&["allow_once", "allow_always"])
        {
            return PermissionDecision::Selected(opt_id.to_string());
        }
        req.find_option(&["reject_once", "reject_always"])
            .map(|id| PermissionDecision::Selected(id.to_string()))
            .unwrap_or(PermissionDecision::Cancelled)
    }
}

fn stderr_tail_str(explicit: Option<&str>, handle: &ClientHandle) -> String {
    if let Some(s) = explicit
        && !s.is_empty()
    {
        return s.to_string();
    }
    handle.stderr_tail()
}

fn format_acp_session_error(err: RpcCallError) -> String {
    match err {
        RpcCallError::Rpc(e) if is_auth_error(&e) => {
            format!("Antigravity authentication required ({}). Run `antigravity` to sign in.", e.message)
        }
        other => format!("antigravity session/new failed: {other}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{agent_with, drain, tmp_dir};
    use mu_antigravity::{ConfigOptionValue, PermissionOption};
    use mu_base::config::Configs;
    use mu_testutil::block_on_local as run;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn maps_thought_levels_to_offered_options() {
        let opts = vec![ConfigOption {
            id: "thought_level".into(),
            name: "Thought Level".into(),
            category: Some("thought_level".into()),
            current_value: "low".into(),
            options: vec![
                ConfigOptionValue { value: "low".into(), name: "Low".into(), description: None },
                ConfigOptionValue { value: "medium".into(), name: "Medium".into(), description: None },
                ConfigOptionValue { value: "high".into(), name: "High".into(), description: None },
            ],
        }];
        assert_eq!(map_thought_level(Thinking::Low, &opts).as_deref(), Some("low"));
        assert_eq!(map_thought_level(Thinking::High, &opts).as_deref(), Some("high"));
        assert_eq!(map_thought_level(Thinking::XHigh, &opts).as_deref(), Some("high"));
        assert_eq!(map_thought_level(Thinking::Off, &opts).as_deref(), Some("low"));
    }

    #[test]
    fn extracts_mu_mcp_tool_names_only() {
        let mk = |name: Option<&str>, title: &str| PermissionRequest {
            rpc_id: json!(1),
            session_id: "s".into(),
            tool_call_id: "tc".into(),
            name: name.map(String::from),
            title: title.into(),
            kind: Some("other".into()),
            raw_input: None,
            options: vec![
                PermissionOption { option_id: "a".into(), name: "Allow".into(), kind: "allow_once".into() },
                PermissionOption { option_id: "r".into(), name: "Reject".into(), kind: "reject_once".into() },
            ],
        };
        assert_eq!(extract_mu_mcp_tool_name(&mk(Some("mcp_mu_read"), "Run mcp_mu_read")), Some("read"));
        assert_eq!(extract_mu_mcp_tool_name(&mk(Some("run_command"), "Run mcp_mu_read")), None);
        assert_eq!(extract_mu_mcp_tool_name(&mk(None, "Run mcp_mu_read")), Some("read"));
        assert_eq!(extract_mu_mcp_tool_name(&mk(None, "mcp_mu_read")), Some("read"));
        assert_eq!(extract_mu_mcp_tool_name(&mk(None, "mcp_mu_bash")), Some("bash"));
        assert_eq!(extract_mu_mcp_tool_name(&mk(None, "mu/bash")), Some("bash"));
        assert_eq!(extract_mu_mcp_tool_name(&mk(None, "mu/grep")), Some("grep"));
        assert_eq!(extract_mu_mcp_tool_name(&mk(None, "mu:read")), Some("read"));
        assert_eq!(extract_mu_mcp_tool_name(&mk(None, "mcp(mu/bash)")), Some("bash"));
        assert_eq!(extract_mu_mcp_tool_name(&mk(None, "mcp \"mu/grep\"")), Some("grep"));
        assert_eq!(extract_mu_mcp_tool_name(&mk(None, "run_command")), None);
        assert_eq!(extract_mu_mcp_tool_name(&mk(None, "run_command: cat mu/bash")), None);
        assert_eq!(extract_mu_mcp_tool_name(&mk(None, "other/bash")), None);
        assert_eq!(extract_mu_mcp_tool_name(&mk(None, "write_file")), None);
    }

    #[test]
    fn a_handoff_keeps_the_newest_messages_and_a_huge_old_one_does_not_empty_it() {
        let (mut a, _rx) = agent_with(vec![], Configs::default());
        let huge = "plan ".repeat(20_000);
        a.messages.push(Message::user(&huge), None, false);
        for n in 0..60 {
            a.messages.push(Message::user(&format!("question {n}")), None, false);
            let text = format!("answer {n} {}", "x".repeat(900));
            a.messages.push(crate::testing::assistant(vec![Block::text(text)], StopReason::Stop), None, false);
        }
        a.messages.push(Message::user("continue"), None, false);

        let handoff = a.build_antigravity_handoff().expect("a handoff");
        assert!(handoff.len() <= HANDOFF_MAX_CHARS + 200, "bounded: {}", handoff.len());
        assert!(handoff.contains("answer 59"), "the newest reply is there");
        assert!(handoff.contains("earlier messages omitted"), "the cut is marked");
        assert!(!handoff.contains("plan plan"), "the huge first message is out, not the whole handoff");
        assert!(!handoff.contains("answer 0 "), "the oldest replies were dropped, not the newest");
        let (old, new) = (handoff.find("question 40"), handoff.find("question 59"));
        assert!(old.is_some() && new.is_some() && old < new, "kept messages stay in order");
    }

    #[test]
    fn a_long_message_in_a_handoff_is_cut_and_a_short_one_is_not() {
        assert_eq!(clip("abc", 3), "abc");
        assert_eq!(clip("abcd", 3), "abc…[cut]");
        assert_eq!(clip("ééé", 2), "éé…[cut]");
    }

    #[test]
    fn failover_compatibility_rejects_antigravity_models() {
        let model = ModelSpec::antigravity("gemini-4-neon-low");
        assert!(turn::failover_compatibility(&model, &[], 0).is_err());
    }

    #[test]
    fn antigravity_turn_enforces_option_b_streams_and_checkpoints() {
        run(async {
            let dir = tmp_dir();
            let log_file = dir.join("fake-agy.log");
            let fake_bin = dir.join("fake-agy");
            let script = format!(
                r#"#!/bin/sh
LOG="{log}"
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$LOG"
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"protocolVersion":1,"agentInfo":{{"name":"Antigravity ACP Server","version":"1.5.20"}},"agentCapabilities":{{"_meta":{{"antigravity":{{"tier":true,"systemPrompt":{{"append":true}}}}}},"sessionCapabilities":{{"resume":{{}},"close":{{}}}}}}}}}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"sessionId":"ag-sess-1","models":{{"currentModelId":"gemini-4-neon-low","availableModels":[{{"modelId":"gemini-4-neon-low","name":"Gemini 4 Neon"}}]}},"configOptions":[{{"id":"thought_level","name":"Thought Level","currentValue":"low","options":[{{"value":"low","name":"Low"}},{{"value":"high","name":"High"}}]}}]}}}}\n' "$id"
      ;;
    *'"method":"session/set_config_option"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"configOptions":[]}}}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*)
      printf '{{"jsonrpc":"2.0","id":7001,"method":"session/request_permission","params":{{"sessionId":"ag-sess-1","toolCall":{{"toolCallId":"tc-builtin","title":"run_command","kind":"execute"}},"options":[{{"optionId":"allow","name":"Allow","kind":"allow_once"}},{{"optionId":"reject","name":"Reject","kind":"reject_once"}}]}}}}\n'
      IFS= read -r reply1
      printf '%s\n' "$reply1" >> "$LOG"
      printf '{{"jsonrpc":"2.0","id":7002,"method":"session/request_permission","params":{{"sessionId":"ag-sess-1","toolCall":{{"toolCallId":"tc-mu","title":"mcp_mu_read","kind":"other"}},"options":[{{"optionId":"allow","name":"Allow","kind":"allow_once"}},{{"optionId":"reject","name":"Reject","kind":"reject_once"}}]}}}}\n'
      IFS= read -r reply2
      printf '%s\n' "$reply2" >> "$LOG"
      printf '{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"ag-sess-1","update":{{"sessionUpdate":"agent_thought_chunk","content":{{"type":"text","text":"pondering"}}}}}}}}\n'
      printf '{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"ag-sess-1","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"AG_REPLY_OK"}}}}}}}}\n'
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"stopReason":"end_turn","usage":{{"inputTokens":12,"outputTokens":4,"cachedReadTokens":3,"cachedWriteTokens":0,"thoughtTokens":2,"totalTokens":21}}}}}}\n' "$id"
      ;;
    *'"method":"session/close"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{}}}}\n' "$id"
      ;;
  esac
done
"#,
                log = log_file.display()
            );
            std::fs::write(&fake_bin, script).expect("write fake");
            let mut perms = std::fs::metadata(&fake_bin).expect("meta").permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&fake_bin, perms).expect("chmod");

            let mut cfg = Configs::default();
            cfg.mu.antigravity.enabled = true;
            cfg.mu.antigravity.command = Some(fake_bin.display().to_string());

            let (mut a, mut rx) = agent_with(vec![], cfg);
            a.cwd = dir.clone();
            a.tools = Tools::new(dir.clone(), a.ports.plugins.clone());
            a.model.model = ModelSpec::antigravity("gemini-4-neon-low");

            a.turn(Some("hello antigravity".into())).await;
            let evs = drain(&mut rx);
            assert!(evs.iter().any(|e| matches!(e, AgentEvent::Thinking(t) if t == "pondering")));
            assert!(evs.iter().any(|e| matches!(e, AgentEvent::Text(t) if t == "AG_REPLY_OK")));
            assert_eq!(a.antigravity_checkpoint.as_ref().map(|c| c.session_id.as_str()), Some("ag-sess-1"));

            let log = std::fs::read_to_string(&log_file).expect("read log");
            assert!(log.contains("\"systemPrompt\""), "must pass _meta.antigravity.systemPrompt.append");
            assert!(log.contains("\"http://127.0.0.1:"), "must attach loopback HTTP MCP server");
            assert!(log.contains("Bearer "), "must attach per-process bearer token");
            assert!(log.contains("\"id\":7001") && log.contains("\"optionId\":\"reject\""), "builtin must be rejected");
            assert!(log.contains("\"id\":7002") && log.contains("\"optionId\":\"allow\""), "mcp_mu_* must be allowed");

            a.shutdown_antigravity().await;
            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn a_turn_after_leaving_antigravity_with_its_tool_results_in_the_history_answers() {
        run(async {
            let dir = tmp_dir();
            let fake_bin = dir.join("fake-agy");
            std::fs::write(dir.join("a.txt"), "a file\n").expect("a file to read");
            // An `agy` that reads a file through mu's MCP server, as the real one does, then answers.
            let script = r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1,"agentInfo":{"name":"x","version":"1"},"agentCapabilities":{"sessionCapabilities":{"close":{}}}}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      URL=$(printf '%s' "$line" | sed -n 's/.*"url":"\([^"]*\)".*/\1/p')
      TOK=$(printf '%s' "$line" | sed -n 's/.*"value":"Bearer \([^"]*\)".*/\1/p')
      printf '{"jsonrpc":"2.0","id":%s,"result":{"sessionId":"ag-sess-1","models":{"currentModelId":"gemini-4-neon-low","availableModels":[{"modelId":"gemini-4-neon-low","name":"G"}]},"configOptions":[]}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*)
      printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"ag-sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"reading"}}}}\n'
      curl -s -X POST "$URL" -H "Authorization: Bearer $TOK" -H 'content-type: application/json' \
        -d '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"read","arguments":{"path":"a.txt"}}}' > /dev/null
      printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"ag-sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"503 no capacity"}}}}\n'
      printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn"}}\n' "$id"
      ;;
  esac
done
"#;
            std::fs::write(&fake_bin, script).expect("write fake");
            let mut perms = std::fs::metadata(&fake_bin).expect("meta").permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&fake_bin, perms).expect("chmod");

            let mut cfg = Configs::default();
            cfg.mu.antigravity.enabled = true;
            cfg.mu.antigravity.command = Some(fake_bin.display().to_string());

            let reply = crate::testing::assistant(vec![Block::text("from anthropic")], StopReason::Stop);
            let (mut a, mut rx) = agent_with(vec![Ok(reply)], cfg);
            a.cwd = dir.clone();
            a.tools = Tools::new(dir.clone(), a.ports.plugins.clone());
            a.model.model = ModelSpec::antigravity("gemini-4-neon-low");

            a.turn(Some("look around".into())).await;
            drain(&mut rx);
            assert!(
                a.messages.iter().any(|m| matches!(m, Message::ToolResult { .. })),
                "the tool ran through mu, so the test means something"
            );
            let path = a.session.as_ref().expect("a session").path.clone();

            a.drop_antigravity();
            a.model.model = ModelSpec::gateway("anthropic/m", 200_000, 8192);
            a.turn(Some("continue".into())).await;
            let evs = drain(&mut rx);

            assert!(evs.iter().any(|e| matches!(e, AgentEvent::Text(t) if t == "from anthropic")), "no reply");
            assert!(matches!(evs.last(), Some(AgentEvent::TurnEnd { aborted: false })), "the turn did not end");
            assert!(a.session.as_ref().is_some_and(|s| s.path == path), "the session is still held");
            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn prompt_usage_avoids_double_counting_thoughts_and_cached_reads() {
        // Real `agy acp` wire payload: outputTokens (25) already includes thoughtTokens (23).
        let u = prompt_usage_to_mu(&mu_antigravity::PromptUsage {
            input_tokens: 11_142,
            output_tokens: 25,
            cached_read_tokens: 0,
            cached_write_tokens: 0,
            thought_tokens: 23,
            total_tokens: 11_167,
        });
        assert_eq!((u.input, u.output, u.cache_read), (11_142, 25, 0));

        // Separate thoughtTokens when total_tokens confirms it is additive.
        let u2 = prompt_usage_to_mu(&mu_antigravity::PromptUsage {
            input_tokens: 12,
            output_tokens: 4,
            cached_read_tokens: 3,
            cached_write_tokens: 0,
            thought_tokens: 2,
            total_tokens: 21,
        });
        assert_eq!((u2.input, u2.output, u2.cache_read), (12, 6, 3));

        // Input includes cachedReadTokens when input + output == total.
        let u3 = prompt_usage_to_mu(&mu_antigravity::PromptUsage {
            input_tokens: 10_000,
            output_tokens: 500,
            cached_read_tokens: 8_000,
            cached_write_tokens: 0,
            thought_tokens: 100,
            total_tokens: 10_500,
        });
        assert_eq!((u3.input, u3.output, u3.cache_read), (2_000, 500, 8_000));
    }

    #[test]
    fn antigravity_reports_real_context_size_and_api_cost() {
        run(async {
            let dir = tmp_dir();
            let fake_bin = dir.join("fake-agy");
            let script = r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1,"agentInfo":{"name":"Antigravity ACP Server","version":"1.5.25"},"agentCapabilities":{"sessionCapabilities":{"close":{}}}}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"sessionId":"ag-ctx-1","configOptions":[{"id":"model","name":"Model","category":"model","currentValue":"gemini-4-neon","options":[{"value":"gemini-4-neon","name":"Gemini 4 Neon"}]}]}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*)
      printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"ag-ctx-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"OK"}}}}\n'
      printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"ag-ctx-1","update":{"sessionUpdate":"usage_update","used":120000,"size":1048576}}}\n'
      printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn","usage":{"inputTokens":100000,"outputTokens":20000,"cachedReadTokens":0,"cachedWriteTokens":0,"thoughtTokens":5000,"totalTokens":120000}}}\n' "$id"
      ;;
    *'"method":"session/close"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id"
      ;;
  esac
done
"#;
            std::fs::write(&fake_bin, script).expect("write fake");
            let mut perms = std::fs::metadata(&fake_bin).expect("meta").permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&fake_bin, perms).expect("chmod");

            let mut cfg = Configs::default();
            cfg.mu.antigravity.enabled = true;
            cfg.mu.antigravity.command = Some(fake_bin.display().to_string());

            let (mut a, mut rx) = agent_with(vec![], cfg);
            a.cwd = dir.clone();
            a.tools = Tools::new(dir.clone(), a.ports.plugins.clone());
            a.set_model("antigravity/gemini-4-neon");
            assert_eq!(a.snapshot().context_window, 1_048_576, "catalog context window before first turn");

            a.turn(Some("hello".into())).await;
            let _ = drain(&mut rx);

            let snap = a.snapshot();
            assert_eq!(snap.context_window, 1_048_576);
            assert_eq!(snap.context_tokens, Some(120_000));
            // 100k input * $3/M ($0.30) + 20k output * $15/M ($0.30) = $0.60
            assert!((snap.cost - 0.60).abs() < 1e-6, "expected $0.60, got {}", snap.cost);

            a.shutdown_antigravity().await;
            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn antigravity_delivers_queued_steer_messages_without_dropping_them() {
        run(async {
            let dir = tmp_dir();
            let log_file = dir.join("steer.log");
            let fake_bin = dir.join("fake-agy");
            let script = format!(
                r#"#!/bin/sh
LOG="{log}"
N=0
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$LOG"
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"protocolVersion":1,"agentInfo":{{"name":"x","version":"1"}},"agentCapabilities":{{"sessionCapabilities":{{"close":{{}}}}}}}}}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"sessionId":"ag-steer-1","models":{{"currentModelId":"gemini-4-neon"}},"configOptions":[]}}}}\n' "$id"
      ;;
    *'"method":"session/set_config_option"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"configOptions":[]}}}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*)
      N=$((N + 1))
      printf '{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"ag-steer-1","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"REPLY_%s"}}}}}}}}\n' "$N"
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"stopReason":"end_turn"}}}}\n' "$id"
      ;;
    *'"method":"session/close"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{}}}}\n' "$id"
      ;;
  esac
done
"#,
                log = log_file.display()
            );
            std::fs::write(&fake_bin, script).expect("write fake");
            let mut perms = std::fs::metadata(&fake_bin).expect("meta").permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&fake_bin, perms).expect("chmod");

            let mut cfg = Configs::default();
            cfg.mu.antigravity.enabled = true;
            cfg.mu.antigravity.command = Some(fake_bin.display().to_string());

            let (mut a, mut rx) = agent_with(vec![], cfg);
            a.cwd = dir.clone();
            a.tools = Tools::new(dir.clone(), a.ports.plugins.clone());
            a.set_model("antigravity/gemini-4-neon");

            // Queue two steer messages as if the user hit Enter while the turn was running.
            a.ports.inbox.borrow_mut().steer.push_back("steer one".into());
            a.ports.inbox.borrow_mut().steer.push_back("steer two".into());

            a.turn(Some("initial prompt".into())).await;
            inbox::report_dropped(&a.ports.inbox, &a.ports.events);
            let evs = drain(&mut rx);

            assert!(a.ports.inbox.borrow().steer.is_empty(), "steer queue must be drained");
            assert!(
                !evs.iter().any(|e| matches!(e, AgentEvent::QueuedDropped(_))),
                "queued steer messages must not be dropped back to the composer"
            );
            assert!(evs.iter().any(|e| matches!(e, AgentEvent::Text(t) if t == "REPLY_1")));
            assert!(evs.iter().any(|e| matches!(e, AgentEvent::Text(t) if t == "REPLY_2")));

            let log = std::fs::read_to_string(&log_file).expect("read log");
            assert!(log.contains("steer one") && log.contains("steer two"), "both steers must be sent: {log}");

            a.shutdown_antigravity().await;
            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn antigravity_urgent_interrupt_cancels_in_flight_prompt_and_sends_steer() {
        run(async {
            let dir = tmp_dir();
            let log_file = dir.join("urgent.log");
            let fake_bin = dir.join("fake-agy");
            let script = format!(
                r#"#!/bin/sh
LOG="{log}"
N=0
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$LOG"
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"protocolVersion":1,"agentInfo":{{"name":"x","version":"1"}},"agentCapabilities":{{"sessionCapabilities":{{"close":{{}}}}}}}}}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"sessionId":"ag-urg-1","models":{{"currentModelId":"gemini-4-neon"}},"configOptions":[]}}}}\n' "$id"
      ;;
    *'"method":"session/set_config_option"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"configOptions":[]}}}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*)
      N=$((N + 1))
      if [ "$N" -eq 1 ]; then
        printf '{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"ag-urg-1","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"PARTIAL"}}}}}}}}\n'
        while IFS= read -r next; do
          printf '%s\n' "$next" >> "$LOG"
          case "$next" in
            *'"method":"session/cancel"'*)
              printf '{{"jsonrpc":"2.0","id":%s,"result":{{"stopReason":"cancelled"}}}}\n' "$id"
              break
              ;;
          esac
        done
      else
        printf '{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"ag-urg-1","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"URGENT_OK"}}}}}}}}\n'
        printf '{{"jsonrpc":"2.0","id":%s,"result":{{"stopReason":"end_turn"}}}}\n' "$id"
      fi
      ;;
    *'"method":"session/close"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{}}}}\n' "$id"
      ;;
  esac
done
"#,
                log = log_file.display()
            );
            std::fs::write(&fake_bin, script).expect("write fake");
            let mut perms = std::fs::metadata(&fake_bin).expect("meta").permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&fake_bin, perms).expect("chmod");

            let mut cfg = Configs::default();
            cfg.mu.antigravity.enabled = true;
            cfg.mu.antigravity.command = Some(fake_bin.display().to_string());

            let (mut a, mut rx) = agent_with(vec![], cfg);
            a.cwd = dir.clone();
            a.tools = Tools::new(dir.clone(), a.ports.plugins.clone());
            a.set_model("antigravity/gemini-4-neon");

            let inbox = a.ports.inbox.clone();
            let observer = tokio::task::spawn_local(async move {
                let mut seen = Vec::new();
                let mut triggered = false;
                while let Some(ev) = rx.recv().await {
                    let is_partial = matches!(&ev, AgentEvent::Text(t) if t == "PARTIAL");
                    let is_end = matches!(&ev, AgentEvent::TurnEnd { .. });
                    seen.push(ev);
                    if is_partial && !triggered {
                        triggered = true;
                        let mut ib = inbox.borrow_mut();
                        ib.steer.push_back("stop and do this instead".into());
                        ib.urgent = true;
                        ib.tool_cancel.cancel();
                    }
                    if is_end {
                        break;
                    }
                }
                (seen, rx)
            });

            a.turn(Some("long task".into())).await;
            inbox::report_dropped(&a.ports.inbox, &a.ports.events);
            let (mut evs, mut rx) = observer.await.expect("observer");
            evs.extend(drain(&mut rx));

            assert!(evs.iter().any(|e| matches!(e, AgentEvent::Text(t) if t == "URGENT_OK")));
            assert!(matches!(
                evs.iter().rfind(|e| matches!(e, AgentEvent::TurnEnd { .. })),
                Some(AgentEvent::TurnEnd { aborted: false })
            ));
            assert!(!evs.iter().any(|e| matches!(e, AgentEvent::QueuedDropped(_))));

            let log = std::fs::read_to_string(&log_file).expect("read log");
            assert!(log.contains("\"method\":\"session/cancel\""));
            assert!(log.contains("stop and do this instead"));

            a.shutdown_antigravity().await;
            let _ = std::fs::remove_dir_all(&dir);
        });
    }
}
