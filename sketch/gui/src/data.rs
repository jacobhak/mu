//! Fake sessions, agents, jobs and requests, built from the screens in `docs/design/gui-sketch.md`.
//! All text is `&'static str`: the data is written once and views only read it. Times, costs and counts are
//! display strings, so no view formats anything.

pub type SessionId = usize;

/// Session ids, one per scenario (see `build`).
pub mod sid {
    use super::SessionId;
    pub const DESIGN: SessionId = 0;
    pub const FLAKY: SessionId = 1;
    pub const REST: SessionId = 2;
    pub const STREAM: SessionId = 3;
    pub const APPROVAL: SessionId = 4;
    pub const APPROVAL_SCOPE: SessionId = 5;
    pub const QUESTIONS: SessionId = 6;
    pub const QUESTIONS_REVIEW: SessionId = 7;
    pub const PLAN: SessionId = 8;
    pub const COMPOSER: SessionId = 9;
    pub const DEPLOY: SessionId = 10;
}

/// Drawn by `views::state_icon`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AgentState {
    NeedsYou,
    Running,
    Idle,
    /// Finished and unseen.
    Finished,
    Failed,
}

// ---------------------------------------------------------------- transcript

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SpanStyle {
    Plain,
    Code,
    Bold,
    Italic,
    Link,
    /// Crossed out: the TUI's `CrossedOut`, in the surrounding colour.
    Strike,
    /// Selected with the pointer: the text sits on the selected-text tint.
    Selected,
}

#[derive(Clone, Debug)]
pub struct Span {
    pub text: &'static str,
    pub style: SpanStyle,
}

/// Parsed markdown, as the semantic blocks will carry it.
#[derive(Clone, Debug)]
pub enum Md {
    Heading(u8, &'static str),
    Para(Vec<Span>),
    List {
        ordered: bool,
        items: Vec<Vec<Span>>,
    },
    Code {
        lang: &'static str,
        lines: Vec<&'static str>,
    },
    /// `▏` down the left in the line role, the text muted and italic.
    Quote(Vec<Span>),
    /// A `─` run in the line role.
    Rule,
    Table(Table),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// A table: the header and the rows are cells of inline spans; the borders are the line role.
#[derive(Clone, Debug)]
pub struct Table {
    pub aligns: Vec<Align>,
    pub head: Vec<Vec<Span>>,
    pub rows: Vec<Vec<Vec<Span>>>,
}

fn p(text: &'static str) -> Span {
    Span { text, style: SpanStyle::Plain }
}
fn c(text: &'static str) -> Span {
    Span { text, style: SpanStyle::Code }
}
fn b(text: &'static str) -> Span {
    Span { text, style: SpanStyle::Bold }
}
fn i(text: &'static str) -> Span {
    Span { text, style: SpanStyle::Italic }
}
fn l(text: &'static str) -> Span {
    Span { text, style: SpanStyle::Link }
}
fn strike(text: &'static str) -> Span {
    Span { text, style: SpanStyle::Strike }
}

/// One muted line: icon, verb, target, short facts. A call with a body, an output or an error is foldable (or a card).
#[derive(Clone, Debug)]
pub struct Tool {
    pub verb: &'static str,
    pub target: &'static str,
    pub facts: &'static str,
    /// The arguments are still arriving: the row ends in `…`.
    pub streaming: bool,
    /// A failed call's output: the first line in err, the rest muted. Empty when the call succeeded.
    pub error: Vec<&'static str>,
    pub fold: Fold,
    /// The output under the call, in full: the transcript cuts it to the TUI's cut. Empty for none.
    pub output: Vec<&'static str>,
    /// What the arguments stream into, under the header.
    pub body: Body,
    /// Images the tool read, after its row; the Read's path labels each.
    pub images: Vec<Pic>,
}

/// Each foldable block folds on its own (gui-decisions, Transcript).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fold {
    Folded,
    Expanded,
}

/// A picture in the transcript: its label, its size as text, and its file under `assets/`.
#[derive(Clone, Copy, Debug)]
pub struct Pic {
    pub label: &'static str,
    pub size: &'static str,
    pub file: &'static str,
}

/// A call's streaming body: a Write's content so far, or an Edit's input lines.
#[derive(Clone, Debug, Default)]
pub enum Body {
    #[default]
    None,
    Text(Vec<&'static str>),
    Lines(Vec<DiffLine>),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DiffKind {
    Context,
    Add,
    Del,
}

#[derive(Clone, Debug)]
pub struct DiffLine {
    pub no: Option<u32>,
    pub kind: DiffKind,
    pub text: &'static str,
    /// Char range of the changed part of the line, drawn in the stronger shade.
    pub changed: Option<(usize, usize)>,
}

#[derive(Clone, Debug)]
pub struct Diff {
    pub file: &'static str,
    pub plus: u32,
    pub minus: u32,
    pub lines: Vec<DiffLine>,
    /// "N more lines" past the cut-off; 0 for none.
    pub more: u32,
    pub fold: Fold,
}

#[derive(Clone, Debug)]
pub struct Bash {
    pub command: &'static str,
    /// `None` while it runs.
    pub exit: Option<i32>,
    /// Duration for a finished call, the live timer for a running one.
    pub time: &'static str,
    /// The last 10 lines at most, or the first 10 of an error result.
    pub tail: Vec<&'static str>,
    /// "(N lines)" not shown.
    pub hidden: u32,
    pub fold: Fold,
}

/// A terminal running a command (`bash` with `pty: true`). Finished, it is a `Bash` card with its exit status.
#[derive(Clone, Debug)]
pub struct Pty {
    pub command: &'static str,
    /// The terminal's rows as the program drew them.
    pub screen: Vec<&'static str>,
    /// The card takes the keys: its ring, and the caret on the cursor's row.
    pub keys: bool,
    /// The live timer.
    pub time: &'static str,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SubState {
    Running,
    /// Finished; its cost is being read, so the row waits before it is committed.
    Reading,
    Done,
    Failed,
}

#[derive(Clone, Debug)]
pub struct Sub {
    pub name: &'static str,
    /// scout / task
    pub kind: &'static str,
    pub time: &'static str,
    /// The spend, `$0.22`; empty when none is shown.
    pub cost: &'static str,
    /// The first line of the result.
    pub summary: &'static str,
    pub state: SubState,
}

/// The subagent jobs of one parent call, grouped under its row.
#[derive(Clone, Debug)]
pub struct Subagents {
    pub fold: Fold,
    pub subs: Vec<Sub>,
}

#[derive(Clone, Debug)]
pub struct TodoItem {
    pub text: &'static str,
    /// 0 pending, 1 in progress, 2 done, 3 still arriving (the todo call's arguments stream in).
    pub state: u8,
}

#[derive(Clone, Debug)]
pub enum Block {
    /// The user's prompt, with an optional attached image.
    User {
        text: &'static str,
        image: Option<Pic>,
    },
    /// A turn no prompt started (a finished job or a `mu notify` message).
    Woken {
        text: &'static str,
    },
    /// `live`: the thinking is still arriving, and its text is the tail shown dimmed. Otherwise `text` is the whole
    /// thought, shown when expanded.
    Thinking {
        time: &'static str,
        text: &'static str,
        live: bool,
        fold: Fold,
    },
    Tool(Tool),
    Prose(Vec<Md>),
    Diff(Diff),
    Bash(Bash),
    /// A background bash job's result, handed back to the model: its bash card, under the job's name.
    Job {
        name: &'static str,
        bash: Bash,
    },
    /// A terminal in use; finished, it becomes a `Bash` block.
    Pty(Pty),
    Subagents(Subagents),
    Todo(Vec<TodoItem>),
    /// ↻
    Retry(&'static str),
    Notice(&'static str),
    /// A red edge.
    Error(&'static str),
    /// Context compaction in progress.
    Compacting,
    Compaction(&'static str),
    /// The turn was aborted.
    Aborted,
    /// "Ran once · answered on devbox", after a check icon.
    Answered(&'static str),
    /// A parked plan.
    Plan(&'static str),
}

/// The transcript's cursor and marks (wireframes 2c), and the block a pointer rests on.
#[derive(Clone, Debug, Default)]
pub struct TranscriptState {
    /// The block a pointer rests on; the sketch sets it as a real pointer would.
    pub hover: Option<usize>,
    /// The cursor's unit, counted over the whole transcript. `None` while the transcript has no cursor.
    pub cursor: Option<usize>,
    /// The other end of a selection that runs from the cursor's unit.
    pub anchor: Option<usize>,
    /// Marked units.
    pub marks: Vec<usize>,
}

// ---------------------------------------------------------------- requests

#[derive(Clone, Debug)]
pub struct Choice {
    /// The row's shortcut: `1`, `y`, `n`.
    pub key: &'static str,
    pub label: &'static str,
    /// The grant it remembers, dimmed at the row's end.
    pub detail: &'static str,
}

#[derive(Clone, Debug)]
pub struct Approval {
    /// `tool: summary`
    pub title: &'static str,
    pub from: Option<&'static str>,
    pub why: &'static str,
    /// The command, content or arguments, in a code box (several lines when it has newlines).
    pub body: &'static str,
    pub choices: Vec<Choice>,
    pub selected: usize,
    /// The second step (where to remember a width), which can go back to the first.
    pub back: bool,
    /// `e`: the pattern step, with the pattern typed so far in a text field instead of the choices.
    pub pattern: Option<&'static str>,
    /// Tab: a note on the highlighted choice, in a text field under the choices (`""` while empty).
    pub note: Option<&'static str>,
}

#[derive(Clone, Debug)]
pub struct QOption {
    pub label: &'static str,
    pub desc: &'static str,
    pub recommended: bool,
    pub preview: Option<&'static str>,
    /// Marked in a multi-select question.
    pub checked: bool,
}

#[derive(Clone, Debug)]
pub struct Question {
    pub header: &'static str,
    pub index: u8,
    pub total: u8,
    /// Dimmed context above the question.
    pub context: &'static str,
    /// The strongest line.
    pub question: &'static str,
    pub options: Vec<QOption>,
    pub kind: QKind,
    /// The "Other (type your own)" row: the text typed in it so far (`""` when none); `None` for no such row.
    pub free: Option<&'static str>,
    /// The "Skip" row, after the others.
    pub skippable: bool,
    /// Tab: a note on the highlighted option, in a text field under the options (`""` while empty).
    pub note: Option<&'static str>,
    /// The highlighted row: the options, then the free row, then Skip.
    pub selected: usize,
}

#[derive(Clone, Debug)]
pub struct QuestionsReview {
    pub header: &'static str,
    /// (question, answer)
    pub answers: Vec<(&'static str, &'static str)>,
}

#[derive(Clone, Debug)]
pub struct ReviewAction {
    pub key: &'static str,
    pub label: &'static str,
    pub detail: &'static str,
}

/// A document review: a plan, with the mode's actions and the "continue with" model slider.
#[derive(Clone, Debug)]
pub struct DocReview {
    /// "Plan" or "Review": the document's kind, in its tile's header and the dock's line.
    pub kind: &'static str,
    /// The document's subject, after the kind.
    pub title: &'static str,
    pub doc: Vec<Md>,
    pub actions: Vec<ReviewAction>,
    pub selected: usize,
    pub models: Vec<&'static str>,
    pub model: usize,
    /// The document is open in a tile of its own; the dock keeps the actions.
    pub in_tile: bool,
    /// The note on the selected action (`n`), in a text field under the actions (`""` while empty).
    pub note: Option<&'static str>,
}

#[derive(Clone, Debug)]
pub enum Request {
    Approval(Approval),
    Question(Question),
    QuestionsReview(QuestionsReview),
    Review(DocReview),
    /// The connection to the session's agent, in the dock's place. Not a request from the agent.
    Attach(Attach),
    /// Another connection controls the session: asks whether to take control (`controlled_by`).
    TakeControl,
}

/// The attach states shown in the dock's place (gui-decisions: waiting and failure states).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AttachState {
    Attaching,
    Reconnecting,
    Exited,
    Detached,
    /// Another client has the session: `<host> has this session since <time>`.
    Busy,
    /// The agent's state is locked.
    Locked,
    /// A draft's first message was sent: its agent is starting.
    Starting,
    /// A draft's agent did not start; the prompt is back in the composer.
    StartFailed,
    /// A draft's host cannot be reached yet.
    Unreachable,
}

#[derive(Clone, Debug)]
pub struct Attach {
    pub state: AttachState,
    /// The one line the card shows.
    pub line: &'static str,
}

/// How a question takes its answer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum QKind {
    /// One option, picked by its digit.
    Single,
    /// Several options, marked with checkboxes.
    Multi,
    /// Yes or no, on `y` and `n`.
    Confirm,
}

// ---------------------------------------------------------------- composer

#[derive(Clone, Debug)]
pub struct QueueRow {
    /// `steer` or `after turn`
    pub kind: &'static str,
    pub text: &'static str,
    /// Shows "shift+↑ edit": the newest row only.
    pub newest: bool,
}

#[derive(Clone, Debug)]
pub struct SlashMenu {
    pub entries: Vec<(&'static str, &'static str)>,
    pub selected: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Composer {
    /// What is typed before the cursor.
    pub before: &'static str,
    /// What follows the cursor (typed text), empty at the end of the line.
    pub after: &'static str,
    /// Dimmed prediction after the cursor, taken with Tab.
    pub ghost: &'static str,
    /// Shown when empty.
    pub placeholder: &'static str,
    /// (name, size) of an attached image.
    pub image: Option<(&'static str, &'static str)>,
    pub slash: Option<SlashMenu>,
    /// A pasted key: drawn as bullets, and nothing typed leaves it (gui-wireframes 7b).
    pub masked: bool,
    /// An external editor has the prompt: its app's name, shown as "Editing in <app>…" in place of the field.
    pub editing: Option<&'static str>,
    /// The session bar's chip whose picker is open.
    pub chip: Option<Chip>,
}

/// The session bar's chips that open a picker.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Chip {
    Model,
    Thinking,
    Mode,
}

// ---------------------------------------------------------------- sessions

#[derive(Clone, Debug)]
pub struct Session {
    pub id: SessionId,
    pub title: &'static str,
    pub host: &'static str,
    pub branch: &'static str,
    pub state: AgentState,
    pub blocks: Vec<Block>,
    /// "↓ new output": scrolled up while the turn streams.
    pub new_output: bool,
    pub request: Option<Request>,
    pub queue: Vec<QueueRow>,
    pub composer: Composer,
    // Session bar segments.
    pub model: &'static str,
    pub thinking: &'static str,
    /// ask / edits / yolo / plan
    pub mode: &'static str,
    pub context: ContextWindow,
    pub git: Git,
    pub cost: &'static str,
    /// The turn's spinner and timer; `None` when idle.
    pub turn_timer: Option<&'static str>,
    /// Another connection controls the session (this one observes): that connection's host.
    pub controlled_by: Option<&'static str>,
    /// The header's `⋯` menu is open.
    pub header_menu: bool,
    /// The request on screen is one of several waiting in the session: its place, `1 of 3`.
    pub request_place: Option<(usize, usize)>,
    /// The transcript's cursor, marks and pointer.
    pub transcript: TranscriptState,
    /// A tile with no session yet: its settings show, and nothing has started.
    pub draft: Option<Draft>,
    /// How the pointer's text selection offers a copy.
    pub copy: CopyLook,
}

/// Where a draft shows its directory and host, and which of their pickers is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Draft {
    pub look: DraftLook,
    /// The directory's picker is open.
    pub folder_open: bool,
    /// The host's picker is open.
    pub host_open: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DraftLook {
    /// Pop-up chips in the session bar, beside model, thinking and mode.
    Bar,
    /// Pop-up buttons in the tile's header, in place of the title and the host.
    Header,
}

/// How copying a pointer selection is offered (the options for the owner).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CopyLook {
    #[default]
    None,
    /// The context menu at the pointer (a secondary click on the selection).
    Menu,
    /// A copy button at the hovered block's top trailing corner.
    Button,
    /// The button just after a click: a check and "Copied".
    Copied,
}

/// The TUI's git segment: unstaged (`*`), staged (`+`) and untracked (`?`) counts. All zero is a clean branch.
#[derive(Clone, Copy, Debug, Default)]
pub struct Git {
    pub dirty: u32,
    pub staged: u32,
    pub untracked: u32,
}

/// The context window: tokens in use, the window's size and its label as shown (`1M`).
#[derive(Clone, Copy, Debug)]
pub struct ContextWindow {
    pub used: u64,
    pub size: u64,
    pub size_label: &'static str,
}

impl ContextWindow {
    /// The share of the window in use, in percent.
    pub fn share(self) -> f64 {
        self.used as f64 / self.size as f64 * 100.0
    }
}

// ---------------------------------------------------------------- agents and jobs

#[derive(Clone, Debug)]
pub struct AgentRow {
    pub state: AgentState,
    pub title: &'static str,
    /// tui / agent / print / subagent
    pub kind: &'static str,
    pub host: &'static str,
    pub branch: &'static str,
    /// Who is attached, `—` for none.
    pub attached: &'static str,
    pub ran: &'static str,
    pub cost: &'static str,
    /// The row for the session the focused tile shows (◂).
    pub current: bool,
    pub subs: Vec<AgentRow>,
}

#[derive(Clone, Debug)]
pub struct RecentRow {
    pub title: &'static str,
    pub age: &'static str,
    pub cost: &'static str,
}

#[derive(Clone, Debug)]
pub struct AgentGroup {
    /// A project path.
    pub name: &'static str,
    pub rows: Vec<AgentRow>,
    pub recent: Vec<RecentRow>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum JobState {
    Running,
    Done,
    Failed,
    Cancelled,
}

#[derive(Clone, Debug)]
pub struct JobRow {
    pub state: JobState,
    pub name: &'static str,
    /// scout / task / bash
    pub agent: &'static str,
    pub tools: u32,
    pub elapsed: &'static str,
    pub cost: &'static str,
    pub last: &'static str,
    /// Listening ports, drawn after the cost as the TUI's jobs panel does.
    pub ports: Vec<u16>,
    /// Details of the selected job: its task, then recent output.
    pub task: &'static str,
    pub output: Vec<&'static str>,
    /// The result the job left when it changed files; `d` shows the diff, `a` applies it.
    pub changes: Option<Diff>,
    pub applied: bool,
}

// ---------------------------------------------------------------- review

#[derive(Clone, Debug)]
pub struct ReviewFile {
    pub path: &'static str,
    pub plus: u32,
    pub minus: u32,
    pub expanded: bool,
    pub lines: Vec<DiffLine>,
}

#[derive(Clone, Debug)]
pub struct ReviewData {
    /// "Branch since main"
    pub scope: &'static str,
    pub plus: u32,
    pub minus: u32,
    pub files: Vec<ReviewFile>,
}

// ---------------------------------------------------------------- files

/// How a session touched a file.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileState {
    Read,
    Edited,
    /// Named in the conversation, not opened.
    Mentioned,
}

#[derive(Clone, Debug)]
pub struct FileRow {
    pub path: &'static str,
    pub state: FileState,
    /// Age of the last touch (`2m`); empty for a mention.
    pub age: &'static str,
}

/// The files one session touched or mentioned, most recent first.
#[derive(Clone, Debug)]
pub struct FilesData {
    pub session: SessionId,
    pub recent: Vec<FileRow>,
}

/// One line of the working directory's outline.
#[derive(Clone, Copy, Debug)]
pub struct OutlineRow {
    pub depth: usize,
    pub name: &'static str,
    pub dir: bool,
}

/// What the chip pickers list: `/switch` rows (roles first), `/thinking` levels, `/permissions` modes.
#[derive(Clone, Debug)]
pub struct ChipChoices {
    pub models: Vec<&'static str>,
    /// How many of `models` are roles (`@smol`).
    pub roles: usize,
    pub thinking: Vec<&'static str>,
    pub modes: Vec<&'static str>,
}

// ---------------------------------------------------------------- palette

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EntryKind {
    Action,
    Command,
    Agent,
    Layout,
    View,
}

#[derive(Clone, Debug)]
pub struct PaletteEntry {
    pub kind: EntryKind,
    /// `Tile: split right`, `/compact`, `Agent: Deploy pod adapter`
    pub label: &'static str,
    /// Dimmed text after the label (a description, host and state).
    pub detail: &'static str,
    /// The current binding, Emacs-style (`C-x 3`), `""` for none; views show it with `views::mac_keys`.
    pub key: &'static str,
    /// An agent row's state, drawn as its icon; the detail then holds no state text.
    pub state: Option<AgentState>,
}

#[derive(Clone, Debug)]
pub struct PaletteData {
    /// What is typed in the full palette.
    pub query: &'static str,
    pub entries: Vec<PaletteEntry>,
    /// The agent palette: agents and sessions, most recent first.
    pub agents: Vec<PaletteEntry>,
    /// Named layouts: name and what it holds.
    pub layouts: Vec<(&'static str, &'static str)>,
}

#[derive(Clone, Debug)]
pub struct StatusData {
    pub profile: &'static str,
    pub running: u32,
    pub need_you: u32,
    pub today: &'static str,
    /// (remote, connected)
    pub remotes: Vec<(&'static str, bool)>,
}

pub struct Data {
    pub sessions: Vec<Session>,
    /// The agent list's "Needs you" group.
    pub needs_you: Vec<AgentRow>,
    pub groups: Vec<AgentGroup>,
    pub jobs: Vec<JobRow>,
    /// The selected job in the jobs view.
    pub job_selected: usize,
    pub review: ReviewData,
    pub palette: PaletteData,
    pub status: StatusData,
    /// What each session touched or mentioned, for the files view.
    pub files: Vec<FilesData>,
    /// The working directory's outline, for the files view.
    pub outline: Vec<OutlineRow>,
    /// What the session bar's chip pickers list.
    pub choices: ChipChoices,
}

impl Data {
    pub fn session(&self, id: SessionId) -> &Session {
        self.sessions.iter().find(|s| s.id == id).unwrap_or_else(|| panic!("no session {id}"))
    }

    /// Sessions with a request waiting, oldest first (the order of `sessions`).
    pub fn waiting(&self) -> Vec<SessionId> {
        self.sessions.iter().filter(|s| s.request.is_some()).map(|s| s.id).collect()
    }
}

// ================================================================ content

fn line(no: u32, kind: DiffKind, text: &'static str) -> DiffLine {
    DiffLine { no: Some(no), kind, text, changed: None }
}
fn line_hi(no: u32, kind: DiffKind, text: &'static str, changed: (usize, usize)) -> DiffLine {
    DiffLine { no: Some(no), kind, text, changed: Some(changed) }
}

/// A finished, folded tool row; scene modules build theirs with it too.
pub fn tool(verb: &'static str, target: &'static str, facts: &'static str) -> Block {
    Block::Tool(Tool {
        verb,
        target,
        facts,
        streaming: false,
        error: vec![],
        fold: Fold::Folded,
        output: vec![],
        body: Body::None,
        images: vec![],
    })
}

pub(crate) fn serve_diff() -> Diff {
    use DiffKind::*;
    Diff {
        file: "src/run/serve.rs",
        plus: 6,
        minus: 2,
        lines: vec![
            line(370, Context, "    if let Some(old) = &self.client {"),
            line_hi(371, Del, "        if old.who == hello.client && !hello.client.is_empty() {", (11, 62)),
            line_hi(371, Add, "        let same = !hello.client.is_empty() && old.who == hello.client;", (11, 70)),
            line(372, Add, "        if same {"),
            line(373, Add, "            self.take_over(hello);"),
            line(374, Context, "            return Ok(());"),
            line(375, Context, "        }"),
            line(376, Context, "        if !hello.take {"),
            line(377, Context, "            return Err(Busy);"),
        ],
        more: 0,
        fold: Fold::Expanded,
    }
}

pub fn base_composer() -> Composer {
    Composer { placeholder: "Message mu — / for commands", ..Default::default() }
}

/// A session with the defaults every scenario starts from; scene modules build theirs with it too.
pub fn session(
    id: SessionId,
    title: &'static str,
    host: &'static str,
    branch: &'static str,
    state: AgentState,
) -> Session {
    Session {
        id,
        title,
        host,
        branch,
        state,
        blocks: vec![],
        new_output: false,
        request: None,
        queue: vec![],
        composer: base_composer(),
        model: "opus-5",
        thinking: "high",
        mode: "edits",
        context: ContextWindow { used: 180_000, size: 1_000_000, size_label: "1M" },
        git: Git::default(),
        cost: "$3.10",
        turn_timer: None,
        controlled_by: None,
        header_menu: false,
        request_place: None,
        transcript: TranscriptState::default(),
        draft: None,
        copy: CopyLook::None,
    }
}

fn user(text: &'static str) -> Block {
    Block::User { text, image: None }
}

fn rest_blocks() -> Vec<Block> {
    vec![
        Block::User {
            text: "make attach reconnect without asking when the client id is the same, and add a test",
            image: Some(Pic { label: "image 1", size: "212 KB", file: "images/screenshot.png" }),
        },
        Block::Thinking {
            time: "14s",
            text: "The reconnect flag is sent but serve.rs never reads it, so the fix belongs in join(). I'll make the same client id take over and test it with two connections.",
            live: false,
            fold: Fold::Folded,
        },
        tool("Read", "src/run/serve.rs", "L340-400"),
        tool("Read", "src/run/attach.rs", "142 lines"),
        tool("Grep", "reconnect in src/", "6 matches"),
        Block::Prose(vec![
            Md::Heading(2, "Where the flag is lost"),
            Md::Para(vec![
                p("The agent already ignores "),
                c("reconnect"),
                p(" (it matches the hello with "),
                c(".."),
                p("). I'll make a hello with the same client id take over without "),
                c("Busy"),
                p(", and test it with two connections."),
            ]),
            Md::List {
                ordered: false,
                items: vec![
                    vec![b("serve.rs"), p(": compare the client id before refusing")],
                    vec![b("attach.rs"), p(": send the id it already keeps in "), c("ClientAdapter")],
                    vec![b("tests/agent.rs"), p(": two connections, the second with the same id")],
                ],
            },
        ]),
        Block::Diff(serve_diff()),
        Block::Bash(Bash {
            command: "cargo test -p mu --test agent reconnect",
            exit: Some(0),
            time: "41s",
            tail: vec!["running 2 tests", "test result: ok. 2 passed; 0 failed"],
            hidden: 0,
            fold: Fold::Expanded,
        }),
        Block::Bash(Bash {
            command: "cargo clippy -p mu -- -D warnings",
            exit: Some(101),
            time: "18s",
            tail: vec![
                "error: this `if` has identical blocks",
                "   --> src/run/serve.rs:373:9",
                "    |",
                "373 |         if same {",
                "    = note: `-D clippy::if-same-then-else` implied by `-D warnings`",
                "error: could not compile `mu` (bin \"mu\") due to 1 previous error",
            ],
            hidden: 0,
            fold: Fold::Expanded,
        }),
        Block::Subagents(Subagents {
            fold: Fold::Expanded,
            subs: vec![
                Sub {
                    name: "ReviewDiff",
                    kind: "scout",
                    time: "1m 12s",
                    cost: "$0.22",
                    summary: "No issues; one nit on the error message in take_over()",
                    state: SubState::Done,
                },
                Sub {
                    name: "CheckMacOS",
                    kind: "task",
                    time: "3m 40s",
                    cost: "$0.38",
                    summary: "Builds and passes on the Mac; the attach tests took 2m",
                    state: SubState::Done,
                },
                Sub {
                    name: "AuditLicenses",
                    kind: "scout",
                    time: "52s",
                    cost: "$0.04",
                    summary: "provider: 529 overloaded_error",
                    state: SubState::Failed,
                },
            ],
        }),
        Block::Todo(vec![
            TodoItem { text: "Compare the client id in join()", state: 2 },
            TodoItem { text: "Test with two connections", state: 2 },
            TodoItem { text: "Document the new rule", state: 0 },
        ]),
        Block::Compaction("Compacted 38 messages · saved 41k tokens"),
        Block::Notice("Switched to opus-5 (high)"),
        Block::Prose(vec![Md::Para(vec![
            p("Done: a hello with the same client id now takes over silently, and "),
            c("tests/agent.rs"),
            p(" covers it. See "),
            l("docs/remote-contracts.md"),
            p(" for the "),
            i("take"),
            p(" rules."),
        ])]),
        Block::Prose(vec![
            Md::Heading(2, "Follow-ups"),
            Md::Para(vec![
                p("The old flag is gone, so "),
                strike("reconnect"),
                p(" matches nothing. A second client with the same id is a takeover, not a "),
                c("Busy"),
                p("."),
            ]),
            Md::Quote(vec![
                p("Only the "),
                b("client id"),
                p(" decides. The "),
                c("take"),
                p(" flag is for a different client."),
            ]),
            Md::Rule,
            Md::List {
                ordered: false,
                items: vec![
                    vec![p("☑ "), p("Compare the client id in join()")],
                    vec![p("☐ "), p("Document the new rule in remote-contracts.md")],
                ],
            },
            Md::Table(Table {
                aligns: vec![Align::Left, Align::Center, Align::Right],
                head: vec![vec![p("Case")], vec![p("Before")], vec![p("After")]],
                rows: vec![
                    vec![vec![p("same client id")], vec![c("Busy")], vec![p("takes over")]],
                    vec![vec![p("different client")], vec![c("Busy")], vec![p("Busy")]],
                ],
            }),
        ]),
    ]
}

fn stream_blocks() -> Vec<Block> {
    vec![
        user("why does the second attach get Busy even with the same client id?"),
        Block::Woken { text: "Background job finished: cargo build -p mu (ok, 1m 02s)" },
        Block::Thinking {
            time: "6s",
            text: "The reconnect flag is sent but serve.rs never reads it, so the fix belongs in join();\ncheck whether take() also clears the old client's pending requests …",
            live: true,
            fold: Fold::Folded,
        },
        tool("Read", "src/run/serve.rs", "…"),
        Block::Tool(Tool {
            verb: "Edit",
            target: "src/run/serve.rs",
            facts: "{\"old\": \"if old.who == hello.client\", \"new\": \"let same = …",
            streaming: true,
            error: vec![],
            fold: Fold::Folded,
            output: vec![],
            body: Body::None,
            images: vec![],
        }),
        Block::Bash(Bash {
            command: "cargo test -p mu --test agent reconnect",
            exit: None,
            time: "12s",
            tail: vec!["   Compiling mu v0.1.0", "   Compiling mu-tui v0.1.0", "   Compiling mu-agent v0.1.0"],
            hidden: 0,
            fold: Fold::Expanded,
        }),
        Block::Subagents(Subagents {
            fold: Fold::Expanded,
            subs: vec![Sub {
                name: "FindCallers",
                kind: "scout",
                time: "12s",
                cost: "$0.03",
                summary: "Read tests/agent.rs",
                state: SubState::Running,
            }],
        }),
        Block::Tool(Tool {
            verb: "Read",
            target: "src/run/old_attach.rs",
            facts: "",
            streaming: false,
            error: vec!["No such file or directory (os error 2)", "  it moved in the last commit"],
            fold: Fold::Folded,
            output: vec![],
            body: Body::None,
            images: vec![],
        }),
        Block::Retry("Retrying in 8s (2/5): overloaded"),
        Block::Error("provider: 529 overloaded_error — the request was not accepted"),
    ]
}

fn approval_session(step: u8, id: SessionId) -> Session {
    let mut s = session(id, "Attach reconnect", "devbox", "fix/attach-reconnect", AgentState::NeedsYou);
    s.mode = "ask";
    s.blocks = vec![
        Block::Answered("Ran once · cargo test -p mu --test agent · answered on laptop"),
        Block::Bash(Bash {
            command: "cargo test -p mu --test agent reconnect",
            exit: Some(0),
            time: "41s",
            tail: vec!["test result: ok. 2 passed; 0 failed"],
            hidden: 0,
            fold: Fold::Expanded,
        }),
        Block::Prose(vec![Md::Para(vec![p("The tests pass. I'll push the branch so the Mac job can pick it up.")])]),
    ];
    s.composer.placeholder = "Message mu — the agent waits for your answer above";
    let choices = if step == 1 {
        vec![
            Choice { key: "1", label: "Yes, just this once", detail: "" },
            Choice {
                key: "2",
                label: "For what it asked for",
                detail: "git push origin HEAD:refs/heads/fix/attach-reconnect",
            },
            Choice { key: "3", label: "For git push", detail: "git push *" },
            Choice { key: "4", label: "No", detail: "" },
        ]
    } else {
        vec![
            Choice { key: "1", label: "This session", detail: "until it ends" },
            Choice { key: "2", label: "This project", detail: "~/code/private/mu" },
            Choice { key: "3", label: "Everywhere", detail: "all projects" },
            Choice { key: "4", label: "No", detail: "" },
        ]
    };
    s.request = Some(Request::Approval(Approval {
        title: "bash: git push origin HEAD:refs/heads/fix/attach-reconnect",
        from: Some("CheckMacOS"),
        why: "not covered by your rules (mode: ask)",
        body: "git push origin HEAD:refs/heads/fix/attach-reconnect",
        choices,
        selected: if step == 1 { 0 } else { 1 },
        back: step == 2,
        pattern: None,
        note: None,
    }));
    s
}

fn question_session(review: bool, id: SessionId) -> Session {
    let mut s = session(id, "Desktop app", "local", "gui-design", AgentState::NeedsYou);
    s.mode = "plan";
    s.blocks = vec![
        user("let's settle how observers connect to an agent"),
        tool("Read", "src/run/serve.rs", "L1-120"),
        Block::Prose(vec![Md::Para(vec![p(
            "Three things are open before the wire bump. I'll ask them one at a time.",
        )])]),
    ];
    s.composer.placeholder = "Message mu — the agent waits for your answer above";
    s.request = Some(if review {
        Request::QuestionsReview(QuestionsReview {
            header: "Desktop app · review your answers",
            answers: vec![
                ("Which transport carries observers?", "The agent's existing socket"),
                ("How does a connection become an observer?", "Role in hello"),
                ("Who may answer an approval?", "Any connection; the first answer wins"),
            ],
        })
    } else {
        Request::Question(Question {
            header: "Desktop app",
            index: 2,
            total: 3,
            context: "The agent accepts one client today; a cockpit needs more.",
            question: "How does a connection become an observer?",
            options: vec![
                QOption {
                    label: "Role in hello",
                    desc: "Explicit; old semantics kept",
                    recommended: true,
                    preview: Some(
                        "{\"hello\": {\n  \"role\": \"observe\",\n  \"attend\": true,\n  \"client\": \"laptop\"\n}}",
                    ),
                    checked: false,
                },
                QOption {
                    label: "Observer by default",
                    desc: "Busy disappears",
                    recommended: false,
                    preview: Some("{\"hello\": {\n  \"client\": \"laptop\",\n  \"control\": false\n}}"),
                    checked: false,
                },
            ],
            kind: QKind::Single,
            free: Some(""),
            skippable: false,
            note: None,
            selected: 0,
        })
    });
    s
}

fn plan_session() -> Session {
    let mut s = session(sid::PLAN, "Gateway sign-in", "local", "feat/gateway-login", AgentState::NeedsYou);
    s.mode = "plan";
    s.blocks = vec![
        user("plan how /login signs in to a gateway provider"),
        tool("Read", "plugins/gateway/src/main.rs", "310 lines"),
        tool("Grep", "Pushed in crates/", "9 matches"),
        Block::Plan("Plan parked: Sign in to gateway providers from /login"),
    ];
    s.composer.placeholder = "Message mu — the agent waits for your answer above";
    s.request = Some(Request::Review(plan_review(false)));
    s
}

/// The gateway sign-in plan as the document review shows it, in the dock or in its own tile.
pub fn plan_review(in_tile: bool) -> DocReview {
    DocReview {
        kind: "Plan",
        title: "Sign in to gateway providers from /login",
        doc: plan_doc(),
        actions: vec![
            ReviewAction { key: "1", label: "Execute", detail: "start implementing in this session" },
            ReviewAction { key: "2", label: "Execute with a fresh context", detail: "compact first" },
            ReviewAction { key: "3", label: "Keep planning", detail: "stay in plan mode" },
            ReviewAction { key: "4", label: "Refine", detail: "type what to change" },
            ReviewAction { key: "5", label: "Park", detail: "save the plan and leave plan mode" },
        ],
        selected: 0,
        models: vec!["sonnet-5", "opus-5", "opus-5 (max)"],
        model: 1,
        in_tile,
        note: None,
    }
}

pub fn plan_doc() -> Vec<Md> {
    vec![
        Md::Heading(1, "Sign in to gateway providers from /login"),
        Md::Para(vec![
            p("The gateway runs the provider's own login. mu shows its "),
            b("notices"),
            p(" and the address it asks you to open, then waits for the code."),
        ]),
        Md::Heading(2, "Steps"),
        Md::List {
            ordered: true,
            items: vec![
                vec![p("Add a "), c("Pushed"), p(" event for sign-in addresses, sent to one connection.")],
                vec![p("Show the address in a dialog with "), b("o"), p(" to open it and "), b("c"), p(" to copy.")],
                vec![p("Store the result in "), c("core/secrets"), p(", namespaced per plugin.")],
                vec![p("Test the flow against a fake gateway that answers after one poll.")],
            ],
        },
        Md::Code {
            lang: "rust",
            lines: vec!["enum Pushed {", "    SignIn { url: String, code: Option<String> },", "}"],
        },
        Md::Heading(2, "Risks"),
        Md::Para(vec![
            p("A second client must not see the first one's address. "),
            i("Per-connection delivery covers it."),
        ]),
    ]
}

fn composer_session() -> Session {
    let mut s = session(sid::COMPOSER, "Attach tests", "local", "gui-design", AgentState::Running);
    s.blocks = vec![
        user("run the attach tests"),
        tool("Read", "tests/agent.rs", "212 lines"),
        Block::Bash(Bash {
            command: "cargo test -p mu --test agent",
            exit: None,
            time: "1m 12s",
            tail: vec!["running 14 tests", "test attach_reconnect ... ok", "test attach_busy ... ok"],
            hidden: 0,
            fold: Fold::Expanded,
        }),
    ];
    s.turn_timer = Some("1m 12s");
    s.queue = vec![
        QueueRow { kind: "steer", text: "also check that the macOS job is green", newest: false },
        QueueRow { kind: "after turn", text: "then open a PR", newest: true },
    ];
    // The `/` menu as it opens for what is typed: `/m` and the commands that start with it.
    s.composer = Composer {
        before: "/m",
        after: "",
        ghost: "",
        placeholder: "",
        image: None,
        slash: Some(SlashMenu {
            entries: vec![
                ("/model", "switch model"),
                ("/mcp", "MCP servers"),
                ("/memory", "memory history"),
                ("/merge", "merge the branch"),
            ],
            selected: 0,
        }),
        ..Default::default()
    };
    s
}

fn design_session() -> Session {
    let mut s = session(sid::DESIGN, "Desktop app design", "local", "gui-design", AgentState::Running);
    s.blocks = vec![
        user("let's work through the design"),
        tool("Read", "docs/remote-contracts.md", "210 lines"),
        tool("Grep", "Busy in crates/", "4 matches"),
        Block::Prose(vec![Md::Para(vec![
            p("The agent serves one client today. I'll write the observer model into "),
            c("docs/design/gui.md"),
            p(", wrapped to the tile's width."),
        ])]),
        Block::Diff(Diff {
            file: "docs/design/gui.md",
            plus: 180,
            minus: 0,
            lines: vec![
                line(1, DiffKind::Add, "# Desktop app: design"),
                line(2, DiffKind::Add, ""),
                line(3, DiffKind::Add, "Status: design only, decided 2026-11-27."),
                line(4, DiffKind::Add, "A native desktop app for mu, with no web engine or runtime."),
            ],
            more: 176,
            fold: Fold::Expanded,
        }),
        Block::Thinking {
            time: "14s",
            text: "Which of the open questions blocks the wire bump?",
            live: true,
            fold: Fold::Folded,
        },
    ];
    s.turn_timer = Some("2m 03s");
    s.context.used = 410_000;
    s.git = Git { dirty: 3, staged: 1, untracked: 1 };
    s.cost = "$3.10";
    s
}

fn flaky_session() -> Session {
    let mut s = session(sid::FLAKY, "Fix flaky attach test", "devbox", "fix/attach", AgentState::NeedsYou);
    s.mode = "ask";
    s.model = "sonnet-5";
    s.cost = "$1.20";
    s.context.used = 220_000;
    s.composer.placeholder = "Message mu — the agent waits for your answer above";
    s.blocks = vec![
        user("the attach test is flaky on CI, find out why"),
        tool("Grep", "attach_busy in tests/", "3 matches"),
        Block::Bash(Bash {
            command: "cargo test -p mu --test agent -- --test-threads=1 attach_busy",
            exit: Some(1),
            time: "9s",
            tail: vec!["thread 'attach_busy' panicked at tests/agent.rs:88:", "expected Busy, got Ok(Hello)"],
            hidden: 0,
            fold: Fold::Expanded,
        }),
    ];
    s.request = Some(Request::Approval(Approval {
        title: "bash: cargo test -p mu --test agent -- --repeat 50",
        from: None,
        why: "not covered by your rules (mode: ask)",
        body: "cargo test -p mu --test agent -- --repeat 50",
        choices: vec![
            Choice { key: "1", label: "Yes, just this once", detail: "" },
            Choice { key: "2", label: "For cargo test", detail: "cargo test *" },
            Choice { key: "3", label: "No", detail: "" },
        ],
        selected: 0,
        back: false,
        pattern: None,
        note: None,
    }));
    s
}

fn deploy_session() -> Session {
    let mut s = session(sid::DEPLOY, "Deploy pod adapter", "test-cluster", "pod-adapter", AgentState::NeedsYou);
    s.mode = "ask";
    s.cost = "$0.41";
    s.context.used = 180_000;
    s.blocks = vec![
        user("deploy the pod adapter to the test cluster"),
        tool("Read", "plugins/remote/adapters/pod.sh", "88 lines"),
        Block::Bash(Bash {
            command: "kubectl rollout status deploy/mu-adapter",
            exit: Some(0),
            time: "7s",
            tail: vec!["deployment \"mu-adapter\" successfully rolled out"],
            hidden: 0,
            fold: Fold::Expanded,
        }),
    ];
    s.request = Some(Request::Approval(Approval {
        title: "bash: kubectl delete pod mu-adapter-0",
        from: None,
        why: "not covered by your rules (mode: ask)",
        body: "kubectl delete pod mu-adapter-0 --namespace mu",
        choices: vec![
            Choice { key: "1", label: "Yes, just this once", detail: "" },
            Choice { key: "2", label: "For kubectl delete", detail: "kubectl delete *" },
            Choice { key: "3", label: "No", detail: "" },
        ],
        selected: 0,
        back: false,
        pattern: None,
        note: None,
    }));
    s
}

fn agent(
    state: AgentState,
    title: &'static str,
    kind: &'static str,
    host: &'static str,
    branch: &'static str,
    attached: &'static str,
    ran: &'static str,
    cost: &'static str,
) -> AgentRow {
    AgentRow { state, title, kind, host, branch, attached, ran, cost, current: false, subs: vec![] }
}

fn entry(kind: EntryKind, label: &'static str, detail: &'static str, key: &'static str) -> PaletteEntry {
    PaletteEntry { kind, label, detail, key, state: None }
}

fn agent_entry(state: AgentState, label: &'static str, detail: &'static str) -> PaletteEntry {
    PaletteEntry { kind: EntryKind::Agent, label, detail, key: "", state: Some(state) }
}

fn review_data() -> ReviewData {
    use DiffKind::*;
    ReviewData {
        scope: "Branch since main",
        plus: 245,
        minus: 13,
        files: vec![
            ReviewFile {
                path: "docs/design/gui.md",
                plus: 180,
                minus: 0,
                expanded: true,
                lines: vec![
                    line(1, Add, "# Desktop app: design"),
                    line(2, Add, ""),
                    line(3, Add, "Status: design only, decided 2026-11-27."),
                    line(4, Add, "A native desktop app for mu, with no web engine."),
                    line(5, Add, "## Scope and relation to the TUI"),
                ],
            },
            ReviewFile {
                path: "docs/README.md",
                plus: 1,
                minus: 1,
                expanded: false,
                lines: vec![
                    line(12, Del, "- [Remote execution](remote.md)"),
                    line(12, Add, "- [Remote execution](remote.md), [Desktop app](design/gui.md)"),
                ],
            },
            ReviewFile { path: "docs/design/gui-wireframes.md", plus: 64, minus: 12, expanded: false, lines: vec![] },
        ],
    }
}

/// The app with no agents and no sessions: the first window's agent list.
pub fn empty() -> Data {
    Data {
        sessions: vec![],
        needs_you: vec![],
        groups: vec![],
        jobs: vec![],
        job_selected: 0,
        review: ReviewData { scope: "", plus: 0, minus: 0, files: vec![] },
        palette: PaletteData { query: "", entries: vec![], agents: vec![], layouts: vec![] },
        status: StatusData { profile: "μ private", running: 0, need_you: 0, today: "", remotes: vec![] },
        files: vec![],
        outline: vec![],
        choices: chip_choices(),
    }
}

fn files_data() -> Vec<FilesData> {
    use FileState::*;
    vec![
        FilesData {
            session: sid::DESIGN,
            recent: vec![
                FileRow { path: "docs/design/gui.md", state: Edited, age: "2m" },
                FileRow { path: "docs/remote-contracts.md", state: Read, age: "6m" },
                FileRow { path: "docs/design/gui-wireframes.md", state: Read, age: "9m" },
                FileRow { path: "crates/mu-tui/src/keymap/jobs.rs", state: Mentioned, age: "" },
            ],
        },
        FilesData {
            session: sid::REST,
            recent: vec![
                FileRow { path: "src/run/serve.rs", state: Edited, age: "14m" },
                FileRow { path: "src/run/attach.rs", state: Read, age: "15m" },
                FileRow { path: "tests/agent.rs", state: Edited, age: "16m" },
            ],
        },
        FilesData {
            session: sid::PLAN,
            recent: vec![
                FileRow { path: "plugins/gateway/src/main.rs", state: Read, age: "3m" },
                FileRow { path: "core/secrets", state: Mentioned, age: "" },
            ],
        },
    ]
}

fn outline() -> Vec<OutlineRow> {
    let r = |depth, name, dir| OutlineRow { depth, name, dir };
    vec![
        r(0, "crates", true),
        r(1, "mu-base", true),
        r(1, "mu-tui", true),
        r(2, "src", true),
        r(0, "docs", true),
        r(1, "design", true),
        r(2, "gui-decisions.md", false),
        r(2, "gui-sketch.md", false),
        r(2, "gui-wireframes.md", false),
        r(1, "remote-contracts.md", false),
        r(0, "sketch", true),
        r(1, "gui", true),
        r(0, "Cargo.toml", false),
        r(0, "README.md", false),
    ]
}

fn chip_choices() -> ChipChoices {
    ChipChoices {
        models: vec!["@smol", "@slow", "sonnet-5", "opus-5", "gpt-5.2", "llama-4"],
        roles: 2,
        thinking: vec!["off", "low", "medium", "high", "xhigh", "max"],
        modes: vec!["ask", "edits", "yolo"],
    }
}

pub fn build() -> Data {
    let mut sessions = vec![
        design_session(),
        flaky_session(),
        {
            let mut s = session(sid::REST, "Attach reconnect", "local", "fix/attach-reconnect", AgentState::Idle);
            s.blocks = rest_blocks();
            s.cost = "$0.84";
            // Typed text with the prediction after it, and an attached image.
            s.composer = Composer {
                before: "run the attach tests again",
                after: "",
                ghost: " on both platforms and push",
                placeholder: "",
                image: Some(("screenshot.png", "212 KB")),
                slash: None,
                ..Default::default()
            };
            s
        },
        {
            let mut s = session(sid::STREAM, "Why Busy?", "local", "fix/attach-reconnect", AgentState::Running);
            s.blocks = stream_blocks();
            s.new_output = true;
            s.turn_timer = Some("38s");
            s.context.used = 760_000;
            s.git = Git { dirty: 2, staged: 0, untracked: 0 };
            s
        },
        approval_session(1, sid::APPROVAL),
        approval_session(2, sid::APPROVAL_SCOPE),
        question_session(false, sid::QUESTIONS),
        question_session(true, sid::QUESTIONS_REVIEW),
        plan_session(),
        composer_session(),
        deploy_session(),
    ];
    for (n, s) in sessions.iter().enumerate() {
        debug_assert_eq!(n, s.id);
    }
    sessions.extend(crate::scenes::sessions());
    // A request is answered somewhere else: the dock closes and leaves one line.
    sessions[sid::REST].blocks.push(Block::Answered("Ran once · answered on devbox"));

    let mut design_row =
        agent(AgentState::Running, "Desktop app design", "tui", "here", "gui-design", "—", "2h", "$3.10");
    design_row.current = true;
    design_row.subs =
        vec![agent(AgentState::Running, "ReviewDiff", "subagent", "here", "gui-design", "—", "1m", "$0.22")];

    let needs_you = vec![
        agent(AgentState::NeedsYou, "Deploy pod adapter", "agent", "test-cluster", "pod-adapter", "—", "4m", "$0.41"),
        agent(AgentState::NeedsYou, "Fix flaky attach test", "agent", "devbox", "fix/attach", "laptop", "12m", "$1.20"),
    ];
    let groups = vec![
        AgentGroup {
            name: "~/code/private/mu",
            rows: vec![
                design_row,
                agent(AgentState::Idle, "Bump omp to 0.46", "agent", "here", "maint/omp", "—", "3h", "$0.20"),
                agent(AgentState::Finished, "Release notes", "print", "here", "main", "—", "1d", "$0.08"),
            ],
            recent: vec![
                RecentRow { title: "Attach reconnect fix", age: "2d", cost: "$0.84" },
                RecentRow { title: "Pod adapter test", age: "4d", cost: "$0.51" },
            ],
        },
        AgentGroup {
            name: "~/code/private/brewery",
            rows: vec![
                agent(AgentState::Idle, "Formula audit", "agent", "build-pod-3", "main", "—", "2d", "$0.30"),
                agent(AgentState::Failed, "Bottle upload", "agent", "build-pod-3", "main", "—", "3d", "$0.12"),
            ],
            recent: vec![],
        },
    ];

    let jobs = vec![
        JobRow {
            state: JobState::Running,
            name: "ReviewDiff",
            agent: "scout",
            tools: 14,
            elapsed: "1m 12s",
            cost: "$0.22",
            last: "Read src/run/serve.rs",
            task: "Review the diff of the branch against main and report only real problems.",
            ports: vec![],
            output: vec![
                "Reading the changed files",
                "Checking take_over() against the contract",
                "Looking at the new test",
            ],
            changes: None,
            applied: false,
        },
        JobRow {
            state: JobState::Running,
            name: "cargo test --workspace",
            agent: "bash",
            tools: 0,
            elapsed: "3m 40s",
            cost: "—",
            last: "test result: ok. 211 passed",
            task: "cargo test --workspace",
            ports: vec![],
            output: vec!["     Running unittests src/lib.rs", "test result: ok. 211 passed; 0 failed"],
            changes: None,
            applied: false,
        },
        JobRow {
            state: JobState::Done,
            name: "CheckMacOS",
            agent: "task",
            tools: 31,
            elapsed: "3m 40s",
            cost: "$0.38",
            last: "Builds and passes on the Mac",
            task: "Build and test the branch on the Mac and report the result.",
            ports: vec![],
            output: vec!["Built mu in 2m 1s", "Attach tests: 14 passed"],
            changes: None,
            applied: false,
        },
        JobRow {
            state: JobState::Failed,
            name: "AuditLicenses",
            agent: "scout",
            tools: 6,
            elapsed: "52s",
            cost: "$0.04",
            last: "Error: provider overloaded",
            task: "List dependencies whose licence changed since the last release.",
            ports: vec![],
            output: vec!["Reading Cargo.lock", "provider: 529 overloaded_error"],
            changes: None,
            applied: false,
        },
        JobRow {
            state: JobState::Cancelled,
            name: "sleep 600",
            agent: "bash",
            tools: 0,
            elapsed: "2m 8s",
            cost: "—",
            last: "cancelled",
            task: "sleep 600",
            output: vec![],
            ports: vec![],
            changes: None,
            applied: false,
        },
        JobRow {
            state: JobState::Running,
            name: "vite dev",
            agent: "bash",
            tools: 0,
            elapsed: "2m 40s",
            cost: "—",
            last: "ready in 412 ms",
            task: "npm run dev",
            output: vec!["  VITE v7.0.0  ready in 412 ms", "  ➜  Local:   http://localhost:5173/"],
            ports: vec![3000, 5173],
            changes: None,
            applied: false,
        },
        JobRow {
            state: JobState::Done,
            name: "Tidy gui notes",
            agent: "task",
            tools: 9,
            elapsed: "2m 4s",
            cost: "$0.19",
            last: "Edited 1 file",
            task: "Tighten the wording of the GUI design notes, without changing a decision.",
            ports: vec![],
            output: vec!["Read docs/design/gui-decisions.md", "Edited docs/design/gui-sketch.md"],
            changes: Some(Diff {
                file: "docs/design/gui-sketch.md",
                plus: 2,
                minus: 1,
                lines: vec![
                    line(41, DiffKind::Del, "Status: built, and its look is settled as it draws it at `b3da1ef`."),
                    line(41, DiffKind::Add, "Status: built; its look is settled as drawn at `b3da1ef`."),
                    line(42, DiffKind::Add, "The chip pickers are sketched in the workspace scenes."),
                ],
                more: 0,
                fold: Fold::Expanded,
            }),
            applied: false,
        },
    ];

    let palette = PaletteData {
        query: "tile spl",
        layouts: vec![("review", "3 tiles"), ("cockpit", "agent list and 2 tiles"), ("tiles", "2 tiles, no bars")],
        entries: vec![
            entry(EntryKind::Action, "Tile: split right", "", "C-x 3"),
            entry(EntryKind::Action, "Tile: split down", "", "C-x 2"),
            entry(EntryKind::Action, "Tile: split (spiral)", "", "C-x RET"),
            entry(EntryKind::Command, "/compact", "compact the conversation", ""),
            agent_entry(AgentState::NeedsYou, "Agent: Deploy pod adapter", "test-cluster"),
            entry(EntryKind::Layout, "Layout: review", "3 tiles", ""),
            entry(EntryKind::View, "View: jobs", "open in the focused tile", "C-x v"),
        ],
        agents: vec![
            agent_entry(AgentState::Running, "Desktop app design", "here · 2m"),
            agent_entry(AgentState::NeedsYou, "Deploy pod adapter", "test-cluster"),
            agent_entry(AgentState::NeedsYou, "Fix flaky attach test", "devbox"),
            agent_entry(AgentState::Idle, "Bump omp to 0.46", "here · 3h"),
            agent_entry(AgentState::Finished, "Release notes", "here · 1d"),
            agent_entry(AgentState::Idle, "Formula audit", "build-pod-3 · 2d"),
            entry(EntryKind::Agent, "Attach reconnect fix", "ended 2d ago", ""),
        ],
    };

    Data {
        sessions,
        needs_you,
        groups,
        jobs,
        job_selected: 0,
        review: review_data(),
        palette,
        files: files_data(),
        outline: outline(),
        choices: chip_choices(),
        status: StatusData {
            profile: "μ private",
            running: 3,
            need_you: 2,
            today: "$4.79",
            remotes: vec![("test-cluster", true), ("devbox", true)],
        },
    }
}
