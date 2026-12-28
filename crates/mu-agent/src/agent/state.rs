//! The agent's state, grouped by concern. Fields are visible to the `agent` module tree only.

use super::status::PrefixKey;
use super::{DeliverFn, ExecPlan, ModeState};
use mu_base::events::{EventTx, GitInfo, StatusSnapshot};
use mu_base::message::UserInput;
use mu_base::models::{ModelSpec, Thinking};
use mu_base::permissions::PermissionMode;
use mu_base::tool::ToolDef;
use mu_provider::gateway::quota::QuotaTracker;
use mu_provider::model::cost::CostLedger;
use mu_provider::provider::client::Providers;
use mu_session::session::format::CompactionState;
use mu_tools::plugin::host::PluginHost;
use serde_json::Value;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashSet;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio_util::sync::CancellationToken;

/// How a client-provided system prompt combines with mu's built-in prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemPromptMode {
    Append,
    Override,
}

/// Client-provided system prompt (ACP `systemPrompt` session capability).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemPromptOverride {
    pub mode: SystemPromptMode,
    pub content: String,
}

/// Who named the thinking level. Claude Code gets `--effort` only for a named one; otherwise its own
/// settings stay in charge.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ThinkingSource {
    #[default]
    Default,
    /// A model selector, role or mode: dropped when a model is picked without one.
    Model,
    /// `--thinking`, an agent file or `/thinking`: kept across model switches.
    User,
}

impl ThinkingSource {
    /// As stored in a session file.
    pub(super) fn name(self) -> Option<&'static str> {
        match self {
            Self::Default => None,
            Self::Model => Some("model"),
            Self::User => Some("user"),
        }
    }

    pub(super) fn parse(name: Option<&str>) -> Self {
        match name {
            Some("model") => Self::Model,
            Some("user") => Self::User,
            _ => Self::Default,
        }
    }
}

/// How a run is configured by its front end (`mu` print, interactive, subagent, `/review`, ACP).
/// Passed in through `AgentInit`; the agent never changes it after `new`.
#[derive(Default)]
pub struct RunConfig {
    /// Foreground or background subagent: no title, no notify inbox.
    pub subagent: bool,
    /// Keep delegated tasks on their agent's configured model.
    pub disable_task_model_override: bool,
    /// Tool names hidden from the model (e.g. `ask` when headless).
    pub excluded: Vec<&'static str>,
    /// Only these tools are offered when set.
    pub allow: Option<Vec<String>>,
    /// Disable all tools except `yield` when an output schema is set.
    pub no_tools: bool,
    /// Custom-agent instructions, appended verbatim to the system prompt.
    pub agent_prompt: Option<String>,
    pub parent_session: Option<PathBuf>,
    /// `-p --resume`: when the session cannot be opened, the run ends instead of starting a fresh one.
    pub exit_on_resume_failure: bool,
    /// `--resume` with an explicit `--model`: the resumed session keeps the flag's model.
    pub pin_model: bool,
    /// Selector that chose the initial model, preserving role provenance.
    pub model_selector: Option<String>,
    /// Who named the initial thinking level.
    pub thinking_source: ThinkingSource,
    /// `--resume` with an explicit `--thinking`: the resumed session keeps the flag's level.
    pub pin_thinking: bool,
    /// `--permissions`: overrides the config's mode.
    pub permission_mode: Option<PermissionMode>,
    /// A subagent's inherited `{"mode", "session"}` payload from its parent.
    pub inherited_permissions: Option<Value>,
    /// Soft request budget for a subagent run (0 = no budget): a wrap-up notice at the budget, the
    /// free-running turn stopped at 1.5x, and the run ended five requests after that.
    pub request_budget: u32,
    /// USD a subagent run may spend (0 = no cap): a wrap-up notice at 80 %, tools refused at the cap.
    pub cost_cap: f64,
    /// Whether the wrap-up notice is injected when the budget is crossed.
    pub budget_notice: bool,
    /// Whether to coordinate the first request with sibling subagents that share its cache prefix.
    pub prompt_cache_fanout: bool,
    /// A headless `mu plan` run: the active mode's headless note is added to its prompt.
    pub headless_modes: bool,
    /// A subagent's tool-experiment arm, from its parent; `Some(None)` keeps it out of the test.
    pub parent_arm: Option<Option<mu_base::config::ToolArm>>,
    /// Client-provided system prompt (ACP `systemPrompt`): appended to or replacing mu's prompt.
    pub system_prompt: Option<SystemPromptOverride>,
    /// Mismatching `yield` calls rejected before the next one is taken and marked invalid;
    /// `None` rejects every one.
    pub schema_retries: Option<u32>,
    /// `render-system --system-prompt-template`: rendered in place of the bundled prompt.
    pub prompt_template: Option<String>,
    /// Stop the turn after this many consecutive rejected `yield` calls.
    pub yield_error_limit: Option<u32>,
}

impl RunConfig {
    pub(super) fn may_use_mcp(&self) -> bool {
        !self.no_tools && self.allow.as_ref().is_none_or(|a| a.iter().any(|n| n.starts_with("mcp__")))
    }
}

/// Messages queued while a turn runs, plus the turn's cancellation token. Only the agent loop touches it;
/// front ends queue through `Command`.
pub(super) struct Inbox {
    pub(super) steer: VecDeque<Queued>,
    pub(super) follow_up: VecDeque<Queued>,
    pub(super) cancel: CancellationToken,
    /// A `Withdraw` cancelled the running turn; holds its sender, who gets the prompt back.
    pub(super) withdraw: Option<Option<u64>>,
    /// The model request in flight; cancelling it alone aborts and resends it.
    pub(super) restart: Option<CancellationToken>,
    /// Set by a headless run when asked to stop: finish at the next tool/turn boundary.
    pub(super) stop: bool,
    /// Cancels the tool call running now (an `Interrupt`); each call takes a fresh child token.
    pub(super) tool_cancel: CancellationToken,
    /// An `Interrupt` arrived and its steering text has not been taken yet: calls not started are skipped.
    pub(super) urgent: bool,
    pub(super) queue_serial: u64,
    /// A `/compact [focus]` queued mid-turn; runs at the next tool-round boundary (or turn end).
    pub(super) compact: Option<Option<String>>,
    /// Keep model switches and limits ordered: each limit applies to the model selected before it.
    pub(super) model_changes: Vec<ModelChange>,
    /// Wakes streaming backends (such as Claude Code) as soon as a steering message is queued.
    pub(super) steer_notify: Rc<tokio::sync::Notify>,
}

pub(super) enum ModelChange {
    Select(String),
    ContextLimit(bool),
}

pub(super) type SharedInbox = Rc<RefCell<Inbox>>;

/// A queued prompt and who sent it (see `Command::From`), for handing it back.
pub(super) struct Queued {
    pub(super) input: UserInput,
    pub(super) origin: Option<u64>,
    pub(super) serial: u64,
}

impl<T: Into<UserInput>> From<T> for Queued {
    fn from(input: T) -> Self {
        Self { input: input.into(), origin: None, serial: 0 }
    }
}

pub(super) fn new_inbox() -> SharedInbox {
    Rc::new(RefCell::new(Inbox {
        steer: VecDeque::new(),
        follow_up: VecDeque::new(),
        cancel: CancellationToken::new(),
        withdraw: None,
        restart: None,
        stop: false,
        tool_cancel: CancellationToken::new(),
        urgent: false,
        queue_serial: 0,
        compact: None,
        model_changes: Vec::new(),
        steer_notify: Rc::new(tokio::sync::Notify::new()),
    }))
}

/// Wiring to the outside world: providers, plugins, the event channel, the inbox and the `mu deliver` starter.
pub(super) struct Ports {
    pub(super) providers: Rc<Providers>,
    pub(super) plugins: Rc<PluginHost>,
    pub(super) events: EventTx,
    pub(super) inbox: SharedInbox,
    pub(super) deliver: DeliverFn,
}

#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct ModelChain {
    pub(super) models: Vec<String>,
    pub(super) index: usize,
    pub(super) threshold_ms: u64,
}

pub(super) struct ModelState {
    pub(super) model: ModelSpec,
    pub(super) max_context_models: HashSet<String>,
    pub(super) thinking: Thinking,
    pub(super) thinking_source: ThinkingSource,
    /// Mirror of `thinking` that the request reads, so a level set mid-turn (or during retries)
    /// applies to the next attempt.
    pub(super) live_thinking: Rc<Cell<Thinking>>,
    /// Whether the model takes `persistent`, for cycling mid-turn.
    pub(super) live_persistent: Rc<Cell<bool>>,
    pub(super) pricing_checked: bool,
    pub(super) chain: Option<ModelChain>,
}

pub(super) struct TitleState {
    pub(super) text: Option<String>,
    pub(super) requested: bool,
    /// Cancels an in-flight title request when the session ends.
    pub(super) cancel: CancellationToken,
    pub(super) tx: UnboundedSender<(String, String)>,
    pub(super) rx: Option<UnboundedReceiver<(String, String)>>,
}

pub(super) struct PlanFlow {
    pub(super) mode: Option<ModeState>,
    pub(super) exec_plan: Option<ExecPlan>,
    /// The stored plan being revised in its mode; the exit tool updates it in place.
    pub(super) stored_plan: Option<String>,
    pub(super) review_base: Option<crate::review::ReviewBase>,
    /// The model the user picked when approving `enter_mode`; the next `enter_mode` uses it in
    /// place of the mode's own.
    pub(super) entry_model: Option<String>,
}

/// Wake-ups and `mu notify` delivery.
pub(super) struct Mailbox {
    pub(super) wake_rx: Option<UnboundedReceiver<()>>,
    pub(super) wake_tx: Option<UnboundedSender<()>>,
    /// Interactive only: drain `mu notify` messages (the SIGUSR2 handler is installed).
    pub(super) notify: bool,
    /// Inbox files that were handed over but could not be deleted (session write failed).
    pub(super) seen: HashSet<String>,
    /// Inbox files announced when the session was opened; they wait for the next prompt.
    pub(super) announced: HashSet<String>,
}

pub(super) struct Costs {
    pub(super) cost: CostLedger,
    /// Shared with the driver (`watch_quota`), which applies fetches while a turn runs.
    pub(super) quota: Rc<RefCell<QuotaTracker>>,
    /// Shared with the watcher (`watch_git`), which updates it while a turn runs.
    pub(super) git: Rc<RefCell<Option<GitInfo>>>,
    /// The directory the watcher reads; follows a working-directory switch.
    pub(super) watch_cwd: Rc<RefCell<std::path::PathBuf>>,
    /// The snapshot last sent: the watcher sends it again with new git state.
    pub(super) last_status: Rc<RefCell<Option<StatusSnapshot>>>,
    /// The GitHub repository of `origin`, shared with the watcher; read again when the directory or branch changes.
    pub(super) repo: Rc<RefCell<Option<mu_base::prlink::GithubRepo>>>,
    pub(super) repo_key: Rc<RefCell<super::prs::RepoKey>>,
    /// The session's linked PRs, as its PR file says.
    pub(super) pr_links: Rc<RefCell<Vec<mu_base::prlink::PrLink>>>,
}

pub(super) struct CompactionFlow {
    pub(super) state: Option<CompactionState>,
    /// Index into `messages` from which assistant usage reflects the current context.
    pub(super) fresh_from: usize,
    pub(super) since: usize,
    /// Context tokens when the last automatic compaction failed, until a success or a new prompt.
    pub(super) failed_at: Option<u64>,
    /// The cache (its last reply's timestamp) an idle compaction already ran for.
    pub(super) idle_done: Option<i64>,
}

/// `(message count, last timestamp, target model hash)` and the messages' token sum.
type MessagesKey = ((usize, i64, u64), u64);

/// Derived values kept between requests.
#[derive(Default)]
pub(super) struct Memo {
    /// Built-in and plugin tool definitions, built on the first request: plugin schemas are not
    /// read at startup.
    pub(super) base_defs: OnceCell<Vec<ToolDef>>,
    /// `(inputs hash, tokens)` of the system prompt, see `system_tokens`.
    pub(super) system: RefCell<Option<(u64, u64)>>,
    /// See `MessagesKey`.
    pub(super) messages: RefCell<Option<MessagesKey>>,
    /// The prefix of the last request sent, for telling whether the next one hits the prompt cache.
    pub(super) sent_prefix: Option<PrefixKey>,
    /// Images left out of earlier requests, per model.
    pub(super) image_evictions: mu_provider::provider::image_budget::ImageEvictions,
}
