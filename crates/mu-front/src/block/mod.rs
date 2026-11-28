//! Semantic transcript blocks: what a transcript entry says, with no width, no colour and no
//! terminal in it. A UI lays a block out for its own width (`LayoutCx`); a block serialises, so
//! what a layout takes can be stored and compared.
//!
//! A tool result is a short list of `ToolBlock`s: usually a `Header`, then what the tool shows
//! under it. `Plan` and `Todo` add to the header's row; `Diff` and a foreground `Bash` stand in
//! for the header and draw their own card.
pub mod layout;
pub mod parts;

use mu_base::chart::Chart;
use mu_base::events::{JobKind, SubagentState, SubagentStatus};
use mu_base::todo::Phase;
use mu_base::tool::{ToolMeta, ToolOutput};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::VecDeque;
use std::time::{Instant, SystemTime};

use crate::text::markdown::Markdown;
use parts::{Fact, answer_blocks, bash_facts, exit_fact, job_secs, summary, todo_phases};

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

/// Most lines of a running tool's output shown under its header.
pub const TAIL_MAX: usize = 10;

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
    pub state: CallState,
    /// When the call began executing, for its elapsed time.
    #[serde(skip, default = "Instant::now")]
    pub started: Instant,
    pub live: LiveOutput,
}

impl Call {
    /// The block a layout draws for the call as it stands.
    pub fn live_block(&self) -> ToolBlock {
        match self.state {
            CallState::Streaming => ToolBlock::Streaming { name: self.name.clone(), args: self.args.clone() },
            CallState::Running => ToolBlock::Running {
                name: self.name.clone(),
                args: self.args.clone(),
                tail: self.live.tail(TAIL_MAX),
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
    /// Bumped whenever the block's content or fold changes, so a cache of its layout can tell.
    pub generation: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Block {
    UserPrompt {
        text: String,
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
    Tool(ToolBlock),
    /// A tool call in progress.
    Call(Call),
    /// A finished tool call: the blocks `ToolBlock::result` gives.
    Tools(Vec<ToolBlock>),
    Job(JobBlock),
    /// A live pty, drawn from the terminal model.
    Terminal {
        id: String,
    },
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
        /// What the job's session has spent, when that is known and not nothing.
        cost: Option<f64>,
        last: String,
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

/// Most lines of a bash job's newest output kept under its row.
pub const JOB_TAIL: usize = 8;

fn lines_of(text: &str) -> Vec<String> {
    text.lines().map(str::to_string).collect()
}

impl Block {
    pub fn prose(src: impl Into<String>, linked: bool) -> Block {
        Block::Prose { md: Markdown::new(src), linked }
    }

    pub fn thinking(src: impl Into<String>, secs: Option<u64>) -> Block {
        Block::Thinking { md: Markdown::new(src), secs }
    }
}

impl ToolBlock {
    /// The blocks of one finished tool call.
    pub fn result(name: &str, args: &Value, out: &ToolOutput) -> Vec<ToolBlock> {
        let header = |failed: bool| ToolBlock::Header {
            name: name.to_string(),
            args: args.clone(),
            meta: out.meta.clone(),
            failed,
        };
        if name == "bash"
            && let Some(ToolMeta::Bash(m)) = &out.meta
        {
            if let Some(id) = &m.background {
                return vec![header(false), ToolBlock::BashBackground { id: id.clone() }];
            }
            // The command's own output ends where the tool said; nothing after it is parsed.
            let end = m.output_end.min(out.text.len());
            let mut body: Vec<&str> = out.text.get(..end).unwrap_or_default().lines().collect();
            while body.last().is_some_and(|l| l.trim().is_empty()) {
                body.pop();
            }
            return vec![ToolBlock::Bash {
                command: args["command"].as_str().unwrap_or("").to_string(),
                output: body.into_iter().map(str::to_string).collect(),
                tone: if out.is_error || m.failed() { Tone::Error } else { Tone::Success },
                facts: bash_facts(m),
                timeout: args["timeout"].as_f64(),
            }];
        }
        let mut blocks = vec![header(out.is_error)];
        if out.is_error {
            blocks.push(ToolBlock::Error { text: out.text.clone() });
            return blocks;
        }
        let text = |heading: bool| ToolBlock::Text { text: out.text.clone(), heading };
        let body = match name {
            "write" if matches!(&out.meta, Some(ToolMeta::File(f)) if f.plan) => {
                ToolBlock::Plan { lines: args["content"].as_str().map_or(0, |c| c.lines().count()) }
            }
            "edit" | "write" if out.display.is_some() => {
                let path = summary(name, args, out.meta.as_ref());
                let lang = std::path::Path::new(&path).extension().and_then(|e| e.to_str()).unwrap_or("").to_string();
                blocks.clear();
                ToolBlock::Diff {
                    path,
                    lang,
                    diff: out.display.clone().unwrap_or_default(),
                    kind: if name == "edit" { DiffKind::Edit } else { DiffKind::Write },
                }
            }
            "read" => match image_of(&out.text) {
                Some(Ok((mime, bytes))) => ToolBlock::Image { mime, bytes },
                // An image read whose note does not parse still shows as one line.
                Some(Err(kind)) => ToolBlock::Text { text: format!("image ({kind}"), heading: false },
                None => ToolBlock::Read { lines: out.text.lines().count().saturating_sub(1) },
            },
            "grep" => ToolBlock::Count { what: Counted::Matches, n: out.text.lines().count() },
            "glob" => ToolBlock::Count { what: Counted::Files, n: out.text.lines().count() },
            "review" => {
                ToolBlock::Review { md: out.text.clone(), needs_fixes: out.text.starts_with("## Review: NEEDS FIXES") }
            }
            "ask" => ask_of(args, &out.text),
            "chart" => match mu_base::chart::parse(args) {
                Ok(c) => ToolBlock::Chart(c),
                Err(_) => text(false),
            },
            "task" => text(true),
            "todo" => match todo_phases(out.details.as_ref()) {
                Some(phases) => ToolBlock::Todo { phases },
                None => text(false),
            },
            _ => text(false),
        };
        blocks.push(body);
        blocks
    }
}

/// `Image: path (mime, n bytes)` as the read tool writes it: the mime and the size, or the note
/// as it stands when it does not read so.
fn image_of(text: &str) -> Option<Result<(String, u64), String>> {
    let (_, kind) = text.strip_prefix("Image: ")?.rsplit_once(" (")?;
    let parsed = kind.strip_suffix(" bytes)").and_then(|k| k.rsplit_once(", ")).and_then(|(mime, n)| {
        let bytes = n.parse().ok()?;
        Some((mime.to_string(), bytes))
    });
    Some(parsed.ok_or_else(|| kind.to_string()))
}

fn ask_of(args: &Value, text: &str) -> ToolBlock {
    let questions: Vec<&Value> = args["questions"].as_array().into_iter().flatten().collect();
    let ids: Vec<&str> = questions.iter().map(|q| q["id"].as_str().unwrap_or("")).collect();
    ToolBlock::Ask {
        answers: answer_blocks(&ids, text),
        questions: questions
            .iter()
            .map(|q| AskQ {
                header: q["header"].as_str().filter(|h| !h.is_empty()).map(str::to_string),
                question: q["question"].as_str().unwrap_or("").to_string(),
                context: q["context"].as_str().map(str::trim).filter(|c| !c.is_empty()).map(str::to_string),
            })
            .collect(),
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

    /// A job's row; `cost` says what its session has spent.
    pub fn row(r: &SubagentStatus, now: SystemTime, cost: Option<f64>) -> JobBlock {
        JobBlock::Row {
            name: r.name.clone(),
            state: r.state.clone(),
            kind: r.kind,
            secs: job_secs(r, now),
            model: r.model.clone(),
            tools: r.tools,
            cost: cost.filter(|c| *c > 0.0),
            last: r.last.clone(),
        }
    }

    pub fn details(r: &SubagentStatus, now: SystemTime, out: Option<&str>) -> JobBlock {
        JobBlock::Details {
            task: r.task.lines().filter(|t| !t.is_empty()).map(str::to_string).collect(),
            agent: r.agent.clone(),
            secs: job_secs(r, now),
            cwd: r.cwd.display().to_string(),
            last: (r.kind == JobKind::Subagent && !r.last.is_empty()).then(|| r.last.clone()),
            output_tail: out.map(|out| {
                let lines = lines_of(out);
                lines[lines.len().saturating_sub(JOB_TAIL)..].to_vec()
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
        o.meta = Some(ToolMeta::File(FileMeta { path: path.into(), tag: None, plan }));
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
    fn a_todo_result_carries_its_phases() {
        let mut out = ToolOutput::ok("done");
        out.details = Some(json!({"phases": [{"name": "p", "tasks": [{"content": "t", "status": "pending"}]}]}));
        let got = ToolBlock::result("todo", &json!({}), &out);
        assert!(matches!(&got[1], ToolBlock::Todo { phases } if phases.len() == 1));
        out.details = Some(json!({"phases": []}));
        assert!(matches!(&ToolBlock::result("todo", &json!({}), &out)[1], ToolBlock::Text { .. }));
    }

    #[test]
    fn prose_and_thinking_parse_once_and_serialise() {
        let b = Block::prose("a **b**\n\n- c", true);
        assert!(matches!(&b, Block::Prose { md, linked: true } if md.src == "a **b**\n\n- c" && !md.doc.0.is_empty()));
        roundtrip(&b);
        roundtrip(&Block::thinking("hm", Some(3)));
        roundtrip(&Block::UserPrompt { text: "hi".into() });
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
            changes: None,
            progress: None,
            ports: Vec::new(),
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
        assert_eq!((secs, cost), (95.0, None));
        let row = JobBlock::row(&job(JobKind::Subagent, SubagentState::Done), now, Some(1.5));
        roundtrip(&row);
        let out: String = (0..20).map(|i| format!("l{i}\n")).collect();
        let JobBlock::Details { task, last, output_tail, cwd, .. } = JobBlock::details(&r, now, Some(&out)) else {
            unreachable!()
        };
        assert_eq!((task, last, cwd.as_str()), (vec!["make".to_string(), "test".to_string()], None, "/work"));
        assert_eq!(output_tail.unwrap().len(), JOB_TAIL);
        let sub = JobBlock::details(&job(JobKind::Subagent, SubagentState::Done), now, None);
        assert!(matches!(&sub, JobBlock::Details { last: Some(l), output_tail: None, .. } if l == "ran it"));
        roundtrip(&sub);
    }
}
