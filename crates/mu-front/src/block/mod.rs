//! Semantic transcript blocks: what a transcript entry says, with no width, no colour and no
//! terminal in it. A UI lays a block out for its own width (`LayoutCx`); a block serialises, so
//! what a layout takes can be stored and compared.
//!
//! A tool result is a short list of `ToolBlock`s: usually a `Header`, then what the tool shows
//! under it. `Plan` and `Todo` add to the header's row; `Diff` and a foreground `Bash` stand in
//! for the header and draw their own card.
pub mod kind;
pub mod layout;
pub mod parts;
pub mod present;

use mu_base::chart::Chart;
use mu_base::diagram::Diagram;
use mu_base::events::{JobKind, SubagentState, SubagentStatus};
use mu_base::todo::Phase;
use mu_base::tool::{ToolMeta, ToolOutput};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use crate::text::markdown::Markdown;
pub use kind::ToolKind;
use parts::{Fact, exit_fact, job_secs};

/// How a card is framed: running, finished well, or failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tone {
    Pending,
    Success,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NoticeTone {
    Info,
    Error,
}

/// Names a retained entry for as long as its view lives; ids restart when the view does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct BlockId(pub u64);

/// Who made an entry: the agent's events, or the client itself (a notice of its own).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Origin {
    Agent,
    Client,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    Open,
    Closed,
}

/// Identities later facts find their entry by.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Key {
    Call(String),
    Job(String),
    Request(u64),
    /// The compaction in progress.
    Compaction,
    /// The session's todo list.
    Todo,
}

/// A context compaction: running, then what it came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Compaction {
    Running,
    Done { before: u64, after: u64 },
}

/// Whether a block shows all of itself or its short form.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fold {
    #[default]
    Folded,
    Expanded,
}

impl Fold {
    pub fn expanded(self) -> bool {
        self == Fold::Expanded
    }
}

impl From<bool> for Fold {
    fn from(expanded: bool) -> Fold {
        if expanded { Fold::Expanded } else { Fold::Folded }
    }
}

/// Most lines of a running call's output the view keeps; past it the oldest go.
pub const LIVE_CAP: usize = 2000;

/// A running call's output so far: whole lines, and the text after the last newline.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LiveOutput {
    pub lines: VecDeque<String>,
    pub partial: String,
}

impl LiveOutput {
    pub fn push(&mut self, chunk: &str) {
        self.partial.push_str(chunk);
        while let Some(i) = self.partial.find('\n') {
            let line: String = self.partial.drain(..=i).collect();
            self.lines.push_back(line.trim_end_matches(['\n', '\r']).to_string());
            if self.lines.len() > LIVE_CAP {
                self.lines.pop_front();
            }
        }
    }

    pub(crate) fn push_bounded(&mut self, chunk: &str, cap: usize) {
        let end = chunk.floor_char_boundary(cap.saturating_sub(self.weight()).min(chunk.len()));
        self.push(&chunk[..end]);
    }

    fn weight(&self) -> usize {
        self.lines.iter().map(|s| s.len() + 1).sum::<usize>() + self.partial.len()
    }

    pub(crate) fn text(&self) -> String {
        let mut text = String::new();
        for line in &self.lines {
            text.push_str(line);
            text.push('\n');
        }
        text.push_str(&self.partial);
        text
    }

    /// The newest `n` rows, the unfinished line last.
    pub fn tail(&self, n: usize) -> Vec<String> {
        let all = self.lines.len() + usize::from(!self.partial.is_empty());
        let skip = all.saturating_sub(n);
        self.lines
            .iter()
            .map(String::as_str)
            .chain((!self.partial.is_empty()).then_some(self.partial.as_str()))
            .skip(skip)
            .map(str::to_string)
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CallState {
    /// The arguments are still arriving, or the call is not executing yet.
    Streaming,
    Running,
}

/// A tool call that has not ended: its arguments so far and its output so far. `ToolEnd` replaces
/// it with the call's result blocks.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Call {
    pub id: String,
    pub name: String,
    pub args: Value,
    /// The agent runs its own built-in tool of this name.
    pub builtin: bool,
    /// What the arguments so far say the call is.
    pub kind: ToolKind,
    pub state: CallState,
    /// When the call began executing, for its elapsed time.
    #[serde(skip, default = "Instant::now")]
    pub started: Instant,
    pub live: LiveOutput,
}

impl Call {
    /// The block a layout draws for the call as it stands, with the last `tail` lines of its output.
    pub fn live_block(&self, tail: usize) -> ToolBlock {
        match self.state {
            CallState::Streaming => ToolBlock::Streaming { name: self.name.clone(), args: self.args.clone() },
            CallState::Running => ToolBlock::Running {
                name: self.name.clone(),
                args: self.args.clone(),
                tail: self.live.tail(tail),
                elapsed: self.started.elapsed().as_secs(),
            },
        }
    }
}

/// A block the view keeps: closed ones stay, so a UI can lay them out again at another width.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub id: BlockId,
    pub origin: Origin,
    pub state: State,
    pub key: Option<Key>,
    pub fold: Fold,
    pub block: Block,
    /// The agent's working directory when this prose was received, if known.
    #[serde(skip)]
    pub source_cwd: Option<std::path::PathBuf>,
    /// Bumped whenever the block's content or fold changes, so a cache of its layout can tell.
    pub generation: u64,
}

/// An image a block shows: what it is and how big, and where its bytes are.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ImageRef {
    pub mime: String,
    pub bytes: u64,
    /// A blob reference in this machine's store, or empty while the bytes are not held.
    pub data: String,
    /// The hash of the blob on the agent's host, to ask it for the bytes (`image_bytes`).
    pub blob: String,
}

impl ImageRef {
    /// The reference an image on the wire makes. Its size is read from `home`'s blob store when the image
    /// does not say.
    pub fn of(home: &mu_common::paths::Home, img: &mu_base::message::Image) -> ImageRef {
        let meta = mu_base::image::metadata_in(home, img);
        ImageRef {
            mime: img.mime_type.clone(),
            bytes: if img.bytes > 0 { img.bytes } else { meta.bytes },
            data: img.data.clone(),
            blob: if img.blob.is_empty() { meta.blob } else { img.blob.clone() },
        }
    }

    pub(crate) fn weight(&self) -> usize {
        size_of::<Self>() + self.mime.len() + self.data.len() + self.blob.len()
    }

    /// Whether the bytes are held here.
    pub fn held(&self) -> bool {
        !self.data.is_empty()
    }

    /// `image/png, 1.2 KB`.
    pub fn label(&self) -> String {
        format!("{}, {}", self.mime, crate::units::format_bytes(self.bytes))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Block {
    UserPrompt {
        text: String,
        /// The slash command `text` was expanded from, as typed.
        #[serde(default)]
        command: Option<String>,
        #[serde(default)]
        images: Vec<ImageRef>,
    },
    /// `linked`: markdown links and bare URLs carry hyperlinks.
    Prose {
        md: Markdown,
        linked: bool,
    },
    Thinking {
        md: Markdown,
        secs: Option<u64>,
    },
    Notice {
        text: String,
        tone: NoticeTone,
    },
    /// The turn began without user input. A terminal draws nothing for it.
    Woken {
        jobs: bool,
        notify: bool,
    },
    /// The backoff announced when a model request failed.
    Retry {
        attempt: u32,
        max: u32,
        reason: String,
        delay: Duration,
    },
    Compaction(Compaction),
    /// The session's todo list, one entry that is updated in place and never closes. The terminal
    /// prints the todo tool's card and shows the list above its composer instead.
    Todo {
        phases: Vec<Phase>,
    },
    /// A plan was saved to the store without being approved.
    ParkedPlan {
        id: String,
        path: PathBuf,
    },
    Error {
        text: String,
    },
    /// The usage line under a reply.
    Usage {
        text: String,
    },
    /// A question or approval was answered: `answered on <host>: <answer>`.
    Answered {
        approval: bool,
        summary: String,
        host: String,
        answer: String,
    },
    Tool(ToolBlock),
    /// A tool call in progress.
    Call(Call),
    /// A finished tool call: its facts, and the blocks a terminal draws for them.
    Result {
        kind: ToolKind,
        blocks: Vec<ToolBlock>,
        /// Images the tool returned (a `read` of a picture).
        #[serde(default)]
        images: Vec<ImageRef>,
    },
    Job(JobBlock),
    /// A live pty, drawn from the terminal model.
    Terminal {
        id: String,
    },
}

impl Block {
    /// A successful result the model means the user to see, not folded work.
    pub fn inline_tool(&self) -> Option<&ToolBlock> {
        let blocks = match self {
            Self::Result { blocks, .. } => blocks.as_slice(),
            Self::Tool(block) => std::slice::from_ref(block),
            _ => return None,
        };
        blocks
            .iter()
            .find(|block| matches!(block, ToolBlock::Chart(_) | ToolBlock::Diagram(_) | ToolBlock::Presented(_)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiffKind {
    Edit,
    Write,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Counted {
    Matches,
    Files,
}

impl Counted {
    pub fn label(self) -> &'static str {
        match self {
            Counted::Matches => "matches",
            Counted::Files => "files",
        }
    }
}

/// One question of an answered `ask`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AskQ {
    pub header: Option<String>,
    pub question: String,
    pub context: Option<String>,
}

impl AskQ {
    /// The question as shown: `header: question`.
    pub fn title(&self) -> String {
        match &self.header {
            Some(h) => format!("{h}: {}", self.question),
            None => self.question.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ToolBlock {
    /// `● Name target`. `failed`: the call's result is an error.
    Header {
        name: String,
        args: Value,
        meta: Option<ToolMeta>,
        failed: bool,
    },
    Bash {
        command: String,
        output: Vec<String>,
        tone: Tone,
        facts: Vec<Fact>,
        timeout: Option<f64>,
    },
    /// The call only started the background job `id`; its result comes as a job block.
    BashBackground {
        id: String,
    },
    Diff {
        path: String,
        lang: String,
        diff: String,
        kind: DiffKind,
    },
    /// A plan written to a file: the header says how long it is.
    Plan {
        lines: usize,
    },
    Read {
        lines: usize,
    },
    Image {
        mime: String,
        bytes: u64,
    },
    Count {
        what: Counted,
        n: usize,
    },
    Review {
        md: String,
        needs_fixes: bool,
    },
    Ask {
        questions: Vec<AskQ>,
        answers: Vec<Option<String>>,
    },
    Chart(Chart),
    Diagram(Diagram),
    Presented(mu_base::present::Presented),
    /// The checklist; only phases with tasks.
    Todo {
        phases: Vec<Phase>,
    },
    /// Plain result rows; `heading`: lines starting `## ` stand out.
    Text {
        text: String,
        heading: bool,
    },
    Error {
        text: String,
    },
    /// A call whose arguments are still arriving.
    Streaming {
        name: String,
        args: Value,
    },
    /// A call that is executing; `tail` is the newest output of a bash call.
    Running {
        name: String,
        args: Value,
        tail: Vec<String>,
        elapsed: u64,
    },
    /// A bash call in an embedded terminal: its screen rows and the cursor in them.
    Pty {
        args: Value,
        rows: Vec<String>,
        cursor: (usize, usize),
        elapsed: u64,
        waiting: bool,
    },
}

/// What a finished subagent's session cost, once it has been read.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum CostState {
    Pending,
    Known(f64),
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum JobBlock {
    /// A finished bash job: its command, its output and a footer with its run time and how it ended.
    BashResult { command: String, output: Vec<String>, tone: Tone, facts: Vec<Fact> },
    Row {
        name: String,
        state: SubagentState,
        kind: JobKind,
        /// How long a bash job has run (a subagent's row shows tools instead).
        secs: f64,
        model: Option<String>,
        tools: u32,
        /// Cumulative tokens across the job's model requests.
        #[serde(default)]
        tokens: Option<u64>,
        /// Input tokens, including cache reads and writes, for the latest request.
        #[serde(default)]
        context: Option<u64>,
        /// What the job's session has spent.
        cost: CostState,
        last: String,
        /// The tool call that started the job.
        call: Option<String>,
        /// A subagent's result, first line.
        result_line: Option<String>,
    },
    /// The rows under an expanded job: its task lines, agent, run time, directory, the full last
    /// activity (a subagent's) and the newest output (a bash job's).
    Details {
        task: Vec<String>,
        agent: String,
        secs: f64,
        cwd: String,
        last: Option<String>,
        output_tail: Option<Vec<String>>,
    },
}

fn lines_of(text: &str) -> Vec<String> {
    text.lines().map(str::to_string).collect()
}

impl Block {
    pub fn prose(src: impl Into<String>, linked: bool) -> Block {
        Block::Prose { md: Markdown::new(src), linked }
    }

    /// A chunk of assistant text that follows chunks which defined `refs` (`Markdown::with_refs`).
    pub fn prose_after(src: impl Into<String>, refs: &str, linked: bool) -> Block {
        Block::Prose { md: Markdown::with_refs(src, refs), linked }
    }

    pub fn thinking(src: impl Into<String>, secs: Option<u64>) -> Block {
        Block::Thinking { md: Markdown::new(src), secs }
    }
}

/// What a block with no text of its own is counted as.
const BASE_WEIGHT: usize = 256;

fn lines_weight(lines: &[String]) -> usize {
    lines.iter().map(|l| l.len() + 1).sum()
}

pub(crate) fn args_weight(args: &Value) -> usize {
    size_of::<Value>()
        + match args {
            Value::String(s) => s.len(),
            Value::Array(values) => values.iter().map(args_weight).sum(),
            Value::Object(fields) => fields.iter().map(|(k, v)| size_of::<String>() + k.len() + args_weight(v)).sum(),
            _ => 0,
        }
}

impl ToolBlock {
    /// About how many bytes of raw text the block holds (`Block::weight`).
    fn weight(&self) -> usize {
        BASE_WEIGHT
            + match self {
                ToolBlock::Bash { command, output, .. } => command.len() + lines_weight(output),
                ToolBlock::Diff { path, diff, .. } => path.len() + diff.len(),
                ToolBlock::Review { md, .. } => md.len(),
                ToolBlock::Text { text, .. } | ToolBlock::Error { text } => text.len(),
                ToolBlock::Header { args, .. } | ToolBlock::Streaming { args, .. } => args.to_string().len(),
                _ => 0,
            }
    }
}

impl Block {
    /// Estimate of retained payload bytes for the transcript's window budget.
    pub fn weight(&self) -> usize {
        BASE_WEIGHT
            + match self {
                Block::UserPrompt { text, command, images } => {
                    text.len()
                        + command.as_ref().map_or(0, String::len)
                        + images.iter().map(ImageRef::weight).sum::<usize>()
                }
                Block::Prose { md, .. } | Block::Thinking { md, .. } => md.src.len(),
                Block::Notice { text, .. } | Block::Error { text } | Block::Usage { text } => text.len(),
                Block::Tool(b) => b.weight(),
                Block::Call(c) => c.id.len() + c.name.len() + args_weight(&c.args) + c.live.weight(),
                Block::Result { blocks, images, .. } => {
                    blocks.iter().map(ToolBlock::weight).sum::<usize>()
                        + images.iter().map(ImageRef::weight).sum::<usize>()
                }
                Block::Job(JobBlock::BashResult { command, output, .. }) => command.len() + lines_weight(output),
                _ => 0,
            }
    }
}

impl ToolBlock {
    /// The blocks of one finished tool call, as the terminal draws them.
    pub fn result(name: &str, args: &Value, out: &ToolOutput) -> Vec<ToolBlock> {
        let kind = ToolKind::from_call(name, true, args).from_result(args, out);
        kind.blocks(name, args, out)
    }
}

impl JobBlock {
    /// The result of a finished `bash` job; `out` is its newest output.
    pub fn bash_result(r: &SubagentStatus, out: Option<&str>, now: SystemTime) -> JobBlock {
        let mut facts = vec![Fact::Wall(job_secs(r, now))];
        facts.extend(exit_fact(r.note.as_deref()));
        JobBlock::BashResult {
            command: r.task.clone(),
            output: lines_of(out.unwrap_or("")),
            tone: if r.state == SubagentState::Failed { Tone::Error } else { Tone::Success },
            facts,
        }
    }

    /// A job's row; `cost` says what its session has spent. Nothing spent reads as unknown.
    pub fn row(r: &SubagentStatus, now: SystemTime, cost: Option<f64>) -> JobBlock {
        let cost = cost.filter(|c| *c > 0.0).map_or(CostState::Unknown, CostState::Known);
        Self::with_cost(r, now, cost)
    }

    /// A finished subagent's row while its session's cost is being read.
    pub fn pending_row(r: &SubagentStatus, now: SystemTime) -> JobBlock {
        Self::with_cost(r, now, CostState::Pending)
    }

    fn with_cost(r: &SubagentStatus, now: SystemTime, cost: CostState) -> JobBlock {
        JobBlock::Row {
            name: r.name.clone(),
            state: r.state.clone(),
            kind: r.kind,
            secs: job_secs(r, now),
            model: r.model.clone(),
            tools: r.tools,
            tokens: None,
            context: None,
            cost,
            last: r.last.clone(),
            call: r.call.clone(),
            result_line: r.result_line.clone(),
        }
    }

    pub(crate) fn with_usage(mut self, tokens: Option<u64>, context: Option<u64>) -> Self {
        if let JobBlock::Row { tokens: row_tokens, context: row_context, .. } = &mut self {
            *row_tokens = tokens;
            *row_context = context;
        }
        self
    }

    /// The rows under a job: `tail` is how many of a bash job's newest output lines it keeps.
    pub fn details(r: &SubagentStatus, now: SystemTime, out: Option<&str>, tail: usize) -> JobBlock {
        JobBlock::Details {
            task: r.task.lines().filter(|t| !t.is_empty()).map(str::to_string).collect(),
            agent: r.agent.clone(),
            secs: job_secs(r, now),
            cwd: r.cwd.display().to_string(),
            last: (r.kind == JobKind::Subagent && !r.last.is_empty()).then(|| r.last.clone()),
            output_tail: out.map(|out| {
                let lines = lines_of(out);
                lines[lines.len().saturating_sub(tail)..].to_vec()
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_base::tool::{BashMeta, FileMeta};
    use serde_json::json;
    use std::time::Duration;

    fn roundtrip<T: Serialize + for<'de> Deserialize<'de> + PartialEq + std::fmt::Debug>(v: &T) {
        let back: T = serde_json::from_str(&serde_json::to_string(v).unwrap()).unwrap();
        assert_eq!(&back, v);
    }

    fn file(path: &str, plan: bool, text: &str) -> ToolOutput {
        let mut o = ToolOutput::ok(text);
        o.meta = Some(ToolMeta::File(FileMeta { path: path.into(), plan, ..Default::default() }));
        o
    }

    fn bash(text: &str, meta: BashMeta) -> ToolOutput {
        let mut o = ToolOutput::ok(text);
        o.meta = Some(ToolMeta::Bash(meta));
        o
    }

    #[test]
    fn a_foreground_bash_call_is_one_card_without_a_header() {
        let out = bash(
            "one\ntwo\n\n\nWall time: 2.0 seconds",
            BashMeta { output_end: 10, exit_code: Some(3), wall_secs: Some(2.0), ..Default::default() },
        );
        let args = json!({"command": "seq 2", "timeout": 60});
        let got = ToolBlock::result("bash", &args, &out);
        assert_eq!(
            got,
            [ToolBlock::Bash {
                command: "seq 2".into(),
                output: vec!["one".into(), "two".into()],
                tone: Tone::Error,
                facts: vec![Fact::Wall(2.0), Fact::Exit(3)],
                timeout: Some(60.0),
            }]
        );
        got.iter().for_each(roundtrip);
    }

    #[test]
    fn a_background_bash_call_is_a_header_and_the_job_it_started() {
        let out = bash("", BashMeta { background: Some("b1".into()), ..Default::default() });
        let got = ToolBlock::result("bash", &json!({"command": "sleep 9"}), &out);
        assert!(matches!(&got[0], ToolBlock::Header { name, failed: false, .. } if name == "bash"));
        assert_eq!(got[1], ToolBlock::BashBackground { id: "b1".into() });
    }

    #[test]
    fn an_error_is_a_failed_header_and_its_text() {
        let got = ToolBlock::result("read", &json!({"path": "x"}), &ToolOutput::err("no such file"));
        assert!(matches!(&got[0], ToolBlock::Header { failed: true, .. }));
        assert_eq!(got[1], ToolBlock::Error { text: "no such file".into() });
    }

    #[test]
    fn what_a_tool_shows_under_its_header() {
        let r = |name: &str, args: Value, out: &ToolOutput| ToolBlock::result(name, &args, out).pop().unwrap();
        assert_eq!(
            r("write", json!({"content": "a\nb\nc"}), &file("PLAN.md", true, "ok")),
            ToolBlock::Plan { lines: 3 }
        );
        let mut edit = file("src/a.rs", false, "ok");
        edit.display = Some("-1|a\n+1|b".into());
        let got = ToolBlock::result("edit", &json!({}), &edit);
        assert_eq!(
            got,
            [ToolBlock::Diff {
                path: "src/a.rs".into(),
                lang: "rs".into(),
                diff: "-1|a\n+1|b".into(),
                kind: DiffKind::Edit
            }],
            "a diff stands in for the header"
        );
        assert_eq!(r("read", json!({}), &ToolOutput::ok("path\na\nb")), ToolBlock::Read { lines: 2 });
        assert_eq!(
            r("read", json!({}), &ToolOutput::ok("Image: x.png (image/png, 16 bytes)")),
            ToolBlock::Image { mime: "image/png".into(), bytes: 16 }
        );
        assert_eq!(
            r("read", json!({}), &ToolOutput::ok("Image: x.png (odd)")),
            ToolBlock::Text { text: "image (odd)".into(), heading: false }
        );
        assert_eq!(r("grep", json!({}), &ToolOutput::ok("a\nb")), ToolBlock::Count { what: Counted::Matches, n: 2 });
        assert_eq!(r("glob", json!({}), &ToolOutput::ok("a")), ToolBlock::Count { what: Counted::Files, n: 1 });
        assert_eq!(
            r("review", json!({}), &ToolOutput::ok("## Review: NEEDS FIXES\n- x")),
            ToolBlock::Review { md: "## Review: NEEDS FIXES\n- x".into(), needs_fixes: true }
        );
        assert_eq!(
            r("task", json!({}), &ToolOutput::ok("## A")),
            ToolBlock::Text { text: "## A".into(), heading: true }
        );
        assert_eq!(
            r("chart", json!({"kind": "nope"}), &ToolOutput::ok("bad")),
            ToolBlock::Text { text: "bad".into(), heading: false },
            "a chart that does not parse shows its text"
        );
        let chart = json!({"kind": "spark", "values": [1.0, 2.0, 3.0]});
        assert!(matches!(r("chart", chart, &ToolOutput::ok("")), ToolBlock::Chart(_)));
    }

    #[test]
    fn an_answered_ask_pairs_each_question_with_its_answer() {
        let args = json!({"questions": [
            {"id": "a", "header": "H", "question": "Q1?", "context": " why "},
            {"id": "b", "header": "", "question": "Q2?"},
        ]});
        let got = ToolBlock::result("ask", &args, &ToolOutput::ok("User answers:\na: yes\nmore\nb: no"));
        assert_eq!(
            got[1],
            ToolBlock::Ask {
                questions: vec![
                    AskQ { header: Some("H".into()), question: "Q1?".into(), context: Some("why".into()) },
                    AskQ { header: None, question: "Q2?".into(), context: None },
                ],
                answers: vec![Some("a: yes\nmore".into()), Some("b: no".into())],
            }
        );
        let ToolBlock::Ask { questions, .. } = &got[1] else { unreachable!() };
        assert_eq!(questions[0].title(), "H: Q1?");
    }

    #[test]
    fn prose_and_thinking_parse_once_and_serialise() {
        let b = Block::prose("a **b**\n\n- c", true);
        assert!(matches!(&b, Block::Prose { md, linked: true } if md.src == "a **b**\n\n- c" && !md.doc.0.is_empty()));
        roundtrip(&b);
        roundtrip(&Block::thinking("hm", Some(3)));
        roundtrip(&Block::UserPrompt {
            text: "hi".into(),
            command: Some("/hi".into()),
            images: vec![ImageRef { mime: "image/png".into(), bytes: 9, ..Default::default() }],
        });
        roundtrip(&Block::Notice { text: "n".into(), tone: NoticeTone::Error });
        roundtrip(&Block::Terminal { id: "t1".into() });
        roundtrip(&Block::Tool(ToolBlock::Pty {
            args: json!({"command": "vim"}),
            rows: vec!["x".into()],
            cursor: (0, 1),
            elapsed: 4,
            waiting: true,
        }));
    }

    fn job(kind: JobKind, state: SubagentState) -> SubagentStatus {
        let started = SystemTime::UNIX_EPOCH + Duration::from_secs(100);
        SubagentStatus {
            name: "j1".into(),
            agent: "bash".into(),
            tools: 3,
            last: "ran it".into(),
            state,
            kind,
            cwd: "/work".into(),
            task: "make\n\ntest".into(),
            started,
            ended: Some(started + Duration::from_secs(95)),
            delivered: false,
            note: Some("exit 2".into()),
            session: None,
            model: Some("m".into()),
            ports: Vec::new(),
            call: None,
            result_line: None,
        }
    }

    #[test]
    fn jobs_become_rows_details_and_results() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1000);
        let r = job(JobKind::Bash, SubagentState::Failed);
        let res = JobBlock::bash_result(&r, Some("a\nb"), now);
        assert_eq!(
            res,
            JobBlock::BashResult {
                command: "make\n\ntest".into(),
                output: vec!["a".into(), "b".into()],
                tone: Tone::Error,
                facts: vec![Fact::Wall(95.0), Fact::Exit(2)],
            }
        );
        roundtrip(&res);
        let JobBlock::Row { secs, cost, .. } = JobBlock::row(&r, now, Some(0.0)) else { unreachable!() };
        assert_eq!((secs, cost), (95.0, CostState::Unknown));
        let row = JobBlock::row(&job(JobKind::Subagent, SubagentState::Done), now, Some(1.5));
        assert!(matches!(&row, JobBlock::Row { cost: CostState::Known(c), .. } if *c == 1.5));
        roundtrip(&row.clone().with_usage(Some(1_000), Some(250)));
        roundtrip(&row);
        roundtrip(&JobBlock::pending_row(&job(JobKind::Subagent, SubagentState::Done), now));
        let out: String = (0..20).map(|i| format!("l{i}\n")).collect();
        let tail = crate::layout::Limits::default().job_tail;
        let JobBlock::Details { task, last, output_tail, cwd, .. } = JobBlock::details(&r, now, Some(&out), tail)
        else {
            unreachable!()
        };
        assert_eq!((task, last, cwd.as_str()), (vec!["make".to_string(), "test".to_string()], None, "/work"));
        assert_eq!(output_tail.unwrap().len(), tail);
        let sub = JobBlock::details(&job(JobKind::Subagent, SubagentState::Done), now, None, tail);
        assert!(matches!(&sub, JobBlock::Details { last: Some(l), output_tail: None, .. } if l == "ran it"));
        roundtrip(&sub);
    }

    #[test]
    fn agent_facing_tool_text_is_hidden_or_replaced_by_display() {
        let task_args = json!({"tasks": [{"name": "Phase3RemoteFleet", "task": "do work"}]});
        // Async task with explicit empty display (new sessions).
        let out = ToolOutput::ok(
            "Started 1 background job(s): Phase3RemoteFleet (task)\nWhen each finishes, mu automatically starts your next turn with its result; use `wait` to block on results now.",
        )
        .with_display("");
        let blocks = ToolKind::from_call("task", true, &task_args)
            .from_result(&task_args, &out)
            .blocks("task", &task_args, &out);
        assert_eq!(blocks.len(), 1, "async task shows only its header: {blocks:?}");
        assert!(matches!(blocks[0], ToolBlock::Header { .. }));

        // Legacy async task persisted without display.
        let legacy = ToolOutput::ok(
            "Started 1 background job(s): Phase3RemoteFleet (task)\nWhen each finishes, mu automatically starts your next turn with its result.",
        );
        let blocks = ToolKind::from_call("task", true, &task_args)
            .from_result(&task_args, &legacy)
            .blocks("task", &task_args, &legacy);
        assert_eq!(blocks.len(), 1, "legacy async task shows only its header: {blocks:?}");

        // Foreground task still shows its markdown report.
        let fg = ToolOutput::ok("## Scout (scout) — ok\nFound 2 issues.");
        let blocks =
            ToolKind::from_call("task", true, &task_args).from_result(&task_args, &fg).blocks("task", &task_args, &fg);
        assert!(matches!(blocks.last(), Some(ToolBlock::Text { text, heading: true }) if text.contains("Found 2")));

        // Tool with human display replaces model instructions (ok and err).
        let mode_args = json!({"mode": "plan", "reason": "big change"});
        let mode_out = ToolOutput::ok("Plan mode is on. Follow the plan-mode instructions in the system prompt.")
            .with_display("Plan mode is on.");
        let blocks = ToolKind::from_call("enter_mode", true, &mode_args).from_result(&mode_args, &mode_out).blocks(
            "enter_mode",
            &mode_args,
            &mode_out,
        );
        assert!(matches!(blocks.last(), Some(ToolBlock::Text { text, .. }) if text == "Plan mode is on."));

        let err_out = ToolOutput::err(
            "Plan mode: the working tree is read-only. Write your plan to a local://x-plan.md file instead.",
        )
        .with_display("Plan mode: the working tree is read-only.");
        let blocks = ToolKind::from_call("write", true, &json!({"path": "a.rs"}))
            .from_result(&json!({"path": "a.rs"}), &err_out)
            .blocks("write", &json!({"path": "a.rs"}), &err_out);
        assert!(
            matches!(blocks.last(), Some(ToolBlock::Error { text }) if text == "Plan mode: the working tree is read-only.")
        );

        // Trailing <background-jobs> and path notes stored in replayed results are stripped.
        let replayed = ToolOutput::ok(
            "Result line.\n\n[mu: the relative path `a.rs` was resolved against the session directory /a, but the bash shell is in /b. If you meant the shell's directory, repeat the call with an absolute path.]\n\n<background-jobs>\nbg_1 (bash: cargo test) has been running for 10s.\nWhen it finishes, mu automatically starts your next turn with its result; use `wait` when you need it now.\n</background-jobs>",
        );
        let blocks = ToolKind::from_call("custom", false, &json!({})).from_result(&json!({}), &replayed).blocks(
            "custom",
            &json!({}),
            &replayed,
        );
        assert!(matches!(blocks.last(), Some(ToolBlock::Text { text, .. }) if text == "Result line."));
    }
}
