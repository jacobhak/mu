use super::*;
use crate::review;
use mu_base::events::{JobKind, SubagentStatus};
use mu_base::lifecycle::AgentAction;
use mu_base::permissions::{ApprovalDecision, ApprovalRequest, ApprovalScope, PermissionMode};
use mu_session::session::lifecycle::{AgentRefusal, Staged};
use mu_tools::permissions::{GrantOutcome, Verdict};
use std::time::SystemTime;

/// The model's reason when nobody can approve a call.
fn approval_unavailable(name: &str, reason: &str, mode: PermissionMode) -> String {
    let how = reason
        .strip_prefix("rule \"")
        .and_then(|rest| rest.split_once('"'))
        .map(|(pattern, _)| format!("by rule \"{pattern}\""))
        .unwrap_or_else(|| format!("in {} mode", mode.as_str()));
    format!(
        "Not run: {name} needs approval {how} and nobody can approve it in this run. The user can allow it with a [permissions.rules] entry in ~/.mu/config.toml or run with --permissions yolo."
    )
}

fn elapsed_text(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m {}s", secs / 60, secs % 60),
        _ => format!("{}h {}m", secs / 3600, secs % 3600 / 60),
    }
}

impl Agent {
    /// Only the top-level session can choose a model role for a task.
    pub(super) fn delegated_roles(&self) -> Vec<(String, String)> {
        if self.run.subagent || self.run.disable_task_model_override {
            Vec::new()
        } else {
            mu_base::roles::delegated(&self.ports.providers.cfg())
        }
    }

    pub(super) fn native_web_search(&self) -> bool {
        self.policy().permits("web_search")
    }

    pub(super) fn cli_mcp_defs(&self) -> Vec<ToolDef> {
        let mut defs = self.tool_defs();
        defs.retain(|d| d.name != "web_search");
        defs
    }

    pub fn tool_defs(&self) -> Vec<ToolDef> {
        let mut v = self
            .memo
            .base_defs
            .get_or_init(|| {
                let plugins = &self.ports.plugins;
                Tools::definitions().into_iter().chain(plugins.tool_defs()).collect()
            })
            .clone();
        let jobs = self.tools.jobs.is_some();
        if jobs && let Some(d) = v.iter_mut().find(|d| d.name == "bash") {
            *d = Tools::bash_def(true);
        }
        self.sync_mode_tables();
        match self.active_mode() {
            Some(m) => v.push(Tools::exit_def(m)),
            None => {
                let enterable: Vec<(String, String)> = self
                    .ctx
                    .modes
                    .iter()
                    .filter(|m| m.model_entry != context::ModelEntry::Never)
                    .map(|m| (m.name.clone(), m.description.clone()))
                    .collect();
                if !enterable.is_empty() {
                    v.push(Tools::enter_mode_def(&enterable));
                }
            }
        }
        if self.lifecycle.tool_available() {
            v.push(Tools::archive_def());
        }
        let roles: Vec<String> = self.delegated_roles().into_iter().map(|(n, _)| format!("@{n}")).collect();
        *self.tools.delegated.borrow_mut() = roles.clone();
        let role_names: Vec<&str> = roles.iter().map(String::as_str).collect();
        v.push(Tools::task_def(jobs, &self.ctx.agents, &role_names));
        if jobs {
            v.push(Tools::job_cancel_def());
            v.push(Tools::job_status_def());
            v.push(Tools::job_send_def());
            v.push(Tools::wait_def());
        }
        if let Some(o) = self.tools.output_schema.borrow().as_ref() {
            v.push(Tools::yield_def(o));
        }
        let policy = self.policy();
        let github = self.github_enabled();
        v.retain(|d| policy.permits(&d.name) && (github || d.name != "pr_link"));
        if self.tools.tool_arm.get() == Some(mu_base::config::ToolArm::Shell) {
            mu_tools::tools::shell_arm_descriptions(&mut v);
        }
        v
    }

    /// Tells the tools which modes exist: how the model may enter each and which tools exit them.
    pub(super) fn sync_mode_tables(&self) {
        *self.tools.mode_entry.borrow_mut() = self
            .ctx
            .modes
            .iter()
            .map(|m| (m.name.clone(), m.model_entry, m.description.clone(), m.read_only()))
            .collect();
        *self.tools.mode_tools.borrow_mut() =
            self.ctx.modes.iter().map(|m| (m.exit.tool.clone(), m.name.clone())).collect();
    }

    /// The tool limits for this run; enforced in `run_tool` and used to build the advertised list.
    pub fn policy(&self) -> ToolPolicy {
        let mut allow = self.run.allow.clone();
        let mut excluded = self.run.excluded.clone();
        if self.run.no_tools {
            allow = Some(Vec::new());
            if self.tools.output_schema.borrow().is_none() {
                excluded.push("yield");
            }
        }
        if self.run.subagent {
            excluded.push("name_session");
        }
        let mut readonly_bash = false;
        if self.tools.tool_arm.get() == Some(mu_base::config::ToolArm::Shell) {
            excluded.extend(mu_tools::tools::SHELL_ARM_DROPPED);
            // An agent limited to file search (a scout) searches with a read-only shell instead.
            if let Some(a) = allow.as_mut()
                && a.iter().any(|t| t == "grep" || t == "glob")
                && !a.iter().any(|t| t == "bash")
            {
                a.push("bash".into());
                readonly_bash = true;
            }
        }
        ToolPolicy {
            allow,
            excluded,
            readonly_bash,
            depth: mu_tools::tools::task::depth(),
            mode: self.active_mode().map(|m| crate::policy::ModePolicy {
                name: m.name.clone(),
                title: m.title(),
                exit_tool: m.exit.tool.clone(),
                allow: m.allow.clone(),
                deny: m.deny.clone(),
            }),
            mode_tools: self.ctx.modes.iter().map(|m| (m.exit.tool.clone(), m.name.clone())).collect(),
        }
    }

    /// Drops the cached tool list so the next request rebuilds it (after an MCP login added tools).
    pub(crate) fn refresh_tool_defs(&mut self) {
        self.memo.base_defs.take();
    }

    pub(super) fn push_result(&mut self, id: &str, name: &str, out: &ToolOutput) {
        self.push_result_with_origin(id, name, out, self.tools.runs_builtin(name));
    }

    pub(super) fn push_result_with_origin(&mut self, id: &str, name: &str, out: &ToolOutput, builtin: bool) {
        self.push(Message::ToolResult {
            tool_call_id: id.into(),
            tool_name: name.into(),
            content: std::iter::once(Block::text(out.text.clone()))
                .chain(out.images.iter().cloned().map(Block::Image))
                .collect(),
            is_error: out.is_error,
            timestamp: now_ms(),
            details: out.stored_details_with_origin(builtin),
        });
        if let Some((clock, duration_ms @ Some(_))) = self.tool_clocks.remove(id) {
            self.persist_timing(&Timing::Tool { id: id.into(), started_ms: clock.started_ms, duration_ms });
        }
        self.flush_job_timings();
    }

    pub(super) fn emit_tool_start(&mut self, id: &str, name: &str, args: Value, builtin: bool) {
        let clock = Clock::start();
        let started_ms = clock.started_ms;
        self.tool_clocks.insert(id.into(), (clock, None));
        self.emit(AgentEvent::ToolStart { id: id.into(), name: name.into(), args, builtin });
        self.emit(AgentEvent::Timing(Timing::Tool { id: id.into(), started_ms, duration_ms: None }));
    }

    pub(super) fn emit_tool_end(&mut self, id: &str, name: &str, output: ToolOutput, finished_at: Instant) {
        self.emit(AgentEvent::ToolEnd { id: id.into(), name: name.into(), output });
        if let Some((clock, completed)) = self.tool_clocks.get_mut(id) {
            let duration_ms = Some(clock.duration_ms(finished_at));
            *completed = duration_ms;
            let timing = Timing::Tool { id: id.into(), started_ms: clock.started_ms, duration_ms };
            self.emit(AgentEvent::Timing(timing));
        }
    }

    /// Marks a call that will not run: it still gets a visible start, an end and a result.
    pub(super) fn emit_skipped(&mut self, id: &str, name: &str, args: &Value, reason: &str) {
        self.emit(AgentEvent::ToolSkipped { id: id.into() });
        let builtin = self.tools.runs_builtin(name);
        self.emit(AgentEvent::ToolStart { id: id.into(), name: name.into(), args: args.clone(), builtin });
        self.emit(AgentEvent::ToolEnd { id: id.into(), name: name.into(), output: ToolOutput::err(reason) });
        self.push_result(id, name, &ToolOutput::err(reason));
    }

    /// Registers an interruptible wait for this call, when the session has background jobs and the
    /// call can wait: `wait`, or `bash` that is neither `pty` nor `async`. User input releases the
    /// wait without cancelling the work; input queued before this call steers at once instead.
    pub(super) fn wait_guard(&self, name: &str, args: &Value) -> Option<mu_tools::jobs::ActiveWait> {
        let eligible = match name {
            "wait" => true,
            "bash" => args["pty"].as_bool() != Some(true) && args["async"].as_bool() != Some(true),
            _ => false,
        };
        let jobs = self.tools.jobs.clone().filter(|_| eligible)?;
        let guard = jobs.begin_wait();
        if promote_queued(&self.ports.inbox, &self.ports.events) {
            guard.token().cancel();
        }
        Some(guard)
    }

    /// A status block for the model: jobs started before `since` that still run. `None` when there are none.
    pub(super) fn job_status(&self, since: SystemTime) -> Option<String> {
        let running: Vec<_> = self
            .tools
            .jobs
            .as_ref()?
            .snapshot()
            .into_iter()
            .filter(|j| j.state.is_active() && j.started < since)
            .collect();
        let line = |j: &SubagentStatus| {
            let label = match j.kind {
                JobKind::Bash => format!("bash: {}", j.task),
                JobKind::Subagent => format!("{}: {}", j.agent, j.task),
            };
            let secs = since.duration_since(j.started).map_or(0, |d| d.as_secs());
            (mu_base::text::truncate_text(&label, 80), elapsed_text(secs))
        };
        Some(match running.as_slice() {
            [] => return None,
            [one] => {
                let (label, elapsed) = line(one);
                let next = "When it finishes, mu automatically starts your next turn with its result; use `wait` when \
                            you need it now.";
                format!(
                    "\n\n<background-jobs>\n{} ({label}) has been running for {elapsed}.\n{next}\n</background-jobs>",
                    one.name
                )
            }
            many => {
                let items: String = many
                    .iter()
                    .map(|j| {
                        let (label, elapsed) = line(j);
                        format!("- {} ({label}), {elapsed}\n", j.name)
                    })
                    .collect();
                let next = "When each finishes, mu automatically starts your next turn with its result; use `wait` \
                            when you need one now.";
                format!("\n\n<background-jobs>\nStill running:\n{items}{next}\n</background-jobs>")
            }
        })
    }

    /// Replaces secrets in the text of a user message or tool result.
    pub(super) fn redact_message(&self, m: &mut Message) -> Vec<secrets::Hit> {
        mu_base::message::redact_message(m, &self.cwd)
    }

    /// Records what was replaced (names, never values), so how often the filter has to step in can
    /// be measured per session.
    pub(super) fn log_redaction(&mut self, at: &str, hits: &[secrets::Hit]) {
        if hits.is_empty() {
            return;
        }
        if let Some(s) = self.session.as_mut() {
            s.custom("secrets_redacted", json!({"at": at, "hits": hits}));
        }
    }

    /// Replaces secrets in a tool's output before anyone sees it: the UI, plugins, the session and
    /// the model. `note` tells the model what happened.
    pub(super) fn redact_output(&self, out: &mut ToolOutput, note: bool) -> Vec<secrets::Hit> {
        let mut hits = Vec::new();
        let mut red = |s: &mut String| {
            let r = secrets::redact(s, &self.cwd);
            if !r.hits.is_empty() {
                *s = r.text;
                secrets::merge(&mut hits, r.hits);
            }
        };
        match &mut out.meta {
            // Output and mu's notes are redacted apart, so `output_end` still splits them.
            Some(ToolMeta::Bash(m)) if out.text.is_char_boundary(m.output_end.min(out.text.len())) => {
                let end = m.output_end.min(out.text.len());
                let (mut body, mut notes) = (out.text[..end].to_string(), out.text[end..].to_string());
                red(&mut body);
                red(&mut notes);
                m.output_end = body.len();
                out.text = body + &notes;
            }
            _ => red(&mut out.text),
        }
        if let Some(d) = out.display.as_mut() {
            red(d);
        }
        if let Some(d) = out.details.as_mut() {
            secrets::merge(&mut hits, secrets::redact_json(d, &self.cwd));
        }
        if note && !hits.is_empty() {
            out.text.push_str("\n\n");
            out.text.push_str(&secrets::feedback(&hits));
        }
        hits
    }

    pub(super) async fn user_bash(&mut self, cmd: String, include: bool) {
        if !self.ensure_session().await {
            return;
        }
        let cancel = CancellationToken::new();
        self.ports.inbox.borrow_mut().cancel = cancel.clone();
        let clock = self.emit_turn_start();
        let args = json!({"command": cmd});
        let id = "user-bash".to_string();
        self.emit_tool_start(&id, "bash", args.clone(), true);
        let ctx = ToolCtx {
            events: self.ports.events.clone(),
            cancel: cancel.clone(),
            call_id: id.clone(),
            mode: self.active_mode().cloned(),
            wait_interrupt: None,
            command_secret: None,
        };
        let mut out = self.tools.call("bash", &args, &ctx).await;
        let finished_at = Instant::now();
        let hits = self.redact_output(&mut out, false);
        self.log_redaction("user-bash", &hits);
        if !out.is_error {
            self.note_created_prs(&cmd, &out.text);
        }
        if include {
            self.push(Message::user(&format!("I ran `{cmd}`:\n```\n{}\n```", out.text)));
            self.turn_msgs.clear(); // not a model turn: no `turn_end` hook for it
        }
        self.emit_tool_end(&id, "bash", out, finished_at);
        self.emit_turn_end(clock, cancel.is_cancelled(), false);
    }

    /// Puts one tool call to the user. A cancelled turn, or a front end that drops the dialog,
    /// denies it.
    async fn approve(&self, req: ApprovalRequest, cancel: &CancellationToken) -> ApprovalDecision {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.emit(AgentEvent::Approve { request: req, reply: tx });
        tokio::select! {
            biased;
            _ = cancel.cancelled() => ApprovalDecision::Deny { note: None },
            r = rx => r.unwrap_or(ApprovalDecision::Deny { note: None }),
        }
    }

    /// Runs one call alone: hooks, gate, approval, the tool, the hooks after it.
    pub(super) async fn run_tool(
        &mut self,
        id: &str,
        name: &str,
        args: Value,
        cancel: &CancellationToken,
    ) -> ToolOutput {
        let (args, stop) = self.open_tool(id, name, args).await;
        self.run_opened(id, name, args, stop, None, cancel).await
    }

    /// The `tool_call` hooks and the start event, then the run's own limits. `Some` is the output
    /// of a call that will not run. Returns the arguments the hooks left.
    pub(super) async fn open_tool(&mut self, id: &str, name: &str, mut args: Value) -> (Value, Option<ToolOutput>) {
        // More work after `archive` withdraws the agent's claim that it was done.
        if !matches!(name, "archive" | "todo") {
            self.lifecycle.tool_called();
        }
        let mut blocked = None;
        match self.ports.plugins.tool_call_hook(name, args.clone()).await {
            Ok(a) => args = a,
            Err(b) => blocked = Some(b),
        }
        self.sync_reloaded_config();
        let builtin = self.tools.runs_builtin(name);
        if blocked.is_none() && builtin && name == "bash" && !args["secret"].is_null() {
            if args["pty"].as_bool() == Some(true) {
                blocked = Some("Not run: command secrets cannot be used with pty.".into());
            } else if args["cwd"].is_null() || args["cwd"].is_string() {
                // The live shell may change directories between approval and launch.
                let cwd = self.tools.bash_dir(args["cwd"].as_str(), false, args["async"].as_bool() == Some(true));
                match cwd.canonicalize().ok().and_then(|p| p.into_os_string().into_string().ok()) {
                    Some(path) => args["cwd"] = Value::String(path),
                    None => {
                        blocked = Some("Not run: cannot resolve the working directory for this command secret.".into());
                    }
                }
            }
        }
        self.emit_tool_start(id, name, args.clone(), builtin);
        let denied = self.policy().check_call(name, &args).err().or_else(|| secrets::guard(name, &args).err());
        (args, blocked.or(denied).map(ToolOutput::err))
    }

    /// What the permission gate says about a call that is to run.
    pub(super) async fn verdict_for(&mut self, name: &str, args: &Value) -> Verdict {
        let mut warns = Vec::new();
        self.tools.permissions.ensure_project(&self.cwd, &mut warns).await;
        for w in warns {
            self.notice(w);
        }
        self.tools.permissions.check(&self.tools, name, args)
    }

    /// Acts on a verdict: asks the user for an `Ask`. Returns the output of a call that must not run,
    /// the user's note on an approved one, and any one-time command secret supplied for this run.
    pub(super) async fn settle_verdict(
        &mut self,
        id: &str,
        name: &str,
        args: &Value,
        verdict: Verdict,
        cancel: &CancellationToken,
    ) -> (Option<ToolOutput>, Option<String>, Option<(String, mu_common::secret::Secret)>) {
        let mut user_note = None;
        let mut stop = None;
        let mut command_secret = None;
        match verdict {
            Verdict::Allow => {}
            Verdict::Deny(msg) => stop = Some(ToolOutput::err(msg)),
            Verdict::Ask(req) => {
                let mut req = *req;
                req.call_id = id.into();
                if name == "enter_mode" {
                    req.models = self.entry_models(args["mode"].as_str().unwrap_or_default());
                }
                let grant = req.grant.clone();
                let reason = req.reason.clone();
                let secret_req = req.secret.clone();
                if let Some(secret) = &secret_req {
                    // Callers that bypass open_tool must still supply the exact directory the gate used.
                    let error = if args["pty"].as_bool() == Some(true) {
                        Some("Not run: command secrets cannot be used with pty.")
                    } else if args["cwd"].as_str() != Some(secret.cwd.as_str())
                        || !std::path::Path::new(&secret.cwd).is_absolute()
                    {
                        Some("Not run: command secrets require an explicit approved working directory.")
                    } else {
                        None
                    };
                    if let Some(error) = error {
                        return (Some(ToolOutput::err(error)), None, None);
                    }
                }
                match self.approve(req, cancel).await {
                    ApprovalDecision::Allow { scope, note, patterns, model, secret } => {
                        if let Some(sreq) = secret_req {
                            match secret {
                                Some(val) if !val.is_empty() => {
                                    command_secret = Some((sreq.env, val));
                                }
                                Some(_) => {
                                    stop = Some(ToolOutput::err("Not run: no secret was entered."));
                                }
                                None => {
                                    stop = Some(ToolOutput::err(
                                        "Not run: this client cannot prompt for a command secret (update mu, or use pty).",
                                    ));
                                }
                            }
                        } else {
                            if name == "enter_mode" {
                                self.plan.entry_model = model;
                            }
                            if scope != ApprovalScope::Once
                                && let Some(g) = grant
                            {
                                match self.tools.permissions.remember(&g.picked(patterns), scope, true) {
                                    Ok(GrantOutcome::AlreadyCovered(why)) => {
                                        self.notice(format!("approval not saved: already covered ({why})"));
                                    }
                                    Ok(GrantOutcome::Written) => {}
                                    Err(e) => self.notice(format!("could not save the approval: {e}")),
                                }
                            }
                            user_note = note;
                        }
                    }
                    ApprovalDecision::Deny { note: Some(n) } => {
                        let msg = if secret_req.is_some() {
                            "Not run: the user denied this command secret request.".into()
                        } else {
                            format!("Not run: the user denied this {name} call: {n}")
                        };
                        stop = Some(ToolOutput::err(msg));
                    }
                    ApprovalDecision::Deny { note: None } => {
                        cancel.cancel();
                        let msg = if secret_req.is_some() {
                            "Not run: the user cancelled the secret prompt."
                        } else {
                            "Not run: the user denied this call."
                        };
                        stop = Some(ToolOutput::err(msg));
                    }
                    ApprovalDecision::Unavailable => {
                        let msg = if secret_req.is_some() {
                            "Not run: cannot prompt for a command secret in this session (no interactive UI).".into()
                        } else {
                            approval_unavailable(name, &reason, self.tools.permissions.mode())
                        };
                        stop = Some(ToolOutput::err(msg));
                    }
                }
            }
        }
        (stop, user_note, command_secret)
    }

    /// A token for the call(s) about to run: the turn's token plus the one an `Interrupt` cancels.
    /// Already cancelled when an interrupt arrived since the last steering was taken.
    pub(super) fn call_token(&self, turn: &CancellationToken) -> CancellationToken {
        let call = turn.child_token();
        let mut ib = self.ports.inbox.borrow_mut();
        ib.tool_cancel = call.clone();
        if ib.urgent {
            call.cancel();
        }
        call
    }

    /// Tells the model a call ended because an `Interrupt` cancelled it, not the turn.
    pub(super) fn mark_interrupted(call: &CancellationToken, turn: &CancellationToken, out: &mut ToolOutput) {
        if call.is_cancelled() && !turn.is_cancelled() {
            out.text.push_str("\n\n[interrupted: a new message arrived, so this call was cancelled]");
        }
    }

    /// The tool itself; a panic becomes an error result. `wait` releases an interruptible wait.
    pub(super) async fn exec_tool(
        &self,
        id: &str,
        name: &str,
        args: &Value,
        cancel: &CancellationToken,
        wait: Option<CancellationToken>,
        command_secret: Option<(String, mu_common::secret::Secret)>,
    ) -> ToolOutput {
        let ctx = ToolCtx {
            events: self.ports.events.clone(),
            cancel: cancel.clone(),
            call_id: id.into(),
            mode: self.active_mode().cloned(),
            wait_interrupt: wait,
            command_secret,
        };
        let secret_call = ctx.command_secret.is_some();
        match mu_common::unwind::catch_future(self.tools.call(name, args, &ctx)).await {
            Ok(o) => o,
            Err(_) if secret_call => ToolOutput::err("Command secret tool call failed."),
            Err(p) => {
                let msg = p
                    .downcast_ref::<&str>()
                    .map(|s| s.to_string())
                    .or_else(|| p.downcast_ref::<String>().cloned())
                    .unwrap_or_else(|| "unknown panic".into());
                ToolOutput::err(format!("tool panicked: {msg}"))
            }
        }
    }

    /// The rest of `run_tool` for a call `open_tool` has started. `stop`: it will not run. `verdict`:
    /// the gate's answer when the caller already asked it.
    pub(super) async fn run_opened(
        &mut self,
        id: &str,
        name: &str,
        args: Value,
        stop: Option<ToolOutput>,
        verdict: Option<Verdict>,
        cancel: &CancellationToken,
    ) -> ToolOutput {
        let mut user_note = None;
        let out = match stop {
            Some(o) => o,
            None => {
                let verdict = match verdict {
                    Some(v) => v,
                    None => self.verdict_for(name, &args).await,
                };
                let (stop, note, command_secret) = self.settle_verdict(id, name, &args, verdict, cancel).await;
                user_note = note;
                match stop {
                    Some(o) => o,
                    None => {
                        // Only the call itself is interruptible: the approval above is not.
                        let guard = self.wait_guard(name, &args);
                        let call = self.call_token(cancel);
                        let mut out = self
                            .exec_tool(id, name, &args, &call, guard.as_ref().map(|g| g.token()), command_secret)
                            .await;
                        Self::mark_interrupted(&call, cancel, &mut out);
                        out
                    }
                }
            }
        };
        self.end_tool(id, name, args, user_note, out, Instant::now()).await
    }

    /// Redaction, the `tool_result` hooks, plan and todo effects and the end event for a finished call.
    pub(super) async fn end_tool(
        &mut self,
        id: &str,
        name: &str,
        args: Value,
        user_note: Option<String>,
        mut out: ToolOutput,
        finished_at: Instant,
    ) -> ToolOutput {
        if let Some(n) = user_note {
            out.text.push_str(&format!("\n\nUser note: {n}"));
        }
        let hits = self.redact_output(&mut out, true);
        self.log_redaction(&format!("tool:{name}"), &hits);
        if name == "web_search"
            && !out.is_error
            && let Some(urls) = out.details.as_ref().and_then(|d| d["searchUrls"].as_array())
        {
            for url in urls.iter().filter_map(Value::as_str).map(str::trim) {
                if !url.contains(char::is_whitespace) {
                    self.tools.permissions.note_search_result(url);
                }
            }
        }
        if name == "bash"
            && !out.is_error
            && let Some(command) = args["command"].as_str()
        {
            self.note_created_prs(command, &out.text);
        }
        let builtin_call = self.tools.runs_builtin(name);
        let sub = format!("tool_result:{name}");
        for (_, v) in self
            .ports
            .plugins
            .hook(&sub, json!({"name": name, "arguments": args, "content": out.text, "isError": out.is_error}))
            .await
        {
            if let Some(a) = v["append"].as_str().filter(|a| !a.is_empty()) {
                out.text.push_str("\n\n");
                out.text.push_str(a);
            }
        }
        let details = out.details.clone();
        if let Some(d) = details.as_ref() {
            if name == "archive" && !out.is_error && builtin_call {
                self.stage_archive(d, &mut out);
            }
            if name == "name_session"
                && !out.is_error
                && let Some(title) = d["title"].as_str()
            {
                if self.title.text.is_some() {
                    out = ToolOutput::err("Session already has a title.");
                } else {
                    self.apply_title(&self.session_id(), title.to_owned());
                }
            }
            if let Some(name) = d["enterMode"].as_str()
                && !out.is_error
                && self.plan.mode.is_none()
            {
                self.enter_mode(name, true).await;
            }
            if let Some(dir) = d["setCwd"].as_str()
                && !out.is_error
            {
                self.set_cwd(PathBuf::from(dir), cwd::Why::Model).await;
            }
            self.apply_mode_action(d, &mut out).await;
            if !out.is_error {
                self.apply_pr_link(&d["prLink"]);
            }
        }
        if name == "enter_mode" {
            self.plan.entry_model = None;
        }
        if name == "todo" && !out.is_error {
            self.emit(AgentEvent::Todo(self.tools.todo_json()));
        }
        if name == "yield"
            && let Some(limit) = self.run.yield_error_limit
        {
            let inbox = self.ports.inbox.borrow();
            if !out.is_error {
                self.yield_errors = 0;
            } else if !inbox.cancel.is_cancelled() && !inbox.stop {
                self.yield_errors += 1;
                if self.yield_errors >= limit {
                    out.details = Some(
                        json!({"yieldErrorLimit": format!("the model's yield was rejected {limit} times; last error: {}", out.text)}),
                    );
                    inbox.cancel.cancel();
                }
            }
        }
        self.emit_result(id, name, &mut out, finished_at);
        out
    }

    pub(super) fn emit_result(&mut self, id: &str, name: &str, out: &mut ToolOutput, finished_at: Instant) {
        self.emit_tool_end(
            id,
            name,
            ToolOutput {
                text: out.text.clone(),
                is_error: out.is_error,
                display: out.display.clone(),
                details: out.details.clone(),
                meta: out.meta.clone(),
                images: out.images.clone(),
                changes: std::mem::take(&mut out.changes),
            },
            finished_at,
        );
    }

    /// Stages what the `archive` tool asked for and says so in its result.
    fn stage_archive(&mut self, details: &Value, out: &mut ToolOutput) {
        let Ok(action) = serde_json::from_value::<AgentAction>(details["archive"].clone()) else { return };
        let (text, is_error) = match self.lifecycle.agent_archive(action) {
            Ok(Staged::Offer) => ("The session will offer to archive after a successful reply.", false),
            Ok(Staged::Archive) => {
                ("Scheduled to archive after a successful reply. Another tool call cancels this request.", false)
            }
            Ok(Staged::UserRequestPending) => ("Already scheduled to archive when finished.", false),
            Err(AgentRefusal::NotAuthorized) => (
                "Not staged: nothing the user invoked authorizes archiving. Call `archive` with action `offer` to let the user decide.",
                true,
            ),
            Err(AgentRefusal::NoWork) => ("Not staged: this session cannot be archived now.", true),
        };
        out.text.insert_str(0, text);
        out.is_error = is_error;
    }

    /// Acts on an exit tool's result: the document is started, kept as the review base, parked, or the mode ends.
    async fn apply_mode_action(&mut self, d: &Value, out: &mut ToolOutput) {
        let decision = mode_action(d);
        let mode = d["mode"].as_str().unwrap_or("plan").to_string();
        let noun = context::capitalize(self.ctx.mode(&mode).map_or("plan", |m| m.noun()));
        let (base, now) = match decision {
            Some(ModeAction::Execute { .. } | ModeAction::Compact { .. } | ModeAction::Keep { .. }) => {
                (mu_base::git::snapshot_tree(&self.cwd).await.ok(), now_ms())
            }
            _ => (None, 0),
        };
        match decision {
            Some(k @ (ModeAction::Execute { .. } | ModeAction::Compact { .. })) => {
                let (_, saved) = self.save_plan(d).await;
                let stored = match saved {
                    Ok(m) => Some(m.id),
                    Err(e) => {
                        self.error(format!("could not save the {}: {e}", noun.to_lowercase()));
                        None
                    }
                };
                self.plan.exec_plan = Some(ExecPlan {
                    content: d["content"].as_str().unwrap_or_default().into(),
                    title: d["title"].as_str().unwrap_or_default().into(),
                    uri: d["uri"].as_str().unwrap_or_default().into(),
                    decision: k,
                    base,
                    approved_at: now,
                    stored,
                    mode,
                });
            }
            Some(k @ ModeAction::Keep { .. }) => {
                let (store, saved) = self.save_plan(d).await;
                match saved {
                    Ok(m) => {
                        let session = self.session.as_ref().map(|s| s.path.clone());
                        if let Err(e) = store.approve(&m.id, k.wire_name(), session.as_deref()) {
                            self.error(format!("could not record the approval: {e}"));
                        }
                    }
                    Err(e) => self.error(format!("could not save the {}: {e}", noun.to_lowercase())),
                }
                self.set_review_base(review::ReviewBase {
                    tree: base,
                    plan_uri: d["uri"].as_str().map(String::from),
                    since: now,
                });
                self.exit_mode();
                if let Some(m) = k.model() {
                    self.continue_with(m);
                }
            }
            Some(ModeAction::Exit) => self.exit_mode(),
            Some(ModeAction::Park) => {
                let (store, saved) = self.save_plan(d).await;
                match saved {
                    Ok(m) => {
                        let by_model = self.plan.mode.as_ref().is_some_and(|p| p.by_model);
                        self.exit_mode_keeping_model();
                        self.plan.stored_plan = None;
                        self.emit(AgentEvent::PlanParked { id: m.id.clone(), path: store.md_path(&m.id) });
                        if by_model {
                            out.text = format!(
                                "{noun} parked as `{0}`; approve it with /plans or `mu plan approve {0}`. Continue with what the user asked, or end your turn.",
                                m.id
                            );
                        } else {
                            out.text.push_str(&format!(
                                " Parked as `{0}`; approve it with /plans or `mu plan approve {0}`.",
                                m.id
                            ));
                        }
                    }
                    Err(e) => *out = ToolOutput::err(format!("Could not park the {}: {e}", noun.to_lowercase())),
                }
            }
            _ => {}
        }
    }
}

/// Reads the action an exit tool's result records in its details: the tool boundary.
fn mode_action(d: &Value) -> Option<ModeAction> {
    let model = d["model"].as_str().map(String::from);
    Some(match d["modeAction"].as_str()? {
        "execute" => ModeAction::Execute { model },
        "compact" => ModeAction::Compact { model },
        "keep" => ModeAction::Keep { model },
        "park" => ModeAction::Park,
        "exit" => ModeAction::Exit,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_tools::permissions::Access;
    use mu_tools::plugin::manifest::{Lifetime, Manifest, ToolSpec};

    #[test]
    fn formats_elapsed_time() {
        assert_eq!(elapsed_text(0), "0s");
        assert_eq!(elapsed_text(59), "59s");
        assert_eq!(elapsed_text(65), "1m 5s");
        assert_eq!(elapsed_text(3725), "1h 2m");
    }

    #[test]
    fn fetch_permission_uses_search_details_not_the_answer() {
        mu_testutil::block_on_local(async {
            let (mut a, _events) = crate::testing::agent(vec![]);
            let web = Manifest {
                name: "web".into(),
                command: vec!["mu-web".into()],
                lifetime: Lifetime::Session,
                hooks: vec![],
                required_hooks: vec![],
                provider: None,
                tools: vec![ToolSpec::inline("fetch".into(), String::new(), json!({})).with_access(Access::Read)],
                timeout: std::time::Duration::from_secs(5),
                dir: a.cwd.clone(),
            };
            let (tx, _) = tokio::sync::mpsc::unbounded_channel();
            a.tools.plugins = mu_tools::plugin::host::PluginHost::new(vec![web], vec![], tx, Default::default());
            a.tools.permissions.set_mode(PermissionMode::Ask);

            let prose = "See also:\n\n## Sources\n[1] Unverified\n    https://answer.example/";
            a.end_tool("legacy", "web_search", json!({}), None, ToolOutput::ok(prose), Instant::now()).await;
            let mut out = ToolOutput::ok(prose);
            out.details = Some(json!({"searchUrls": [
                "https://source.example/p",
                "https://citation.example/p",
                "https://invalid.example/\nhttps://second-line.example/",
            ]}));
            a.end_tool("search", "web_search", json!({}), None, out, Instant::now()).await;
            let mut failed = ToolOutput::err("failed search");
            failed.details = Some(json!({"searchUrls": ["https://failed.example/"]}));
            a.end_tool("failed", "web_search", json!({}), None, failed, Instant::now()).await;

            let fetch = |url: &str| a.tools.permissions.check(&a.tools, "fetch", &json!({"url": url}));
            for url in ["https://source.example/x", "https://citation.example/x"] {
                assert!(matches!(fetch(url), Verdict::Allow), "{url}");
            }
            for url in ["https://answer.example/", "https://second-line.example/", "https://failed.example/"] {
                assert!(matches!(fetch(url), Verdict::Ask(_)), "{url}");
            }
        });
    }
}
