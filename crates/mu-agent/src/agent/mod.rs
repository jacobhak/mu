mod antigravity;
mod budget;
mod claude;
mod compaction;
mod cwd;
#[cfg(test)]
mod cwd_tests;
mod history;
mod images;
mod mcp_http_loopback;
mod state;
pub use state::RunConfig;
use state::{
    CompactionFlow, Costs, Mailbox, Memo, ModelChain, ModelState, PlanFlow, Ports, SharedInbox, TitleState, new_inbox,
};
use std::cell::Cell;
mod inbox;
use inbox::{inbox_cmd, promote_queued, report_dropped, steer_now};
#[cfg(test)]
mod loop_tests;
#[cfg(test)]
mod permissions_tests;
mod plan;
mod prs;
#[cfg(test)]
mod queue_tests;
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
use mu_base::events::{AgentEvent, Command, EventTx, ModeAction, PlanMeta, QueueState, StatusSnapshot};
use mu_base::git;
use mu_base::mem;
use mu_base::message::UserInput;
use mu_base::message::{Block, Message, StopReason, history_events, is_dismissal, now_ms, text_of, tool_calls};
use mu_base::models::{ModelSpec, Thinking};
use mu_base::permissions::PermissionMode;
use mu_base::secrets;
use mu_base::tool::{ToolDef, ToolMeta, ToolOutput};
use mu_provider::model::cost::CostLedger;
use mu_provider::model::pricing;
use mu_provider::provider::client::Providers;
use mu_provider::provider::types::{ProviderError, Request, StreamEvent};
use mu_session::session::file::SessionFile;
use mu_session::session::format::TitleSource;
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
    model: ModelState,
    title: TitleState,
    plan: PlanFlow,
    mail: Mailbox,
    run: RunConfig,
    costs: Costs,
    compaction: CompactionFlow,
    memo: Memo,
    plugin_ctx: BTreeMap<String, String>,
    resumed: bool,
    user_turn: u32,
    turn_msgs: Vec<Value>,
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
    /// Test seam: the executable `/review` runs as its child instead of this mu.
    #[cfg(test)]
    review_child: Option<PathBuf>,
}

pub struct ModeState {
    name: String,
    prev_model: Option<String>,
    prev_chain: Option<ModelChain>,
    prev_thinking: Thinking,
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
/// or see a `chart`.
pub const HEADLESS_EXCLUDED: [&str; 3] = ["ask", "enter_mode", "chart"];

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
    perms: Rc<Permissions>,
}

/// Reports a new mode to the front end and the transcript.
fn announce_mode(events: &EventTx, m: PermissionMode) {
    let _ = events.send(AgentEvent::PermissionMode(m));
    let _ = events.send(AgentEvent::Notice(format!("permissions: {}", m.as_str())));
}

/// Runs `fut` (a turn) while still reading commands. Commands that are safe mid-turn (`KillJobs`)
/// take effect at once, so `/jobs kill` works mid-turn; the rest queue in `backlog`.
async fn drive<F: std::future::Future<Output = T>, T>(fut: F, q: &mut Queue) -> T {
    tokio::pin!(fut);
    let mut open = true;
    let out = loop {
        tokio::select! {
            res = &mut fut => break res,
            c = q.rx.recv(), if open => match c {
                Some(Command::KillJobs(id)) => {
                    let n = q.jobs.as_ref().map_or(0, |j| j.kill(id.as_deref()));
                    let _ = q.events.send(AgentEvent::Notice(format!("killed {n} job(s)")));
                }
                Some(Command::SetPermissionMode(m)) => {
                    // The gate checks per call, so this applies to the next call of this turn.
                    q.perms.set_mode(m);
                    announce_mode(&q.events, m);
                }
                Some(Command::Compact(focus)) => {
                    q.inbox.borrow_mut().compact = Some(focus);
                }
                Some(Command::Cancel) => {
                    // Esc drops a compaction queued for this turn along with the turn itself.
                    let n = q.backlog.len();
                    q.backlog.retain(|c| !matches!(c, Command::Compact(_)));
                    let dropped = q.backlog.len() < n || q.inbox.borrow_mut().compact.take().is_some();
                    if dropped {
                        let _ = q.events.send(AgentEvent::Notice("queued compaction dropped".into()));
                    }
                    q.inbox.borrow().cancel.cancel();
                }
                Some(c @ (Command::SetThinking(_) | Command::CycleThinking)) => {
                    let t = match c {
                        Command::SetThinking(t) => t,
                        Command::CycleThinking => q.live.get().cycle(),
                        _ => unreachable!(),
                    };
                    // Takes effect on the next request (including retries); also queued so the
                    // session records it once the turn ends.
                    q.live.set(t);
                    let _ = q.events.send(AgentEvent::ThinkingLevel(t));
                    q.backlog.push_back(Command::SetThinking(t));
                }
                Some(Command::Interrupt(i)) => {
                    if let Some(j) = &q.jobs {
                        j.interrupt_wait();
                    }
                    steer_now(Command::Steer(i), &q.inbox, &q.events);
                    let mut ib = q.inbox.borrow_mut();
                    ib.urgent = true;
                    ib.tool_cancel.cancel();
                }
                Some(c @ (Command::Prompt(_) | Command::Steer(_) | Command::FollowUp(_)))
                    if q.jobs.as_ref().is_some_and(|j| j.interrupt_wait()) =>
                {
                    // An active interruptible wait is released by the new message, which steers the
                    // turn; the work behind the wait keeps running.
                    steer_now(c, &q.inbox, &q.events);
                }
                Some(other) => {
                    if let Err(c) = inbox_cmd(other, &q.inbox, &q.events) {
                        q.backlog.push_back(c);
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
        let permissions = Rc::new(Permissions::new(&i.providers.cfg.mu.permissions));
        if let Some(v) = &i.run.inherited_permissions {
            permissions.apply_inherited(v);
        }
        if let Some(m) = i.run.permission_mode {
            permissions.set_mode(m);
        }
        tools.permissions = permissions;
        tools.launch = i.run.task_launch.clone();
        tools.mirror = i.run.mirror_session;
        tools.tool_arm.set(new_tool_arm(&i.run, &i.providers.cfg));
        let budget = (i.run.subagent && (i.run.request_budget > 0 || i.run.cost_cap > 0.0))
            .then(|| budget::Budget::new(i.run.request_budget, i.run.budget_notice, i.run.cost_cap));
        let (title_tx, title_rx) = unbounded_channel();
        let chain = if let Some((fallbacks, threshold_ms)) = &i.run.relayed_model_chain {
            let mut models = vec![i.model.id.clone()];
            models.extend(fallbacks.iter().filter(|s| *s != &i.model.id).cloned());
            (models.len() > 1).then_some(ModelChain { models, index: 0, threshold_ms: *threshold_ms })
        } else {
            i.run.model_selector.as_deref().and_then(|s| model_chain(&i.providers.cfg, s, &i.model.id))
        };
        Self {
            tools,
            cwd: i.cwd.clone(),
            origin_cwd: i.cwd.clone(),
            ctx: i.ctx,
            session: None,
            messages: History::default(),
            ports: Ports {
                providers: i.providers,
                plugins: i.plugins,
                events: i.events,
                inbox: new_inbox(),
                deliver: i.deliver,
            },
            model: ModelState {
                model: i.model,
                thinking: i.thinking,
                live_thinking: Rc::new(Cell::new(i.thinking)),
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
            budget,
            claude: None,
            claude_checkpoint: None,
            antigravity: None,
            antigravity_checkpoint: None,
            antigravity_call_grace: antigravity::MCP_CALL_GRACE,
            #[cfg(test)]
            review_child: None,
        }
    }

    /// Interactive sessions only: `task` runs in the background and finished jobs wake the agent.
    pub(crate) fn enable_jobs(&mut self) {
        let (wake, wake_rx) = unbounded_channel();
        self.mail.wake_tx = Some(wake.clone());
        let jobs = JobsHandle::new(wake, self.ports.events.clone());
        self.tools.jobs = Some(jobs);
        self.mail.wake_rx = Some(wake_rx);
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
        let _ = self.ports.events.send(e);
    }

    /// Starts a turn for the front end: where the session stands, then `TurnStart`.
    pub(super) fn emit_turn_start(&self) {
        self.emit(AgentEvent::TurnMark { leaf: self.session.as_ref().and_then(|s| s.leaf().map(String::from)) });
        self.emit(AgentEvent::TurnStart);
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
            self.error(format!("compaction failed: {e}"));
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
        let prompt = prompt::system_prompt(&PromptInput {
            model: &self.model.model.id,
            cwd: &self.cwd,
            ctx: &self.ctx,
            mode: mode.as_deref(),
            subagent: self.run.subagent,
            ask: self.policy().permits("ask"),
            task: self.policy().permits("task"),
            roles: &roles,
            agent_prompt: self.run.agent_prompt.as_deref(),
            plugin_ctx: &self.plugin_ctx,
            mcp_instructions: mcp.as_deref(),
            hashline: mu_tools::tools::edit::is_hashline(),
            jobs: self.tools.jobs.is_some(),
            bash: self.policy().permits("bash"),
            shell_arm: self.tools.tool_arm.get() == Some(mu_base::config::ToolArm::Shell),
        });
        let gh = self.ports.providers.cfg.mu.github;
        let prompt = if gh.enabled && gh.draft && self.policy().permits("bash") {
            format!("{prompt}\n\nOpen every pull request you create (`gh pr create`) as a draft (`--draft`).")
        } else {
            prompt
        };
        secrets::redact(&prompt, &self.cwd).text
    }

    pub async fn run(mut self, rx: UnboundedReceiver<Command>) {
        {
            let mut quota = self.costs.quota.borrow_mut();
            quota.enabled = !self.ports.providers.is_relayed();
            quota.set_peek(self.ports.providers.gateway_peek_fn());
        }
        self.install_antigravity_quota();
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
            inbox: self.ports.inbox.clone(),
            perms: self.tools.permissions.clone(),
        };
        loop {
            let cmd = if let Some(c) = q.backlog.pop_front() {
                c
            } else {
                let idle = self.idle_compact_pending();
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
                    drive(self.turn(None), &mut q).await;
                    continue;
                }
                () = async {
                    match idle {
                        Some((_, wait)) => tokio::time::sleep(wait).await,
                        None => std::future::pending().await,
                    }
                } => {
                    // The timer is monotonic and stops while the machine sleeps: after a wake the
                    // cache may be gone, and the next pass then sees no pending compaction.
                    if let Some((at_ms, _)) = idle
                        && !compaction::cache_expired(at_ms, mu_base::message::now_ms())
                    {
                        let queued = drive(self.idle_compact(at_ms), &mut q).await;
                        for input in queued.into_iter().rev() {
                            q.backlog.push_front(Command::Prompt(input));
                        }
                    }
                    continue;
                }
                }
            };
            if !self.command(cmd, &mut q).await {
                break;
            }
        }
        self.emit(AgentEvent::Exit);
    }

    /// Runs one command. `false` ends the run loop.
    async fn command(&mut self, cmd: Command, q: &mut Queue) -> bool {
        let cmd = match cmd {
            Command::Steer(i) | Command::Interrupt(i) | Command::FollowUp(i) => {
                // Only a running turn takes queued input; an idle one goes back to the composer.
                self.emit(AgentEvent::QueuedDropped(vec![i]));
                return true;
            }
            other => match inbox_cmd(other, &self.ports.inbox, &self.ports.events) {
                Ok(()) => return true,
                Err(c) => c,
            },
        };
        match cmd {
            Command::Steer(_)
            | Command::Interrupt(_)
            | Command::FollowUp(_)
            | Command::PopQueue
            | Command::Cancel
            | Command::Stop => {
                unreachable!("queue and stop commands are handled above")
            }
            Command::Prompt(t) => drive(self.turn(Some(t)), q).await,
            Command::Retry => drive(self.retry(), q).await,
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
            Command::CycleThinking => self.set_thinking(self.model.live_thinking.get().cycle()),
            Command::SetPermissionMode(m) => {
                self.tools.permissions.set_mode(m);
                announce_mode(&self.ports.events, m);
                self.emit_status();
            }
            Command::NewSession => {
                self.end_session().await;
                self.reset_conversation();
                self.restore_origin_cwd().await;
                self.notice("new session");
                self.emit_status();
            }
            Command::Resume(p) => {
                // A `-p` run that asked for a session must not quietly run in another one.
                if !self.load_session(&p).await && self.run.exit_on_resume_failure {
                    return false;
                }
            }
            Command::Fork => self.fork().await,
            Command::ListRewind => self.list_rewind(),
            Command::Rewind(id) => self.rewind(&id).await,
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
            Command::Review(focus) => drive(self.review(focus), q).await,
            Command::Rename(t) => {
                self.ensure_session().await;
                if let Some(s) = self.session.as_mut() {
                    s.set_title(&t, TitleSource::User);
                }
                self.title.text = Some(t);
                self.emit_status();
            }
            Command::Bash { cmd, include } => drive(self.user_bash(cmd, include), q).await,
            Command::KillJobs(id) => {
                let n = self.tools.jobs.as_ref().map_or(0, |j| j.kill(id.as_deref()));
                self.notice(format!("killed {n} job(s)"));
            }
            Command::RefreshTools => self.refresh_tool_defs(),
            Command::ReloadContext => self.reload_context(),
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
}
