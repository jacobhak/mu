//! The agent's side of the screen: running tools, streaming tool calls, background jobs and the
//! todo list, and the blocks committed to the transcript. `AgentView::on_event` reduces agent events
//! into it without an `App` and without a width; what it cannot do alone (overlays, the inbox, the
//! bell) comes back as an `Effect`.

use crate::bell::{self, WokenBell};
use crate::block::{
    Block, BlockId, Call, CallState, Compaction, CostState, Entry, Fold, ImageRef, JobBlock, Key, LiveOutput,
    NoticeTone, Origin, State, ToolBlock, ToolKind, args_weight,
};
use crate::limits;
use crate::partial_json::Partial;
use crate::recent::{note_mentioned, note_recent};
use crate::stream::{Kind, Stream};
use crate::terminal::Terminal;
use mu_base::config::{MuNotify, NotifyKind};
use mu_base::events::{
    ActionChoice, AgentEvent, Answer, AskQuestion, PlanMeta, QueueState, ReviewRequest, RewindPoint, StatusSnapshot,
};
use mu_base::events::{JobKind, SubagentStatus, Timing};
use mu_base::message::UserInput;
use mu_base::permissions::{ApprovalDecision, ApprovalRequest};
use mu_base::request::{RequestUpdate, RequestWatch};
use mu_base::todo::Phase;
use mu_base::tool::ToolOutput;
use mu_common::paths::Home;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::oneshot;

mod deferred;
pub use deferred::{Body, Fetch, ToolDetails};

/// Bash commands kept for `/copy`.
const BASH_CMDS_MAX: usize = 50;

const OPEN_CALLS_MAX: usize = 256;
/// Prefix retained for a streaming tool's argument preview in a bounded window.
pub const STREAMING_ARGS_MAX: usize = 6 << 10;
const OLDER_NOT_SHOWN: &str =
    "Older history is not shown: the transcript is full. Reconnect to load earlier history again";

#[derive(Clone, Copy)]
struct BlockWindow {
    entries: usize,
    text: usize,
}

/// Text of the shared abort notice. A client can project its own wording when the turn ends.
pub const ABORT_NOTICE: &str = "[aborted]";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToolTiming {
    pub started_ms: i64,
    pub duration_ms: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimingRowKind {
    Turn,
    Job,
}

/// The wire timing of a notice block; the notice text is its label.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimingRow {
    pub kind: TimingRowKind,
    pub started_ms: i64,
    pub duration_ms: u64,
}

#[derive(Default)]
pub(crate) struct WireTiming {
    turn_started_ms: Option<i64>,
    pub(crate) tools: BTreeMap<BlockId, ToolTiming>,
    pub(crate) rows: BTreeMap<BlockId, TimingRow>,
}

impl WireTiming {
    fn forget(&mut self, id: BlockId) {
        self.tools.remove(&id);
        self.rows.remove(&id);
    }
}

/// A model retry and the most recent sample of its remaining wait.
pub struct RetryWait {
    block: BlockId,
    until: Instant,
    left: Duration,
}

/// The arguments of a streaming call as they arrive.
struct StreamingArgs {
    json: Partial,
    remaining: Option<usize>,
    /// New bytes arrived since the entry's `args` were last computed.
    stale: bool,
}

impl StreamingArgs {
    fn push(&mut self, delta: &str) {
        let delta = if let Some(remaining) = &mut self.remaining {
            let end = delta.floor_char_boundary((*remaining).min(delta.len()));
            *remaining = remaining.saturating_sub(delta.len());
            &delta[..end]
        } else {
            delta
        };
        if !delta.is_empty() {
            self.json.push(delta);
            self.stale = true;
        }
    }
}

fn bounded_call_args(mut args: Value, cap: usize) -> Value {
    if args_weight(&args) <= cap {
        return args;
    }
    let Value::Object(fields) = &mut args else { return Value::Null };
    let mut remaining = cap.saturating_sub(size_of::<Value>());
    fields.retain(|key, value| {
        if let Value::String(text) = value
            && text.len() > STREAMING_ARGS_MAX
        {
            text.truncate(text.floor_char_boundary(STREAMING_ARGS_MAX));
            text.shrink_to_fit();
        }
        let weight = size_of::<String>() + key.len() + args_weight(value);
        if weight > remaining {
            return false;
        }
        remaining -= weight;
        true
    });
    args
}

#[derive(Clone, Copy, Default)]
struct JobUsage {
    cost: Option<f64>,
    tokens: Option<u64>,
    context: Option<u64>,
}

/// What the reducer leaves for the UI: the parts that need an overlay, the inbox or the bell.
pub enum Effect {
    /// A notice for the user, of a kind whose `[notify]` switch is on (`bell::gate`).
    Notify(NotifyKind),
    /// An image the view holds only the metadata of is to be shown: ask the host that stored it
    /// for `blob` (`host::images::IMAGE_BYTES`), and give the answer to `AgentView::local_image`.
    ImageBytes {
        block: BlockId,
        index: usize,
        blob: String,
    },
    /// The session's working directory changed.
    Cwd(PathBuf),
    /// The view starts afresh (a client about to replay a conversation).
    Restarted,
    Ask {
        questions: Vec<AskQuestion>,
        reply: oneshot::Sender<Option<Vec<Answer>>>,
    },
    /// A tool call needs the user's approval.
    Approve {
        request: ApprovalRequest,
        reply: oneshot::Sender<ApprovalDecision>,
    },
    Review {
        request: ReviewRequest,
        reply: oneshot::Sender<ActionChoice>,
    },
    /// `web_search` needs a backend: run the setup wizard and reply whether web search is ready.
    WebSetup {
        reply: oneshot::Sender<bool>,
    },
    PlanList(Vec<PlanMeta>),
    /// The prompts `/rewind` can go back to.
    RewindPoints(Vec<RewindPoint>),
    /// A subagent finished: read its final session usage, then print its row.
    SubagentCost(SubagentStatus),
    /// The job snapshot changed: an open jobs panel takes it.
    JobsChanged,
    /// A bash job's output changed: an open jobs panel takes it from `AgentView::job_out`.
    JobOutput(String),
    /// The turn ended.
    TurnEnded {
        aborted: bool,
    },
    /// A queued message taken back by `PopQueue`: it goes to the composer.
    Popped(UserInput),
    /// Queued input the turn did not take, back to the composer.
    Restore {
        queued: Vec<UserInput>,
    },
}

/// What happened to the retained entries, in the order it happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Opened(BlockId),
    Changed(BlockId),
    Closed(BlockId),
    /// One entry was removed without discarding the transcript before it.
    Removed(BlockId),
    /// The view started afresh: every entry is gone.
    Reset,
    /// An image's bytes came (`AgentView::local_image`).
    Image(BlockId),
    /// The view let go of the closed entries before this id (`Retention::Window`): the history before it is on disk.
    Evicted(BlockId),
    /// An earlier page of history came (`AgentView::prepend`): entries `first` to `last` are new, before all others.
    Prepended {
        first: BlockId,
        last: BlockId,
    },
    /// The request queue changed.
    Requests,
    /// Session state that is not transcript changed.
    Session,
}

/// What a view keeps of the entries it has closed. The owner of the view decides: a front end never holds a whole
/// transcript (DESIGN.md, "Memory discipline").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Retention {
    /// Every one: a view of a stored conversation that is read whole (a subagent's page).
    #[default]
    All,
    /// Only what is open, and what has not been handed on: a closed entry stays until `take_changes` has reported it
    /// once, so a UI that prints a block when it closes (the terminal) can read it, and then it goes.
    Open,
    /// Open entries and the newest turns whose closed blocks hold at most this many bytes (`Block::weight`); the
    /// older turns go when `take_changes` is called, and `prepend` brings earlier pages back.
    Window { cap: usize },
}

/// Where a turn's first entry is, and the session entry before it, for `history_page`.
#[derive(Clone, Debug)]
struct TurnStart {
    first: BlockId,
    leaf: Option<String>,
}

/// The stored prefix's non-block indexes. Its blocks live in `entries`, including any earlier pages.
struct HistoryCheckpoint {
    end: BlockId,
    replies: Vec<String>,
    reply_blocks: VecDeque<std::ops::Range<u64>>,
    bash_cmds: Vec<String>,
    recent_files: VecDeque<String>,
}

/// The first id a view hands out: earlier pages (`prepend`) take the ids below.
const FIRST_ID: u64 = 1 << 40;

/// Where the read of the subagents' costs stands: one is asked for at a time.
#[derive(Default)]
pub struct SpendRead {
    pub asked: bool,
    /// The jobs or the session moved on while it was out.
    pub again: bool,
    pub last: Option<Instant>,
}

impl SpendRead {
    /// Has it been a while since the last ask (the host reads children that are still running).
    pub fn due(&self) -> bool {
        self.last.is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(1))
    }
}

pub struct AgentView {
    /// The streamed conversation's open text and thinking, and the smooth reveal.
    pub stream: Stream,
    /// Every block since the view began, closed ones included, oldest first (ids rise).
    entries: Vec<Entry>,
    source_cwd: Option<PathBuf>,
    next_id: u64,
    /// The lowest id handed out: `prepend` goes below it.
    low_id: u64,
    changes: Vec<Change>,
    retention: Retention,
    // Snapshot pages contain individual blocks, not necessarily whole turns.
    block_window: Option<BlockWindow>,
    unmatched: HashMap<String, Vec<AgentEvent>>,
    skipped: HashSet<BlockId>,
    thinking_started: HashMap<BlockId, i64>,
    /// The turns whose entries the view holds, oldest first (not kept under `Retention::Open`).
    turns: VecDeque<TurnStart>,
    /// The entries the last batch of changes reported closed (`Retention::Open`).
    reported: HashSet<BlockId>,
    /// The closed tool results whose bodies can be let go of and fetched again (`deferred`).
    tools: BTreeMap<BlockId, deferred::Source>,
    /// The newest closed result of each call id: what a `ToolStored` of that id is about.
    last_results: HashMap<String, BlockId>,
    /// The closed result whose `ToolStored` is still to come: no turn is let go of meanwhile (`deferred`).
    awaiting_stored: Option<BlockId>,
    /// The connection sends `ToolStored`; only a live result then waits for it (`deferred`).
    stored_notices: bool,
    /// The results a reader has open: their bodies, and the turns that hold them, are not let go of.
    pinned: HashSet<BlockId>,
    browsing: bool,
    /// The open call entry of each call id, and the arguments of those still streaming.
    open_calls: HashMap<String, BlockId>,
    streaming: HashMap<String, StreamingArgs>,
    /// Images already asked for.
    images_asked: HashSet<(BlockId, usize)>,
    /// Latest background-job snapshot, and finished jobs already printed to the transcript.
    pub jobs: Vec<SubagentStatus>,
    /// The host's read of the subagents' session files for the status line's cost.
    pub spend: SpendRead,
    /// What the subagents have spent, as the last read found it.
    pub subagent_cost: f64,
    /// What each subagent session has cost by itself, as the last read found it, for the running rows.
    pub child_costs: HashMap<PathBuf, f64>,
    child_usage: HashMap<String, JobUsage>,
    jobs_committed: HashSet<String>,
    /// Newest output of each background bash job, for the jobs panel.
    pub job_out: HashMap<String, String>,
    /// The running job the inline marker is on, by name: `Alt+K` cancels it.
    pub job_focus: Option<String>,
    pub todo: Vec<Phase>,
    pub status: StatusSnapshot,
    pub(crate) seen_status: bool,
    seen_permissions: bool,
    pub failover_candidate: Option<String>,
    /// Bash commands run, for `/copy`.
    pub bash_cmds: Vec<String>,
    /// Files the tools touched or replies mentioned, newest first, for `/open`.
    pub recent_files: VecDeque<String>,
    reply_text: String,
    reply_start: u64,
    /// A single reply can commit several prose blocks as it streams.
    reply_blocks: VecDeque<std::ops::Range<u64>>,
    /// Embedded terminal of a running `bash` call with `pty: true`.
    pub pty: Option<Terminal>,
    pub running: bool,
    failed: bool,
    /// The most recent user prompt in the running turn.
    turn_prompt: Option<BlockId>,
    /// A withdrawal ends the turn without an abort notice.
    withdrew: bool,
    /// This connection only watches the session: another connection controls it.
    pub observing: bool,
    pub compacting: bool,
    /// The open entry of the compaction in progress.
    compaction: Option<BlockId>,
    /// The todo list's entry.
    todo_entry: Option<BlockId>,
    /// The active model request backoff, separate from the historical retry notice.
    pub retry_wait: Option<RetryWait>,
    pub request: RequestWatch,
    /// First block id that can belong to the current model request's attempt.
    attempt_start: Option<BlockId>,
    pub turn_started: Option<Instant>,
    pub(crate) wire_timing: Option<WireTiming>,
    /// The fold of blocks opened from now on (Ctrl+O); each block folds on its own after that.
    pub default_fold: Fold,
    /// The fold a view starts with: the configured one.
    start_fold: Fold,
    pub queued: QueueState,
    /// Set by clients handling `Effect::TurnEnded`, to suppress the notice when restoring queued input.
    pub turn_aborted: bool,
    bell: WokenBell,
    notify_cfg: MuNotify,
    /// A client is being shown what it missed: nothing rings.
    pub catching_up: bool,
    pub replaying_retained: bool,
    history_checkpoint: Option<HistoryCheckpoint>,
    /// The stored conversation goes further back than the view holds: the session entry the earlier history ends at
    /// (`AgentEvent::Earlier`, `host::history::HISTORY_PAGE`). `None` when the view holds it all.
    earlier: Option<String>,
    /// `show_thinking` and `smooth`, for a view that starts afresh.
    fresh: (bool, bool),
    /// The host's home directory, to show a skill's path under it as `~`.
    home: Option<String>,
    /// The UI's screen (columns, rows), set on resize: a pty is opened to fit it.
    term_size: (usize, usize),
    /// Whose blob store the images are read from and kept in.
    blobs: Home,
}

impl Default for AgentView {
    fn default() -> Self {
        Self::new(true, false)
    }
}

impl AgentView {
    /// Keeps the view's images in `home`'s profile's blob store (the process's own, without this).
    pub fn with_blobs(mut self, home: Home) -> Self {
        self.blobs = home;
        self
    }

    pub fn with_home(mut self, home: Option<String>) -> Self {
        self.home = home;
        self
    }

    /// How full the context is, as `(used, window)`, for a review to say what keeping it would cost.
    pub fn review_context(&self) -> Option<(u64, u64)> {
        self.status
            .context_tokens
            .filter(|_| self.status.context_window > 0)
            .map(|t| (t, self.status.context_window as u64))
    }

    /// The home directory once the host has said it (a view is shown before its host answers).
    pub fn set_home(&mut self, home: Option<String>) {
        self.home = home;
    }

    /// What the view keeps of what it has closed (`Retention`).
    pub fn with_retention(mut self, retention: Retention) -> Self {
        self.retention = retention;
        self
    }

    /// Bounds a row-oriented transcript whose pages may split turns and even open tool calls.
    pub fn with_block_window(mut self, entries: usize, text: usize) -> Self {
        self.block_window = Some(BlockWindow { entries, text });
        self.stream.set_block_limit(text);
        self
    }

    pub fn status_snapshot(&self) -> Option<&StatusSnapshot> {
        self.seen_status.then_some(&self.status)
    }

    pub fn reported_permissions(&self) -> Option<mu_base::permissions::PermissionMode> {
        self.seen_permissions.then_some(self.status.permissions)
    }

    pub fn call_skipped(&self, id: BlockId) -> bool {
        self.skipped.contains(&id)
    }

    pub fn thinking_started_ms(&self, id: Option<BlockId>) -> Option<i64> {
        match id {
            Some(id) => self.thinking_started.get(&id).copied(),
            None => self.stream.live_thinking_started().and_then(unix_started_ms),
        }
    }

    /// Releases the oldest inline prompt bytes after their blob names have been resolved.
    pub fn limit_inline_images(&mut self, cap: usize) {
        let mut held = 0;
        for entry in self.entries.iter_mut().rev() {
            if let Block::UserPrompt { images, .. } = &mut entry.block {
                for image in images.iter_mut().rev().filter(|i| !i.data.is_empty() && !i.blob.is_empty()) {
                    held += image.bytes as usize;
                    if held > cap {
                        image.data = String::new();
                    }
                }
            }
        }
    }

    /// `with_retention` for a view that exists: what it keeps from the next `take_changes` on.
    pub fn set_retention(&mut self, retention: Retention) {
        self.retention = retention;
    }

    /// Keep host timestamps and insert transcript rows for completed turns and background jobs.
    pub fn with_wire_timing(mut self) -> Self {
        self.wire_timing.get_or_insert_with(WireTiming::default);
        self
    }

    pub fn with_notify(mut self, cfg: MuNotify) -> Self {
        self.notify_cfg = cfg;
        self
    }

    pub fn set_notify(&mut self, cfg: MuNotify) {
        self.notify_cfg = cfg;
    }

    pub fn set_smooth_streaming(&mut self, smooth: bool) {
        self.fresh.1 = smooth;
        self.stream.set_smooth(smooth);
    }

    /// Where blocks start folded or expanded (`[display] fold`), here and after a replay.
    pub fn with_fold(mut self, fold: Fold) -> Self {
        self.start_fold = fold;
        self.default_fold = fold;
        self
    }

    pub fn new(show_thinking: bool, smooth: bool) -> Self {
        Self {
            stream: Stream::new(show_thinking, smooth),
            entries: Vec::new(),
            source_cwd: None,
            next_id: FIRST_ID,
            low_id: FIRST_ID,
            changes: Vec::new(),
            retention: Retention::All,
            block_window: None,
            unmatched: HashMap::new(),
            skipped: HashSet::new(),
            thinking_started: HashMap::new(),
            turns: VecDeque::new(),
            reported: HashSet::new(),
            tools: BTreeMap::new(),
            last_results: HashMap::new(),
            awaiting_stored: None,
            stored_notices: false,
            pinned: HashSet::new(),
            browsing: false,
            open_calls: HashMap::new(),
            streaming: HashMap::new(),
            images_asked: HashSet::new(),
            jobs: Vec::new(),
            spend: SpendRead::default(),
            subagent_cost: 0.0,
            child_costs: HashMap::new(),
            child_usage: HashMap::new(),
            jobs_committed: HashSet::new(),
            job_out: HashMap::new(),
            job_focus: None,
            todo: Vec::new(),
            status: StatusSnapshot::default(),
            seen_status: false,
            seen_permissions: false,
            failover_candidate: None,
            bash_cmds: Vec::new(),
            recent_files: Default::default(),
            reply_text: String::new(),
            reply_start: FIRST_ID,
            reply_blocks: VecDeque::new(),
            pty: None,
            running: false,
            failed: false,
            turn_prompt: None,
            withdrew: false,
            observing: false,
            compacting: false,
            compaction: None,
            todo_entry: None,
            retry_wait: None,
            request: RequestWatch::default(),
            attempt_start: None,
            turn_started: None,
            wire_timing: None,
            default_fold: Fold::Folded,
            start_fold: Fold::Folded,
            queued: QueueState::default(),
            turn_aborted: false,
            bell: WokenBell::default(),
            notify_cfg: MuNotify::default(),
            catching_up: false,
            replaying_retained: false,
            history_checkpoint: None,
            earlier: None,
            fresh: (show_thinking, smooth),
            home: None,
            term_size: (80, 24),
            blobs: Home::from_env(),
        }
    }

    /// The host's home directory, for laying blocks out.
    pub fn home(&self) -> Option<&str> {
        self.home.as_deref()
    }

    /// The agent's directory for new prose, not the directory of a reply already in the transcript.
    pub fn set_source_cwd(&mut self, cwd: &std::path::Path) {
        let cwd = cwd.is_absolute().then(|| cwd.to_path_buf());
        if self.source_cwd != cwd {
            if self.block_window.is_some() {
                self.finish_block();
            } else if !self.reply_text.is_empty() {
                self.stream.flush_reveal();
                self.end_text_block();
            }
            self.source_cwd = cwd;
        }
    }

    pub fn source_cwd(&self, block: Option<BlockId>) -> Option<&std::path::Path> {
        match block {
            Some(id) => self.entry(id)?.source_cwd.as_deref(),
            None => self.source_cwd.as_deref(),
        }
    }

    /// The UI's screen size changed; an open terminal follows it.
    pub fn set_size(&mut self, width: usize, height: usize) {
        self.term_size = (width, height);
        if let Some(p) = self.pty.as_mut() {
            p.resize(width, height);
        }
    }

    /// Whether the screen needs redrawing on a timer: something is running or streaming.
    pub fn busy(&self) -> bool {
        self.running
            || self.retry_wait.is_some()
            || self.compacting
            || self.stream.thinking_active()
            || !self.open_calls.is_empty()
            || self.jobs.iter().any(|j| j.state.is_active())
    }

    /// Recomputes the arguments of streaming calls that got new bytes; at most once per frame,
    /// since deltas arrive far more often than frames are drawn.
    pub fn refresh_call_args(&mut self) {
        let stale: Vec<String> = self.streaming.iter().filter(|(_, s)| s.stale).map(|(id, _)| id.clone()).collect();
        for id in stale {
            let Some(s) = self.streaming.get_mut(&id) else { continue };
            s.stale = false;
            let value = s.json.value();
            if let (Some(v), Some(i)) = (value, self.open_call(&id)) {
                if let Block::Call(c) = &mut self.entries[i].block {
                    c.args = v;
                    c.kind = ToolKind::from_call(&c.name, c.builtin, &c.args);
                }
                self.touch(i);
            }
        }
    }

    /// The open call entries, oldest first.
    pub fn open_calls(&self) -> Vec<(&Entry, &Call)> {
        let mut ids: Vec<BlockId> = self.open_calls.values().copied().collect();
        ids.sort();
        ids.into_iter()
            .filter_map(|id| self.entry(id))
            .filter_map(|e| match &e.block {
                Block::Call(c) => Some((e, c)),
                _ => None,
            })
            .collect()
    }

    fn index_of(&self, id: BlockId) -> Option<usize> {
        self.entries.binary_search_by_key(&id, |e| e.id).ok()
    }

    /// The closed entry of the `bash` call that started background job `job`.
    fn launch_row(&self, job: &str) -> Option<usize> {
        self.entries.iter().rposition(|e| {
            e.state == State::Closed
                && matches!(&e.block, Block::Result { blocks, .. }
                    if blocks.iter().any(|b| matches!(b, ToolBlock::BashBackground { id } if id == job)))
        })
    }

    /// The entry of an open call.
    fn open_call(&self, call: &str) -> Option<usize> {
        self.index_of(*self.open_calls.get(call)?)
    }

    /// The entry with this id.
    pub fn entry(&self, id: BlockId) -> Option<&Entry> {
        self.index_of(id).map(|i| &self.entries[i])
    }

    /// The content of an entry changed.
    fn touch(&mut self, i: usize) {
        let e = &mut self.entries[i];
        e.generation += 1;
        let c = Change::Changed(e.id);
        if self.changes.last() != Some(&c) {
            self.changes.push(c);
        }
    }

    fn next_entry(&mut self, key: Option<Key>, state: State, fold: Fold, block: Block) -> BlockId {
        let id = BlockId(self.next_id);
        self.next_id += 1;
        let source_cwd = if matches!(block, Block::Prose { .. }) { self.source_cwd.clone() } else { None };
        self.entries.push(Entry { id, origin: Origin::Agent, state, key, fold, block, source_cwd, generation: 0 });
        self.changes.push(Change::Opened(id));
        id
    }

    /// Adds a block that is final at once.
    pub fn push_block(&mut self, block: Block) -> BlockId {
        self.push_folded(block, Fold::Folded)
    }

    /// Closes a finished subagent's row with its session cost when only cost was read.
    pub fn subagent_cost(&mut self, name: &str, cost: Option<f64>) {
        self.subagent_usage(name, cost, None, None);
    }

    /// Replaces a subagent's usage snapshot, including clearing fields that are now unknown.
    /// A finished row waiting for its final read closes with it.
    pub fn subagent_usage(&mut self, name: &str, cost: Option<f64>, tokens: Option<u64>, context: Option<u64>) {
        if self.jobs.iter().any(|j| j.name == name && j.kind == JobKind::Subagent && j.state.is_active()) {
            self.child_usage.insert(name.to_string(), JobUsage { cost, tokens, context });
            return;
        }
        let key = Key::Job(name.to_string());
        let Some(e) = self.entries.iter_mut().find(|e| e.state == State::Open && e.key.as_ref() == Some(&key)) else {
            return;
        };
        let Block::Job(JobBlock::Row {
            cost: state @ CostState::Pending,
            tokens: row_tokens,
            context: row_context,
            ..
        }) = &mut e.block
        else {
            return;
        };
        *state = cost.filter(|c| *c > 0.0).map_or(CostState::Unknown, CostState::Known);
        *row_tokens = tokens;
        *row_context = context;
        e.state = State::Closed;
        e.generation += 1;
        self.changes.push(Change::Closed(e.id));
    }

    /// Adds a block the client made itself (its own notice or error). It is not part of the
    /// agent's conversation, and a replay drops it with everything else.
    pub fn local(&mut self, block: Block) -> BlockId {
        let id = self.push_block(block);
        if let Some(e) = self.entries.last_mut() {
            e.origin = Origin::Client;
        }
        id
    }

    /// Removes the newest prompt, and the retry rows of its requests.
    fn withdraw_prompt(&mut self) {
        let Some(at) = self.turn_prompt.take().and_then(|id| self.index_of(id)) else { return };
        self.retry_wait = None;
        for i in (at..self.entries.len()).rev() {
            if i == at || matches!(self.entries[i].block, Block::Retry { .. }) {
                let id = self.entries.remove(i).id;
                self.changes.push(Change::Removed(id));
            }
        }
    }

    /// Drops the entry `id` a client added with `local`; an entry of the agent's stays.
    pub fn drop_local(&mut self, id: BlockId) {
        if let Some(i) = self.index_of(id).filter(|i| self.entries[*i].origin == Origin::Client) {
            self.entries.remove(i);
            self.changes.push(Change::Removed(id));
        }
    }

    fn push_folded(&mut self, block: Block, fold: Fold) -> BlockId {
        let id = self.next_entry(None, State::Closed, fold, block);
        self.changes.push(Change::Closed(id));
        id
    }

    fn remove_open_call(&mut self, call: &str) {
        self.streaming.remove(call);
        if let Some(id) = self.open_calls.remove(call)
            && let Some(i) = self.index_of(id)
        {
            self.entries.remove(i);
            if let Some(timing) = &mut self.wire_timing {
                timing.forget(id);
            }
            self.changes.push(Change::Removed(id));
        }
    }

    /// The todo entry follows the list: opened with the first non-empty one, updated in place after.
    fn sync_todo(&mut self) {
        let block = Block::Todo { phases: self.todo.clone() };
        match self.todo_entry.and_then(|id| self.index_of(id)) {
            Some(i) if self.entries[i].block != block => {
                self.entries[i].block = block;
                self.touch(i);
            }
            Some(_) => {}
            None if self.todo.is_empty() => {}
            None => {
                self.todo_entry = Some(self.next_entry(Some(Key::Todo), State::Open, Fold::Folded, block));
            }
        }
    }

    /// A compaction the turn ended without finishing leaves nothing behind.
    fn drop_compaction(&mut self) {
        if let Some(id) = self.compaction.take()
            && let Some(i) = self.index_of(id)
        {
            self.entries.remove(i);
            self.changes.push(Change::Removed(id));
        }
    }

    fn remove_open_calls(&mut self, only_streaming: bool) {
        let ids: Vec<String> = self
            .open_calls()
            .into_iter()
            .filter(|(_, c)| !only_streaming || c.state == CallState::Streaming)
            .map(|(_, c)| c.id.clone())
            .collect();
        for id in ids {
            self.remove_open_call(&id);
        }
    }

    /// A turn failed or was aborted, and no new work has superseded that failure.
    pub fn failed(&self) -> bool {
        self.failed
    }

    /// The current turn's start on the host's clock, in Unix milliseconds.
    pub fn turn_started_ms(&self) -> Option<i64> {
        self.wire_timing.as_ref()?.turn_started_ms
    }

    pub fn tool_timing(&self, id: BlockId) -> Option<ToolTiming> {
        self.wire_timing.as_ref()?.tools.get(&id).copied()
    }

    pub fn timing_row(&self, id: BlockId) -> Option<TimingRow> {
        self.wire_timing.as_ref()?.rows.get(&id).copied()
    }

    /// The retained blocks, oldest first.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// What happened to the entries since the last call. What the view's `Retention` lets go of goes first, so it
    /// is reported (`Change::Evicted`) in the same batch.
    pub fn take_changes(&mut self) -> Vec<Change> {
        match self.retention {
            Retention::All => {}
            Retention::Open => {
                // An entry the previous batch reported as closed has been laid out: it may go now.
                let gone = std::mem::take(&mut self.reported);
                if !gone.is_empty() {
                    self.entries.retain(|e| e.state == State::Open || !gone.contains(&e.id));
                    if let Some(timing) = &mut self.wire_timing {
                        for id in &gone {
                            timing.forget(*id);
                        }
                        self.last_results.retain(|_, id| !gone.contains(id));
                    }
                }
                self.reported = self
                    .changes
                    .iter()
                    .filter_map(|c| match c {
                        Change::Closed(id) => Some(*id),
                        _ => None,
                    })
                    .collect();
            }
            Retention::Window { cap } => {
                self.stub_to(cap);
                if self.awaiting_stored.is_none() {
                    if let Some(window) = self.block_window {
                        self.evict_blocks(cap, window.entries);
                    } else {
                        self.evict_to(cap);
                    }
                }
            }
        }
        std::mem::take(&mut self.changes)
    }

    /// The stored conversation goes further back than the view holds: the session entry the earlier history ends
    /// at, for `history_page`.
    pub fn earlier(&self) -> Option<&str> {
        self.earlier.as_deref()
    }

    /// A page could not be read: the view stops asking for earlier history.
    pub fn give_up_earlier(&mut self) {
        self.set_earlier(None);
    }

    pub fn set_earlier(&mut self, earlier: Option<String>) {
        self.earlier = earlier;
        if self.earlier.is_none() {
            self.unmatched.clear();
        }
    }

    /// The user is browsing history (the view is not at its end): the window may be `BROWSING_FACTOR` times as big
    /// until it follows the end again.
    pub fn set_browsing(&mut self, browsing: bool) {
        self.browsing = browsing;
    }

    pub fn browsing(&self) -> bool {
        self.browsing
    }

    /// Retained transcript payload, including open entries in a row-oriented window.
    pub fn held_bytes(&self) -> usize {
        self.entries.iter().map(|e| self.entry_bytes(e)).sum()
    }

    fn entry_bytes(&self, entry: &Entry) -> usize {
        if entry.state == State::Open && self.block_window.is_none() {
            return 0;
        }
        let streaming = match &entry.block {
            Block::Call(c) if self.open_calls.get(&c.id) == Some(&entry.id) => {
                self.streaming.get(&c.id).map_or(0, |s| s.json.len())
            }
            _ => 0,
        };
        entry.block.weight()
            + self.result_bytes(entry.id)
            + entry.source_cwd.as_ref().map_or(0, |p| p.as_os_str().len())
            + streaming
    }

    /// What the closed entries may hold: `cap`, and `BROWSING_FACTOR` times as much while browsing.
    fn limit(&self, cap: usize) -> usize {
        if self.browsing { cap.saturating_mul(limits::BROWSING_FACTOR) } else { cap }
    }

    /// Lets go of the oldest turns until the closed entries hold at most `cap` bytes (`BROWSING_FACTOR` times as
    /// many while browsing). The last turn stays whatever it weighs, and so does what is open, and so does a turn
    /// that holds a result a reader has open (nothing newer goes before it) while the closed entries hold at most
    /// `BROWSING_FACTOR` times `cap`; past that the turn goes, and the result is no longer held open.
    fn evict_to(&mut self, cap: usize) {
        let beyond = cap.saturating_mul(limits::BROWSING_FACTOR);
        let cap = self.limit(cap);
        loop {
            let held = self.held_bytes();
            if held <= cap {
                break;
            }
            // Entries before the first turn's mark go first, then the first turn.
            let (cut, leaf, pop) = match (self.entries.first(), self.turns.front(), self.turns.get(1)) {
                (Some(e), Some(t0), _) if e.id < t0.first => (t0.first, t0.leaf.clone(), false),
                (_, Some(_), Some(t1)) => (t1.first, t1.leaf.clone(), true),
                _ => break,
            };
            if held <= beyond && self.pinned.iter().any(|id| *id < cut && self.index_of(*id).is_some()) {
                break;
            }
            let before = self.entries.len();
            self.entries.retain(|e| {
                let keep = e.id >= cut || e.state == State::Open;
                if !keep && let Some(timing) = &mut self.wire_timing {
                    timing.forget(e.id);
                }
                keep
            });
            self.tools = self.tools.split_off(&cut);
            self.pinned.retain(|id| *id >= cut);
            self.last_results.retain(|_, id| *id >= cut);
            if pop {
                self.turns.pop_front();
            }
            if leaf.is_some() {
                self.earlier = leaf;
            }
            if self.entries.len() == before && !pop {
                break;
            }
            self.changes.push(Change::Evicted(cut));
        }
    }

    fn forget_entry(&mut self, entry: &Entry) {
        self.pinned.remove(&entry.id);
        self.tools.remove(&entry.id);
        self.thinking_started.remove(&entry.id);
        self.skipped.remove(&entry.id);
        self.images_asked.retain(|(id, _)| *id != entry.id);
        if let Some(trace) = &mut self.wire_timing {
            trace.tools.remove(&entry.id);
            trace.rows.remove(&entry.id);
        }
        if let Some(Key::Call(call)) = &entry.key {
            if self.open_calls.get(call) == Some(&entry.id) {
                self.open_calls.remove(call);
                self.streaming.remove(call);
            }
            if self.last_results.get(call) == Some(&entry.id) {
                self.last_results.remove(call);
            }
        }
    }

    fn evict_blocks(&mut self, cap: usize, count: usize) {
        let mut held = self.held_bytes() + self.stream.live_bytes();
        let mut rows = self.entries.len() + usize::from(self.stream.live_open() || self.stream.thinking_active());
        if held <= cap && rows <= count {
            return;
        }
        let mut entries = std::mem::take(&mut self.entries);
        let mut first_kept = None;
        let mut removed = false;
        let mut prefix = false;
        entries.retain(|entry| {
            if (held <= cap && rows <= count)
                || self.pinned.contains(&entry.id)
                || (entry.origin == Origin::Client
                    && matches!(&entry.block, Block::Notice { text, .. } if text == OLDER_NOT_SHOWN))
            {
                first_kept.get_or_insert(entry.id);
                return true;
            }
            held -= self.entry_bytes(entry);
            self.forget_entry(entry);
            rows -= 1;
            removed = true;
            if first_kept.is_some() {
                self.changes.push(Change::Removed(entry.id));
            } else {
                prefix = true;
            }
            false
        });
        if removed {
            self.turns.retain(|start| {
                start.first >= BlockId(self.next_id) || entries.binary_search_by_key(&start.first, |e| e.id).is_ok()
            });
        }
        if prefix {
            self.changes.push(Change::Evicted(first_kept.unwrap_or(BlockId(self.next_id))));
        }
        self.entries = entries;
    }

    /// The start of a call may be on an unfetched snapshot page. Retain the bounded suffix that can still
    /// be matched to that start, separately from calls already known to the view.
    fn remember_tool_event(&mut self, id: &str, e: AgentEvent) {
        let Some(window) = self.block_window else { return };
        if self.earlier.is_none()
            || id.len() > 1024
            || (!self.unmatched.contains_key(id) && self.unmatched.len() >= OPEN_CALLS_MAX)
        {
            return;
        }
        let events = self.unmatched.entry(id.to_owned()).or_default();
        let room = events.len() < 8;
        let e = match e {
            AgentEvent::ToolOutput { id, mut chunk } => {
                chunk.truncate(chunk.floor_char_boundary(window.text.min(chunk.len())));
                chunk.shrink_to_fit();
                AgentEvent::ToolOutput { id, chunk }
            }
            AgentEvent::ToolCallDelta { id, mut json } => {
                json.truncate(json.floor_char_boundary(STREAMING_ARGS_MAX.min(json.len())));
                json.shrink_to_fit();
                AgentEvent::ToolCallDelta { id, json }
            }
            e => e,
        };
        match (events.last_mut(), e) {
            (Some(AgentEvent::ToolOutput { chunk: held, .. }), AgentEvent::ToolOutput { chunk, .. }) => {
                crate::stream::push_bounded(held, &chunk, window.text);
            }
            (Some(AgentEvent::ToolCallDelta { json: held, .. }), AgentEvent::ToolCallDelta { json, .. }) => {
                let end = json.floor_char_boundary((STREAMING_ARGS_MAX.saturating_sub(held.len())).min(json.len()));
                held.push_str(&json[..end]);
            }
            (_, e) if room => events.push(e),
            _ => {}
        }
    }

    pub fn finish_block(&mut self) {
        self.stream.flush_reveal();
        self.finish_thinking();
        self.end_text_block();
    }

    /// The snapshot protocol groups tool events separately from prose, with source directories local to the page.
    pub fn append_snapshot(&mut self, blocks: Vec<Vec<AgentEvent>>, earlier: Option<String>) {
        let cwd = self.source_cwd.clone();
        for events in blocks {
            self.finish_block();
            for e in events {
                self.on_event(e);
            }
        }
        // The last block can be live; only commit it here if restoring the live cwd would relabel it.
        if self.source_cwd != cwd {
            self.finish_block();
        }
        self.source_cwd = cwd;
        self.set_earlier(earlier);
    }

    pub fn replace_snapshot(&mut self, blocks: Vec<Vec<AgentEvent>>, earlier: Option<String>) {
        let mut next = self.fresh_replay();
        next.catching_up = self.catching_up;
        next.observing = self.observing;
        next.next_id = self.next_id;
        next.low_id = self.low_id;
        next.append_snapshot(blocks, earlier);
        next.finish_block();
        next.status = std::mem::take(&mut self.status);
        next.seen_status = self.seen_status;
        next.seen_permissions = self.seen_permissions;
        next.queued = std::mem::take(&mut self.queued);
        next.jobs = std::mem::take(&mut self.jobs);
        next.job_out = std::mem::take(&mut self.job_out);
        next.todo = std::mem::take(&mut self.todo);
        next.spend = std::mem::take(&mut self.spend);
        next.subagent_cost = self.subagent_cost;
        next.child_costs = std::mem::take(&mut self.child_costs);
        next.failed = false;
        next.changes.push(Change::Reset);
        *self = next;
    }

    fn earlier_does_not_fit(&mut self) {
        self.give_up_earlier();
        self.low_id -= 1;
        let id = BlockId(self.low_id);
        let block = Block::Notice { text: OLDER_NOT_SHOWN.into(), tone: NoticeTone::Info };
        self.entries.insert(
            0,
            Entry {
                id,
                origin: Origin::Client,
                state: State::Closed,
                key: None,
                fold: Fold::Folded,
                block,
                source_cwd: None,
                generation: 0,
            },
        );
        self.changes.push(Change::Prepended { first: id, last: id });
    }

    pub fn prepend_snapshot(&mut self, blocks: Vec<Vec<AgentEvent>>, earlier: Option<String>) {
        self.prepend(
            blocks
                .into_iter()
                .flat_map(|mut events| {
                    events.push(AgentEvent::BlockEnd);
                    events
                })
                .collect(),
            earlier,
        );
    }

    /// Entries for an earlier page of the stored conversation (`history_page`: its events and the entry the history
    /// before it ends at) go in front of the ones held. The page is read as a conversation would be and its entries
    /// take ids below the first, so every id keeps its meaning.
    pub fn prepend(&mut self, events: Vec<AgentEvent>, earlier: Option<String>) {
        let mut page = AgentView::new(self.stream.show_thinking(), self.fresh.1)
            .with_fold(self.default_fold)
            .with_blobs(self.blobs.clone())
            .with_home(self.home.clone());
        if let Some(window) = self.block_window {
            page = page.with_block_window(window.entries, window.text);
        }
        if self.wire_timing.is_some() {
            page = page.with_wire_timing();
        }
        for e in events {
            page.on_event(e);
        }
        page.finish_block();
        page.drop_compaction();
        let mut replaced = HashSet::new();
        if let Some(window) = self.block_window {
            let open: Vec<_> = page.open_calls.keys().cloned().collect();
            for call in open {
                if let Some(events) = self.unmatched.remove(&call) {
                    for e in events {
                        page.on_event(e);
                    }
                    if let Some(&id) = self.last_results.get(&call) {
                        replaced.insert(id);
                    }
                } else if self.open_calls.contains_key(&call) || self.last_results.contains_key(&call) {
                    page.remove_open_call(&call);
                }
            }
            let replaced_bytes: usize =
                replaced.iter().filter_map(|&id| self.entry(id)).map(|e| self.entry_bytes(e)).sum();
            if let Retention::Window { cap } = self.retention
                && (self.held_bytes() + self.stream.live_bytes() + page.held_bytes() - replaced_bytes > cap
                    || self.entries.len() + page.entries.len() - replaced.len() > window.entries)
            {
                self.earlier_does_not_fit();
                return;
            }
        } else {
            // Turn-oriented pages contain no running calls.
            page.remove_open_calls(false);
        }
        for id in replaced {
            if let Some(i) = self.index_of(id) {
                let entry = self.entries.remove(i);
                self.forget_entry(&entry);
                self.changes.push(Change::Removed(id));
            }
        }
        let span = page.next_id - FIRST_ID;
        let base = self.low_id - span;
        let moved = |id: BlockId| BlockId(base + (id.0 - FIRST_ID));
        let mut entries = std::mem::take(&mut page.entries);
        for e in &mut entries {
            e.id = moved(e.id);
        }
        let first = entries.first().map(|e| e.id);
        let last = entries.last().map(|e| e.id);
        entries.append(&mut self.entries);
        self.entries = entries;
        self.tools.extend(std::mem::take(&mut page.tools).into_iter().map(|(id, source)| (moved(id), source)));
        if let (Some(trace), Some(older)) = (&mut self.wire_timing, page.wire_timing.take()) {
            trace.tools.extend(older.tools.into_iter().map(|(id, timing)| (moved(id), timing)));
            trace.rows.extend(older.rows.into_iter().map(|(id, timing)| (moved(id), timing)));
        }
        self.thinking_started.extend(page.thinking_started.drain().map(|(id, start)| (moved(id), start)));
        self.skipped.extend(page.skipped.drain().map(moved));
        for (call, id) in page.open_calls.drain() {
            self.open_calls.entry(call).or_insert_with(|| moved(id));
        }
        self.streaming.extend(page.streaming.drain());
        if self.block_window.is_some() {
            for (call, id) in page.last_results.drain() {
                self.last_results.entry(call).or_insert_with(|| moved(id));
            }
        }
        let mut turns: VecDeque<TurnStart> =
            page.turns.drain(..).map(|t| TurnStart { first: moved(t.first), leaf: t.leaf }).collect();
        turns.append(&mut self.turns);
        self.turns = turns;
        self.low_id = base;
        self.set_earlier(earlier);
        if let (Some(first), Some(last)) = (first, last) {
            self.changes.push(Change::Prepended { first, last });
        }
    }

    fn record_wire_timing(&mut self, timing: Timing) {
        let Some(trace) = &mut self.wire_timing else { return };
        match timing {
            Timing::Turn { started_ms, duration_ms: None } => trace.turn_started_ms = Some(started_ms),
            Timing::Turn { started_ms, duration_ms: Some(duration_ms) } => {
                trace.turn_started_ms = None;
                self.push_timing_row("Turn".into(), TimingRow { kind: TimingRowKind::Turn, started_ms, duration_ms });
            }
            Timing::Job { name, started_ms, duration_ms } => {
                self.push_timing_row(name, TimingRow { kind: TimingRowKind::Job, started_ms, duration_ms });
            }
            Timing::Tool { id, started_ms, duration_ms } => {
                let Some(block) = self.open_calls.get(&id).into_iter().chain(self.last_results.get(&id)).max() else {
                    return;
                };
                if let Ok(i) = self.entries.binary_search_by_key(block, |e| e.id) {
                    let timing = ToolTiming { started_ms, duration_ms };
                    if trace.tools.insert(*block, timing) != Some(timing) {
                        self.touch(i);
                    }
                }
            }
        }
    }

    fn push_timing_row(&mut self, label: String, row: TimingRow) {
        self.finish_thinking();
        self.end_text_block();
        let id = self.push_block(Block::Notice { text: label, tone: NoticeTone::Info });
        if let Some(trace) = &mut self.wire_timing {
            trace.rows.insert(id, row);
        }
    }

    fn notice(&mut self, text: &str) {
        if self.block_window.is_some() && !text.is_empty() {
            self.finish_block();
        }
        self.push_block(Block::Notice { text: text.to_string(), tone: NoticeTone::Info });
    }

    /// Moves what the stream committed into `commits`.
    fn drain(&mut self) {
        for b in self.stream.take() {
            self.push_block(b);
        }
    }

    /// Assistant text blocks (newest last, capped), for `/copy`.
    pub fn replies(&self) -> &[String] {
        &self.stream.replies
    }

    /// Streamed text still revealing: the frame loop keeps drawing until it is shown.
    pub fn revealing(&self) -> bool {
        self.stream.revealing()
    }

    /// The active retry's block and time left, rounded up so a pending wait never shows zero.
    pub fn retry_countdown(&self) -> Option<(BlockId, Duration)> {
        self.retry_wait.as_ref().map(|wait| {
            let secs = wait.left.as_secs().saturating_add(u64::from(wait.left.subsec_nanos() > 0));
            (wait.block, Duration::from_secs(secs))
        })
    }

    /// Advances the retry clock and reveals the smooth-streamed text that `now` is due.
    pub fn tick(&mut self, now: Instant) {
        if let Some(wait) = &mut self.retry_wait {
            wait.left = wait.left.min(wait.until.saturating_duration_since(now));
            if wait.left.is_zero() {
                self.retry_wait = None;
            }
        }
        self.stream.tick(now);
        self.drain();
    }

    /// Whether thinking is shown as it streams.
    pub fn thinking_default(&self) -> bool {
        self.stream.show_thinking()
    }

    /// Ctrl+T: show or hide thinking. Showing it commits what is already stable, and every
    /// thinking block follows: a finished one is expanded when shown and a marker when hidden, and
    /// the chunks of one shown as it streamed fold with it (a UI that redraws hides them by it).
    pub fn set_thinking_default(&mut self, show: bool) {
        self.stream.set_show_thinking(show);
        self.drain();
        let fold = Fold::from(show);
        for i in 0..self.entries.len() {
            if matches!(self.entries[i].block, Block::Thinking { .. }) {
                self.refold(i, fold);
            }
        }
    }

    /// Ctrl+O: the default fold and the fold of every block that has one.
    pub fn set_default_fold(&mut self, f: Fold) {
        self.default_fold = f;
        for i in 0..self.entries.len() {
            if matches!(self.entries[i].block, Block::Result { .. } | Block::Tool(_) | Block::Job(_)) {
                self.refold(i, f);
            }
        }
    }

    fn images_mut(&mut self, id: BlockId) -> Option<(usize, &mut Vec<ImageRef>)> {
        let i = self.index_of(id)?;
        match &mut self.entries[i].block {
            Block::UserPrompt { images, .. } | Block::Result { images, .. } => Some((i, images)),
            _ => None,
        }
    }

    /// A UI is about to show the image `index` of a block: the effect that fetches its bytes when
    /// the view holds only its metadata (and has not asked yet).
    pub fn want_image(&mut self, id: BlockId, index: usize) -> Option<Effect> {
        let (_, images) = self.images_mut(id)?;
        let img = images.get(index).filter(|i| !i.held() && !i.blob.is_empty())?;
        let blob = img.blob.clone();
        self.images_asked.insert((id, index)).then_some(Effect::ImageBytes { block: id, index, blob })
    }

    /// The bytes of an image the view asked for have come; a failure is `None` and the image stays
    /// as it was.
    pub fn local_image(&mut self, id: BlockId, index: usize, image: Option<mu_base::message::Image>) {
        let Some(image) = image else { return };
        let image = mu_base::image::externalize_in(&self.blobs, image);
        let Some((i, images)) = self.images_mut(id) else { return };
        if let Some(slot) = images.get_mut(index) {
            slot.data = image.data;
            self.entries[i].generation += 1;
            self.changes.push(Change::Image(id));
        }
    }

    /// Folds or expands one block.
    pub fn set_fold(&mut self, id: BlockId, f: Fold) {
        if let Some(i) = self.entries.iter().position(|e| e.id == id) {
            self.refold(i, f);
        }
    }

    fn refold(&mut self, i: usize, f: Fold) {
        let e = &mut self.entries[i];
        if e.fold != f {
            e.fold = f;
            e.generation += 1;
            self.changes.push(Change::Changed(e.id));
        }
    }

    fn fresh_replay(&mut self) -> Self {
        let mut next = Self::new(self.fresh.0, self.fresh.1)
            .with_blobs(self.blobs.clone())
            .with_notify(self.notify_cfg)
            .with_fold(self.start_fold)
            .with_retention(self.retention)
            .with_home(self.home.take());
        if self.wire_timing.is_some() {
            next = next.with_wire_timing();
        }
        if let Some(window) = self.block_window {
            next = next.with_block_window(window.entries, window.text);
        }
        next.browsing = self.browsing;
        next.stored_notices = self.stored_notices;
        next.term_size = self.term_size;
        next.source_cwd.clone_from(&self.source_cwd);
        next.catching_up = true;
        next
    }

    /// Starts a fresh conversation without replacing its connection or its view preferences.
    pub fn clear_conversation(&mut self) {
        let mut next = self.fresh_replay();
        next.catching_up = self.catching_up;
        next.observing = self.observing;
        next.next_id = self.next_id;
        next.low_id = self.low_id;
        next.stream.set_show_thinking(self.stream.show_thinking());
        next.default_fold = self.default_fold;
        next.changes.push(Change::Reset);
        *self = next;
    }

    /// Replace the live suffix, not the bounded window of stored blocks the reader already holds.
    fn replay_retained(&mut self, checkpoint: HistoryCheckpoint) {
        let mut next = self.fresh_replay();
        next.replaying_retained = true;
        next.status = std::mem::take(&mut self.status);
        next.seen_status = self.seen_status;
        next.seen_permissions = self.seen_permissions;
        next.earlier = self.earlier.take();
        if let (Some(older), Some(current)) = (&mut next.wire_timing, &mut self.wire_timing) {
            older.tools = std::mem::take(&mut current.tools);
            older.tools.retain(|id, _| *id < checkpoint.end);
            older.rows = std::mem::take(&mut current.rows);
            older.rows.retain(|id, _| *id < checkpoint.end);
        }
        next.thinking_started = std::mem::take(&mut self.thinking_started);
        next.thinking_started.retain(|id, _| *id < checkpoint.end);
        next.next_id = self.next_id;
        next.low_id = self.low_id;
        next.changes = std::mem::take(&mut self.changes);
        next.entries = std::mem::take(&mut self.entries);
        next.entries.retain(|entry| {
            let keep = entry.id < checkpoint.end;
            if !keep {
                next.changes.push(Change::Removed(entry.id));
            }
            keep
        });
        next.turns = std::mem::take(&mut self.turns);
        next.turns.retain(|turn| turn.first < checkpoint.end);
        next.tools = std::mem::take(&mut self.tools);
        next.tools.retain(|id, _| *id < checkpoint.end);
        next.forget_loading();
        next.last_results = std::mem::take(&mut self.last_results);
        next.last_results.retain(|_, id| *id < checkpoint.end);
        next.pinned = std::mem::take(&mut self.pinned);
        next.images_asked = std::mem::take(&mut self.images_asked);
        next.images_asked.retain(|(id, _)| *id < checkpoint.end);
        next.stream.set_show_thinking(self.stream.show_thinking());
        next.default_fold = self.default_fold;
        next.stream.replies.clone_from(&checkpoint.replies);
        next.reply_blocks.clone_from(&checkpoint.reply_blocks);
        next.bash_cmds.clone_from(&checkpoint.bash_cmds);
        next.recent_files.clone_from(&checkpoint.recent_files);
        next.history_checkpoint = Some(checkpoint);
        *self = next;
    }

    /// Applies one agent event.
    pub fn on_event(&mut self, e: AgentEvent) -> Vec<Effect> {
        self.on_event_at(e, Instant::now())
    }

    /// Applies one agent event received at `now`, the clock also used by `tick`.
    pub fn on_event_at(&mut self, e: AgentEvent, now: Instant) -> Vec<Effect> {
        #[cfg(test)]
        let e = if mu_base::wire::loopback_on() { mu_base::wire::roundtrip_event(e) } else { e };
        self.request.on_event(&e, now);
        if matches!(
            e,
            AgentEvent::TurnStart
                | AgentEvent::Text(_)
                | AgentEvent::Thinking(_)
                | AgentEvent::ToolCallDelta { .. }
                | AgentEvent::ToolStart { .. }
                | AgentEvent::Error(_)
                | AgentEvent::Exit
                | AgentEvent::Request(RequestUpdate::Restarted | RequestUpdate::Ended)
        ) {
            self.retry_wait = None;
        }
        if !matches!(
            e,
            AgentEvent::Text(_)
                | AgentEvent::Thinking(_)
                | AgentEvent::ToolCallDelta { .. }
                | AgentEvent::ToolOutput { .. }
                | AgentEvent::Status(_)
                | AgentEvent::ThinkingLevel(_)
                | AgentEvent::PermissionMode(_)
                | AgentEvent::Cwd(_)
                | AgentEvent::Jobs(_)
                | AgentEvent::Todo(_)
                | AgentEvent::TurnStart
                | AgentEvent::Timing(_)
                | AgentEvent::Retry { .. }
                | AgentEvent::Request(_)
        ) {
            self.stream.flush_reveal();
            self.drain();
        }
        let mut fx = Vec::new();
        match e {
            AgentEvent::Cwd(p) => {
                self.set_source_cwd(&p);
                fx.push(Effect::Cwd(p));
            }
            AgentEvent::TurnMark { leaf } => {
                if self.retention != Retention::Open {
                    self.turns.push_back(TurnStart { first: BlockId(self.next_id), leaf });
                }
            }
            AgentEvent::HistoryCheckpoint => {
                self.end_text_block();
                self.remove_open_calls(false);
                self.history_checkpoint = Some(HistoryCheckpoint {
                    end: BlockId(self.next_id),
                    replies: self.stream.replies.clone(),
                    reply_blocks: self.reply_blocks.clone(),
                    bash_cmds: self.bash_cmds.clone(),
                    recent_files: self.recent_files.clone(),
                });
            }
            AgentEvent::Replay(true) | AgentEvent::ReplayRetained => {
                if matches!(e, AgentEvent::ReplayRetained)
                    && let Some(checkpoint) = self.history_checkpoint.take()
                {
                    self.replay_retained(checkpoint);
                } else {
                    *self = self.fresh_replay();
                    self.changes.push(Change::Reset);
                    fx.push(Effect::Restarted);
                }
            }
            AgentEvent::Replay(false) => {
                self.catching_up = false;
                self.replaying_retained = false;
                self.awaiting_stored = None;
            }
            AgentEvent::ConnectionWire(wire) => self.stored_notices = wire >= mu_base::wire::STORED_TOOLS_WIRE,
            AgentEvent::Earlier { upto } => self.set_earlier(Some(upto)),
            AgentEvent::Withdrawn => {
                self.withdrew = true;
                self.withdraw_prompt();
            }
            AgentEvent::TurnStart => {
                if self.block_window.is_some() && !self.catching_up {
                    self.finish_block();
                }
                self.turn_prompt = None;
                self.withdrew = false;
                self.failed = false;
                self.running = true;
                self.turn_started = Some(now);
                self.bell.on_turn_start();
            }
            AgentEvent::Woken { jobs, notify } => {
                if self.block_window.is_some() {
                    self.finish_block();
                }
                self.bell.on_woken();
                self.push_block(Block::Woken { jobs, notify });
            }
            AgentEvent::UserPrompt { text, images, command } => {
                self.failed = false;
                self.finish_thinking();
                self.end_text_block();
                let images = images.iter().map(|i| ImageRef::of(&self.blobs, i)).collect();
                let id = self.push_block(Block::UserPrompt { text, command, images });
                if self.running {
                    self.turn_prompt = Some(id);
                }
            }
            AgentEvent::Text(s) => {
                self.failed = false;
                if self.reply_text.is_empty() {
                    self.reply_start = self.next_id;
                }
                if self.block_window.is_some() {
                    self.finish_thinking();
                } else {
                    self.reply_text.push_str(&s);
                }
                self.stream.queue_reveal(Kind::Text, s);
                self.drain();
            }
            AgentEvent::Thought { secs } => self.stream.thought_for(secs),
            AgentEvent::UsageLine { text } => {
                self.finish_thinking();
                self.end_text_block();
                self.push_block(Block::Usage { text });
            }
            AgentEvent::Thinking(s) => {
                if self.block_window.is_some() && self.stream.live_open() {
                    self.end_text_block();
                }
                self.stream.queue_reveal(Kind::Thinking, s);
                self.drain();
            }
            AgentEvent::ToolCallStart { id, name, builtin } => {
                self.finish_thinking();
                self.end_text_block();
                if self.block_window.is_none()
                    || (self.open_calls.len() < OPEN_CALLS_MAX && id.len() + name.len() <= 1024 && !self.open_calls.contains_key(&id))
                {
                    let bounded = self.block_window.is_some() || matches!(self.retention, Retention::Window { .. });
                    let remaining = bounded.then_some(STREAMING_ARGS_MAX);
                    self.open_call_entry(id.clone(), name, json!({}), CallState::Streaming, builtin);
                    self.streaming.insert(id, StreamingArgs { json: Default::default(), remaining, stale: false });
                }
            }
            AgentEvent::ToolCallDelta { id, json } => {
                if let Some(s) = self.streaming.get_mut(&id) {
                    s.push(&json);
                } else if !self.open_calls.contains_key(&id) {
                    self.remember_tool_event(&id, AgentEvent::ToolCallDelta { id: id.clone(), json });
                }
            }
            AgentEvent::BlockEnd => self.finish_block(),
            AgentEvent::ToolStart { id, name, args, builtin } => {
                self.failed = false;
                self.streaming.remove(&id);
                self.unmatched.remove(&id);
                self.finish_thinking();
                self.end_text_block();
                let args = if let Some(window) = self.block_window {
                    if id.len() + name.len() > 1024 {
                        self.remove_open_call(&id);
                        return fx;
                    }
                    bounded_call_args(args, window.text)
                } else {
                    args
                };
                if self.block_window.is_none() && name == "bash"
                    && let Some(c) = args["command"].as_str()
                {
                    push_capped(&mut self.bash_cmds, c.to_string());
                }
                match self.open_call(&id) {
                    // The streamed call starts executing in place.
                    Some(i) => {
                        if let Block::Call(c) = &mut self.entries[i].block {
                            c.name = name;
                            c.args = args;
                            c.builtin = builtin;
                            c.kind = ToolKind::from_call(&c.name, builtin, &c.args);
                            c.state = CallState::Running;
                            c.started = now;
                        }
                        self.touch(i);
                    }
                    None if self.block_window.is_none() || self.open_calls.len() < OPEN_CALLS_MAX => {
                        self.open_call_entry(id, name, args, CallState::Running, builtin);
                    }
                    None => {}
                }
            }
            AgentEvent::PtyOpen { id, input, reply } => {
                // A pty is already open: dropping `reply` makes the tool fall back.
                if self.pty.is_none() {
                    let cells = Terminal::size_for(self.term_size.0, self.term_size.1);
                    self.pty = Some(Terminal::new(id, input, cells));
                    let _ = reply.send(cells);
                }
            }
            AgentEvent::PtyWaiting { id, waiting } => {
                if let Some(p) = self.pty.as_mut().filter(|p| p.id == id && p.waiting != waiting) {
                    p.waiting = waiting;
                    if waiting {
                        self.ring_if_attention(&mut fx);
                    } else {
                        self.bell.on_answered();
                    }
                }
            }
            AgentEvent::ToolOutput { id, chunk } => {
                if let Some(p) = self.pty.as_mut().filter(|p| p.id == id) {
                    p.feed(&chunk);
                } else if let Some(i) = self.open_call(&id) {
                    if let Block::Call(c) = &mut self.entries[i].block {
                        if let Some(window) = self.block_window {
                            c.live.push_bounded(&chunk, window.text);
                        } else {
                            c.live.push(&chunk);
                        }
                    }
                    self.touch(i);
                } else {
                    self.remember_tool_event(&id, AgentEvent::ToolOutput { id: id.clone(), chunk });
                }
            }
            AgentEvent::ToolEnd { id, name, output } => {
                if let Some(p) = self.pty.take_if(|p| p.id == id)
                    && p.waiting
                {
                    self.bell.on_answered();
                }
                self.streaming.remove(&id);
                let open = self.open_calls.remove(&id).and_then(|b| self.index_of(b));
                let args = match open.map(|i| &self.entries[i].block) {
                    Some(Block::Call(c)) => c.args.clone(),
                    _ => Value::Null,
                };
                let fallback = if self.block_window.is_some() && output.text.is_empty() && output.display.is_none() && output.meta.is_none() {
                    let mut text = match open.map(|i| &self.entries[i].block) {
                        Some(Block::Call(c)) => c.live.text(),
                        _ => String::new(),
                    };
                    if let Some(events) = self.unmatched.get(&id) {
                        for e in events {
                            if let AgentEvent::ToolOutput { chunk, .. } = e {
                                text.push_str(chunk);
                            }
                        }
                    }
                    (!text.is_empty()).then_some(text)
                } else {
                    None
                };
                self.finish_tool_result(open, &id, &name, &args, &output, fallback);
                if open.is_none() && self.block_window.is_some() && self.earlier.is_some() {
                    self.remember_tool_event(&id, AgentEvent::ToolEnd {
                        id: id.clone(), name, output: deferred::copy_output(&output),
                    });
                }
            }
            AgentEvent::Request(RequestUpdate::Sent { .. }) => {
                if self.block_window.is_some() {
                    self.finish_block();
                }
                self.attempt_start = Some(BlockId(self.next_id));
            }
            AgentEvent::Request(RequestUpdate::Restarted) => {
                self.reply_text.clear();
                self.stream.reset_stream();
                self.remove_open_calls(true);
                if let Some(first) = self.attempt_start {
                    self.entries.retain(|entry| {
                        let keep = entry.id < first || !matches!(entry.block, Block::Prose { .. } | Block::Thinking { .. });
                        if !keep {
                            self.changes.push(Change::Removed(entry.id));
                        }
                        keep
                    });
                    while self.reply_blocks.back().is_some_and(|ids| ids.start >= first.0) {
                        self.reply_blocks.pop_back();
                        self.stream.replies.pop();
                    }
                }
                self.attempt_start = Some(BlockId(self.next_id));
                if self.block_window.is_none() {
                    self.notice("Restarted model request; partial output abandoned");
                }
            }
            AgentEvent::Request(RequestUpdate::Ended) => self.attempt_start = None,
            AgentEvent::Request(_) => {}
            AgentEvent::Retry { attempt, max_attempts, delay, reason } => {
                self.reply_text.clear();
                if self.block_window.is_some() {
                    self.finish_block();
                }
                self.stream.reset_stream();
                self.remove_open_calls(true);
                let block = self.push_block(Block::Retry { attempt, max: max_attempts, reason, delay });
                // Catch-up sends a pending backoff after CaughtUp; retries within replay are historical.
                self.retry_wait = if self.catching_up || delay.is_zero() {
                    None
                } else {
                    now.checked_add(delay).map(|until| RetryWait { block, until, left: delay })
                };
            }
            AgentEvent::Failover { from, to, attempt, total } => {
                self.stream.end_turn();
                self.drain();
                self.reply_text.clear();
                self.refresh_call_args();
                self.remove_open_calls(true);
                self.retry_wait = None;
                self.notice(&format!(
                    "{from} unavailable. Partial response abandoned; trying failover {attempt}/{total}: {to}"
                ));
                self.failover_candidate = Some(to);
            }
            AgentEvent::FailoverEnd { model, success } => {
                self.failover_candidate = None;
                let msg = if success {
                    format!("Switched session model to {model}")
                } else {
                    format!("Failover stopped; session model remains {model}")
                };
                self.notice(&msg);
            }
            AgentEvent::Notice(s) => self.notice(&s),
            AgentEvent::Answered { approval, summary, host, answer } => {
                self.bell.on_answered();
                if self.block_window.is_some() {
                    self.finish_block();
                }
                self.push_block(Block::Answered { approval, summary, host, answer });
            }
            AgentEvent::Role { control, .. } => self.observing = !control,
            AgentEvent::Error(text) => {
                if self.block_window.is_some() {
                    self.finish_block();
                }
                self.failed = true;
                if AgentEvent::Error(text.clone()).compaction_activity() == Some(false) {
                    self.compacting = false;
                    self.drop_compaction();
                }
                self.push_block(Block::Error { text });
            }
            AgentEvent::Compacting => {
                self.compacting = true;
                if self.compaction.is_none() {
                    let block = Block::Compaction(Compaction::Running);
                    self.compaction = Some(self.next_entry(Some(Key::Compaction), State::Open, Fold::Folded, block));
                }
            }
            AgentEvent::Compacted { before, after } => {
                self.compacting = false;
                let block = Block::Compaction(Compaction::Done { before, after });
                match self.compaction.take().and_then(|id| self.index_of(id)) {
                    Some(i) => {
                        let e = &mut self.entries[i];
                        e.block = block;
                        e.state = State::Closed;
                        e.generation += 1;
                        self.changes.push(Change::Closed(e.id));
                    }
                    None => {
                        self.push_block(block);
                    }
                }
            }
            AgentEvent::Jobs(v) => {
                if v.is_empty() {
                    self.jobs_committed.clear();
                }
                self.child_usage.retain(|name, _| {
                    v.iter().any(|r| {
                        &r.name == name
                            && r.kind == JobKind::Subagent
                            && self.jobs.iter().any(|old| {
                                old.name == r.name
                                    && old.started == r.started
                                    && (old.session.is_none() || old.session == r.session)
                            })
                    })
                });
                let show_cards = self.block_window.is_none();
                for r in v.iter().filter(|r| show_cards && !r.state.is_active()) {
                    if self.jobs_committed.insert(r.name.clone()) {
                        self.notify(&mut fx, NotifyKind::JobDone);
                        // The periodic read may not have seen the end of the session.
                        let key = Some(Key::Job(r.name.clone()));
                        if r.kind == JobKind::Subagent && r.session.is_some() {
                            let usage = self.child_usage.get(&r.name).copied().unwrap_or_default();
                            let block = Block::Job(
                                JobBlock::pending_row(r, SystemTime::now()).with_usage(usage.tokens, usage.context),
                            );
                            self.next_entry(key, State::Open, Fold::Folded, block);
                            fx.push(Effect::SubagentCost(r.clone()));
                            continue;
                        }
                        let (block, fold) = match r.kind {
                            // A bash job's result is its output, run time and end, like a foreground run's.
                            JobKind::Bash => {
                                let out = self.job_out.get(&r.name).map(String::as_str);
                                (Block::Job(JobBlock::bash_result(r, out, SystemTime::now())), self.default_fold)
                            }
                            JobKind::Subagent => (Block::Job(self.job_row(r, SystemTime::now())), Fold::Folded),
                        };
                        // A bash job's card takes the place of the row that launched it.
                        let launch = (r.kind == JobKind::Bash).then(|| self.launch_row(&r.name)).flatten();
                        if let Some(i) = launch {
                            let id = self.entries[i].id;
                            let e = &mut self.entries[i];
                            e.block = block;
                            e.key = key;
                            e.fold = fold;
                            e.generation += 1;
                            self.tools.remove(&id);
                            self.pinned.remove(&id);
                            if self.awaiting_stored == Some(id) {
                                self.awaiting_stored = None;
                            }
                            self.changes.push(Change::Closed(id));
                            continue;
                        }
                        let id = self.next_entry(key, State::Closed, fold, block);
                        self.changes.push(Change::Closed(id));
                    }
                }
                self.child_usage.retain(|name, _| v.iter().any(|j| &j.name == name && j.state.is_active()));
                self.job_out.retain(|id, _| v.iter().any(|j| &j.name == id
                    && self.jobs.iter().find(|old| &old.name == id).is_none_or(|old| old.started == j.started)));
                self.jobs = v;
                if !self.job_focus.as_ref().is_some_and(|f| self.running_names().contains(f)) {
                    self.job_focus = None;
                }
                fx.push(Effect::JobsChanged);
            }
            AgentEvent::JobOutput { id, tail } => {
                self.job_out.insert(id.clone(), tail);
                fx.push(Effect::JobOutput(id));
            }
            AgentEvent::JobsDelivered(ids) => {
                self.notice(&format!("↳ job results delivered: {}", ids.join(", ")));
            }
            AgentEvent::Ask { questions, reply } => {
                self.ring_if_attention(&mut fx);
                fx.push(Effect::Ask { questions, reply });
            }
            AgentEvent::Approve { request, reply } => {
                self.ring_if_attention(&mut fx);
                fx.push(Effect::Approve { request, reply });
            }
            AgentEvent::WebSetup { reply } => {
                self.ring_if_attention(&mut fx);
                fx.push(Effect::WebSetup { reply });
            }
            AgentEvent::Review { request, reply } => {
                self.ring_if_attention(&mut fx);
                fx.push(Effect::Review { request, reply });
            }
            AgentEvent::PlanParked { id, path } => {
                self.push_block(Block::ParkedPlan { id, path });
            }
            AgentEvent::PlanList(list) => fx.push(Effect::PlanList(list)),
            AgentEvent::RewindPoints(list) => fx.push(Effect::RewindPoints(list)),
            AgentEvent::Status(s) => {
                if self.seen_status && self.status.session_path != s.session_path {
                    self.failed = false;
                }
                self.seen_status = true;
                self.seen_permissions = true;
                self.status = s;
            }
            AgentEvent::ThinkingLevel(t) => self.status.thinking = t.as_str().into(),
            AgentEvent::PermissionMode(m) => {
                self.seen_permissions = true;
                self.status.permissions = m;
            }
            AgentEvent::Todo(v) => {
                self.todo = serde_json::from_value(v).unwrap_or_default();
                self.sync_todo();
            }
            AgentEvent::TurnEnd { aborted } => {
                self.awaiting_stored = None;
                note_mentioned(&mut self.recent_files, &self.reply_text);
                self.reply_text.clear();
                self.pty = None;
                self.finish_thinking();
                self.stream.end_turn();
                self.drain();
                self.remove_open_calls(false);
                self.compacting = false;
                self.drop_compaction();
                self.retry_wait = None;
                self.failover_candidate = None;
                self.running = false;
                self.turn_started = None;
                if let Some(timing) = &mut self.wire_timing {
                    timing.turn_started_ms = None;
                }
                let jobs_running = self.jobs.iter().any(|j| j.state.is_active());
                if let Some(kind) = self.bell.on_turn_end(aborted, jobs_running) {
                    self.notify(&mut fx, bell::finished_as(kind, &self.notify_cfg));
                }
                let withdrew = std::mem::take(&mut self.withdrew);
                if aborted {
                    self.failed = true;
                    if !withdrew {
                        self.notice(ABORT_NOTICE);
                    }
                }
                fx.push(Effect::TurnEnded { aborted });
            }
            AgentEvent::ToolStored { id, entry } => self.tool_stored(&id, entry),
            AgentEvent::Queue(q) => self.queued = q,
            AgentEvent::QueuedDropped(queued) => fx.push(Effect::Restore { queued }),
            AgentEvent::QueuePopped(p) => fx.push(Effect::Popped(p)),
            AgentEvent::TurnFailed => {
                self.failed = true;
                self.bell.on_turn_failed();
            }
            AgentEvent::Timing(timing) => {
                if let Timing::Tool { id, .. } = &timing
                    && (self.unmatched.contains_key(id) || (!self.open_calls.contains_key(id) && !self.last_results.contains_key(id)))
                {
                    self.remember_tool_event(id, AgentEvent::Timing(timing.clone()));
                }
                self.record_wire_timing(timing);
            }
            AgentEvent::ToolSkipped { id } if self.block_window.is_some() => {
                if let Some(&block) = self.open_calls.get(&id) {
                    self.skipped.insert(block);
                } else {
                    self.remember_tool_event(&id, AgentEvent::ToolSkipped { id: id.clone() });
                }
            }
            AgentEvent::Exit | AgentEvent::ToolSkipped { .. } | AgentEvent::To { .. }
            | AgentEvent::Rewound
            | AgentEvent::QueueTaken { .. }
            // The server turns it into a pushed row.
            | AgentEvent::Lifecycle
            // Only a headless subagent run sends these, to its parent.
            | AgentEvent::ClaimCacheHead { .. }
            | AgentEvent::CacheHeadSettled { .. } => {}
        }
        fx
    }

    fn finish_thinking(&mut self) {
        let start = if self.block_window.is_some() { self.thinking_started_ms(None) } else { None };
        let next = self.next_id;
        self.stream.finish_thinking();
        self.drain();
        if let Some(start) = start
            && next != self.next_id
        {
            self.thinking_started.insert(BlockId(next), start);
        }
    }

    /// The text before this point is complete: a message's blocks come one after another, so what a model says
    /// before a tool call is committed when the call starts, above the call's entry, not when the message ends.
    fn end_text_block(&mut self) {
        note_mentioned(&mut self.recent_files, &self.reply_text);
        self.stream.end_block();
        self.drain();
        if !self.reply_text.trim().is_empty() {
            self.reply_blocks.push_back(self.reply_start..self.next_id);
            while self.reply_blocks.len() > self.stream.replies.len() {
                self.reply_blocks.pop_front();
            }
        }
        self.reply_text.clear();
    }

    /// Index in `replies` for a prose block, unless it is still live or outside the retained history.
    pub fn reply_index(&self, block: BlockId) -> Option<usize> {
        self.reply_blocks.iter().position(|ids| ids.contains(&block.0))
    }

    /// Builds a live job row from its status and the latest session usage read by the client.
    pub fn job_row(&self, job: &SubagentStatus, now: SystemTime) -> JobBlock {
        let usage = self.child_usage.get(&job.name).copied().unwrap_or_default();
        // The message tail can be fresher, but only the tree includes unsettled CLI usage.
        let tree = job.session.as_ref().and_then(|path| self.child_costs.get(path)).copied();
        let cost = match (usage.cost, tree) {
            (Some(recorded), Some(live)) if job.state.is_active() => Some(recorded.max(live)),
            _ => usage.cost.or(tree),
        };
        JobBlock::row(job, now, cost).with_usage(usage.tokens, usage.context)
    }
    pub fn running_names(&self) -> Vec<String> {
        self.jobs.iter().filter(|j| j.state.is_active()).map(|j| j.name.clone()).collect()
    }

    /// Moves the inline marker over the running jobs by `by` places; past either end it is off.
    pub fn focus_job(&mut self, by: i8) {
        let names = self.running_names();
        let slot = self.job_focus.as_ref().and_then(|f| names.iter().position(|n| n == f)).map_or(0, |i| i + 1);
        let next = (slot as isize + by as isize).rem_euclid(names.len() as isize + 1) as usize;
        self.job_focus = next.checked_sub(1).map(|i| names[i].clone());
    }

    /// What `Alt+K` cancels: the marked job, or the only running job. Otherwise the reason there is none.
    pub fn cancel_target(&self) -> Result<String, &'static str> {
        let names = self.running_names();
        match (&self.job_focus, names.as_slice()) {
            (_, []) => Err("no jobs are running"),
            (Some(f), _) => Ok(f.clone()),
            (None, [only]) => Ok(only.clone()),
            (None, _) => Err("several jobs are running: Alt+↓ marks one, then Alt+K cancels it"),
        }
    }

    fn ring_if_attention(&mut self, fx: &mut Vec<Effect>) {
        if self.bell.on_attention() {
            self.notify(fx, NotifyKind::Request);
        }
    }

    fn notify(&self, fx: &mut Vec<Effect>, kind: NotifyKind) {
        if let Some(kind) = bell::gate(kind, &self.notify_cfg, self.catching_up) {
            fx.push(Effect::Notify(kind));
        }
    }

    fn open_call_entry(&mut self, id: String, name: String, args: Value, state: CallState, builtin: bool) {
        let kind = ToolKind::from_call(&name, builtin, &args);
        let call = Call {
            id: id.clone(),
            name,
            args,
            builtin,
            kind,
            state,
            started: Instant::now(),
            live: LiveOutput::default(),
        };
        let block_id = self.next_entry(Some(Key::Call(id.clone())), State::Open, Fold::Folded, Block::Call(call));
        self.open_calls.insert(id, block_id);
    }

    /// The call ended: its entry (or a new one) becomes the result and closes.
    fn finish_tool_result(
        &mut self,
        open: Option<usize>,
        call: &str,
        name: &str,
        args: &Value,
        output: &ToolOutput,
        fallback: Option<String>,
    ) {
        let builtin = match open.map(|i| &self.entries[i].block) {
            Some(Block::Call(c)) => c.builtin,
            _ => true,
        };
        if let Some(mu_base::tool::ToolMeta::File(f)) = &output.meta {
            note_recent(&mut self.recent_files, &f.path);
        }
        let kind = ToolKind::from_call(name, builtin, args).from_result(args, output);
        let images = output.images.iter().map(|i| ImageRef::of(&self.blobs, i)).collect();
        let block = Block::Result { blocks: kind.blocks(name, args, output), kind, images };
        let fold = self.default_fold;
        let id = match open {
            Some(i) => {
                let e = &mut self.entries[i];
                e.block = block;
                e.state = State::Closed;
                e.fold = fold;
                e.generation += 1;
                self.changes.push(Change::Closed(e.id));
                e.id
            }
            None => {
                let id = self.push_folded(block, fold);
                if self.block_window.is_some()
                    && let Some(entry) = self.entries.last_mut()
                {
                    entry.key = Some(Key::Call(call.to_owned()));
                }
                id
            }
        };
        self.skipped.remove(&id);
        if self.wire_timing.is_some() && self.retention == Retention::Open {
            self.last_results.insert(call.to_string(), id);
        }
        self.note_result(deferred::ResultNote { id, call, name, args, builtin, output, fallback });
    }
}

fn unix_started_ms(start: Instant) -> Option<i64> {
    SystemTime::now()
        .checked_sub(start.elapsed())?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_millis()
        .try_into()
        .ok()
}

/// Newest entries win once the list holds `BASH_CMDS_MAX`.
fn push_capped<T>(v: &mut Vec<T>, item: T) {
    if v.len() == BASH_CMDS_MAX {
        v.remove(0);
    }
    v.push(item);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::LayoutCx;
    use crate::style::line_text;
    use crate::text::highlight::Syntax;
    use mu_base::events::SubagentState;
    use mu_base::events::{JobKind, StatusSnapshot};
    use mu_base::tool::ToolMeta;
    use std::sync::LazyLock;
    use std::time::{Duration, SystemTime};

    fn view() -> AgentView {
        AgentView::new(true, false)
    }

    /// The `n`th id a view hands out.
    fn id(n: u64) -> BlockId {
        BlockId(FIRST_ID + n)
    }

    /// What is closed so far, laid out at 80 columns.
    fn pending(v: &AgentView) -> String {
        static SYNTAX: LazyLock<Syntax> = LazyLock::new(Syntax::new);
        let cx = LayoutCx::new(80, &SYNTAX);
        let closed = v.entries().iter().filter(|e| e.state == State::Closed);
        closed.flat_map(|e| e.layout(&cx)).map(|l| line_text(&l)).collect::<Vec<_>>().join("\n")
    }

    fn start(id: &str, name: &str, args: Value) -> AgentEvent {
        AgentEvent::ToolStart { id: id.into(), name: name.into(), args, builtin: true }
    }

    fn call_start(id: &str, name: &str) -> AgentEvent {
        AgentEvent::ToolCallStart { id: id.into(), name: name.into(), builtin: true }
    }

    /// How many entries are closed.
    fn closed(v: &AgentView) -> usize {
        v.entries().iter().filter(|e| e.state == State::Closed).count()
    }

    fn job(name: &str, state: SubagentState, kind: JobKind) -> SubagentStatus {
        SubagentStatus {
            name: name.into(),
            agent: "task".into(),
            tools: 0,
            last: String::new(),
            state,
            kind,
            cwd: PathBuf::from("/"),
            task: "do it".into(),
            started: SystemTime::now(),
            ended: None,
            delivered: false,
            note: None,
            session: None,
            model: None,
            ports: Vec::new(),
            call: None,
            result_line: None,
        }
    }

    fn output(text: &str) -> ToolOutput {
        ToolOutput::ok(text)
    }

    #[test]
    fn a_closed_block_is_retained_and_ids_restart_on_replay() {
        let mut v = view();
        v.on_event(AgentEvent::Notice("one".into()));
        v.on_event(AgentEvent::Notice("two".into()));
        let ids: Vec<u64> = v.entries().iter().map(|e| e.id.0 - FIRST_ID).collect();
        assert_eq!(ids, [0, 1]);
        assert!(v.entries().iter().all(|e| e.state == State::Closed && e.origin == Origin::Agent));
        v.take_changes();
        assert_eq!(v.entries().len(), 2, "taking the changes does not drop the entries");
        v.on_event(AgentEvent::Replay(true));
        assert!(v.entries().is_empty());
        v.on_event(AgentEvent::Notice("again".into()));
        assert_eq!(v.entries()[0].id, id(0));
    }

    #[test]
    fn a_block_folds_on_its_own_and_the_default_refolds_every_block() {
        let mut v = view();
        v.on_event(start("t1", "bash", json!({"command": "ls"})));
        v.on_event(AgentEvent::ToolEnd { id: "t1".into(), name: "bash".into(), output: output("ok") });
        v.on_event(start("t2", "bash", json!({"command": "ls"})));
        v.on_event(AgentEvent::ToolEnd { id: "t2".into(), name: "bash".into(), output: output("ok") });
        v.take_changes();
        let (a, b) = (v.entries()[0].id, v.entries()[1].id);
        assert_eq!(v.entries()[0].fold, Fold::Folded);
        let before = v.entries()[0].generation;
        v.set_fold(a, Fold::Expanded);
        assert_eq!(v.take_changes(), [Change::Changed(a)]);
        assert_eq!((v.entries()[0].fold, v.entries()[1].fold), (Fold::Expanded, Fold::Folded));
        assert_eq!(v.entries()[0].generation, before + 1);
        v.set_fold(a, Fold::Expanded);
        assert!(v.take_changes().is_empty(), "no change, no event");
        v.set_default_fold(Fold::Expanded);
        assert_eq!(v.take_changes(), [Change::Changed(b)]);
        v.on_event(start("t3", "bash", json!({"command": "ls"})));
        v.on_event(AgentEvent::ToolEnd { id: "t3".into(), name: "bash".into(), output: output("ok") });
        assert_eq!(v.entries()[2].fold, Fold::Expanded, "a block opened later takes the default");
    }

    #[test]
    fn hidden_thinking_is_a_marker_until_it_is_expanded() {
        let mut v = AgentView::new(false, false);
        v.on_event(AgentEvent::Thinking("pondering\n".into()));
        v.on_event(AgentEvent::TurnEnd { aborted: false });
        let id = v.entries()[0].id;
        let rows = |v: &AgentView| {
            static SYNTAX: LazyLock<Syntax> = LazyLock::new(Syntax::new);
            let e = &v.entries()[0];
            let cx = LayoutCx::new(80, &SYNTAX).expanded(e.fold.expanded());
            e.block.layout(&cx).iter().map(|l| line_text(l)).collect::<Vec<_>>().join("\n")
        };
        assert!(!rows(&v).contains("pondering") && rows(&v).contains("Thought for"));
        v.set_thinking_default(true);
        assert_eq!(v.take_changes().last(), Some(&Change::Changed(id)));
        assert!(rows(&v).contains("pondering"));
    }

    #[test]
    fn changes_come_in_commit_order() {
        let mut v = view();
        v.on_event(AgentEvent::user_prompt("go"));
        v.on_event(start("t1", "bash", json!({"command": "ls"})));
        v.on_event(AgentEvent::ToolEnd { id: "t1".into(), name: "bash".into(), output: output("ok") });
        v.on_event(AgentEvent::Text("done".into()));
        v.on_event(AgentEvent::BlockEnd);
        let (a, b, c) = (id(0), id(1), id(2));
        assert_eq!(
            v.take_changes(),
            [
                Change::Opened(a),
                Change::Closed(a),
                Change::Opened(b),
                Change::Closed(b),
                Change::Opened(c),
                Change::Closed(c)
            ]
        );
        assert!(matches!(v.entries()[0].block, Block::UserPrompt { .. }));
        assert!(matches!(&v.entries()[1].block, Block::Result { .. }));
        assert!(matches!(v.entries()[2].block, Block::Prose { .. }));
    }

    /// A message that says something and then calls a tool streams the call's start before the message ends: the
    /// text is above the call's entry, as it was said.
    #[test]
    fn what_a_message_says_before_its_tool_call_is_above_the_call() {
        let mut v = view();
        v.on_event(AgentEvent::user_prompt("go"));
        v.on_event(AgentEvent::Text("I will look.".into()));
        v.on_event(AgentEvent::ToolCallStart { id: "t1".into(), name: "bash".into(), builtin: true });
        v.on_event(AgentEvent::ToolCallDelta { id: "t1".into(), json: "{\"command\":\"ls\"}".into() });
        v.on_event(AgentEvent::BlockEnd);
        v.on_event(start("t1", "bash", json!({"command": "ls"})));
        v.on_event(AgentEvent::ToolEnd { id: "t1".into(), name: "bash".into(), output: output("ok") });
        let kinds: Vec<&str> = v
            .entries()
            .iter()
            .map(|e| match &e.block {
                Block::UserPrompt { .. } => "prompt",
                Block::Prose { .. } => "prose",
                Block::Result { .. } => "result",
                _ => "other",
            })
            .collect();
        assert_eq!(kinds, ["prompt", "prose", "result"]);
        assert_eq!(v.replies(), ["I will look."], "and /copy has it once");
    }

    #[test]
    fn a_result_carries_what_the_call_was_as_facts() {
        use mu_base::tool::BashMeta;
        let mut v = view();
        v.on_event(start("t1", "bash", json!({"command": "make", "timeout": 30})));
        let (_, c) = v.open_calls()[0];
        assert!(matches!(&c.kind, ToolKind::Bash { command, timeout: Some(t), .. } if command == "make" && *t == 30.0));
        let mut out = output("done\nWall time: 2 seconds");
        out.meta = Some(ToolMeta::Bash(BashMeta {
            output_end: 5,
            exit_code: Some(2),
            wall_secs: Some(2.0),
            ..Default::default()
        }));
        v.on_event(AgentEvent::ToolEnd { id: "t1".into(), name: "bash".into(), output: out });
        let Block::Result { kind, .. } = &v.entries()[0].block else { panic!("a result") };
        assert!(matches!(kind, ToolKind::Bash { output, exit: Some(2), failed: true, .. } if output == &["done"]));
        // A tool the agent does not run itself is `Other`, whatever its name.
        v.on_event(AgentEvent::ToolStart {
            id: "t2".into(),
            name: "read".into(),
            args: json!({"path": "x"}),
            builtin: false,
        });
        let (_, c) = v.open_calls()[0];
        assert!(matches!(&c.kind, ToolKind::Other { name, .. } if name == "read"));
    }

    #[test]
    fn an_image_is_one_line_per_image() {
        let png = |bytes| mu_base::message::Image {
            mime_type: "image/png".into(),
            bytes,
            blob: "ab".repeat(32),
            ..Default::default()
        };
        let mut v = view();
        v.on_event(AgentEvent::UserPrompt { text: "look".into(), images: vec![png(1_234), png(16)], command: None });
        let shown = pending(&v);
        assert!(shown.contains("image 1 (image/png, 1.2 KB)"), "{shown}");
        assert!(shown.contains("image 2 (image/png, 16 B)"), "{shown}");
        assert_eq!(shown.matches("image ").count(), 2, "{shown}");
    }

    #[test]
    fn the_bytes_of_an_older_image_are_asked_for_once_and_filled_in_when_they_come() {
        mu_testutil::home();
        let blobs = Home::from_env();
        let real = mu_base::image::from_bytes_in(&blobs, b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec()).unwrap();
        let thin = mu_base::image::metadata_in(&blobs, &real);
        assert!(thin.data.is_empty() && !thin.blob.is_empty());
        let mut v = view();
        v.on_event(AgentEvent::UserPrompt { text: "old".into(), images: vec![thin], command: None });
        let id = v.entries()[0].id;
        let Some(Effect::ImageBytes { block, index, blob }) = v.want_image(id, 0) else { panic!("asks") };
        assert_eq!((block, index), (id, 0));
        assert!(v.want_image(id, 0).is_none(), "once");
        assert!(v.want_image(id, 1).is_none(), "no such image");
        v.take_changes();
        let b64 = mu_base::image::blob_bytes_in(&blobs, &blob).unwrap();
        let mime = "image/png".to_string();
        v.local_image(id, 0, Some(mu_base::message::Image { data: b64, mime_type: mime, ..Default::default() }));
        assert_eq!(v.take_changes(), [Change::Image(id)]);
        let Block::UserPrompt { images, .. } = &v.entries()[0].block else { panic!() };
        assert!(images[0].held(), "{images:?}");
        // A held image is not asked for again, and one with nothing to ask for is not either.
        assert!(v.want_image(id, 0).is_none());
    }

    #[test]
    fn a_stored_call_replays_with_whether_it_was_a_built_in() {
        use mu_base::message::{Message, history_events};
        use serde::Deserialize;

        let call = |id: &str| {
            Message::deserialize(json!({"role":"assistant","content":[{"type":"toolCall",
                "id":id,"name":"read","arguments":{"path":"a"}}],"api":"a","provider":"p","model":"m",
                "usage":{"input":1,"output":1,"cacheRead":0,"cacheWrite":0,"totalTokens":2,"cost":{"total":0.0}},
                "stopReason":"toolUse","timestamp":2}))
            .unwrap()
        };
        let result = |id: &str, details: Value| {
            Message::deserialize(json!({"role":"toolResult","toolCallId":id,"toolName":"read",
                "content":[{"type":"text","text":"a\nx"}],"isError":false,"timestamp":3,"details":details}))
            .unwrap()
        };
        let events = history_events(&[
            call("own"),
            result("own", json!({"muBuiltin": true})),
            call("plugin"),
            result("plugin", json!({"muBuiltin": false})),
            call("old"),
            result("old", json!({})),
        ]);
        let builtins: Vec<(String, bool)> = events
            .into_iter()
            .filter_map(|e| match e {
                AgentEvent::ToolStart { id, builtin, .. } => Some((id, builtin)),
                _ => None,
            })
            .collect();
        assert_eq!(
            builtins,
            [("own".to_string(), true), ("plugin".to_string(), false), ("old".to_string(), true)],
            "a session written before the flag classifies by name"
        );
    }

    #[test]
    fn a_pty_opens_at_the_size_the_ui_set() {
        let mut v = view();
        v.set_size(100, 40);
        let (reply, mut got) = oneshot::channel();
        let (input, _rx) = tokio::sync::mpsc::unbounded_channel();
        v.on_event(AgentEvent::PtyOpen { id: "p".into(), input, reply });
        assert_eq!(got.try_recv().unwrap(), Terminal::size_for(100, 40));
        assert_ne!(Terminal::size_for(100, 40), Terminal::size_for(80, 24));
        assert!(v.pty.is_some());
    }

    #[test]
    fn mentioned_paths_survive_streaming_and_replay() {
        let mut v = view();
        v.on_event(AgentEvent::Replay(true));
        v.on_event(AgentEvent::Text("See `/usr/share/cmake-4.2/".into()));
        v.on_event(AgentEvent::Text("Templates/Windows/SplashScreen.png`.".into()));
        v.on_event(AgentEvent::BlockEnd);
        v.on_event(AgentEvent::Replay(false));
        assert_eq!(v.recent_files, ["/usr/share/cmake-4.2/Templates/Windows/SplashScreen.png"]);
        v.on_event(AgentEvent::Text("Again: src/main.rs:12".into()));
        v.on_event(AgentEvent::TurnEnd { aborted: false });
        assert_eq!(v.recent_files.front().unwrap(), "src/main.rs");
    }

    #[test]
    fn thinking_is_active_until_the_turn_ends() {
        let mut v = view();
        v.on_event(AgentEvent::Thinking("pondering".into()));
        assert!(v.stream.thinking_active());
        v.on_event(AgentEvent::TurnEnd { aborted: false });
        assert!(!v.stream.thinking_active());
    }

    #[test]
    fn text_commits_at_complete_blocks_and_ends_cleanly() {
        let mut v = view();
        v.on_event(AgentEvent::Text("first\n\nsecond".into()));
        assert!(closed(&v) > 0, "the first paragraph is complete and committed");
        assert!(v.stream.live_open(), "the open one is live");
        v.on_event(AgentEvent::BlockEnd);
        assert_eq!(v.replies(), ["first\n\nsecond"]);
        assert!(!v.stream.live_open());
    }

    #[test]
    fn a_retry_drops_the_failed_attempts_text_from_copy_and_the_live_block() {
        let mut v = view();
        let retry =
            AgentEvent::Retry { attempt: 1, max_attempts: 3, delay: Duration::from_secs(1), reason: "x".into() };
        v.on_event(AgentEvent::Text("first try".into()));
        let live = |v: &AgentView| match v.stream.live_prose() {
            Some(Block::Prose { md, .. }) => md.src,
            other => panic!("{other:?}"),
        };
        assert!(live(&v).contains("first try"));
        v.on_event(retry);
        // Same length as the dropped text: a cache keyed by length would still show the old one.
        v.on_event(AgentEvent::Text("retry now".into()));
        assert!(live(&v).contains("retry now") && !live(&v).contains("first try"), "{}", live(&v));
        v.on_event(AgentEvent::BlockEnd);
        assert_eq!(v.replies(), ["retry now"]);
    }

    #[test]
    fn restart_removes_committed_prose_and_thinking_of_only_the_abandoned_request() {
        let mut v = view();
        v.on_event(AgentEvent::Text("earlier reply".into()));
        v.on_event(AgentEvent::BlockEnd);
        v.on_event(AgentEvent::Request(RequestUpdate::Sent { model: "test".into() }));
        v.on_event(AgentEvent::Thinking("abandoned thinking".into()));
        v.on_event(AgentEvent::Text("abandoned paragraph\n\nremaining text".into()));
        v.on_event(AgentEvent::ToolCallStart { id: "call".into(), name: "read".into(), builtin: true });
        v.on_event(AgentEvent::Notice("keep this notice".into()));
        assert_eq!(v.replies().len(), 2);
        let entries = v.entries().len();
        v.on_event(AgentEvent::Request(RequestUpdate::Restarted));
        assert!(v.entries().len() < entries, "the committed attempt no longer occupies the transcript");
        assert!(v.entries().iter().all(|e| !matches!(e.block, Block::Thinking { .. } | Block::Call(_))));
        assert!(
            v.entries().iter().any(|e| matches!(&e.block, Block::Notice { text, .. } if text == "keep this notice"))
        );
        v.on_event(AgentEvent::Text("replacement".into()));
        v.on_event(AgentEvent::BlockEnd);
        assert_eq!(v.replies(), ["earlier reply", "replacement"]);
    }

    #[test]
    fn smooth_reveal_paces_text_and_an_event_flushes_everything() {
        let mut v = AgentView::new(true, true);
        v.on_event(AgentEvent::Text("x".repeat(40)));
        assert!(v.revealing());
        v.tick(Instant::now());
        assert!(v.revealing(), "a step shows only part of the backlog");
        v.on_event(AgentEvent::BlockEnd);
        assert!(!v.revealing());
    }

    #[test]
    fn a_tool_runs_from_start_through_output_to_end() {
        let mut v = view();
        v.on_event(start("t1", "bash", json!({"command": "ls -l"})));
        assert_eq!(v.bash_cmds, ["ls -l"]);
        assert_eq!(v.open_calls().len(), 1);
        v.on_event(AgentEvent::ToolOutput { id: "t1".into(), chunk: "one\ntwo\npart".into() });
        let (_, t) = v.open_calls()[0];
        assert_eq!(t.live.lines.iter().map(String::as_str).collect::<Vec<_>>(), ["one", "two"]);
        assert_eq!(t.live.partial, "part");
        assert_eq!(t.live.tail(2), ["two", "part"]);
        v.on_event(AgentEvent::ToolEnd { id: "t1".into(), name: "bash".into(), output: output("ok") });
        assert!(v.open_calls().is_empty());
        assert!(!pending(&v).is_empty());
        assert_eq!(v.entries().len(), 1, "the call's entry became its result");
        assert_eq!(v.entries()[0].state, State::Closed);
    }

    #[test]
    fn live_output_is_kept_whole_up_to_the_cap() {
        let mut v = view();
        v.on_event(start("t1", "bash", json!({"command": "yes"})));
        let chunk: String = (0..crate::block::LIVE_CAP + 50).map(|i| format!("l{i}\n")).collect();
        v.on_event(AgentEvent::ToolOutput { id: "t1".into(), chunk });
        let (_, t) = v.open_calls()[0];
        assert_eq!(t.live.lines.len(), crate::block::LIVE_CAP);
        assert_eq!(t.live.lines.front().map(String::as_str), Some("l50"), "the oldest lines went");
    }

    #[test]
    fn a_foreground_call_prints_its_own_result_even_while_jobs_run() {
        use mu_base::tool::BashMeta;

        let mut v = view();
        v.on_event(AgentEvent::JobOutput { id: "bg_1".into(), tail: "job output".into() });
        v.on_event(AgentEvent::Jobs(vec![job("bg_1", SubagentState::Done, JobKind::Bash)]));
        assert!(pending(&v).contains("job output"));
        v.on_event(start("t1", "bash", json!({"command": "ls"})));
        let mut out = output("own output");
        out.meta = Some(ToolMeta::Bash(BashMeta { output_end: "own output".len(), ..Default::default() }));
        v.on_event(AgentEvent::ToolEnd { id: "t1".into(), name: "bash".into(), output: out });
        assert!(v.open_calls().is_empty());
        assert!(pending(&v).contains("own output"), "a foreground result is never left to a job card");
    }

    #[test]
    fn a_resumed_completed_foreground_result_keeps_its_full_body_and_footer() {
        use mu_base::message::{Message, history_events};
        use serde::Deserialize;

        let mut out = ToolOutput::ok("the output\nexit 3");
        out.meta = Some(ToolMeta::Bash(mu_base::tool::BashMeta {
            output_end: "the output\n".len(),
            exit_code: Some(3),
            artifact: Some(2),
            ..Default::default()
        }));
        let stored = out.stored_details();
        let back = ToolOutput::from_stored(out.text.clone(), out.is_error, stored.clone(), vec![]);
        assert_eq!(back.meta, out.meta, "the metadata survives storage");

        let call = Message::deserialize(json!({"role":"assistant","content":[{"type":"toolCall",
            "id":"t1","name":"bash","arguments":{"command":"make"}}],"api":"a","provider":"p","model":"m",
            "usage":{"input":1,"output":1,"cacheRead":0,"cacheWrite":0,"totalTokens":2,"cost":{"total":0.0}},
            "stopReason":"toolUse","timestamp":2}))
        .unwrap();
        let result = Message::deserialize(json!({"role":"toolResult","toolCallId":"t1","toolName":"bash",
            "content":[{"type":"text","text":back.text}],"isError":false,"timestamp":3,
            "details":stored}))
        .unwrap();
        let mut v = view();
        for e in history_events(&[call, result]) {
            v.on_event(e);
        }
        let shown = pending(&v);
        assert!(shown.contains("the output"), "{shown}");
        assert!(shown.contains("artifact://2") && shown.contains("Exit: 3"), "{shown}");
    }

    #[test]
    fn a_streaming_write_keeps_only_a_bounded_utf8_prefix() {
        let mut v = view().with_retention(Retention::Window { cap: 64 << 10 }).with_block_window(50, 64 << 10);
        v.on_event(call_start("a", "write"));
        let delta = |json: String| AgentEvent::ToolCallDelta { id: "a".into(), json };
        let prefix = r#"{"path":"note.md","content":""#;
        v.on_event(delta(prefix.into()));
        v.on_event(delta("🚀".repeat(STREAMING_ARGS_MAX)));
        v.refresh_call_args();
        let (entry, call) = v.open_calls()[0];
        let expected = "🚀".repeat((STREAMING_ARGS_MAX - prefix.len()) / 4);
        assert_eq!(call.args["path"], "note.md");
        assert_eq!(call.args["content"], expected);
        assert!(v.held_bytes() <= 3 * STREAMING_ARGS_MAX);
        let generation = entry.generation;
        v.on_event(delta(r#"more"}"#.into()));
        v.refresh_call_args();
        assert_eq!(v.open_calls()[0].0.generation, generation, "no new preview once the prefix is full");
    }

    #[test]
    fn a_row_window_counts_running_arguments_and_output() {
        let cap = 24 << 10;
        let mut v = view().with_retention(Retention::Window { cap }).with_block_window(50, cap);
        let content = "x".repeat(1 << 20);
        for id in ["a", "b", "c"] {
            v.on_event(start(id, "write", json!({"path":"note.md", "content": content})));
            v.on_event(AgentEvent::ToolOutput { id: id.into(), chunk: "x".repeat(8 << 10) });
        }
        v.take_changes();
        let calls = v.open_calls();
        assert_eq!(calls.len(), 1);
        let (_, call) = calls[0];
        assert_eq!(call.id, "c");
        assert_eq!(call.args["path"], "note.md");
        assert_eq!(call.args["content"].as_str().unwrap(), &content[..STREAMING_ARGS_MAX]);
        assert!(v.held_bytes() >= STREAMING_ARGS_MAX + (8 << 10) && v.held_bytes() <= cap);
    }

    #[test]
    fn tool_images_count_against_the_row_window() {
        let mut v = view().with_block_window(50, 4096);
        let data = "YWFh".repeat(128);
        let mime = "image/png";
        let result = |id: &str, output| AgentEvent::ToolEnd { id: id.into(), name: "read".into(), output };
        v.on_event(result("c0", ToolOutput::ok("")));
        let without_image = v.held_bytes();
        let image_output = || {
            let mut output = ToolOutput::ok("");
            output.images.push(mu_base::message::Image {
                data: data.clone(),
                mime_type: mime.into(),
                ..Default::default()
            });
            output
        };
        v.on_event(result("c1", image_output()));
        let with_image = v.held_bytes() - without_image;
        let Block::Result { images, .. } = &v.entries()[1].block else { panic!("expected a result") };
        let expected_img_bytes = images[0].data.len() + images[0].blob.len() + images[0].mime.len();
        assert!(expected_img_bytes > mime.len());
        assert!(with_image >= without_image + expected_img_bytes);
        v.set_retention(Retention::Window { cap: with_image + without_image });
        v.on_event(result("c2", image_output()));
        v.take_changes();
        assert_eq!(v.entries().len(), 1);
        let entry = &v.entries()[0];
        let Block::Result { images, .. } = &entry.block else { panic!("expected a result") };
        if mu_base::wire::loopback_on() {
            assert!(!images[0].blob.is_empty());
        } else {
            assert_eq!(images[0].data, data);
        }
        assert_eq!(v.tool_details(entry.id).unwrap().call, "c2");
        assert_eq!(v.held_bytes(), with_image);
    }

    #[test]
    fn a_streaming_call_is_dropped_when_its_tool_starts() {
        let mut v = view();
        v.on_event(call_start("c1", "write"));
        v.on_event(AgentEvent::ToolCallDelta { id: "c1".into(), json: "{\"path\"".into() });
        v.refresh_call_args();
        let (_, c) = v.open_calls()[0];
        assert_eq!((c.state, c.args["path"].is_null()), (CallState::Streaming, true));
        v.on_event(start("c1", "write", json!({})));
        let calls = v.open_calls();
        assert_eq!(calls.len(), 1, "one entry for the call, not a second one");
        assert_eq!(calls[0].1.state, CallState::Running);
    }

    #[test]
    fn a_retry_drops_the_calls_still_streaming() {
        let mut v = view();
        v.on_event(call_start("c1", "write"));
        v.take_changes();
        v.on_event(AgentEvent::Retry {
            attempt: 1,
            max_attempts: 3,
            delay: Duration::from_secs(1),
            reason: "x".into(),
        });
        assert!(v.open_calls().is_empty());
        assert!(v.take_changes().contains(&Change::Removed(id(0))));
        v.on_event(start("c2", "bash", json!({})));
        v.on_event(AgentEvent::TurnEnd { aborted: true });
        assert!(v.open_calls().is_empty(), "a call the turn left behind goes with it");
    }

    #[test]
    fn todo_updates_replace_the_list() {
        use mu_base::todo::{Status, Task};
        let phase = Phase {
            name: "Build".into(),
            tasks: vec![Task { content: "compile".into(), status: Status::InProgress, blocker: None }],
        };
        let mut v = view();
        v.on_event(AgentEvent::Todo(serde_json::to_value(vec![phase]).unwrap()));
        assert_eq!(v.todo.len(), 1);
        assert_eq!(v.todo[0].tasks.len(), 1);
        v.on_event(AgentEvent::Todo(json!([])));
        assert!(v.todo.is_empty());
        assert!(matches!(&v.entries()[0].block, Block::Todo { phases } if phases.is_empty()));
    }

    #[test]
    fn the_todo_list_is_one_entry_updated_in_place() {
        use mu_base::todo::{Status, Task};
        let mut v = view();
        v.on_event(AgentEvent::Todo(json!([])));
        assert!(v.entries().is_empty(), "an empty list opens nothing");
        let list = |status| {
            let task = Task { content: "t".into(), status, blocker: None };
            let phase = Phase { name: "p".into(), tasks: vec![task] };
            serde_json::to_value(vec![phase]).unwrap()
        };
        v.on_event(AgentEvent::Todo(list(Status::Pending)));
        v.take_changes();
        v.on_event(AgentEvent::Todo(list(Status::Pending)));
        assert!(v.take_changes().is_empty(), "the same list changes nothing");
        v.on_event(AgentEvent::Todo(list(Status::Completed)));
        assert_eq!(v.entries().len(), 1);
        assert_eq!(v.entries()[0].state, State::Open);
        assert_eq!(v.entries()[0].key, Some(Key::Todo));
        assert_eq!(v.take_changes(), [Change::Changed(id(0))]);
        assert_eq!(pending(&v), "", "the terminal prints the card and the HUD instead");
        v.on_event(AgentEvent::Replay(true));
        assert!(v.entries().is_empty());
    }

    #[test]
    fn a_turn_tracks_running_and_reports_its_end() {
        let mut v = view();
        v.on_event(AgentEvent::TurnStart);
        assert!(v.running && v.turn_started.is_some());
        let fx = v.on_event(AgentEvent::TurnEnd { aborted: false });
        assert!(!v.running && v.turn_started.is_none());
        assert!(matches!(fx.as_slice(), [Effect::Notify(NotifyKind::TurnEnd), Effect::TurnEnded { aborted: false }]));
        assert!(!pending(&v).contains("[aborted]"));
    }

    #[test]
    fn an_aborted_turn_says_so() {
        let mut v = view();
        v.on_event(AgentEvent::TurnStart);
        let fx = v.on_event(AgentEvent::TurnEnd { aborted: true });
        assert!(pending(&v).contains("[aborted]"));
        assert!(matches!(fx.as_slice(), [Effect::TurnEnded { aborted: true }]));
    }

    #[test]
    fn errors_and_retries_are_printed() {
        let mut v = view();
        v.on_event(call_start("c", "x"));
        v.on_event(AgentEvent::Error("boom".into()));
        assert!(pending(&v).contains("boom"));
        v.on_event(AgentEvent::Retry {
            attempt: 2,
            max_attempts: 7,
            delay: Duration::from_secs(4),
            reason: "timeout".into(),
        });
        assert!(pending(&v).contains("retrying in 4s (timeout) [attempt 2/7]"));
        assert!(v.open_calls().is_empty());
    }

    #[test]
    fn retry_countdown_tracks_short_and_replacement_waits() {
        let mut v = view();
        let now = Instant::now();
        let retry = |attempt, delay| AgentEvent::Retry { attempt, max_attempts: 3, delay, reason: "429".into() };
        let seconds = Duration::from_secs;
        v.on_event_at(retry(1, seconds(4)), now);
        assert_eq!(v.retry_countdown(), Some((id(0), seconds(4))));
        v.tick(now + Duration::from_millis(1500));
        assert_eq!(v.retry_countdown(), Some((id(0), seconds(3))));
        v.tick(now + Duration::from_millis(3999));
        assert_eq!(v.retry_countdown(), Some((id(0), seconds(1))));
        v.tick(now + seconds(4));
        assert_eq!(v.retry_countdown(), None);
        assert!(pending(&v).contains("retrying in 4s"));

        v.on_event_at(retry(2, seconds(60)), now + seconds(4));
        v.on_event_at(retry(3, Duration::from_millis(250)), now + seconds(5));
        assert_eq!(v.retry_countdown(), Some((id(2), seconds(1))));
        v.on_event_at(AgentEvent::TurnEnd { aborted: true }, now + seconds(5));
        assert_eq!(v.retry_countdown(), None);
    }

    #[test]
    fn reattach_restores_only_the_active_model_retry_countdown() {
        use mu_base::catchup::Catchup;
        use mu_base::wire::{AgentLine, WireEvent, from_line};

        let mut catchup = Catchup::new();
        catchup.event(AgentEvent::TurnMark { leaf: None });
        catchup.event(AgentEvent::TurnStart);
        for attempt in 1..=2 {
            catchup.event(AgentEvent::Retry {
                attempt,
                max_attempts: 3,
                delay: Duration::from_secs(300),
                reason: "429".into(),
            });
        }

        let mut v = view();
        let now = Instant::now();
        v.on_event_at(AgentEvent::Replay(true), now);
        for line in catchup.catch_up(Vec::new()) {
            match from_line(&line).unwrap() {
                AgentLine::Event(WireEvent::Event(event)) => {
                    v.on_event_at(event, now);
                    if v.catching_up {
                        assert_eq!(v.retry_countdown(), None);
                    }
                }
                AgentLine::Event(WireEvent::CaughtUp) => {
                    v.on_event_at(AgentEvent::Replay(false), now);
                }
                AgentLine::Event(WireEvent::Pending { .. }) => {}
                _ => panic!("unexpected catch-up line: {line}"),
            }
        }
        let (block, _) = v.retry_countdown().expect("still waiting on the second attempt");
        let entry = v.entries().last().unwrap();
        assert_eq!(entry.id, block);
        assert!(matches!(entry.block, Block::Retry { attempt: 2, .. }));
        assert!(pending(&v).contains("[attempt 1/3]"));
        v.tick(now + Duration::from_secs(300));
        assert_eq!(v.retry_countdown(), None);
    }

    #[test]
    fn compaction_is_reported_and_ends() {
        let mut v = view();
        v.on_event(AgentEvent::Compacting);
        assert!(v.compacting && v.busy());
        assert_eq!(pending(&v), "", "the running row is the UI's own");
        assert_eq!(v.entries()[0].state, State::Open);
        v.on_event(AgentEvent::Compacted { before: 100, after: 40 });
        assert!(!v.compacting);
        assert!(pending(&v).contains("compacted 100→40 tokens"));
        assert_eq!(v.entries().len(), 1, "the running entry became the result");
        assert_eq!(v.entries()[0].block, Block::Compaction(Compaction::Done { before: 100, after: 40 }));
    }

    #[test]
    fn a_compaction_error_ends_the_running_compaction_and_other_errors_do_not() {
        let mut v = view();
        v.on_event(AgentEvent::Compacting);
        v.on_event(AgentEvent::Error("bash: no such file".into()));
        assert!(v.compacting);
        v.on_event(AgentEvent::compaction_failed("provider overloaded"));
        assert!(!v.compacting);
        assert!(!v.entries().iter().any(|e| matches!(e.block, Block::Compaction(_))), "no running row is left");
        assert!(
            matches!(&v.entries().last().unwrap().block, Block::Error { text } if text.contains("provider overloaded"))
        );
    }

    /// A turn as the live stream sends it: its mark, the prompt and a reply of `size` bytes.
    fn turn(v: &mut AgentView, leaf: Option<&str>, size: usize) {
        v.on_event(AgentEvent::TurnMark { leaf: leaf.map(String::from) });
        v.on_event(AgentEvent::TurnStart);
        v.on_event(AgentEvent::UserPrompt { text: "ask".into(), images: Vec::new(), command: None });
        v.on_event(AgentEvent::Text("x".repeat(size)));
        v.on_event(AgentEvent::BlockEnd);
        v.on_event(AgentEvent::TurnEnd { aborted: false });
    }

    #[test]
    fn a_view_that_keeps_only_what_is_open_lets_a_closed_entry_go_once_it_was_reported() {
        let mut v = AgentView::new(true, false).with_retention(Retention::Open);
        v.on_event(AgentEvent::UserPrompt { text: "ask".into(), images: Vec::new(), command: None });
        let first = v.entries()[0].id;
        assert!(v.take_changes().contains(&Change::Closed(first)));
        assert!(v.entry(first).is_some(), "the batch that reports a closed entry can still read it");
        v.on_event(AgentEvent::Text("reply".into()));
        v.on_event(AgentEvent::BlockEnd);
        v.take_changes();
        assert!(v.entry(first).is_none(), "the next batch lets it go");
        assert_eq!(v.entries().len(), 1, "the reply is read once more");
        v.take_changes();
        assert!(v.entries().is_empty());
    }

    #[test]
    fn a_window_lets_go_of_the_oldest_turns_and_says_where_the_rest_is() {
        let mut v = AgentView::new(true, false).with_retention(Retention::Window { cap: 3100 });
        for (i, leaf) in [None, Some("e2"), Some("e4"), Some("e6")].into_iter().enumerate() {
            turn(&mut v, leaf, 1000);
            let changes = v.take_changes();
            if i == 3 {
                assert!(changes.iter().any(|c| matches!(c, Change::Evicted(_))), "{changes:?}");
            }
        }
        assert!(v.held_bytes() <= 3100, "{}", v.held_bytes());
        assert_eq!(v.earlier(), Some("e4"), "the turn before the oldest one held ends at its entry");
        assert!(v.entries().iter().any(|e| matches!(&e.block, Block::UserPrompt { .. })));
        // Only the newest turn is certain to stay.
        let mut v = AgentView::new(true, false).with_retention(Retention::Window { cap: 10 });
        turn(&mut v, None, 5000);
        turn(&mut v, Some("e2"), 5000);
        v.take_changes();
        assert_eq!(v.entries().len(), 2, "the newest turn stays whatever it weighs: its prompt and its reply");
        assert_eq!(v.earlier(), Some("e2"));
    }

    #[test]
    fn browsing_lets_the_window_grow_and_following_the_end_brings_it_back() {
        let mut v = AgentView::new(true, false).with_retention(Retention::Window { cap: 3000 });
        v.set_browsing(true);
        for leaf in [None, Some("e2"), Some("e4"), Some("e6")] {
            turn(&mut v, leaf, 1000);
        }
        v.take_changes();
        assert_eq!(v.entries().len(), 8, "four turns fit in four times the cap");
        v.set_browsing(false);
        v.take_changes();
        assert!(v.held_bytes() <= 3000);
    }

    #[test]
    fn appending_live_prose_and_prepending_history_keep_separate_source_directories() {
        use std::path::Path;

        let mut v = AgentView::new(false, true);
        let reference = || AgentEvent::Text("See `src/main.rs:6`.".into());
        v.set_source_cwd(Path::new("/first"));
        v.on_event(reference());
        v.on_event(AgentEvent::Cwd("/second".into()));
        v.on_event(reference());
        v.on_event(AgentEvent::BlockEnd);
        v.prepend(vec![AgentEvent::Cwd("/earlier".into()), reference(), AgentEvent::BlockEnd], None);

        let paths: Vec<_> = v.entries().iter().map(|e| v.source_cwd(Some(e.id))).collect();
        assert_eq!(paths, [Some(Path::new("/earlier")), Some(Path::new("/first")), Some(Path::new("/second"))]);
        assert_eq!(v.source_cwd(None), Some(Path::new("/second")));
    }

    #[test]
    fn reconnect_keeps_paged_blocks_and_replaces_the_unfinished_turn() {
        let mut v = AgentView::new(true, false).with_retention(Retention::Window { cap: 10_000 });
        let prompt = |text: &str| AgentEvent::UserPrompt { text: text.into(), images: Vec::new(), command: None };
        v.on_event(AgentEvent::Replay(true));
        v.on_event(AgentEvent::Earlier { upto: "page".into() });
        v.on_event(prompt("stored"));
        v.on_event(AgentEvent::Text("stored reply".into()));
        v.on_event(AgentEvent::BlockEnd);
        v.on_event(AgentEvent::HistoryCheckpoint);
        v.on_event(AgentEvent::Replay(false));
        v.prepend(vec![prompt("paged")], Some("older".into()));
        let retained: Vec<_> = v.entries().iter().map(|e| e.id).collect();

        v.on_event(AgentEvent::TurnStart);
        v.on_event(prompt("active"));
        v.on_event(AgentEvent::Text("incomplete".into()));
        let prior_turn = v.entries().last().unwrap().id;
        assert!(v.running);
        v.on_event(AgentEvent::ReplayRetained);
        assert!(v.catching_up && !v.running);
        assert_eq!(v.entries().iter().map(|e| e.id).collect::<Vec<_>>(), retained);
        assert_eq!(v.earlier(), Some("older"));
        assert_eq!(v.replies(), ["stored reply"]);

        v.on_event(AgentEvent::TurnStart);
        v.on_event(prompt("active"));
        v.on_event(AgentEvent::Text("updated".into()));
        v.on_event(AgentEvent::BlockEnd);
        v.on_event(AgentEvent::Replay(false));
        assert!(v.running && !v.catching_up);
        assert_eq!(v.replies(), ["stored reply", "updated"]);
        assert_eq!(v.entries().len(), retained.len() + 2);
        assert!(v.entry(prior_turn).is_none(), "the replaced live entries' ids are not reused");

        v.on_event(AgentEvent::Replay(true));
        assert!(v.entries().is_empty());
        assert_eq!(v.earlier(), None);
    }

    #[test]
    fn an_earlier_page_goes_in_front_under_ids_below_the_first() {
        let mut v = AgentView::new(true, false).with_retention(Retention::Window { cap: 100_000 });
        turn(&mut v, Some("e4"), 10);
        v.take_changes();
        let (newest, first_id) = (v.entries().last().unwrap().id, v.entries()[0].id);
        let page = vec![
            AgentEvent::TurnMark { leaf: None },
            AgentEvent::UserPrompt { text: "older".into(), images: Vec::new(), command: None },
            AgentEvent::Text("older reply".into()),
            AgentEvent::BlockEnd,
        ];
        v.prepend(page, None);
        assert_eq!(v.earlier(), None, "the page starts the conversation");
        let ids: Vec<BlockId> = v.entries().iter().map(|e| e.id).collect();
        assert!(ids.windows(2).all(|w| w[0] < w[1]), "ids still rise: {ids:?}");
        assert!(ids[1] < first_id && ids[2] == first_id, "the page's two entries are before the old ones");
        assert_eq!(v.entries().last().unwrap().id, newest);
        assert!(matches!(&v.entries()[0].block, Block::UserPrompt { text, .. } if text == "older"));
        assert!(v.entry(first_id).is_some() && v.entry(ids[0]).is_some(), "lookup by id still works");
        assert!(matches!(v.take_changes().last(), Some(Change::Prepended { .. })));
    }

    #[test]
    fn a_usage_line_is_committed_under_the_reply() {
        let mut v = AgentView::new(false, false);
        v.on_event(AgentEvent::Text("done".into()));
        v.on_event(AgentEvent::UsageLine { text: "4.0s · 3K tok this turn".into() });
        let shown = pending(&v);
        let (reply, line) = (shown.find("done").unwrap(), shown.find("4.0s · 3K tok this turn").unwrap());
        assert!(reply < line, "{shown}");
    }

    #[test]
    fn replayed_thinking_says_how_long_the_model_thought() {
        let mut v = AgentView::new(false, true);
        v.on_event(AgentEvent::Thinking("a plan".into()));
        v.on_event(AgentEvent::Thought { secs: 7 });
        v.on_event(AgentEvent::Text("done".into()));
        v.on_event(AgentEvent::BlockEnd);
        assert!(pending(&v).contains("Thought for 7s"), "{}", pending(&v));
        // A blank thinking that was timed leaves the marker alone.
        let mut v = AgentView::new(false, false);
        v.on_event(AgentEvent::Thinking(String::new()));
        v.on_event(AgentEvent::Thought { secs: 2 });
        v.on_event(AgentEvent::BlockEnd);
        assert!(pending(&v).contains("Thought for 2s"), "{}", pending(&v));
    }

    #[test]
    fn the_configured_fold_is_where_a_view_starts_and_where_a_replay_returns_to() {
        let mut v = AgentView::new(true, false).with_fold(Fold::Expanded);
        assert_eq!(v.default_fold, Fold::Expanded);
        v.set_default_fold(Fold::Folded);
        v.on_event(AgentEvent::Replay(true));
        assert_eq!(v.default_fold, Fold::Expanded, "a replay starts afresh from the configured fold");
    }

    #[test]
    fn a_local_block_is_the_clients_own_and_a_replay_drops_it() {
        let mut v = view();
        v.on_event(AgentEvent::Notice("from the agent".into()));
        v.local(Block::Error { text: "from here".into() });
        let origins: Vec<Origin> = v.entries().iter().map(|e| e.origin).collect();
        assert_eq!(origins, [Origin::Agent, Origin::Client]);
        assert_eq!(pending(&v), "from the agent\nfrom here");
        v.on_event(AgentEvent::Replay(true));
        assert!(v.entries().is_empty());
    }

    #[test]
    fn a_compaction_the_turn_ends_without_finishing_leaves_nothing() {
        let mut v = view();
        v.on_event(AgentEvent::Compacting);
        v.on_event(AgentEvent::TurnEnd { aborted: false });
        assert!(v.entries().is_empty());
        assert!(v.take_changes().last() == Some(&Change::Removed(id(0))));
    }

    #[test]
    fn a_parked_plan_is_a_block_that_says_where_it_went() {
        let mut v = view();
        v.on_event(AgentEvent::PlanParked { id: "p1".into(), path: PathBuf::from("/plans/p1.md") });
        assert!(matches!(&v.entries()[0].block, Block::ParkedPlan { id, .. } if id == "p1"));
        assert_eq!(pending(&v), "plan parked: p1 · /plans/p1.md");
    }

    #[test]
    fn subagent_rows_keep_full_labels_and_take_the_latest_usage() {
        let mut v = view();
        let mut row = job("j1", SubagentState::Running, JobKind::Subagent);
        row.session = Some(PathBuf::from("/x/s.jsonl"));
        row.model = Some(format!("task · provider/{}", "model-".repeat(16)));
        row.last = format!("read {}", "directory/".repeat(12));
        row.tools = 7;
        v.on_event(AgentEvent::Jobs(vec![row.clone()]));
        v.subagent_usage("j1", Some(0.25), Some(200), Some(100));
        v.subagent_usage("j1", Some(0.50), Some(300), Some(80));
        let JobBlock::Row { cost, tokens, context, tools, model, last, .. } = v.job_row(&v.jobs[0], row.started) else {
            panic!()
        };
        assert_eq!((cost, tokens, context, tools), (CostState::Known(0.50), Some(300), Some(80), 7));
        v.child_costs.insert(row.session.clone().unwrap(), 0.80);
        assert!(matches!(v.job_row(&row, row.started), JobBlock::Row { cost: CostState::Known(0.80), .. }));
        assert_eq!((model, last), (row.model.clone(), row.last.clone()));
        assert!(v.entries().is_empty());

        row.state = SubagentState::Done;
        row.tools = 9;
        v.on_event(AgentEvent::Jobs(vec![row.clone()]));
        assert!(matches!(
            &v.entries()[0].block,
            Block::Job(JobBlock::Row { cost: CostState::Pending, tokens: Some(300), context: Some(80), .. })
        ));
        v.subagent_usage("j1", Some(0.75), Some(400), Some(0));
        v.subagent_usage("j1", Some(1.0), Some(500), Some(100));
        let e = &v.entries()[0];
        assert_eq!(e.state, State::Closed);
        let Block::Job(JobBlock::Row { cost, tokens, context, tools, model, last, .. }) = &e.block else { panic!() };
        assert_eq!((*cost, *tokens, *context, *tools), (CostState::Known(0.75), Some(400), Some(0), 9));
        assert_eq!((model, last), (&row.model, &row.last));
        assert!(pending(&v).contains(row.last.as_str()));
        assert_eq!(v.take_changes().last(), Some(&Change::Closed(id(0))));
    }

    #[test]
    fn subagent_snapshots_clear_unknown_live_and_final_counts() {
        let mut v = view();
        let mut row = job("j1", SubagentState::Running, JobKind::Subagent);
        row.session = Some(PathBuf::from("/x/s.jsonl"));
        v.on_event(AgentEvent::Jobs(vec![row.clone()]));
        v.subagent_usage("j1", Some(0.25), Some(200), Some(100));
        v.subagent_usage("j1", None, None, None);
        assert!(matches!(
            v.job_row(&row, row.started),
            JobBlock::Row { cost: CostState::Unknown, tokens: None, context: None, .. }
        ));

        v.subagent_usage("j1", Some(0.25), Some(200), Some(100));
        row.state = SubagentState::Done;
        v.on_event(AgentEvent::Jobs(vec![row]));
        v.subagent_usage("j1", Some(0.5), None, None);
        let entry = &v.entries()[0];
        assert_eq!(entry.state, State::Closed);
        assert!(matches!(
            &entry.block,
            Block::Job(JobBlock::Row { cost: CostState::Known(0.5), tokens: None, context: None, .. })
        ));
    }

    #[test]
    fn live_usage_does_not_follow_a_name_to_another_session() {
        let mut v = view();
        let mut row = job("j1", SubagentState::Running, JobKind::Subagent);
        row.session = Some(PathBuf::from("/x/old.jsonl"));
        v.on_event(AgentEvent::Jobs(vec![row.clone()]));
        v.subagent_usage("j1", Some(0.50), Some(300), Some(80));
        row.session = Some(PathBuf::from("/x/new.jsonl"));
        v.on_event(AgentEvent::Jobs(vec![row.clone()]));
        assert!(matches!(
            v.job_row(&row, row.started),
            JobBlock::Row { cost: CostState::Unknown, tokens: None, context: None, .. }
        ));
    }

    #[test]
    fn a_finished_subagent_with_a_session_waits_for_its_cost_before_it_is_printed() {
        let mut v = view();
        let mut done = job("j1", SubagentState::Done, JobKind::Subagent);
        done.session = Some(PathBuf::from("/x/s.jsonl"));
        let fx = v.on_event(AgentEvent::Jobs(vec![done]));
        assert!(matches!(fx.as_slice(), [Effect::SubagentCost(r), Effect::JobsChanged] if r.name == "j1"));
        assert_eq!(closed(&v), 0, "no file is read here; the row closes when the app has the cost");
        let e = &v.entries()[0];
        assert_eq!((e.state, e.key.clone()), (State::Open, Some(Key::Job("j1".into()))));
        assert!(matches!(&e.block, Block::Job(JobBlock::Row { cost: CostState::Pending, .. })));

        v.subagent_cost("j1", Some(0.25));
        assert_eq!(closed(&v), 1);
        assert!(pending(&v).contains("$0.25"), "{}", pending(&v));
        assert_eq!(v.take_changes().last(), Some(&Change::Closed(id(0))));
        // A cost nobody waits for is left alone.
        v.subagent_cost("j1", Some(9.0));
        v.subagent_cost("nobody", Some(9.0));
        assert!(!pending(&v).contains("9.00"));
    }

    #[test]
    fn an_unknown_cost_closes_the_row_without_one_and_a_replay_forgets_the_wait() {
        let mut v = view();
        let mut done = job("j1", SubagentState::Done, JobKind::Subagent);
        done.session = Some(PathBuf::from("/x/s.jsonl"));
        done.call = Some("c9".into());
        done.result_line = Some("found it".into());
        v.on_event(AgentEvent::Jobs(vec![done.clone()]));
        v.subagent_cost("j1", None);
        assert!(!pending(&v).contains('$'));
        let Block::Job(JobBlock::Row { cost, call, result_line, .. }) = &v.entries()[0].block else { panic!() };
        assert_eq!(
            (*cost, call.as_deref(), result_line.as_deref()),
            (CostState::Unknown, Some("c9"), Some("found it"))
        );

        let mut v = view();
        v.on_event(AgentEvent::Jobs(vec![done]));
        v.on_event(AgentEvent::Replay(true));
        v.subagent_cost("j1", Some(1.0));
        assert!(v.entries().is_empty(), "the late answer does not bring the row back");
    }

    #[test]
    fn a_finished_job_is_printed_once_until_the_list_empties() {
        let mut v = view();
        let done = vec![job("j1", SubagentState::Done, JobKind::Subagent)];
        let fx = v.on_event(AgentEvent::Jobs(done.clone()));
        assert!(matches!(fx.as_slice(), [Effect::JobsChanged]));
        let once = v.entries().len();
        assert!(once > 0);
        v.on_event(AgentEvent::Jobs(done.clone()));
        assert_eq!(v.entries().len(), once, "the same finished job is not printed again");
        v.on_event(AgentEvent::Jobs(vec![]));
        v.on_event(AgentEvent::Jobs(done));
        assert_eq!(v.entries().len(), 2 * once, "after an empty snapshot it is printed again");
    }

    /// A `bash` call with `async` that started job `name`.
    fn launch_bash_job(v: &mut AgentView, call: &str, name: &str) {
        use mu_base::tool::BashMeta;
        v.on_event(start(call, "bash", json!({"command": "cargo build", "async": true})));
        let mut out = output(&format!("Started background job {name}."));
        out.meta = Some(ToolMeta::Bash(BashMeta { background: Some(name.into()), ..Default::default() }));
        v.on_event(AgentEvent::ToolEnd { id: call.into(), name: "bash".into(), output: out });
    }

    fn finished_bash(name: &str) -> SubagentStatus {
        let mut done = job(name, SubagentState::Done, JobKind::Bash);
        done.task = "cargo build".into();
        done.ended = Some(done.started);
        done.note = Some("exit 0".into());
        done
    }

    fn kinds(v: &AgentView) -> Vec<&'static str> {
        v.entries()
            .iter()
            .map(|e| match &e.block {
                Block::Prose { .. } => "prose",
                Block::Job(JobBlock::BashResult { .. }) => "card",
                Block::Result { blocks, .. } if matches!(blocks.last(), Some(ToolBlock::BashBackground { .. })) => {
                    "launch"
                }
                _ => "other",
            })
            .collect()
    }

    #[test]
    fn a_finished_bash_job_replaces_the_row_that_launched_it() {
        let mut v = view();
        launch_bash_job(&mut v, "t1", "bg_1");
        v.on_event(AgentEvent::Text("meanwhile".into()));
        v.on_event(AgentEvent::BlockEnd);
        assert_eq!(kinds(&v), ["launch", "prose"]);
        let (launch, gen_) = (v.entries()[0].id, v.entries()[0].generation);
        v.take_changes();

        v.on_event(AgentEvent::JobOutput { id: "bg_1".into(), tail: "Compiling mu\n".into() });
        v.on_event(AgentEvent::Jobs(vec![finished_bash("bg_1")]));
        assert_eq!(kinds(&v), ["card", "prose"], "the card sits where the command was started");
        let e = &v.entries()[0];
        assert_eq!((e.id, e.state, e.key.clone()), (launch, State::Closed, Some(Key::Job("bg_1".into()))));
        assert!(e.generation > gen_);
        assert_eq!(v.take_changes(), [Change::Closed(launch)]);
        let shown = pending(&v);
        assert!(shown.contains("$ cargo build") && shown.contains("Compiling mu"), "{shown}");
        assert!(shown.contains("Wall: 0.0s") && !shown.contains("Started background job"), "{shown}");

        v.on_event(AgentEvent::Jobs(vec![finished_bash("bg_1")]));
        assert_eq!(kinds(&v), ["card", "prose"], "a second snapshot changes nothing");
        assert!(v.take_changes().is_empty());
    }

    #[test]
    fn each_finished_bash_job_replaces_its_own_row() {
        let mut v = view();
        launch_bash_job(&mut v, "t1", "bg_1");
        launch_bash_job(&mut v, "t2", "bg_2");
        let mut second = finished_bash("bg_2");
        second.task = "make".into();
        v.on_event(AgentEvent::Jobs(vec![second]));
        assert_eq!(kinds(&v), ["launch", "card"]);
        v.on_event(AgentEvent::Jobs(vec![finished_bash("bg_1")]));
        assert_eq!(kinds(&v), ["card", "card"]);
    }

    #[test]
    fn window_pressure_leaves_the_card_that_took_a_launch_rows_place_whole() {
        use mu_base::tool::BashMeta;
        let mut v = view().with_retention(Retention::Window { cap: 200 });
        let launch_meta = || Some(ToolMeta::Bash(BashMeta { background: Some("bg_1".into()), ..Default::default() }));
        v.on_event(AgentEvent::TurnMark { leaf: None });
        v.on_event(start("t1", "bash", json!({"command": "cargo build", "async": true})));
        // The launch comes as a stub whose body was read again: held, and stored, so the window may stub it.
        let mut stub = output("");
        stub.meta = launch_meta();
        stub.details = Some(json!({"muDeferred": "e-t1"}));
        v.on_event(AgentEvent::ToolEnd { id: "t1".into(), name: "bash".into(), output: stub });
        let launch = v.entries()[0].id;
        let mut full = output("Started background job bg_1.");
        full.meta = launch_meta();
        assert!(v.install_body(launch, "e-t1", &full));
        v.on_event(AgentEvent::JobOutput { id: "bg_1".into(), tail: "Compiling mu\n".repeat(50) });
        v.on_event(AgentEvent::Jobs(vec![finished_bash("bg_1")]));
        assert_eq!(kinds(&v), ["card"]);
        v.take_changes();
        assert_eq!(kinds(&v), ["card"], "the window did not put the stub where the card is");
        assert!(pending(&v).contains("Compiling mu"));
    }

    #[test]
    fn replacing_a_stubbed_launch_row_with_its_job_card_clears_its_deferred_state() {
        use mu_base::tool::BashMeta;
        let mut v = view().with_retention(Retention::Window { cap: 200 });
        v.on_event(AgentEvent::TurnMark { leaf: None });
        v.on_event(start("t1", "bash", json!({"command": "cargo build", "async": true})));
        let mut stub = output("");
        stub.meta = Some(ToolMeta::Bash(BashMeta { background: Some("bg_1".into()), ..Default::default() }));
        stub.details = Some(json!({"muDeferred": "e-t1"}));
        v.on_event(AgentEvent::ToolEnd { id: "t1".into(), name: "bash".into(), output: stub });
        let launch = v.entries()[0].id;
        assert!(v.want_body(launch).is_some(), "launch is loading before the job card arrives");
        v.on_event(AgentEvent::JobOutput { id: "bg_1".into(), tail: "done\n".into() });
        v.on_event(AgentEvent::Jobs(vec![finished_bash("bg_1")]));
        assert_eq!(kinds(&v), ["card"]);
        assert!(v.body(launch).is_none());
        assert!(!v.needs_body(launch));
    }

    #[test]
    fn a_finished_bash_job_with_no_launch_row_is_appended() {
        let mut v = view();
        v.on_event(AgentEvent::Text("before".into()));
        v.on_event(AgentEvent::BlockEnd);
        v.on_event(AgentEvent::Jobs(vec![finished_bash("bg_9")]));
        assert_eq!(kinds(&v), ["prose", "card"]);
        let last = v.entries()[1].id;
        assert_eq!(v.take_changes().last(), Some(&Change::Closed(last)));
    }

    #[test]
    fn a_launch_row_the_view_let_go_of_leaves_the_card_appended() {
        let mut v = view().with_retention(Retention::Open);
        launch_bash_job(&mut v, "t1", "bg_1");
        v.take_changes();
        v.take_changes();
        assert!(v.entries().is_empty());
        v.on_event(AgentEvent::Jobs(vec![finished_bash("bg_1")]));
        assert_eq!(kinds(&v), ["card"]);
    }

    #[test]
    fn a_finished_subagent_does_not_take_over_a_bash_launch_row() {
        let mut v = view();
        launch_bash_job(&mut v, "t1", "bg_1");
        v.on_event(AgentEvent::Jobs(vec![job("bg_1", SubagentState::Done, JobKind::Subagent)]));
        assert_eq!(v.entries().len(), 2);
        assert_eq!(kinds(&v)[0], "launch");
        assert!(matches!(&v.entries()[1].block, Block::Job(JobBlock::Row { .. })));
    }

    #[test]
    fn a_running_job_is_listed_not_printed() {
        let mut v = view();
        v.on_event(AgentEvent::Jobs(vec![job("j2", SubagentState::Running, JobKind::Subagent)]));
        assert!(v.entries().is_empty());
        assert!(v.busy(), "a running job keeps the screen busy");
    }

    #[test]
    fn job_output_is_kept_and_pruned_with_its_job() {
        let mut v = view();
        v.on_event(AgentEvent::Jobs(vec![job("b1", SubagentState::Running, JobKind::Bash)]));
        let fx = v.on_event(AgentEvent::JobOutput { id: "b1".into(), tail: "line".into() });
        assert_eq!(v.job_out.get("b1").map(String::as_str), Some("line"));
        assert!(matches!(fx.as_slice(), [Effect::JobOutput(id)] if id == "b1"));
        v.on_event(AgentEvent::Jobs(vec![]));
        assert!(v.job_out.is_empty());
    }

    fn running_jobs(v: &mut AgentView, names: &[&str]) {
        let jobs = names.iter().map(|n| job(n, SubagentState::Running, JobKind::Bash)).collect();
        v.on_event(AgentEvent::Jobs(jobs));
    }

    #[test]
    fn the_marker_steps_over_running_jobs_and_wraps_through_off() {
        let mut v = view();
        running_jobs(&mut v, &["a", "b"]);
        v.focus_job(1);
        assert_eq!(v.job_focus.as_deref(), Some("a"));
        v.focus_job(1);
        assert_eq!(v.job_focus.as_deref(), Some("b"));
        v.focus_job(1);
        assert_eq!(v.job_focus, None, "past the last job it is off");
        v.focus_job(-1);
        assert_eq!(v.job_focus.as_deref(), Some("b"), "up from off lands on the last job");
        v.on_event(AgentEvent::Jobs(vec![job("a", SubagentState::Running, JobKind::Bash)]));
        assert_eq!(v.job_focus, None, "a job that ended loses the marker");
        v.focus_job(1);
        v.focus_job(1);
        assert_eq!(v.job_focus, None, "one job: on, then off");
    }

    #[test]
    fn alt_k_targets_the_marked_job_else_the_only_one() {
        let mut v = view();
        assert!(v.cancel_target().is_err(), "nothing runs");
        running_jobs(&mut v, &["a"]);
        assert_eq!(v.cancel_target(), Ok("a".into()));
        running_jobs(&mut v, &["a", "b"]);
        assert!(v.cancel_target().is_err(), "two jobs and no marker: say how to choose");
        v.focus_job(1);
        v.focus_job(1);
        assert_eq!(v.cancel_target(), Ok("b".into()));
    }

    #[test]
    fn delivered_jobs_are_announced() {
        let mut v = view();
        v.on_event(AgentEvent::JobsDelivered(vec!["j1".into(), "j2".into()]));
        assert!(pending(&v).contains("job results delivered: j1, j2"));
    }

    #[test]
    fn a_question_rings_once_whoever_started_the_turn() {
        let ask = || {
            let (tx, _rx) = oneshot::channel::<Option<Vec<Answer>>>();
            AgentEvent::Ask { questions: vec![], reply: tx }
        };
        let mut v = view();
        let fx = v.on_event(ask());
        assert!(matches!(fx.as_slice(), [Effect::Notify(NotifyKind::Request), Effect::Ask { .. }]));
        let fx = v.on_event(ask());
        assert!(matches!(fx.as_slice(), [Effect::Ask { .. }]), "no ring while an earlier request waits");

        let mut v = view();
        v.on_event(AgentEvent::Woken { jobs: true, notify: false });
        let fx = v.on_event(ask());
        assert!(matches!(fx.as_slice(), [Effect::Notify(NotifyKind::Request), Effect::Ask { .. }]));
    }

    #[test]
    fn each_secret_prompt_after_an_answer_rings_again() {
        let secret = || {
            let (tx, _rx) = oneshot::channel();
            let request = mu_base::permissions::ApprovalRequest {
                tool: "bash".into(),
                call_id: "c".into(),
                title: "bash: sudo true".into(),
                reason: "Pass the password as PW for this run only".into(),
                body: "sudo true".into(),
                from: None,
                grant: None,
                models: Vec::new(),
                secret: Some(Box::new(mu_base::permissions::SecretRequest {
                    label: "password".into(),
                    env: "PW".into(),
                    cwd: "/work".into(),
                    host: "devbox".into(),
                })),
            };
            AgentEvent::Approve { request, reply: tx }
        };
        let answered = || AgentEvent::Answered {
            approval: true,
            summary: "bash: sudo true".into(),
            host: "devbox".into(),
            answer: "allow once".into(),
        };
        let mut v = view();
        v.on_event(AgentEvent::TurnStart);
        for _ in 0..2 {
            let fx = v.on_event(secret());
            assert!(matches!(fx.as_slice(), [Effect::Notify(NotifyKind::Request), Effect::Approve { .. }]));
            v.on_event(answered());
        }
    }

    #[test]
    fn a_prompt_between_turns_does_not_silence_the_next_turn() {
        let (tx, _rx) = oneshot::channel::<Option<Vec<Answer>>>();
        let mut v = view();
        let fx = v.on_event(AgentEvent::Ask { questions: vec![], reply: tx });
        assert!(
            matches!(fx.as_slice(), [Effect::Notify(NotifyKind::Request), Effect::Ask { .. }]),
            "a job's question still rings"
        );
        v.on_event(AgentEvent::TurnStart);
        let fx = v.on_event(AgentEvent::TurnEnd { aborted: false });
        assert!(matches!(fx.as_slice(), [Effect::Notify(NotifyKind::TurnEnd), Effect::TurnEnded { aborted: false }]));
    }

    #[test]
    fn a_turn_that_asked_does_not_ring_again_at_the_end() {
        let (tx, _rx) = oneshot::channel::<Option<Vec<Answer>>>();
        let mut v = view();
        v.on_event(AgentEvent::TurnStart);
        v.on_event(AgentEvent::Ask { questions: vec![], reply: tx });
        let fx = v.on_event(AgentEvent::TurnEnd { aborted: false });
        assert!(matches!(fx.as_slice(), [Effect::TurnEnded { aborted: false }]));
    }

    #[test]
    fn a_web_setup_request_becomes_an_effect() {
        let (tx, _rx) = oneshot::channel::<bool>();
        let mut v = view();
        let fx = v.on_event(AgentEvent::WebSetup { reply: tx });
        assert!(matches!(fx.as_slice(), [Effect::Notify(NotifyKind::Request), Effect::WebSetup { .. }]));
    }

    #[test]
    fn a_woken_turn_does_not_ring_when_it_ends() {
        let mut v = view();
        v.on_event(AgentEvent::Woken { jobs: false, notify: true });
        assert!(matches!(v.entries()[0].block, Block::Woken { jobs: false, notify: true }));
        assert_eq!(pending(&v), "", "a terminal draws nothing for it");
        v.on_event(AgentEvent::TurnStart);
        let fx = v.on_event(AgentEvent::TurnEnd { aborted: false });
        assert!(matches!(fx.as_slice(), [Effect::TurnEnded { aborted: false }]));
    }

    #[test]
    fn a_user_turn_rings_at_the_end_only_when_no_job_runs() {
        let mut v = view();
        v.on_event(AgentEvent::TurnStart);
        let fx = v.on_event(AgentEvent::TurnEnd { aborted: false });
        assert!(matches!(fx.as_slice(), [Effect::Notify(NotifyKind::TurnEnd), Effect::TurnEnded { aborted: false }]));

        v.on_event(AgentEvent::Jobs(vec![job("b1", SubagentState::Running, JobKind::Bash)]));
        v.on_event(AgentEvent::TurnStart);
        let fx = v.on_event(AgentEvent::TurnEnd { aborted: false });
        assert!(matches!(fx.as_slice(), [Effect::TurnEnded { aborted: false }]));
    }

    #[test]
    fn a_failed_turn_rings_as_turn_failed_only_when_its_switch_is_on() {
        let mut v = view();
        v.on_event(AgentEvent::TurnStart);
        v.on_event(AgentEvent::TurnFailed);
        let fx = v.on_event(AgentEvent::TurnEnd { aborted: false });
        assert!(
            matches!(fx.as_slice(), [Effect::Notify(NotifyKind::TurnEnd), Effect::TurnEnded { aborted: false }]),
            "with turn_failed off the failure rings as the turn end it always did"
        );

        let mut v = view().with_notify(MuNotify { turn_failed: true, ..MuNotify::default() });
        v.on_event(AgentEvent::TurnStart);
        v.on_event(AgentEvent::TurnFailed);
        let fx = v.on_event(AgentEvent::TurnEnd { aborted: false });
        assert!(
            matches!(fx.as_slice(), [Effect::Notify(NotifyKind::TurnFailed), Effect::TurnEnded { aborted: false }]),
            "one ring for the failure"
        );
    }

    #[test]
    fn failure_survives_turn_end_but_not_new_work() {
        let mut v = view();
        for resumes in [
            AgentEvent::TurnStart,
            AgentEvent::Text("working".into()),
            start("tool", "bash", json!({"command": "true"})),
            AgentEvent::user_prompt("try again"),
        ] {
            v.on_event(AgentEvent::TurnStart);
            v.on_event(AgentEvent::Error("provider unavailable".into()));
            v.on_event(AgentEvent::TurnEnd { aborted: false });
            assert!(v.failed());
            v.on_event(resumes);
            assert!(!v.failed());
        }
        v.on_event(AgentEvent::TurnFailed);
        v.on_event(AgentEvent::TurnEnd { aborted: false });
        assert!(v.failed(), "an explicit failure does not need an error row");
    }

    #[test]
    fn failure_survives_status_updates_until_the_session_changes() {
        let mut v = view();
        let status =
            |session_path: &str| StatusSnapshot { session_path: Some(session_path.into()), ..Default::default() };
        v.on_event(AgentEvent::Error("failed before status".into()));
        v.on_event(AgentEvent::Status(status("one")));
        assert!(v.failed(), "the first status does not establish a session change");
        v.on_event(AgentEvent::Status(StatusSnapshot { model_name: "another model".into(), ..status("one") }));
        assert!(v.failed());
        v.on_event(AgentEvent::Status(status("two")));
        assert!(!v.failed());
    }

    #[test]
    fn an_abort_is_retryable_without_changing_client_owned_restore_state() {
        let mut v = view();
        v.on_event(AgentEvent::TurnStart);
        let fx = v.on_event(AgentEvent::TurnEnd { aborted: true });
        assert!(v.failed());
        assert!(!v.turn_aborted);
        assert!(matches!(fx.as_slice(), [Effect::TurnEnded { aborted: true }]));
        assert!(matches!(&v.entries()[0].block, Block::Notice { text, .. } if text == ABORT_NOTICE));
    }

    #[test]
    fn snapshot_pages_reconcile_a_result_and_its_timing_at_the_start_of_the_call() {
        let mut v = view().with_block_window(50, 4096).with_wire_timing();
        v.append_snapshot(vec![vec![AgentEvent::user_prompt("recent")]], Some("snapshot:older".into()));
        v.on_event(AgentEvent::ToolOutput { id: "a".into(), chunk: "after\n".into() });
        v.on_event(AgentEvent::ToolEnd { id: "a".into(), name: "bash".into(), output: output("") });
        v.on_event(AgentEvent::Timing(Timing::Tool { id: "a".into(), started_ms: 10, duration_ms: Some(5) }));
        v.prepend_snapshot(
            vec![vec![
                start("a", "bash", json!({"command":"make"})),
                AgentEvent::ToolOutput { id: "a".into(), chunk: "before\n".into() },
            ]],
            None,
        );
        assert_eq!(v.entries().len(), 2);
        let id = v.entries()[0].id;
        let tool = v.tool_details(id).unwrap();
        assert_eq!(tool.args["command"], "make");
        assert_eq!(tool.fallback, Some("before\nafter\n"));
        assert_eq!(v.tool_timing(id), Some(ToolTiming { started_ms: 10, duration_ms: Some(5) }));
        assert_eq!(v.earlier(), None);
    }

    #[test]
    fn wire_timing_rows_are_opt_in_and_follow_committed_prose() {
        for enabled in [false, true] {
            let mut v = if enabled { view().with_wire_timing() } else { view() };
            v.on_event(AgentEvent::Timing(Timing::Turn { started_ms: 100, duration_ms: None }));
            v.on_event(AgentEvent::TurnStart);
            assert_eq!(v.turn_started_ms(), enabled.then_some(100), "a synthesized start can follow its timing");
            v.on_event(AgentEvent::Text("reply".into()));
            v.on_event(AgentEvent::Timing(Timing::Turn { started_ms: 100, duration_ms: Some(50) }));
            v.on_event(AgentEvent::Timing(Timing::Job { name: "job".into(), started_ms: 95, duration_ms: 60 }));
            v.on_event(AgentEvent::TurnEnd { aborted: false });
            assert!(matches!(&v.entries()[0].block, Block::Prose { md, .. } if md.src == "reply"));
            assert_eq!(v.turn_started_ms(), None);
            if enabled {
                for (n, kind, label, started_ms, duration_ms) in
                    [(1, TimingRowKind::Turn, "Turn", 100, 50), (2, TimingRowKind::Job, "job", 95, 60)]
                {
                    assert!(matches!(&v.entries()[n].block, Block::Notice { text, .. } if text == label));
                    assert_eq!(v.timing_row(v.entries()[n].id), Some(TimingRow { kind, started_ms, duration_ms }));
                }
            } else {
                assert_eq!(v.entries().len(), 1);
            }
        }
    }

    fn tool_clock(id: &str, started_ms: i64, duration_ms: Option<u64>) -> AgentEvent {
        AgentEvent::Timing(Timing::Tool { id: id.into(), started_ms, duration_ms })
    }

    #[test]
    fn tool_timing_follows_the_call_into_its_result_and_not_into_a_reused_call_id() {
        let mut v = view().with_wire_timing().with_retention(Retention::Open);
        v.on_event(start("same", "bash", json!({"command": "true"})));
        let first = v.entries()[0].id;
        v.on_event(tool_clock("same", 100, None));
        assert_eq!(v.tool_timing(first), Some(ToolTiming { started_ms: 100, duration_ms: None }));
        v.on_event(AgentEvent::ToolEnd { id: "same".into(), name: "bash".into(), output: output("ok") });
        v.on_event(tool_clock("same", 100, Some(50)));
        v.on_event(start("same", "bash", json!({"command": "true"})));
        let second = v.entries()[1].id;
        v.on_event(tool_clock("same", 200, None));
        assert_eq!(v.tool_timing(first), Some(ToolTiming { started_ms: 100, duration_ms: Some(50) }));
        assert_eq!(v.tool_timing(second), Some(ToolTiming { started_ms: 200, duration_ms: None }));

        let changes = v.take_changes();
        assert!(changes.contains(&Change::Changed(first)));
        assert!(v.tool_timing(first).is_some(), "closed rows are kept until reported");
        v.take_changes();
        assert!(v.entry(first).is_none());
        assert_eq!(v.tool_timing(first), None);
        v.on_event(AgentEvent::TurnEnd { aborted: true });
        assert!(v.entry(second).is_none());
        assert_eq!(v.tool_timing(second), None);
    }

    #[test]
    fn timing_rows_leave_with_evicted_entries_and_timing_stays_enabled_after_reset() {
        let mut v = view().with_wire_timing().with_retention(Retention::Window { cap: 0 });
        v.on_event(AgentEvent::TurnMark { leaf: None });
        v.on_event(AgentEvent::Timing(Timing::Job { name: "job".into(), started_ms: 7, duration_ms: 20 }));
        let old = v.entries()[0].id;
        v.on_event(AgentEvent::TurnMark { leaf: Some("next".into()) });
        v.on_event(AgentEvent::Notice("new turn".into()));
        v.take_changes();
        assert!(v.entry(old).is_none());
        assert_eq!(v.timing_row(old), None);

        v.on_event(AgentEvent::Timing(Timing::Turn { started_ms: 50, duration_ms: None }));
        v.on_event(AgentEvent::Error("old failure".into()));
        v.clear_conversation();
        assert!(!v.failed());
        assert_eq!(v.turn_started_ms(), None);
        v.on_event(AgentEvent::Timing(Timing::Turn { started_ms: 100, duration_ms: None }));
        assert_eq!(v.turn_started_ms(), Some(100));
        v.on_event(AgentEvent::TurnEnd { aborted: false });
        assert_eq!(v.turn_started_ms(), None);
    }

    #[test]
    fn a_turn_end_is_quiet_when_its_switch_is_off() {
        let mut v = view().with_notify(MuNotify { turn_end: false, ..MuNotify::default() });
        v.on_event(AgentEvent::TurnStart);
        let fx = v.on_event(AgentEvent::TurnEnd { aborted: false });
        assert!(matches!(fx.as_slice(), [Effect::TurnEnded { aborted: false }]));
    }

    #[test]
    fn a_finished_job_notifies_once_when_its_switch_is_on_and_never_while_catching_up() {
        let done = || vec![job("bg_1", SubagentState::Done, JobKind::Bash)];
        let notified = |fx: &[Effect]| fx.iter().any(|e| matches!(e, Effect::Notify(_)));
        assert!(!notified(&view().on_event(AgentEvent::Jobs(done()))), "off by default");

        let mut v = view().with_notify(MuNotify { job_done: true, ..MuNotify::default() });
        let fx = v.on_event(AgentEvent::Jobs(done()));
        assert!(matches!(fx.as_slice(), [Effect::Notify(NotifyKind::JobDone), Effect::JobsChanged]));
        assert!(!notified(&v.on_event(AgentEvent::Jobs(done()))), "a job is announced once");

        let mut v = view().with_notify(MuNotify { job_done: true, ..MuNotify::default() });
        v.on_event(AgentEvent::Replay(true));
        assert!(!notified(&v.on_event(AgentEvent::Jobs(done()))), "a job the client is shown is not news");
    }

    #[test]
    fn plan_lists_and_status_updates_are_handed_over_or_kept() {
        let mut v = view();
        let fx = v.on_event(AgentEvent::PlanList(vec![]));
        assert!(matches!(fx.as_slice(), [Effect::PlanList(l)] if l.is_empty()));
        let fx = v.on_event(AgentEvent::Status(StatusSnapshot { context_window: 9, ..Default::default() }));
        assert!(fx.is_empty());
        assert_eq!(v.status.context_window, 9);
    }

    #[test]
    fn live_thinking_level_updates_status_without_resetting_other_fields() {
        let mut v = view();
        v.on_event(AgentEvent::Status(StatusSnapshot {
            thinking: "medium".into(),
            context_window: 9,
            ..Default::default()
        }));
        v.on_event(AgentEvent::TurnStart);
        let fx = v.on_event(AgentEvent::ThinkingLevel(mu_base::models::Thinking::High));
        assert!(fx.is_empty());
        assert!(v.running);
        assert_eq!(v.status.thinking, "high");
        assert_eq!(v.status.context_window, 9);
    }

    #[test]
    fn a_withdrawn_prompt_leaves_the_transcript_without_an_abort_note() {
        let mut v = AgentView::new(true, false);
        let prompt = |text: &str| AgentEvent::UserPrompt { text: text.into(), images: Vec::new(), command: None };
        v.on_event(prompt("kept"));
        v.on_event(AgentEvent::Text("answer".into()));
        v.on_event(AgentEvent::TurnEnd { aborted: false });
        v.on_event(AgentEvent::TurnStart);
        v.on_event(prompt("oops"));
        v.on_event(AgentEvent::Withdrawn);
        v.on_event(AgentEvent::TurnEnd { aborted: true });
        let shown: Vec<_> = v.entries().iter().map(|e| &e.block).collect();
        assert!(matches!(shown.as_slice(), [Block::UserPrompt { .. }, Block::Prose { .. }]), "{shown:?}");
    }

    #[test]
    fn withdrawal_removes_retries_but_keeps_intervening_notices() {
        let mut v = view();
        v.on_event(AgentEvent::TurnStart);
        v.on_event(AgentEvent::user_prompt("oops"));
        v.on_event(AgentEvent::Notice("background task finished".into()));
        v.on_event(AgentEvent::Retry {
            attempt: 1,
            max_attempts: 3,
            delay: Duration::from_secs(2),
            reason: "429".into(),
        });
        v.on_event(AgentEvent::Withdrawn);
        v.on_event(AgentEvent::TurnEnd { aborted: true });
        let shown: Vec<_> = v.entries().iter().map(|e| &e.block).collect();
        assert!(
            matches!(shown.as_slice(), [Block::Notice { text, .. }] if text == "background task finished"),
            "{shown:?}"
        );
    }

    #[test]
    fn rewind_points_are_handed_over_and_a_taken_back_prompt_goes_to_the_composer() {
        let mut v = view();
        let points = vec![RewindPoint { id: "a".into(), text: "first".into(), reply: false }];
        let fx = v.on_event(AgentEvent::RewindPoints(points.clone()));
        assert!(matches!(fx.as_slice(), [Effect::RewindPoints(p)] if *p == points));
        let fx = v.on_event(AgentEvent::QueuePopped("first".into()));
        assert!(matches!(fx.as_slice(), [Effect::Popped(p)] if p.text == "first"));
    }
}
