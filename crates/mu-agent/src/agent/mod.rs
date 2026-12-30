mod antigravity;
mod autocompact;
mod budget;
mod claude;
mod codex;
mod compaction;
mod cwd;
#[cfg(test)]
mod cwd_tests;
mod history;
mod images;
mod mcp_http_loopback;
mod state;
pub use render::Rendered;
use state::{
    CompactionFlow, Costs, Mailbox, Memo, ModelChain, ModelChange, ModelState, PlanFlow, Ports, SharedInbox,
    TitleState, new_inbox,
};
pub use state::{RunConfig, SystemPromptMode, SystemPromptOverride, ThinkingSource};
use std::cell::{Cell, RefCell};
mod inbox;
use inbox::{inbox_cmd, promote_queued, report_dropped, steer_now};
mod lifecycle;
pub use lifecycle::LOCKED_REQUEST;
use lifecycle::Lifecycle;
#[cfg(test)]
mod admission_tests;
#[cfg(test)]
mod lifecycle_tests;
#[cfg(test)]
mod loop_tests;
#[cfg(test)]
mod permissions_tests;
mod plan;
mod prs;
#[cfg(test)]
mod queue_tests;
mod render;
mod review;
mod rewind;
mod session;
mod status;
mod title;
#[cfg(test)]
mod tool_arm_tests;
mod tool_exec;
mod turn;
use self::compaction::{Outcome, estimate_tokens};
use self::history::History;
use crate::plans;
use crate::policy::ToolPolicy;
use crate::prompt::{self, PromptInput};
use mu_base::ask_nudge;
use mu_base::config::{Configs, watch::ConfigWatcher};
use mu_base::events::{AgentEvent, Command, EventTx, ModeAction, PlanMeta, QueueState, StatusSnapshot, Timing};
use mu_base::git;
use mu_base::mem;
use mu_base::message::UserInput;
use mu_base::message::{Block, Message, StopReason, events_of, is_dismissal, now_ms, text_of, tool_calls};
use mu_base::models::{ModelSpec, Thinking};
use mu_base::permissions::PermissionMode;
use mu_base::request::{RequestTrace, RequestUpdate};
use mu_base::secrets;
use mu_base::tool::{ToolDef, ToolMeta, ToolOutput};
use mu_base::usage_line::{UsageTally, history_extras};
use mu_common::paths::Home;
use mu_provider::model::cost::CostLedger;
use mu_provider::model::pricing;
use mu_provider::provider::client::Providers;
use mu_provider::provider::types::{ProviderError, Request, StreamEvent};
use mu_session::session::file::SessionFile;
use mu_session::session::format::TitleSource;
use mu_session::session::lifecycle::Interruption;
use mu_tools::context::{self, Context};
use mu_tools::jobs::{self, JobsHandle};
use mu_tools::permissions::Permissions;
use mu_tools::plugin::host::{InitParams, PluginHost};
use mu_tools::tools::{ToolCtx, Tools};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::rc::Rc;
use std::time::Instant;

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio_util::sync::CancellationToken;

pub struct Agent {
    tools: Tools,
    cwd: PathBuf,
    /// The directory the agent started in: `/new` and quitting go back to it (`[cwd] restore`).
    origin_cwd: PathBuf,
    ctx: Rc<Context>,
    session: Option<SessionFile>,
    pub(crate) messages: History,
    ports: Ports,
    lifecycle: Lifecycle,
    model: ModelState,
    title: TitleState,
    plan: PlanFlow,
    mail: Mailbox,
    run: RunConfig,
    pending_config: PendingConfig,
    costs: Costs,
    compaction: CompactionFlow,
    memo: Memo,
    plugin_ctx: BTreeMap<String, String>,
    resumed: bool,
    user_turn: u32,
    turn_msgs: Vec<Value>,
    pass_error: Cell<Option<String>>,
    yield_errors: u32,
    /// The model produced something for the pass's prompt.
    produced: Cell<bool>,
    /// The prompt of the running pass, while it could still be withdrawn.
    unanswered: Option<rewind::Unanswered>,
    /// An interactive prompt as typed, before `accept_prompt` moved its pastes to files.
    typed: Option<(UserInput, Option<u64>)>,
    tool_clocks: BTreeMap<String, (Clock, Option<u64>)>,
    usage_tally: UsageTally,
    /// A subagent's soft request budget; `None` on every other run.
    budget: Option<budget::Budget>,
    /// Warm local Claude Code CLI subprocess, when driving a `claude-code/...` model.
    claude: Option<claude::ClaudeRuntime>,
    /// Latest `claude_runtime_v1` checkpoint on the active chain for exact `--resume`.
    claude_checkpoint: Option<claude::ClaudeCheckpoint>,
    /// Warm local Antigravity ACP subprocess, when driving an `antigravity/...` model.
    antigravity: Option<antigravity::AntigravityRuntime>,
    /// Latest `antigravity_runtime_v1` checkpoint on the active chain for `session/resume`.
    antigravity_checkpoint: Option<antigravity::AntigravityCheckpoint>,
    /// How long an Antigravity MCP `tools/call` is held open before the turn is parked; tests shorten it.
    antigravity_call_grace: std::time::Duration,
    /// Warm local Codex `app-server` subprocess, when driving a `codex/...` model.
    codex: Option<codex::CodexRuntime>,
    /// Latest `codex_runtime_v1` checkpoint on the active chain for `thread/resume`.
    codex_checkpoint: Option<codex::CodexCheckpoint>,
    /// Test seam: the executable `/review` runs as its child instead of this mu.
    #[cfg(test)]
    review_child: Option<PathBuf>,
    /// What the last streamed request's stalls and retries leave on its reply.
    request_note: Option<String>,
}

struct Clock {
    started_ms: i64,
    start: Instant,
}

impl Clock {
    fn start() -> Self {
        Self { started_ms: now_ms(), start: Instant::now() }
    }

    fn duration_ms(&self, end: Instant) -> u64 {
        end.duration_since(self.start).as_millis().try_into().unwrap_or(u64::MAX)
    }
}

pub struct ModeState {
    name: String,
    prev_model: Option<String>,
    prev_chain: Option<ModelChain>,
    prev_thinking: Thinking,
    prev_thinking_source: ThinkingSource,
    /// The model entered the mode itself (`enter_mode`), so it may carry on after a park.
    by_model: bool,
}

struct ExecPlan {
    content: String,
    title: String,
    /// `local://<slug>-<document>.md`
    uri: String,
    decision: ModeAction,
    /// The mode that wrote the document.
    mode: String,
    /// Tree snapshot at approval, the base for `/review`.
    base: Option<String>,
    approved_at: i64,
    /// The id of the plan in the store, when it has one.
    stored: Option<String>,
}

/// The session entry keeping the note on a reply that stalled or retried.
const REQUEST_NOTE: &str = "muRequestNote";

/// How a turn begins.
enum Start {
    User(UserInput),
    /// A message mu sends itself; the UI does not echo it.
    Synthetic(UserInput),
    /// Only delivers finished background jobs.
    Wake,
    /// Begins executing an approved plan.
    Plan(ExecPlan),
    /// `/retry`: resends the request the last turn left unanswered, adding no message.
    Retry,
}

/// One pass of a turn: a prompt to run, a wake-up that delivers what finished meanwhile, or the
/// re-issued request of a failed one.
enum Step {
    /// `synthetic`: a message mu sends itself, which the UI does not echo.
    Prompt {
        input: UserInput,
        synthetic: bool,
    },
    Wake,
    /// `/retry`: the history already ends where the request belongs, so there is nothing to add.
    Retry,
}

pub(super) fn apply_system_prompt(base: String, custom: Option<&SystemPromptOverride>) -> String {
    match custom {
        None => base,
        Some(SystemPromptOverride { mode: SystemPromptMode::Override, content }) => content.clone(),
        Some(SystemPromptOverride { mode: SystemPromptMode::Append, content }) if content.is_empty() => base,
        Some(SystemPromptOverride { mode: SystemPromptMode::Append, content }) => format!("{base}\n\n{content}"),
    }
}

/// The hidden prompt that starts executing an approved document.
fn plan_prompt(p: &ExecPlan, m: &context::ModeDef) -> String {
    let context = if !matches!(p.decision, ModeAction::Execute { .. }) {
        format!("- History usable; the {} below authoritative if it conflicts with earlier exploration.\n", m.noun())
    } else {
        String::new()
    };
    // Rendered before the document goes in, so placeholders the document itself mentions stay as written.
    m.render(&m.exit.approved)
        .replace("{{context}}", &context)
        .replace("{{path}}", &p.uri)
        .replace("{{document}}", p.content.trim_end())
}

/// Starts a detached `mu deliver` for a plan, in `cwd`, for `session`. `Ok` is what it printed; `Err` is what to show.
pub type DeliverFn =
    Rc<dyn Fn(String, PathBuf, PathBuf) -> Pin<Box<dyn std::future::Future<Output = Result<String, String>>>>>;

pub struct AgentInit {
    pub providers: Rc<Providers>,
    pub plugins: Rc<PluginHost>,
    pub cwd: PathBuf,
    pub ctx: Rc<Context>,
    pub model: ModelSpec,
    pub thinking: Thinking,
    pub events: EventTx,
    pub deliver: DeliverFn,
    pub run: RunConfig,
}

const SKIP_STOPPED: &str = "Skipped: the run was stopped so the user can take over";
const SKIP_ABORTED: &str = "Tool call aborted by user";
const SKIP_STEER: &str = "Skipped: the user sent a new message";
const SKIP_YIELDED: &str = "Skipped: the result was already submitted with `yield`";
const SKIP_TRUNCATED: &str = "Tool call not executed: output was truncated (max_tokens)";
const SKIP_BUDGET: &str = "Skipped: the run is past its request budget, deliver the final result";

/// Tools a headless front end never offers: nobody is there to answer `ask`, let the model switch mode
/// or see charts, diagrams and artifacts.
pub const HEADLESS_EXCLUDED: [&str; 5] = ["ask", "enter_mode", "chart", "diagram", "present"];

/// How a loop pass ended.
enum Flow {
    Done,
    Aborted,
    Failed,
    /// A headless run was asked to stop: ended at a boundary, session paired and resumable.
    Stopped,
}

async fn recv_opt(rx: &mut Option<UnboundedReceiver<()>>) -> Option<()> {
    match rx {
        Some(r) => r.recv().await,
        None => std::future::pending().await,
    }
}

/// Commands read while a turn runs; see `drive`.
struct Queue {
    rx: UnboundedReceiver<Command>,
    inbox: SharedInbox,
    backlog: std::collections::VecDeque<Command>,
    jobs: Option<Rc<JobsHandle>>,
    events: EventTx,
    live: Rc<std::cell::Cell<Thinking>>,
    persistent: Rc<std::cell::Cell<bool>>,
    perms: Rc<Permissions>,
    reload: Option<ConfigReload>,
    config_changes: Option<UnboundedReceiver<()>>,
    lifecycle: Lifecycle,
}

impl Queue {
    fn reload_config(&self, report: bool) {
        if let Some(reload) = &self.reload {
            reload.apply(report);
        }
    }

    /// A message read while a turn runs. It invalidates what was asked of the current work at once,
    /// and is queued only if that could be recorded; otherwise it goes back to its sender.
    fn deliver(&mut self, cmd: Command, origin: Option<u64>) {
        let (cmd, reply) = unwrap_submit(cmd);
        let (Command::Prompt(input) | Command::Steer(input) | Command::FollowUp(input) | Command::Interrupt(input)) =
            &cmd
        else {
            return;
        };
        let admitted = if input.valid_paste_ranges() {
            self.lifecycle.accept().map_err(|e| format!("cannot save the session state: {e}"))
        } else {
            Err("invalid paste ranges".into())
        };
        if let Err(why) = admitted {
            let _ = self.events.send(AgentEvent::Error(format!("message not sent: {why}")));
            if let Some(reply) = reply {
                let _ = reply.send(false);
            } else {
                let _ = self.events.send(AgentEvent::QueuedDropped(vec![input.clone()]).to_origin(origin));
            }
            return;
        }
        if let Some(reply) = reply {
            let _ = reply.send(true);
        }
        if let Command::Interrupt(input) = cmd {
            if let Some(j) = &self.jobs {
                j.interrupt_wait();
            }
            steer_now(Command::Steer(input), origin, &self.inbox, &self.events);
            let mut ib = self.inbox.borrow_mut();
            ib.urgent = true;
            ib.tool_cancel.cancel();
        } else if self.jobs.as_ref().is_some_and(|j| j.interrupt_wait()) {
            // An active interruptible wait is released by the new message, which steers the
            // turn; the work behind the wait keeps running.
            steer_now(cmd, origin, &self.inbox, &self.events);
        } else if let Err(c) = inbox_cmd(cmd, origin, &self.inbox, &self.events) {
            self.backlog.push_back(c.with_origin(origin));
        }
    }

    fn config_changed(&mut self, changed: Option<()>) {
        if changed.is_some() {
            self.reload_config(false);
        } else {
            self.config_changes = None;
        }
    }
}

/// The message of a command, and who waits to hear whether it was accepted.
fn unwrap_submit(cmd: Command) -> (Command, Option<tokio::sync::oneshot::Sender<bool>>) {
    match cmd {
        Command::Submit(s) => (s.command, Some(s.reply)),
        other => (other, None),
    }
}

/// Reports a new mode to the front end and the transcript.
fn announce_mode(events: &EventTx, m: PermissionMode) {
    let _ = events.send(AgentEvent::PermissionMode(m));
    let _ = events.send(AgentEvent::Notice(format!("permissions: {}", m.as_str())));
}

/// Runs `fut` while accepting commands and config changes. Commands that need exclusive
/// access to the agent queue in `backlog`.
async fn drive<F: std::future::Future<Output = T>, T>(fut: F, q: &mut Queue) -> T {
    tokio::pin!(fut);
    let mut open = true;
    let out = loop {
        tokio::select! {
            res = &mut fut => break res,
            changed = recv_opt(&mut q.config_changes) => q.config_changed(changed),
            c = q.rx.recv(), if open => match c.map(Command::split_origin) {
                Some((_, Command::KillJobs(id))) => {
                    let n = q.jobs.as_ref().map_or(0, |j| j.kill(id.as_deref()));
                    let _ = q.events.send(AgentEvent::Notice(format!("killed {n} job(s)")));
                }
                Some((_, Command::SetPermissionMode(m))) => {
                    // The gate checks per call, so this applies to the next call of this turn.
                    q.perms.set_mode(m);
                    announce_mode(&q.events, m);
                }
                Some((_, Command::Lifecycle(call))) => q.lifecycle.apply(*call),
                Some((_, Command::Attention(request))) => q.lifecycle.attention(request),
                Some((_, Command::ReloadConfig)) => q.reload_config(true),
                Some((_, Command::Compact(focus))) => {
                    q.inbox.borrow_mut().compact = Some(focus);
                }
                Some((_, Command::SetModel(sel))) => {
                    let changes = &mut q.inbox.borrow_mut().model_changes;
                    if let Some(ModelChange::Select(last)) = changes.last_mut() {
                        *last = sel;
                    } else {
                        changes.push(ModelChange::Select(sel));
                    }
                }
                Some((_, Command::SetContextLimit(max))) => {
                    q.inbox.borrow_mut().model_changes.push(ModelChange::ContextLimit(max));
                }
                Some((origin, c @ (Command::Cancel | Command::Withdraw))) => {
                    // Esc drops a compaction queued for this turn along with the turn itself.
                    let n = q.backlog.len();
                    q.backlog.retain(|c| !matches!(c, Command::Compact(_)));
                    let dropped = q.backlog.len() < n || q.inbox.borrow_mut().compact.take().is_some();
                    if dropped {
                        let _ = q.events.send(AgentEvent::Notice("queued compaction dropped".into()));
                    }
                    let _ = inbox_cmd(c, origin, &q.inbox, &q.events);
                }
                Some((_, c @ (Command::SetThinking(_) | Command::CycleThinking))) => {
                    let t = match c {
                        Command::SetThinking(t) => t,
                        Command::CycleThinking => q.live.get().cycle(q.persistent.get()),
                        _ => unreachable!(),
                    };
                    // Takes effect on the next request (including retries); also queued so the
                    // session records it once the turn ends.
                    q.live.set(t);
                    let _ = q.events.send(AgentEvent::ThinkingLevel(t.effective(q.persistent.get())));
                    q.backlog.push_back(Command::SetThinking(t));
                }
                Some((origin, c @ (Command::Prompt(_)
                    | Command::Steer(_)
                    | Command::FollowUp(_)
                    | Command::Interrupt(_)
                    | Command::Submit(_)))) => q.deliver(c, origin),
                Some((origin, other)) => {
                    if let Err(c) = inbox_cmd(other, origin, &q.inbox, &q.events) {
                        q.backlog.push_back(c.with_origin(origin));
                    }
                }
                None => open = false,
            },
        }
    };
    report_dropped(&q.inbox, &q.events);
    out
}

fn model_chain(cfg: &mu_base::config::Configs, selector: &str, primary: &str) -> Option<ModelChain> {
    let role = mu_base::models::split_level(selector.strip_prefix('@')?).0;
    let assigned = mu_base::models::task_role_chain(&role, cfg).into_iter().find(|r| cfg.role(r).is_some())?;
    let set = cfg.active_set()?;
    let mut models = vec![primary.to_string()];
    for selector in cfg.failover_chain(&set, &assigned) {
        if !models.contains(&selector) {
            models.push(selector);
        }
    }
    (models.len() > 1).then(|| ModelChain {
        models,
        index: 0,
        threshold_ms: cfg.failover_wait_threshold().as_millis().min(u64::MAX as u128) as u64,
    })
}

/// The tool-experiment arm of a new conversation: the parent's for a subagent, else `[experiment] tools`.
pub(super) fn new_tool_arm(run: &RunConfig, cfg: &mu_base::config::Configs) -> Option<mu_base::config::ToolArm> {
    run.parent_arm.unwrap_or_else(|| cfg.mu.experiment.tools.pick())
}

impl Agent {
    pub fn new(i: AgentInit) -> Self {
        let mut tools = Tools::new(i.cwd.clone(), i.plugins.clone());
        tools.set_skills(i.ctx.skills.iter().map(|s| (s.name.clone(), s.dir.clone())).collect());
        tools.set_context_page(prompt::context_page(&i.ctx));
        // The flag wins over inheritance, which wins over the config.
        let permissions = Rc::new(Permissions::new(&i.providers.cfg().mu.permissions));
        if let Some(v) = &i.run.inherited_permissions {
            permissions.apply_inherited(v);
        }
        if let Some(m) = i.run.permission_mode {
            permissions.set_mode(m);
        }
        tools.permissions = permissions;
        tools.tool_arm.set(new_tool_arm(&i.run, &i.providers.cfg()));
        let budget = (i.run.subagent && (i.run.request_budget > 0 || i.run.cost_cap > 0.0))
            .then(|| budget::Budget::new(i.run.request_budget, i.run.budget_notice, i.run.cost_cap));
        let (title_tx, title_rx) = unbounded_channel();
        let chain = i.run.model_selector.as_deref().and_then(|s| model_chain(&i.providers.cfg(), s, &i.model.id));
        Self {
            tools,
            cwd: i.cwd.clone(),
            origin_cwd: i.cwd.clone(),
            ctx: i.ctx,
            session: None,
            messages: History::default(),
            lifecycle: Lifecycle::new(i.events.clone()),
            ports: Ports {
                providers: i.providers,
                plugins: i.plugins,
                events: i.events,
                inbox: new_inbox(),
                deliver: i.deliver,
            },
            model: ModelState {
                model: i.model,
                max_context_models: HashSet::new(),
                thinking: i.thinking,
                thinking_source: i.run.thinking_source,
                live_thinking: Rc::new(Cell::new(i.thinking)),
                live_persistent: Default::default(),
                pricing_checked: false,
                chain,
            },
            title: TitleState {
                text: None,
                requested: false,
                cancel: CancellationToken::new(),
                tx: title_tx,
                rx: Some(title_rx),
            },
            plan: PlanFlow { mode: None, exec_plan: None, stored_plan: None, review_base: None, entry_model: None },
            mail: Mailbox {
                wake_rx: None,
                wake_tx: None,
                notify: false,
                seen: HashSet::new(),
                announced: HashSet::new(),
            },
            run: i.run,
            pending_config: Rc::default(),
            costs: Costs {
                cost: CostLedger::default(),
                quota: Rc::default(),
                git: Rc::default(),
                watch_cwd: Rc::new(std::cell::RefCell::new(i.cwd.clone())),
                last_status: Rc::default(),
                repo: Rc::default(),
                repo_key: Rc::default(),
                pr_links: Rc::default(),
            },
            compaction: CompactionFlow { state: None, fresh_from: 0, since: 0, failed_at: None, idle_done: None },
            memo: Memo::default(),
            plugin_ctx: BTreeMap::new(),
            resumed: false,
            user_turn: 0,
            turn_msgs: Vec::new(),
            pass_error: Cell::default(),
            yield_errors: 0,
            produced: Cell::default(),
            unanswered: None,
            typed: None,
            tool_clocks: BTreeMap::new(),
            usage_tally: Default::default(),
            budget,
            claude: None,
            claude_checkpoint: None,
            antigravity: None,
            antigravity_checkpoint: None,
            antigravity_call_grace: antigravity::MCP_CALL_GRACE,
            codex: None,
            codex_checkpoint: None,
            #[cfg(test)]
            review_child: None,
            request_note: None,
        }
    }

    /// Interactive sessions only: `task` runs in the background and finished jobs wake the agent.
    pub(crate) fn enable_jobs(&mut self) {
        let (wake, wake_rx) = unbounded_channel();
        self.mail.wake_tx = Some(wake.clone());
        let jobs = JobsHandle::new(wake, self.ports.events.clone());
        jobs.set_running_notice(self.ports.providers.cfg().mu.task.running_notice());
        self.tools.jobs = Some(jobs);
        self.mail.wake_rx = Some(wake_rx);
    }

    /// A person drives this run: its sessions are list items and it may offer to archive them.
    pub(crate) fn enable_lifecycle(&mut self) {
        self.lifecycle.set_interactive();
    }

    /// Interactive sessions only: `mu notify` messages are delivered. Returns the sender the
    /// SIGUSR2 handler uses to wake the agent (the jobs wake channel), `None` without jobs.
    pub(crate) fn enable_notify(&mut self) -> Option<UnboundedSender<()>> {
        self.mail.notify = true;
        self.mail.wake_tx.clone()
    }

    /// Structured-output schema for `yield`; set by a front end before the run starts.
    pub fn set_output_schema(&self, schema: Option<serde_json::Value>) {
        *self.tools.output_schema.borrow_mut() = schema;
        self.tools.schema_retries.set(self.run.schema_retries);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn providers(&self) -> Rc<Providers> {
        self.ports.providers.clone()
    }

    /// Test seam: lets scripted replies call the panicking `__panic` tool.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn enable_panic_tool(&self) {
        self.tools.panic_tool.set(true);
    }

    pub fn emit(&self, e: AgentEvent) {
        match &e {
            AgentEvent::Error(message) => self.pass_error.set(Some(message.clone())),
            AgentEvent::Text(t) | AgentEvent::Thinking(t) if !t.trim().is_empty() => self.produced.set(true),
            AgentEvent::ToolCallStart { .. } | AgentEvent::ToolStart { .. } => self.produced.set(true),
            _ => {}
        }
        let _ = self.ports.events.send(e);
    }

    /// Starts a turn for the front end: where the session stands, then `TurnStart`.
    fn emit_turn_start(&self) -> Clock {
        let clock = Clock::start();
        self.emit(AgentEvent::TurnMark { leaf: self.session.as_ref().and_then(|s| s.leaf().map(String::from)) });
        self.emit(AgentEvent::TurnStart);
        self.emit(AgentEvent::Timing(Timing::Turn { started_ms: clock.started_ms, duration_ms: None }));
        clock
    }

    fn emit_turn_end(&mut self, clock: Clock, aborted: bool, withdrawn: bool) {
        let timing =
            Timing::Turn { started_ms: clock.started_ms, duration_ms: Some(clock.duration_ms(Instant::now())) };
        self.tool_clocks.clear();
        self.flush_job_timings();
        // A withdrawn turn leaves no time behind: it would be stored against the turn before.
        if !withdrawn {
            self.persist_timing(&timing);
        }
        if let Some(s) = &self.session {
            s.sync();
        }
        self.emit(AgentEvent::Timing(timing));
        self.emit(AgentEvent::TurnEnd { aborted });
    }

    fn persist_timing(&mut self, timing: &Timing) {
        if let Some(s) = &mut self.session
            && let Ok(v) = serde_json::to_value(timing)
        {
            s.custom("muTiming", v);
        }
    }

    fn flush_job_timings(&mut self) {
        if let Some(jobs) = &self.tools.jobs {
            for timing in jobs.take_timings() {
                self.persist_timing(&timing);
            }
        }
    }

    pub fn notice(&self, s: impl Into<String>) {
        self.emit(AgentEvent::Notice(s.into()));
    }

    pub fn error(&self, s: impl Into<String>) {
        self.emit(AgentEvent::Error(s.into()));
    }

    /// A failed compaction is an error unless the run was cancelled.
    fn report_compaction_failure(&self, e: impl std::fmt::Display, cancel: &CancellationToken) {
        if !cancel.is_cancelled() {
            self.emit(AgentEvent::compaction_failed(e));
        }
    }

    /// Writes a `local://` file, creating its directory. The error is the cause alone.
    fn write_local_file(&self, uri: &str, content: &str) -> Result<(), String> {
        let r = self.tools.resolve(uri)?;
        std::fs::create_dir_all(r.path.parent().unwrap_or(&r.path))
            .and_then(|()| std::fs::write(&r.path, content))
            .map_err(|e| e.to_string())
    }

    /// The mode that is on, if it is defined here.
    pub(super) fn active_mode(&self) -> Option<&context::ModeDef> {
        self.plan.mode.as_ref().and_then(|s| self.ctx.mode(&s.name))
    }

    pub fn system(&self) -> String {
        self.build_system(false)
    }

    /// For providers with a shared prompt cache, put the cacheable prefix before the dynamic boundary.
    pub(super) fn system_for(&self, model: &ModelSpec) -> String {
        self.build_system(mu_provider::provider::shares_prompt_cache_head(model))
    }

    fn build_system(&self, split: bool) -> String {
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
        let build = if split { prompt::system_prompt_split } else { prompt::system_prompt };
        let prompt = build(&PromptInput {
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
        let gh = self.ports.providers.cfg().mu.github;
        let prompt = if gh.enabled && gh.draft && self.policy().permits("bash") {
            format!("{prompt}\n\nOpen every pull request you create (`gh pr create`) as a draft (`--draft`).")
        } else {
            prompt
        };
        let prompt = apply_system_prompt(prompt, self.run.system_prompt.as_ref());
        secrets::redact(&prompt, &self.cwd).text
    }

    pub async fn run(self, rx: UnboundedReceiver<Command>) {
        let home = Home::from_env();
        let watch = ConfigWatcher::start_parts(&home).ok();
        let (_guard, changes) = match watch {
            Some((guard, changes)) => (Some(guard), Some(changes)),
            None => (None, None),
        };
        self.run_with_config_changes(rx, home, changes).await;
    }

    async fn run_with_config_changes(
        mut self,
        rx: UnboundedReceiver<Command>,
        home: Home,
        config_changes: Option<UnboundedReceiver<()>>,
    ) {
        {
            let mut quota = self.costs.quota.borrow_mut();
            quota.enabled = true;
            quota.set_peek(self.ports.providers.gateway_peek_fn());
        }
        self.install_antigravity_quota();
        self.install_codex_quota();
        self.install_claude_quota();
        self.sync_model_state();
        let providers = self.ports.providers.clone();
        let mut discovery = tokio::task::spawn_local(async move { providers.refresh_direct_models(false).await });
        let mut discovering = true;
        self.refresh_external().await;
        self.emit_status();
        let mut title_rx = self.title.rx.take().expect("run once");
        let mut wake_rx = self.mail.wake_rx.take();
        self.watch_quota();
        let mut q = Queue {
            rx,
            backlog: Default::default(),
            jobs: self.tools.jobs.clone(),
            events: self.ports.events.clone(),
            live: self.model.live_thinking.clone(),
            persistent: self.model.live_persistent.clone(),
            inbox: self.ports.inbox.clone(),
            perms: self.tools.permissions.clone(),
            reload: Some(self.config_reload(home)),
            config_changes,
            lifecycle: self.lifecycle.clone(),
        };
        loop {
            self.sync_reloaded_config();
            // Standalone compaction and shell commands also run under `drive`, without a turn boundary.
            self.apply_pending_model().await;
            let cmd = if let Some(c) = q.backlog.pop_front() {
                c
            } else {
                let idle = self.autocompact_state().wait();
                tokio::select! {
                c = q.rx.recv() => match c { Some(c) => c, None => break },
                result = &mut discovery, if discovering => {
                    discovering = false;
                    if matches!(result, Ok(1..)) {
                        self.refresh_model_meta();
                        self.emit_status();
                    }
                    continue;
                }
                Some((sid, t)) = title_rx.recv() => {
                    self.apply_title(&sid, t);
                    continue;
                }
                Some(()) = recv_opt(&mut wake_rx) => {
                    drive(Box::pin(self.turn(None)), &mut q).await;
                    continue;
                }
                changed = recv_opt(&mut q.config_changes) => {
                    q.config_changed(changed);
                    continue;
                }
                () = async {
                    match idle {
                        Some(wait) => tokio::time::sleep(wait).await,
                        None => std::future::pending().await,
                    }
                } => {
                    // Re-derived: the timer is monotonic and stops while the machine sleeps.
                    if let autocompact::Idle::Due { anchor } = self.autocompact_state() {
                        let queued = drive(self.idle_compact(anchor), &mut q).await;
                        for input in queued.into_iter().rev() {
                            q.backlog.push_front(Command::Prompt(input));
                        }
                    }
                    continue;
                }
                }
            };
            self.flush_job_timings();
            if !Box::pin(self.command(cmd, &mut q)).await {
                break;
            }
        }
        self.flush_job_timings();
        self.emit(AgentEvent::Exit);
    }

    /// Runs one command. `false` ends the run loop.
    async fn command(&mut self, cmd: Command, q: &mut Queue) -> bool {
        let (origin, cmd) = cmd.split_origin();
        let (cmd, mut reply) = unwrap_submit(cmd);
        let cmd = match cmd {
            Command::Steer(i) | Command::Interrupt(i) | Command::FollowUp(i) => {
                // A late steer is accepted as a returned draft, never as a new turn.
                if let Some(reply) = reply.take() {
                    let _ = reply.send(true);
                }
                self.emit(AgentEvent::QueuedDropped(vec![i]).to_origin(origin));
                return true;
            }
            other => match inbox_cmd(other, origin, &self.ports.inbox, &self.ports.events) {
                Ok(()) => return true,
                Err(c) => c,
            },
        };
        match cmd {
            Command::Steer(_)
            | Command::Interrupt(_)
            | Command::FollowUp(_)
            | Command::PopQueue
            | Command::TakeNewestQueued(_)
            | Command::Cancel
            | Command::Withdraw
            | Command::Stop
            | Command::RestartRequest => {
                unreachable!("queue and stop commands are handled above")
            }
            Command::From { .. } | Command::Submit(_) => unreachable!("split above"),
            // Consumed by whatever serves the session; one that reaches the agent has nobody to tell.
            Command::Presence(_) => {}
            Command::AcceptQueuedDraft(_) => {}
            Command::Lifecycle(call) => self.lifecycle.apply(*call),
            Command::Attention(request) => self.lifecycle.attention(request),
            Command::Claim(call) => {
                let mu_base::events::ClaimCall { path, input, reply } = *call;
                let input = self.claim(&path, input).await;
                let _ = reply.send(input.is_some());
                if let Some(input) = input {
                    drive(self.turn(Some(input)), q).await;
                }
            }
            Command::Prompt(t) => {
                self.typed = Some((t.clone(), origin));
                // Before the turn reads more commands: an action already queued must lose to this input.
                let input = if self.lifecycle.interactive() {
                    self.accept_prompt(t).await
                } else {
                    if self.session.is_some() {
                        self.admit();
                    }
                    Ok(t)
                };
                match input {
                    Ok(input) => {
                        if let Some(reply) = reply {
                            let _ = reply.send(true);
                        }
                        drive(self.turn(Some(input)), q).await;
                    }
                    Err(draft) => {
                        self.typed = None;
                        if let Some(reply) = reply {
                            let _ = reply.send(false);
                        } else {
                            self.emit(AgentEvent::QueuedDropped(vec![draft]).to_origin(origin));
                        }
                        self.emit(AgentEvent::TurnEnd { aborted: true });
                    }
                }
            }
            Command::Retry => {
                if self.session.is_some() && self.retry_due() && !self.model.model.is_unselected() {
                    self.admit();
                }
                drive(self.retry(), q).await;
            }
            Command::EnsureSession => {
                self.ensure_session().await;
                self.emit_status();
            }
            Command::SetModel(sel) => self.set_model(&sel),
            Command::RefreshModel => {
                self.refresh_model_meta();
                self.emit_status();
            }
            Command::RefreshStatus => {
                self.refresh_status().await;
            }
            Command::SetCwd(p) => self.user_set_cwd(p).await,
            Command::SetThinking(t) => self.set_thinking(t),
            Command::SetContextLimit(max) => self.set_context_limit(max).await,
            Command::CycleThinking => {
                self.set_thinking(self.model.live_thinking.get().cycle(self.model.model.takes_persistent()))
            }
            Command::SetPermissionMode(m) => {
                self.tools.permissions.set_mode(m);
                announce_mode(&self.ports.events, m);
                self.emit_status();
            }
            Command::NewSession => self.new_conversation(true, "new session").await,
            Command::Resume(p) => {
                // A `-p` run that asked for a session must not quietly run in another one.
                if !self.load_session(&p).await && self.run.exit_on_resume_failure {
                    return false;
                }
            }
            Command::Fork => self.fork().await,
            Command::Handoff => self.handoff(origin).await,
            Command::ListRewind => self.list_rewind(origin),
            Command::Rewind(id) => self.rewind(&id, origin).await,
            Command::Mode { name, prompt } => {
                let on = self.plan.mode.as_ref().is_some_and(|m| m.name == name);
                match (on, prompt) {
                    (false, p) => {
                        self.enter_mode(&name, false).await;
                        if let Some(p) = p
                            && self.plan.mode.as_ref().is_some_and(|m| m.name == name)
                        {
                            drive(self.turn(Some(p.into())), q).await;
                        }
                    }
                    (true, Some(p)) => drive(self.turn(Some(p.into())), q).await,
                    (true, None) => self.exit_mode(),
                }
            }
            Command::ExitMode => self.exit_mode(),
            Command::Compact(focus) => {
                let queued = drive(self.manual_compact(focus), q).await;
                for input in queued.into_iter().rev() {
                    q.backlog.push_front(Command::Prompt(input));
                }
            }
            Command::Review(focus) => {
                if self.begin_work().await {
                    drive(self.review(focus), q).await;
                    self.finish_work();
                }
            }
            Command::Rename(t) => {
                self.ensure_session().await;
                if let Some(s) = self.session.as_mut() {
                    s.set_title(&t, TitleSource::User);
                }
                self.title.text = Some(t);
                self.emit_status();
            }
            Command::Bash { cmd, include } => {
                if self.begin_work().await {
                    drive(self.user_bash(cmd, include), q).await;
                    self.finish_work();
                }
            }
            Command::KillJobs(id) => {
                let n = self.tools.jobs.as_ref().map_or(0, |j| j.kill(id.as_deref()));
                self.notice(format!("killed {n} job(s)"));
            }
            Command::RefreshTools => self.refresh_tool_defs(),
            Command::ReloadContext => self.reload_context(),
            Command::ReloadConfig => q.reload_config(true),
            Command::ListPlans => self.list_plans().await,
            Command::OpenPlan(id) => {
                // The dialog runs under `drive`, so Esc and cancel reach it.
                let mut start = None;
                drive(
                    async {
                        start = self.open_plan(&id).await;
                    },
                    q,
                )
                .await;
                if let Some(s) = start {
                    drive(self.turn_from(s), q).await;
                }
            }
            Command::Deliver(id) => self.deliver(&id).await,
            Command::StartPlan { id, decision, anyway } => {
                if let Some(s) = self.start_plan(&id, decision, anyway).await {
                    drive(self.turn_from(s), q).await;
                }
            }
            Command::RefinePlan { id, text } => {
                if let Some(s) = self.refine_plan(&id, text).await {
                    drive(self.turn_from(s), q).await;
                }
            }
            Command::Exit => {
                self.end_session().await;
                self.record_origin_cwd();
                return false;
            }
        }
        true
    }

    /// Validates an interactive prompt, then records it. `Err` hands the draft back, with the error
    /// shown: nothing was recorded and nothing may run.
    async fn accept_prompt(&mut self, input: UserInput) -> Result<UserInput, UserInput> {
        if self.model.model.is_unselected() {
            self.error("no model chosen: sign in with /login if you have not, then pick one with /model");
            return Err(input);
        }
        if !self.ensure_session().await {
            return Err(input);
        }
        let mut ready = input.clone();
        if !ready.pasted.is_empty() && !self.prepare_pastes(&mut ready) {
            return Err(input);
        }
        self.lifecycle.turn_over();
        if self.admit() { Ok(ready) } else { Err(input) }
    }

    /// Records a user command that keeps the agent busy without being a prompt. `false`, with the
    /// error shown, when it may not run.
    async fn begin_work(&mut self) -> bool {
        let ready = self.ensure_session().await && {
            self.lifecycle.turn_over();
            self.admit()
        };
        if !ready {
            self.emit(AgentEvent::TurnEnd { aborted: true });
        }
        self.pass_error.set(None);
        ready
    }

    /// Settles the work of `begin_work`, unless a turn it started has concluded it already.
    fn finish_work(&mut self) {
        let failed = self.pass_error.take().is_some();
        if !self.lifecycle.admitted() {
            return;
        }
        self.lifecycle.turn_over();
        if self.ports.inbox.borrow().cancel.is_cancelled() {
            return self.lifecycle.interrupted(Interruption::Stopped);
        }
        if failed {
            return self.lifecycle.interrupted(Interruption::Failed);
        }
        // Left open for the wake that continues it.
        if self.tools.jobs.as_ref().is_some_and(|j| j.running() > 0 || j.has_undelivered() || j.has_updates())
            || self.notify_pending(true)
        {
            return;
        }
        // A standalone command has no durable assistant reply of its own.
        self.lifecycle.interrupted(Interruption::NoReply);
    }

    fn config_reload(&self, home: Home) -> ConfigReload {
        ConfigReload {
            home,
            providers: self.ports.providers.clone(),
            plugins: self.ports.plugins.clone(),
            events: self.ports.events.clone(),
            perms: self.tools.permissions.clone(),
            pin_permission_mode: self.run.permission_mode.is_some(),
            last_status: self.costs.last_status.clone(),
            pending: self.pending_config.clone(),
        }
    }

    #[cfg(test)]
    fn reload_config_in(&mut self, home: &Home, report: bool) {
        self.config_reload(home.clone()).apply(report);
        self.sync_reloaded_config();
    }

    fn sync_reloaded_config(&mut self) {
        let Some(old) = self.pending_config.borrow_mut().take() else { return };
        let new = self.ports.providers.cfg();
        if let Some(jobs) = &self.tools.jobs {
            jobs.set_running_notice(new.mu.task.running_notice());
        }
        if old.mu.experiment.tools != new.mu.experiment.tools {
            self.tools.tool_arm.set(new_tool_arm(&self.run, &new));
        }
        if let Some(sel) = self.run.model_selector.as_deref() {
            let chain = model_chain(&new, sel, &self.model.model.id);
            if chain != model_chain(&old, sel, &self.model.model.id) {
                self.model.chain = chain;
            }
        }
        let claude_enabled_changed =
            self.model.model.is_claude_code() && old.mu.claude.enabled != new.mu.claude.enabled;
        if claude_enabled_changed {
            self.sync_model_state();
        }
        if claude_enabled_changed || old.mu.github != new.mu.github {
            self.emit_status();
        }
    }
}

/// The baseline for settings that need exclusive access to `Agent`, applied at a safe boundary.
type PendingConfig = Rc<RefCell<Option<Rc<Configs>>>>;

struct ConfigReload {
    home: Home,
    providers: Rc<Providers>,
    plugins: Rc<PluginHost>,
    events: EventTx,
    perms: Rc<Permissions>,
    pin_permission_mode: bool,
    last_status: Rc<RefCell<Option<StatusSnapshot>>>,
    pending: PendingConfig,
}

impl ConfigReload {
    fn notice(&self, s: impl Into<String>) {
        let _ = self.events.send(AgentEvent::Notice(s.into()));
    }

    fn apply(&self, report: bool) {
        let new_cfg = match Configs::try_reload_in(&self.home) {
            Ok(c) => c,
            Err(errs) => {
                for e in errs {
                    self.notice(format!("config reload failed: {e}"));
                }
                return;
            }
        };
        let new = Rc::new(new_cfg);
        let old = self.providers.set_cfg(new.clone());

        let old_mode = self.perms.mode();
        self.perms.reload(&old.mu.permissions, &new.mu.permissions);
        // An explicit override wins over the file without undoing a later in-session mode change.
        if self.pin_permission_mode {
            self.perms.set_mode(old_mode);
        }
        let mode = self.perms.mode();
        if mode != old_mode {
            if let Some(s) = self.last_status.borrow_mut().as_mut() {
                s.permissions = mode;
                let _ = self.events.send(AgentEvent::Status(s.clone()));
            }
            let _ = self.events.send(AgentEvent::PermissionMode(mode));
        }

        if old.mu.edit != new.mu.edit
            && let Err(e) = mu_tools::tools::edit::set_mode(&new.mu.edit.mode)
        {
            self.notice(format!("warning: {e}"));
        }
        if old.mu.secrets != new.mu.secrets
            && let Err(e) = mu_base::secrets::configure(new.mu.secrets.env.clone())
        {
            self.notice(format!("warning: {e}"));
        }
        if old.mu.gateway != new.mu.gateway {
            self.plugins.set_gateway_plugin(new.mu.gateway.plugin.clone());
        }
        if old.mu.mcp != new.mu.mcp {
            match mu_tools::plugin::manifest::Lifetime::parse(&new.mu.mcp.lifetime) {
                Some(l) => self.plugins.set_mcp_lifetime(l),
                None if new.mu.mcp.lifetime.is_empty() => {
                    self.plugins.set_mcp_lifetime(mu_tools::plugin::manifest::Lifetime::Session);
                }
                None => self
                    .notice(format!("warning: [mcp] lifetime `{}` is not valid; using session", new.mu.mcp.lifetime)),
            }
        }
        if old.mu.agent.state_key != new.mu.agent.state_key
            || old.mu.agent.state_key_file != new.mu.agent.state_key_file
            || old.mu.agent.state_key_command != new.mu.agent.state_key_command
        {
            self.notice("warning: [agent] state_key changes take effect after restarting the agent");
        }
        for w in &new.warnings {
            self.notice(format!("warning: {w}"));
        }
        self.pending.borrow_mut().get_or_insert(old);
        if report {
            self.notice("reloaded config");
        }
    }
}
