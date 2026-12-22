//! The transcript as the reducer commits it, pinned as text plus styles at two widths
//! (`golden/transcript-<width>.txt`). A change to what the TUI prints for these events must be
//! deliberate: regenerate with `MU_BLESS=1` and review the diff.

use super::agent::Agent;
use crate::golden;
use crate::layout_check::{WIDTHS, assert_wraps_whole};
use crate::text::line::Line;
use mu_base::events::{AgentEvent, JobKind, SubagentState, SubagentStatus};
use mu_base::tool::{BashMeta, FileMeta, ToolMeta, ToolOutput};
use mu_front::agent_view::AgentView;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

const PROSE: &[&str] = &[
    "## Plan\n\nThe parser re-reads the **whole input** on every call, which is *slow*. ",
    "See [the notes](https://example.com/notes) and `Parser::next`.\n\n",
    "- first, make it incremental\n- then keep the old API\n  - with a shim\n\n",
    "1. measure\n2. change\n3. measure again\n\n> A quote that is long enough to wrap onto a second row at width forty.\n\n",
    "```rust\nfn next(&mut self) -> Option<Token> {\n    let t = self.peek()?;\n    self.pos += 1;\n    Some(t)\n}\n```\n\n",
    "| step | cost |\n|------|------|\n| read | 3 ms |\n| lex  | 9 ms |\n\n",
    "Done reading; now the edit.",
];

fn tool(v: &mut Agent, id: &str, name: &str, args: Value, out: ToolOutput, w: usize) {
    v.on_event(AgentEvent::ToolStart { id: id.into(), name: name.into(), args, builtin: true }, w);
    v.on_event(AgentEvent::ToolEnd { id: id.into(), name: name.into(), output: out }, w);
}

fn file(path: &str, out: &str) -> ToolOutput {
    let mut o = ToolOutput::ok(out);
    o.meta = Some(ToolMeta::File(FileMeta { path: path.into(), ..Default::default() }));
    o
}

fn bash(text: &str, exit: i32, wall: f64) -> ToolOutput {
    let mut o = ToolOutput::ok(text);
    o.meta = Some(ToolMeta::Bash(BashMeta {
        output_end: text.len(),
        exit_code: Some(exit),
        wall_secs: Some(wall),
        ..Default::default()
    }));
    o
}

fn job(name: &str, kind: JobKind, state: SubagentState, task: &str) -> SubagentStatus {
    let started = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let note = (state == SubagentState::Failed).then(|| "exit 2".to_string());
    SubagentStatus {
        name: name.into(),
        agent: "task".into(),
        tools: 7,
        last: "ran the tests".into(),
        state,
        kind,
        cwd: PathBuf::from("/work"),
        task: task.into(),
        started,
        ended: Some(started + Duration::from_secs(95)),
        delivered: false,
        note,
        session: None,
        model: Some("worker · anthropic/claude".into()),
        ports: Vec::new(),
        call: None,
        result_line: None,
    }
}

fn transcript(w: usize) -> String {
    golden::lines_text(&transcript_lines(w))
}

fn transcript_lines(w: usize) -> Vec<Line> {
    let mut v = Agent::new(AgentView::new(true, false));
    let ev = |v: &mut Agent, e: AgentEvent| {
        v.on_event(e, w);
    };
    ev(&mut v, AgentEvent::TurnStart);
    ev(&mut v, AgentEvent::user_prompt("Make the parser incremental, then run the tests.\n\nKeep the public API."));
    ev(&mut v, AgentEvent::Thinking("Let me look at the parser first.\n\n".into()));
    ev(&mut v, AgentEvent::Thinking("Then I will plan the change.\n".into()));
    for chunk in PROSE {
        // Deltas end mid-line and at line ends, as a stream does.
        let (a, b) = chunk.split_at(chunk.len() / 2);
        ev(&mut v, AgentEvent::Text(a.into()));
        ev(&mut v, AgentEvent::Text(b.into()));
    }
    ev(&mut v, AgentEvent::BlockEnd);

    tool(
        &mut v,
        "t1",
        "read",
        json!({"path": "src/parser.rs"}),
        file("src/parser.rs", "src/parser.rs\n1|fn main() {}\n2|\n3|struct Parser;"),
        w,
    );
    tool(
        &mut v,
        "t2",
        "grep",
        json!({"pattern": "peek", "path": "src"}),
        ToolOutput::ok("src/parser.rs:3:fn peek\nsrc/lex.rs:9:peek()"),
        w,
    );
    let mut edit = file("src/parser.rs", "edited");
    edit.display = Some(" 9|fn next(&mut self) {\n-10|    self.pos = 0;\n+10|    self.pos += 1;\n 11|}".into());
    tool(&mut v, "t3", "edit", json!({"path": "src/parser.rs"}), edit, w);

    let tests = (1..=14).map(|i| format!("test case_{i} ... ok")).collect::<Vec<_>>().join("\n");
    tool(&mut v, "t4", "bash", json!({"command": "cargo test --lib parser"}), bash(&tests, 0, 1.5), w);
    let failing = "error[E0308]: mismatched types\n --> src/parser.rs:10:5\n  |\n10|     self.pos = \"x\";\n  |              ^^^ expected usize";
    tool(&mut v, "t5", "bash", json!({"command": "cargo build 2>&1"}), bash(failing, 101, 0.4), w);
    let mut bg = ToolOutput::ok("started");
    bg.meta = Some(ToolMeta::Bash(BashMeta { background: Some("bg_1".into()), ..Default::default() }));
    tool(&mut v, "t6", "bash", json!({"command": "sleep 5", "background": true}), bg, w);

    let phases = json!([
        {"name": "Parser", "tasks": [
            {"content": "read the parser", "status": "completed"},
            {"content": "make it incremental", "status": "in_progress"},
            {"content": "update the callers", "status": "pending"},
            {"content": "publish", "status": "blocked", "blocker": "needs review"}]},
        {"name": "Docs", "tasks": [{"content": "write the changelog entry", "status": "pending"}]}
    ]);
    ev(&mut v, AgentEvent::Todo(phases.clone()));
    let mut todo = ToolOutput::ok("todo updated");
    todo.details = Some(json!({ "phases": phases }));
    tool(&mut v, "t7", "todo", json!({"op": "update"}), todo, w);
    let jobs = vec![
        job("worker-1", JobKind::Subagent, SubagentState::Done, "update the callers"),
        job("worker-2", JobKind::Subagent, SubagentState::Failed, "update the docs"),
        job("bg_1", JobKind::Bash, SubagentState::Done, "sleep 5"),
    ];
    ev(&mut v, AgentEvent::Jobs(jobs));
    let retry =
        AgentEvent::Retry { attempt: 1, max_attempts: 3, delay: Duration::from_secs(2), reason: "overloaded".into() };
    ev(&mut v, retry);
    ev(&mut v, AgentEvent::Text("Back again after the retry.".into()));
    ev(&mut v, AgentEvent::BlockEnd);
    ev(&mut v, AgentEvent::Notice("a notice\nover two lines".into()));
    ev(&mut v, AgentEvent::Error("provider failed: 529 overloaded\nrequest id req_123".into()));
    ev(&mut v, AgentEvent::TurnEnd { aborted: true });
    v.tr.pending
}

#[test]
fn wrapping_transcript_rows_preserves_their_text() {
    for w in WIDTHS {
        assert_wraps_whole("the transcript", &transcript_lines(w), w);
    }
}

#[test]
fn the_transcript_at_width_40() {
    golden::check("transcript-40.txt", &transcript(40));
}

#[test]
fn the_transcript_at_width_80() {
    golden::check("transcript-80.txt", &transcript(80));
}
