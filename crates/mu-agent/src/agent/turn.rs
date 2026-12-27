use super::*;
use mu_base::models::lower_effort;
use mu_session::session::lifecycle::{Interruption, Unfinished};
use mu_tools::permissions::{ToolEffect, Verdict};

/// Whether the loop compacts before its next request.
#[derive(Clone, Copy, PartialEq)]
enum CompactionCheck {
    /// The first request of a pass, and the retry after an overflow compaction, are not checked.
    Skip,
    Due,
}

/// Whether an overflow was already answered with a compaction in this pass.
#[derive(Clone, Copy, PartialEq)]
enum Overflow {
    Fresh,
    Compacted,
}

struct LoopState {
    compaction: CompactionCheck,
    overflow: Overflow,
    /// Stop reminders sent so far: at most two per pass.
    todo_nags: u8,
}

impl Default for LoopState {
    fn default() -> Self {
        Self { compaction: CompactionCheck::Skip, overflow: Overflow::Fresh, todo_nags: 0 }
    }
}

pub(super) fn failover_compatibility(model: &ModelSpec, wire: &[Message], overhead: u64) -> Result<(), &'static str> {
    if model.is_claude_code() {
        return Err("claude-code runtime models cannot be used as HTTP provider failovers");
    }
    if model.is_antigravity() {
        return Err("antigravity runtime models cannot be used as HTTP provider failovers");
    }
    if model.is_codex() {
        return Err("codex runtime models cannot be used as HTTP provider failovers");
    }
    if !model.images && wire.iter().any(|m| m.image_stats().0 > 0) {
        return Err("model does not support images");
    }
    let tokens = wire.iter().fold(overhead, |total, message| total.saturating_add(message.estimate_tokens(model)));
    if tokens >= u64::from(model.context_window) {
        return Err("estimated context exceeds its window");
    }
    Ok(())
}

/// System text and tool descriptions and schemas: the request's size besides its messages.
fn head_bytes(system: &str, defs: &[mu_base::tool::ToolDef]) -> usize {
    system.len() + defs.iter().map(|d| d.est_bytes() - d.name.len()).sum::<usize>()
}

impl Agent {
    pub fn push(&mut self, m: Message) {
        self.push_as(m, false);
    }

    /// Stores the end-of-turn `ask` reminder, marked so that nothing has to recognise its text.
    fn push_reminder(&mut self) {
        self.push_as(Message::user(ask_nudge::REMINDER), true);
    }

    fn push_as(&mut self, mut m: Message, reminder: bool) {
        let hits = self.redact_message(&mut m);
        if !hits.is_empty() && matches!(m, Message::User { .. }) {
            let names: Vec<String> = hits.iter().map(secrets::Hit::placeholder).collect();
            self.notice(format!("secrets replaced before sending: {}", names.join(", ")));
        }
        self.log_redaction("message", &hits);
        if let Message::Assistant { usage, provider, model, .. } = &mut m {
            self.costs.cost.record(provider, model, usage);
        }
        let lines = self.usage_tally.observe(&m, self.ports.providers.cfg().mu.display.usage.shown());
        let plugin_view =
            if m.image_stats().0 > 0 { serde_json::to_value(m.without_images()) } else { serde_json::to_value(&m) };
        if let Ok(v) = plugin_view {
            self.turn_msgs.push(v);
        }
        let id = self.session.as_mut().and_then(|s| s.message(&m));
        if let (Message::ToolResult { tool_call_id, .. }, Some(entry)) = (&m, &id) {
            self.emit(AgentEvent::ToolStored { id: tool_call_id.clone(), entry: entry.clone() });
        }
        // A reply's status goes out from `record_reply`, once its quota is applied.
        let reply = matches!(m, Message::Assistant { .. });
        self.messages.push(m, id, reminder);
        for text in lines {
            self.emit(AgentEvent::UsageLine { text });
        }
        self.compaction.since += 1;
        if !reply {
            self.emit_status();
        }
    }

    /// One turn. `first` is `None` for a wake-up that only delivers finished background jobs.
    pub async fn turn(&mut self, first: Option<UserInput>) {
        self.turn_from(first.map_or(Start::Wake, Start::User)).await;
    }

    /// `/retry`: resends the request the last failed or aborted turn left unanswered. No prompt is
    /// recorded, so the transcript gains only the new reply.
    pub(super) async fn retry(&mut self) {
        self.turn_from(Start::Retry).await;
    }

    /// Whether the last turn has a request to resend: the model has not answered the newest message.
    pub(super) fn retry_due(&self) -> bool {
        self.messages.request_entries().last().is_some_and(|e| !matches!(e.msg, Message::Assistant { .. }))
    }

    pub(super) async fn turn_from(&mut self, start: Start) {
        if self.model.model.is_unselected() {
            self.lifecycle.interrupted(Interruption::Failed);
            self.lifecycle.turn_over();
            self.flush_job_timings();
            self.error("no model chosen: sign in with /login if you have not, then pick one with /model");
            self.emit(AgentEvent::TurnEnd { aborted: true });
            return;
        }
        if matches!(start, Start::Retry) && !self.retry_due() {
            // Nothing to re-run: the turn is not started, so the front end stays idle.
            self.notice("nothing to retry");
            return;
        }
        if matches!(start, Start::Wake)
            && !self.tools.jobs.as_ref().is_some_and(|j| j.has_undelivered() || j.has_updates())
            && !self.notify_pending(true)
        {
            self.flush_job_timings();
            return;
        }
        // An approved stored plan opens its own session when it needs one.
        if !matches!(start, Start::Plan(_)) && !self.ensure_session().await {
            // Without this the caller (e.g. a headless subagent) waits for a `TurnEnd` forever.
            self.lifecycle.turn_over();
            self.emit(AgentEvent::TurnEnd { aborted: true });
            return;
        }
        let cancel = CancellationToken::new();
        {
            let mut inbox = self.ports.inbox.borrow_mut();
            inbox.cancel = cancel.clone();
            inbox.withdraw = None;
        }
        let mut withdrawn = None;
        self.produced.set(false);
        let clock = self.emit_turn_start();
        let mut aborted = false;
        // What the last pass that ran came to: its stored final reply, or why it has none.
        let mut interrupted = None;
        let mut reply = None;
        let mut next = match start {
            Start::User(input) => Some(Step::Prompt { input, synthetic: false }),
            Start::Synthetic(input) => Some(Step::Prompt { input, synthetic: true }),
            Start::Wake => Some(Step::Wake),
            Start::Retry => Some(Step::Retry),
            Start::Plan(p) => match self.begin_plan(p, &cancel).await {
                Some(input) => Some(Step::Prompt { input, synthetic: true }),
                None => {
                    aborted = true;
                    None
                }
            },
        };
        while let Some(step) = next.take() {
            let wake = matches!(step, Step::Wake);
            if !self.begin_pass(step, &cancel).await {
                // A wake that found nothing leaves the work, and what was asked of it, as they were.
                if !wake {
                    interrupted = Some(Interruption::Failed);
                }
                break;
            }
            self.pass_error.set(None);
            let before = self.last_reply();
            let flow = Box::pin(self.run_loop(&cancel)).await;
            let error = self.pass_error.take();
            match flow {
                Flow::Aborted => {
                    aborted = true;
                    interrupted = Some(Interruption::Stopped);
                    self.plan.exec_plan = None;
                    withdrawn = self.withdraw().await;
                    if withdrawn.is_none() || !self.turn_msgs.is_empty() {
                        self.turn_end_hook().await;
                    }
                    break;
                }
                Flow::Failed => {
                    if let (Some(session), Some(error)) = (&mut self.session, error) {
                        let message = secrets::redact(&error, &self.cwd).text;
                        session.custom("muTurnError", Value::String(message));
                    }
                    self.emit(AgentEvent::TurnFailed);
                    interrupted = Some(Interruption::Failed);
                    self.plan.exec_plan = None;
                    break;
                }
                Flow::Stopped => {
                    interrupted = Some(Interruption::Stopped);
                    self.plan.exec_plan = None;
                    self.turn_end_hook().await;
                    break;
                }
                Flow::Done => {
                    // Judged before compaction can drop it. An approved plan continues the pass.
                    if self.plan.exec_plan.is_none() {
                        // A backend can report `Done` without a reply, leaving an older one newest.
                        let after = self.last_reply();
                        (reply, interrupted) = match after {
                            _ if after == before => (None, Some(Interruption::Failed)),
                            Some((Some(id), StopReason::Stop)) => (Some(id), None),
                            Some((_, StopReason::Error)) => (None, Some(Interruption::Failed)),
                            _ => (None, Some(Interruption::Truncated)),
                        };
                    }
                    if let Some(focus) = self.take_compact() {
                        self.run_manual_compact_step(focus.as_deref(), &cancel).await;
                        if cancel.is_cancelled() {
                            aborted = true;
                            interrupted = Some(Interruption::Stopped);
                            self.turn_end_hook().await;
                            break;
                        }
                    }
                }
            }
            self.turn_end_hook().await;
            if let Some(p) = self.plan.exec_plan.take() {
                match self.begin_plan(p, &cancel).await {
                    Some(input) => {
                        next = Some(Step::Prompt { input, synthetic: true });
                        continue;
                    }
                    None => {
                        aborted = true;
                        break;
                    }
                }
            }
            next = inbox::take_next(&self.ports.inbox, &self.ports.events)
                .map(|input| Step::Prompt { input, synthetic: false });
        }
        // Failed and cancelled passes leave messages the hook has not seen; do not let them
        // leak into the next turn's `turn_end`.
        if !self.turn_msgs.is_empty() {
            self.turn_end_hook().await;
        }
        self.apply_pending_model().await;
        mem::trim();
        self.refresh_model_meta();
        self.refresh_external().await;
        self.emit_status();
        // Before `TurnEnd`, so that a client reading on it sees the outcome.
        if aborted && interrupted.is_none() {
            interrupted = Some(Interruption::Stopped);
        }
        self.conclude_work(interrupted, reply);
        self.unanswered = None;
        self.emit_turn_end(clock, aborted, withdrawn.is_some());
        // After `TurnEnd`, so that a fresh page no longer holds the turn's events.
        if let Some((input, origin)) = withdrawn {
            self.emit(AgentEvent::Rewound);
            self.emit(AgentEvent::QueuePopped(input).to_origin(origin));
        }
    }

    /// The newest reply that is not a dismissal: its entry id and how it stopped.
    fn last_reply(&self) -> Option<(Option<String>, StopReason)> {
        self.messages.entries().iter().rev().find_map(|e| match &e.msg {
            m @ Message::Assistant { stop_reason, .. } if !is_dismissal(m) => Some((e.id.clone(), *stop_reason)),
            _ => None,
        })
    }

    /// Ends the turn's lifecycle work: settles it when nothing is outstanding, drops what was asked
    /// of it after a failure, or leaves it open for the wake that continues it.
    fn conclude_work(&mut self, interrupted: Option<Interruption>, reply: Option<String>) {
        self.lifecycle.turn_over();
        if let Some(why) = interrupted {
            return self.lifecycle.interrupted(why);
        }
        // No pass ran: the work stays as it was.
        let Some(reply) = reply else { return };
        if self.tools.jobs.as_ref().is_some_and(|j| j.running() > 0 || j.has_undelivered() || j.has_updates())
            || self.notify_pending(true)
        {
            return;
        }
        let queued = {
            let inbox = self.ports.inbox.borrow();
            !inbox.steer.is_empty() || !inbox.follow_up.is_empty()
        };
        let Some(session) = &self.session else { return };
        let outstanding = Unfinished {
            abnormal_stop: false,
            approval_or_question: false,
            queued_input: queued,
            continuation: self.plan.exec_plan.is_some(),
            jobs: false,
            child_results: false,
            wakes: false,
        };
        if let Err(e) = self.lifecycle.settle(session, &reply, outstanding) {
            self.lifecycle.interrupted(Interruption::Failed);
            self.error(format!("the session was not archived: {e}"));
        }
    }

    /// Readies one pass: the session, the prompt or wake-up messages, and compaction. `false` ends the turn.
    async fn begin_pass(&mut self, mut step: Step, cancel: &CancellationToken) -> bool {
        self.unanswered = None;
        let typed = self.typed.take();
        if !self.ensure_session().await {
            return false;
        }
        let typed = typed.or_else(|| match &step {
            Step::Prompt { input, synthetic: false } if !self.produced.get() => Some((input.clone(), None)),
            _ => None,
        });
        match &step {
            Step::Prompt { synthetic: false, .. } | Step::Retry => {
                if !self.admit() {
                    return false;
                }
            }
            Step::Prompt { synthetic: true, .. } => {
                if let Err(e) = self.lifecycle.wake() {
                    self.error(format!("cannot save the session state: {e}"));
                    return false;
                }
            }
            Step::Wake => {}
        }
        if let Step::Prompt { input, synthetic: false } = &mut step
            && !input.pasted.is_empty()
            && !self.prepare_pastes(input)
        {
            return false;
        }
        let extra = match &step {
            Step::Prompt { input, synthetic } => {
                if !*synthetic {
                    self.emit(AgentEvent::prompt_of(input));
                }
                self.compaction.failed_at = None;
                self.prompt_submit_hook(&input.text).await;
                estimate_tokens(&input.text) + 1600 * input.images.len() as u64
            }
            Step::Wake => 0,
            Step::Retry => {
                // The user asked again, so a compaction that failed before the retried request gets
                // another chance.
                self.compaction.failed_at = None;
                0
            }
        };
        if self.needs_compaction(extra) {
            self.learn_claude_window(cancel).await;
        }
        if self.needs_compaction(extra) {
            self.compact_reporting(cancel).await;
        }
        match step {
            Step::Prompt { input, synthetic } => {
                self.take_notify();
                if synthetic {
                    self.push(Message::synthetic_user(&input.text));
                } else {
                    let hook_mark = self.turn_msgs.len();
                    let since = self.compaction.since;
                    let tail = typed.as_ref().and_then(|_| self.session.as_ref()?.mark_tail());
                    self.push(Message::user_input(&input));
                    self.user_input_delivered(&input);
                    self.unanswered =
                        self.messages.last_id().zip(typed).zip(tail).map(|((id, (input, owner)), tail)| {
                            rewind::Unanswered { id: id.into(), input, hook_mark, since, tail, owner }
                        });
                }
            }
            Step::Wake => {
                let pending = self.tools.jobs.as_ref().is_some_and(|j| j.has_undelivered() || j.has_updates())
                    || self.notify_pending(true);
                if !pending {
                    return false;
                }
                // Admitted before anything is consumed, so a refused wake loses nothing.
                if let Err(e) = self.lifecycle.wake() {
                    self.error(format!("cannot save the session state: {e}"));
                    return false;
                }
                // Only a result counts as a finished job; a running job's update wakes without one.
                let finished = self.tools.jobs.as_ref().is_some_and(|j| j.has_undelivered());
                let jobs = self.take_jobs();
                let notify = self.take_notify();
                if !(notify || jobs) {
                    return false;
                }
                self.emit(AgentEvent::Woken { jobs: finished, notify });
            }
            Step::Retry => {}
        }
        true
    }

    pub(super) async fn prompt_submit_hook(&mut self, input: &str) {
        self.user_turn += 1;
        let prompt = secrets::redact(input, &self.cwd).text;
        let res = self
            .ports
            .plugins
            .hook("prompt_submit", json!({"prompt": prompt, "userTurn": self.user_turn, "resumed": self.resumed}))
            .await;
        self.apply_plugin_context(res);
    }

    /// Readies uncached MCP tools, unless this run has an allowlist that excludes them.
    pub(super) async fn discover_turn_tools(&mut self, cancel: &CancellationToken) {
        if self.run.may_use_mcp() {
            self.ports.plugins.list_missing_until(cancel).await;
            self.refresh_tool_defs();
        }
    }

    /// Saves the plan a `propose_plan` result describes into the repository's store.
    async fn turn_end_hook(&mut self) {
        let msgs = std::mem::take(&mut self.turn_msgs);
        self.ports.plugins.hook("turn_end", json!({"userTurn": self.user_turn, "messages": msgs})).await;
    }

    /// The end-of-turn `ask` reminder may fire: `ask` is offered to this run, and the current user
    /// turn has neither called `ask` nor been reminded yet.
    fn ask_nudge_due(&self) -> bool {
        if !self.ports.providers.cfg().mu.ask.nudge || self.run.subagent || !self.policy().permits("ask") {
            return false;
        }
        for e in self.messages.entries().iter().rev() {
            match &e.msg {
                Message::User { .. } => return !e.reminder,
                m @ Message::Assistant { .. } if tool_calls(m).iter().any(|(_, name, _)| name == "ask") => {
                    return false;
                }
                _ => {}
            }
        }
        true
    }

    pub(super) async fn apply_pending_model(&mut self) {
        let changes = std::mem::take(&mut self.ports.inbox.borrow_mut().model_changes);
        for change in changes {
            match change {
                ModelChange::Select(sel) => self.set_model(&sel),
                ModelChange::ContextLimit(max) => self.set_context_limit(max).await,
            }
        }
    }

    /// Runs requests until the pass ends: one per tool round, plus the retry after an overflow.
    async fn run_loop(&mut self, cancel: &CancellationToken) -> Flow {
        let mut st = LoopState::default();
        loop {
            self.apply_pending_model().await;
            self.retire_runtimes();
            if self.run.no_tools && (self.model.model.is_codex() || self.model.model.is_antigravity()) {
                self.error(format!(
                    "--no-tools cannot disable native tools for {}; choose a different model",
                    self.model.model.id
                ));
                return Flow::Failed;
            }
            let runtime_limit = if self.model.model.is_claude_code() {
                Some(self.run_claude_loop(cancel).await)
            } else if self.model.model.is_antigravity() {
                Some(self.run_antigravity_loop(cancel).await)
            } else {
                None
            };
            let runtime_limit = match runtime_limit {
                Some(Ok(flow)) => return flow,
                Some(Err(limit)) => Some(limit),
                None => None,
            };
            if self.model.model.is_codex() {
                return self.run_codex_loop(cancel).await;
            }
            if let Some(focus) = self.take_compact() {
                self.run_manual_compact_step(focus.as_deref(), cancel).await;
                if cancel.is_cancelled() {
                    return Flow::Aborted;
                }
            } else if st.compaction == CompactionCheck::Due && self.compaction_due(0) {
                self.compact_reporting(cancel).await;
            }
            st.compaction = CompactionCheck::Due;
            self.discover_turn_tools(cancel).await;
            if cancel.is_cancelled() {
                return Flow::Aborted;
            }
            let spent = self.costs.cost.total;
            let due = self.budget.as_mut().map(|b| b.step(spent));
            let notice = match (due, self.budget.as_ref()) {
                (Some(d), Some(b)) => b.message(d),
                _ => None,
            };
            if let Some(m) = notice {
                self.push(Message::user(&m));
            }
            if due == Some(budget::Due::End) {
                return Flow::Done;
            }
            // Held until the reply ends: a reply that turns out to be a dismissal is never shown.
            let answering_reminder = self.messages.ends_with_reminder();
            let (reply, dismissed) = self.stream_failover(cancel, answering_reminder, runtime_limit).await;
            let msg = match reply {
                Ok(m) => m,
                Err(ProviderError::Aborted) => return Flow::Aborted,
                Err(ProviderError::Overflow(m)) => {
                    if st.overflow == Overflow::Compacted {
                        self.error("context overflow after compaction");
                        return Flow::Failed;
                    }
                    st.overflow = Overflow::Compacted;
                    match self.compact(None, cancel).await {
                        Outcome::Done => {
                            st.compaction = CompactionCheck::Skip;
                            continue;
                        }
                        Outcome::Skipped(_) => {
                            self.error(format!("error: {m}"));
                            return Flow::Failed;
                        }
                        Outcome::Failed(_) if cancel.is_cancelled() => return Flow::Aborted,
                        Outcome::Failed(e) => {
                            self.report_compaction_failure(e, cancel);
                            return Flow::Failed;
                        }
                    }
                }
                Err(e) => {
                    self.error(format!("error: {e}"));
                    return Flow::Failed;
                }
            };
            if !dismissed {
                self.emit(AgentEvent::BlockEnd);
            }
            let calls = tool_calls(&msg);
            let stop = match &msg {
                Message::Assistant { stop_reason, .. } => *stop_reason,
                _ => StopReason::Stop,
            };
            let prose_question = stop == StopReason::Stop
                && calls.is_empty()
                && matches!(&msg, Message::Assistant { content, .. } if ask_nudge::asks_in_prose(&text_of(content)));
            self.record_reply(msg, stop);
            if stop != StopReason::ToolUse && !calls.is_empty() {
                // A truncated reply: its tool calls never run, but each still needs a result.
                for (id, name, args) in &calls {
                    self.emit_skipped(id, name, args, SKIP_TRUNCATED);
                }
            }
            if stop != StopReason::ToolUse || calls.is_empty() {
                match self.settle_pass(stop, prose_question, &mut st.todo_nags) {
                    Some(flow) => return flow,
                    None => continue,
                }
            }
            let bg = self.start_bg_autocompact(cancel);
            let yielded = self.run_calls(calls, cancel).await;
            if let Some(bg) = bg {
                self.finish_bg_autocompact(bg, cancel).await;
            }
            if cancel.is_cancelled() {
                return Flow::Aborted;
            }
            if self.ports.inbox.borrow().stop {
                return Flow::Stopped;
            }
            // A successful yield is the subagent's result; another request would only produce an unused reply.
            if yielded || self.plan.exec_plan.is_some() {
                return Flow::Done;
            }
            self.take_steer();
            self.take_jobs();
            self.take_notify();
        }
    }

    pub(super) async fn stream_failover(
        &mut self,
        cancel: &CancellationToken,
        answering_reminder: bool,
        mut runtime_limit: Option<String>,
    ) -> (Result<Message, ProviderError>, bool) {
        self.sync_reloaded_config();
        let chain = self.model.chain.clone();
        let mut candidate = self.model.model.clone();
        let mut index = chain.as_ref().map_or(0, |c| c.index);
        let mut switched = false;
        let mut override_level: Option<(Thinking, Thinking)> = None;
        // Recovery from a reasoning-only refusal: one resample, then the chain, then one request
        // of the refusing model at a lower effort.
        let mut resampled = false;
        let mut refused = None;
        let mut lowered = None;
        loop {
            if cancel.is_cancelled() {
                if let Some((old, level)) = override_level
                    && self.model.live_thinking.get() == level
                {
                    self.model.live_thinking.set(old);
                }
                if switched {
                    self.emit(AgentEvent::FailoverEnd { model: self.model.model.id.clone(), success: false });
                }
                return (Err(ProviderError::Aborted), false);
            }
            let threshold = chain.as_ref().map(|c| std::time::Duration::from_millis(c.threshold_ms));
            let result = match runtime_limit.take() {
                Some(msg) => (Err(ProviderError::RateLimit { msg, retry_after: None }), false),
                None => {
                    let next_model = chain.as_ref().is_some_and(|c| index + 1 < c.models.len());
                    self.stream_reply(cancel, answering_reminder, &candidate, threshold, next_model, lowered).await
                }
            };
            if cancel.is_cancelled() {
                if let Some((old, level)) = override_level
                    && self.model.live_thinking.get() == level
                {
                    self.model.live_thinking.set(old);
                }
                if switched {
                    self.emit(AgentEvent::FailoverEnd { model: self.model.model.id.clone(), success: false });
                }
                return (Err(ProviderError::Aborted), false);
            }
            if lowered.is_none() && refused.is_none() && matches!(result.0, Err(ProviderError::ReasoningRefusal)) {
                if !resampled {
                    resampled = true;
                    self.emit_refusal_retry(ProviderError::ReasoningRefusal.to_string());
                    continue;
                }
                refused = Some((candidate.clone(), index, override_level.map(|(_, level)| level)));
            }
            if switched
                && let Ok(Message::Assistant { stop_reason, error_message, usage, .. }) = &result.0
                && matches!(stop_reason, StopReason::Error | StopReason::Aborted)
            {
                let mut usage = usage.clone();
                self.costs.cost.record(&candidate.provider, &candidate.id, &mut usage);
                self.emit_status();
                if let Some((old, level)) = override_level.take()
                    && self.model.live_thinking.get() == level
                {
                    self.model.live_thinking.set(old);
                }
                self.emit(AgentEvent::FailoverEnd { model: self.model.model.id.clone(), success: false });
                let error = if *stop_reason == StopReason::Aborted {
                    ProviderError::Aborted
                } else {
                    ProviderError::Fatal(error_message.clone().unwrap_or_else(|| "candidate response failed".into()))
                };
                return (Err(error), false);
            }
            if result.0.is_ok() && switched {
                self.model.model = candidate;
                self.retire_runtimes();
                if let Some(c) = self.model.chain.as_mut() {
                    c.index = index;
                }
                if let Some(s) = self.session.as_mut() {
                    let mut data = json!(self.model.chain);
                    data["committed_model"] = json!(self.model.model.id);
                    s.custom("model_chain", data);
                }
                self.sync_model_state();
                match override_level {
                    Some((_, level)) if self.model.live_thinking.get() == level => {
                        self.set_thinking_from(level, ThinkingSource::Model)
                    }
                    Some(_) => {}
                    None => self.drop_model_thinking(),
                }
                self.emit(AgentEvent::FailoverEnd { model: self.model.model.id.clone(), success: true });
                return result;
            }
            if let Some((old, level)) = override_level.take()
                && self.model.live_thinking.get() == level
            {
                self.model.live_thinking.set(old);
            }
            let advance = lowered.is_none()
                && matches!(
                    result.0,
                    Err(ProviderError::RateLimit { .. } | ProviderError::Dropped(_) | ProviderError::ReasoningRefusal)
                );
            if !advance {
                if switched {
                    self.emit(AgentEvent::FailoverEnd { model: self.model.model.id.clone(), success: false });
                    // An overflow from an uncommitted candidate must not compact the original
                    // model's history and retry the already rate-limited original.
                    if let Err(ProviderError::Overflow(message)) = &result.0 {
                        return (Err(ProviderError::Fatal(message.clone())), result.1);
                    }
                }
                return result;
            }
            if let Some(c) = chain.as_ref() {
                if let Err(ProviderError::Dropped(why)) = &result.0 {
                    self.notice(why.clone());
                }
                if let Some((spec, level)) = self.next_candidate(c, &mut index, &candidate, cancel) {
                    switched = true;
                    if let Some(level) = level {
                        override_level = Some((self.model.live_thinking.replace(level), level));
                    }
                    candidate = spec;
                    resampled = false;
                    continue;
                }
            }
            if let Some((model, at, level)) = refused.take()
                && let Some(effort) =
                    lower_effort(&model.thinking, level.unwrap_or_else(|| self.model.live_thinking.get()))
                && !cancel.is_cancelled()
            {
                let was_fallback = chain.as_ref().is_some_and(|c| c.index != at);
                if let Some(chain) = chain.as_ref().filter(|_| switched) {
                    if !was_fallback {
                        self.emit(AgentEvent::FailoverEnd { model: self.model.model.id.clone(), success: false });
                    } else if candidate.id != model.id {
                        self.emit(AgentEvent::Failover {
                            from: candidate.id.clone(),
                            to: model.id.clone(),
                            attempt: at,
                            total: chain.models.len() - 1,
                        });
                    }
                }
                (candidate, index, switched) = (model, at, was_fallback);
                if let Some(level) = level {
                    override_level = Some((self.model.live_thinking.replace(level), level));
                }
                lowered = Some(effort);
                self.emit_refusal_retry(format!("the model refused again; one request at {} effort", effort.as_str()));
                continue;
            }
            if switched {
                self.emit(AgentEvent::FailoverEnd { model: self.model.model.id.clone(), success: false });
            }
            if cancel.is_cancelled() {
                return (Err(ProviderError::Aborted), false);
            }
            if chain.is_some() {
                self.notice("no compatible failover models remain");
            }
            return result;
        }
    }

    /// The chain's next usable model after `index`, announced as taking over from `from`.
    fn next_candidate(
        &mut self,
        chain: &ModelChain,
        index: &mut usize,
        from: &ModelSpec,
        cancel: &CancellationToken,
    ) -> Option<(ModelSpec, Option<Thinking>)> {
        while *index + 1 < chain.models.len() && !cancel.is_cancelled() {
            *index += 1;
            let next = &chain.models[*index];
            let (mut spec, level) = match self.ports.providers.resolve(next) {
                Ok(v) => v,
                Err(e) => {
                    self.notice(format!("skipping failover {next}: {e}"));
                    continue;
                }
            };
            if let Some(window) = self.session_window(&spec) {
                spec.set_context_window(window);
            }
            let wire = self.wire_messages();
            let overhead = self.system_tokens() + mu_base::tool::tool_tokens(&self.tool_defs());
            if let Err(reason) = failover_compatibility(&spec, &wire, overhead) {
                self.notice(format!("skipping failover {next}: {reason}"));
                continue;
            }
            self.emit(AgentEvent::Failover {
                from: from.id.clone(),
                to: spec.id.clone(),
                attempt: *index,
                total: chain.models.len() - 1,
            });
            return Some((spec, level));
        }
        None
    }

    /// Tells front ends to drop the refused attempt's partial reply.
    fn emit_refusal_retry(&self, reason: String) {
        self.emit(AgentEvent::Retry { attempt: 1, max_attempts: 1, delay: std::time::Duration::ZERO, reason });
    }

    /// One streamed request over the current history. A reply that answers the ask reminder is held
    /// back while it streams; `dismissed` says it was a dismissal, so the held events are dropped.
    /// `effort` replaces the session's thinking level for this request only.
    async fn stream_reply(
        &mut self,
        cancel: &CancellationToken,
        answering_reminder: bool,
        model: &ModelSpec,
        threshold: Option<std::time::Duration>,
        next_model: bool,
        effort: Option<Thinking>,
    ) -> (Result<Message, ProviderError>, bool) {
        let system = self.system_for(model);
        let sid = self.session_id();
        let defs = self.tool_defs();
        self.memo.sent_prefix = if model.id == self.model.model.id { Some(self.prefix_key(&defs)) } else { None };
        // System text and tools count against the same body limit as images.
        let head_bytes = head_bytes(&system, &defs);
        let wire = self.request_messages(model, head_bytes);
        debug_assert!(mu_base::message::check_tool_pairs(&wire).is_ok(), "unpaired tool calls in the request");
        let mut held = Vec::new();
        let mut failed = Vec::new();
        let produced = &self.produced;
        // How long each stretch of thinking took, for the reply's thinking blocks.
        let mut thinking = (None::<std::time::Instant>, Vec::<u64>::new());
        let sent = std::time::Instant::now();
        let mut first_output = None;
        // Coordinate only the subagent's first request.
        let fanout = std::mem::take(&mut self.run.prompt_cache_fanout);
        let mut trace = RequestTrace::new(&model.id, std::time::Instant::now());
        self.emit(AgentEvent::Request(RequestUpdate::Sent { model: model.id.clone() }));
        let reply = {
            let req = Request {
                model,
                thinking: effort.map_or_else(
                    || self.model.live_thinking.clone(),
                    |level| std::rc::Rc::new(std::cell::Cell::new(level)),
                ),
                system: &system,
                tools: &defs,
                messages: &wire,
                max_tokens: None,
                session_id: Some(&sid),
            };
            let mut claimed = fanout && self.claim_cache_head(&req, cancel).await;
            let tx = self.ports.events.clone();
            let tools = &self.tools;
            let reply = loop {
                let mut ev = |e: StreamEvent| {
                    let now = std::time::Instant::now();
                    match e {
                        StreamEvent::Headers { status } => {
                            trace.headers(status, now);
                            let _ = tx.send(AgentEvent::Request(RequestUpdate::Headers { status }));
                            return;
                        }
                        StreamEvent::Progress => {
                            trace.data(now);
                            let _ = tx.send(AgentEvent::Request(RequestUpdate::Progress));
                            return;
                        }
                        StreamEvent::Text(_)
                        | StreamEvent::Thinking(_)
                        | StreamEvent::ToolCallStart { .. }
                        | StreamEvent::ToolCallDelta { .. } => trace.data(now),
                        StreamEvent::Retry { delay, ref reason, .. } => trace.retry(reason, delay, now),
                        StreamEvent::Notice(_) | StreamEvent::FailedAttemptUsage(_) => {}
                    }
                    let output = matches!(
                        e,
                        StreamEvent::Text(_) | StreamEvent::Thinking(_) | StreamEvent::ToolCallStart { .. }
                    );
                    if output {
                        first_output.get_or_insert(now);
                    }
                    if claimed && output {
                        claimed = false;
                        let _ = tx.send(AgentEvent::CacheHeadSettled { written: true });
                    }
                    if matches!(&e, StreamEvent::Text(t) | StreamEvent::Thinking(t) if !t.trim().is_empty())
                        || matches!(e, StreamEvent::ToolCallStart { .. })
                    {
                        produced.set(true);
                    }
                    match (&e, thinking.0) {
                        (StreamEvent::Thinking(_), None) => thinking.0 = Some(std::time::Instant::now()),
                        (StreamEvent::Thinking(_), Some(_)) => {}
                        (_, Some(began)) => {
                            thinking.1.push(began.elapsed().as_secs());
                            thinking.0 = None;
                        }
                        (_, None) => {}
                    }
                    let e = match e {
                        StreamEvent::Text(t) => AgentEvent::Text(t.into()),
                        StreamEvent::Thinking(t) => AgentEvent::Thinking(t.into()),
                        StreamEvent::ToolCallStart { id, name } => AgentEvent::ToolCallStart {
                            id: id.into(),
                            name: name.into(),
                            builtin: tools.runs_builtin(name),
                        },
                        StreamEvent::ToolCallDelta { id, json } => {
                            AgentEvent::ToolCallDelta { id: id.into(), json: json.into() }
                        }
                        StreamEvent::Retry { attempt, max_attempts, delay, reason } => {
                            AgentEvent::Retry { attempt, max_attempts, delay, reason }
                        }
                        StreamEvent::Notice(m) => AgentEvent::Notice(m),
                        StreamEvent::FailedAttemptUsage(u) => {
                            failed.push(u);
                            return;
                        }
                        StreamEvent::Headers { .. } | StreamEvent::Progress => unreachable!("sent above"),
                    };
                    if answering_reminder {
                        held.push(e);
                    } else {
                        let _ = tx.send(e);
                    }
                };
                // Cancelled alone to abort and resend this request (`Command::RestartRequest`).
                let attempt = cancel.child_token();
                self.ports.inbox.borrow_mut().restart = Some(attempt.clone());
                let reply = match (effort, threshold) {
                    (Some(_), _) => self.ports.providers.stream_once(&req, &attempt, &mut ev).await,
                    (None, Some(limit)) => {
                        self.ports.providers.stream_with_rate_limit(&req, &attempt, &mut ev, limit, next_model).await
                    }
                    (None, None) => self.ports.providers.stream(&req, &attempt, &mut ev).await,
                };
                let restarted =
                    matches!(reply, Err(ProviderError::Aborted)) && attempt.is_cancelled() && !cancel.is_cancelled();
                if !restarted {
                    break reply;
                }
                // The aborted attempt's output is discarded.
                thinking = (None, Vec::new());
                first_output = None;
                held.clear();
                trace.restarted(std::time::Instant::now());
                let _ = tx.send(AgentEvent::Request(RequestUpdate::Restarted));
            };
            self.ports.inbox.borrow_mut().restart = None;
            trace.end(std::time::Instant::now());
            let _ = tx.send(AgentEvent::Request(RequestUpdate::Ended));
            if claimed {
                let _ = tx.send(AgentEvent::CacheHeadSettled { written: reply.is_ok() });
            }
            reply
        };
        if let Some(began) = thinking.0 {
            thinking.1.push(began.elapsed().as_secs());
        }
        self.request_note = if reply.is_ok() { trace.note() } else { None };
        let millis = |d: std::time::Duration| u64::try_from(d.as_millis()).unwrap_or(u64::MAX);
        let reply = reply.map(|mut m| {
            mu_base::message::stamp_thinking(&mut m, &thinking.1);
            if let Message::Assistant { usage, .. } = &mut m {
                usage.duration_ms = Some(millis(sent.elapsed()));
                usage.ttft_ms = first_output.map(|at| millis(at - sent));
            }
            m
        });
        if !failed.is_empty() {
            for mut u in failed {
                self.costs.cost.record(&model.provider, &model.id, &mut u);
            }
            self.emit_status();
        }
        let dismissed = answering_reminder && matches!(&reply, Ok(m) if is_dismissal(m));
        if !dismissed {
            for e in held {
                self.emit(e);
            }
        }
        (reply, dismissed)
    }

    /// Waits for the parent when siblings share a cache prefix. Returns whether to report the outcome.
    async fn claim_cache_head(&self, req: &Request<'_>, cancel: &CancellationToken) -> bool {
        let Some(key) = self.ports.providers.prompt_cache_head_key(req).await else { return false };
        let (reply, go) = tokio::sync::oneshot::channel();
        self.emit(AgentEvent::ClaimCacheHead { key, reply });
        tokio::select! {
            _ = go => {}
            _ = cancel.cancelled() => {}
        }
        true
    }

    /// Stores an assistant reply and refreshes the status line. Context, cost and quota move with
    /// every response, not just at turn end.
    pub(super) fn record_reply(&mut self, msg: Message, stop: StopReason) {
        if matches!(&msg, Message::Assistant { content, .. } if !content.is_empty()) {
            self.produced.set(true);
        }
        let naming = stop == StopReason::ToolUse
            && matches!(&msg, Message::Assistant { content, .. }
            if content.iter().any(|b| matches!(b, Block::ToolCall { name, .. } if name == "name_session")));
        self.push(msg);
        if let Some(note) = self.request_note.take() {
            let note = secrets::redact(&note, &self.cwd).text;
            if let Some(s) = &mut self.session {
                s.custom(REQUEST_NOTE, Value::String(note.clone()));
            }
            self.notice(note);
        }
        if !naming {
            self.request_title();
        }
        self.refresh_model_meta();
        self.tick_quota();
        self.settle_prices();
        self.emit_status();
        if stop == StopReason::Length {
            self.error("[output truncated: max_tokens reached]");
        }
    }

    /// Ends a pass that ran no tool calls. `None` continues the loop: steering, background results and
    /// `mu notify` messages were delivered, or a reminder was added. `Some` ends the run.
    fn settle_pass(&mut self, stop: StopReason, prose_question: bool, todo_nags: &mut u8) -> Option<Flow> {
        let steered = self.take_steer();
        let delivered = self.take_jobs() | self.take_notify();
        if steered || delivered {
            return None;
        }
        if self.ports.inbox.borrow().stop {
            return Some(Flow::Stopped);
        }
        // Stop reminder: the model is about to finish with open todo items. Nudge it to
        // update the list or finish the work, at most twice per run so it cannot loop. Not while a
        // background job runs: ending the turn is how the model waits for it, and its result wakes
        // the next turn.
        let waiting = self.tools.jobs.as_ref().is_some_and(|j| j.running() > 0);
        let open =
            if stop == StopReason::Stop && *todo_nags < 2 && !waiting { self.tools.todo_open() } else { Vec::new() };
        if !open.is_empty() {
            *todo_nags += 1;
            let list = open.iter().map(|c| format!("- {c}")).collect::<Vec<_>>().join("\n");
            self.push(Message::user(&format!(
                "<system-reminder>\nYou stopped with {} open todo item(s):\n{list}\nContinue the work on them, marking each `done` only when you have actually finished it. Do not tick items off that you did not do. `drop` an item that is no longer needed; `block` it (with a reason) if you are waiting on the user or something external. Do not reply to this reminder.\n</system-reminder>",
                open.len()
            )));
            return None;
        }
        // Ask reminder: the turn ends with a decision question in prose. Once per user turn.
        if prose_question && self.ask_nudge_due() {
            self.push_reminder();
            return None;
        }
        Some(Flow::Done)
    }

    /// Writes and approvals separate batches of reads and execs.
    /// Results land in call order. Once the run is cancelled, stopped, steered or a `yield`
    /// succeeded, the rest are skipped with a result. Returns whether a `yield` succeeded.
    async fn run_calls(&mut self, calls: Vec<(String, String, Value)>, cancel: &CancellationToken) -> bool {
        let mut pass = CallPass {
            skip: None,
            yielded: false,
            since: std::time::SystemTime::now(),
            last: calls.len().saturating_sub(1),
            cancel: cancel.clone(),
        };
        let mut batch: Vec<Pending> = Vec::new();
        for (i, (id, name, args)) in calls.into_iter().enumerate() {
            let runnable = pass.skip.is_none()
                && !cancel.is_cancelled()
                && !self.ports.inbox.borrow().stop
                && !self.ports.inbox.borrow().urgent
                && !self.budget.as_ref().is_some_and(|b| b.stopped());
            if !runnable || self.tools.tool_effect(&name, &args) == ToolEffect::Write {
                self.run_batch(&mut batch, cancel, &mut pass).await;
                self.run_alone(i, id, name, args, cancel, &mut pass).await;
                continue;
            }
            let (args, stop) = self.open_tool(&id, &name, args).await;
            // A hook can change a shell command or make it interactive.
            let effect = self.tools.tool_effect(&name, &args);
            if stop.is_some() || effect == ToolEffect::Write {
                self.run_batch(&mut batch, cancel, &mut pass).await;
                let out = self.run_opened(&id, &name, args, stop, None, cancel).await;
                self.after_call(i, &id, &name, out, &mut pass);
                continue;
            }
            match self.verdict_for(&name, &args).await {
                Verdict::Allow => batch.push(Pending { i, id, name, args, effect }),
                verdict => {
                    self.run_batch(&mut batch, cancel, &mut pass).await;
                    let out = self.run_opened(&id, &name, args, None, Some(verdict), cancel).await;
                    self.after_call(i, &id, &name, out, &mut pass);
                }
            }
        }
        self.run_batch(&mut batch, cancel, &mut pass).await;
        pass.yielded
    }

    /// One call on its own, or its skip result.
    async fn run_alone(
        &mut self,
        i: usize,
        id: String,
        name: String,
        args: Value,
        cancel: &CancellationToken,
        pass: &mut CallPass,
    ) {
        // Past 1.5x its budget the run only takes the result: `yield` still lands, nothing else.
        if name != "yield" && self.budget.as_ref().is_some_and(|b| b.stopped()) {
            self.emit_skipped(&id, &name, &args, SKIP_BUDGET);
            return;
        }
        if pass.skip.is_none() {
            if cancel.is_cancelled() {
                pass.skip = Some(SKIP_ABORTED);
            } else if self.ports.inbox.borrow().stop {
                pass.skip = Some(SKIP_STOPPED);
            } else if self.ports.inbox.borrow().urgent {
                pass.skip = Some(SKIP_STEER);
            }
        }
        if let Some(reason) = pass.skip {
            self.emit_skipped(&id, &name, &args, reason);
            return;
        }
        let out = self.run_tool(&id, &name, args, cancel).await;
        self.after_call(i, &id, &name, out, pass);
    }

    /// Runs the calls gathered so far at once and records their results in call order.
    async fn run_batch(&mut self, batch: &mut Vec<Pending>, cancel: &CancellationToken, pass: &mut CallPass) {
        if batch.is_empty() {
            return;
        }
        let items = std::mem::take(batch);
        // One interruptible wait for the group: only the latest registered wait hears the user.
        let guard = items.iter().find_map(|p| self.wait_guard(&p.name, &p.args));
        let wait = guard.as_ref().map(|g| g.token());
        let call = self.call_token(cancel);
        let mut outs: Vec<Option<(ToolOutput, Instant)>> = (0..items.len()).map(|_| None).collect();
        {
            use futures_util::{StreamExt, stream::FuturesUnordered};
            let mut reads = (0..items.len()).filter(|&i| items[i].effect == ToolEffect::Read).peekable();
            let mut execs = (0..items.len()).filter(|&i| items[i].effect == ToolEffect::Exec).peekable();
            let mut unsettled = execs.clone();
            let mut running = FuturesUnordered::new();
            loop {
                // A blocked read must not hold up a later exec. Only earlier execs block it.
                while unsettled.next_if(|&i| outs[i].is_some()).is_some() {}
                let barrier = unsettled.peek().copied().unwrap_or(items.len());
                while !call.is_cancelled()
                    && !wait.as_ref().is_some_and(CancellationToken::is_cancelled)
                    && running.len() < MAX_CONCURRENT_CALLS
                {
                    let Some(i) = reads.next_if(|&i| i < barrier).or_else(|| execs.next()) else { break };
                    let p = &items[i];
                    let fut = self.exec_tool(&p.id, &p.name, &p.args, &call, wait.clone(), None);
                    running.push(async move { (i, fut.await, Instant::now()) });
                }
                let Some((i, out, finished_at)) = running.next().await else { break };
                outs[i] = Some((out, finished_at));
            }
        }
        drop(guard);
        for (p, out) in items.into_iter().zip(outs) {
            let (mut out, finished_at) = out.unwrap_or_else(|| {
                (ToolOutput::err(if cancel.is_cancelled() { SKIP_ABORTED } else { SKIP_STEER }), Instant::now())
            });
            Self::mark_interrupted(&call, cancel, &mut out);
            let out = self.end_tool(&p.id, &p.name, p.args, None, out, finished_at).await;
            self.after_call(p.i, &p.id, &p.name, out, pass);
        }
    }

    /// Records a finished call's result and decides whether the rest of the message is skipped.
    fn after_call(&mut self, i: usize, id: &str, name: &str, mut out: ToolOutput, pass: &mut CallPass) {
        if i == pass.last
            && name != "yield"
            && let Some(status) = self.job_status(pass.since)
        {
            out.text.push_str(&status);
        }
        self.push_result(id, name, &out);
        pass.yielded |= name == "yield" && !out.is_error;
        if pass.cancel.is_cancelled() {
            pass.skip = Some(SKIP_ABORTED);
        } else if self.ports.inbox.borrow().stop {
            pass.skip = Some(SKIP_STOPPED);
        } else if pass.yielded {
            pass.skip = Some(SKIP_YIELDED);
        } else if !self.ports.inbox.borrow().steer.is_empty() {
            pass.skip = Some(SKIP_STEER);
        }
    }
}

/// The most calls of one message that run at the same time.
const MAX_CONCURRENT_CALLS: usize = 8;

/// How far a message's calls have got.
struct CallPass {
    skip: Option<&'static str>,
    yielded: bool,
    since: std::time::SystemTime,
    last: usize,
    cancel: CancellationToken,
}

/// A call that has started and passed the gate, waiting for its group to run.
struct Pending {
    effect: ToolEffect,
    i: usize,
    id: String,
    name: String,
    args: Value,
}

#[cfg(test)]
mod head_bytes_tests {
    use super::head_bytes;
    use mu_base::tool::ToolDef;

    #[test]
    fn head_bytes_counts_the_serialized_schema_but_not_tool_names() {
        let def = |name: &str| ToolDef {
            name: name.into(),
            description: "reads é".into(),
            schema: serde_json::json!({"type": "object", "title": "quote \" and\nnewline ü", "n": [1.5, null]}),
        };
        let defs = [def("read"), def("a_longer_name")];
        let each = defs[0].description.len() + defs[0].schema.to_string().len();
        assert_eq!(head_bytes("system", &defs), 6 + 2 * each);
        assert_eq!(head_bytes("", &[]), 0);
    }
}
