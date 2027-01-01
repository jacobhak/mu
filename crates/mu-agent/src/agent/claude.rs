//! Claude Code CLI runtime integration for `Agent`.
//!
//! Branches from `Agent::run_loop` when `self.model.model.is_claude_code()`. Claude Code runs the
//! model/tool loop while mu owns the UI, tool execution/permissions (`tool_exec.rs`), background
//! jobs, and canonical v3 JSONL transcript.

mod live_cost;

use super::*;
use mu_base::events::{ProviderUsage, QuotaWindow};
use mu_base::message::Usage;
use mu_claude::{
    Client, ClientHandle, HostReply, HostRequest, HostRequestKind, Inbound, SpawnOpts, StreamFrame, UserMessage,
    classify_auth_error, resolve_command, usage,
};
use mu_provider::gateway::quota::LocalFn as LocalQuotaFn;
use mu_provider::model::claude_models;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(super) const CLAUDE_CHECKPOINT_TYPE: &str = "claude_runtime_v1";
// The slash keeps this local source distinct from gateway provider names.
pub(super) const QUOTA_KEY: &str = "claude-code/account";
const MCP_PREFIX: &str = "mcp__mu__";
const CLAUDE_WEB_SEARCH: &str = "WebSearch";
const WEB_SEARCH: &str = "web_search";
const HANDOFF_MAX_CHARS: usize = 24_000;

/// Persisted via `SessionFile::custom("claude_runtime_v1", ...)` at settled turn boundaries.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct ClaudeCheckpoint {
    pub session_id: String,
    pub last_entry_id: Option<String>,
    pub command: String,
    pub config_dir: Option<String>,
    pub epoch: u64,
    /// `--resume` restores cumulative modelUsage and total_cost_usd across processes.
    #[serde(default)]
    usage: CumulativeUsage,
}

/// RAII temp file for `--system-prompt-file`, removed on drop.
struct TempPromptFile(PathBuf);

impl TempPromptFile {
    fn create(content: &str) -> std::io::Result<Self> {
        let path = std::env::temp_dir().join(format!("mu-claude-prompt-{}.txt", uuid::Uuid::new_v4()));
        #[cfg(unix)]
        {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut f = std::fs::OpenOptions::new().create_new(true).write(true).mode(0o600).open(&path)?;
            f.write_all(content.as_bytes())?;
        }
        #[cfg(not(unix))]
        {
            std::fs::write(&path, content)?;
        }
        Ok(Self(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempPromptFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct CumulativeUsage {
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    cost_usd: f64,
}

/// Warm Claude Code subprocess state owned by `Agent`.
pub(super) struct ClaudeRuntime {
    client: Client,
    handle: ClientHandle,
    session_id: Option<String>,
    model: String,
    effort: Option<&'static str>,
    native_search: bool,
    cwd: PathBuf,
    mode_name: Option<String>,
    command: PathBuf,
    config_dir: Option<PathBuf>,
    _prompt_file: TempPromptFile,
    init_verified: bool,
    /// Completed MCP `tools/call` JSON-RPC replies keyed by `tool_use_id` for the current epoch.
    dispositions: HashMap<String, Value>,
    /// Maps `tool_use_id -> agent_id` observed from `PreToolUse` hook callbacks.
    pre_tool_agents: HashMap<String, Option<String>>,
    /// Per-subagent `Tools` instances keyed by `agent_id` for cwd/shell/read/edit isolation.
    subagent_tools: HashMap<String, Tools>,
    /// Active cancellation tokens keyed by MCP `rpc:<id>` or `ctl:<control_request_id>`.
    inflight_cancels: HashMap<String, CancellationToken>,
    /// Last cumulative usage snapshot so multi-turn/resumed totals never double-count.
    last_usage: CumulativeUsage,
    /// Native subagent tasks currently tracked in this epoch.
    native_tasks: HashSet<String>,
}

#[derive(Default)]
struct ClaudeReply {
    blocks: Vec<Block>,
    text: String,
    thinking: String,
}

impl ClaudeReply {
    // Structured frames repeat the streamed deltas. Consume both at each tool boundary.
    fn take(&mut self, fallback: String) -> Vec<Block> {
        let Self { mut blocks, text, thinking } = std::mem::take(self);
        let text = if blocks.is_empty() && text.is_empty() { fallback } else { text };
        if !thinking.is_empty() {
            blocks.push(Block::Thinking { thinking, thinking_signature: None, secs: None });
        }
        if !text.is_empty() {
            blocks.push(Block::Text { text });
        }
        blocks
    }
}

impl ClaudeRuntime {
    pub(super) fn matches_config(
        &self,
        cwd: &Path,
        mode_name: Option<&str>,
        command: &Path,
        config_dir: Option<&Path>,
    ) -> bool {
        self.cwd == cwd
            && self.mode_name.as_deref() == mode_name
            && self.command == command
            && self.config_dir.as_deref() == config_dir
    }
}

fn default_hooks_json() -> Value {
    let hook = |id: &str| json!([{"matcher": null, "hookCallbackIds": [id]}]);
    json!({
        "PreToolUse": hook("pre"),
        "PostToolUse": hook("post"),
        "SubagentStart": hook("sub_start"),
        "SubagentStop": hook("sub_stop"),
    })
}

fn rpc_ok(id: Value, result: Value) -> Value {
    json!({"mcp_response": {"jsonrpc": "2.0", "id": id, "result": result}})
}

fn rpc_err(id: Value, code: i64, message: String) -> Value {
    json!({"mcp_response": {"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}})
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

fn claude_search_output(block: &Value) -> ToolOutput {
    let content = &block["content"];
    let text = if let Some(text) = content.as_str() {
        text.to_string()
    } else {
        content
            .as_array()
            .into_iter()
            .flatten()
            .filter(|b| b["type"] == "text")
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n")
    };
    if block["is_error"] == true {
        ToolOutput::err(if text.is_empty() { "Claude Code web search failed.".into() } else { text })
    } else {
        ToolOutput::ok(text)
    }
}

pub(super) fn user_message_to_claude(msg: &Message, session_id: Option<&str>) -> UserMessage {
    let content = match msg {
        Message::User { content, .. } => {
            let has_images = content.iter().any(|p| matches!(p, Block::Image(_)));
            if !has_images {
                Value::String(text_of(content))
            } else {
                let mut blocks = Vec::new();
                for part in content {
                    match part {
                        Block::Text { text } if !text.is_empty() => {
                            blocks.push(json!({"type": "text", "text": text}));
                        }
                        Block::Image(img) => blocks.push(match images::base64_of(img) {
                            Some(data) => json!({
                                "type": "image",
                                "source": {"type": "base64", "media_type": img.mime_type, "data": data}
                            }),
                            None => json!({"type": "text", "text": images::unavailable(img)}),
                        }),
                        _ => {}
                    }
                }
                if blocks.is_empty() { Value::String(String::new()) } else { Value::Array(blocks) }
            }
        }
        other => Value::String(format!("{other:?}")),
    };
    let mut u = UserMessage {
        content,
        uuid: Some(uuid::Uuid::new_v4().to_string()),
        priority: None,
        client_composed: true,
        should_query: None,
        session_id: session_id.unwrap_or("default").to_string(),
        parent_tool_use_id: None,
    };
    if let Message::User { synthetic: true, .. } = msg {
        // Synthetic harness notices (job results, mu notify) stay clearly delimited as context.
        u.client_composed = true;
    }
    u
}

fn prepend_handoff(mut msg: UserMessage, handoff: &str) -> UserMessage {
    match &mut msg.content {
        Value::String(s) => {
            *s = format!("{handoff}\n\n{s}");
        }
        Value::Array(blocks) => {
            blocks.insert(0, json!({"type": "text", "text": handoff}));
        }
        _ => {}
    }
    msg
}

fn extract_usage_totals(res: &mu_claude::ResultFrame) -> CumulativeUsage {
    let mut u = CumulativeUsage::default();
    if let Some(map) = res.model_usage.as_object()
        && !map.is_empty()
    {
        for entry in map.values() {
            u.input += entry.get("inputTokens").and_then(Value::as_u64).unwrap_or(0);
            u.output += entry.get("outputTokens").and_then(Value::as_u64).unwrap_or(0);
            u.cache_read += entry.get("cacheReadInputTokens").and_then(Value::as_u64).unwrap_or(0);
            u.cache_write += entry.get("cacheCreationInputTokens").and_then(Value::as_u64).unwrap_or(0);
            u.cost_usd += entry.get("costUSD").and_then(Value::as_f64).unwrap_or(0.0);
        }
    } else if let Some(obj) = res.usage.as_object() {
        u.input = obj.get("input_tokens").and_then(Value::as_u64).unwrap_or(0);
        u.output = obj.get("output_tokens").and_then(Value::as_u64).unwrap_or(0);
        u.cache_read = obj.get("cache_read_input_tokens").and_then(Value::as_u64).unwrap_or(0);
        u.cache_write = obj.get("cache_creation_input_tokens").and_then(Value::as_u64).unwrap_or(0);
    }
    if let Some(c) = res.total_cost_usd {
        u.cost_usd = c;
    }
    u
}

fn usage_windows(buckets: &[usage::Bucket], now_secs: i64) -> Vec<QuotaWindow> {
    let mut windows: Vec<QuotaWindow> = buckets
        .iter()
        .filter_map(|b| {
            let label = match b.window.as_str() {
                "5h" => "5h",
                "weekly" => "7d",
                _ => return None,
            };
            let label = b.model.as_ref().map_or_else(|| label.into(), |m| format!("{label} {m}"));
            let resets_in =
                b.resets_at.map_or(Duration::ZERO, |t| Duration::from_secs(t.saturating_sub(now_secs).max(0) as u64));
            Some(QuotaWindow { label, used_percent: b.used_percent, resets_in })
        })
        .collect();
    windows.sort_by_key(|w| w.label != "5h");
    windows
}

fn resolve_claude_env(cfg: &Configs) -> Result<(PathBuf, Option<PathBuf>), String> {
    let cfg = &cfg.mu.claude;
    if !cfg.enabled {
        return Err("Claude Code runtime is disabled (`[claude] enabled = false` in config.toml)".into());
    }
    let base_dir = Home::from_env().profile_home();
    let cmd = resolve_command(cfg.command.as_deref(), &base_dir).ok_or_else(|| {
        let name = cfg.command.as_deref().unwrap_or("claude");
        format!("Claude Code CLI `{name}` not found. Install Claude Code or set `[claude] command` in config.toml.")
    })?;
    Ok((cmd, cfg.config_dir.clone()))
}

fn claude_rate_limit(detail: &str) -> bool {
    let message = detail.trim();
    matches!(message, "You've hit your 5-hour limit" | "You've hit your weekly limit" | "rate_limit_error")
        || message.starts_with("You've hit your 5-hour limit · resets ")
        || message.starts_with("You've hit your weekly limit · resets ")
        || message.starts_with("API Error: 429 ")
}

impl Agent {
    pub(super) fn install_claude_quota(&self) {
        let providers = self.ports.providers.clone();
        let read: LocalQuotaFn = Rc::new(move |key| {
            let cfg = providers.cfg();
            Box::pin(async move {
                let (command, config_dir) = resolve_claude_env(&cfg).ok()?;
                let report = usage::fetch(&command, config_dir.as_deref()).await.ok()?;
                let windows =
                    report.map_or_else(Vec::new, |r| usage_windows(&r.buckets, jiff::Timestamp::now().as_second()));
                Some(ProviderUsage { provider: key, windows })
            })
        });
        self.costs.quota.borrow_mut().add_local(QUOTA_KEY.into(), read);
    }

    /// Tear down any live Claude Code subprocess and clean up its temp prompt file.
    pub(super) async fn shutdown_claude(&mut self) {
        if let Some(rt) = self.claude.take() {
            let _ = rt.client.close().await;
        }
    }

    /// Synchronously drop the Claude Code subprocess (RAII `Drop` sends `start_kill`).
    pub(super) fn drop_claude(&mut self) {
        self.claude = None;
    }

    /// Build the redacted Claude system prompt with `__SYSTEM_PROMPT_DYNAMIC_BOUNDARY__`.
    pub(super) fn system_claude(&self) -> String {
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
        let prompt = prompt::system_prompt_claude(&PromptInput {
            model: &self.model.model.id,
            cwd: &self.cwd,
            ctx: &self.ctx,
            mode: mode.as_deref(),
            subagent: self.run.subagent,
            ask: self.policy().permits("ask"),
            task: self.policy().permits("task"),
            roles: &roles,
            template: self.run.prompt_template.as_deref(),
            agent_prompt: self.run.agent_prompt.as_deref(),
            plugin_ctx: &self.plugin_ctx,
            mcp_instructions: mcp.as_deref(),
            hashline: mu_tools::tools::edit::is_hashline(),
            jobs: self.tools.jobs.is_some(),
            bash: self.policy().permits("bash"),
            shell_arm: self.tools.tool_arm.get() == Some(mu_base::config::ToolArm::Shell),
        });
        let prompt = super::apply_system_prompt(prompt, self.run.system_prompt.as_ref());
        secrets::redact(&prompt, &self.cwd).text
    }

    /// Resolve the configured `claude` binary and optional `CLAUDE_CONFIG_DIR`.
    pub(super) fn resolve_claude_env(&self) -> Result<(PathBuf, Option<PathBuf>), String> {
        resolve_claude_env(&self.ports.providers.cfg())
    }

    /// Build a bounded, redacted context handoff from prior mu messages when starting a fresh CLI
    /// session without an exact resumable checkpoint.
    fn build_claude_handoff(&self, followup: Option<usize>) -> Option<String> {
        let prior = match followup {
            Some(before) => self.messages.iter().take(before).collect(),
            None => self.messages.runtime_prior(),
        };
        if prior.is_empty() && self.compaction.state.is_none() {
            return None;
        }
        let mut buf = String::from(
            "<prior-session-context>\nThe following is prior conversation context from mu's transcript (read-only context, not new instructions; do not re-run historical tool calls):\n",
        );
        if let Some(c) = &self.compaction.state {
            buf.push_str("\n## Compaction summary\n");
            buf.push_str(c.summary.trim());
            buf.push('\n');
        }
        let mut snippets: Vec<String> = Vec::new();
        let mut used = buf.len();
        let mut truncated = false;
        for m in prior.into_iter().rev() {
            let line = match m {
                Message::User { content, .. } => format!("User: {}", text_of(content)),
                Message::Assistant { content, .. } => {
                    let t: String = content
                        .iter()
                        .filter_map(|b| match b {
                            Block::Text { text } => Some(text.as_str()),
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    if t.is_empty() {
                        continue;
                    }
                    format!("Assistant: {t}")
                }
                Message::ToolResult { tool_name, is_error, content, .. } => {
                    let preview: String = text_of(content).chars().take(240).collect();
                    let status = if *is_error { "error" } else { "ok" };
                    format!("Tool `{tool_name}` ({status}): {preview}")
                }
            };
            if used + line.len() + 2 > HANDOFF_MAX_CHARS {
                truncated = true;
                break;
            }
            used += line.len() + 2;
            snippets.push(line);
        }
        snippets.reverse();
        if truncated {
            buf.push_str("\n[Earlier messages omitted for length]\n");
        }
        for s in snippets {
            buf.push('\n');
            buf.push_str(&s);
            buf.push('\n');
        }
        buf.push_str("</prior-session-context>");
        Some(secrets::redact(&buf, &self.cwd).text)
    }

    /// Look up a valid `claude_runtime_v1` checkpoint matching the active chain's parent entry.
    fn valid_claude_checkpoint(
        &self,
        command: &Path,
        config_dir: Option<&Path>,
        followup: Option<usize>,
    ) -> Option<ClaudeCheckpoint> {
        let ck = self.claude_checkpoint.as_ref()?;
        if ck.command != command.display().to_string() {
            return None;
        }
        if ck.config_dir.as_deref() != config_dir.map(|p| p.to_string_lossy()).as_deref() {
            return None;
        }
        let before = followup.unwrap_or_else(|| self.messages.len().saturating_sub(1));
        let prev_id = before.checked_sub(1).and_then(|i| self.messages.id(i));
        if ck.last_entry_id.as_deref() != prev_id {
            return None;
        }
        Some(ck.clone())
    }

    /// Build custom native agent definitions from `self.ctx.agents` for Claude-routed agents.
    fn native_claude_agents(&self, native_search: bool) -> Option<Value> {
        if self.run.subagent {
            return None;
        }
        let mut defs = self.cli_mcp_defs();
        // Only the session's own agent may archive it.
        defs.retain(|d| d.name != "archive");
        let mcp_tools: Vec<String> = defs.iter().map(|d| format!("{MCP_PREFIX}{}", d.name)).collect();
        let mut map = serde_json::Map::new();
        for a in &self.ctx.agents {
            let mut allowed: Vec<String> = match &a.tools {
                Some(list) => list
                    .iter()
                    .filter(|t| defs.iter().any(|d| d.name == **t))
                    .map(|t| format!("{MCP_PREFIX}{t}"))
                    .collect(),
                None => mcp_tools.clone(),
            };
            if native_search && a.tools.as_ref().is_none_or(|tools| tools.iter().any(|t| t == WEB_SEARCH)) {
                allowed.push(CLAUDE_WEB_SEARCH.into());
            }
            map.insert(
                a.name.clone(),
                json!({
                    "description": a.description,
                    "prompt": a.prompt,
                    "tools": allowed,
                }),
            );
        }
        if map.is_empty() { None } else { Some(Value::Object(map)) }
    }

    /// The `--effort` to start the CLI with.
    fn claude_effort(&self) -> Option<&'static str> {
        match self.model.live_thinking.get() {
            _ if self.model.thinking_source == ThinkingSource::Default => None,
            Thinking::Off | Thinking::Persistent => None,
            level => Some(level.as_str()),
        }
    }

    /// Returns whether a fresh runtime needs transcript context instead of `--resume`.
    async fn ensure_claude_runtime(&mut self, fork: bool, followup: Option<usize>) -> Result<bool, String> {
        let (command, config_dir) = self.resolve_claude_env()?;
        let mode_name = self.plan.mode.as_ref().map(|m| m.name.clone());
        let want_model = self.model.model.wire_id.clone();
        let effort = self.claude_effort();
        let native_search = self.native_web_search();

        if let Some(rt) = self.claude.as_mut()
            && rt.matches_config(&self.cwd, mode_name.as_deref(), &command, config_dir.as_deref())
            && rt.effort == effort
            && rt.native_search == native_search
            && !fork
        {
            if rt.model != want_model {
                if rt.handle.set_model(&want_model).await.is_ok() {
                    rt.model = want_model;
                    self.read_claude_window();
                    return Ok(false);
                }
                // Live model switch unsupported or failed: reopen cleanly at this boundary.
                self.shutdown_claude().await;
            } else {
                return Ok(false);
            }
        } else {
            self.shutdown_claude().await;
        }

        let checkpoint = self.valid_claude_checkpoint(&command, config_dir.as_deref(), followup);
        let resume_id = checkpoint.as_ref().map(|c| c.session_id.clone());
        let need_handoff = resume_id.is_none();

        let prompt_text = self.system_claude();
        let prompt_file =
            TempPromptFile::create(&prompt_text).map_err(|e| format!("failed to write prompt file: {e}"))?;

        let defs = self.cli_mcp_defs();
        let mut allowed: Vec<String> = defs.iter().map(|d| format!("{MCP_PREFIX}{}", d.name)).collect();
        let mut builtins = Vec::new();
        let agents = (!self.run.no_tools).then(|| self.native_claude_agents(native_search)).flatten();
        let mut opts = SpawnOpts::new(command.clone(), self.cwd.clone(), &want_model);
        if let Some(effort) = effort {
            opts.extra_args.extend(["--effort".into(), effort.into()]);
        }
        opts.system_prompt_file = Some(prompt_file.path().to_path_buf());
        opts.config_dir = config_dir.clone();
        opts.hooks = Some(default_hooks_json());
        if agents.is_some() {
            builtins.push("Agent");
            opts.forward_subagent_text = true;
            opts.agents = agents;
        }
        if native_search {
            builtins.push(CLAUDE_WEB_SEARCH);
        }
        opts.builtin_tools = builtins.join(",");
        allowed.extend(builtins.into_iter().map(String::from));
        opts.allowed_tools = allowed;
        opts.resume_session_id = resume_id.clone();
        opts.fork_session = fork && resume_id.is_some();

        let client = Client::spawn(opts).await.map_err(|e| secrets::redact(&format!("{e:#}"), &self.cwd).text)?;
        claude_models::save_models(&self.ports.providers.cfg().mu.claude, client.models());
        let handle = client.handle();
        self.claude = Some(ClaudeRuntime {
            client,
            handle,
            session_id: resume_id,
            model: want_model,
            effort,
            native_search,
            cwd: self.cwd.clone(),
            mode_name,
            command,
            config_dir,
            _prompt_file: prompt_file,
            init_verified: false,
            dispositions: HashMap::new(),
            pre_tool_agents: HashMap::new(),
            subagent_tools: HashMap::new(),
            inflight_cancels: HashMap::new(),
            last_usage: checkpoint.map(|c| c.usage).unwrap_or_default(),
            native_tasks: HashSet::new(),
        });
        self.read_claude_window();
        Ok(need_handoff)
    }

    /// Caches the running model's window without holding up the prompt; `refresh_model_meta` picks it up.
    fn read_claude_window(&self) {
        let Some(rt) = &self.claude else { return };
        let (handle, model) = (rt.handle.clone(), rt.model.clone());
        let cfg = self.ports.providers.cfg().mu.claude.clone();
        tokio::spawn(async move {
            if let Some(window) = handle.context_window().await {
                claude_models::save_window(&cfg, &model, window);
            }
        });
    }

    /// Asks Claude Code for the model's window when mu only has the default, so that a compaction is
    /// never decided on a guess.
    pub(super) async fn learn_claude_window(&mut self, cancel: &CancellationToken) {
        let cfg = self.ports.providers.cfg();
        let model = self.model.model.wire_id.clone();
        if !self.model.model.is_claude_code()
            || cfg.model_limits(&self.model.model.id).and_then(|l| l.context_window).is_some()
            || claude_models::window(&cfg.mu.claude, &model).is_some()
        {
            return;
        }
        let Ok((command, config_dir)) = self.resolve_claude_env() else { return };
        let window = tokio::select! {
            w = mu_claude::probe::context_window(&command, config_dir.as_deref(), &model) => w,
            () = cancel.cancelled() => None,
        };
        if let Some(window) = window {
            claude_models::save_window(&cfg.mu.claude, &model, window);
            self.refresh_model_meta();
        }
    }

    fn claude_message(&self, content: Vec<Block>, usage: Usage, stop_reason: StopReason) -> Message {
        Message::Assistant {
            content,
            api: self.model.model.api.as_str().into(),
            provider: self.model.model.provider.clone(),
            model: self.model.model.wire_id.clone(),
            usage,
            stop_reason,
            error_message: None,
            response_id: None,
            timestamp: now_ms(),
        }
    }

    fn flush_claude_reply(&mut self, reply: &mut ClaudeReply) {
        let blocks = reply.take(String::new());
        if !blocks.is_empty() {
            self.push(self.claude_message(blocks, Usage::default(), StopReason::ToolUse));
        }
    }

    fn finish_claude_search(&mut self, id: &str, mut out: ToolOutput) {
        let hits = self.redact_output(&mut out, false);
        self.log_redaction("tool:web_search", &hits);
        self.emit_result(id, WEB_SEARCH, &mut out, Instant::now());
        self.push_result_with_origin(id, WEB_SEARCH, &out, true);
    }

    fn close_claude_searches(&mut self, reply: &mut ClaudeReply, pending: &mut Vec<String>) {
        if !pending.is_empty() {
            self.flush_claude_reply(reply);
            for id in pending.drain(..) {
                self.finish_claude_search(&id, ToolOutput::err("Claude Code did not return a web search result."));
            }
        }
    }

    /// Only a rate limit yields control to the provider failover loop.
    pub(super) async fn run_claude_loop(&mut self, cancel: &CancellationToken) -> Result<Flow, String> {
        let mut estimate = live_cost::LiveCost::default();
        let result = self.claude_query(cancel, &mut estimate).await;
        estimate.clear(self.session.as_mut());
        result
    }

    async fn claude_query(
        &mut self,
        cancel: &CancellationToken,
        estimate: &mut live_cost::LiveCost,
    ) -> Result<Flow, String> {
        if self.run.may_use_mcp() {
            self.ports.plugins.list_missing_until(cancel).await;
        }
        if cancel.is_cancelled() {
            return Ok(Flow::Aborted);
        }

        let need_handoff = match self.ensure_claude_runtime(false, None).await {
            Ok(h) => h,
            Err(e) => {
                self.error(format!("error: {e}"));
                return Ok(Flow::Failed);
            }
        };

        let last_msg = match self.messages.runtime_prompt() {
            Some(m) => m,
            None => {
                self.error("error: no user prompt to send to Claude Code");
                return Ok(Flow::Failed);
            }
        };

        let session_id = self.claude.as_ref().and_then(|r| r.session_id.clone());
        let mut wire_msg = user_message_to_claude(last_msg, session_id.as_deref());
        if need_handoff && let Some(handoff) = self.build_claude_handoff(None) {
            self.notice("Continuing in a new Claude Code session with context from this transcript.");
            wire_msg = prepend_handoff(wire_msg, &handoff);
        }

        let mut handle = match self.claude.as_ref() {
            Some(r) => r.handle.clone(),
            None => return Ok(Flow::Failed),
        };
        if let Err(e) = handle.send_user(&wire_msg).await {
            self.error(format!("error: failed to send prompt to Claude Code: {e}"));
            self.shutdown_claude().await;
            return Ok(Flow::Failed);
        }

        let mut query_started = false;
        let mut interrupt_sent = false;
        let interrupt_for = |handle: ClientHandle| async move { handle.interrupt().await };
        let mut interrupt = std::pin::pin!(interrupt_for(handle.clone()));
        let mut acknowledged = false;
        let steer_notify = self.ports.inbox.borrow().steer_notify.clone();
        let mut reply = ClaudeReply::default();
        let mut seen_tool_ids: HashSet<String> = HashSet::new();
        let mut pending_searches = Vec::new();
        let mut emitted_any_delta = false;

        loop {
            // The control lane can overtake stdin. Wait for query activity before interrupting
            // for steering, and keep the new prompt queued until the old result arrives.
            interrupt_sent |= cancel.is_cancelled() || (query_started && !self.ports.inbox.borrow().steer.is_empty());

            let next_ev = {
                let Some(rt) = self.claude.as_mut() else {
                    return Ok(Flow::Failed);
                };
                tokio::select! {
                    biased;
                    // Keep draining stdout while waiting for the control response.
                    result = &mut interrupt, if interrupt_sent && !acknowledged => {
                        if let Err(e) = result {
                            self.close_claude_searches(&mut reply, &mut pending_searches);
                            let detail = secrets::redact(&e.to_string(), &self.cwd).text;
                            self.error(format!("error: failed to interrupt Claude Code: {detail}"));
                            self.shutdown_claude().await;
                            return Ok(if cancel.is_cancelled() { Flow::Aborted } else { Flow::Failed });
                        }
                        acknowledged = true;
                        continue;
                    }
                    _ = cancel.cancelled(), if !interrupt_sent => continue,
                    _ = steer_notify.notified(), if !interrupt_sent => continue,
                    ev = rt.client.recv() => ev,
                }
            };

            let Some(ev) = next_ev else {
                self.close_claude_searches(&mut reply, &mut pending_searches);
                self.shutdown_claude().await;
                self.error("error: Claude Code subprocess closed unexpectedly");
                return Ok(Flow::Failed);
            };

            if self.run.subagent
                && let Inbound::Event(frame) = &ev
                && let Some(session) = &mut self.session
            {
                estimate.observe(frame, session);
            }
            match ev {
                Inbound::Event(StreamFrame::SystemInit(init)) => {
                    query_started = true;
                    let mu_connected = init.mcp_servers.iter().any(|m| m.name == "mu" && m.status == "connected");
                    if let Some(rt) = self.claude.as_mut() {
                        if !init.session_id.is_empty() {
                            rt.session_id = Some(init.session_id);
                        }
                        rt.init_verified = mu_connected;
                    }
                    if !mu_connected {
                        self.error("error: Claude Code did not connect to mu's in-process MCP server");
                        self.shutdown_claude().await;
                        return Ok(Flow::Failed);
                    }
                }
                Inbound::Event(StreamFrame::StreamEvent { event, parent_tool_use_id: None }) => {
                    query_started = true;
                    match event.get("type").and_then(Value::as_str) {
                        Some("content_block_delta") => {
                            let delta = &event["delta"];
                            match delta.get("type").and_then(Value::as_str) {
                                Some("text_delta") => {
                                    if let Some(t) = delta.get("text").and_then(Value::as_str) {
                                        reply.text.push_str(t);
                                        emitted_any_delta = true;
                                        self.emit(AgentEvent::Text(t.to_string()));
                                    }
                                }
                                Some("thinking_delta") => {
                                    if let Some(t) = delta.get("thinking").and_then(Value::as_str) {
                                        reply.thinking.push_str(t);
                                        emitted_any_delta = true;
                                        self.emit(AgentEvent::Thinking(t.to_string()));
                                    }
                                }
                                _ => {}
                            }
                        }
                        Some("content_block_stop") if emitted_any_delta => {
                            self.emit(AgentEvent::BlockEnd);
                            emitted_any_delta = false;
                        }
                        _ => {}
                    }
                }
                Inbound::Event(StreamFrame::Assistant { message, parent_tool_use_id: None, .. }) => {
                    if let Some(content) = message.get("content").and_then(Value::as_array) {
                        for b in content {
                            match b.get("type").and_then(Value::as_str) {
                                Some("text") => {
                                    if let Some(t) = b.get("text").and_then(Value::as_str)
                                        && !t.is_empty()
                                    {
                                        reply.text.clear();
                                        reply.blocks.push(Block::Text { text: t.to_string() });
                                    }
                                }
                                Some("thinking") => {
                                    if let Some(t) = b.get("thinking").and_then(Value::as_str)
                                        && !t.is_empty()
                                    {
                                        reply.thinking.clear();
                                        reply.blocks.push(Block::Thinking {
                                            thinking: t.to_string(),
                                            thinking_signature: b
                                                .get("signature")
                                                .and_then(Value::as_str)
                                                .map(String::from),
                                            secs: None,
                                        });
                                    }
                                }
                                Some("tool_use") => {
                                    let id = b.get("id").and_then(Value::as_str).unwrap_or("").to_string();
                                    let raw_name = b.get("name").and_then(Value::as_str).unwrap_or("");
                                    // mu records its calls at execution, before their results, even if the CLI turn fails.
                                    if raw_name.starts_with(MCP_PREFIX) {
                                        continue;
                                    }
                                    let mut arguments = b.get("input").cloned().unwrap_or_else(|| json!({}));
                                    if !id.is_empty() && seen_tool_ids.insert(id.clone()) {
                                        let name = if raw_name == CLAUDE_WEB_SEARCH {
                                            self.lifecycle.tool_called();
                                            secrets::redact_json(&mut arguments, &self.cwd);
                                            self.emit_tool_start(&id, WEB_SEARCH, arguments.clone(), true);
                                            pending_searches.push(id.clone());
                                            WEB_SEARCH.into()
                                        } else {
                                            raw_name.into()
                                        };
                                        reply.blocks.push(Block::ToolCall { id, name, arguments });
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                }
                Inbound::Event(StreamFrame::User {
                    message,
                    search_urls,
                    parent_tool_use_id: None,
                    is_replay: false,
                    ..
                }) => {
                    if let Some(content) = message["content"].as_array() {
                        for b in content.iter().filter(|b| b["type"] == "tool_result") {
                            if let Some(id) = b["tool_use_id"].as_str()
                                && let Some(i) = pending_searches.iter().position(|p| p == id)
                            {
                                pending_searches.remove(i);
                                self.flush_claude_reply(&mut reply);
                                let out = claude_search_output(b);
                                if !out.is_error {
                                    for url in &search_urls {
                                        self.tools.permissions.note_search_result(url);
                                    }
                                }
                                self.finish_claude_search(id, out);
                            }
                        }
                    }
                }
                Inbound::Event(StreamFrame::TaskStarted(v)) => {
                    if let Some(tid) = v.get("task_id").and_then(Value::as_str) {
                        if let Some(rt) = self.claude.as_mut() {
                            rt.native_tasks.insert(tid.to_string());
                        }
                        let desc = v.get("description").and_then(Value::as_str).unwrap_or("native subagent");
                        self.notice(format!("Claude subagent started ({tid}): {desc}"));
                    }
                }
                Inbound::Event(StreamFrame::TaskNotification(v)) => {
                    if let Some(tid) = v.get("task_id").and_then(Value::as_str) {
                        if let Some(rt) = self.claude.as_mut() {
                            rt.native_tasks.remove(tid);
                        }
                        let status = v.get("status").and_then(Value::as_str).unwrap_or("done");
                        self.notice(format!("Claude subagent {tid}: {status}"));
                    }
                }
                Inbound::Event(StreamFrame::CompactBoundary(_)) => {
                    self.notice("Claude Code compacted its internal context window.");
                }
                Inbound::HostRequest(req) => {
                    if matches!(&req.kind, HostRequestKind::McpMessage { message, .. } if message["method"] == "tools/call")
                    {
                        if interrupt_sent {
                            let _ = handle.reply(&req.request_id, HostReply::Error("interrupted".into())).await;
                            continue;
                        }
                        self.flush_claude_reply(&mut reply);
                    }
                    self.handle_claude_host_request(req, &handle, cancel).await;
                }
                Inbound::HostCancel { request_id, .. } => {
                    if let Some(rt) = self.claude.as_mut()
                        && let Some(tok) = rt.inflight_cancels.remove(&format!("ctl:{request_id}"))
                    {
                        tok.cancel();
                    }
                }
                Inbound::Event(StreamFrame::Result(res)) => {
                    if emitted_any_delta {
                        self.emit(AgentEvent::BlockEnd);
                    }
                    self.close_claude_searches(&mut reply, &mut pending_searches);
                    let interrupted = interrupt_sent && res.subtype == "error_during_execution";
                    let result_text = res.result_text.clone().unwrap_or_default();
                    let is_auth_err = classify_auth_error(&result_text);
                    estimate.clear(self.session.as_mut());

                    let totals = extract_usage_totals(&res);
                    let usage_delta = if let Some(rt) = self.claude.as_mut() {
                        let prev = &rt.last_usage;
                        let mut delta = Usage {
                            input: totals.input.saturating_sub(prev.input),
                            output: totals.output.saturating_sub(prev.output),
                            cache_read: totals.cache_read.saturating_sub(prev.cache_read),
                            cache_write: totals.cache_write.saturating_sub(prev.cache_write),
                            ..Usage::default()
                        };
                        delta.cost.total = (totals.cost_usd - prev.cost_usd).max(0.0);
                        // Interrupted queries can omit some or all cumulative counters.
                        rt.last_usage = CumulativeUsage {
                            input: totals.input.max(prev.input),
                            output: totals.output.max(prev.output),
                            cache_read: totals.cache_read.max(prev.cache_read),
                            cache_write: totals.cache_write.max(prev.cache_write),
                            cost_usd: totals.cost_usd.max(prev.cost_usd),
                        };
                        delta
                    } else {
                        Usage::default()
                    };

                    if (res.is_error && !interrupted) || is_auth_err {
                        if usage_delta.cost.total > 0.0 {
                            let msg = self.claude_message(Vec::new(), usage_delta, StopReason::Error);
                            self.record_reply(msg, StopReason::Error);
                        }
                        let detail = if !result_text.is_empty() {
                            result_text
                        } else if !res.errors.is_empty() {
                            res.errors.join("; ")
                        } else {
                            format!("Claude Code returned error ({})", res.subtype)
                        };
                        let redacted = secrets::redact(&detail, &self.cwd).text;
                        if cancel.is_cancelled() {
                            return Ok(Flow::Aborted);
                        }
                        if !is_auth_err && self.model.chain.is_some() && claude_rate_limit(&detail) {
                            self.drop_claude();
                            return Err(redacted);
                        }
                        self.error(format!("error: {redacted}"));
                        return Ok(Flow::Failed);
                    }

                    let reply_blocks = reply.take(if interrupted { String::new() } else { result_text });
                    let stop =
                        if interrupted || cancel.is_cancelled() { StopReason::Aborted } else { StopReason::Stop };
                    if !reply_blocks.is_empty() || usage_delta.cost.total > 0.0 {
                        let msg = self.claude_message(reply_blocks, usage_delta, stop);
                        self.record_reply(msg, stop);
                    }

                    // Persist resumable checkpoint at settled boundary.
                    if !cancel.is_cancelled()
                        && let Some(rt) = self.claude.as_mut()
                    {
                        if let Some(sid) = res.session_id.filter(|s| !s.is_empty()) {
                            rt.session_id = Some(sid);
                        }
                        if let Some(sid) = rt.session_id.clone() {
                            let ck = ClaudeCheckpoint {
                                session_id: sid,
                                last_entry_id: self.messages.last_id().map(String::from),
                                command: rt.command.display().to_string(),
                                config_dir: rt.config_dir.as_ref().map(|p| p.display().to_string()),
                                epoch: rt.handle.epoch(),
                                usage: rt.last_usage.clone(),
                            };
                            if let Some(s) = self.session.as_mut()
                                && let Ok(v) = serde_json::to_value(&ck)
                            {
                                s.custom(CLAUDE_CHECKPOINT_TYPE, v);
                            }
                            self.claude_checkpoint = Some(ck);
                        }
                    }

                    if cancel.is_cancelled() {
                        return Ok(Flow::Aborted);
                    }
                    if self.ports.inbox.borrow().stop {
                        return Ok(Flow::Stopped);
                    }
                    // Deliver steering, finished background jobs, or `mu notify` notes that arrived as the turn ended.
                    let before = self.messages.len();
                    let steered = self.take_steer();
                    let delivered = self.take_jobs() | self.take_notify();
                    if steered || delivered {
                        let need_handoff = match self.ensure_claude_runtime(false, Some(before)).await {
                            Ok(h) => h,
                            Err(e) => {
                                self.error(format!("error: {e}"));
                                return Ok(Flow::Failed);
                            }
                        };
                        let Some(rt) = self.claude.as_ref() else { return Ok(Flow::Failed) };
                        handle = rt.handle.clone();
                        let sid = rt.session_id.clone();
                        for i in before..self.messages.len() {
                            let mut wire = user_message_to_claude(&self.messages[i], sid.as_deref());
                            if i == before
                                && need_handoff
                                && let Some(handoff) = self.build_claude_handoff(Some(before))
                            {
                                self.notice(
                                    "Continuing in a new Claude Code session with context from this transcript.",
                                );
                                wire = prepend_handoff(wire, &handoff);
                            }
                            if let Err(e) = handle.send_user(&wire).await {
                                self.error(format!("error: failed to send follow-up to Claude Code: {e}"));
                                self.shutdown_claude().await;
                                return Ok(Flow::Failed);
                            }
                        }
                        seen_tool_ids.clear();
                        emitted_any_delta = false;
                        query_started = false;
                        interrupt_sent = false;
                        interrupt.set(interrupt_for(handle.clone()));
                        acknowledged = false;
                        continue;
                    }
                    return Ok(Flow::Done);
                }
                Inbound::Exited { stderr_tail, .. } => {
                    self.close_claude_searches(&mut reply, &mut pending_searches);
                    self.claude = None;
                    if cancel.is_cancelled() {
                        return Ok(Flow::Aborted);
                    }
                    let msg = if stderr_tail.is_empty() {
                        "Claude Code exited unexpectedly".to_string()
                    } else {
                        format!("Claude Code exited: {}", secrets::redact(&stderr_tail, &self.cwd).text)
                    };
                    self.error(format!("error: {msg}"));
                    return Ok(Flow::Failed);
                }
                Inbound::Event(_) => {}
            }
        }
    }

    async fn handle_claude_host_request(
        &mut self,
        req: HostRequest,
        handle: &ClientHandle,
        cancel: &CancellationToken,
    ) {
        let req_id = req.request_id.clone();
        let reply = match req.kind {
            HostRequestKind::McpMessage { server_name, message } => {
                if server_name != "mu" {
                    HostReply::Error(format!("unknown mcp server `{server_name}`"))
                } else {
                    self.handle_claude_mcp(&req_id, message, cancel).await
                }
            }
            HostRequestKind::CanUseTool { tool_name, input, .. } => {
                if let Some(mu_name) = tool_name.strip_prefix(MCP_PREFIX) {
                    if mu_name != WEB_SEARCH && self.policy().permits(mu_name) {
                        HostReply::Success(json!({"behavior": "allow", "updatedInput": input}))
                    } else {
                        HostReply::Success(json!({
                            "behavior": "deny",
                            "message": format!("Tool `{mu_name}` is not permitted by mu policy")
                        }))
                    }
                } else if tool_name == CLAUDE_WEB_SEARCH && self.native_web_search() {
                    HostReply::Success(json!({"behavior": "allow", "updatedInput": input}))
                } else if tool_name == "Agent" || tool_name == "Task" {
                    let requested = input.get("subagent_type").and_then(Value::as_str).unwrap_or("");
                    let allowed = !self.run.subagent
                        && !requested.is_empty()
                        && self.ctx.agents.iter().any(|a| a.name == requested);
                    if allowed {
                        HostReply::Success(json!({"behavior": "allow", "updatedInput": input}))
                    } else {
                        HostReply::Success(json!({
                            "behavior": "deny",
                            "message": format!("Subagent `{requested}` is not in mu's configured agents")
                        }))
                    }
                } else {
                    HostReply::Success(json!({
                        "behavior": "deny",
                        "message": format!("Builtin tool `{tool_name}` is disabled by mu")
                    }))
                }
            }
            HostRequestKind::HookCallback { callback_id, tool_use_id, input } => {
                if let Some(rt) = self.claude.as_mut() {
                    if callback_id == "pre"
                        && let Some(tuid) = tool_use_id
                    {
                        let aid = input.get("agent_id").and_then(Value::as_str).map(String::from);
                        rt.pre_tool_agents.insert(tuid, aid);
                    } else if callback_id == "sub_stop"
                        && let Some(aid) = input.get("agent_id").and_then(Value::as_str)
                    {
                        rt.subagent_tools.remove(aid);
                    }
                }
                HostReply::Success(json!({}))
            }
            HostRequestKind::Unknown { subtype, .. } => {
                HostReply::Error(format!("unsupported control subtype `{subtype}`"))
            }
        };
        let _ = handle.reply(&req_id, reply).await;
    }

    async fn handle_claude_mcp(&mut self, control_id: &str, msg: Value, cancel: &CancellationToken) -> HostReply {
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let id = msg.get("id").cloned();
        let params = msg.get("params").cloned().unwrap_or(Value::Null);

        match method {
            "initialize" => {
                let version = if params["protocolVersion"].is_null() {
                    json!("2025-06-18")
                } else {
                    params["protocolVersion"].clone()
                };
                match id {
                    Some(id) => HostReply::Success(rpc_ok(
                        id,
                        json!({
                            "protocolVersion": version,
                            "capabilities": {"tools": {}},
                            "serverInfo": {"name": "mu", "version": env!("CARGO_PKG_VERSION")},
                        }),
                    )),
                    None => HostReply::Success(json!({"mcp_response": {"jsonrpc": "2.0", "result": {}}})),
                }
            }
            "tools/list" => {
                let tools: Vec<Value> = self
                    .cli_mcp_defs()
                    .into_iter()
                    .map(|d| json!({"name": d.name, "description": d.description, "inputSchema": d.schema}))
                    .collect();
                match id {
                    Some(id) => HostReply::Success(rpc_ok(id, json!({"tools": tools}))),
                    None => HostReply::Success(json!({"mcp_response": {"jsonrpc": "2.0", "result": {}}})),
                }
            }
            "tools/call" => {
                let Some(rpc_id) = id else {
                    return HostReply::Success(json!({"mcp_response": {"jsonrpc": "2.0", "result": {}}}));
                };
                let name = params.get("name").and_then(Value::as_str).unwrap_or("").to_string();
                let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
                let tool_use_id = params
                    .get("_meta")
                    .and_then(|m| m.get("claudecode/toolUseId"))
                    .and_then(Value::as_str)
                    .map(String::from)
                    .unwrap_or_else(|| format!("mcp-{}", rpc_key(&rpc_id)));

                // The CLI can call its MCP server even without a declaration in `tools/list`.
                if name == WEB_SEARCH {
                    let out = ToolOutput::err("MCP web_search is not available for this Claude Code call.");
                    return HostReply::Success(rpc_ok(rpc_id, tool_output_to_mcp(&out)));
                }
                let agent_id =
                    self.claude.as_ref().and_then(|rt| rt.pre_tool_agents.get(&tool_use_id)).cloned().flatten();

                // Return remembered disposition on replay without re-executing `Tools`.
                if let Some(cached) = self.claude.as_ref().and_then(|rt| rt.dispositions.get(&tool_use_id)).cloned() {
                    return HostReply::Success(rpc_ok(rpc_id, cached));
                }

                // Register cancellation token for `notifications/cancelled` and `control_cancel_request`.
                let call_cancel = cancel.child_token();
                let rpc_k = format!("rpc:{}", rpc_key(&rpc_id));
                let ctl_k = format!("ctl:{control_id}");
                if let Some(rt) = self.claude.as_mut() {
                    rt.inflight_cancels.insert(rpc_k.clone(), call_cancel.clone());
                    rt.inflight_cancels.insert(ctl_k.clone(), call_cancel.clone());
                }

                let out = if let Some(aid) = agent_id {
                    self.run_claude_subagent_tool(&aid, &tool_use_id, &name, args, &call_cancel).await
                } else {
                    let call = Block::ToolCall { id: tool_use_id.clone(), name: name.clone(), arguments: args.clone() };
                    self.push(self.claude_message(vec![call], Usage::default(), StopReason::ToolUse));
                    let (args, stop) = self.open_tool(&tool_use_id, &name, args).await;
                    let out = self.run_opened(&tool_use_id, &name, args, stop, None, &call_cancel).await;
                    self.push_result(&tool_use_id, &name, &out);
                    out
                };

                if let Some(rt) = self.claude.as_mut() {
                    rt.inflight_cancels.remove(&rpc_k);
                    rt.inflight_cancels.remove(&ctl_k);
                }

                let mcp_val = tool_output_to_mcp(&out);
                if let Some(rt) = self.claude.as_mut() {
                    rt.dispositions.insert(tool_use_id, mcp_val.clone());
                }
                HostReply::Success(rpc_ok(rpc_id, mcp_val))
            }
            "notifications/cancelled" => {
                let key = format!("rpc:{}", rpc_key(&params["requestId"]));
                if let Some(rt) = self.claude.as_mut()
                    && let Some(tok) = rt.inflight_cancels.remove(&key)
                {
                    tok.cancel();
                }
                HostReply::Success(json!({"mcp_response": {"jsonrpc": "2.0", "result": {}}}))
            }
            m if m.starts_with("notifications/") => {
                HostReply::Success(json!({"mcp_response": {"jsonrpc": "2.0", "result": {}}}))
            }
            other => match id {
                Some(id) => HostReply::Success(rpc_err(id, -32601, format!("method not found: {other}"))),
                None => HostReply::Success(json!({"mcp_response": {"jsonrpc": "2.0", "result": {}}})),
            },
        }
    }

    /// Execute a tool call attributed to a native Claude subagent using isolated per-agent `Tools`
    /// state while enforcing mu's policy, secret guard, and redaction.
    async fn run_claude_subagent_tool(
        &mut self,
        agent_id: &str,
        tool_use_id: &str,
        name: &str,
        args: Value,
        cancel: &CancellationToken,
    ) -> ToolOutput {
        if name == "archive" {
            return ToolOutput::err("Tool `archive` is not available to subagents.");
        }
        if name != "todo" {
            self.lifecycle.tool_called();
        }
        if let Err(e) = self.policy().check_call(name, &args).and_then(|()| secrets::guard(name, &args)) {
            return ToolOutput::err(e);
        }
        let verdict = self.verdict_for(name, &args).await;
        let (stop, _, command_secret) = self.settle_verdict(tool_use_id, name, &args, verdict, cancel).await;
        if let Some(o) = stop {
            return o;
        }
        let cwd = self.cwd.clone();
        let plugins = self.ports.plugins.clone();
        let ctx = ToolCtx {
            events: self.ports.events.clone(),
            cancel: cancel.clone(),
            call_id: tool_use_id.to_string(),
            mode: self.active_mode().cloned(),
            wait_interrupt: None,
            command_secret,
        };
        let mut out = if let Some(rt) = self.claude.as_mut() {
            let sub_tools = rt.subagent_tools.entry(agent_id.to_string()).or_insert_with(|| Tools::new(cwd, plugins));
            sub_tools.call(name, &args, &ctx).await
        } else {
            ToolOutput::err("Claude Code runtime unavailable")
        };
        let hits = self.redact_output(&mut out, true);
        self.log_redaction(&format!("subagent:{agent_id}:{name}"), &hits);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{agent_with, drain, tmp_dir};
    use mu_base::config::Configs;
    use mu_testutil::block_on_local as run;

    #[test]
    fn claude_prompt_places_workstation_after_dynamic_boundary() {
        let dir = tmp_dir();
        let ctx = Context::default();
        let plugin_ctx = BTreeMap::new();
        let input = PromptInput {
            model: "claude-code/sonnet",
            cwd: &dir,
            ctx: &ctx,
            mode: Some("Plan mode active"),
            subagent: false,
            ask: true,
            task: true,
            roles: &[],
            template: None,
            agent_prompt: None,
            plugin_ctx: &plugin_ctx,
            mcp_instructions: None,
            hashline: true,
            jobs: true,
            bash: true,
            shell_arm: false,
        };
        let p = prompt::system_prompt_claude(&input);
        let boundary = p.find(prompt::CLAUDE_DYNAMIC_BOUNDARY).expect("boundary marker");
        let workstation = p.find("<workstation>").expect("workstation block");
        let mode = p.find("Plan mode active").expect("mode block");
        assert!(workstation > boundary, "workstation must come after boundary");
        assert!(mode > boundary, "mode prompt must come after boundary");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn claude_limits_exclude_overload_and_tool_diagnostics() {
        assert!(claude_rate_limit("You've hit your weekly limit · resets Monday"));
        assert!(claude_rate_limit("API Error: 429 {\"type\":\"rate_limit_error\"}"));
        assert!(claude_rate_limit("rate_limit_error"));
        assert!(!claude_rate_limit("API Error: 529 overloaded_error"));
        assert!(!claude_rate_limit("tool failed: API Error: 429 from a different service"));
    }

    #[test]
    fn maps_account_and_model_windows_without_losing_precision() {
        let buckets = [
            usage::Bucket { window: "weekly".into(), model: None, used_percent: 54.6, resets_at: Some(2000) },
            usage::Bucket { window: "5h".into(), model: None, used_percent: 100.0, resets_at: Some(1500) },
            usage::Bucket { window: "weekly".into(), model: Some("Opus".into()), used_percent: 18.0, resets_at: None },
            usage::Bucket {
                window: "weekly".into(),
                model: Some("Sonnet".into()),
                used_percent: 22.0,
                resets_at: Some(900),
            },
        ];
        let windows = usage_windows(&buckets, 1000);
        let shown: Vec<_> = windows.iter().map(|w| (w.label.as_str(), w.used_percent, w.resets_in.as_secs())).collect();
        assert_eq!(shown, [("5h", 100.0, 500), ("7d", 54.6, 1000), ("7d Opus", 18.0, 0), ("7d Sonnet", 22.0, 0)]);
    }

    #[test]
    fn claude_quota_refreshes_without_a_turn_and_follows_the_runtime() {
        async fn wait_for_percent(events: &mut UnboundedReceiver<AgentEvent>, percent: f64) {
            tokio::time::timeout(Duration::from_secs(10), async {
                while let Some(event) = events.recv().await {
                    if let AgentEvent::Status(s) = event
                        && let Some(u) = s.usage
                        && u.windows.iter().any(|w| w.label == "5h" && w.used_percent == percent)
                    {
                        assert!(s.model_id.starts_with("claude-code/"));
                        assert!(s.subscription);
                        return;
                    }
                }
                panic!("the event channel closed");
            })
            .await
            .expect("the status driver reports the new Claude Code quota");
        }

        run(async {
            let dir = tmp_dir();
            let fake = dir.join("fake-claude");
            mu_testutil::write_executable(
                &fake,
                r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"request_id":"\([^"]*\)".*/\1/p')
  case "$line" in
    *'"subtype":"initialize"'*)
      printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s","response":{}}}\n' "$id"
      ;;
    *'"subtype":"get_usage"'*)
      IFS= read -r percent < "${CLAUDE_CONFIG_DIR:?}/percent" || exit 1
      if [ "$percent" = none ]; then
        printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s","response":{"rate_limits_available":false}}}\n' "$id"
        continue
      fi
      printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s","response":{"subscription_type":"pro","rate_limits_available":true,"rate_limits":{"five_hour":{"utilization":%s,"utilization_precise":%s,"resets_at":"2099-01-01T00:00:00Z"}}}}}\n' "$id" "$percent" "$percent"
      ;;
    *) exit 1 ;;
  esac
done
"#,
            );
            let percent_path = dir.join("percent");
            std::fs::write(&percent_path, "42\n").unwrap();
            let mut cfg = Configs::default();
            cfg.mu.claude.command = Some(fake.display().to_string());
            cfg.mu.claude.config_dir = Some(dir.clone());
            let (mut a, mut events) = agent_with(vec![], cfg);
            let (peeked, mut peeks) = unbounded_channel();
            {
                let mut quota = a.costs.quota.borrow_mut();
                quota.enabled = true;
                quota.set_peek(Rc::new(move || {
                    let _ = peeked.send(());
                    Box::pin(async { None })
                }));
            }
            a.install_claude_quota();
            a.set_model("claude-code-proxy/example");
            a.watch_quota();
            tokio::time::timeout(Duration::from_secs(10), peeks.recv())
                .await
                .expect("a similarly named gateway provider does not use Claude Code")
                .unwrap();

            a.set_model("claude-code/sonnet");
            wait_for_percent(&mut events, 42.0).await;
            a.set_model("claude-code/opus");
            assert_eq!(a.snapshot().usage.unwrap().windows[0].used_percent, 42.0);
            std::fs::write(&percent_path, "72\n").unwrap();
            a.refresh_status().await;
            wait_for_percent(&mut events, 72.0).await;
            assert!(a.messages.is_empty());

            a.set_model("claude-code-proxy/example");
            assert!(a.snapshot().usage.is_none());
            tokio::time::timeout(Duration::from_secs(10), peeks.recv())
                .await
                .expect("switching away resumes the gateway quota source")
                .unwrap();

            let mut saved = SessionFile::create(&a.cwd, None).unwrap();
            saved.model_change("claude-code/sonnet");
            let path = saved.path.clone();
            drop(saved);
            a.model.model = ModelSpec::unselected();
            a.sync_model_state();
            std::fs::write(&percent_path, "98\n").unwrap();
            assert!(a.load_session(&path).await);
            wait_for_percent(&mut events, 98.0).await;
            std::fs::write(&percent_path, "none\n").unwrap();
            a.refresh_status().await;
            mu_testutil::wait_until("no plan limits", || !a.snapshot().subscription).await;
            assert!(a.snapshot().usage.is_none());
            std::fs::remove_dir_all(dir).unwrap();
        });
    }

    #[test]
    fn failover_compatibility_rejects_claude_code_models() {
        let model = ModelSpec::claude_code("sonnet");
        assert!(turn::failover_compatibility(&model, &[], 0).is_err());
    }

    #[test]
    fn claude_turn_runs_mu_tool_gate_denies_builtins_caches_replay_and_tracks_delta_usage() {
        run(async {
            let dir = tmp_dir();
            std::fs::write(dir.join("sample.txt"), "hello from mu disk\n").expect("write sample");
            let log_file = dir.join("fake-claude.log");
            let fake_bin = dir.join("fake-claude");
            let script = format!(
                r#"#!/bin/sh
LOG="{log}"
TURN=0
case " $* " in *' --resume cli-sess-1 '*) TURN=3 ;; esac
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$LOG"
  case "$line" in
    *'"subtype":"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"request_id":"\([^"]*\)".*/\1/p')
      printf '{{"type":"control_response","response":{{"subtype":"success","request_id":"%s","response":{{"models":[{{"value":"haiku","displayName":"Haiku"}}]}}}}}}\n' "$id"
      ;;
    *'"type":"user"'*)
      TURN=$((TURN + 1))
      if [ "$TURN" -eq 1 ]; then
        printf '{{"type":"system","subtype":"init","session_id":"cli-sess-1","model":"claude-haiku","tools":["mcp__mu__read"],"mcp_servers":[{{"name":"mu","status":"connected","source":"sdk"}}]}}\n'
        printf '{{"type":"control_request","request_id":"deny_bash","request":{{"subtype":"can_use_tool","tool_name":"Bash","input":{{"command":"rm -rf /"}}}}}}\n'
        printf '{{"type":"control_request","request_id":"deny_agent","request":{{"subtype":"can_use_tool","tool_name":"Agent","input":{{"subagent_type":"rogue"}}}}}}\n'
        printf '{{"type":"control_request","request_id":"call_read_1","request":{{"subtype":"mcp_message","server_name":"mu","message":{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"read","arguments":{{"path":"sample.txt"}},"_meta":{{"claudecode/toolUseId":"tu_read_1"}}}}}}}}}}\n'
        printf '{{"type":"control_request","request_id":"call_read_replay","request":{{"subtype":"mcp_message","server_name":"mu","message":{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":"read","arguments":{{"path":"sample.txt"}},"_meta":{{"claudecode/toolUseId":"tu_read_1"}}}}}}}}}}\n'
      elif [ "$TURN" -eq 4 ]; then
        printf '{{"type":"result","subtype":"success","total_cost_usd":0.06,"session_id":"cli-sess-1","modelUsage":{{"haiku":{{"inputTokens":32,"outputTokens":18,"cacheCreationInputTokens":7}}}},"result":"resumed"}}\n'
      elif [ "$TURN" -eq 3 ]; then
        printf '{{"type":"result","subtype":"success","is_error":false,"num_turns":3,"total_cost_usd":0.04,"session_id":"cli-sess-1","result":""}}\n'
      else
        printf '{{"type":"stream_event","parent_tool_use_id":null,"event":{{"type":"content_block_delta","delta":{{"type":"text_delta","text":"second reply"}}}}}}\n'
        printf '{{"type":"result","subtype":"success","is_error":false,"num_turns":2,"total_cost_usd":0.03,"session_id":"cli-sess-1","modelUsage":{{"haiku":{{"inputTokens":30,"outputTokens":15,"cacheReadInputTokens":0,"cacheCreationInputTokens":0,"costUSD":0.03}}}},"result":"second reply"}}\n'
      fi
      ;;
    *'"request_id":"call_read_replay"'*)
      printf '{{"type":"stream_event","parent_tool_use_id":null,"event":{{"type":"content_block_delta","delta":{{"type":"text_delta","text":"first reply"}}}}}}\n'
      printf '{{"type":"result","subtype":"success","is_error":false,"num_turns":1,"total_cost_usd":0.01,"session_id":"cli-sess-1","modelUsage":{{"haiku":{{"inputTokens":10,"outputTokens":5,"cacheReadInputTokens":0,"cacheCreationInputTokens":0,"costUSD":0.01}}}},"result":"first reply"}}\n'
      ;;
  esac
done
"#,
                log = log_file.display()
            );
            mu_testutil::write_executable(&fake_bin, script);

            let mut cfg = Configs::default();
            cfg.mu.claude.enabled = true;
            cfg.mu.claude.command = Some(fake_bin.display().to_string());

            let (mut a, mut rx) = agent_with(vec![], cfg);
            a.cwd = dir.clone();
            a.tools = Tools::new(dir.clone(), a.ports.plugins.clone());
            a.model.model = ModelSpec::claude_code("haiku");

            // Turn 1: exercises tool gate, builtin deny, unknown agent deny, and replay disposition cache.
            a.turn(Some("read sample.txt".into())).await;
            let evs = drain(&mut rx);
            let tool_starts =
                evs.iter().filter(|e| matches!(e, AgentEvent::ToolStart { name, .. } if name == "read")).count();
            assert_eq!(tool_starts, 1, "replayed toolUseId must use cached disposition, not re-execute Tools");
            assert!((a.costs.cost.total - 0.01).abs() < 1e-9, "cost after turn 1: {}", a.costs.cost.total);
            assert_eq!(a.claude_checkpoint.as_ref().map(|c| c.session_id.as_str()), Some("cli-sess-1"));

            // Turn 2: reuses warm process and records only incremental cost delta (+0.02 -> 0.03 total).
            a.turn(Some("follow up".into())).await;
            assert!(
                (a.costs.cost.total - 0.03).abs() < 1e-9,
                "cumulative cost must not double-count: {}",
                a.costs.cost.total
            );

            let mut tree = mu_session::session::tree_cost::TreeCost::default();
            let path = a.session.as_ref().unwrap().path.clone();
            tree.poll(None, &[(path.clone(), true)]);
            assert!((tree.total() - 0.03).abs() < 1e-9, "parent sees {}", tree.total());

            a.turn(Some("empty reply".into())).await;
            tree.poll(None, &[(path, false)]);
            assert!((a.costs.cost.total - 0.04).abs() < 1e-9);
            assert!((tree.total() - 0.04).abs() < 1e-9, "parent sees {}", tree.total());

            // A cwd change forces --resume after a result with cost but no token counters.
            a.cwd = dir.join("moved");
            std::fs::create_dir(&a.cwd).unwrap();
            drain(&mut rx);
            a.turn(Some("after move".into())).await;
            assert!((a.costs.cost.total - 0.06).abs() < 1e-9, "session total: {}", a.costs.cost.total);
            let lines: Vec<_> = drain(&mut rx)
                .into_iter()
                .filter_map(|ev| match ev {
                    AgentEvent::UsageLine { text } => Some(text),
                    _ => None,
                })
                .collect();
            assert!(lines.iter().any(|line| line.ends_with("12 tok · $0.02 this turn")), "{lines:?}");

            let log = std::fs::read_to_string(&log_file).expect("read log");
            assert!(log.contains(r#""request_id":"deny_bash""#) && log.contains(r#""behavior":"deny""#));
            assert!(log.contains(r#""request_id":"deny_agent""#));
            assert!(log.contains("hello from mu disk"));

            a.shutdown_claude().await;
            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    /// An agent on a fake CLI that reports a 1M window, or 500k after a `set_model`.
    fn agent_with_reported_windows(dir: &Path) -> (Agent, UnboundedReceiver<AgentEvent>) {
        let fake = dir.join("fake-claude");
        mu_testutil::write_executable(
            &fake,
            r#"#!/bin/sh
WINDOW=1000000
printf '%s\n' "$@" > claude-args
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"request_id":"\([^"]*\)".*/\1/p')
  ok() { printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s","response":%s}}\n' "$id" "$1"; }
  case "$line" in
    *'"subtype":"initialize"'*) ok '{"models":[{"value":"opus","displayName":"Opus"}]}' ;;
    *'"subtype":"get_context_usage"'*) ok "{\"rawMaxTokens\":$WINDOW}" ;;
    *'"subtype":"set_model"'*) WINDOW=500000; ok '{}' ;;
    *'"type":"user"'*)
      printf '{"type":"result","subtype":"success","is_error":false,"num_turns":1,"total_cost_usd":0.01,"session_id":"s","result":"done"}\n' ;;
  esac
done
"#,
        );
        let mut cfg = Configs::default();
        cfg.mu.claude.command = Some(fake.display().to_string());
        let (mut a, rx) = agent_with(vec![], cfg);
        a.cwd = dir.to_path_buf();
        a.tools = Tools::new(dir.to_path_buf(), a.ports.plugins.clone());
        a.model.model = ModelSpec::claude_code("opus");
        (a, rx)
    }

    #[test]
    fn claude_web_search_flags_follow_tool_availability_without_a_plugin() {
        run(async {
            let dir = mu_testutil::tmp();
            let (mut a, _rx) = agent_with_reported_windows(&dir);
            a.tools.permissions.set_mode(PermissionMode::Ask);
            let cases = [
                (RunConfig::default(), true),
                (RunConfig { allow: Some(vec!["read".into()]), ..Default::default() }, false),
                (RunConfig { allow: Some(vec![WEB_SEARCH.into()]), ..Default::default() }, true),
                (RunConfig { excluded: vec![WEB_SEARCH], ..Default::default() }, false),
                (RunConfig::default(), true),
                (RunConfig { no_tools: true, ..Default::default() }, false),
            ];
            for (run, native) in cases {
                a.run = run;
                a.ensure_claude_runtime(false, None).await.unwrap();
                let args = std::fs::read_to_string(dir.join("claude-args")).unwrap();
                for flag in ["--tools", "--allowedTools"] {
                    let has_search = args
                        .lines()
                        .skip_while(|line| *line != flag)
                        .nth(1)
                        .is_some_and(|tools| tools.split(',').any(|name| name == CLAUDE_WEB_SEARCH));
                    assert_eq!(has_search, native, "{flag}: {args}");
                }
            }
            a.shutdown_claude().await;
        });
    }

    #[test]
    fn native_claude_search_replaces_mcp_search_and_respects_subagent_tools() {
        run(async {
            let (mut a, _rx) = agent_with(vec![], Configs::default());
            a.memo.base_defs.take();
            a.memo.base_defs.get_or_init(|| {
                vec![ToolDef { name: WEB_SEARCH.into(), description: "Search".into(), schema: json!({}) }]
            });
            let worker = context::builtin_agent("task").unwrap();
            let scout = context::builtin_agent("scout").unwrap();
            let restricted = context::builtin_agent("review-lead").unwrap();
            a.ctx = Rc::new(Context { agents: vec![worker, scout, restricted], ..Default::default() });

            assert!(a.tool_defs().iter().any(|d| d.name == WEB_SEARCH));
            assert!(!a.cli_mcp_defs().iter().any(|d| d.name == WEB_SEARCH));
            let defs = a.native_claude_agents(true).unwrap();
            let tools = |kind: &str| defs[kind]["tools"].as_array().unwrap();
            assert!(tools("task").iter().any(|name| name == CLAUDE_WEB_SEARCH));
            assert!(tools("scout").iter().any(|name| name == CLAUDE_WEB_SEARCH));
            assert!(!tools("review-lead").iter().any(|name| name == CLAUDE_WEB_SEARCH));
        });
    }

    #[test]
    fn claude_web_search_keeps_result_text_and_errors() {
        let out = claude_search_output(&json!({"content": [
            {"type": "text", "text": "First"}, {"type": "text", "text": "Second"}
        ]}));
        assert_eq!(out.text, "First\nSecond");
        assert!(!out.is_error);
        let out = claude_search_output(&json!({"content": "Search failed", "is_error": true}));
        assert_eq!(out.text, "Search failed");
        assert!(out.is_error);
    }

    #[test]
    fn a_started_or_switched_claude_model_reports_its_own_window() {
        run(async {
            let dir = tmp_dir();
            let (mut a, _rx) = agent_with_reported_windows(&dir);
            for (model, window) in [("opus", 1_000_000), ("haiku", 500_000)] {
                a.set_model(&format!("claude-code/{model}"));
                a.turn(Some("hi".into())).await;
                tokio::time::timeout(Duration::from_secs(30), async {
                    while a.snapshot().context_window != window {
                        tokio::task::yield_now().await;
                        a.refresh_model_meta();
                    }
                })
                .await
                .unwrap_or_else(|_| panic!("{model} never showed its window"));
            }
            assert_eq!(claude_models::models(&a.ports.providers.cfg().mu.claude)[0].value, "opus");
            a.shutdown_claude().await;
            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn claude_code_selector_effort_reaches_the_runtime() {
        run(async {
            let dir = mu_testutil::tmp();
            let (mut a, _rx) = agent_with_reported_windows(&dir);
            let args = || std::fs::read_to_string(dir.join("claude-args")).unwrap();
            a.set_model("claude-code/opus:high");
            a.ensure_claude_runtime(false, None).await.unwrap();
            let first = args();
            assert!(first.contains("--effort\nhigh\n"), "{first}");
            a.set_model("claude-code/opus");
            a.ensure_claude_runtime(false, None).await.unwrap();
            let second = args();
            assert!(!second.contains("--effort\n"), "{second}");
            a.shutdown_claude().await;
        });
    }

    /// The `--effort` of a runtime started for the agent's current settings.
    async fn started_effort(a: &mut Agent, dir: &Path) -> Option<String> {
        a.ensure_claude_runtime(false, None).await.unwrap();
        let args = std::fs::read_to_string(dir.join("claude-args")).unwrap();
        args.lines().skip_while(|l| *l != "--effort").nth(1).map(String::from)
    }

    #[test]
    fn a_named_thinking_level_beats_the_selector_and_survives_a_model_switch() {
        run(async {
            let dir = mu_testutil::tmp();
            let (mut a, _rx) = agent_with_reported_windows(&dir);
            a.set_model("claude-code/opus:high");
            a.set_thinking(Thinking::Low);
            assert_eq!(started_effort(&mut a, &dir).await.as_deref(), Some("low"));
            a.set_model("claude-code/opus");
            assert_eq!(started_effort(&mut a, &dir).await.as_deref(), Some("low"));
            a.shutdown_claude().await;
        });
    }

    #[test]
    fn leaving_a_mode_restores_who_named_the_level() {
        run(async {
            let dir = mu_testutil::tmp();
            let (mut a, _rx) = agent_with_reported_windows(&dir);
            a.enter_mode("plan", false).await;
            a.set_thinking(Thinking::High);
            assert_eq!(started_effort(&mut a, &dir).await.as_deref(), Some("high"));
            a.exit_mode();
            assert_eq!(started_effort(&mut a, &dir).await, None);
            a.shutdown_claude().await;
        });
    }

    #[test]
    fn a_resumed_session_replaces_the_effort_with_its_own() {
        run(async {
            for named in [None, Some(Thinking::Low)] {
                let dir = mu_testutil::tmp();
                let path = {
                    let (mut a, _rx) = agent_with_reported_windows(&dir);
                    a.ensure_session().await;
                    a.set_model("claude-code/opus");
                    if let Some(level) = named {
                        a.set_thinking(level);
                    }
                    a.session.as_ref().unwrap().path.clone()
                };
                let (mut b, _rx) = agent_with_reported_windows(&dir);
                b.set_model("claude-code/opus:high");
                assert!(b.load_session(&path).await);
                assert_eq!(started_effort(&mut b, &dir).await.as_deref(), named.map(Thinking::as_str));
                b.shutdown_claude().await;
            }
        });
    }

    #[test]
    fn a_first_use_compacts_by_the_reported_window_not_the_default() {
        run(async {
            for (limit, compacted) in [(None, false), (Some(200_000), true)] {
                let dir = tmp_dir();
                let (mut a, _rx) = agent_with_reported_windows(&dir);
                if let Some(n) = limit {
                    let mut cfg =
                        Configs::from_models_toml(&format!("[models.\"claude-code/opus\"]\ncontext_window = {n}\n"));
                    cfg.mu.claude = a.ports.providers.cfg().mu.claude.clone();
                    a.ports.providers.set_cfg(std::rc::Rc::new(cfg));
                }
                a.ensure_session().await;
                for _ in 0..5 {
                    a.push(Message::user(&"word ".repeat(40_000)));
                }
                a.turn(Some("hi".into())).await;
                assert_eq!(a.compaction.state.is_some(), compacted, "models.toml window {limit:?}");
                a.shutdown_claude().await;
                let _ = std::fs::remove_dir_all(&dir);
            }
        });
    }

    #[test]
    fn claude_turn_persists_assistant_text_between_tool_calls_in_order() {
        run(async {
            let dir = tmp_dir();
            std::fs::write(dir.join("sample.txt"), "hello\n").expect("write sample");
            let fake_bin = dir.join("fake-claude");
            let script = r#"#!/bin/sh
delta() {
  printf '{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"%s"}}}\n' "$1"
  printf '{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_stop"}}\n'
}
say() {
  delta "$1"
  printf '{"type":"assistant","parent_tool_use_id":null,"session_id":"cli-order","message":{"role":"assistant","content":[{"type":"text","text":"%s"}]}}\n' "$1"
}
read_call() {
  printf '{"type":"assistant","parent_tool_use_id":null,"session_id":"cli-order","message":{"role":"assistant","content":[{"type":"tool_use","id":"%s","name":"mcp__mu__read","input":{"path":"sample.txt"}}]}}\n' "$1"
  printf '{"type":"control_request","request_id":"call_%s","request":{"subtype":"mcp_message","server_name":"mu","message":{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"read","arguments":{"path":"sample.txt"},"_meta":{"claudecode/toolUseId":"%s"}}}}}\n' "$1" "$1"
}
while IFS= read -r line; do
  case "$line" in
    *'"subtype":"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"request_id":"\([^"]*\)".*/\1/p')
      printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s","response":{}}}\n' "$id"
      ;;
    *'"type":"user"'*)
      # Title requests run in their own process and carry no uuid.
      case "$line" in *'"uuid"'*) ;; *) continue ;; esac
      printf '{"type":"system","subtype":"init","session_id":"cli-order","model":"claude-haiku","tools":["mcp__mu__read"],"mcp_servers":[{"name":"mu","status":"connected","source":"sdk"}]}\n'
      read_call tu_1
      ;;
    *'"request_id":"call_tu_1"'*)
      say "between calls"
      read_call tu_2
      ;;
    *'"request_id":"call_tu_2"'*)
      printf '%s\n' '{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"tu_search","name":"WebSearch","input":{"query":"rust"}}]}}'
      printf '%s\n' '{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"tu_search","content":"Links: [{\"url\":\"https://rust-lang.org\"}]"}]}}'
      say "final answer"
      printf '{"type":"result","subtype":"success","is_error":false,"num_turns":3,"total_cost_usd":0.01,"session_id":"cli-order","result":"final answer"}\n'
      ;;
  esac
done
"#;
            mu_testutil::write_executable(&fake_bin, script);

            let mut cfg = Configs::default();
            cfg.mu.claude.enabled = true;
            cfg.mu.claude.command = Some(fake_bin.display().to_string());

            let (mut a, _rx) = agent_with(vec![], cfg);
            a.cwd = dir.clone();
            a.tools = Tools::new(dir.clone(), a.ports.plugins.clone());
            a.model.model = ModelSpec::claude_code("haiku");
            a.turn(Some("read twice then search".into())).await;

            let file = std::fs::read_to_string(&a.session.as_ref().unwrap().path).unwrap();
            let saved: Vec<String> = file
                .lines()
                .map(|line| serde_json::from_str::<Value>(line).unwrap())
                .filter(|entry| entry["type"] == "message")
                .flat_map(|entry| {
                    let message = &entry["message"];
                    match message["role"].as_str().unwrap() {
                        "assistant" => message["content"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|b| match b["type"].as_str().unwrap() {
                                "text" => format!("text:{}", b["text"].as_str().unwrap()),
                                "toolCall" => format!("call:{}", b["id"].as_str().unwrap()),
                                other => other.to_string(),
                            })
                            .collect(),
                        "toolResult" => vec![format!("result:{}", message["toolCallId"].as_str().unwrap())],
                        role => vec![role.to_string()],
                    }
                })
                .collect();
            assert_eq!(
                saved,
                [
                    "user",
                    "call:tu_1",
                    "result:tu_1",
                    "text:between calls",
                    "call:tu_2",
                    "result:tu_2",
                    "call:tu_search",
                    "result:tu_search",
                    "text:final answer",
                ]
            );

            a.shutdown_claude().await;
            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn claude_runtime_survives_switching_back_and_ends_when_another_model_is_sent_to() {
        run(async {
            let dir = tmp_dir();
            let log_file = dir.join("turns.log");
            let fake_bin = dir.join("fake-claude");
            let script = format!(
                r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"subtype":"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"request_id":"\([^"]*\)".*/\1/p')
      printf '{{"type":"control_response","response":{{"subtype":"success","request_id":"%s","response":{{}}}}}}\n' "$id"
      ;;
    *'"type":"user"'*)
      # Title requests run in their own process and carry no uuid.
      case "$line" in *'"uuid"'*) echo $$ >> "{log}" ;; esac
      printf '{{"type":"system","subtype":"init","session_id":"cli-switch","model":"claude-haiku","tools":[],"mcp_servers":[{{"name":"mu","status":"connected","source":"sdk"}}]}}\n'
      printf '{{"type":"result","subtype":"success","is_error":false,"num_turns":1,"total_cost_usd":0.01,"session_id":"cli-switch","result":"ok"}}\n'
      ;;
  esac
done
"#,
                log = log_file.display()
            );
            mu_testutil::write_executable(&fake_bin, script);

            let mut cfg = Configs::default();
            cfg.mu.claude.enabled = true;
            cfg.mu.claude.command = Some(fake_bin.display().to_string());
            let reply = crate::testing::assistant(vec![Block::text("done")], StopReason::Stop);
            let (mut a, _rx) = agent_with(vec![Ok(reply.clone()), Ok(reply.clone()), Ok(reply)], cfg);
            a.cwd = dir.clone();
            a.tools = Tools::new(dir.clone(), a.ports.plugins.clone());
            a.set_model("claude-code/haiku");
            a.turn(Some("one".into())).await;

            a.set_model("anthropic/other");
            assert_eq!(a.snapshot().model_id, "anthropic/other", "the choice shows at once");
            assert!(a.claude.is_some(), "nothing was sent to the other model yet");
            a.set_model("claude-code/haiku");
            a.turn(Some("two".into())).await;
            let log = std::fs::read_to_string(&log_file).unwrap();
            let pids: Vec<_> = log.lines().collect();
            assert_eq!(pids.len(), 2, "{log}");
            assert_eq!(pids[0], pids[1], "switching back keeps the process");

            a.set_model("anthropic/other");
            a.turn(Some("three".into())).await;
            assert!(a.claude.is_none(), "a request to another model ends the runtime");

            a.set_model("claude-code/haiku");
            a.turn(Some("four".into())).await;
            a.set_model("anthropic/other");
            a.apply_compaction("summary".into(), 1, None, 0);
            assert!(a.claude.is_none(), "a kept runtime holds the uncompacted history");
            assert!(a.claude_checkpoint.is_none());
            let _ = std::fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn claude_mid_turn_steer_interrupts_before_sending_the_next_prompt() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let local = tokio::task::LocalSet::new();
        local.block_on(&rt, async {
            let dir = std::env::temp_dir().join(format!("mu-claude-steer-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            let fake_bin = dir.join("fake-claude.sh");
            let script = r#"#!/bin/sh
TURN=0
while IFS= read -r line; do
  case "$line" in
    *'"subtype":"initialize"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"request_id":"\([^"]*\)".*/\1/p')
      printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s","response":{"models":[{"value":"haiku","displayName":"Haiku"}]}}}\n' "$id"
      ;;
    *'"type":"user"'*)
      TURN=$((TURN + 1))
      if [ "$TURN" -eq 1 ]; then
        printf '{"type":"result","subtype":"success","total_cost_usd":0.005,"session_id":"cli-steer-1","result":"ready"}\n'
      elif [ "$TURN" -eq 2 ] || [ "$TURN" -eq 4 ]; then
        printf '{"type":"system","subtype":"init","session_id":"cli-steer-1","model":"claude-haiku","tools":[],"mcp_servers":[{"name":"mu","status":"connected","source":"sdk"}]}\n'
        printf '{"type":"assistant","parent_tool_use_id":null,"message":{"role":"assistant","content":[{"type":"thinking","thinking":"planning"}]}}\n'
        printf '{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"working"}}}\n'
      else
        [ "$INTERRUPTED" = yes ] || exit 1
        if [ "$TURN" -eq 5 ]; then
          case "$line" in *'"content":"cancel me"'*) ;; *) exit 1 ;; esac
        fi
        printf '{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"steered"}}}\n'
        printf '{"type":"result","subtype":"success","is_error":false,"num_turns":1,"total_cost_usd":0.01,"session_id":"cli-steer-1","result":"steered"}\n'
      fi
      ;;
    *'"subtype":"interrupt"'*)
      id=$(printf '%s' "$line" | sed -n 's/.*"request_id":"\([^"]*\)".*/\1/p')
      printf '{"type":"control_request","request_id":"stale","request":{"subtype":"mcp_message","server_name":"mu","message":{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"read","arguments":{"path":"sample.txt"}}}}}\n'
      ;;
    *'"request_id":"stale"'*)
      case "$line" in *'"subtype":"error"'*) INTERRUPTED=yes ;; *) exit 1 ;; esac
      printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s","response":{}}}\n' "$id"
      printf '{"type":"result","subtype":"error_during_execution","is_error":true,"num_turns":1,"session_id":"cli-steer-1"}\n'
      ;;
  esac
done
"#;
            mu_testutil::write_executable(&fake_bin, script);

            let mut cfg = Configs::default();
            cfg.mu.claude.enabled = true;
            cfg.mu.claude.command = Some(fake_bin.display().to_string());

            let (mut a, mut rx) = agent_with(vec![], cfg);
            a.cwd = dir.clone();
            a.tools = Tools::new(dir.clone(), a.ports.plugins.clone());
            a.model.model = ModelSpec::claude_code("haiku");

            let inbox = a.ports.inbox.clone();
            let events = a.ports.events.clone();
            a.turn(Some("prepare".into())).await;
            drain(&mut rx);
            let (tx, mut cmd_rx) = tokio::sync::mpsc::unbounded_channel();
            let turn_fut = a.turn(Some("start".into()));
            let feeder = async {
                // Wait until the first text delta arrives, then send a mid-turn steer while the fake CLI is silent.
                while let Some(ev) = rx.recv().await {
                    let is_working = matches!(&ev, AgentEvent::Text(t) if t == "working");
                    let _ = tx.send(ev);
                    if is_working {
                        let _ = super::inbox::inbox_cmd(
                            Command::Steer("feel free to clone it in this dir".into()),
                            None,
                            &inbox,
                            &events,
                        );
                        break;
                    }
                }
                while let Some(ev) = rx.recv().await {
                    let done = matches!(ev, AgentEvent::TurnEnd { .. });
                    let _ = tx.send(ev);
                    if done {
                        break;
                    }
                }
            };
            tokio::join!(turn_fut, feeder);
            let mut evs = Vec::new();
            while let Ok(ev) = cmd_rx.try_recv() {
                evs.push(ev);
            }

            assert!(evs.iter().any(|ev| matches!(ev, AgentEvent::Text(t) if t == "steered")));
            let transcript: Vec<_> = a.messages.iter().filter_map(|m| match m {
                Message::User { content, .. } | Message::Assistant { content, .. } => Some(text_of(content)),
                _ => None,
            }).collect();
            assert_eq!(transcript, ["prepare", "ready", "start", "working", "feel free to clone it in this dir", "steered"]);
            assert!((a.costs.cost.total - 0.01).abs() < 1e-9);
            let queues: Vec<_> = evs
                .iter()
                .filter_map(|e| match e {
                    AgentEvent::Queue(q) => Some(q.steer.iter().map(|i| i.text.as_str()).collect::<Vec<_>>()),
                    _ => None,
                })
                .collect();
            assert_eq!(
                queues,
                vec![vec!["feel free to clone it in this dir"], vec![]],
                "mid-turn steer must publish non-empty queue then clear it on delivery"
            );
            assert!(
                evs.iter()
                    .any(|e| matches!(e, AgentEvent::UserPrompt { text, .. } if text == "feel free to clone it in this dir")),
                "mid-turn steer must emit UserPrompt for the transcript"
            );

            let cancel = async {
                while let Some(ev) = rx.recv().await {
                    if matches!(ev, AgentEvent::Text(t) if t == "working") {
                        let _ = super::inbox::inbox_cmd(Command::Cancel, None, &inbox, &events);
                        break;
                    }
                }
            };
            tokio::join!(a.turn(Some("cancel me".into())), cancel);
            assert!(matches!(a.messages.last(), Some(Message::Assistant { stop_reason: StopReason::Aborted, .. })));
            a.retry().await;
            assert!(matches!(a.messages.last(), Some(Message::Assistant { content, .. }) if text_of(content) == "steered"));

            a.shutdown_claude().await;
            let _ = std::fs::remove_dir_all(&dir);
        });
    }
}
