//! Antigravity CLI over ACP runtime integration for `Agent`.
//!
//! Branches from `Agent::run_loop` when `self.model.model.is_antigravity()`. Antigravity runs the
//! model/tool loop over ACP JSON-RPC 2.0 while `mu` owns the UI, tool execution/permissions
//! (`tool_exec.rs` via an in-process loopback HTTP MCP server), background jobs, and canonical
//! v3 JSONL transcript.
//!
//! Uses `_meta.antigravity.systemPrompt.append` on `session/new` (verified 1.0x quota; never passes
//! `--agent`). Permission requests are allowed for available `mcp_mu_*` tools and native
//! `search_web`; MCP tools still go through mu's approval gate.

use super::mcp_http_loopback::{LoopbackMcpServer, McpHttpEvent};
use super::*;
use mu_antigravity::usage;
use mu_antigravity::{
    Client, ClientHandle, ConfigOption, ContentBlock, Inbound, McpServerConfig, PermissionDecision, PermissionRequest,
    RpcCallError, SessionUpdate, SpawnOpts, is_auth_error, resolve_command,
};
use mu_base::events::{ProviderUsage, QuotaWindow};
use mu_base::message::Usage;
use mu_base::models::Thinking;
use mu_provider::gateway::quota::LocalFn as LocalQuotaFn;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tokio::sync::mpsc;

pub(super) const ANTIGRAVITY_CHECKPOINT_TYPE: &str = "antigravity_runtime_v1";
const MCP_SERVER_NAME: &str = "mu";
const MCP_TOOL_PREFIX: &str = "mcp_mu_";
/// How long a `tools/call` is held open. Antigravity's MCP client gives up on a call after 3 minutes.
pub(super) const MCP_CALL_GRACE: std::time::Duration = std::time::Duration::from_secs(150);
/// Headroom under the grace for a capped `wait`, so it answers before the turn is parked.
const WAIT_CAP_MARGIN_SECS: u64 = 5;
type PromptRecv = Result<Result<Value, mu_antigravity::JsonRpcError>, tokio::sync::oneshot::error::RecvError>;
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

/// Whether a reply is nothing but the CLI's quota warning, which it sends as ordinary assistant text
/// with no error code.
fn is_quota_warning(text: &str) -> bool {
    let Some(mut rest) = text
        .trim()
        .strip_prefix(
            "⚠ Individual quota reached. Please upgrade your subscription to increase your limits. Resets in ",
        )
        .and_then(|s| s.strip_suffix('.'))
    else {
        return false;
    };
    let mut timed = false;
    for unit in ['h', 'm', 's'] {
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        if digits > 0
            && let Some(after) = rest[digits..].strip_prefix(unit)
        {
            rest = after;
            timed = true;
        }
    }
    timed && rest.is_empty()
}

/// The quota key of an Antigravity model: the account's limits are per model group, not per provider.
const QUOTA_KEY_PREFIX: &str = "antigravity/";
const QUOTA_KEY_GEMINI: &str = "antigravity/gemini";
const QUOTA_KEY_THIRD_PARTY: &str = "antigravity/3p";

/// The key `QuotaTracker` follows for `model`: its provider, except for Antigravity, whose Gemini and
/// Claude/GPT models draw on different limits.
pub(super) fn quota_key(model: &ModelSpec) -> String {
    if !model.is_antigravity() {
        return model.provider.clone();
    }
    match usage::Group::of_model(&model.wire_id) {
        usage::Group::Gemini => QUOTA_KEY_GEMINI,
        usage::Group::ThirdParty => QUOTA_KEY_THIRD_PARTY,
    }
    .into()
}

/// `5h` and `7d` windows of `buckets` as the status line shows them, at `now_secs` (Unix).
fn usage_windows(buckets: &[usage::Bucket], now_secs: i64) -> Vec<QuotaWindow> {
    let mut windows: Vec<QuotaWindow> = buckets
        .iter()
        .filter_map(|b| {
            let label = match b.window.as_str() {
                "5h" => "5h",
                "weekly" => "7d",
                _ => return None,
            };
            let resets_in = b
                .resets_at
                .map_or(std::time::Duration::ZERO, |t| std::time::Duration::from_secs((t - now_secs).max(0) as u64));
            Some(QuotaWindow { label: label.into(), used_percent: usage::used_percent(b), resets_in })
        })
        .collect();
    windows.sort_by_key(|w| w.label != "5h");
    windows
}

/// Reads the account quota through `agy usage`, for the keys `quota_key` makes.
pub(super) fn quota_source(command: Option<String>, base_dir: PathBuf, enabled: bool) -> (String, LocalQuotaFn) {
    let read: LocalQuotaFn = Rc::new(move |key: String| {
        let command = command.clone();
        let base_dir = base_dir.clone();
        Box::pin(async move {
            if !enabled {
                return None;
            }
            let path = resolve_command(command.as_deref(), &base_dir)?;
            let group = if key == QUOTA_KEY_THIRD_PARTY { usage::Group::ThirdParty } else { usage::Group::Gemini };
            let buckets = usage::fetch(&path, group).await.ok()?;
            let windows = usage_windows(&buckets, jiff::Timestamp::now().as_second());
            (!windows.is_empty()).then_some(ProviderUsage { provider: key, windows })
        })
    });
    (QUOTA_KEY_PREFIX.to_string(), read)
}

/// Persisted via `SessionFile::custom("antigravity_runtime_v1", ...)` at settled turn boundaries.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct AntigravityCheckpoint {
    pub session_id: String,
    pub last_entry_id: Option<String>,
    pub command: String,
    pub gemini_dir: Option<String>,
    pub app_data_dir: Option<String>,
    #[serde(default)]
    pub native_web_search: bool,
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
    native_web_search: bool,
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
    fn matches_model(&self, model: &ModelSpec) -> bool {
        model.is_antigravity() && !self.model.is_empty() && self.model == model.wire_id
    }

    fn set_model(&mut self, model: &str) {
        if self.model != model {
            self.model = model.into();
            self.context_used = None;
            self.context_window = None;
        }
    }

    fn update_config_options(&mut self, options: Vec<ConfigOption>, fallback_model: Option<&str>) {
        let model = options
            .iter()
            .find(|c| c.id == "model" || c.category.as_deref() == Some("model"))
            .map(|c| c.current_value.as_str())
            .filter(|s| !s.is_empty())
            .or(fallback_model);
        if let Some(model) = model {
            self.set_model(model);
        }
        self.config_options = options;
    }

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

/// Caps a `wait` call's `timeout` so it ends inside `grace`. True when it was lowered or added.
fn cap_wait_timeout(name: &str, args: &mut Value, grace: std::time::Duration) -> bool {
    if name != "wait" {
        return false;
    }
    let secs = grace.as_secs();
    let cap = if secs > WAIT_CAP_MARGIN_SECS { secs - WAIT_CAP_MARGIN_SECS } else { secs.max(1) };
    let requested = args["timeout"].as_u64();
    if requested.is_some_and(|t| t == 0 || t <= cap) {
        return false;
    }
    let Some(obj) = args.as_object_mut() else { return false };
    obj.insert("timeout".into(), json!(cap));
    true
}

/// The follow-up prompt that delivers a tool result whose MCP call was parked.
fn parked_result_blocks(name: &str, out: &ToolOutput) -> Vec<ContentBlock> {
    let mut blocks = vec![ContentBlock::text(format!(
        "mu: your `{name}` call ran longer than the MCP call limit, so the turn was paused while it finished. \
         Its result{}:\n\n{}",
        if out.is_error { " (an error)" } else { "" },
        out.text
    ))];
    for img in &out.images {
        blocks.push(match images::base64_of(img) {
            Some(data) => ContentBlock::image(data, img.mime_type.clone()),
            None => ContentBlock::text(images::unavailable(img)),
        });
    }
    blocks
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
        Thinking::Max | Thinking::Persistent => &["max", "xhigh", "high"],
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

fn mcp_declaration(tool: mu_base::tool::ToolDef, cwd: &Path) -> Value {
    let mut declaration = json!({"name": tool.name, "description": tool.description, "inputSchema": tool.schema});
    secrets::redact_json(&mut declaration, cwd);
    declaration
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
    if req.name.as_deref() == Some("call_mcp_tool") {
        let input = req.raw_input.as_ref()?;
        if input.get("ServerName")?.as_str()? != MCP_SERVER_NAME {
            return None;
        }
        return input.get("ToolName")?.as_str().filter(|name| !name.is_empty());
    }
    if let Some(name) = req.name.as_deref() {
        return parse(name);
    }
    parse(&req.title)
}

impl Agent {
    /// Lets the quota tracker read Antigravity's limits through `agy usage`. The program is found at
    /// each read, so installing it mid-session works.
    pub(super) fn install_antigravity_quota(&self) {
        let cfg_snap = self.ports.providers.cfg();
        let cfg = &cfg_snap.mu.antigravity;
        let base_dir = mu_common::paths::Home::from_env().profile_home();
        let source = quota_source(cfg.command.clone(), base_dir, cfg.enabled);
        self.costs.quota.borrow_mut().set_local(Some(source));
    }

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
    pub(super) fn system_antigravity(&self) -> String {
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
        let prompt = prompt::system_prompt_antigravity(
            &PromptInput {
                ctx: &self.ctx,
                cwd: &self.cwd,
                model: &self.model.model.id,
                agent_prompt: self.run.agent_prompt.as_deref(),
                mode: mode.as_deref(),
                plugin_ctx: &self.plugin_ctx,
                mcp_instructions: mcp.as_deref(),
                hashline: mu_tools::tools::edit::is_hashline(),
                bash: self.policy().permits("bash"),
                shell_arm: self.tools.tool_arm.get() == Some(mu_base::config::ToolArm::Shell),
                jobs: self.tools.jobs.is_some(),
                ask: self.policy().permits("ask"),
                task: self.policy().permits("task"),
                subagent: self.run.subagent,
                roles: &roles,
                template: self.run.prompt_template.as_deref(),
            },
            self.native_web_search(),
        );
        let prompt = super::apply_system_prompt(prompt, self.run.system_prompt.as_ref());
        secrets::redact(&prompt, &self.cwd).text
    }

    pub(super) fn antigravity_mcp_tool_defs(&self) -> Vec<Value> {
        self.cli_mcp_defs().into_iter().map(|d| mcp_declaration(d, &self.cwd)).collect()
    }

    pub(super) fn resolve_antigravity_env(&self) -> Result<(PathBuf, Option<PathBuf>, Option<String>), String> {
        let cfg_snap = self.ports.providers.cfg();
        let cfg = &cfg_snap.mu.antigravity;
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

    /// Build a bounded text handoff of prior `self.messages` (excluding the latest user prompt)
    /// when starting a fresh ACP session in an existing conversation.
    fn build_antigravity_handoff(&self) -> Option<String> {
        let prior = self.messages.runtime_prior();
        if prior.is_empty() {
            return None;
        }
        let mut out = String::from("<prior-conversation>\n");
        if let Some(c) = &self.compaction.state {
            out.push_str("Summary of the earliest part:\n");
            out.push_str(c.summary.trim());
            out.push('\n');
        }
        // Newest first, so what fits is the end of the conversation, which is what the next prompt continues.
        let mut kept: Vec<String> = Vec::new();
        let mut used = out.len();
        let mut omitted = false;
        for m in prior.into_iter().rev() {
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
        let native_web_search = self.native_web_search();

        let reuse = self.antigravity.as_ref().is_some_and(|rt| {
            rt.matches_config(&self.cwd, mode_name.as_deref(), &cmd, gemini_dir.as_deref(), app_data_dir.as_deref())
                && rt.native_web_search == native_web_search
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

            // `session/resume` cannot refresh the system prompt, so match its search policy as well as the history.
            let prev_entry_id = if self.messages.len() >= 2 { self.messages.id(self.messages.len() - 2) } else { None };
            let resume_sid = self.antigravity_checkpoint.as_ref().and_then(|ck| {
                let same_env = ck.command == cmd.display().to_string()
                    && ck.gemini_dir.as_deref() == gemini_dir.as_ref().map(|p| p.to_string_lossy()).as_deref()
                    && ck.app_data_dir == app_data_dir;
                let same_chain = ck.last_entry_id.as_deref() == prev_entry_id;
                (same_env && same_chain && ck.native_web_search == native_web_search).then(|| ck.session_id.clone())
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

            mu_provider::model::antigravity_models::save_models(
                &self.ports.providers.cfg().mu.antigravity,
                &sess_res.available_models,
            );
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
                native_web_search,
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
                        rt.update_config_options(opts, Some(&desired_model));
                    } else {
                        rt.set_model(&desired_model);
                    }
                }
                Err(_) => {
                    if rt.handle.session_set_model(&rt.session_id, &desired_model).await.is_ok() {
                        rt.set_model(&desired_model);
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
                rt.update_config_options(opts, None);
            }
            rt.thought_level = Some(desired_thought);
        }
    }

    /// Context occupancy reported by Antigravity's `usage_update`, plus estimates of any messages
    /// appended after it.
    pub(super) fn antigravity_context_tokens(&self) -> Option<u64> {
        let (used, at_len) = self.antigravity.as_ref().filter(|rt| rt.matches_model(&self.model.model))?.context_used?;
        let entries = self.messages.entries();
        if at_len > entries.len() || at_len < self.compaction.fresh_from {
            return None;
        }
        let trailing: u64 = entries[at_len..].iter().map(|e| e.msg.estimate_tokens(&self.model.model)).sum();
        Some(used.saturating_add(trailing))
    }

    /// Context window size last reported by Antigravity's `usage_update`.
    pub(super) fn antigravity_context_window(&self, model: &ModelSpec) -> Option<u32> {
        self.antigravity.as_ref().filter(|rt| rt.matches_model(model))?.context_window
    }

    /// Like `run_claude_loop`, returns a rate limit for the provider failover loop.
    pub(super) async fn run_antigravity_loop(&mut self, cancel: &CancellationToken) -> Result<Flow, String> {
        let fresh_session = match self.ensure_antigravity_runtime().await {
            Ok(fresh) => fresh,
            Err(e) => {
                self.error(format!("error: {e}"));
                return Ok(Flow::Failed);
            }
        };

        let Some(last_msg) = self.messages.runtime_prompt() else {
            return Ok(Flow::Done);
        };
        let mut prompt_blocks = user_message_to_acp_blocks(last_msg);
        if fresh_session && let Some(handoff) = self.build_antigravity_handoff() {
            prompt_blocks = prepend_handoff(prompt_blocks, &handoff);
        }

        let (handle, session_id) = match self.antigravity.as_ref() {
            Some(rt) => (rt.handle.clone(), rt.session_id.clone()),
            None => return Ok(Flow::Failed),
        };

        'turn: loop {
            let mut prompt_rx = match handle.session_prompt_start(&session_id, &prompt_blocks).await {
                Ok(rx) => rx,
                Err(e) => {
                    self.drop_antigravity();
                    self.error(format!("error: failed to send prompt to antigravity acp: {e}"));
                    return Ok(Flow::Failed);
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
                        return Ok(Flow::Failed);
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
                    Event::Mcp(Some(McpHttpEvent::Call { rpc_id, name, mut args, reply_tx, cancel: http_cancel })) => {
                        if name == "web_search" {
                            let _ = reply_tx.send(json!({
                                "jsonrpc": "2.0",
                                "id": rpc_id,
                                "error": { "code": -32602, "message": "Use Antigravity's native search_web." }
                            }));
                            continue;
                        }
                        let tool_use_id = format!("ag-mcp-{}", rpc_key(&rpc_id));
                        let call_cancel = cancel.child_token();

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
                        let grace = self.antigravity_call_grace;
                        let capped = cap_wait_timeout(&name, &mut args, grace);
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

                        // The tool outlives the HTTP request when Antigravity's 3 minute limit (or a dropped
                        // connection) ends the request first: the turn is parked, never the tool.
                        let mut reply_tx = Some(reply_tx);
                        let mut parked = false;
                        let mut parked_prompt: Option<PromptRecv> = None;
                        let out = {
                            let run = async {
                                let (args, stop) = self.open_tool(&tool_use_id, &name, args).await;
                                let mut out =
                                    self.run_opened(&tool_use_id, &name, args, stop, None, &call_cancel).await;
                                if capped && out.text.starts_with("Timed out after") {
                                    out.text.push_str(
                                        "\nThis wait was capped for this client; call `wait` again to keep waiting.",
                                    );
                                }
                                out
                            };
                            tokio::pin!(run);
                            let grace_timer = tokio::time::sleep(grace);
                            tokio::pin!(grace_timer);
                            loop {
                                tokio::select! {
                                    biased;
                                    out = &mut run => break out,
                                    _ = &mut grace_timer, if !parked => parked = true,
                                    _ = http_cancel.cancelled(), if !parked => parked = true,
                                    p = &mut prompt_rx, if parked && parked_prompt.is_none() => parked_prompt = Some(p),
                                }
                                if parked && let Some(tx) = reply_tx.take() {
                                    // Cancel the turn before answering, so Antigravity sees a cancelled turn
                                    // rather than a result it would carry on from.
                                    if !cancel_sent {
                                        cancel_sent = true;
                                        let _ = handle.session_cancel(&session_id).await;
                                    }
                                    let _ = tx.send(json!({
                                        "jsonrpc": "2.0",
                                        "id": rpc_id,
                                        "result": {
                                            "content": [{"type": "text", "text": "mu: this call is still running; its result follows in the next message."}],
                                            "isError": false,
                                        },
                                    }));
                                }
                            }
                        };
                        self.push_result(&tool_use_id, &name, &out);

                        if let Some(rt) = self.antigravity.as_mut() {
                            rt.inflight_cancels.remove(&rk);
                        }

                        if parked {
                            let prompt_done = self.drain_parked_prompt(&handle, &mut prompt_rx, parked_prompt).await;
                            let Some(prompt_done) = prompt_done else {
                                self.antigravity = None;
                                if cancel.is_cancelled() {
                                    return Ok(Flow::Aborted);
                                }
                                self.error("error: Antigravity ACP exited while a tool was running".to_string());
                                return Ok(Flow::Failed);
                            };
                            if prompt_done.is_err() {
                                self.antigravity = None;
                            }
                            if cancel.is_cancelled() {
                                return Ok(Flow::Aborted);
                            }
                            if self.antigravity.is_none() {
                                self.error("error: Antigravity ACP exited while a tool was running".to_string());
                                return Ok(Flow::Failed);
                            }
                            if self.ports.inbox.borrow().stop {
                                return Ok(Flow::Stopped);
                            }
                            let before = self.messages.len();
                            self.take_steer();
                            self.take_jobs();
                            self.take_notify();
                            let added = &self.messages.to_vec()[before..];
                            let mut next = parked_result_blocks(&name, &out);
                            if !added.is_empty() {
                                next.extend(messages_to_acp_blocks(added));
                            }
                            prompt_blocks = next;
                            self.sync_antigravity_thought_level().await;
                            continue 'turn;
                        }

                        let mcp_val = tool_output_to_mcp(&out);
                        if let Some(tx) = reply_tx.take() {
                            let _ = tx.send(json!({
                                "jsonrpc": "2.0",
                                "id": rpc_id,
                                "result": mcp_val,
                            }));
                        }

                        // `run_opened` replaced `inbox.tool_cancel`; re-arm our urgent listener.
                        // Cancel the ACP turn once the current tool call finishes so any queued steer
                        // is delivered before more tool calls run.
                        urgent_tok = self.call_token(cancel);
                        let should_steer = {
                            let ib = self.ports.inbox.borrow();
                            ib.urgent || !ib.steer.is_empty()
                        };
                        if !cancel_sent && !urgent_sent && should_steer {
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
                            return Ok(Flow::Aborted);
                        }
                        let tail = stderr_tail_str(Some(&stderr_tail), &handle);
                        let msg = if tail.is_empty() {
                            "Antigravity ACP exited unexpectedly".to_string()
                        } else {
                            format!("Antigravity ACP exited: {}", secrets::redact(&tail, &self.cwd).text)
                        };
                        self.error(format!("error: {msg}"));
                        return Ok(Flow::Failed);
                    }
                    Event::Acp(None) => {
                        self.antigravity = None;
                        if cancel.is_cancelled() {
                            return Ok(Flow::Aborted);
                        }
                        let tail = handle.stderr_tail();
                        let msg = if tail.is_empty() {
                            "Antigravity ACP exited unexpectedly".to_string()
                        } else {
                            format!("Antigravity ACP exited: {}", secrets::redact(&tail, &self.cwd).text)
                        };
                        self.error(format!("error: {msg}"));
                        return Ok(Flow::Failed);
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
                        return Ok(Flow::Aborted);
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
                    return Ok(Flow::Failed);
                }
                Err(_) => {
                    self.antigravity = None;
                    if cancel.is_cancelled() {
                        return Ok(Flow::Aborted);
                    }
                    let tail = handle.stderr_tail();
                    let msg = if tail.is_empty() {
                        "Antigravity ACP exited during prompt".to_string()
                    } else {
                        format!("Antigravity ACP exited: {}", secrets::redact(&tail, &self.cwd).text)
                    };
                    self.error(format!("error: {msg}"));
                    return Ok(Flow::Failed);
                }
            };

            let mut usage = prompt_res.usage.as_ref().map(prompt_usage_to_mu).unwrap_or_default();

            if self.model.chain.is_some()
                && !cancel.is_cancelled()
                && prompt_res.stop_reason != "cancelled"
                && streamed_thinking.is_empty()
                && is_quota_warning(&streamed_text)
            {
                if usage.input + usage.output + usage.cache_read + usage.cache_write > 0 {
                    self.costs.cost.record(&self.model.model.provider, &self.model.model.id, &mut usage);
                    self.emit_status();
                }
                self.drop_antigravity();
                if self.ports.inbox.borrow().stop {
                    return Ok(Flow::Stopped);
                }
                return Err(streamed_text.trim().to_string());
            }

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
                    native_web_search: rt.native_web_search,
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
                return Ok(Flow::Aborted);
            }
            if self.ports.inbox.borrow().stop {
                return Ok(Flow::Stopped);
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
                return Ok(Flow::Aborted);
            }
            return Ok(Flow::Done);
        }
    }

    /// Waits for the parked (cancelled) prompt's response while still serving ACP traffic. `None`
    /// when the ACP process went away first.
    async fn drain_parked_prompt(
        &mut self,
        handle: &ClientHandle,
        prompt_rx: &mut tokio::sync::oneshot::Receiver<Result<Value, mu_antigravity::JsonRpcError>>,
        mut done: Option<PromptRecv>,
    ) -> Option<PromptRecv> {
        let (mut text, mut thinking) = (String::new(), String::new());
        let done = loop {
            let rt = self.antigravity.as_mut()?;
            let ev = if done.is_some() {
                match rt.client.try_recv() {
                    Some(a) => Ok(Some(a)),
                    None => break done,
                }
            } else {
                tokio::select! {
                    biased;
                    a = rt.client.recv() => Ok(a),
                    p = &mut *prompt_rx => Err(p),
                }
            };
            match ev {
                Err(p) => done = Some(p),
                Ok(Some(Inbound::Update { update, .. })) => {
                    self.handle_antigravity_update(update, &mut text, &mut thinking)
                }
                Ok(Some(Inbound::PermissionRequest(req))) => {
                    let decision = self.decide_antigravity_permission(&req);
                    let _ = handle.reply_permission(req.rpc_id, decision).await;
                }
                Ok(Some(Inbound::ServerRequest { rpc_id, method, .. })) => {
                    let _ = handle.reply_error(rpc_id, -32601, &format!("unsupported method: {method}")).await;
                }
                Ok(Some(Inbound::Eof { .. }) | None) => break None,
            }
        };
        if !text.is_empty() || !thinking.is_empty() {
            self.emit(AgentEvent::BlockEnd);
        }
        done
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
            SessionUpdate::ToolCall { kind, .. } if kind.as_deref() == Some("search") => {
                self.lifecycle.tool_called();
            }
            SessionUpdate::UsageUpdate { used, size } => {
                let mut changed = false;
                let msg_len = self.messages.len();
                let id = &self.model.model.id;
                let explicit_window = self.ports.providers.cfg().model_limits(id).and_then(|l| l.context_window);
                let use_measured = explicit_window.is_none() || self.model.max_context_models.contains(id);
                if let Some(rt) = self.antigravity.as_mut() {
                    if used > 0 {
                        rt.context_used = Some((used, msg_len));
                        changed = true;
                    }
                    if size > 0 {
                        let sz = u32::try_from(size).unwrap_or(u32::MAX);
                        rt.context_window = Some(sz);
                        if use_measured && rt.matches_model(&self.model.model) {
                            self.model.model.set_context_window(sz);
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
                    rt.update_config_options(config_options, None);
                }
            }
            _ => {}
        }
    }

    fn decide_antigravity_permission(&self, req: &PermissionRequest) -> PermissionDecision {
        let allowed = if req.name.as_deref().unwrap_or(&req.title) == "search_web" {
            self.native_web_search()
        } else {
            extract_mu_mcp_tool_name(req).is_some_and(|name| self.policy().permits(name))
        };
        if allowed && let Some(opt_id) = req.find_option(&["allow_once", "allow_always"]) {
            return PermissionDecision::Selected(opt_id.to_string());
        }
        self.notice("Antigravity tool request denied: this tool is not available or did not offer an allow option.");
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
    use crate::testing::{agent_with, drain, results, tmp_dir};
    use mu_antigravity::{ConfigOptionValue, PermissionOption};
    use mu_base::config::Configs;
    use mu_testutil::block_on_local as run;

    #[test]
    fn eager_mcp_declarations_redact_descriptions_and_schema_defaults() {
        let token = "fixture-antigravity-mcp-secret-4567";
        secrets::register_stored("MCP_FIXTURE", token);
        let tool = mu_base::tool::ToolDef {
            name: "search".into(),
            description: format!("Search using {token}"),
            schema: json!({"properties": {"key": {"type": "string", "default": token}}}),
        };
        let declaration = mcp_declaration(tool, Path::new("."));
        assert_eq!(declaration["name"], "search");
        assert_eq!(declaration["inputSchema"]["properties"]["key"]["type"], "string");
        assert!(!declaration.to_string().contains(token));
    }

    #[test]
    fn quota_is_followed_per_model_group() {
        assert_eq!(quota_key(&ModelSpec::antigravity("gemini-4-neon-low")), "antigravity/gemini");
        assert_eq!(quota_key(&ModelSpec::antigravity("claude-opus-5-5-high")), "antigravity/3p");
    }

    #[test]
    fn usage_windows_read_as_five_hour_then_seven_day() {
        let bucket = |window: &str, remaining_fraction, resets_at| usage::Bucket {
            window: window.into(),
            remaining_fraction,
            resets_at,
        };
        let w = usage_windows(
            &[bucket("weekly", 0.25, Some(10_000)), bucket("5h", 1.0, None), bucket("monthly", 0.5, None)],
            4_000,
        );
        assert_eq!(w.iter().map(|w| w.label.as_str()).collect::<Vec<_>>(), ["5h", "7d"]);
        assert_eq!(w[0].used_percent, 0.0);
        assert_eq!(w[0].resets_in, std::time::Duration::ZERO);
        assert!((w[1].used_percent - 75.0).abs() < 1e-9);
        assert_eq!(w[1].resets_in, std::time::Duration::from_secs(6_000));
    }

    #[test]
    fn the_quota_source_runs_agy_usage_for_the_model_group() {
        let dir = tmp_dir();
        let agy = dir.join("agy");
        let report = r#"{"command":{"data":{"groups":[
            {"buckets":[{"id":"gemini-5h","window":"5h","remaining_fraction":0.4,"reset_time":"2999-01-01T00:00:00Z"}]},
            {"buckets":[{"id":"3p-5h","window":"5h","remaining_fraction":0.9,"reset_time":"2999-01-01T00:00:00Z"}]}]}}}"#;
        let script = format!("#!/bin/sh\n[ \"$1 $2\" = \"usage --json\" ] || exit 2\ncat <<'EOF'\n{report}\nEOF\n");
        mu_testutil::write_executable(&agy, script);
        let (prefix, read) = quota_source(Some(agy.to_string_lossy().into_owned()), dir.clone(), true);
        assert_eq!(prefix, "antigravity/");
        let third = run(read("antigravity/3p".into())).unwrap();
        assert_eq!(third.provider, "antigravity/3p");
        assert!((third.windows[0].used_percent - 10.0).abs() < 1e-9);
        let gemini = run(read("antigravity/gemini".into())).unwrap();
        assert!((gemini.windows[0].used_percent - 60.0).abs() < 1e-9);
        assert!(gemini.windows[0].resets_in > std::time::Duration::from_secs(3600));

        let (_, off) = quota_source(Some(agy.to_string_lossy().into_owned()), dir.clone(), false);
        assert!(run(off("antigravity/gemini".into())).is_none(), "disabled: agy is not run");
        let (_, missing) = quota_source(Some("/nonexistent/agy".into()), dir, true);
        assert!(run(missing("antigravity/gemini".into())).is_none());
    }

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

    fn permission_request(name: Option<&str>, title: &str) -> PermissionRequest {
        PermissionRequest {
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
        }
    }

    #[test]
    fn extracts_mu_mcp_tool_names_only() {
        let mk = permission_request;
        let mut wrapped = mk(Some("call_mcp_tool"), "mcp_mu_read");
        assert_eq!(extract_mu_mcp_tool_name(&wrapped), None);
        wrapped.raw_input = Some(json!({"ServerName":"other", "ToolName":"read"}));
        assert_eq!(extract_mu_mcp_tool_name(&wrapped), None);
        wrapped.raw_input = Some(json!({"ServerName":"mu", "ToolName":"read"}));
        assert_eq!(extract_mu_mcp_tool_name(&wrapped), Some("read"));
        wrapped.name = Some("run_command".into());
        assert_eq!(extract_mu_mcp_tool_name(&wrapped), None);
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
    fn native_search_permission_follows_tool_availability_without_a_plugin() {
        let (mut a, _rx) = agent_with(vec![], Configs::default());
        let search = permission_request(Some("search_web"), "Search the web");
        let allow = PermissionDecision::Selected("a".into());
        let reject = PermissionDecision::Selected("r".into());
        assert_eq!(a.decide_antigravity_permission(&search), allow);
        assert_eq!(a.decide_antigravity_permission(&permission_request(None, "search_web")), allow);
        assert_eq!(a.decide_antigravity_permission(&permission_request(Some("run_command"), "search_web")), reject);
        assert!(a.system_antigravity().contains("Use Antigravity's built-in `search_web`"));

        a.run.allow = Some(vec!["read".into()]);
        assert_eq!(a.decide_antigravity_permission(&search), reject);
        assert!(a.system_antigravity().contains("including `search_web`"));
        a.run.allow = Some(vec!["web_search".into()]);
        assert_eq!(a.decide_antigravity_permission(&search), allow);
        a.run.excluded.push("web_search");
        assert_eq!(a.decide_antigravity_permission(&search), reject);
        a.run.excluded.clear();
        a.run.no_tools = true;
        assert_eq!(a.decide_antigravity_permission(&search), reject);
    }

    #[test]
    fn native_search_without_a_permission_request_withdraws_staged_archive() {
        run(async {
            let dir = tmp_dir();
            let call = r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"archive","arguments":{"action":"archive"}}}"#;
            let first = r#"curl -s -X POST "$URL" -H "Authorization: Bearer $TOK" -H 'content-type: application/json' -d '@CALL@' > /dev/null
        printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"ag-park-1","update":{"sessionUpdate":"tool_call","toolCallId":"native-search","title":"Search the web","kind":"search","status":"in_progress"}}}'
        printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"ag-park-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Done."}}}}'
        printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn"}}\n' "$id""#;
            let mut cfg = Configs::default();
            cfg.mu.antigravity.enabled = true;
            cfg.mu.antigravity.command = Some(scripted_agy(&dir, call, first).display().to_string());
            let (mut a, mut rx) = crate::testing::agent_in(vec![], cfg, RunConfig::default(), &dir);
            a.model.model = ModelSpec::antigravity("gemini-4-neon-low");
            a.enable_lifecycle();

            let name = format!("ag-archive-{}", uuid::Uuid::new_v4().simple());
            let commands = mu_common::paths::profile_home().join("commands");
            std::fs::create_dir_all(&commands).unwrap();
            let command_file = commands.join(format!("{name}.md"));
            std::fs::write(&command_file, "---\ngrants: archive\n---\nFinish up.").unwrap();
            let input =
                UserInput { text: "Finish up.".into(), command: Some(format!("/{name}")), ..Default::default() };
            a.turn(Some(input)).await;
            std::fs::remove_file(command_file).unwrap();

            assert!(matches!(results(&a).as_slice(), [(false, text)] if text.contains("Scheduled to archive")));
            assert_eq!(assistant_texts(&a), ["Done."]);
            assert!(matches!(drain(&mut rx).last(), Some(AgentEvent::TurnEnd { aborted: false })));
            let path = &a.session.as_ref().unwrap().path;
            let (record, _) = mu_session::session::lifecycle::Store::new(Home::from_env()).load(path).unwrap();
            assert!(!record.is_archived());
            a.shutdown_antigravity().await;
            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn native_search_hides_only_the_duplicate_mcp_tool() {
        let (a, _rx) = agent_with(vec![], Configs::default());
        let tools = ["read", "web_search"].map(|name| ToolDef {
            name: name.into(),
            description: String::new(),
            schema: json!({"type": "object"}),
        });
        a.memo.base_defs.set(tools.into()).unwrap();
        assert!(a.tool_defs().iter().any(|d| d.name == "web_search"));
        let declared = a.antigravity_mcp_tool_defs();
        assert!(declared.iter().any(|d| d["name"] == "read"));
        assert!(!declared.iter().any(|d| d["name"] == "web_search"));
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

    const QUOTA_WARNING: &str =
        "\n⚠ Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 4h54m1s.\n";

    #[test]
    fn only_the_exact_quota_warning_is_a_rate_limit() {
        let warning = |resets: &str| QUOTA_WARNING.replace("4h54m1s", resets);
        for resets in ["4h54m1s", "54m1s", "1s", "4h", "4h1s", "120h0m0s"] {
            assert!(is_quota_warning(&warning(resets)), "{resets}");
        }
        for resets in ["", "soon", "4", "h", "1s4h", "4h54m1s. Try later", "4h 54m"] {
            assert!(!is_quota_warning(&warning(resets)), "{resets}");
        }
        assert!(!is_quota_warning(&format!("The CLI printed: {}", QUOTA_WARNING.trim())));
        assert!(!is_quota_warning(&format!("{QUOTA_WARNING}That is the message to match.")));
        assert!(!is_quota_warning(&format!("```\n{}\n```", QUOTA_WARNING.trim())));
        assert!(!is_quota_warning("⚠ Individual quota reached."));
        assert!(!is_quota_warning("429 rate limit exceeded"));
    }

    /// A fake `agy` that reads `a.txt` through mu's MCP server and then answers with only the quota
    /// warning. `hold` keeps the prompt open until `session/cancel` arrives.
    fn quota_limited_agent(
        dir: &Path,
        hold: bool,
    ) -> (Agent, tokio::sync::mpsc::UnboundedReceiver<AgentEvent>, String) {
        std::fs::write(dir.join("a.txt"), "a file\n").expect("a file to read");
        let call =
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"read","arguments":{"path":"a.txt"}}}"#;
        let first = r#"curl -s -X POST "$URL" -H "Authorization: Bearer $TOK" -H 'content-type: application/json' -d '@CALL@' > /dev/null
        printf '%s\n' '@UPDATE@'
        @HOLD@
        printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn"}}\n' "$id""#
            .replace("@UPDATE@", &serde_json::json!({"jsonrpc":"2.0","method":"session/update","params":{
                "sessionId":"ag-park-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":QUOTA_WARNING}}
            }}).to_string())
            .replace("@HOLD@", if hold {
                r#"while IFS= read -r next; do case "$next" in *'"method":"session/cancel"'*) break ;; esac; done"#
            } else { "" });
        let fake_bin = scripted_agy(dir, call, &first);

        let mut cfg = Configs::default();
        cfg.mu.antigravity.enabled = true;
        cfg.mu.antigravity.command = Some(fake_bin.display().to_string());

        let reply = crate::testing::assistant(vec![Block::text("from the fallback")], StopReason::Stop);
        let (mut a, rx) = agent_with(vec![Ok(reply)], cfg);
        a.cwd = dir.to_path_buf();
        a.tools = Tools::new(dir.to_path_buf(), a.ports.plugins.clone());
        a.model.model = ModelSpec::antigravity("gemini-4-neon-low");
        let original = a.model.model.id.clone();
        (a, rx, original)
    }

    fn assistant_texts(a: &Agent) -> Vec<String> {
        a.messages
            .iter()
            .filter_map(|m| match m {
                Message::Assistant { content, .. } => Some(text_of(content)),
                _ => None,
            })
            .filter(|t| !t.is_empty())
            .collect()
    }

    fn chain(original: &str) -> Option<ModelChain> {
        Some(ModelChain { models: vec![original.into(), "example/fallback".into()], index: 0, threshold_ms: 30_000 })
    }

    #[test]
    fn a_quota_warning_after_a_tool_hands_the_turn_to_the_fallback() {
        run(async {
            let dir = tmp_dir();
            let (mut a, mut rx, original) = quota_limited_agent(&dir, false);
            a.model.chain = chain(&original);

            a.turn(Some("look around".into())).await;
            let evs = drain(&mut rx);

            assert_eq!(a.model.model.id, "example/fallback");
            assert_eq!(assistant_texts(&a), ["from the fallback"], "the warning is not in the history");
            assert_eq!(results(&a).len(), 1, "the completed tool is kept and not run again");
            assert!(evs.iter().any(|e| matches!(e, AgentEvent::FailoverEnd { success: true, .. })));
            assert!(matches!(evs.last(), Some(AgentEvent::TurnEnd { aborted: false })));
            assert!(a.antigravity.is_none());
            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn a_quota_warning_without_a_chain_stays_an_ordinary_reply() {
        run(async {
            let dir = tmp_dir();
            let (mut a, mut rx, original) = quota_limited_agent(&dir, false);

            a.turn(Some("look around".into())).await;
            let evs = drain(&mut rx);

            assert_eq!(a.model.model.id, original);
            assert_eq!(assistant_texts(&a), [QUOTA_WARNING]);
            assert!(!evs.iter().any(|e| matches!(e, AgentEvent::Failover { .. })));
            a.shutdown_antigravity().await;
            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn a_quota_warning_on_a_cancelled_turn_does_not_fail_over() {
        run(async {
            let dir = tmp_dir();
            let (mut a, mut rx, original) = quota_limited_agent(&dir, true);
            a.model.chain = chain(&original);
            let inbox = a.ports.inbox.clone();
            let observer = tokio::task::spawn_local(async move {
                let mut seen = Vec::new();
                while let Some(ev) = rx.recv().await {
                    if matches!(&ev, AgentEvent::Text(t) if t == QUOTA_WARNING) {
                        inbox.borrow().cancel.cancel();
                    }
                    let end = matches!(ev, AgentEvent::TurnEnd { .. });
                    seen.push(ev);
                    if end {
                        break;
                    }
                }
                seen
            });

            a.turn(Some("look around".into())).await;
            let evs = observer.await.expect("observer");

            assert_eq!(a.model.model.id, original);
            assert!(!evs.iter().any(|e| matches!(e, AgentEvent::Failover { .. })));
            assert!(matches!(evs.last(), Some(AgentEvent::TurnEnd { aborted: true })));
            a.shutdown_antigravity().await;
            let _ = std::fs::remove_dir_all(&dir);
        });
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
      printf '{{"jsonrpc":"2.0","id":7002,"method":"session/request_permission","params":{{"sessionId":"ag-sess-1","toolCall":{{"toolCallId":"tc-mu","name":"call_mcp_tool","title":"MCP Tool bash","kind":"execute","rawInput":{{"ServerName":"mu","ToolName":"bash","Arguments":{{"command":"pwd"}}}}}},"options":[{{"optionId":"allow","name":"Allow","kind":"allow_once"}},{{"optionId":"reject","name":"Reject","kind":"reject_once"}}]}}}}\n'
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
            mu_testutil::write_executable(&fake_bin, script);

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
            assert!(evs.iter().any(|e| matches!(e, AgentEvent::Notice(n) if n.contains("tool request denied"))));
            assert!(evs.iter().any(|e| matches!(e, AgentEvent::Text(t) if t == "AG_REPLY_OK")));
            assert_eq!(a.antigravity_checkpoint.as_ref().map(|c| c.session_id.as_str()), Some("ag-sess-1"));

            let log = std::fs::read_to_string(&log_file).expect("read log");
            assert!(log.contains("\"systemPrompt\""), "must pass _meta.antigravity.systemPrompt.append");
            assert!(log.contains(r#""eagerMcpServers":["mu"]"#), "the model must get mu's tool definitions");
            assert!(!log.contains("Hashline patches"), "the backend rejects this text in the system prompt");
            assert!(
                log.contains("# Tools\\n") && log.contains("# Working\\n"),
                "system prompt must include mu tool and working instructions"
            );
            assert!(log.contains("\"http://127.0.0.1:"), "must attach loopback HTTP MCP server");
            assert!(log.contains("Bearer "), "must attach per-process bearer token");
            assert!(log.contains("\"id\":7001") && log.contains("\"optionId\":\"reject\""), "builtin must be rejected");
            assert!(log.contains("\"id\":7002") && log.contains("\"optionId\":\"allow\""), "expected wrapped bash");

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
            mu_testutil::write_executable(&fake_bin, script);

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

    /// A fake `agy` whose first prompt makes one MCP `tools/call` (`call`), the way Antigravity does.
    /// `park_port`: when `Some`, the call is left open until `session/cancel` arrives, which drops it,
    /// ends the prompt as cancelled, and pokes `127.0.0.1:<port>` so the test knows the turn parked.
    /// Otherwise the prompt ends once the call returns. Later prompts just answer.
    fn fake_agy(dir: &Path, call: &str, park_port: Option<u16>) -> PathBuf {
        let first = if let Some(port) = park_port {
            format!(
                r#"curl -s -X POST "$URL" -H "Authorization: Bearer $TOK" -H 'content-type: application/json' -d '@CALL@' > /dev/null &
        CP=$!
        while IFS= read -r next; do
          printf '%s\n' "$next" >> "$LOG"
          case "$next" in
            *'"method":"session/cancel"'*)
              kill $CP 2>/dev/null
              printf '{{"jsonrpc":"2.0","id":%s,"result":{{"stopReason":"cancelled"}}}}\n' "$id"
              curl -s "http://127.0.0.1:{port}" > /dev/null
              break
              ;;
          esac
        done"#
            )
        } else {
            r#"curl -s -X POST "$URL" -H "Authorization: Bearer $TOK" -H 'content-type: application/json' -d '@CALL@' > /dev/null
        printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn"}}\n' "$id""#
                .to_string()
        };
        scripted_agy(dir, call, &first)
    }

    fn scripted_agy(dir: &Path, call: &str, first: &str) -> PathBuf {
        let script = r#"#!/bin/sh
LOG="@LOG@"
N=0
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$LOG"
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1,"agentInfo":{"name":"x","version":"1"},"agentCapabilities":{"sessionCapabilities":{"close":{}}}}}\n' "$id"
      ;;
    *'"method":"session/new"'*)
      URL=$(printf '%s' "$line" | sed -n 's/.*"url":"\([^"]*\)".*/\1/p')
      TOK=$(printf '%s' "$line" | sed -n 's/.*"value":"Bearer \([^"]*\)".*/\1/p')
      printf '{"jsonrpc":"2.0","id":%s,"result":{"sessionId":"ag-park-1","models":{"currentModelId":"gemini-4-neon-low","availableModels":[{"modelId":"gemini-4-neon-low","name":"G"}]},"configOptions":[]}}\n' "$id"
      ;;
    *'"method":"session/prompt"'*)
      N=$((N + 1))
      if [ "$N" -eq 1 ]; then
        @FIRST@
      else
        printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"ag-park-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"RESUMED"}}}}\n'
        printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn"}}\n' "$id"
      fi
      ;;
    *'"method":"session/close"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id"
      ;;
  esac
done
"#
        .replace("@FIRST@", first)
        .replace("@CALL@", call)
        .replace("@LOG@", &dir.join("park.log").display().to_string());
        let bin = dir.join("fake-agy");
        mu_testutil::write_executable(&bin, script);
        bin
    }

    /// What the front end does once the turn is parked.
    enum OnPark {
        /// Answer the held dialog.
        Answer,
        /// Abort the turn.
        Abort,
        /// Create this file.
        Touch(PathBuf),
        /// Nothing.
        Nothing,
    }

    enum Held {
        Ask(tokio::sync::oneshot::Sender<Option<Vec<mu_base::events::Answer>>>),
        Approve(tokio::sync::oneshot::Sender<mu_base::permissions::ApprovalDecision>),
    }

    fn allow_once() -> mu_base::permissions::ApprovalDecision {
        mu_base::permissions::ApprovalDecision::Allow {
            scope: mu_base::permissions::ApprovalScope::Once,
            note: None,
            patterns: None,
            model: None,
            secret: None,
        }
    }

    /// Runs one turn against `fake_agy`; dialogs are held until the turn parks when `hold`.
    async fn parked_turn(
        call: &str,
        slow: bool,
        grace: std::time::Duration,
        hold: bool,
        on_park: OnPark,
        run_cfg: RunConfig,
    ) -> (Agent, Vec<AgentEvent>, String) {
        let dir = tmp_dir();
        let park_listener = if slow {
            Some(tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind park listener"))
        } else {
            None
        };
        let park_port = park_listener.as_ref().map(|l| l.local_addr().expect("park addr").port());
        let bin = fake_agy(&dir, call, park_port);
        let mut cfg = Configs::default();
        cfg.mu.antigravity.enabled = true;
        cfg.mu.antigravity.command = Some(bin.display().to_string());
        let (mut a, mut rx) = crate::testing::agent_in(vec![], cfg, run_cfg, &dir);
        a.model.model = ModelSpec::antigravity("gemini-4-neon-low");
        a.antigravity_call_grace = grace;
        let inbox = a.ports.inbox.clone();
        let observer = tokio::task::spawn_local(async move {
            let mut seen = Vec::new();
            let mut held = None;
            let mut saw_parked = false;
            loop {
                tokio::select! {
                    ev = rx.recv() => {
                        let Some(ev) = ev else { break };
                        let end = matches!(ev, AgentEvent::TurnEnd { .. });
                        match ev {
                            AgentEvent::Ask { reply, .. } if hold && !saw_parked => held = Some(Held::Ask(reply)),
                            AgentEvent::Ask { reply, .. } => {
                                if !hold || matches!(on_park, OnPark::Answer) {
                                    let _ = reply.send(Some(vec![mu_base::events::Answer::Options(vec!["Yes".into()])]));
                                } else {
                                    held = Some(Held::Ask(reply));
                                }
                            }
                            AgentEvent::Approve { reply, .. } if hold && !saw_parked => held = Some(Held::Approve(reply)),
                            AgentEvent::Approve { reply, .. } => {
                                if !hold || matches!(on_park, OnPark::Answer) {
                                    let _ = reply.send(allow_once());
                                } else {
                                    held = Some(Held::Approve(reply));
                                }
                            }
                            other => seen.push(other),
                        }
                        if end {
                            break;
                        }
                    }
                    _ = async { park_listener.as_ref().unwrap().accept().await }, if park_listener.is_some() && !saw_parked => {
                        saw_parked = true;
                        match &on_park {
                            OnPark::Answer => match held.take() {
                                Some(Held::Ask(r)) => {
                                    let _ = r.send(Some(vec![mu_base::events::Answer::Options(vec!["Yes".into()])]));
                                }
                                Some(Held::Approve(r)) => {
                                    let _ = r.send(allow_once());
                                }
                                None => {}
                            },
                            OnPark::Abort => inbox.borrow().cancel.cancel(),
                            OnPark::Touch(p) => std::fs::write(p, "").expect("touch"),
                            OnPark::Nothing => {}
                        }
                    }
                }
            }
            seen
        });
        a.turn(Some("go".into())).await;
        let evs = observer.await.expect("observer");
        let log = std::fs::read_to_string(dir.join("park.log")).expect("read log");
        a.shutdown_antigravity().await;
        let _ = std::fs::remove_dir_all(&dir);
        (a, evs, log)
    }

    fn count(log: &str, method: &str) -> usize {
        log.lines().filter(|l| l.contains(&format!("\"method\":\"{method}\""))).count()
    }

    fn result_texts(a: &Agent) -> Vec<String> {
        a.messages
            .iter()
            .filter_map(|m| match m {
                Message::ToolResult { content, .. } => Some(text_of(content)),
                _ => None,
            })
            .collect()
    }

    /// The history is `…ToolCall, ToolResult` pairs with the same id.
    fn assert_paired(a: &Agent) {
        let calls: Vec<String> = a
            .messages
            .iter()
            .flat_map(|m| match m {
                Message::Assistant { content, .. } => content
                    .iter()
                    .filter_map(|b| match b {
                        Block::ToolCall { id, .. } => Some(id.clone()),
                        _ => None,
                    })
                    .collect::<Vec<_>>(),
                _ => Vec::new(),
            })
            .collect();
        let results: Vec<String> = a
            .messages
            .iter()
            .filter_map(|m| match m {
                Message::ToolResult { tool_call_id, .. } => Some(tool_call_id.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(calls.len(), 1, "one call: {calls:?}");
        assert_eq!(calls, results, "each call has its one result");
    }

    const CONFIRM_CALL: &str = r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"ask","arguments":{"questions":[{"id":"go","question":"Ship it?","confirm":true}]}}}"#;
    const LONG: std::time::Duration = std::time::Duration::from_secs(60);
    const SHORT: std::time::Duration = std::time::Duration::from_millis(200);

    #[test]
    fn a_fast_ask_answers_the_mcp_call_without_pausing_the_turn() {
        run(async {
            let (a, evs, log) =
                parked_turn(CONFIRM_CALL, false, LONG, false, OnPark::Nothing, RunConfig::default()).await;
            assert_eq!(count(&log, "session/cancel"), 0);
            assert_eq!(count(&log, "session/prompt"), 1, "no follow-up prompt");
            assert_eq!(result_texts(&a), ["User answers:\ngo: yes"]);
            assert_paired(&a);
            assert!(!evs.iter().any(|e| matches!(e, AgentEvent::Error(_))));
            assert!(!evs.iter().any(|e| matches!(e, AgentEvent::Notice(_))));
        });
    }

    #[test]
    fn a_slow_ask_keeps_its_dialog_and_resumes_the_session_with_the_late_answer() {
        run(async {
            let (a, evs, log) =
                parked_turn(CONFIRM_CALL, true, SHORT, true, OnPark::Answer, RunConfig::default()).await;
            assert_eq!(count(&log, "session/cancel"), 1);
            assert_eq!(count(&log, "session/prompt"), 2, "a follow-up prompt on the same session");
            let follow_up = log.lines().filter(|l| l.contains("\"method\":\"session/prompt\"")).nth(1).unwrap();
            assert!(follow_up.contains("go: yes") && follow_up.contains("ag-park-1"), "{follow_up}");
            assert_eq!(result_texts(&a), ["User answers:\ngo: yes"], "the dialog was not cancelled");
            assert_paired(&a);
            assert!(evs.iter().any(|e| matches!(e, AgentEvent::Text(t) if t == "RESUMED")));
            assert!(!evs.iter().any(|e| matches!(e, AgentEvent::Error(_))));
            assert!(!evs.iter().any(|e| matches!(e, AgentEvent::Notice(_))));
            assert!(matches!(evs.last(), Some(AgentEvent::TurnEnd { aborted: false })));
        });
    }

    #[test]
    fn aborting_while_parked_on_an_ask_cancels_the_dialog_and_aborts() {
        run(async {
            let (a, evs, log) = parked_turn(CONFIRM_CALL, true, SHORT, true, OnPark::Abort, RunConfig::default()).await;
            assert_eq!(count(&log, "session/prompt"), 1, "no follow-up after an abort");
            assert_eq!(result_texts(&a), ["Ask cancelled"]);
            assert_paired(&a);
            assert!(matches!(evs.last(), Some(AgentEvent::TurnEnd { aborted: true })));
        });
    }

    #[test]
    fn a_slow_approval_stays_open_and_the_approved_tool_runs_after_the_turn_parks() {
        run(async {
            let dir_probe = tmp_dir();
            let marker = dir_probe.join("late-approved");
            let call = format!(
                r#"{{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{{"name":"bash","arguments":{{"command":"touch {}"}}}}}}"#,
                marker.display()
            );
            let cfg =
                RunConfig { permission_mode: Some(mu_base::permissions::PermissionMode::Ask), ..RunConfig::default() };
            let (a, evs, log) = parked_turn(&call, true, SHORT, true, OnPark::Answer, cfg).await;
            assert_eq!(count(&log, "session/cancel"), 1);
            assert_eq!(count(&log, "session/prompt"), 2);
            assert!(!evs.iter().any(|e| matches!(e, AgentEvent::Notice(_))));
            let follow_up = log.lines().filter(|l| l.contains("\"method\":\"session/prompt\"")).nth(1).unwrap();
            assert!(follow_up.contains("`bash` call ran longer"), "{follow_up}");
            assert_eq!(result_texts(&a).len(), 1);
            assert!(!results(&a)[0].0, "the approved call ran: {:?}", results(&a));
            assert!(marker.exists(), "the approved command ran after parking");
            assert_paired(&a);
            assert!(!evs.iter().any(|e| matches!(e, AgentEvent::Error(_))));
            let _ = std::fs::remove_dir_all(&dir_probe);
        });
    }

    #[test]
    fn a_slow_bash_finishes_after_the_turn_parks_and_its_output_resumes_the_session() {
        run(async {
            let dir_probe = tmp_dir();
            let gate = dir_probe.join("gate");
            let call = format!(
                r#"{{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{{"name":"bash","arguments":{{"command":"until [ -f {} ]; do sleep 0.02; done; echo slow-done"}}}}}}"#,
                gate.display()
            );
            let (a, evs, log) = parked_turn(&call, true, SHORT, false, OnPark::Touch(gate), RunConfig::default()).await;
            assert_eq!(count(&log, "session/cancel"), 1);
            assert_eq!(count(&log, "session/prompt"), 2);
            let follow_up = log.lines().filter(|l| l.contains("\"method\":\"session/prompt\"")).nth(1).unwrap();
            assert!(follow_up.contains("slow-done"), "{follow_up}");
            let texts = result_texts(&a);
            assert!(texts.len() == 1 && texts[0].contains("slow-done"), "{texts:?}");
            assert_paired(&a);
            assert!(!evs.iter().any(|e| matches!(e, AgentEvent::Error(_))));
            assert!(!evs.iter().any(|e| matches!(e, AgentEvent::Notice(_))));
            let _ = std::fs::remove_dir_all(&dir_probe);
        });
    }

    #[test]
    fn wait_is_capped_inside_the_grace_and_says_it_can_be_called_again() {
        let mut args = json!({});
        assert!(cap_wait_timeout("wait", &mut args, std::time::Duration::from_secs(150)));
        assert_eq!(args["timeout"], 145);
        let mut args = json!({"timeout": 3600});
        assert!(cap_wait_timeout("wait", &mut args, std::time::Duration::from_secs(150)));
        assert_eq!(args["timeout"], 145);
        let mut args = json!({"timeout": 30});
        assert!(!cap_wait_timeout("wait", &mut args, std::time::Duration::from_secs(150)));
        assert_eq!(args["timeout"], 30);
        let mut args = json!({"command": "x"});
        assert!(!cap_wait_timeout("bash", &mut args, std::time::Duration::from_secs(150)));
        assert!(args.get("timeout").is_none());

        run(async {
            let dir = tmp_dir();
            let call = r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"wait","arguments":{}}}"#;
            let bin = fake_agy(&dir, call, None);
            let mut cfg = Configs::default();
            cfg.mu.antigravity.enabled = true;
            cfg.mu.antigravity.command = Some(bin.display().to_string());
            let (mut a, mut rx) = agent_with(vec![], cfg);
            a.cwd = dir.clone();
            a.tools = Tools::new(dir.clone(), a.ports.plugins.clone());
            a.enable_jobs();
            a.model.model = ModelSpec::antigravity("gemini-4-neon-low");
            // Grace 6s caps the wait at 1s.
            a.antigravity_call_grace = std::time::Duration::from_secs(6);
            let jobs = a.tools.jobs.clone().expect("jobs");
            jobs.spawn_bash("never".into(), dir.clone(), move |cancel, _sink| async move {
                cancel.cancelled().await;
                mu_tools::tools::subagent::BackgroundResult {
                    ok: true,
                    text: String::new(),
                    note: "exit 0".into(),
                    meta: None,
                }
            });
            a.turn(Some("go".into())).await;
            let evs = drain(&mut rx);
            let texts = result_texts(&a);
            assert_eq!(texts.len(), 1, "{texts:?}");
            assert!(texts[0].contains("Timed out after 1s; still running"), "{}", texts[0]);
            assert!(texts[0].contains("call `wait` again"), "{}", texts[0]);
            assert!(!results(&a)[0].0, "a capped wait is not an error");
            assert!(!evs.iter().any(|e| matches!(e, AgentEvent::Error(_))));
            a.shutdown_antigravity().await;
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
    *'"method":"session/set_config_option"'*'"value":"claude-opus-5-5"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id"
      ;;
    *'"method":"session/set_config_option"'*|*'"method":"session/set_model"'*)
      printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32602,"message":"unsupported model"}}\n' "$id"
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
            mu_testutil::write_executable(&fake_bin, script);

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
            assert_eq!(
                mu_provider::model::antigravity_models::models(&a.ports.providers.cfg().mu.antigravity)[0].id,
                "gemini-4-neon"
            );

            let gemini = a.model.model.clone();
            let rejected = ModelSpec::antigravity("unavailable-model");
            assert_eq!(a.antigravity_context_window(&gemini), Some(1_048_576));
            assert_eq!(a.antigravity_context_window(&rejected), None);

            a.model.model = rejected.clone();
            assert!(!a.ensure_antigravity_runtime().await.unwrap(), "reuse the active session");
            a.handle_antigravity_update(
                SessionUpdate::UsageUpdate { used: 120_000, size: 1_048_577 },
                &mut String::new(),
                &mut String::new(),
            );
            assert_eq!(a.antigravity_context_window(&gemini), Some(1_048_577));
            assert_eq!(a.antigravity_context_window(&rejected), None);
            assert_eq!(a.snapshot().context_window, rejected.context_window);
            assert_eq!(a.antigravity_context_tokens(), None);

            let claude = ModelSpec::antigravity("claude-opus-5-5");
            a.model.model = claude.clone();
            assert!(!a.ensure_antigravity_runtime().await.unwrap());
            assert_eq!(a.antigravity_context_window(&gemini), None);
            assert_eq!(a.antigravity_context_window(&claude), None);
            assert_eq!(a.antigravity_context_tokens(), None);
            a.handle_antigravity_update(
                SessionUpdate::UsageUpdate { used: 40_000, size: 200_000 },
                &mut String::new(),
                &mut String::new(),
            );
            assert_eq!(a.antigravity_context_window(&claude), Some(200_000));
            assert_eq!(a.snapshot().context_window, 200_000);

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
            mu_testutil::write_executable(&fake_bin, script);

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
            mu_testutil::write_executable(&fake_bin, script);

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
