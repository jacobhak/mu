//! Scenes of the views area (`mu-gui --shots`): the review, the document and plan, the files, the jobs (wide, with a
//! result's diff, and in a bar), a subagent's transcript, a tool's full output and the memory editor. Each draws the
//! view code over the state its own type holds, built from the events and records the agent sends.
use super::{Build, Scene, fixtures};
use crate::theme::Theme;
use crate::theme::metrics;
use crate::views::composer::input::Input;
use crate::views::document::{self, Doc};
use crate::views::files::{Files, Outline};
use crate::views::jobs::{self, Job, Mode, State};
use crate::views::memory::{self, Outcome, Press};
use crate::views::output::{self, Output};
use crate::views::plan::{self, Scope};
use crate::views::review::{self, Branch, FileDiff};
use crate::views::subagent::{self, Sub};
use crate::views::transcript::{Toggle, TranscriptState};
use crate::views::{ViewCtx, files as files_view};
use crate::views::{dim, meta, separator};
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, App, Window, div};
use mu_base::events::{AgentEvent, JobChanges, JobKind, SubagentState, SubagentStatus};
use mu_base::message::Message;
use mu_front::block::parts::Fact;
use mu_front::block::{Block, BlockId, Tone, ToolBlock};
use mu_front::composer::Field;
use mu_front::text::markdown::Markdown;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

const W: f32 = 760.0;
const H: f32 = 560.0;
const NARROW: f32 = 330.0;

/// The diff of one file in the terminal's form: the line number, the marker, the text.
const DIFF: &str = concat!(
    " 370|    if let Some(old) = &self.client {\n",
    "-371|        if old.who == hello.client && !hello.client.is_empty() {\n",
    "+371|        let same = !hello.client.is_empty() && old.who == hello.client;\n",
    "+372|        if same {\n",
    " 373|            self.take_over(hello);",
);

const PLAN: &str = "# Gateway sign-in\n\nSign in to the gateway's providers from `/login`, in the app's floating panel.\n\n\
1. Add the sign-in screen to the flow table.\n2. Read the provider's steps from the hidden pty.\n3. Test the prompt \
table against the recorded output.\n\nNo change to the stored key format.";

const MEMORY: &str = "The desktop app is designed before it is built; every screen is sketched first.\n\n\
Visuals are the owner's call. Apple's HIG is the reference; the TUI only for behaviour.\n\n\
Settings that belong to no session live in the Settings window, Cmd+,.\n\nKeep one line per decision.";

pub fn scenes() -> Vec<Scene> {
    vec![
        scene("review, following", W, false, review_following),
        scene("review, pinned", W, false, review_pinned),
        scene("document in a tile", W, true, document),
        scene("plan, following", W, false, plan_following),
        scene("plan, pinned without one", W, false, plan_none),
        scene("files: recent and outline", W, false, files),
        scene("jobs, wide", W, false, jobs_wide),
        scene("jobs, a result's diff", W, false, jobs_diff),
        scene("jobs, in a bar", NARROW, false, jobs_narrow),
        scene("subagent transcript", W, false, subagent_tile),
        scene("tool's full output", W, false, output_tile),
        scene("memory editor", W, true, memory_editor),
    ]
}

fn scene(name: &'static str, width: f32, light: bool, build: Build) -> Scene {
    Scene { area: "Views", name, width, height: H, light, build }
}

fn ctx(t: &Theme) -> ViewCtx<'_> {
    ViewCtx { t, focused: true, dimmed: false, hints: super::hints() }
}

fn noop_toggle() -> Toggle {
    Rc::new(|_, _, _| {})
}

// ---------------------------------------------------------------- review

fn branch() -> Branch {
    Branch {
        scope: "Branch since main".into(),
        plus: 245,
        minus: 13,
        files: vec![
            FileDiff { path: "src/run/serve.rs".into(), plus: 4, minus: 1, diff: DIFF.into(), expanded: true },
            FileDiff { path: "docs/desktop-app.md".into(), plus: 180, minus: 0, diff: String::new(), expanded: false },
            FileDiff { path: "docs/README.md".into(), plus: 1, minus: 1, diff: String::new(), expanded: false },
        ],
    }
}

fn review_following(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    review::view(&ctx(t), &Scope::Following, &branch(), None)
}

fn review_pinned(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let scope = Scope::Pinned("Desktop app design".into());
    review::view(&ctx(t), &scope, &branch(), None)
}

// ---------------------------------------------------------------- document and plan

fn review_doc() -> Doc {
    Doc { title: "Gateway sign-in".into(), body: Markdown::new(PLAN) }
}

fn document(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let c = ctx(t);
    let doc = review_doc();
    let scope = Scope::Pinned("Attach reconnect".into());
    let header = div()
        .flex()
        .flex_col()
        .gap(pt(metrics::GRID))
        .p(pt(metrics::PAD))
        .child(plan::heading(t, "Plan review", &scope))
        .child(meta(t).truncate().child(doc.title.clone()));
    let body = document::body_with(&c, "document-scroll", &doc.body, None);
    dim(&c, div().flex().flex_col().size_full().child(header).child(separator(t)).child(body)).into_any_element()
}

fn plan_following(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    plan::view(&ctx(t), &Scope::Following, Some(&review_doc()))
}

fn plan_none(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    plan::view(&ctx(t), &Scope::Pinned("Desktop app design".into()), None)
}

// ---------------------------------------------------------------- files

fn files(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let outline = [
        ("crates", 0, true),
        ("mu-front", 1, true),
        ("src", 2, true),
        ("host", 3, true),
        ("results.rs", 4, false),
        ("docs", 0, true),
        ("README.md", 1, false),
    ]
    .into_iter()
    .map(|(name, depth, dir)| Outline { name: name.into(), depth, dir })
    .collect();
    let files = Files {
        recent: vec![
            "crates/mu-front/src/host/results.rs".into(),
            "crates/mu-gui/src/views/jobs.rs".into(),
            "docs/desktop-app.md".into(),
        ],
        outline,
    };
    files_view::view(&ctx(t), &Scope::Following, &files)
}

// ---------------------------------------------------------------- jobs

fn status(name: &str, agent: &str, kind: JobKind, state: SubagentState, secs: u64) -> SubagentStatus {
    let now = SystemTime::now();
    let done = state != SubagentState::Running;
    SubagentStatus {
        name: name.into(),
        agent: agent.into(),
        tools: 4,
        last: "Read tests/agent.rs".into(),
        state,
        kind,
        cwd: PathBuf::from("/Users/me/code/mu"),
        task: "review the diff for the attach path".into(),
        started: now - Duration::from_secs(secs),
        ended: done.then_some(now),
        delivered: done,
        note: None,
        session: ((kind == JobKind::Subagent && done) || name == "CheckMacOS")
            .then(|| PathBuf::from(format!("/s/{name}.jsonl"))),
        model: Some("claude-sonnet-5".into()),
        changes: None,
        progress: None,
        ports: Vec::new(),
        call: None,
        result_line: None,
    }
}

/// The jobs of a session: two running (a subagent, and a bash job listening on a port), a finished subagent with its
/// cost, a failed one, and a finished worker whose result is not applied yet.
fn job_list() -> Vec<SubagentStatus> {
    let mut dev = status("vite dev", "bash", JobKind::Bash, SubagentState::Running, 160);
    dev.ports = vec![5173];
    dev.last = "VITE v7.0.0 ready in 412 ms".into();
    dev.task = "npm run dev".into();
    let mut worker = status("FixAttach", "task", JobKind::Subagent, SubagentState::Done, 220);
    worker.changes = Some(JobChanges { r#ref: "r1".into(), base: "b0".into(), applied: false });
    vec![
        status("CheckMacOS", "task", JobKind::Subagent, SubagentState::Running, 220),
        dev,
        status("ReviewDiff", "scout", JobKind::Subagent, SubagentState::Done, 72),
        status("FindCallers", "scout", JobKind::Subagent, SubagentState::Failed, 12),
        worker,
    ]
}

/// The rows of the job list as the session's view has them, with the cost and output the view keeps.
fn job_rows() -> Vec<Job> {
    let mut v = fixtures::view([AgentEvent::Jobs(job_list())]);
    v.child_costs.insert(PathBuf::from("/s/ReviewDiff.jsonl"), 0.22);
    v.child_costs.insert(PathBuf::from("/s/CheckMacOS.jsonl"), 0.41);
    v.job_out.insert("vite dev".into(), "  VITE v7.0.0  ready in 412 ms\n  ➜  Local:   http://localhost:5173/".into());
    jobs::rows(&v, SystemTime::now())
}

fn jobs_wide(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let st = State { at: 1, ..State::default() };
    jobs::view(&ctx(t), true, &job_rows(), &st)
}

fn jobs_diff(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let mut st = State { at: 4, ..State::default() };
    st.show_diff(
        "diff --git a/src/run/attach.rs b/src/run/attach.rs\n@@ -370,3 +370,4 @@\n-        if old.who == hello.client {\n+        let same = !hello.client.is_empty() && old.who == hello.client;\n+        if same {"
            .into(),
    );
    st.mode = Mode::Diff;
    jobs::view(&ctx(t), true, &job_rows(), &st)
}

fn jobs_narrow(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let st = State { at: 1, mode: Mode::Forwarded, diff: None };
    jobs::view(&ctx(t), false, &job_rows(), &st)
}

// ---------------------------------------------------------------- subagent and output

/// A subagent's session as its file stores it: the task, a read of a file and the reply.
fn subagent_messages() -> Vec<Message> {
    let message = |v: Value| Message::deserialize(v).expect("a stored message");
    let assistant = |content: Value| {
        message(json!({"role":"assistant","content":content,"api":"a","provider":"p","model":"m",
            "usage":{"input":1,"output":1,"cacheRead":0,"cacheWrite":0,"totalTokens":2,"cost":{"total":0.0}},
            "stopReason":"stop","timestamp":2}))
    };
    vec![
        message(json!({"role":"user","content":"review the diff for the attach path","timestamp":1})),
        assistant(json!([
            {"type":"text","text":"Reading the take-over path."},
            {"type":"toolCall","id":"c1","name":"read","arguments":{"path":"src/run/serve.rs"}}
        ])),
        message(json!({"role":"toolResult","toolCallId":"c1","toolName":"read",
            "content":[{"type":"text","text":"fn take_over() {}"}],"isError":false,"timestamp":3})),
        assistant(
            json!([{"type":"text","text":"No issues. One nit: the error message in `take_over()` names the wrong peer."}]),
        ),
    ]
}

fn subagent_tile(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let sub = Sub::from_messages("ReviewDiff", "here", &subagent_messages(), true);
    let st = TranscriptState::default();
    subagent::view(&ctx(t), &sub, &st, &noop_toggle())
}

fn output_tile(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let mut v = fixtures::view(Vec::<AgentEvent>::new());
    let id: BlockId = v.local(Block::Tool(ToolBlock::Bash {
        command: "cargo test -p mu-front host::results".into(),
        output: (1..=24).map(|i| format!("test case_{i:02} ... ok")).collect(),
        tone: Tone::Success,
        facts: vec![Fact::Exit(0), Fact::Wall(12.4)],
        timeout: None,
    }));
    let entry = v.entry(id).expect("the block was just pushed");
    let out = Output::of(entry, None).expect("a bash block has output");
    output::view(&ctx(t), &out)
}

// ---------------------------------------------------------------- memory

fn memory_editor(t: &Theme, window: &mut Window, cx: &mut App) -> AnyElement {
    crate::views::composer::input::sync_theme(t, cx);
    let mut input = Input::new(window, cx);
    input.with_field(window, cx, |f| f.set(MEMORY));
    let files =
        [memory::MemoryFile { label: "gui-design-decisions".into(), path: "/m/gui.md".into(), size: 1204, cap: 8000 }];
    let doc = memory::Doc::of(std::path::Path::new("/m/gui.md"), &files);
    let press: Press = Rc::new(|_: Outcome, _: &mut Window, _: &mut App| {});
    memory::view(&ctx(t), &doc, &input, &press)
}
