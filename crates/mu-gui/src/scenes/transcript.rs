//! Scenes of the transcript area (`mu-gui --shots`): the turn at rest, narrow and expanded; a turn in progress; the
//! arguments streaming; retry and compaction; jobs, a parked plan and an abort; images; the terminal; every block
//! kind; and tool output being read again. The states are built from `AgentEvent`s the way the agent sends them (`fixtures::view`).
use super::{Build, Scene, fixtures};
use crate::theme::{Theme, metrics, ty};
use crate::views::markdown::{self, Refs, Style};
use crate::views::transcript::{self, Toggle, TranscriptState};
use crate::views::{ViewCtx, popover, small, ui};
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, App, Window};
use gpui::{Div, div};
use mu_base::events::{AgentEvent, JobKind, PtyInput, SubagentState, SubagentStatus};
use mu_base::message::Image;
use mu_base::tool::{BashMeta, FileMeta, ToolMeta, ToolOutput};
use mu_front::agent_view::AgentView;
use mu_front::block::{Block, BlockId, Fold, JobBlock, NoticeTone, ToolBlock};
use mu_front::text::markdown::Markdown;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

fn folded_history(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let mut running = sub("Phase1Core", SubagentState::Running, Some("launch"), None);
    running.last = "bash offload run -- cargo test --locked --quiet -p mu-front -p mu-base -p mu-tui".into();
    let mut v = build(
        false,
        vec![
            start("launch", "task", json!({"tasks":[{"name":"Phase1Core","task":"Check"}]})),
            end("launch", "task", ToolOutput::ok("")),
            AgentEvent::Jobs(vec![running]),
            start("wait", "wait", json!({})),
        ],
    );
    v.subagent_usage("Phase1Core", Some(2.88), Some(1600000), Some(74800));
    draw(t, &v, &TranscriptState::default(), false)
}

fn subagent_groups(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let mut runner = sub("Runner", SubagentState::Running, None, None);
    runner.tools = 10;
    runner.last = "bash cargo test -p mu-front live_jobs".into();
    let mut medical = sub("Medical", SubagentState::Queued, None, None);
    medical.tools = 0;
    medical.last.clear();
    let mut swarm = sub("Swarm", SubagentState::Queued, None, None);
    swarm.tools = 0;
    swarm.last.clear();
    let jobs = vec![runner, medical, swarm];
    let mut v_intro = build(
        false,
        vec![
            AgentEvent::UserPrompt { text: "Run the playtest trials.".into(), images: vec![], command: None },
            AgentEvent::Text("Started the trial workers and queued the rest.".into()),
            AgentEvent::Jobs(jobs.clone()),
        ],
    );
    v_intro.subagent_usage("Runner", Some(0.07), Some(42000), Some(18500));
    let mut v_jobs = build(false, vec![AgentEvent::Jobs(jobs)]);
    v_jobs.subagent_usage("Runner", Some(0.07), Some(42000), Some(18500));
    let collapsed = TranscriptState::default();
    let mut listed = TranscriptState::default();
    listed.job_folds.insert(mu_front::live_jobs::SUBAGENTS_KEY.into(), true);
    let mut expanded = TranscriptState::default();
    expanded.job_folds.insert(mu_front::live_jobs::SUBAGENTS_KEY.into(), true);
    expanded.job_folds.insert(mu_front::live_jobs::job_key("Runner"), true);
    let section = |label: &'static str, body: AnyElement| {
        div().flex().flex_col().gap(pt(metrics::GRID)).child(small(t).px(pt(metrics::PAD)).child(label)).child(body)
    };
    div()
        .size_full()
        .flex()
        .flex_col()
        .gap(pt(metrics::STACK))
        .p(pt(metrics::PAD))
        .child(section("Collapsed group", draw(t, &v_intro, &collapsed, false)))
        .child(section("Expanded list", draw(t, &v_jobs, &listed, false)))
        .child(section("Expanded subagent", draw(t, &v_jobs, &expanded, false)))
        .into_any_element()
}

const W: f32 = 760.0;
const H: f32 = 980.0;

/// The rebase screen the terminal scenes show: what the program drew, as the terminal's rows.
const SCREEN: &[&str] = &[
    "pick 3f1a2c9 Compare the client id in join()",
    "pick 9b07d4e Test with two connections",
    "pick c41e0aa Document the new rule",
    "",
    "# Rebase 7d2e1f0..c41e0aa onto 7d2e1f0 (3 commands)",
    "#",
    "# Commands:",
    "# p, pick <commit> = use commit",
    "# r, reword <commit> = use commit, but edit the message",
];

const DIFF: &str = concat!(
    " 370|    if let Some(old) = &self.client {\n",
    "-371|        if old.who == hello.client && !hello.client.is_empty() {\n",
    "+371|        let same = !hello.client.is_empty() && old.who == hello.client;\n",
    "+372|        if same {\n",
    " 373|            self.take_over(hello);",
);

fn workers(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let mut running = sub("FifoTests", SubagentState::Running, Some("task-1"), None);
    running.model = Some("task · openai-chatgpt/gpt-6.2-high".into());
    running.last = "bash rg -n 'Read.*Exec|Exec.*Read' crates/mu-front/src crates/mu-gui/src/views".into();
    let done = sub(
        "ReviewDiff",
        SubagentState::Done,
        Some("task-1"),
        Some("The queue preserves insertion order across retries."),
    );
    let mut v = build(false, vec![AgentEvent::Jobs(vec![running, done])]);
    v.subagent_usage("ReviewDiff", Some(0.08), Some(21000), Some(9000));
    v.subagent_usage("FifoTests", Some(0.32), Some(48000), Some(18000));
    v.set_default_fold(Fold::Expanded);
    draw(t, &v, &TranscriptState::default(), false)
}

pub fn scenes() -> Vec<Scene> {
    vec![
        Scene {
            area: "Transcript",
            name: "Vertical compression",
            width: 1600.,
            height: 920.,
            light: false,
            build: responsive,
        },
        Scene {
            area: "Transcript",
            name: "Background commands",
            width: 560.,
            height: 460.,
            light: false,
            build: background_commands,
        },
        Scene {
            area: "Transcript",
            name: "Folded subagent history",
            width: 560.,
            height: 300.,
            light: false,
            build: folded_history,
        },
        Scene {
            area: "Transcript",
            name: "Subagent groups",
            width: 560.,
            height: 540.,
            light: false,
            build: subagent_groups,
        },
        Scene { area: "Transcript", name: "Subagent cards", width: 560., height: 440., light: false, build: workers },
        Scene {
            area: "Transcript",
            name: "Subagent cards, narrow",
            width: 330.,
            height: 560.,
            light: true,
            build: workers,
        },
        Scene { height: 620., ..scene("Live jobs", W, false, live_jobs) },
        Scene { height: 480., ..scene("Outline", W, false, outline) },
        scene("turn at rest", W, true, at_rest),
        scene("turn at rest, narrow", 330.0, false, at_rest),
        scene("turn at rest, expanded", W, false, expanded_turn),
        scene("turn in progress", W, true, in_progress),
        scene("arguments streaming", W, false, streaming_args),
        scene("retry and compaction", W, false, retry_and_compaction),
        scene("jobs, plan and abort", W, false, jobs),
        scene("images", W, false, images),
        scene("terminal running", W, false, terminal),
        scene("terminal taking keys", W, false, terminal_keys),
        scene("every block kind", W, false, every_kind),
        scene("output read again, narrow", 330.0, false, read_again),
        Scene { area: "Transcript", name: "PR chips", width: 620.0, height: 600.0, light: false, build: chips },
    ]
}

// ---------------------------------------------------------------- PR reference chips

/// The prose the chips are drawn in: one paragraph for each kind of reference. What exists is what `chip_refs` says.
const CHIP_PROSE: &str = "I split the change into a stack: mu#211 is merged, mu#214 waits on review, mu#215 is still a \
draft, and mu#198 was closed in favour of it. The agent-side half is in bstack#7.\n\n\
This closes mu#190, follows up mu#176 and leaves mu#163, which was marked not planned.\n\n\
The fix is a1b2c3d (https://github.com/jacobhak/mu/pull/214 as a full URL) and the older attempt is 9f3e2d1. The \
plan's step #2 and the hash deadbee match nothing in the repo, so they stay text.";

/// The references of `jacobhak/mu` as the PR service would have resolved them: every state of a PR and an issue, a
/// commit, and `#2` and `deadbee`, which are not there.
fn chip_refs() -> Rc<Refs> {
    use mu_front::github::{IssueState, PrService, PrState, RefInfo, RefKey, RefKind, RefState, Repo};
    let svc = PrService::fixed();
    let repo = Repo::github("jacobhak", "mu");
    let dir = PathBuf::from("/work/mu");
    let page = |kind: &str, n: u64| format!("https://github.com/jacobhak/mu/{kind}/{n}");
    let set = |n: u64, kind: RefKind, title: &str, page: String| {
        let info = RefInfo { kind, title: title.into(), url: page };
        svc.set_ref(RefKey::number(&repo, n), RefState::Resolved(info));
    };
    set(211, RefKind::Pr(PrState::Merged), "Poll GitHub for a session's PRs", page("pull", 211));
    set(214, RefKind::Pr(PrState::Open), "Draw PR and issue references as chips", page("pull", 214));
    set(215, RefKind::Pr(PrState::Draft), "Show a session's PRs on its card", page("pull", 215));
    set(198, RefKind::Pr(PrState::Closed), "Chips, first try", page("pull", 198));
    set(190, RefKind::Issue(IssueState::Open), "Link references in replies", page("issues", 190));
    set(176, RefKind::Issue(IssueState::Completed), "Show the PR of a branch", page("issues", 176));
    set(163, RefKind::Issue(IssueState::NotPlanned), "Create PRs from the app", page("issues", 163));
    svc.set_ref(
        RefKey::number(&Repo::github("jacobhak", "bstack"), 7),
        RefState::Resolved(RefInfo {
            kind: RefKind::Pr(PrState::Open),
            title: "Share the PR skill".into(),
            url: "https://github.com/jacobhak/bstack/pull/7".into(),
        }),
    );
    svc.set_ref(RefKey::number(&repo, 2), RefState::Missing);
    for (sha, known) in [("a1b2c3d", true), ("9f3e2d1", true), ("deadbee", false)] {
        let state = if known {
            RefState::Resolved(RefInfo {
                kind: RefKind::Commit,
                title: String::new(),
                url: format!("https://github.com/jacobhak/mu/commit/{sha}"),
            })
        } else {
            RefState::Missing
        };
        svc.set_ref(RefKey::sha(dir.clone(), &repo, sha), state);
    }
    Refs::new(svc.scope(Some(repo), Some(dir)))
}

fn caption(t: &Theme, s: &'static str) -> Div {
    small(t).text_color(t.tertiary).child(s)
}

/// The replies' references as the transcript draws them: a chip for each that exists, in its state's colour, and the
/// tooltip a chip shows under the pointer (drawn here, as a scene has no pointer).
fn chips(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let style = Style { linked: true, muted: false, refs: Some(chip_refs()) };
    let tip = popover(t).w(pt(340.0)).child(
        div()
            .flex()
            .flex_col()
            .gap(pt(metrics::GRID))
            .p(pt(metrics::GRID))
            .child(ui(t).font_weight(ty::BODY.emphasized).child("Draw PR and issue references as chips"))
            .child(small(t).child("jacobhak/mu #214 · Open")),
    );
    div()
        .p(pt(metrics::PAD))
        .flex()
        .flex_col()
        .gap(pt(metrics::PARA_GAP))
        .child(caption(t, "Pull requests, issues, commits, a collapsed URL, and text that is not a reference"))
        .child(markdown::view(t, &Markdown::new(CHIP_PROSE), style))
        .child(caption(t, "Pointing at a chip shows its title"))
        .child(tip)
        .into_any_element()
}

fn scene(name: &'static str, width: f32, light: bool, build: Build) -> Scene {
    Scene { area: "Transcript", name, width, height: H, light, build }
}

fn outline(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let v = build(
        true,
        vec![
            prompt("Where does the transcript draw tool calls?"),
            start("r1", "read", json!({"path":"src/views/transcript.rs"})),
            end("r1", "read", ToolOutput::ok(lines(12, "render"))),
            start("g1", "grep", json!({"pattern":"ToolBlock"})),
            end("g1", "grep", ToolOutput::ok(lines(3, "ToolBlock"))),
            AgentEvent::Text("The desktop app draws tool calls in views/transcript.rs.".into()),
            AgentEvent::BlockEnd,
            prompt("Check the keyboard changes on the Mac."),
            AgentEvent::Text("I’ll check the bindings first, then run the desktop app.".into()),
            AgentEvent::BlockEnd,
            start("r2", "read", json!({"path":"src/cursor.rs"})),
            end("r2", "read", ToolOutput::ok(lines(42, "cursor"))),
            start("g2", "grep", json!({"pattern":"reply"})),
            end("g2", "grep", ToolOutput::ok(lines(2, "reply"))),
            start("b1", "bash", json!({"command":"git fetch origin --prune"})),
            end("b1", "bash", bash_out("Already up to date", Some(0), Some(1.7))),
            start("s", "job_status", json!({"id":"Drive"})),
            end("s", "job_status", ToolOutput::ok("Job Drive (task) — running")),
            start("w", "wait", json!({"ids":["Drive"]})),
        ],
    );
    let st = TranscriptState { cursor: first_bash(&v).map(transcript::RowId::block), ..Default::default() };
    draw(t, &v, &st, true)
}

/// Results whose output was let go of: one open while its output is read, one open whose output could not be read,
/// and one closed.
fn read_again(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let calls = [("b1", "cargo test -p mu-front"), ("b2", "cargo clippy --all-targets"), ("b3", "git status --short")];
    let mut events = vec![prompt("Run the checks.")];
    for (id, command) in calls {
        events.push(start(id, "bash", json!({ "command": command })));
        events.push(end(id, "bash", bash_out(&lines(400, "output"), Some(0), Some(12.4))));
    }
    mu_base::wire::compact_tools(&mut events, |id, _| format!("e-{id}"));
    events.push(AgentEvent::Text("The checks pass.".into()));
    events.push(AgentEvent::BlockEnd);
    let mut v = fixtures::view(Vec::<AgentEvent>::new())
        .with_retention(mu_front::agent_view::Retention::Window { cap: mu_front::limits::WINDOW_CAP_BYTES });
    v.set_thinking_default(false);
    for e in events {
        v.on_event(e);
    }
    let results: Vec<BlockId> =
        v.entries().iter().filter(|e| matches!(e.block, Block::Result { .. })).map(|e| e.id).collect();
    let mut st = TranscriptState::default();
    for id in &results[..2] {
        transcript::set_open(&mut v, &mut st, transcript::RowId::block(*id), true);
    }
    v.set_pinned(results[..2].iter().copied());
    for id in &results[..2] {
        v.want_body(*id);
    }
    v.body_failed(results[1], "e-b2", "cannot read the session: the session has no result of b2 at e-b2".into());
    draw(t, &v, &st, true)
}

// ---------------------------------------------------------------- drawing and state

/// The transcript as a tile draws it, with no toggle to call (a scene has no app to fold in).
fn draw(t: &Theme, v: &AgentView, st: &TranscriptState, focused: bool) -> AnyElement {
    let noop: Toggle = Rc::new(|_, _, _| {});
    transcript::view(&ViewCtx { t, focused, dimmed: false, hints: super::hints() }, v, st, &noop)
}

/// A view fed `events`, with its streamed arguments computed as the frame loop computes them. `hidden_thinking`
/// keeps thinking as a marker, as `[display]` does by default.
fn build(hidden_thinking: bool, events: Vec<AgentEvent>) -> AgentView {
    let mut v = fixtures::view(Vec::<AgentEvent>::new());
    if hidden_thinking {
        v.set_thinking_default(false);
    }
    for e in events {
        v.on_event(e);
    }
    v.refresh_call_args();
    v
}

/// The first call's bash card: a block that folds, so its chevron can show.
fn first_bash(v: &AgentView) -> Option<BlockId> {
    v.entries()
        .iter()
        .find(|e| matches!(&e.block, Block::Result { blocks, .. } if blocks.iter().any(|b| matches!(b, ToolBlock::Bash { .. }))))
        .map(|e| e.id)
}

// ---------------------------------------------------------------- events

fn prompt(text: &str) -> AgentEvent {
    AgentEvent::user_prompt(text)
}

fn skill_prompt() -> AgentEvent {
    AgentEvent::user_prompt(
        "<skill name=\"attach-reconnect\" path=\"/Users/me/.mu/skills/attach-reconnect/SKILL.md\">\n\
When a client reconnects, decide by its id.\n\
</skill>\n\n\
make attach reconnect without asking when the client id is the same, and add a test",
    )
}

fn start(id: &str, name: &str, args: Value) -> AgentEvent {
    AgentEvent::ToolStart { id: id.into(), name: name.into(), args, builtin: true }
}

fn end(id: &str, name: &str, output: ToolOutput) -> AgentEvent {
    AgentEvent::ToolEnd { id: id.into(), name: name.into(), output }
}

fn call_start(id: &str, name: &str) -> AgentEvent {
    AgentEvent::ToolCallStart { id: id.into(), name: name.into(), builtin: true }
}

fn call_delta(id: &str, json: &str) -> AgentEvent {
    AgentEvent::ToolCallDelta { id: id.into(), json: json.into() }
}

/// `n` lines of `what`, numbered, as a tool printed them.
fn lines(n: usize, what: &str) -> String {
    (0..n).map(|i| format!("{what} {i}")).collect::<Vec<_>>().join("\n")
}

fn bash_out(text: &str, exit: Option<i32>, wall: Option<f64>) -> ToolOutput {
    let mut o = ToolOutput::ok(text);
    o.meta = Some(ToolMeta::Bash(BashMeta {
        output_end: text.len(),
        exit_code: exit,
        wall_secs: wall,
        ..Default::default()
    }));
    o
}

fn bash_background(id: &str) -> ToolOutput {
    let mut o = ToolOutput::ok("");
    o.meta = Some(ToolMeta::Bash(BashMeta { background: Some(id.into()), ..Default::default() }));
    o
}

fn file_out(text: &str, path: &str, plan: bool, display: Option<&str>) -> ToolOutput {
    let mut o = ToolOutput::ok(text);
    o.meta = Some(ToolMeta::File(FileMeta { path: path.into(), plan, ..Default::default() }));
    o.display = display.map(str::to_string);
    o
}

fn picture(bytes: u64) -> Image {
    Image { data: String::new(), mime_type: "image/png".into(), bytes, blob: "ab".repeat(32) }
}

/// A subagent's status: running, or finished with a session (so its cost is read before its row closes).
fn sub(name: &str, state: SubagentState, call: Option<&str>, result: Option<&str>) -> SubagentStatus {
    let now = SystemTime::now();
    let done = state != SubagentState::Running;
    SubagentStatus {
        name: name.into(),
        agent: "task".into(),
        tools: 4,
        last: "Read tests/agent.rs".into(),
        state,
        kind: JobKind::Subagent,
        cwd: PathBuf::from("/Users/me/code/mu"),
        task: "review the diff".into(),
        started: now - Duration::from_secs(72),
        ended: done.then_some(now),
        delivered: false,
        note: None,
        session: done.then(|| PathBuf::from("/tmp/session.jsonl")),
        model: Some("claude-sonnet-5".into()),
        ports: Vec::new(),
        call: call.map(str::to_string),
        result_line: result.map(str::to_string),
    }
}

/// A finished bash job, its newest output sent before the job list.
fn bash_job(name: &str) -> SubagentStatus {
    let mut s = sub(name, SubagentState::Done, None, None);
    s.kind = JobKind::Bash;
    s.task = "npm run dev".into();
    s.last = "ready in 412 ms".into();
    s.note = Some("exit 0".into());
    s.session = None;
    s.model = None;
    s
}

/// The three subagents of one call, as the turn's scene shows them: two finished (one failed), their costs read after.
fn turn_jobs() -> AgentEvent {
    AgentEvent::Jobs(vec![
        sub(
            "ReviewDiff",
            SubagentState::Done,
            Some("task-1"),
            Some("No issues; one nit on the error message in take_over()"),
        ),
        sub(
            "CheckMacOS",
            SubagentState::Done,
            Some("task-1"),
            Some("Builds and passes on the Mac; the attach tests took 2m"),
        ),
        sub("AuditLicenses", SubagentState::Failed, Some("task-1"), Some("provider: 529 overloaded_error")),
    ])
}

fn turn_subagent_costs(v: &mut AgentView) {
    v.subagent_cost("ReviewDiff", Some(0.22));
    v.subagent_cost("CheckMacOS", Some(0.38));
    v.subagent_cost("AuditLicenses", Some(0.04));
}

fn turn_events() -> Vec<AgentEvent> {
    vec![
        skill_prompt(),
        AgentEvent::Thinking(
            "The reconnect flag is sent but serve.rs never reads it, so the fix belongs in join(). I'll make the \
             same client id take over and test it with two connections."
                .into(),
        ),
        AgentEvent::Thought { secs: 14 },
        start("r1", "read", json!({"path": "src/run/serve.rs:340-400"})),
        end("r1", "read", ToolOutput::ok(lines(61, "serve"))),
        start("r2", "read", json!({"path": "src/run/attach.rs"})),
        end("r2", "read", ToolOutput::ok(lines(142, "attach"))),
        start("g1", "grep", json!({"pattern": "reconnect", "path": "src/"})),
        end("g1", "grep", ToolOutput::ok(lines(6, "src/run/serve.rs:370"))),
        start("gl", "glob", json!({"pattern": "**/*.rs"})),
        end("gl", "glob", ToolOutput::ok(lines(3, "src/run/serve.rs"))),
        AgentEvent::Text(
            "## Where the flag is lost\n\nThe agent already ignores `reconnect`. It matches the hello with the same \
             id, so I'll make a hello with the same client id take over without `Busy`."
                .into(),
        ),
        AgentEvent::BlockEnd,
        start("e1", "edit", json!({"input": "@@:open src/run/serve.rs\n@@:find\n        if old.who == hello.client"})),
        end("e1", "edit", file_out("ok", "src/run/serve.rs", false, Some(DIFF))),
        start(
            "w1",
            "write",
            json!({"path": "docs/design/attach.md", "content": "# Attach\n\nThe same id takes over."}),
        ),
        end(
            "w1",
            "write",
            file_out("ok", "docs/design/attach.md", false, Some("+1|# Attach\n+2|\n+3|The same id takes over.")),
        ),
        start("b1", "bash", json!({"command": "cargo test -p mu --test agent reconnect"})),
        end("b1", "bash", bash_out("running 2 tests\ntest result: ok. 2 passed; 0 failed", Some(0), Some(41.0))),
        start("b2", "bash", json!({"command": "cargo clippy -p mu -- -D warnings", "timeout": 60})),
        end(
            "b2",
            "bash",
            bash_out(
                "error: this `if` has identical blocks\n   --> src/run/serve.rs:373:9\n    |\n373 |         if same {\n    = note: `-D clippy::if-same-then-else` implied by `-D warnings`\nerror: could not compile `mu`",
                Some(101),
                Some(18.0),
            ),
        ),
        start("r4", "read", json!({"path": "src/run/old_attach.rs"})),
        end("r4", "read", ToolOutput::err("No such file or directory (os error 2)\n  it moved in the last commit")),
        start(
            "a1",
            "ask",
            json!({"questions": [{"id": "a", "header": "Transport", "question": "Which transport carries observers?", "context": "the attach socket or the pty"}]}),
        ),
        end("a1", "ask", ToolOutput::ok("User answers:\na: the attach socket")),
        AgentEvent::Todo(json!([{
            "name": "Reconnect",
            "tasks": [
                {"content": "Compare the client id in join()", "status": "completed"},
                {"content": "Test with two connections", "status": "in_progress"},
            ],
        }])),
        start("w2", "write", json!({"path": "PLAN.md", "content": "1. Compare the id\n2. Take over\n3. Test"})),
        end("w2", "write", file_out("ok", "PLAN.md", true, None)),
        turn_jobs(),
        AgentEvent::Answered {
            approval: false,
            summary: "Ran once · cargo test -p mu --test agent".into(),
            host: "devbox".into(),
            answer: "Ran once".into(),
        },
        AgentEvent::Compacting,
        AgentEvent::Compacted { before: 120_000, after: 41_000 },
        AgentEvent::Error("provider: 529 overloaded_error".into()),
        AgentEvent::Notice("ignored .mu/local.toml: the project is not trusted yet".into()),
        AgentEvent::Text(
            "Done: a hello with the same client id now takes over silently, and `tests/agent.rs` covers it.".into(),
        ),
        AgentEvent::BlockEnd,
        AgentEvent::UsageLine { text: "1m 5s · 42K tok · $0.31 this turn".into() },
    ]
}

/// A finished turn, with its work folded or expanded.
fn turn(expanded: bool) -> AgentView {
    let mut v = build(true, turn_events());
    turn_subagent_costs(&mut v);
    if expanded {
        v.set_default_fold(Fold::Expanded);
        v.set_thinking_default(true);
    }
    v
}

// ---------------------------------------------------------------- scenes

fn at_rest(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let v = turn(false);
    // The pointer rests on the cargo test card: its chevron shows.
    let hover = first_bash(&v);
    draw(t, &v, &TranscriptState { hover, ..Default::default() }, false)
}

fn expanded_turn(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let v = turn(true);
    draw(t, &v, &TranscriptState::default(), false)
}

fn in_progress(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let v = build(
        false,
        vec![
            prompt("reproduce the reconnect failure first"),
            AgentEvent::Text("I'll start with the failing test, then read the join path.".into()),
            AgentEvent::BlockEnd,
            start("b1", "bash", json!({"command": "cargo test -p mu --test agent reconnect"})),
            AgentEvent::ToolOutput {
                id: "b1".into(),
                chunk: "   Compiling mu v0.1.0\n   Compiling mu-tui v0.1.0\n".into(),
            },
            call_start("r1", "read"),
            call_delta("r1", r#"{"path": "tests/agent.rs"#),
            AgentEvent::Thinking(
                "The second connection is refused before the hello is read, so the test needs two clients with one id."
                    .into(),
            ),
        ],
    );
    draw(t, &v, &TranscriptState { new_output: true, ..Default::default() }, false)
}

fn streaming_args(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let v = build(
        false,
        vec![
            prompt("tidy the reconnect test"),
            call_start("w1", "write"),
            call_delta(
                "w1",
                r#"{"path": "tests/agent.rs", "content": "fn attach_reconnect() {\n    let first = connect(\"laptop\", reconnect = true);\n    let second = connect(\"laptop\", reconnect = true);\n    assert!(second.is_ok(), \"reconnect with the same id\");\n"#,
            ),
            call_start("e1", "edit"),
            call_delta(
                "e1",
                r#"{"input": "@@:open src/run/serve.rs\n@@:find\n        if old.who == hello.client && !hello.client.is_empty() {\n@@:rep\n        let same = !hello.client.is_empty() && old.who == hello.client;"#,
            ),
            call_start("b1", "bash"),
            call_delta("b1", r#"{"command": "cargo test -p mu --test agent reconnect"}"#),
            call_start("g1", "grep"),
            call_delta("g1", r#"{"pattern": "take_over"}"#),
        ],
    );
    draw(t, &v, &TranscriptState::default(), false)
}

fn retry_and_compaction(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let v = build(
        false,
        vec![
            prompt("keep going on the reconnect fix"),
            AgentEvent::Compacting,
            AgentEvent::Compacted { before: 120_000, after: 41_000 },
            AgentEvent::Text("The context is smaller now. Rerunning the attach tests.".into()),
            AgentEvent::BlockEnd,
            AgentEvent::Compacting,
            AgentEvent::Retry {
                attempt: 2,
                max_attempts: 5,
                delay: Duration::from_secs(12),
                reason: "overloaded".into(),
            },
        ],
    );
    draw(t, &v, &TranscriptState::default(), false)
}

fn live_jobs(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let mut server = bash_job("vite dev");
    server.state = SubagentState::Running;
    server.ended = None;
    server.note = None;
    let v = build(
        false,
        vec![
            start("task-1", "task", json!({"tasks":[{"name":"CheckMacOS","task":"Check the build"}]})),
            end("task-1", "task", ToolOutput::ok("Started CheckMacOS")),
            start("b5", "bash", json!({"command":"npm run dev", "async":true})),
            end("b5", "bash", bash_background("vite dev")),
            AgentEvent::Jobs(vec![sub("CheckMacOS", SubagentState::Running, Some("task-1"), None), server]),
            AgentEvent::JobOutput { id: "vite dev".into(), tail: "Local: http://localhost:5173/".into() },
            start("r1", "read", json!({"path":"package.json"})),
            end("r1", "read", ToolOutput::ok("{}")),
            AgentEvent::Text("The server is ready. I’ll check the page while the Mac build runs.".into()),
        ],
    );
    draw(t, &v, &TranscriptState::default(), false)
}
fn jobs(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let mut bash_done = bash_job("vite dev");
    bash_done.started = SystemTime::now() - Duration::from_secs(160);
    let mut v = build(
        false,
        vec![
            prompt("run the Mac check and park the plan"),
            AgentEvent::Woken { jobs: true, notify: false },
            start("b5", "bash", json!({"command": "npm run dev"})),
            end("b5", "bash", bash_background("vite dev")),
            AgentEvent::JobOutput {
                id: "vite dev".into(),
                tail: "  VITE v7.0.0  ready in 412 ms\n  ➜  Local:   http://localhost:5173/\n".into(),
            },
            AgentEvent::Jobs(vec![
                sub("ReviewDiff", SubagentState::Done, Some("task-1"), Some("No issues; one nit on the error message")),
                sub("CheckMacOS", SubagentState::Running, Some("task-1"), None),
                sub("FindCallers", SubagentState::Running, Some("task-1"), None),
                bash_done,
            ]),
            AgentEvent::PlanParked {
                id: "gateway-login".into(),
                path: PathBuf::from("/Users/me/.mu/plans/gateway-login.md"),
            },
            AgentEvent::TurnEnd { aborted: true },
        ],
    );
    v.subagent_cost("ReviewDiff", Some(0.22));
    v.set_default_fold(Fold::Expanded);
    draw(t, &v, &TranscriptState::default(), false)
}

fn images(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let v = build(
        false,
        vec![
            AgentEvent::UserPrompt {
                text: "the second attach still says Busy, see the screenshot".into(),
                images: vec![picture(96_304), picture(212_000)],
                command: None,
            },
            AgentEvent::Text("I can see it: the second client is refused before the hello is read.".into()),
            AgentEvent::BlockEnd,
            start("r1", "read", json!({"path": "screenshots/busy.png"})),
            end(
                "r1",
                "read",
                ToolOutput {
                    images: vec![picture(98_304)],
                    ..ToolOutput::ok("Image: busy.png (image/png, 98304 bytes)")
                },
            ),
            AgentEvent::Text("The refusal is in join(); the fix goes there.".into()),
            AgentEvent::BlockEnd,
        ],
    );
    draw(t, &v, &TranscriptState::default(), false)
}

/// A rebase running on a pty: the call, then the terminal's screen.
fn pty_events(waiting: bool) -> Vec<AgentEvent> {
    let (input, _) = tokio::sync::mpsc::unbounded_channel::<PtyInput>();
    let (reply, _) = tokio::sync::oneshot::channel::<(u16, u16)>();
    vec![
        prompt("squash the three attach commits"),
        start("p1", "bash", json!({"command": "git rebase -i HEAD~3", "pty": true})),
        AgentEvent::PtyOpen { id: "p1".into(), input, reply },
        AgentEvent::ToolOutput { id: "p1".into(), chunk: SCREEN.join("\r\n") },
        AgentEvent::PtyWaiting { id: "p1".into(), waiting },
    ]
}

fn terminal(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let v = build(false, pty_events(false));
    draw(t, &v, &TranscriptState::default(), false)
}

fn terminal_keys(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let v = build(false, pty_events(true));
    draw(t, &v, &TranscriptState::default(), true)
}

/// One of each block kind that a turn makes, and the ones a turn makes only from the view's own side.
fn every_kind(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let todo = {
        let mut o = ToolOutput::ok("done");
        o.details = Some(
            json!({"phases": [{"name": "Reconnect", "tasks": [{"content": "Test with two connections", "status": "blocked", "blocker": "the fixture"}]}]}),
        );
        o
    };
    let mut v = build(
        false,
        vec![
            prompt("show me every block"),
            AgentEvent::Thinking("Checking which blocks have a chunk of thinking.".into()),
            AgentEvent::Text("A chunk of thinking shows as its text, and the prose follows it.".into()),
            AgentEvent::BlockEnd,
            AgentEvent::Notice("a notice, one line".into()),
            AgentEvent::Error("an error block".into()),
            AgentEvent::Woken { jobs: false, notify: true },
            AgentEvent::Answered {
                approval: true,
                summary: "Approve: write docs/desktop-app.md".into(),
                host: "laptop".into(),
                answer: "yes".into(),
            },
            start("rv", "review", json!({})),
            end("rv", "review", ToolOutput::ok("## Review: NEEDS FIXES\n- rename the flag")),
            start("ch", "chart", json!({"kind": "spark", "values": [1.0, 2.0, 3.0]})),
            end("ch", "chart", ToolOutput::ok("")),
            start("tk", "task", json!({})),
            end("tk", "task", ToolOutput::ok("## Found\nthe second take-over is refused")),
            start("td", "todo", json!({})),
            end("td", "todo", todo),
        ],
    );
    v.push_block(Block::Notice { text: "could not read ~/.mu/config.toml".into(), tone: NoticeTone::Error });
    v.push_block(Block::Job(JobBlock::Details {
        task: vec!["run the attach tests".into()],
        agent: "task".into(),
        secs: 12.0,
        cwd: "/Users/me/code/mu".into(),
        last: Some("reading tests/agent.rs".into()),
        output_tail: Some(vec!["running 2 tests".into()]),
    }));
    v.push_block(Block::Tool(ToolBlock::Streaming {
        name: "write".into(),
        args: json!({"path": "a.md", "content": "# Draft\nthe second line"}),
    }));
    v.push_block(Block::Tool(ToolBlock::Running {
        name: "bash".into(),
        args: json!({"command": "make test"}),
        tail: vec!["test a ... ok".into()],
        elapsed: 3,
    }));
    v.push_block(Block::Tool(ToolBlock::Pty {
        args: json!({"command": "vim notes.md"}),
        rows: vec!["# Notes".into(), "~".into()],
        cursor: (0, 2),
        elapsed: 4,
        waiting: true,
    }));
    v.push_block(Block::Terminal { id: "t9".into() });
    draw(t, &v, &TranscriptState::default(), false)
}

fn responsive(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    use crate::views::text_field;
    let data = [
        ("bg_151", "cargo build --release -p mu", "Compiling mu-common v0.1.0", 534),
        ("bg_189", "cargo test -p mu-gui", "test session::tests::ctrl_o ... ok", 68),
        ("ReviewDiff", "Reading session.rs", "Checking the session tests", 42),
    ];
    let tile = |height| {
        let mut events = vec![
            AgentEvent::UserPrompt { text: "Which tests are left?".into(), images: vec![], command: None },
            AgentEvent::Text("The session tests passed. I’m still waiting for the GUI tests on macOS.".into()),
        ];
        {
            let mut jobs = Vec::new();
            for (i, (name, task, out, seconds)) in data.iter().copied().enumerate() {
                let mut j = if i == 2 { sub(name, SubagentState::Running, None, None) } else { bash_job(name) };
                j.task = task.into();
                j.state = SubagentState::Running;
                j.started = SystemTime::now() - Duration::from_secs(seconds);
                j.ended = None;
                j.last = task.into();
                j.note = None;
                jobs.push(j);
                events.push(AgentEvent::JobOutput {
                    id: name.into(),
                    tail: format!("Building workspace\nRunning checks\n{out}"),
                });
            }
            events.push(AgentEvent::Jobs(jobs));
        }
        let v = build(false, events);
        let job_layout =
            transcript::JobLayout::fit(510., height - metrics::PAD * 2. - metrics::CONTROL_H, 0., data.len());
        let st = TranscriptState { job_layout, ..Default::default() };
        let composer = div()
            .flex()
            .items_center()
            .p(pt(metrics::PAD))
            .gap(pt(metrics::STACK))
            .child(div().flex_1().child(text_field(t, "", "Message mu…", true)))
            .when(job_layout == transcript::JobLayout::Count, |d| d.child(transcript::job_count(t, data.len())));
        div()
            .flex()
            .flex_col()
            .w(pt(510.))
            .h(pt(height))
            .flex_none()
            .bg(t.window)
            .border_1()
            .border_color(t.border)
            .child(div().flex_1().min_h_0().child(draw(t, &v, &st, true)))
            .child(composer)
    };
    let col = || div().flex().flex_col().gap(pt(metrics::PAD));
    div()
        .size_full()
        .flex()
        .gap(pt(metrics::PAD))
        .p(pt(metrics::PAD))
        .child(tile(880.))
        .child(col().child(tile(510.)).child(tile(356.)))
        .child(col().child(tile(286.)).child(tile(240.)))
        .into_any_element()
}
fn background_commands(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let long = SubagentStatus {
        name: "bg-1".into(),
        agent: "bash".into(),
        kind: JobKind::Bash,
        task: "cargo fmt --all && git diff --check && offload run -- sh -c 'cargo build -q -p mu --locked && export MU_BIN=$PWD/target/debug/mu && cargo test -q -p mu-gui --features shots --locked'".into(),
        state: SubagentState::Running,
        started: SystemTime::now() - Duration::from_secs(160),
        ended: None,
        tools: 0,
        last: "test session::tests::ctrl_o_cycles_three_depths ... ok".into(),
        note: None,
        cwd: PathBuf::from("/Users/me/code/private/mu-gui-update-shortcuts"),
        session: None,
        ports: Vec::new(),
        call: None,
        model: None,
        delivered: false,
        result_line: None,
    };
    let short = SubagentStatus {
        name: "bg-2".into(),
        agent: "bash".into(),
        kind: JobKind::Bash,
        task: "offload run -- cargo clippy -p mu-gui -- -D warnings".into(),
        state: SubagentState::Running,
        started: SystemTime::now() - Duration::from_secs(12),
        ended: None,
        tools: 0,
        last: String::new(),
        note: None,
        cwd: PathBuf::from("/Users/me/code/private/mu-gui-update-shortcuts"),
        session: None,
        ports: Vec::new(),
        call: None,
        model: None,
        delivered: false,
        result_line: None,
    };
    let mut v = build(false, vec![AgentEvent::Jobs(vec![long, short])]);
    v.job_out.insert(
        "bg-1".into(),
        "running 14 tests\ntest views::transcript::tests::outline_folds_thinking ... ok\ntest session::tests::ctrl_o_cycles_three_depths ... ok".into(),
    );
    draw(t, &v, &TranscriptState::default(), false)
}
