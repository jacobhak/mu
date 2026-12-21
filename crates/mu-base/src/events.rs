use crate::message::UserInput;
use crate::models::Thinking;
use crate::permissions::{ApprovalDecision, ApprovalRequest, PermissionMode};
use crate::tool::ToolOutput;
use serde_json::Value;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};
use tokio::sync::{mpsc, oneshot};

/// `45s`, `3m 20s`, `1h 12m`, `2d 3h`: the two most significant units of a wait.
pub fn wait_text(d: Duration) -> String {
    let s = d.as_secs();
    let part = |big: u64, bu: &str, small: u64, su: &str| {
        if small == 0 { format!("{big}{bu}") } else { format!("{big}{bu} {small}{su}") }
    };
    match s {
        0..=59 => format!("{s}s"),
        60..=3599 => part(s / 60, "m", s % 60, "s"),
        3600..=86399 => part(s / 3600, "h", s % 3600 / 60, "m"),
        _ => part(s / 86400, "d", s % 86400 / 3600, "h"),
    }
}

/// The retry notice every front end shows: `retrying in 4s (timeout) [attempt 2/5]`.
pub fn retry_notice(attempt: u32, max_attempts: u32, delay: Duration, reason: &str) -> String {
    format!("retrying in {} ({reason}) [attempt {attempt}/{max_attempts}]", wait_text(delay))
}

/// What a front end asks of the agent. Serialisable as is: `wire::WireCommand` wraps it.
#[derive(serde::Serialize, serde::Deserialize)]
pub enum Command {
    Prompt(UserInput),
    /// `/retry`: re-issue the last request, whose turn failed or was aborted, without recording a
    /// prompt. Nothing at all happens when the turn already has its reply.
    Retry,
    /// Creates the session file now, so its id is known before the first prompt.
    EnsureSession,
    SetModel(String),
    /// Re-resolve the current model: a key was added or removed, so its route may have changed.
    RefreshModel,
    /// Refresh external Git and gateway quota status without a model turn.
    RefreshStatus,
    SetThinking(Thinking),
    /// For this session's active model: true uses its maximum, false restores configured limits.
    SetContextLimit(bool),
    CycleThinking,
    /// `/permissions` or `--permissions`: the mode applies to the next tool call.
    SetPermissionMode(PermissionMode),
    /// `/cd <dir>`: the user moves the session to another working directory. Not gated: the user
    /// chose it. The model's own `set_cwd` tool call goes through the permission gate instead.
    SetCwd(PathBuf),
    NewSession,
    Compact(Option<String>),
    /// `/review [focus]`.
    Review(Option<String>),
    /// `/<mode> [prompt]`: switch to the mode, then run the prompt; with the mode already on and no
    /// prompt, leave it.
    Mode {
        name: String,
        prompt: Option<String>,
    },
    /// Leave the active mode.
    ExitMode,
    Resume(PathBuf),
    /// `/fork`: continue in a new session file holding a copy of this conversation.
    Fork,
    /// `/handoff --local`: start a new session with a brief of this one, built without a provider,
    /// sent back as `QueuePopped` for review.
    Handoff,
    /// `/rewind`: list the prompts that can be taken back and the replies that can be returned to,
    /// as `RewindPoints`.
    ListRewind,
    /// Rewind to this session entry: for a prompt, the conversation returns to just before it and
    /// the prompt goes back to the composer as `QueuePopped`; for an agent reply, it returns to
    /// just after it.
    Rewind(String),
    Bash {
        cmd: String,
        include: bool,
    },
    Rename(String),
    /// Cancel one background job by id, or all of them.
    KillJobs(Option<String>),
    /// An MCP login added tools: rebuild the tool list for the next request (one prompt-cache miss).
    RefreshTools,
    /// The `@`-import trust list changed: read the context files again (the directory stays).
    ReloadContext,
    /// Reload `config.toml` and `models.toml` from disk (`/reload`).
    ReloadConfig,
    /// Abort the model request in flight and send it again; the turn goes on.
    RestartRequest,
    Exit,
    /// List the repository's pending plans.
    ListPlans,
    /// Open a parked plan in the review dialog.
    OpenPlan(String),
    /// `/deliver <id>`: start `mu deliver <id> --worktree` detached, notifying this session when it ends.
    Deliver(String),
    /// Approve a parked plan without a dialog (headless).
    StartPlan {
        id: String,
        decision: ModeAction,
        anyway: bool,
    },
    /// Revise a parked plan in plan mode.
    RefinePlan {
        id: String,
        text: Option<String>,
    },
    /// Deliver between tool calls of the running turn; when idle, the message goes back to the composer.
    Steer(UserInput),
    /// Steer, and cancel the tool call running now; calls of the same reply not yet started are skipped. When idle, like Steer.
    Interrupt(UserInput),
    /// Run after the running turn; when idle, the message goes back to the composer.
    FollowUp(UserInput),
    /// Take the newest queued message back as `QueuePopped`.
    PopQueue,
    /// Mobile take-back, across both lanes in submission order (wire 45).
    TakeNewestQueued(u64),
    /// A client has saved the returned draft. The session server handles this without an agent turn.
    AcceptQueuedDraft(u64),
    /// Abort the in-flight turn (quit, plan review cancel, ACP cancel, SIGUSR1).
    Cancel,
    /// The person's interrupt (Esc, Stop): `Cancel`, and a prompt the model has not answered yet (no text,
    /// thinking or tool call) is taken out of the conversation: `Withdrawn`, `Rewound` and `QueuePopped`.
    Withdraw,
    /// Finish at the next tool/turn boundary, leaving the session resumable (headless first Ctrl-C).
    Stop,
    /// The user is at this front end (`true`: focus or a real interaction) or left it (`false`: blur). The
    /// serving process consumes it for push notifications; the agent itself ignores it.
    Presence(bool),
    /// In-process only: `command` as sent by connection `origin`. What it hands back to a composer or
    /// picker is emitted as `AgentEvent::To` that origin. No `origin` is the in-process front end.
    #[serde(skip)]
    From {
        origin: u64,
        command: Box<Command>,
    },
    /// In-process only: a client's `session_action` on the held session, applied in the agent's loop.
    #[serde(skip)]
    Lifecycle(Box<LifecycleCall>),
    /// In-process only: the request (approval, question, review) that waits for the user, or none.
    #[serde(skip)]
    Attention(Option<String>),
    /// In-process only: the first message to a conversation that was only being read.
    #[serde(skip)]
    Claim(Box<ClaimCall>),
    /// In-process only: a message whose sender waits to hear whether it was accepted.
    #[serde(skip)]
    Submit(Box<SubmitCall>),
}

/// `reply` is false when `command` was not admitted: the sender keeps its draft.
pub struct SubmitCall {
    pub command: Command,
    pub reply: tokio::sync::oneshot::Sender<bool>,
}

/// Take the stored session `path` and send `input` there. `reply` says whether it was taken; if
/// not, nothing was sent anywhere.
pub struct ClaimCall {
    pub path: PathBuf,
    pub input: UserInput,
    pub reply: tokio::sync::oneshot::Sender<bool>,
}

pub struct LifecycleCall {
    pub args: crate::lifecycle::ActionArgs,
    pub reply: tokio::sync::oneshot::Sender<Result<(), crate::lifecycle::Refusal>>,
}

impl Command {
    pub fn with_origin(self, origin: Option<u64>) -> Self {
        match (origin, self) {
            (
                Some(origin),
                command @ (Self::Prompt(_)
                | Self::Steer(_)
                | Self::FollowUp(_)
                | Self::Interrupt(_)
                | Self::Submit(_)
                | Self::PopQueue
                | Self::TakeNewestQueued(_)
                | Self::ListRewind
                | Self::Rewind(_)
                | Self::Handoff),
            ) => Self::From { origin, command: Box::new(command) },
            (_, command) => command,
        }
    }

    pub fn split_origin(self) -> (Option<u64>, Self) {
        match self {
            Self::From { origin, command } => (Some(origin), *command),
            other => (None, other),
        }
    }
}

/// First wire that refreshes the transcript and its page cursors after a successful rewind.
pub const REWIND_WIRE: u32 = 45;
pub const REWIND_SNAPSHOT: &str = "rewind_snapshot";

/// First wire with `Command::Withdraw`; an older agent is sent `Cancel`.
pub const WITHDRAW_WIRE: u32 = 55;

/// A prompt `Command::Rewind` can go back before, or an agent reply it can go back to just after.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RewindPoint {
    /// The session entry holding the prompt or reply.
    pub id: String,
    pub text: String,
    /// The agent's closing reply of a turn, kept by the rewind; otherwise a prompt, taken back.
    pub reply: bool,
}

/// Messages queued for the agent: steered into the running turn, or held until it ends.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct QueueState {
    pub steer: Vec<UserInput>,
    pub follow_up: Vec<UserInput>,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct StatusSnapshot {
    /// `provider/model`.
    pub model_id: String,
    /// Display name, e.g. `Haiku 5.5`.
    pub model_name: String,
    /// The model supports thinking levels.
    pub reasoning: bool,
    /// `off|low|medium|high|xhigh|max|persistent`.
    pub thinking: String,
    /// The model takes the `persistent` level.
    #[serde(default)]
    pub persistent: bool,
    /// Served through the gateway, so spend is subscription-billed (shown as `S`, not `$`).
    pub subscription: bool,
    /// Routed to the provider's own API with a key mu holds (shown as `· key`).
    pub native: bool,
    /// A native custom endpoint that takes no key: shown as `· no auth` instead of `· key`.
    pub native_keyless: bool,
    /// Runs on the user's ChatGPT plan (Sign in with ChatGPT): shown as `· ChatGPT plan` instead of
    /// `· key`, and not metered per token. Implies `native`.
    pub chatgpt_plan: bool,
    /// The active mode's name.
    pub mode: Option<String>,
    /// Estimated context tokens of the next request: the last response's usage plus an estimate for
    /// what was added since. `None` only when a producer cannot estimate.
    pub context_tokens: Option<u64>,
    pub context_window: u32,
    /// Session spend in dollars (from catalogue prices).
    pub cost: f64,
    /// Session totals, shown by the headless result.
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub title: Option<String>,
    pub session_path: Option<String>,
    /// The directory behind `local://` for this session; `None` until a session exists.
    #[serde(default)]
    pub local_dir: Option<String>,
    pub git: Option<GitInfo>,
    /// Quota windows of the current provider, when the gateway reports them.
    pub usage: Option<ProviderUsage>,
    /// Tool permissions; the status line shows it unless it is `yolo`.
    pub permissions: PermissionMode,
    /// The provider prompt cache as of the last reply; `None` until some reply reports a cache hit.
    pub cache: Option<CacheStatus>,
    /// The GitHub repository `origin` points at, read when the agent starts and when the branch changes.
    #[serde(default)]
    pub repo: Option<Box<crate::prlink::GithubRepo>>,
    /// The PRs this session is linked to.
    #[serde(default)]
    pub pr_links: Vec<crate::prlink::PrLink>,
}

/// The provider prompt cache as of the last reply: what it read, and what changed since the request.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CacheStatus {
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// The last reply's timestamp (ms since the epoch); the cache expires `CACHE_TTL_MS` after it.
    pub at_ms: i64,
    /// What changed since the last request that makes the next one miss the cache.
    pub changed: Option<CacheBreak>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CacheBreak {
    Model,
    Thinking,
    Tools,
    SystemPrompt,
    Compacted,
}

/// Anthropic's ephemeral breakpoints (the only kind mu sets) and OpenAI's automatic cache both keep
/// an entry ~5 min.
pub const CACHE_TTL_MS: i64 = 5 * 60_000;

/// A plan's state in the plan store.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Pending,
    Approved,
    Dropped,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Base {
    pub tree: String,
    pub commit: Option<String>,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Approval {
    pub at: String,
    pub decision: String,
    pub session: Option<PathBuf>,
    pub hash: String,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PlanMeta {
    pub id: String,
    pub title: String,
    pub status: Status,
    pub repo: PathBuf,
    pub base: Option<Base>,
    pub read: Vec<String>,
    pub session: Option<PathBuf>,
    pub created: String,
    pub updated: String,
    pub hash: String,
    pub approved: Option<Approval>,
    /// The mode that wrote it; its document noun, exit tool and dialog come from that mode.
    #[serde(default = "default_mode")]
    pub mode: String,
}

fn default_mode() -> String {
    "plan".into()
}

impl Status {
    pub fn name(self) -> &'static str {
        match self {
            Status::Pending => "pending",
            Status::Approved => "approved",
            Status::Dropped => "dropped",
        }
    }
}

impl PlanMeta {
    /// `read` minus entries that are directories now; plans saved before directory reads were skipped list them (the root as "").
    pub fn files_read(&self, root: &std::path::Path) -> Vec<&String> {
        self.read.iter().filter(|r| !root.join(r).is_dir()).collect()
    }
}

/// Branch and working-tree counts of a repository (`gitinfo`).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GitInfo {
    pub branch: Option<String>,
    /// Entries with a staged (index) change.
    pub staged: u32,
    /// Entries with an unstaged (worktree) change, unmerged entries included.
    pub dirty: u32,
    pub untracked: u32,
    pub ahead: u32,
    pub behind: u32,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct QuotaWindow {
    /// `5h`, `1d` or `7d`.
    pub label: String,
    pub used_percent: f64,
    pub resets_in: Duration,
}

/// Subscription usage windows of one provider (`quota`).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ProviderUsage {
    pub provider: String,
    pub windows: Vec<QuotaWindow>,
}

/// What an ask preview shows; a frontend styles its box by it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PreviewKind {
    Code,
    Diff,
    Layout,
    Text,
}

/// What an option's artifact is, which says how a front end shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ArtifactKind {
    /// A picture the front end shows at full size; its bytes are in a blob.
    Image,
    /// A markdown or plain text file the front end renders and pages; its bytes are in a blob.
    Document,
    /// Anything else (a URL, an HTML page, another file): the front end shows where it is and hands it to the
    /// system's opener.
    Link,
}

/// Something the user inspects to choose an option, kept apart from the option's label and preview. The bytes of
/// an image or document are not in it: they are in a blob of the agent's host (`mu_base::image`'s store), which a
/// front end on another machine asks for (`image_bytes`).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Artifact {
    pub kind: ArtifactKind,
    /// What the model named: an absolute path on the agent's host, or an `http(s)` URL.
    pub target: String,
    /// `Image` and `Document`: the hash of the blob that holds the bytes on the agent's host.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub blob: String,
    /// `Image` and `Document`: the size of the blob in bytes.
    #[serde(default)]
    pub bytes: u64,
    /// `image/png` and the like, `text/markdown` or `text/plain`; empty for a `Link`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mime_type: String,
}

impl Artifact {
    /// Whether `target` is a web address rather than a path.
    pub fn is_url(&self) -> bool {
        crate::artifact::is_url(&self.target)
    }

    /// The name the artifact goes by when the option has no better: the file's name, or the URL.
    pub fn name(&self) -> &str {
        if self.is_url() {
            return &self.target;
        }
        std::path::Path::new(&self.target).file_name().and_then(|n| n.to_str()).unwrap_or(&self.target)
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct AskOption {
    pub label: String,
    pub description: Option<String>,
    /// Monospace block shown with the option (code, diff, layout). Frontends without a preview
    /// pane may ignore it.
    pub preview: Option<String>,
    /// Declared content of `preview`; frontends guess it when `None`.
    pub kind: Option<PreviewKind>,
    /// A picture, document or page to inspect before choosing this option.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<Artifact>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct AskQuestion {
    pub question: String,
    /// Why the question comes up and what hangs on it, so the dialog reads on its own. Shown above
    /// the question, dimmed.
    pub context: Option<String>,
    pub header: Option<String>,
    pub options: Vec<AskOption>,
    pub multi: bool,
    pub recommended: Option<usize>,
    /// A yes/no question: `options` are Yes and No, and the picker answers on `y`/`n`.
    pub confirm: bool,
    /// The picker offers a last row that declines the question (`Answer::Skipped`).
    pub skippable: bool,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum Answer {
    Options(Vec<String>),
    /// Picked options (one, or several when multi) with a free-text note attached.
    Noted {
        picks: Vec<String>,
        note: String,
    },
    Custom(String),
    /// The user declined this question; the turn goes on.
    Skipped,
    Cancelled,
}

/// What a mode's exit dialog action does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModeEffect {
    Execute,
    Compact,
    Keep,
    Park,
    Refine,
    Exit,
}

impl ModeEffect {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Execute => "execute",
            Self::Compact => "compact",
            Self::Keep => "keep",
            Self::Park => "park",
            Self::Refine => "refine",
            Self::Exit => "exit",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "execute" => Self::Execute,
            "compact" => Self::Compact,
            "keep" => Self::Keep,
            "park" => Self::Park,
            "refine" => Self::Refine,
            "exit" => Self::Exit,
            _ => return None,
        })
    }
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub enum ModeAction {
    Execute {
        model: Option<String>,
    },
    Compact {
        model: Option<String>,
    },
    Keep {
        model: Option<String>,
    },
    Refine(String),
    /// Save the document for later approval and end the turn (live review only).
    Park,
    /// Drop a stored document (stored review only).
    Drop,
    /// Accept the document and leave the mode; nothing is executed.
    Exit,
}

impl ModeAction {
    /// The name the tool result records as `modeAction` and the plan store records as the approval.
    pub fn wire_name(&self) -> &'static str {
        match self {
            Self::Execute { .. } => "execute",
            Self::Compact { .. } => "compact",
            Self::Keep { .. } => "keep",
            Self::Refine(_) => "refine",
            Self::Park => "park",
            Self::Drop => "drop",
            Self::Exit => "exit",
        }
    }

    pub fn model(&self) -> Option<&str> {
        match self {
            Self::Execute { model } | Self::Compact { model } | Self::Keep { model } => model.as_deref(),
            _ => None,
        }
    }

    pub fn effect(&self) -> Option<ModeEffect> {
        Some(match self {
            Self::Execute { .. } => ModeEffect::Execute,
            Self::Compact { .. } => ModeEffect::Compact,
            Self::Keep { .. } => ModeEffect::Keep,
            Self::Refine(_) => ModeEffect::Refine,
            Self::Park => ModeEffect::Park,
            Self::Exit => ModeEffect::Exit,
            Self::Drop => return None,
        })
    }
}

/// Whether an action takes text, and whether it must.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ActionInput {
    None,
    Optional,
    Required,
}

/// One row of a document review dialog.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ActionSpec {
    pub id: String,
    pub label: String,
    pub disabled: bool,
    pub input: ActionInput,
    /// Continues in this session's context: the dialog shows the context fill and disables it above 95%.
    pub keeps_context: bool,
    /// Accepts the document (ACP offers it as `allow_once`; others `reject_once`).
    pub approves: bool,
}

/// A document the user reviews and acts on: a plan or any mode's document, a `/review` report.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ReviewRequest {
    /// Dialog heading, e.g. `Plan review`, `Review`.
    pub header: String,
    pub title: String,
    /// Shown with the scroll position.
    pub uri: Option<String>,
    /// `Some`: Ctrl-G edits it and the text is re-read.
    pub file: Option<PathBuf>,
    /// Markdown.
    pub content: String,
    /// One dim line under the title.
    pub note: Option<String>,
    pub actions: Vec<ActionSpec>,
    /// Index into `actions` preselected.
    pub default: usize,
    /// Show the "continue with" model slider.
    pub models: bool,
    /// Esc also cancels the running turn.
    pub cancel_turn: bool,
    /// Notice shown on Esc.
    pub cancel_notice: String,
}

/// The user's pick in a review dialog. A dropped reply means the dialog was closed without one.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ActionChoice {
    pub id: String,
    pub text: Option<String>,
    pub model: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SubagentState {
    Queued,
    Running,
    Done,
    Failed,
}

impl SubagentState {
    /// Not finished: waiting to start, or running.
    pub fn is_active(&self) -> bool {
        matches!(self, Self::Queued | Self::Running)
    }
}

/// What a background job runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum JobKind {
    Subagent,
    Bash,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct SubagentStatus {
    pub name: String,
    pub agent: String,
    pub tools: u32,
    pub last: String,
    pub state: SubagentState,
    pub kind: JobKind,
    pub cwd: PathBuf,
    /// The task prompt or the command, truncated.
    pub task: String,
    pub started: SystemTime,
    /// Set once the job finished.
    pub ended: Option<SystemTime>,
    /// The model has been handed the result.
    pub delivered: bool,
    /// How a bash job ended ("exit 3", "timed out", …).
    pub note: Option<String>,
    /// A subagent's session file, once its process has opened it.
    pub session: Option<PathBuf>,
    /// The model a subagent runs on, as `role · provider/model` (no role when named directly); known
    /// once its process has resolved it.
    pub model: Option<String>,
    /// The ports a running bash job's processes listen on, sorted.
    #[serde(default)]
    pub ports: Vec<u16>,
    /// The tool call that started the job (`task`, or `bash` in the background), when there is one.
    #[serde(default)]
    pub call: Option<String>,
    /// A subagent's result, first non-empty line, set when the job ends.
    #[serde(default)]
    pub result_line: Option<String>,
}

/// Input from the TUI to a command running on a pseudo-terminal.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub enum PtyInput {
    Bytes(Vec<u8>),
    Resize { cols: u16, rows: u16 },
    Kill,
}

/// The start of the `AgentEvent::Error` text for a session file that could not be created: `mu agent`
/// waits for a session before it listens, and gives up on this error instead of waiting for ever.
pub const SESSION_CREATE_FAILED: &str = "cannot create the session file";

/// Host execution time. Starts are Unix milliseconds; a missing duration means still running.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Timing {
    Turn { started_ms: i64, duration_ms: Option<u64> },
    Tool { id: String, started_ms: i64, duration_ms: Option<u64> },
    Job { name: String, started_ms: i64, duration_ms: u64 },
}

/// What the agent tells a front end. The five variants that carry an in-process reply handle are
/// `serde(skip)`: they cross a wire as `wire::WireEvent` requests with an id.
#[derive(serde::Serialize, serde::Deserialize)]
pub enum AgentEvent {
    /// Only a client that joins a running agent over a wire sees this, never the agent itself:
    /// `Replay(true)` before what it missed (the view starts afresh and stays quiet: no bell), and
    /// `Replay(false)` when it is caught up.
    Replay(bool),
    /// Client-side only: the wire negotiated for this attachment, including on reconnect.
    #[serde(skip)]
    ConnectionWire(u32),
    /// The client has received the stored prefix of a catch-up. The view can keep it for a reconnect.
    HistoryCheckpoint,
    /// A replay of just the active turn and current state, keeping the previous stored prefix.
    ReplayRetained,
    /// Sent first in a catch-up that was cut to its tail (`History::Recent`): the stored conversation goes further
    /// back, up to and including the session entry `upto`, which the host call `history_page` reads.
    Earlier {
        upto: String,
    },
    /// Sent immediately before every `TurnStart`: the session entry the turn begins after (`None`
    /// with no session file yet). A client that attaches mid-turn shows history up to here and
    /// replays the turn's events after it.
    TurnMark {
        leaf: Option<String>,
    },
    TurnStart,
    Timing(Timing),
    /// A turn began without user input. A progress-only wake sets neither flag.
    Woken {
        /// Finished jobs were handed to the model.
        jobs: bool,
        /// `mu notify` messages were handed to the model.
        notify: bool,
    },
    /// A user message entered the conversation (initial, steer or follow-up). The images are the
    /// ones attached; an older prompt's come as metadata only (`image::metadata`).
    UserPrompt {
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<crate::message::Image>,
        /// The slash command `text` was expanded from, as typed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        command: Option<String>,
    },
    Text(String),
    Thinking(String),
    /// Desired thinking level changed while a turn is running.
    ThinkingLevel(Thinking),
    /// Tool permissions changed (`/permissions`).
    PermissionMode(PermissionMode),
    /// The session's working directory changed (`/cd` or the model's `set_cwd`). The new directory,
    /// absolute. A client that attaches later gets the latest one.
    Cwd(PathBuf),
    BlockEnd,
    /// The model began a tool call; its arguments follow as `ToolCallDelta`s.
    ToolCallStart {
        id: String,
        name: String,
        /// The agent runs its own built-in tool of this name (not a plugin's or an MCP tool's).
        #[serde(default)]
        builtin: bool,
    },
    /// Raw JSON fragment of a streaming tool call's arguments.
    ToolCallDelta {
        id: String,
        json: String,
    },
    ToolStart {
        id: String,
        name: String,
        args: Value,
        /// As on `ToolCallStart`.
        #[serde(default)]
        builtin: bool,
    },
    /// For a pty call the chunk is raw terminal text, escape sequences included.
    ToolOutput {
        id: String,
        chunk: String,
    },
    /// A bash call wants a terminal. `reply` carries `(cols, rows)`; dropping it makes the tool fall back.
    #[serde(skip)]
    PtyOpen {
        id: String,
        input: mpsc::UnboundedSender<PtyInput>,
        reply: oneshot::Sender<(u16, u16)>,
    },
    /// A pty call (`id`) is waiting for keyboard input (`waiting`), or no longer is. Sent when the
    /// user should be told; not while they are typing.
    PtyWaiting {
        id: String,
        waiting: bool,
    },
    /// Current todo phases (JSON), after a change or a resume.
    Todo(Value),
    /// The next `ToolStart` (same `id`) is a call that will not run: its placeholder result follows
    /// as `ToolEnd`. Sent for calls skipped by a stop, an abort, a new user message or truncation.
    ToolSkipped {
        id: String,
    },
    ToolEnd {
        id: String,
        name: String,
        output: ToolOutput,
    },
    /// The result of tool call `id` is stored as session entry `entry`: the entry a client names to read the
    /// full result again (`history_page` with `upto` and `tool`). Sent right after the result is written.
    ToolStored {
        id: String,
        entry: String,
    },
    Retry {
        attempt: u32,
        max_attempts: u32,
        delay: Duration,
        reason: String,
    },
    /// Where the running model request is (`crate::request`).
    Request(crate::request::RequestUpdate),
    Failover {
        from: String,
        to: String,
        attempt: usize,
        total: usize,
    },
    FailoverEnd {
        model: String,
        success: bool,
    },
    Notice(String),
    /// The thinking just sent took this many seconds: a replayed history says so, where a live one
    /// is timed by the view.
    Thought {
        secs: u64,
    },
    /// A usage line for the reply just sent (`[display.usage]` of the host).
    UsageLine {
        text: String,
    },
    Error(String),
    Compacting,
    Compacted {
        before: u64,
        after: u64,
    },
    /// Snapshot of every background job (running and finished).
    Jobs(Vec<SubagentStatus>),
    /// Finished jobs whose results were handed to the model.
    JobsDelivered(Vec<String>),
    /// The newest output of a running `bash` job (redacted), at most a few times a second.
    JobOutput {
        id: String,
        tail: String,
    },
    #[serde(skip)]
    Ask {
        questions: Vec<AskQuestion>,
        reply: oneshot::Sender<Option<Vec<Answer>>>,
    },
    /// A tool call needs the user's approval. Dropping `reply` denies it and ends the turn.
    #[serde(skip)]
    Approve {
        request: ApprovalRequest,
        reply: oneshot::Sender<ApprovalDecision>,
    },
    /// A subagent is about to write the prompt-cache head `key` names. Its parent replies when the
    /// request may be sent; a dropped `reply` means now.
    #[serde(skip)]
    ClaimCacheHead {
        key: String,
        reply: oneshot::Sender<()>,
    },
    /// The request behind `ClaimCacheHead` produced output (`written`) or failed before any.
    #[serde(skip)]
    CacheHeadSettled {
        written: bool,
    },
    /// `web_search` was called and no backend is set up: the front end runs the setup wizard and
    /// replies whether web search is now ready. A dropped `reply` means no.
    #[serde(skip)]
    WebSetup {
        reply: oneshot::Sender<bool>,
    },
    #[serde(skip)]
    Review {
        request: ReviewRequest,
        reply: oneshot::Sender<ActionChoice>,
    },
    /// A question or an approval was answered, by whichever client got there first. Both UIs print it;
    /// across a wire it comes from the agent as `WireEvent::Answered`, and a UI that is not attached
    /// raises it itself.
    Answered {
        /// An approval (otherwise a question).
        approval: bool,
        summary: String,
        /// The answering client's host.
        host: String,
        /// One line: what was answered.
        answer: String,
    },
    /// This connection's role changed: `control` when it acts on the session, else it only watches the
    /// connection `controller` (the client that has the session). Sent when it joins and when it is demoted.
    Role {
        control: bool,
        controller: Option<crate::live::ClientInfo>,
    },
    /// A plan was saved to the store without being approved.
    PlanParked {
        id: String,
        path: PathBuf,
    },
    /// The repository's pending plans, newest first.
    PlanList(Vec<PlanMeta>),
    Status(StatusSnapshot),
    TurnEnd {
        aborted: bool,
    },
    /// The turn ended on a fatal error, already reported as an `Error`, and is followed by `TurnEnd`.
    /// The agent loop sends it when a run fails (a provider or compaction error), not when it is
    /// aborted or stopped. A `-p` run that sees it exits 1 even if a stop was requested, so a
    /// failure is not reported as "interrupted, resume with …".
    TurnFailed,
    /// What is queued for the agent; sent whenever it changes.
    Queue(QueueState),
    /// A queued message taken back by `Command::PopQueue`, or the prompt `Command::Rewind` took back.
    QueuePopped(UserInput),
    /// Reply to mobile take-back: the session server keeps the result for this connection's successor.
    QueueTaken {
        id: u64,
        input: Option<UserInput>,
    },
    /// The prompts and closing replies of the conversation that `Command::Rewind` can go back to, oldest first.
    RewindPoints(Vec<RewindPoint>),
    /// In-process only: the session was rewound; attached snapshot clients need a fresh page.
    #[serde(skip)]
    Rewound,
    /// The running turn's prompt was taken back (`Command::Withdraw`). Sent before its `TurnEnd`.
    Withdrawn,
    /// Queued input a finished turn did not take. Sent after its `TurnEnd`; the front end restores it.
    QueuedDropped(Vec<UserInput>),
    Exit,
    /// In-process only: `event` is for connection `origin` alone. The server unwraps it; it never
    /// reaches the wire, catch-up or another client.
    #[serde(skip)]
    To {
        origin: u64,
        event: Box<AgentEvent>,
    },
    /// In-process only: the held session's lifecycle state changed. The server pushes its row.
    #[serde(skip)]
    Lifecycle,
}

const COMPACTION_ERROR_PREFIX: &str = "compaction failed: ";

impl AgentEvent {
    pub fn to_origin(self, origin: Option<u64>) -> Self {
        match origin {
            Some(origin) => Self::To { origin, event: Box::new(self) },
            None => self,
        }
    }

    pub fn compaction_failed(error: impl std::fmt::Display) -> Self {
        Self::Error(format!("{COMPACTION_ERROR_PREFIX}{error}"))
    }

    /// Whether this event changes compaction activity. Other errors may arrive during a background compaction.
    pub fn compaction_activity(&self) -> Option<bool> {
        match self {
            Self::Compacting => Some(true),
            Self::Compacted { .. } | Self::TurnMark { .. } | Self::TurnEnd { .. } | Self::TurnFailed => Some(false),
            Self::Error(message) if message.starts_with(COMPACTION_ERROR_PREFIX) => Some(false),
            _ => None,
        }
    }
}

/// An approval's answer as one line: `allow once`, `allow for this session (touch *)`, `deny`.
pub fn decision_line(d: &ApprovalDecision) -> String {
    use crate::permissions::ApprovalScope;
    match d {
        ApprovalDecision::Allow { scope, note, patterns, model, .. } => {
            let mut s = match scope {
                ApprovalScope::Once => "allow once".to_string(),
                ApprovalScope::Session => "allow for this session".into(),
                ApprovalScope::Project => "allow in this project".into(),
                ApprovalScope::Global => "allow everywhere".into(),
            };
            if let Some(m) = model {
                s.push_str(&format!(" on {m}"));
            }
            if let Some(p) = patterns.as_ref().filter(|p| !p.is_empty()) {
                s.push_str(&format!(" ({})", p.join(", ")));
            }
            if note.is_some() {
                s.push_str(", with a note");
            }
            one_line(&s)
        }
        ApprovalDecision::Deny { note } => {
            if note.is_some() {
                "deny, with a note".into()
            } else {
                "deny".into()
            }
        }
        ApprovalDecision::Unavailable => "unavailable".into(),
    }
}

/// A question's answers as one line, the questions' answers joined by `; `.
pub fn answers_line(answers: &Option<Vec<Answer>>) -> String {
    let Some(answers) = answers else { return "cancelled".into() };
    if answers.is_empty() {
        return "no answer".into();
    }
    let part = |a: &Answer| match a {
        Answer::Options(picks) => picks.join(", "),
        Answer::Noted { picks, .. } => format!("{}, with a note", picks.join(", ")),
        Answer::Custom(t) => format!("\"{t}\""),
        Answer::Skipped => "skipped".to_string(),
        Answer::Cancelled => "cancelled".to_string(),
    };
    one_line(&answers.iter().map(part).collect::<Vec<_>>().join("; "))
}

/// At most 100 columns, on one line.
fn one_line(s: &str) -> String {
    crate::text::truncate_text(&s.replace('\n', " "), 100)
}

impl AgentEvent {
    /// A user prompt with no images and no command.
    pub fn user_prompt(text: impl Into<String>) -> Self {
        AgentEvent::UserPrompt { text: text.into(), images: Vec::new(), command: None }
    }

    /// The prompt an input makes: its text, images and command.
    pub fn prompt_of(input: &UserInput) -> Self {
        AgentEvent::UserPrompt {
            text: input.text.clone(),
            images: input.images.clone(),
            command: input.command.clone(),
        }
    }
}

pub type EventTx = mpsc::UnboundedSender<AgentEvent>;
