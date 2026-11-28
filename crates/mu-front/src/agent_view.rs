//! The agent's side of the screen: running tools, streaming tool calls, background jobs and the
//! todo list, and the blocks committed to the transcript. `AgentView::on_event` reduces agent events
//! into it without an `App` and without a width; what it cannot do alone (overlays, the inbox, the
//! bell) comes back as an `Effect`.

use crate::bell::WokenBell;
use crate::block::{Block, BlockId, Commit, Entry, Fold, JobBlock, NoticeTone, Origin, State, ToolBlock};
use crate::partial_json::Partial;
use crate::recent::{note_mentioned, note_recent};
use crate::stream::{Kind, Stream};
use crate::terminal::Terminal;
use mu_base::config::MuBell;
use mu_base::events::{
    ActionChoice, AgentEvent, Answer, AskQuestion, PlanMeta, QueueState, ReviewRequest, RewindPoint, StatusSnapshot,
};
use mu_base::events::{JobKind, SubagentState, SubagentStatus};
use mu_base::message::UserInput;
use mu_base::permissions::{ApprovalDecision, ApprovalRequest};
use mu_base::todo::Phase;
use mu_base::tool::ToolOutput;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::time::{Instant, SystemTime};
use tokio::sync::oneshot;

/// Most lines of a running tool's output shown under its header.
pub const TAIL_MAX: usize = 10;

/// Bash commands kept for `/copy`.
const BASH_CMDS_MAX: usize = 50;

/// A retry wait at least this long counts down in the viewport; a shorter one only gets the notice.
const RETRY_COUNTDOWN_FROM: std::time::Duration = std::time::Duration::from_secs(10);

pub struct RunningTool {
    pub id: String,
    pub name: String,
    pub args: Value,
    pub started: Instant,
    /// The last complete lines of output.
    pub tail: VecDeque<String>,
    /// Output after the last newline.
    pub partial: String,
}

pub struct StreamingCall {
    pub id: String,
    pub name: String,
    pub json: Partial,
    pub args: Value,
    /// New bytes arrived since `args` was last computed.
    pub stale: bool,
}

/// What the reducer leaves for the UI: the parts that need an overlay, the inbox or the bell.
pub enum Effect {
    /// The turn is waiting for the user.
    Attention,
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
    /// A subagent finished: read what its session cost, then print its row.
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
    /// The view started afresh: every entry is gone.
    Reset,
    /// The request queue changed.
    Requests,
    /// Session state that is not transcript changed.
    Session,
}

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
    /// Blocks committed since the UI last took them, in order.
    pub commits: Vec<Commit>,
    /// Every block committed since the view began, closed ones included.
    entries: Vec<Entry>,
    next_id: u64,
    changes: Vec<Change>,
    pub tools: Vec<RunningTool>,
    /// Tool calls whose arguments are still streaming or that are not yet executing.
    pub calls: Vec<StreamingCall>,
    /// Latest background-job snapshot, and finished jobs already printed to the transcript.
    pub jobs: Vec<SubagentStatus>,
    /// The host's read of the subagents' session files for the status line's cost.
    pub spend: SpendRead,
    /// What the subagents have spent, as the last read found it.
    pub subagent_cost: f64,
    /// What each subagent session has cost by itself, as the last read found it, for the running rows.
    pub child_costs: HashMap<PathBuf, f64>,
    jobs_committed: HashSet<String>,
    /// Newest output of each background bash job, for the jobs panel.
    pub job_out: HashMap<String, String>,
    /// The running job the inline marker is on, by name: `Alt+K` cancels it.
    pub job_focus: Option<String>,
    pub todo: Vec<Phase>,
    pub status: StatusSnapshot,
    /// Bash commands run, for `/copy`.
    pub bash_cmds: Vec<String>,
    /// Files the tools touched or replies mentioned, newest first, for `/open`.
    pub recent_files: VecDeque<String>,
    reply_text: String,
    /// Embedded terminal of a running `bash` call with `pty: true`.
    pub pty: Option<Terminal>,
    pub running: bool,
    pub compacting: bool,
    /// A retry wait long enough to count down in the viewport: its end and the attempt that failed.
    pub retry_wait: Option<(Instant, u32, u32)>,
    pub turn_started: Option<Instant>,
    /// The fold of blocks opened from now on (Ctrl+O); each block folds on its own after that.
    pub default_fold: Fold,
    pub queued: QueueState,
    /// The last turn was aborted: input it leaves queued goes back to the composer without a notice.
    pub turn_aborted: bool,
    bell: WokenBell,
    bell_cfg: MuBell,
    /// A client is being shown what it missed: nothing rings.
    pub catching_up: bool,
    /// `show_thinking` and `smooth`, for a view that starts afresh.
    fresh: (bool, bool),
    /// The host's home directory, to show a skill's path under it as `~`.
    home: Option<String>,
    /// The UI's screen (columns, rows), set on resize: a pty is opened to fit it.
    term_size: (usize, usize),
}

impl AgentView {
    pub fn with_home(mut self, home: Option<String>) -> Self {
        self.home = home;
        self
    }

    pub fn with_bell(mut self, cfg: MuBell) -> Self {
        self.bell_cfg = cfg;
        self
    }

    pub fn new(show_thinking: bool, smooth: bool) -> Self {
        Self {
            stream: Stream::new(show_thinking, smooth),
            commits: Vec::new(),
            entries: Vec::new(),
            next_id: 0,
            changes: Vec::new(),
            tools: Vec::new(),
            calls: Vec::new(),
            jobs: Vec::new(),
            spend: SpendRead::default(),
            subagent_cost: 0.0,
            child_costs: HashMap::new(),
            jobs_committed: HashSet::new(),
            job_out: HashMap::new(),
            job_focus: None,
            todo: Vec::new(),
            status: StatusSnapshot::default(),
            bash_cmds: Vec::new(),
            recent_files: Default::default(),
            reply_text: String::new(),
            pty: None,
            running: false,
            compacting: false,
            retry_wait: None,
            turn_started: None,
            default_fold: Fold::Folded,
            queued: QueueState::default(),
            turn_aborted: false,
            bell: WokenBell::default(),
            bell_cfg: MuBell::default(),
            catching_up: false,
            fresh: (show_thinking, smooth),
            home: None,
            term_size: (80, 24),
        }
    }

    /// The host's home directory, for laying blocks out.
    pub fn home(&self) -> Option<&str> {
        self.home.as_deref()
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
            || self.compacting
            || self.stream.thinking_active()
            || !self.tools.is_empty()
            || !self.calls.is_empty()
            || self.jobs.iter().any(|j| j.state == SubagentState::Running)
    }

    /// Recomputes the arguments of streaming calls that got new bytes; at most once per frame,
    /// since deltas arrive far more often than frames are drawn.
    pub fn refresh_call_args(&mut self) {
        for c in &mut self.calls {
            if c.stale {
                if let Some(v) = c.json.value() {
                    c.args = v;
                }
                c.stale = false;
            }
        }
    }

    /// The blocks committed since the last call.
    pub fn take_commits(&mut self) -> Vec<Commit> {
        std::mem::take(&mut self.commits)
    }

    pub fn commit(&mut self, c: Commit) {
        self.retain(&c);
        self.commits.push(c);
    }

    /// The retained blocks, oldest first.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// What happened to the entries since the last call.
    pub fn take_changes(&mut self) -> Vec<Change> {
        std::mem::take(&mut self.changes)
    }

    /// Keeps what a commit holds as a closed entry. Spacing is not an entry.
    fn retain(&mut self, c: &Commit) {
        let (block, fold) = match c {
            Commit::Block(b) => (b.clone(), Fold::Folded),
            Commit::Tool { blocks, expanded } => (Block::Tools(blocks.clone()), Fold::from(*expanded)),
            Commit::Job { block, expanded } => (Block::Job(block.clone()), Fold::from(*expanded)),
        };
        let id = BlockId(self.next_id);
        self.next_id += 1;
        self.entries.push(Entry {
            id,
            origin: Origin::Agent,
            state: State::Closed,
            key: None,
            fold,
            block,
            generation: 0,
        });
        self.changes.push(Change::Opened(id));
        self.changes.push(Change::Closed(id));
    }

    fn notice(&mut self, text: &str) {
        self.commit(Commit::Block(Block::Notice { text: text.to_string(), tone: NoticeTone::Info }));
    }

    fn error(&mut self, text: &str) {
        self.commit(Commit::Block(Block::Notice { text: text.to_string(), tone: NoticeTone::Error }));
    }

    /// Moves what the stream committed into `commits`.
    fn drain(&mut self) {
        for b in self.stream.take() {
            self.commit(Commit::Block(b));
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

    pub fn advance_reveal(&mut self) {
        self.stream.advance_reveal();
        self.drain();
    }

    /// Whether thinking is shown as it streams.
    pub fn thinking_default(&self) -> bool {
        self.stream.show_thinking()
    }

    /// Ctrl+T: show or hide thinking. Showing it commits what is already stable, and every
    /// finished thinking block follows (expanded when shown, a marker when hidden).
    pub fn set_thinking_default(&mut self, show: bool) {
        self.stream.set_show_thinking(show);
        self.drain();
        let fold = Fold::from(show);
        for i in 0..self.entries.len() {
            if matches!(self.entries[i].block, Block::Thinking { secs: Some(_), .. }) {
                self.refold(i, fold);
            }
        }
    }

    /// Ctrl+O: the default fold and the fold of every block that has one.
    pub fn set_default_fold(&mut self, f: Fold) {
        self.default_fold = f;
        for i in 0..self.entries.len() {
            if matches!(self.entries[i].block, Block::Tools(_) | Block::Tool(_) | Block::Job(_)) {
                self.refold(i, f);
            }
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

    /// Applies one agent event.
    pub fn on_event(&mut self, e: AgentEvent) -> Vec<Effect> {
        #[cfg(test)]
        let e = if mu_base::wire::loopback_on() { mu_base::wire::roundtrip_event(e) } else { e };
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
                | AgentEvent::Retry { .. }
                | AgentEvent::ChildEntry { .. }
        ) {
            self.stream.flush_reveal();
            self.drain();
        }
        let mut fx = Vec::new();
        match e {
            AgentEvent::Cwd(p) => fx.push(Effect::Cwd(p)),
            AgentEvent::TurnMark { .. } => {}
            AgentEvent::Replay(true) => {
                let (bell_cfg, (show, smooth)) = (self.bell_cfg, self.fresh);
                let size = self.term_size;
                *self = AgentView::new(show, smooth).with_bell(bell_cfg).with_home(self.home.take());
                self.term_size = size;
                self.changes.push(Change::Reset);
                self.catching_up = true;
                fx.push(Effect::Restarted);
            }
            AgentEvent::Replay(false) => self.catching_up = false,
            AgentEvent::TurnStart => {
                self.running = true;
                self.turn_started = Some(Instant::now());
                self.bell.on_turn_start();
            }
            AgentEvent::Woken => self.bell.on_woken(),
            AgentEvent::UserPrompt(text) => {
                self.commit(Commit::Block(Block::UserPrompt { text }));
            }
            AgentEvent::Text(s) => {
                self.reply_text.push_str(&s);
                self.stream.queue_reveal(Kind::Text, s);
                self.drain();
            }
            AgentEvent::Thinking(s) => {
                self.stream.queue_reveal(Kind::Thinking, s);
                self.drain();
            }
            AgentEvent::ToolCallStart { id, name } => {
                self.finish_thinking();
                self.calls.push(StreamingCall { id, name, json: Default::default(), args: json!({}), stale: false });
            }
            AgentEvent::ToolCallDelta { id, json } => {
                if let Some(c) = self.calls.iter_mut().find(|c| c.id == id) {
                    c.json.push(&json);
                    c.stale = true;
                }
            }
            AgentEvent::BlockEnd => {
                note_mentioned(&mut self.recent_files, &self.reply_text);
                self.reply_text.clear();
                self.stream.end_block();
                self.drain();
            }
            AgentEvent::ToolStart { id, name, args } => {
                self.calls.retain(|c| c.id != id);
                self.finish_thinking();
                if name == "bash"
                    && let Some(c) = args["command"].as_str()
                {
                    push_capped(&mut self.bash_cmds, c.to_string());
                }
                self.tools.push(RunningTool {
                    id,
                    name,
                    args,
                    started: Instant::now(),
                    tail: VecDeque::new(),
                    partial: String::new(),
                });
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
                if let Some(p) = self.pty.as_mut().filter(|p| p.id == id) {
                    p.waiting = waiting;
                    if waiting {
                        self.ring_if_attention(&mut fx);
                    }
                }
            }
            AgentEvent::ToolOutput { id, chunk } => {
                if let Some(p) = self.pty.as_mut().filter(|p| p.id == id) {
                    p.feed(&chunk);
                } else if let Some(t) = self.tools.iter_mut().find(|t| t.id == id) {
                    t.partial.push_str(&chunk);
                    while let Some(i) = t.partial.find('\n') {
                        let line: String = t.partial.drain(..=i).collect();
                        t.tail.push_back(line.trim_end_matches(['\n', '\r']).to_string());
                        if t.tail.len() > TAIL_MAX {
                            t.tail.pop_front();
                        }
                    }
                }
            }
            AgentEvent::ToolEnd { id, name, output } => {
                if self.pty.as_ref().is_some_and(|p| p.id == id) {
                    self.pty = None;
                }
                let args = self
                    .tools
                    .iter()
                    .position(|t| t.id == id)
                    .map(|i| self.tools.remove(i).args)
                    .unwrap_or(Value::Null);
                self.commit_tool_result(&name, &args, &output);
            }
            AgentEvent::Retry { attempt, max_attempts, delay, reason } => {
                self.reply_text.clear();
                self.stream.reset_stream();
                self.calls.clear();
                let msg = format!("↻ {}", mu_base::events::retry_notice(attempt, max_attempts, delay, &reason));
                self.notice(&msg);
                self.retry_wait =
                    (delay >= RETRY_COUNTDOWN_FROM).then(|| (Instant::now() + delay, attempt, max_attempts));
            }
            AgentEvent::Notice(s) => self.notice(&s),
            AgentEvent::Error(s) => self.error(&s),
            AgentEvent::Compacting => self.compacting = true,
            AgentEvent::Compacted { before, after } => {
                self.compacting = false;
                self.notice(&format!("── compacted {before}→{after} tokens"));
            }
            AgentEvent::Jobs(v) => {
                if v.is_empty() {
                    self.jobs_committed.clear();
                }
                for r in v.iter().filter(|r| r.state != SubagentState::Running) {
                    if self.jobs_committed.insert(r.name.clone()) {
                        // Its file is final now, and the periodic read may not have seen the end of it:
                        // the app reads it on a blocking thread and commits the row when it has the cost.
                        if r.kind == JobKind::Subagent && r.session.is_some() {
                            fx.push(Effect::SubagentCost(r.clone()));
                            continue;
                        }
                        let commit = match r.kind {
                            // A bash job's result is its output, run time and end, like a foreground run's.
                            JobKind::Bash => {
                                let out = self.job_out.get(&r.name).map(String::as_str);
                                Commit::Job {
                                    block: JobBlock::bash_result(r, out, SystemTime::now()),
                                    expanded: self.default_fold.expanded(),
                                }
                            }
                            JobKind::Subagent => Commit::Block(Block::Job(JobBlock::row(r, SystemTime::now(), None))),
                        };
                        self.commit(commit);
                    }
                }
                self.job_out.retain(|id, _| v.iter().any(|j| &j.name == id));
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
                self.notice(&format!("plan parked: {id} · {}", path.display()));
            }
            AgentEvent::PlanList(list) => fx.push(Effect::PlanList(list)),
            AgentEvent::RewindPoints(list) => fx.push(Effect::RewindPoints(list)),
            AgentEvent::Status(s) => self.status = s,
            AgentEvent::ThinkingLevel(t) => self.status.thinking = t.as_str().into(),
            AgentEvent::PermissionMode(m) => self.status.permissions = m,
            AgentEvent::Todo(v) => self.todo = serde_json::from_value(v).unwrap_or_default(),
            AgentEvent::TurnEnd { aborted } => {
                note_mentioned(&mut self.recent_files, &self.reply_text);
                self.reply_text.clear();
                self.pty = None;
                self.calls.clear();
                self.stream.end_turn();
                self.drain();
                self.tools.clear();
                self.compacting = false;
                self.retry_wait = None;
                self.running = false;
                self.turn_started = None;
                let jobs_running = self.jobs.iter().any(|j| j.state == SubagentState::Running);
                if self.bell.on_turn_end(aborted, jobs_running) && self.bell_cfg.turn_end {
                    fx.push(Effect::Attention);
                }
                if aborted {
                    self.notice("[aborted]");
                }
                fx.push(Effect::TurnEnded { aborted });
            }
            AgentEvent::Queue(q) => self.queued = q,
            AgentEvent::QueuedDropped(queued) => fx.push(Effect::Restore { queued }),
            AgentEvent::QueuePopped(p) => fx.push(Effect::Popped(p)),
            AgentEvent::Exit
            | AgentEvent::TurnFailed
            | AgentEvent::ToolSkipped { .. }
            | AgentEvent::ChildEntry { .. } => {}
        }
        fx
    }

    fn finish_thinking(&mut self) {
        self.stream.finish_thinking();
        self.drain();
    }

    pub fn running_names(&self) -> Vec<String> {
        self.jobs.iter().filter(|j| j.state == SubagentState::Running).map(|j| j.name.clone()).collect()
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
        if self.bell.on_attention() && self.bell_cfg.attention {
            fx.push(Effect::Attention);
        }
    }

    fn commit_tool_result(&mut self, name: &str, args: &Value, output: &ToolOutput) {
        if let Some(mu_base::tool::ToolMeta::File(f)) = &output.meta {
            note_recent(&mut self.recent_files, &f.path);
        }
        let expanded = self.default_fold.expanded();
        self.commit(Commit::Tool { blocks: ToolBlock::result(name, args, output), expanded });
    }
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
    use mu_base::events::{JobKind, StatusSnapshot};
    use mu_base::tool::ToolMeta;
    use std::sync::LazyLock;
    use std::time::{Duration, SystemTime};

    fn view() -> AgentView {
        AgentView::new(true, false)
    }

    /// What is committed so far, laid out at 80 columns.
    fn pending(v: &AgentView) -> String {
        static SYNTAX: LazyLock<Syntax> = LazyLock::new(Syntax::new);
        let cx = LayoutCx::new(80, &SYNTAX);
        v.commits.iter().flat_map(|c| c.layout(&cx)).map(|l| line_text(&l)).collect::<Vec<_>>().join("\n")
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
            changes: None,
            progress: None,
            ports: Vec::new(),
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
        let ids: Vec<u64> = v.entries().iter().map(|e| e.id.0).collect();
        assert_eq!(ids, [0, 1]);
        assert!(v.entries().iter().all(|e| e.state == State::Closed && e.origin == Origin::Agent));
        v.take_commits();
        assert_eq!(v.entries().len(), 2, "taking the commits does not drop the entries");
        v.on_event(AgentEvent::Replay(true));
        assert!(v.entries().is_empty());
        v.on_event(AgentEvent::Notice("again".into()));
        assert_eq!(v.entries()[0].id, BlockId(0));
    }

    #[test]
    fn a_block_folds_on_its_own_and_the_default_refolds_every_block() {
        let mut v = view();
        v.on_event(AgentEvent::ToolStart { id: "t1".into(), name: "bash".into(), args: json!({"command": "ls"}) });
        v.on_event(AgentEvent::ToolEnd { id: "t1".into(), name: "bash".into(), output: output("ok") });
        v.on_event(AgentEvent::ToolStart { id: "t2".into(), name: "bash".into(), args: json!({"command": "ls"}) });
        v.on_event(AgentEvent::ToolEnd { id: "t2".into(), name: "bash".into(), output: output("ok") });
        v.take_changes();
        let (a, b) = (v.entries()[0].id, v.entries()[1].id);
        assert_eq!(v.entries()[a.0 as usize].fold, Fold::Folded);
        v.set_fold(a, Fold::Expanded);
        assert_eq!(v.take_changes(), [Change::Changed(a)]);
        assert_eq!((v.entries()[0].fold, v.entries()[1].fold), (Fold::Expanded, Fold::Folded));
        assert_eq!(v.entries()[0].generation, 1);
        v.set_fold(a, Fold::Expanded);
        assert!(v.take_changes().is_empty(), "no change, no event");
        v.set_default_fold(Fold::Expanded);
        assert_eq!(v.take_changes(), [Change::Changed(b)]);
        v.on_event(AgentEvent::ToolStart { id: "t3".into(), name: "bash".into(), args: json!({"command": "ls"}) });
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
        v.on_event(AgentEvent::UserPrompt("go".into()));
        v.on_event(AgentEvent::ToolStart { id: "t1".into(), name: "bash".into(), args: json!({"command": "ls"}) });
        v.on_event(AgentEvent::ToolEnd { id: "t1".into(), name: "bash".into(), output: output("ok") });
        v.on_event(AgentEvent::Text("done".into()));
        v.on_event(AgentEvent::BlockEnd);
        let (a, b, c) = (BlockId(0), BlockId(1), BlockId(2));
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
        assert!(matches!(v.entries()[1].block, Block::Tools(_)));
        assert!(matches!(v.entries()[2].block, Block::Prose { .. }));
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
    fn text_streams_into_the_open_block() {
        let mut v = view();
        assert!(v.on_event(AgentEvent::Text("Hello".into())).is_empty());
        let open = v.stream.live_prose().expect("the open block is live");
        assert!(matches!(&open, Block::Prose { md, .. } if md.src.contains("Hello")), "{open:?}");
        v.on_event(AgentEvent::Notice("done".into()));
        assert!(pending(&v).contains("done"));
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
        assert!(!v.commits.is_empty(), "the first paragraph is complete and committed");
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
    fn smooth_reveal_paces_text_and_an_event_flushes_everything() {
        let mut v = AgentView::new(true, true);
        v.on_event(AgentEvent::Text("x".repeat(40)));
        assert!(v.revealing());
        v.advance_reveal();
        assert!(v.revealing(), "a step shows only part of the backlog");
        v.on_event(AgentEvent::BlockEnd);
        assert!(!v.revealing());
    }

    #[test]
    fn thinking_commits_only_at_line_ends() {
        let mut v = view();
        v.on_event(AgentEvent::Thinking("first\n\n".into()));
        assert!(v.commits.is_empty(), "one paragraph is not yet stable");
        v.on_event(AgentEvent::Thinking("second".into()));
        assert!(v.commits.is_empty(), "a delta without a line end is not parsed");
        v.on_event(AgentEvent::Thinking("\n".into()));
        assert!(!v.commits.is_empty(), "the line end makes the first paragraph stable");
        v.on_event(AgentEvent::TurnEnd { aborted: false });
        assert!(!v.stream.thinking_active());
    }

    #[test]
    fn a_tool_runs_from_start_through_output_to_end() {
        let mut v = view();
        v.on_event(AgentEvent::ToolStart { id: "t1".into(), name: "bash".into(), args: json!({"command": "ls -l"}) });
        assert_eq!(v.bash_cmds, ["ls -l"]);
        assert_eq!(v.tools.len(), 1);
        v.on_event(AgentEvent::ToolOutput { id: "t1".into(), chunk: "one\ntwo\npart".into() });
        let t = &v.tools[0];
        assert_eq!(t.tail.iter().map(String::as_str).collect::<Vec<_>>(), ["one", "two"]);
        assert_eq!(t.partial, "part");
        v.on_event(AgentEvent::ToolEnd { id: "t1".into(), name: "bash".into(), output: output("ok") });
        assert!(v.tools.is_empty());
        assert!(!pending(&v).is_empty());
    }

    #[test]
    fn a_foreground_call_prints_its_own_result_even_while_jobs_run() {
        use mu_base::tool::BashMeta;

        let mut v = view();
        v.on_event(AgentEvent::JobOutput { id: "bg_1".into(), tail: "job output".into() });
        v.on_event(AgentEvent::Jobs(vec![job("bg_1", SubagentState::Done, JobKind::Bash)]));
        assert!(pending(&v).contains("job output"));
        v.on_event(AgentEvent::ToolStart { id: "t1".into(), name: "bash".into(), args: json!({"command": "ls"}) });
        let mut out = output("own output");
        out.meta = Some(ToolMeta::Bash(BashMeta { output_end: "own output".len(), ..Default::default() }));
        v.on_event(AgentEvent::ToolEnd { id: "t1".into(), name: "bash".into(), output: out });
        assert!(v.tools.is_empty());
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
        let back = ToolOutput::from_stored(out.text.clone(), out.is_error, stored.clone());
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
    fn a_streaming_call_is_dropped_when_its_tool_starts() {
        let mut v = view();
        v.on_event(AgentEvent::ToolCallStart { id: "c1".into(), name: "write".into() });
        v.on_event(AgentEvent::ToolCallDelta { id: "c1".into(), json: "{\"path\"".into() });
        assert!(v.calls[0].stale);
        v.on_event(AgentEvent::ToolStart { id: "c1".into(), name: "write".into(), args: json!({}) });
        assert!(v.calls.is_empty());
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
    }

    #[test]
    fn a_turn_tracks_running_and_reports_its_end() {
        let mut v = view();
        v.on_event(AgentEvent::TurnStart);
        assert!(v.running && v.turn_started.is_some());
        let fx = v.on_event(AgentEvent::TurnEnd { aborted: false });
        assert!(!v.running && v.turn_started.is_none());
        assert!(matches!(fx.as_slice(), [Effect::Attention, Effect::TurnEnded { aborted: false }]));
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
        v.calls.push(StreamingCall {
            id: "c".into(),
            name: "x".into(),
            json: Default::default(),
            args: json!({}),
            stale: false,
        });
        v.on_event(AgentEvent::Error("boom".into()));
        assert!(pending(&v).contains("boom"));
        v.on_event(AgentEvent::Retry {
            attempt: 2,
            max_attempts: 7,
            delay: Duration::from_secs(4),
            reason: "timeout".into(),
        });
        assert!(pending(&v).contains("retrying in 4s (timeout) [attempt 2/7]"));
        assert!(v.calls.is_empty());
    }

    #[test]
    fn a_long_retry_wait_counts_down_until_the_turn_ends() {
        let mut v = view();
        let retry = |attempt, secs| AgentEvent::Retry {
            attempt,
            max_attempts: 3,
            delay: Duration::from_secs(secs),
            reason: "429".into(),
        };
        v.on_event(retry(1, 3600));
        assert!(pending(&v).contains("retrying in 1h"));
        assert!(matches!(v.retry_wait, Some((_, 1, 3))));
        v.on_event(AgentEvent::TurnEnd { aborted: true });
        assert!(v.retry_wait.is_none());
        // A short wait only gets the notice.
        v.on_event(retry(1, 4));
        assert!(v.retry_wait.is_none());
    }

    #[test]
    fn compaction_is_reported_and_ends() {
        let mut v = view();
        v.on_event(AgentEvent::Compacting);
        assert!(v.compacting && v.busy());
        v.on_event(AgentEvent::Compacted { before: 100, after: 40 });
        assert!(!v.compacting);
        assert!(pending(&v).contains("compacted 100→40 tokens"));
    }

    #[test]
    fn a_finished_subagent_with_a_session_waits_for_its_cost_before_it_is_printed() {
        let mut v = view();
        let mut done = job("j1", SubagentState::Done, JobKind::Subagent);
        done.session = Some(PathBuf::from("/x/s.jsonl"));
        let fx = v.on_event(AgentEvent::Jobs(vec![done]));
        assert!(matches!(fx.as_slice(), [Effect::SubagentCost(r), Effect::JobsChanged] if r.name == "j1"));
        assert!(v.commits.is_empty(), "no file is read here; the app commits the row with the cost");
    }

    #[test]
    fn a_finished_job_is_printed_once_until_the_list_empties() {
        let mut v = view();
        let done = vec![job("j1", SubagentState::Done, JobKind::Subagent)];
        let fx = v.on_event(AgentEvent::Jobs(done.clone()));
        assert!(matches!(fx.as_slice(), [Effect::JobsChanged]));
        let once = v.commits.len();
        assert!(once > 0);
        v.on_event(AgentEvent::Jobs(done.clone()));
        assert_eq!(v.commits.len(), once, "the same finished job is not printed again");
        v.on_event(AgentEvent::Jobs(vec![]));
        v.on_event(AgentEvent::Jobs(done));
        assert_eq!(v.commits.len(), 2 * once, "after an empty snapshot it is printed again");
    }

    #[test]
    fn a_finished_bash_job_is_printed_as_its_output_and_run_time() {
        let mut v = view();
        let mut done = job("bg_1", SubagentState::Done, JobKind::Bash);
        done.task = "cargo build".into();
        done.ended = Some(done.started);
        done.note = Some("exit 0".into());
        v.on_event(AgentEvent::Jobs(vec![job("bg_1", SubagentState::Running, JobKind::Bash)]));
        v.on_event(AgentEvent::JobOutput { id: "bg_1".into(), tail: "Compiling mu\n".into() });
        assert!(v.commits.is_empty(), "a running job only gets a live row");
        v.on_event(AgentEvent::Jobs(vec![done]));
        let printed = pending(&v);
        assert!(printed.contains("$ cargo build"), "{printed}");
        assert!(printed.contains("Compiling mu"), "the job's output is shown: {printed}");
        assert!(printed.contains("Wall: 0.0s"), "{printed}");
    }

    #[test]
    fn a_running_job_is_listed_not_printed() {
        let mut v = view();
        v.on_event(AgentEvent::Jobs(vec![job("j2", SubagentState::Running, JobKind::Subagent)]));
        assert!(v.commits.is_empty());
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
        assert!(matches!(fx.as_slice(), [Effect::Attention, Effect::Ask { .. }]));
        let fx = v.on_event(ask());
        assert!(matches!(fx.as_slice(), [Effect::Ask { .. }]), "one ring per turn");

        let mut v = view();
        v.on_event(AgentEvent::Woken);
        let fx = v.on_event(ask());
        assert!(matches!(fx.as_slice(), [Effect::Attention, Effect::Ask { .. }]));
    }

    #[test]
    fn a_prompt_between_turns_does_not_silence_the_next_turn() {
        let (tx, _rx) = oneshot::channel::<Option<Vec<Answer>>>();
        let mut v = view();
        let fx = v.on_event(AgentEvent::Ask { questions: vec![], reply: tx });
        assert!(matches!(fx.as_slice(), [Effect::Attention, Effect::Ask { .. }]), "a job's question still rings");
        v.on_event(AgentEvent::TurnStart);
        let fx = v.on_event(AgentEvent::TurnEnd { aborted: false });
        assert!(matches!(fx.as_slice(), [Effect::Attention, Effect::TurnEnded { aborted: false }]));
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
        assert!(matches!(fx.as_slice(), [Effect::Attention, Effect::WebSetup { .. }]));
    }

    #[test]
    fn a_woken_turn_does_not_ring_when_it_ends() {
        let mut v = view();
        v.on_event(AgentEvent::Woken);
        v.on_event(AgentEvent::TurnStart);
        let fx = v.on_event(AgentEvent::TurnEnd { aborted: false });
        assert!(matches!(fx.as_slice(), [Effect::TurnEnded { aborted: false }]));
    }

    #[test]
    fn a_user_turn_rings_at_the_end_only_when_no_job_runs() {
        let mut v = view();
        v.on_event(AgentEvent::TurnStart);
        let fx = v.on_event(AgentEvent::TurnEnd { aborted: false });
        assert!(matches!(fx.as_slice(), [Effect::Attention, Effect::TurnEnded { aborted: false }]));

        v.on_event(AgentEvent::Jobs(vec![job("b1", SubagentState::Running, JobKind::Bash)]));
        v.on_event(AgentEvent::TurnStart);
        let fx = v.on_event(AgentEvent::TurnEnd { aborted: false });
        assert!(matches!(fx.as_slice(), [Effect::TurnEnded { aborted: false }]));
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
    fn rewind_points_are_handed_over_and_a_taken_back_prompt_goes_to_the_composer() {
        let mut v = view();
        let points = vec![RewindPoint { id: "a".into(), text: "first".into(), reply: false }];
        let fx = v.on_event(AgentEvent::RewindPoints(points.clone()));
        assert!(matches!(fx.as_slice(), [Effect::RewindPoints(p)] if *p == points));
        let fx = v.on_event(AgentEvent::QueuePopped("first".into()));
        assert!(matches!(fx.as_slice(), [Effect::Popped(p)] if p.text == "first"));
    }
}
