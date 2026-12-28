use super::autocompact::{self, Idle};
use super::{Agent, inbox, secrets};
use mu_base::config::Threshold;
use mu_base::events::AgentEvent;
use mu_base::message::{Block, Message, UserInput, is_dismissal, is_injected, text_of};
use mu_base::models::ModelSpec;
use mu_provider::provider::client::Providers;
use mu_provider::provider::overflows;
use mu_provider::provider::types::ProviderError;
use mu_session::session::format::CompactionState;
use mu_tools::plugin::host::PluginHost;
use serde_json::json;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const SUMMARY_PROMPT: &str = include_str!("../prompts/compaction-summary.md");
const SYSTEM_PROMPT: &str = include_str!("../prompts/summarization-system.md");
const CONTEXT_TEMPLATE: &str = include_str!("../prompts/compaction-summary-context.md");
const KEEP_TOKENS: u64 = 20_000;
const SUMMARY_MAX_TOKENS: u32 = 13_107;
const TOOL_RESULT_CHARS: usize = 2000;

/// The summary input may fill 60% of the summarizer's window (about 4 chars per token).
fn summary_input_chars(window: u32) -> usize {
    (window as usize).saturating_mul(4) * 6 / 10
}

/// Smallest input worth retrying after the provider rejects a summary request as too long:
/// 16k tokens, or an eighth of a small window but at least 1k.
fn min_summary_input_chars(window: u32) -> usize {
    (window as usize / 8).clamp(1_024, 16_384) * 4
}

const TITLE_SYSTEM: &str = "Write a 3–7 word title for a coding session that starts with the user request below. Reply with only <title>…</title>.";

/// Exact key, else the longest `*`-suffixed prefix, matched against `provider/model`.
fn lookup(th: &BTreeMap<String, Threshold>, id: &str) -> Option<Threshold> {
    if let Some(t) = th.get(id) {
        return Some(*t);
    }
    th.iter()
        .filter_map(|(k, v)| k.strip_suffix('*').filter(|p| id.starts_with(p)).map(|p| (p.len(), *v)))
        .max_by_key(|(n, _)| *n)
        .map(|(_, v)| v)
}

/// Effective window and compaction threshold in tokens.
pub(crate) fn window_and_threshold(window: u32, th: Option<Threshold>) -> (u64, u64) {
    let mut w = window as u64;
    let mut fixed = None;
    match th {
        Some(Threshold::Window(v)) => w = w.min(v as u64),
        Some(Threshold::Percent(p)) => fixed = Some(w * p as u64 / 100),
        Some(Threshold::Fixed(n)) => fixed = Some(n as u64),
        None => {}
    }
    // Large windows keep a reserve of max(15%, 16384); small ones fall back to 85% (capped at 16384)
    // so the result never drops as the window grows.
    let reserve = w * 15 / 100;
    let default = w.saturating_sub(reserve.max(16384)).max((w - reserve).min(16384));
    (w, fixed.unwrap_or(default))
}

/// Tokens of tail a compaction keeps: `KEEP_TOKENS`, but at most half the threshold so the context ends under it.
fn keep_tokens(threshold: u64) -> u64 {
    KEEP_TOKENS.min(threshold / 2)
}

/// Index of the first kept message: the smallest user/assistant index whose suffix fits `keep` tokens,
/// but never past the last user/assistant message.
pub(crate) fn cut_point(messages: &[Message], target: &ModelSpec, keep: u64) -> usize {
    let Some(last) = messages.iter().rposition(|m| !matches!(m, Message::ToolResult { .. })) else { return 0 };
    let mut sum = 0;
    let mut chosen = last;
    for i in (0..messages.len()).rev() {
        sum += messages[i].estimate_tokens(target);
        if sum > keep {
            break;
        }
        if !matches!(messages[i], Message::ToolResult { .. }) {
            chosen = i;
        }
    }
    chosen.min(last)
}

/// Keeps the head and tail of `t` when it is longer than `max` chars, with an elision marker between.
pub(crate) fn cap_chars(t: &str, max: usize) -> String {
    let n = t.chars().count();
    if n <= max {
        return t.to_string();
    }
    let head = max / 2;
    let tail = max - head;
    let h: String = t.chars().take(head).collect();
    let l: String = t.chars().skip(n - tail).collect();
    format!("{h}\n[… {} chars elided …]\n{l}", n - max)
}

fn serialize_one(m: &Message) -> Vec<String> {
    let mut out = Vec::new();
    match m {
        Message::User { content, .. } => {
            // What the user wrote is kept whole (the chunker still bounds it); only mu's own notices are capped.
            let t = text_of(content);
            let t = if is_injected(&t) { cap_chars(&t, TOOL_RESULT_CHARS) } else { t };
            out.push(format!("[User]: {t}"));
        }
        Message::Assistant { content, .. } => {
            let t = text_of(content);
            if !t.is_empty() {
                out.push(format!("[Assistant]: {t}"));
            }
            for b in content {
                if let Block::ToolCall { name, arguments, .. } = b {
                    out.push(format!(
                        "[Assistant tool call]: {name} {}",
                        cap_chars(&arguments.to_string(), TOOL_RESULT_CHARS)
                    ));
                }
            }
        }
        Message::ToolResult { tool_name, content, is_error, .. } => {
            let t = cap_chars(&text_of(content), TOOL_RESULT_CHARS);
            out.push(format!("[Tool result {tool_name}{}]: {t}", if *is_error { " (error)" } else { "" }));
        }
    }
    out
}

fn serialize(messages: &[Message]) -> Vec<String> {
    messages.iter().flat_map(serialize_one).collect()
}

/// Returns the next chunk and the remainder, including a byte offset into its first part.
fn next_chunk(
    mut parts: &[String],
    mut offset: usize,
    max_chars: usize,
    split_oversized: bool,
) -> (String, &[String], usize) {
    let mut cur = String::new();
    let mut chars = 0;
    while let Some((part, rest)) = parts.split_first() {
        let text = &part[offset..];
        let sep = if cur.is_empty() { "" } else { "\n\n" };
        let Some(available) = max_chars.checked_sub(chars + sep.len()) else { break };
        if let Some((at, _)) = text.char_indices().nth(available) {
            if !cur.is_empty() {
                break;
            }
            if split_oversized {
                cur.push_str(&text[..at]);
                return (cur, parts, offset + at);
            }
            return (cap_chars(text, max_chars), rest, 0);
        }
        cur.push_str(sep);
        cur.push_str(text);
        chars += sep.len() + text.chars().count();
        parts = rest;
        offset = 0;
    }
    (cur, parts, offset)
}

pub(crate) fn summary_prompt(serialized: &str, prev: Option<&str>, focus: Option<&str>, extra: &[String]) -> String {
    let mut p = format!("<conversation>\n{serialized}\n</conversation>\n\n");
    if let Some(prev) = prev {
        p.push_str(&format!("<previous-summary>\n{prev}\n</previous-summary>\n\n"));
    }
    p.push_str(SUMMARY_PROMPT.trim_end());
    if let Some(f) = focus.filter(|f| !f.trim().is_empty()) {
        p.push_str(&format!("\n\nAdditional focus: {f}"));
    }
    if !extra.is_empty() {
        p.push_str(&format!("\n\n<additional-context>\n{}\n</additional-context>", extra.join("\n\n")));
    }
    p
}

pub(crate) fn context_message(summary: &str) -> Message {
    Message::user(&CONTEXT_TEMPLATE.replace("{{summary}}", summary))
}

fn extract_title(s: &str) -> Option<String> {
    let t = s.split_once("<title>")?.1.split("</title>").next()?.trim();
    (!t.is_empty() && !t.eq_ignore_ascii_case("none")).then(|| t.chars().take(100).collect())
}

fn idle_notice(tokens: u64) -> String {
    format!("idle: compacting the {}k token context", tokens / 1000)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CompactMode {
    Auto,
    Manual,
}

enum Summarizer {
    Provider {
        providers: Rc<Providers>,
        model_id: String,
        session_id: String,
    },
    Claude {
        command: PathBuf,
        config_dir: Option<PathBuf>,
        cwd: PathBuf,
        model_wire_id: String,
    },
    Antigravity {
        command: PathBuf,
        gemini_dir: Option<PathBuf>,
        app_data_dir: Option<String>,
        cwd: PathBuf,
        model: String,
    },
}

/// An external runtime reports errors as text only.
fn classify_text(msg: String) -> ProviderError {
    if overflows(&msg) { ProviderError::Overflow(msg) } else { ProviderError::Fatal(msg) }
}

impl Summarizer {
    async fn complete(&self, prompt: &str, cancel: &CancellationToken) -> Result<String, ProviderError> {
        match self {
            Self::Provider { providers, model_id, session_id } => providers
                .complete(model_id, SYSTEM_PROMPT, prompt, SUMMARY_MAX_TOKENS, Some(session_id), cancel)
                .await
                .map_err(|e| e.downcast::<ProviderError>().unwrap_or_else(|e| ProviderError::Fatal(e.to_string()))),
            Self::Claude { command, config_dir, cwd, model_wire_id } => mu_claude::complete_once(
                command,
                cwd,
                config_dir.as_deref(),
                model_wire_id,
                Some(SYSTEM_PROMPT),
                prompt,
                Duration::from_secs(60),
            )
            .await
            .map_err(|e| classify_text(secrets::redact(&format!("{e:#}"), cwd).text)),
            Self::Antigravity { command, gemini_dir, app_data_dir, cwd, model } => {
                let mut opts = mu_antigravity::SpawnOpts::new(command.clone(), cwd.clone());
                opts.gemini_dir = gemini_dir.clone();
                opts.app_data_dir = app_data_dir.clone();
                opts.init_timeout = Duration::from_secs(30);
                opts.request_timeout = Duration::from_secs(120);
                let (text, _res) =
                    mu_antigravity::complete_once(opts, Some(model), Some(SYSTEM_PROMPT), prompt, cancel.clone())
                        .await
                        .map_err(|e| classify_text(e.to_string()))?;
                Ok(text)
            }
        }
    }
}

/// Folds `parts` into one summary, a window-sized chunk at a time. A chunk the provider rejects as
/// too long is halved and sent again, down to `min_summary_input_chars`.
async fn summarize_chunks(
    summarizer: &Summarizer,
    plugins: &PluginHost,
    mut parts: &[String],
    window: u32,
    mut prev: Option<String>,
    focus: Option<&str>,
    cancel: &CancellationToken,
) -> Result<String, String> {
    let extra: Vec<String> = plugins
        .hook("pre_compaction", json!({}))
        .await
        .into_iter()
        .filter_map(|(_, v)| v["context"].as_str().filter(|c| !c.is_empty()).map(String::from))
        .collect();
    let floor = min_summary_input_chars(window);
    let initial_budget = summary_input_chars(window);
    let mut budget = initial_budget;
    let mut offset = 0;
    loop {
        // Retry with smaller chunks, not less history.
        let (chunk, rest, next_offset) = next_chunk(parts, offset, budget, budget < initial_budget);
        let prompt = summary_prompt(&chunk, prev.as_deref(), focus, &extra);
        let summary = match summarizer.complete(&prompt, cancel).await {
            Ok(s) if !s.trim().is_empty() => s.trim().to_string(),
            Ok(_) => return Err("empty summary".into()),
            Err(ProviderError::Overflow(e)) => {
                // `min`: the elision marker can make a capped chunk a little longer than `budget`.
                let sent = chunk.chars().count().min(budget);
                if sent <= floor {
                    return Err(format!("summary request still overflows at the smallest input: {e}"));
                }
                budget = (sent / 2).max(floor);
                continue;
            }
            Err(e) => return Err(e.to_string()),
        };
        parts = rest;
        offset = next_offset;
        if parts.is_empty() {
            return Ok(summary);
        }
        prev = Some(summary);
    }
}

/// An in-flight background autocompaction scheduled while foreground tool calls or waits run.
pub(super) struct BgCompaction {
    at_ms: i64,
    cut: usize,
    first_kept: Option<String>,
    before: u64,
    started: Rc<Cell<bool>>,
    cancel: CancellationToken,
    handle: tokio::task::JoinHandle<Result<String, String>>,
}

impl Drop for BgCompaction {
    // Aborted, not just cancelled: a discarded task must not report an outcome that is never applied.
    fn drop(&mut self) {
        self.cancel.cancel();
        if !self.handle.is_finished() {
            self.handle.abort();
        }
    }
}

pub enum Outcome {
    Done,
    Skipped(&'static str),
    Failed(String),
}

/// The request-size heuristic: about 4 bytes per token.
pub(super) fn estimate_tokens(text: &str) -> u64 {
    text.len() as u64 / 4
}

impl Agent {
    pub fn thresholds(&self) -> (u64, u64) {
        if self.model.max_context_models.contains(&self.model.model.id) {
            return window_and_threshold(self.model.model.context_window, None);
        }
        let th = self.ports.providers.cfg().thresholds();
        window_and_threshold(self.model.model.context_window, lookup(&th, &self.model.model.id))
    }

    /// Estimated tokens of the next request: system prompt, tool definitions, summary context and
    /// messages. The system prompt is only measured when its inputs change, and the messages' sum is
    /// reused until a message is added or removed, so frequent status updates do not recompute either.
    pub(crate) fn estimate_tokens(&self) -> u64 {
        self.system_tokens()
            + mu_base::tool::tool_tokens(&self.tool_defs())
            + self.messages_tokens()
            + self.compaction.state.as_ref().map_or(0, |c| estimate_tokens(&c.summary))
    }

    /// Newest usage if it postdates the last compaction, else an estimate.
    pub fn context_tokens(&self) -> u64 {
        if let Some(used) = self.antigravity_context_tokens() {
            return used;
        }
        if let Some(used) = self.codex_context_tokens() {
            return used;
        }
        self.fresh_usage_tokens().unwrap_or_else(|| self.estimate_tokens())
    }

    pub(crate) fn needs_compaction(&self, extra: u64) -> bool {
        self.context_tokens() + extra > self.thresholds().1
    }

    /// Over the threshold, and not a repeat of a failed attempt: after a failure the context must
    /// first grow by a margin (a new prompt clears the memo).
    pub(crate) fn compaction_due(&self, extra: u64) -> bool {
        if !self.needs_compaction(extra) {
            return false;
        }
        let margin = (self.thresholds().1 / 10).max(1_000);
        self.compaction.failed_at.is_none_or(|at| self.context_tokens() >= at + margin)
    }

    /// Timestamp of the reply `[autocompact]` measures its timer from: the newest reply that hit or
    /// wrote the prompt cache, or the newest assistant reply when the provider does not report cache
    /// metrics.
    fn autocompact_anchor_ms(&self) -> Option<i64> {
        if let Some(cache) = self.cache_status() {
            return Some(cache.at_ms);
        }
        self.messages.iter().rev().find_map(|m| match m {
            Message::Assistant { timestamp, .. } => Some(*timestamp),
            _ => None,
        })
    }

    /// Where `[autocompact]` stands for the newest reply. Applies uniformly across providers and
    /// subagents. Only the timers (idle, or during tool calls) act on it: a request never compacts for
    /// it, since by then the deadline has passed unseen.
    pub(super) fn autocompact_state(&self) -> Idle {
        let cfg_snap = self.ports.providers.cfg();
        let cfg = &cfg_snap.mu.autocompact;
        let Some(after_idle) = cfg.after_idle() else { return Idle::Off };
        if self.compaction.since == 0 {
            return Idle::Off;
        }
        let Some(anchor) = self.autocompact_anchor_ms() else { return Idle::Off };
        if self.compaction.idle_done == Some(anchor) {
            return Idle::Done;
        }
        if self.context_tokens() <= cfg.min_tokens {
            return Idle::Off;
        }
        autocompact::timing(anchor, after_idle, mu_base::message::now_ms())
    }

    /// Compacts and reports a failure once, remembering the context size it failed at.
    pub(super) async fn compact_reporting(&mut self, cancel: &CancellationToken) {
        if let Outcome::Failed(e) = self.compact(None, cancel).await {
            self.compaction.failed_at = Some(self.context_tokens());
            self.report_compaction_failure(e, cancel);
        }
    }

    /// Runs the `[autocompact]` pass for the reply at `anchor`, recording `idle_done` so the same
    /// reply is never retried in a loop.
    pub(super) async fn run_autocompact(&mut self, anchor: i64, cancel: &CancellationToken) {
        self.compaction.idle_done = Some(anchor);
        self.notice(idle_notice(self.context_tokens()));
        match self.compact(None, cancel).await {
            Outcome::Done | Outcome::Skipped(_) => {}
            Outcome::Failed(e) => self.report_compaction_failure(e, cancel),
        }
    }

    fn summarizer(&self) -> Result<Summarizer, String> {
        if self.model.model.is_claude_code() {
            let (command, config_dir) = self.resolve_claude_env()?;
            Ok(Summarizer::Claude {
                command,
                config_dir,
                cwd: self.cwd.clone(),
                model_wire_id: self.model.model.wire_id.clone(),
            })
        } else if self.model.model.is_antigravity() {
            let (command, gemini_dir, app_data_dir) = self.resolve_antigravity_env()?;
            Ok(Summarizer::Antigravity {
                command,
                gemini_dir,
                app_data_dir,
                cwd: self.cwd.clone(),
                model: self.model.model.wire_id.clone(),
            })
        } else {
            Ok(Summarizer::Provider {
                providers: self.ports.providers.clone(),
                model_id: self.model.model.id.clone(),
                session_id: self.session_id(),
            })
        }
    }

    /// Starts a timer that runs `[autocompact]` in the background if foreground tool calls or waits
    /// outlast `after_idle`. Cancelled with zero cost when the calls finish sooner.
    pub(super) fn start_bg_autocompact(&self, turn_cancel: &CancellationToken) -> Option<BgCompaction> {
        let state = self.autocompact_state();
        let delay = state.wait()?;
        let (Idle::Waiting { anchor: at_ms, .. } | Idle::Due { anchor: at_ms }) = state else { return None };
        let after_idle = self.ports.providers.cfg().mu.autocompact.after_idle()?;
        if self.messages.len() < 2 {
            return None;
        }
        let history = self.messages.to_vec();
        let cut = cut_point(&history, &self.model.model, keep_tokens(self.thresholds().1));
        if cut == 0 {
            return None;
        }
        let first_kept = self.messages.id(cut).map(String::from);
        if self.session.is_some() && first_kept.is_none() {
            return None;
        }
        let summarizer = self.summarizer().ok()?;
        let parts = serialize(&history[..cut]);
        let window = self.model.model.context_window;
        let prev = self.compaction.state.as_ref().map(|c| c.summary.clone());
        let before = self.context_tokens();
        let kept = self.system_tokens()
            + mu_base::tool::tool_tokens(&self.tool_defs())
            + history[cut..].iter().map(|m| m.estimate_tokens(&self.model.model)).sum::<u64>();
        let plugins = self.ports.plugins.clone();
        let events = self.ports.events.clone();
        let cancel = turn_cancel.child_token();
        let cancel_task = cancel.clone();
        let started = Rc::new(Cell::new(false));
        let started_task = started.clone();
        let handle = tokio::task::spawn_local(async move {
            tokio::select! {
                () = tokio::time::sleep(delay) => {}
                () = cancel_task.cancelled() => return Err("cancelled".into()),
            }
            if autocompact::timing(at_ms, after_idle, mu_base::message::now_ms()) != (Idle::Due { anchor: at_ms }) {
                return Err("idle deadline missed".into());
            }
            started_task.set(true);
            let _ = events.send(AgentEvent::Notice(idle_notice(before)));
            let _ = events.send(AgentEvent::Compacting);
            let result = summarize_chunks(&summarizer, &plugins, &parts, window, prev, None, &cancel_task).await;
            // Settle the activity now: the summary is applied only after the foreground calls return,
            // and they can run for a long time.
            match &result {
                Ok(summary) => {
                    let after = kept + estimate_tokens(summary);
                    let _ = events.send(AgentEvent::Compacted { before, after });
                }
                Err(e) if !cancel_task.is_cancelled() => {
                    let _ = events.send(AgentEvent::compaction_failed(e));
                }
                Err(_) => {}
            }
            result
        });
        Some(BgCompaction { at_ms, cut, first_kept, before, started, cancel, handle })
    }

    /// Settles a background autocompaction after tool calls return: cancels it if the timer never
    /// fired, or awaits and applies its summary if it already started. The task has already reported
    /// the outcome, so a summary it finished is applied even when the turn was cancelled since.
    pub(super) async fn finish_bg_autocompact(&mut self, mut bg: BgCompaction, cancel: &CancellationToken) {
        if !bg.started.get() {
            bg.cancel.cancel();
            return;
        }
        self.compaction.idle_done = Some(bg.at_ms);
        if cancel.is_cancelled() && !bg.handle.is_finished() {
            bg.cancel.cancel();
            return;
        }
        match (&mut bg.handle).await {
            Ok(Ok(summary)) => {
                self.install_compaction(summary, bg.cut, bg.first_kept.take(), bg.before);
                self.emit_status();
            }
            Ok(Err(_)) => {}
            Err(e) => self.report_compaction_failure(format!("compaction task failed: {e}"), cancel),
        }
    }

    /// Messages as sent to the provider: the summary context first when compacted. A dismissed ask
    /// reminder (the reminder and the bare `.` reply) is left out: the user never saw that exchange,
    /// and a model shown it reads the reminder as a turn of the conversation.
    pub(crate) fn wire_messages(&self) -> Vec<Message> {
        let mut v = Vec::with_capacity(self.messages.len() + 1);
        if let Some(c) = &self.compaction.state {
            v.push(context_message(&c.summary));
        }
        let entries = self.messages.request_entries();
        let mut i = 0;
        while i < entries.len() {
            if entries[i].reminder && entries.get(i + 1).is_some_and(|n| is_dismissal(&n.msg)) {
                i += 2;
                continue;
            }
            v.push(entries[i].msg.clone());
            i += 1;
        }
        v
    }

    /// Applies model image limits to the outgoing copy, leaving session history intact.
    pub(crate) fn request_messages(&mut self, model: &ModelSpec, head_bytes: usize) -> Vec<Message> {
        use std::hash::{Hash, Hasher};
        let mut wire = self.wire_messages();
        // The summary identifies a rewritten prefix, so evictions for the old prefix can expire.
        let epoch = self.compaction.state.as_ref().map_or(0, |c| {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            c.summary.hash(&mut h);
            h.finish()
        });
        let request = mu_provider::provider::image_budget::Request {
            step_percent: self.ports.providers.cfg().mu.images.eviction_step,
            epoch,
            now: std::time::Instant::now(),
            rerouted: self.ports.providers.reroutes(&model.provider),
            head_bytes,
        };
        self.memo.image_evictions.apply(&mut wire, model, &request);
        wire
    }

    pub async fn compact(&mut self, focus: Option<&str>, cancel: &CancellationToken) -> Outcome {
        self.compact_with(CompactMode::Auto, focus, cancel).await
    }

    pub(super) async fn compact_with(
        &mut self,
        mode: CompactMode,
        focus: Option<&str>,
        cancel: &CancellationToken,
    ) -> Outcome {
        let has_focus = focus.is_some_and(|f| !f.trim().is_empty());
        let history = self.messages.to_vec();
        let cut = match mode {
            CompactMode::Auto => {
                if self.messages.len() < 2 {
                    return Outcome::Skipped("Nothing to compact");
                }
                if self.compaction.since == 0 {
                    return Outcome::Skipped("Already compacted");
                }
                let cut = cut_point(&history, &self.model.model, keep_tokens(self.thresholds().1));
                if cut == 0 {
                    return Outcome::Skipped("Nothing to compact");
                }
                cut
            }
            CompactMode::Manual => {
                if history.is_empty() && !(has_focus && self.compaction.state.is_some()) {
                    return Outcome::Skipped("Nothing to compact");
                }
                let mut cut = cut_point(&history, &self.model.model, keep_tokens(self.thresholds().1));
                if cut == 0 {
                    // Under `keep_tokens`: keep only the latest non-ToolResult exchange so manual
                    // `/compact` still compacts short conversations without splitting a tool pair.
                    cut = history.iter().rposition(|m| !matches!(m, Message::ToolResult { .. })).unwrap_or(0);
                }
                if cut == 0 {
                    if has_focus && self.compaction.state.is_some() {
                        0
                    } else if self.compaction.since == 0 && self.compaction.state.is_some() {
                        return Outcome::Skipped("Already compacted");
                    } else {
                        return Outcome::Skipped("Nothing to compact");
                    }
                } else {
                    cut
                }
            }
        };
        let first_kept = self.messages.id(cut).map(String::from);
        if self.session.is_some() && !self.messages.is_empty() && first_kept.is_none() {
            // The entry the summary would point at was never written; cutting there would corrupt the chain.
            return Outcome::Skipped("Cannot compact: the session file is missing entries");
        }
        let summarizer = match self.summarizer() {
            Ok(s) => s,
            Err(e) => return Outcome::Failed(e),
        };
        self.emit(AgentEvent::Compacting);
        let before = self.context_tokens();
        // Each chunk is folded into the summary so far, so the last call has seen everything.
        let parts = serialize(&history[..cut]);
        let window = self.model.model.context_window;
        let prev = self.compaction.state.as_ref().map(|c| c.summary.clone());
        let plugins = &self.ports.plugins;
        let summary = match summarize_chunks(&summarizer, plugins, &parts, window, prev, focus, cancel).await {
            Ok(s) => s,
            Err(e) => return Outcome::Failed(e),
        };
        self.apply_compaction(summary, cut, first_kept, before);
        Outcome::Done
    }

    pub(super) fn apply_compaction(&mut self, summary: String, cut: usize, first_kept: Option<String>, before: u64) {
        let after = self.install_compaction(summary, cut, first_kept, before);
        self.emit(AgentEvent::Compacted { before, after });
        self.emit_status();
    }

    /// Replaces the first `cut` messages with `summary` and returns the estimated context after.
    fn install_compaction(&mut self, summary: String, cut: usize, first_kept: Option<String>, before: u64) -> u64 {
        self.messages.drain_front(cut);
        let after_est = self.system_tokens()
            + mu_base::tool::tool_tokens(&self.tool_defs())
            + estimate_tokens(&summary)
            + self.messages.iter().map(|m| m.estimate_tokens(&self.model.model)).sum::<u64>();
        if let Some(s) = self.session.as_mut() {
            s.compaction(&summary, first_kept.as_deref().unwrap_or_default(), before, after_est);
        }
        self.compaction.state = Some(CompactionState { summary });
        self.compaction.fresh_from = self.messages.len();
        self.compaction.since = 0;
        self.compaction.failed_at = None;
        // Every runtime session holds the uncompacted history, including one kept across a model
        // switch: the next turn starts a fresh one seeded with the summary.
        self.drop_claude();
        self.claude_checkpoint = None;
        self.drop_antigravity();
        self.antigravity_checkpoint = None;
        self.drop_codex();
        self.codex_checkpoint = None;
        after_est
    }

    /// Fire-and-forget title for the first exchange of a new session.
    pub(crate) fn request_title(&mut self) {
        if self.title.text.is_some() || self.title.requested {
            return;
        }
        let Some(Message::User { content, .. }) =
            self.messages.iter().find(|m| matches!(m, Message::User { synthetic: false, .. }))
        else {
            return;
        };
        let prompt: String = text_of(content).chars().take(2000).collect();
        self.title.requested = true;
        let (providers, tx, sid) = (self.ports.providers.clone(), self.title.tx.clone(), self.session_id());
        let cancel = self.title.cancel.clone();
        if self.model.model.is_claude_code() {
            let claude_env = self.resolve_claude_env().ok();
            let cwd = self.cwd.clone();
            let fallback: String = prompt.lines().next().unwrap_or("").trim().chars().take(60).collect();
            tokio::task::spawn_local(async move {
                let title = if let Some((cmd, cfg_dir)) = claude_env {
                    mu_claude::complete_once(
                        &cmd,
                        &cwd,
                        cfg_dir.as_deref(),
                        "haiku",
                        Some(TITLE_SYSTEM),
                        &prompt,
                        std::time::Duration::from_secs(20),
                    )
                    .await
                    .ok()
                    .and_then(|s| extract_title(&s))
                } else {
                    None
                };
                let chosen = title.or_else(|| (!fallback.is_empty()).then_some(fallback));
                if !cancel.is_cancelled()
                    && let Some(t) = chosen
                {
                    let _ = tx.send((sid, t));
                }
            });
            return;
        }
        if self.model.model.is_antigravity() {
            let ag_env = self.resolve_antigravity_env().ok();
            let cwd = self.cwd.clone();
            let fallback: String = prompt.lines().next().unwrap_or("").trim().chars().take(60).collect();
            tokio::task::spawn_local(async move {
                let title = if let Some((cmd, gemini_dir, app_data_dir)) = ag_env {
                    let mut opts = mu_antigravity::SpawnOpts::new(cmd, cwd);
                    opts.gemini_dir = gemini_dir;
                    opts.app_data_dir = app_data_dir;
                    opts.init_timeout = std::time::Duration::from_secs(20);
                    opts.request_timeout = std::time::Duration::from_secs(20);
                    mu_antigravity::complete_once(
                        opts,
                        Some("gemini-3.8-flash"),
                        Some(TITLE_SYSTEM),
                        &prompt,
                        cancel.clone(),
                    )
                    .await
                    .ok()
                    .and_then(|(s, _)| extract_title(&s))
                } else {
                    None
                };
                let chosen = title.or_else(|| (!fallback.is_empty()).then_some(fallback));
                if !cancel.is_cancelled()
                    && let Some(t) = chosen
                {
                    let _ = tx.send((sid, t));
                }
            });
            return;
        }
        tokio::task::spawn_local(async move {
            let r = providers.complete("smol", TITLE_SYSTEM, &prompt, 64, Some(&sid), &cancel).await;
            if let Some(t) = r.ok().and_then(|s| extract_title(&s)) {
                let _ = tx.send((sid, t));
            }
        });
    }

    /// Runs a manual `/compact [focus]` inside an active turn (at a tool-round boundary or turn end).
    pub(super) async fn run_manual_compact_step(&mut self, focus: Option<&str>, cancel: &CancellationToken) {
        match self.compact_with(CompactMode::Manual, focus, cancel).await {
            Outcome::Done => {}
            Outcome::Skipped(why) => self.notice(why),
            Outcome::Failed(e) => self.report_compaction_failure(e, cancel),
        }
    }

    pub(super) async fn manual_compact(&mut self, focus: Option<String>) -> Vec<UserInput> {
        let cancel = CancellationToken::new();
        self.ports.inbox.borrow_mut().cancel = cancel.clone();
        let clock = self.emit_turn_start();
        self.run_manual_compact_step(focus.as_deref(), &cancel).await;
        let queued =
            if cancel.is_cancelled() { Vec::new() } else { inbox::take_queued(&self.ports.inbox, &self.ports.events) };
        self.emit_turn_end(clock, cancel.is_cancelled(), false);
        queued
    }

    /// The compaction `autocompact_state` scheduled for the reply at `anchor`, run while idle. It runs
    /// once per reply whatever the outcome, so a failure is not retried in a loop.
    pub(super) async fn idle_compact(&mut self, anchor: i64) -> Vec<UserInput> {
        let cancel = CancellationToken::new();
        self.ports.inbox.borrow_mut().cancel = cancel.clone();
        let clock = self.emit_turn_start();
        self.run_autocompact(anchor, &cancel).await;
        let queued =
            if cancel.is_cancelled() { Vec::new() } else { inbox::take_queued(&self.ports.inbox, &self.ports.events) };
        self.emit_turn_end(clock, cancel.is_cancelled(), false);
        queued
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunks_within(messages: &[Message], max_chars: usize) -> Vec<String> {
        let parts = serialize(messages);
        let mut rest = &parts[..];
        let mut chunks = Vec::new();
        while !rest.is_empty() {
            let (chunk, next, _) = next_chunk(rest, 0, max_chars, false);
            chunks.push(chunk);
            rest = next;
        }
        chunks
    }

    #[test]
    fn caps_keep_head_and_tail() {
        let c = cap_chars(&"a".repeat(3000), 2000);
        assert!(c.starts_with("aaa") && c.contains("1000 chars elided") && c.chars().count() < 2100);
        assert_eq!(cap_chars("short", 2000), "short");
        assert_eq!(summary_input_chars(200_000), 480_000);
    }

    #[test]
    fn chunks_keep_every_message_in_order() {
        let msgs: Vec<Message> = (0..10).map(|i| Message::user(&format!("{i}{}", "x".repeat(900)))).collect();
        let chunks = chunks_within(&msgs, 3000);
        assert!(chunks.len() > 1 && chunks.iter().all(|c| c.chars().count() <= 3000), "{}", chunks.len());
        let all = chunks.join("\n\n");
        let at: Vec<usize> = (0..10).map(|i| all.find(&format!("[User]: {i}x")).expect("kept")).collect();
        assert!(at.windows(2).all(|w| w[0] < w[1]));
        assert!(!all.contains("omitted"));
    }

    #[test]
    fn three_chunks_from_a_small_budget() {
        let msgs: Vec<Message> = (0..3).map(|i| Message::user(&format!("{i}{}", "x".repeat(900)))).collect();
        let chunks = chunks_within(&msgs, 1000);
        assert_eq!(chunks.len(), 3);
        for (i, chunk) in chunks.iter().enumerate() {
            assert!(chunk.contains(&format!("[User]: {i}{}", "x".repeat(900))), "message {i} is whole");
        }
    }

    #[test]
    fn an_oversized_part_is_cut_not_dropped() {
        let chunks = chunks_within(&[Message::user(&"a".repeat(1900))], 1000);
        assert_eq!(chunks.len(), 1);
        assert!(chunks[0].starts_with("[User]: aaa") && chunks[0].contains("chars elided"));
        assert!(chunks_within(&[], 1000).is_empty());
    }

    #[test]
    fn a_long_user_prompt_reaches_the_summarizer_whole_and_notices_are_capped() {
        let brief = format!("BEGIN{}MIDDLE{}END", "a".repeat(8000), "b".repeat(8000));
        let notice = format!("<system-notice> job done\n{}TAIL", "z".repeat(8000));
        let parts = serialize(&[Message::user(&brief), Message::user(&notice)]);
        assert_eq!(parts[0], format!("[User]: {brief}"));
        assert!(parts[1].contains("chars elided") && parts[1].chars().count() < 2100, "{}", parts[1].len());
    }

    #[test]
    fn thresholds() {
        assert_eq!(window_and_threshold(200_000, None), (200_000, 170_000));
        assert_eq!(window_and_threshold(1_000_000, None), (1_000_000, 850_000));
        assert_eq!(window_and_threshold(10_000, None), (10_000, 8_500));
        assert_eq!(window_and_threshold(19_000, None), (19_000, 16_150));
        assert_eq!(window_and_threshold(20_000, None), (20_000, 16_384));
        assert_eq!(window_and_threshold(200_000, Some(Threshold::Window(100_000))), (100_000, 83_616));
        assert_eq!(window_and_threshold(200_000, Some(Threshold::Percent(50))), (200_000, 100_000));
        assert_eq!(window_and_threshold(200_000, Some(Threshold::Fixed(20_000))), (200_000, 20_000));
        let mut m = BTreeMap::new();
        m.insert("a/*".into(), Threshold::Fixed(1));
        m.insert("a/b*".into(), Threshold::Fixed(2));
        m.insert("a/bc".into(), Threshold::Fixed(3));
        assert_eq!(lookup(&m, "a/bc"), Some(Threshold::Fixed(3)));
        assert_eq!(lookup(&m, "a/bd"), Some(Threshold::Fixed(2)));
        assert_eq!(lookup(&m, "a/x"), Some(Threshold::Fixed(1)));
        assert_eq!(lookup(&m, "z/x"), None);
    }

    #[test]
    fn default_threshold_never_drops_as_the_window_grows() {
        let mut prev = 0;
        for w in (1_000..=2_000_000u32).step_by(100) {
            let t = window_and_threshold(w, None).1;
            assert!(t >= prev, "window {w}: {t} < {prev}");
            assert!(t < w as u64);
            prev = t;
        }
    }

    #[test]
    fn kept_tail_is_under_the_threshold_on_small_windows() {
        for w in (1_000..=40_000u32).step_by(500) {
            let t = window_and_threshold(w, None).1;
            assert!(keep_tokens(t) < t, "window {w}");
        }
        assert_eq!(keep_tokens(window_and_threshold(200_000, None).1), KEEP_TOKENS);
    }

    #[test]
    fn cut_keeps_recent_suffix_and_last_group() {
        let big = "x".repeat(40_000); // ~10k tokens each
        let u = |t: &str| Message::user(t);
        let target = ModelSpec::gateway("anthropic/test", 200_000, 32_000);
        let msgs = vec![u(&big), u(&big), u(&big), u("tail")];
        let cut = cut_point(&msgs, &target, KEEP_TOKENS);
        assert_eq!(cut, 2); // last two ≈ 10k + tiny fit, third does not
        assert_eq!(cut_point(&msgs, &target, 5_000), 3); // a smaller budget keeps only the tail
        assert_eq!(cut_point(&[u("a")], &target, KEEP_TOKENS), 0);
        let tr = Message::ToolResult {
            tool_call_id: "1".into(),
            tool_name: "read".into(),
            content: vec![Block::text(big.clone())],
            is_error: false,
            timestamp: 0,
            details: None,
        };
        let msgs = vec![u("a"), u(&big), tr.clone(), tr.clone(), tr];
        assert_eq!(cut_point(&msgs, &target, KEEP_TOKENS), 1); // never lands on a tool result
    }

    #[test]
    fn updating_a_handoff_keeps_the_same_output_budget() {
        let first = summary_prompt("new", None, None, &[]);
        let update = summary_prompt("new", Some("old"), None, &[]);
        let instructions = first.split_once("</conversation>\n\n").unwrap().1;
        assert_eq!(update.split_once("</previous-summary>\n\n").unwrap().1, instructions);
        assert!(instructions.contains("5,000 tokens"));
    }

    #[test]
    fn prompts_and_titles() {
        let p = summary_prompt("S", Some("OLD"), Some("focus"), &["ctx".into()]);
        assert!(
            p.starts_with("<conversation>\nS\n</conversation>\n\n<previous-summary>\nOLD\n</previous-summary>\n\n")
        );
        assert!(
            p.contains("\n\nAdditional focus: focus")
                && p.ends_with("<additional-context>\nctx\n</additional-context>")
        );
        assert_eq!(extract_title("<title> Fix bug </title>").as_deref(), Some("Fix bug"));
        assert_eq!(extract_title("<title>none</title>"), None);
        assert_eq!(extract_title("no tags"), None);
    }
}
