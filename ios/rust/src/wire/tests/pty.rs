use serde_json::json;

use super::*;
use crate::terminal::{Op, TerminalKey, TerminalState};

fn pty_start(id: &str) -> AgentEvent {
    AgentEvent::ToolStart {
        id: id.into(),
        name: "bash".into(),
        args: json!({"command": "read -p 'Continue? ' x", "pty": true}),
        builtin: true,
    }
}

fn screen(t: &TerminalState) -> String {
    let rows: Vec<String> = t.screen.iter().map(|r| r.runs.iter().map(|r| r.text.as_str()).collect()).collect();
    rows.iter().map(|r| r.trim_end()).collect::<Vec<_>>().join("\n")
}

async fn op(rig: &Rig, op: Op) -> Result<(), String> {
    let (reply, result) = oneshot::channel();
    rig.act(Action::Terminal { op, reply }).await;
    within(result).await.unwrap()
}

async fn input(rig: &mut Rig) -> (u64, PtyInput) {
    match rig.agent.recv().await {
        ClientLine::Command(WireCommand::PtyInput { id, input }) => (id, input),
        other => panic!("not a pty input: {}", to_line(&other)),
    }
}

async fn terminal(rig: &mut Rig, f: impl Fn(&TerminalState) -> bool) -> TerminalState {
    rig.until(|s| s.terminal.as_ref().is_some_and(&f)).await.terminal.unwrap()
}

/// A controlled session with a pty call `c1` offered as request 7.
async fn open_terminal() -> Rig {
    let mut rig = Rig::ready().await;
    rig.agent.event(pty_start("c1")).await;
    rig.wire(WireEvent::PtyOpen { id: 7, tool: "c1".into() }).await;
    assert!(matches!(rig.agent.recv().await, ClientLine::Command(WireCommand::PtySize { id: 7, cols: 80, rows: 24 })));
    rig
}

use mu_base::events::PtyInput;

#[tokio::test]
async fn a_terminal_shows_output_and_sends_input_resizes_and_keys_to_the_request() {
    let mut rig = open_terminal().await;
    let t = terminal(&mut rig, |t| t.interactive).await;
    assert_eq!((t.tool.as_str(), t.cols, t.rows), ("c1", 80, 24));
    assert!(t.title.contains("read -p"));

    rig.agent.event(AgentEvent::ToolOutput { id: "c1".into(), chunk: "Continue? ".into() }).await;
    rig.agent.event(AgentEvent::PtyWaiting { id: "c1".into(), waiting: true }).await;
    let t = terminal(&mut rig, |t| t.waiting).await;
    assert_eq!(screen(&t), "Continue?");

    op(&rig, Op::Input(b"y\r".to_vec())).await.unwrap();
    assert!(matches!(input(&mut rig).await, (7, PtyInput::Bytes(b)) if b == b"y\r"));
    op(&rig, Op::Resize { cols: 100, rows: 30 }).await.unwrap();
    assert!(matches!(input(&mut rig).await, (7, PtyInput::Resize { cols: 100, rows: 30 })));
    terminal(&mut rig, |t| (t.cols, t.rows) == (100, 30)).await;
    op(&rig, Op::Key(TerminalKey::Escape)).await.unwrap();
    assert!(matches!(input(&mut rig).await, (7, PtyInput::Bytes(b)) if b == [0x1b]));
    op(&rig, Op::Key(TerminalKey::Up)).await.unwrap();
    assert!(matches!(input(&mut rig).await, (7, PtyInput::Bytes(b)) if b == b"\x1b[A"));
    op(&rig, Op::Ctrl('d')).await.unwrap();
    assert!(matches!(input(&mut rig).await, (7, PtyInput::Bytes(b)) if b == [4]));
    op(&rig, Op::Interrupt).await.unwrap();
    assert!(matches!(input(&mut rig).await, (7, PtyInput::Bytes(b)) if b == [3]));
    op(&rig, Op::Paste("a\x1bb".into())).await.unwrap();
    assert!(matches!(input(&mut rig).await, (7, PtyInput::Bytes(b)) if b == b"ab"));
}

#[tokio::test]
async fn close_kills_the_command_and_the_end_of_its_call_closes_the_terminal() {
    let mut rig = open_terminal().await;
    op(&rig, Op::Close).await.unwrap();
    assert!(matches!(input(&mut rig).await, (7, PtyInput::Kill)));
    let t = terminal(&mut rig, |t| t.closing).await;
    assert!(!t.interactive);
    assert!(op(&rig, Op::Input(b"x".to_vec())).await.is_err());

    rig.agent
        .event(AgentEvent::ToolEnd { id: "c1".into(), name: "bash".into(), output: mu_base::tool::ToolOutput::ok("") })
        .await;
    let t = terminal(&mut rig, |t| t.closed).await;
    assert_eq!(t.status, "The command was closed");
    assert!(!t.interactive && !t.waiting);
    op(&rig, Op::Dismiss).await.unwrap();
    rig.until(|s| s.terminal.is_none()).await;
}

#[tokio::test]
async fn a_finished_call_and_an_interrupted_turn_close_the_terminal() {
    let mut rig = open_terminal().await;
    rig.agent
        .event(AgentEvent::ToolEnd { id: "c1".into(), name: "bash".into(), output: mu_base::tool::ToolOutput::ok("") })
        .await;
    assert_eq!(terminal(&mut rig, |t| t.closed).await.status, "The command finished");

    rig.agent.event(pty_start("c2")).await;
    rig.wire(WireEvent::PtyOpen { id: 8, tool: "c2".into() }).await;
    assert!(matches!(rig.agent.recv().await, ClientLine::Command(WireCommand::PtySize { id: 8, .. })));
    terminal(&mut rig, |t| t.tool == "c2" && !t.closed).await;
    rig.agent.event(AgentEvent::TurnEnd { aborted: true }).await;
    assert_eq!(terminal(&mut rig, |t| t.closed).await.status, "The turn ended");
}

#[tokio::test]
async fn a_second_terminal_is_dropped_so_its_tool_falls_back() {
    let mut rig = open_terminal().await;
    rig.wire(WireEvent::PtyOpen { id: 9, tool: "other".into() }).await;
    assert!(matches!(rig.agent.recv().await, ClientLine::Command(WireCommand::Dropped { id: 9 })));
    assert_eq!(rig.state.borrow().terminal.as_ref().unwrap().tool, "c1");
}

#[tokio::test]
async fn a_request_the_agent_no_longer_holds_closes_the_terminal() {
    let mut rig = open_terminal().await;
    rig.wire(WireEvent::Pending { ids: vec![7] }).await;
    rig.wire(WireEvent::Pending { ids: vec![] }).await;
    let t = terminal(&mut rig, |t| t.closed).await;
    assert_eq!(t.status, "The agent no longer holds this terminal");
}

#[tokio::test]
async fn an_observer_reads_the_output_and_cannot_send() {
    let mut rig = open_terminal().await;
    rig.agent.event(AgentEvent::Role { control: false, controller: None }).await;
    let t = terminal(&mut rig, |t| !t.interactive).await;
    assert!(t.status.starts_with("Read only"));
    rig.agent.event(AgentEvent::ToolOutput { id: "c1".into(), chunk: "still printing".into() }).await;
    assert_eq!(screen(&terminal(&mut rig, |t| screen(t) == "still printing").await), "still printing");
    for o in [Op::Input(b"x".to_vec()), Op::Interrupt, Op::Close, Op::Key(TerminalKey::Tab)] {
        assert!(op(&rig, o).await.unwrap_err().contains("read only"));
    }
    op(&rig, Op::Resize { cols: 90, rows: 30 }).await.unwrap();

    rig.agent.event(AgentEvent::Role { control: true, controller: None }).await;
    rig.wire(WireEvent::PtyOpen { id: 12, tool: "c1".into() }).await;
    assert!(matches!(rig.agent.recv().await, ClientLine::Command(WireCommand::PtySize { id: 12, .. })));
    let t = terminal(&mut rig, |t| t.interactive).await;
    assert_eq!(t.cols, 80, "an observer keeps the screen's size");
    op(&rig, Op::Input(b"z".to_vec())).await.unwrap();
    assert!(matches!(input(&mut rig).await, (12, PtyInput::Bytes(b)) if b == b"z"));
}

#[tokio::test]
async fn an_observer_that_joins_a_running_pty_call_sees_it_read_only_until_it_ends() {
    let mut rig = Rig::start(false).await;
    rig.agent.hello().await;
    rig.agent.event(AgentEvent::Role { control: false, controller: None }).await;
    rig.wire(WireEvent::Pending { ids: vec![] }).await;
    rig.wire(WireEvent::CaughtUp).await;
    rig.until(|s| s.ready).await;
    rig.agent.event(pty_start("c1")).await;
    rig.agent.event(AgentEvent::ToolOutput { id: "c1".into(), chunk: "hello".into() }).await;
    let t = terminal(&mut rig, |t| screen(t) == "hello").await;
    assert!(!t.interactive && t.status.starts_with("Read only"));
    assert!(op(&rig, Op::Input(b"x".to_vec())).await.is_err());
    rig.agent
        .event(AgentEvent::ToolEnd { id: "c1".into(), name: "bash".into(), output: mu_base::tool::ToolOutput::ok("") })
        .await;
    terminal(&mut rig, |t| t.closed).await;
}

async fn replay(rig: &mut Rig, running: bool) {
    rig.agent.hello_as(SNAPSHOT_WIRE - 1, Some("same agent")).await;
    rig.agent.event(AgentEvent::Role { control: true, controller: None }).await;
    rig.agent.event(pty_start("c1")).await;
    rig.agent.event(AgentEvent::ToolOutput { id: "c1".into(), chunk: "Continue? ".into() }).await;
    if !running {
        let output = mu_base::tool::ToolOutput::ok("");
        rig.agent.event(AgentEvent::ToolEnd { id: "c1".into(), name: "bash".into(), output }).await;
    }
}

async fn lose_the_link() -> Rig {
    let mut rig = Rig::retrying().await;
    rig.agent.hello_as(SNAPSHOT_WIRE - 1, Some("same agent")).await;
    rig.agent.control().await;
    rig.until(|s| s.ready).await;
    rig.agent.event(pty_start("c1")).await;
    rig.wire(WireEvent::PtyOpen { id: 7, tool: "c1".into() }).await;
    assert!(matches!(rig.agent.recv().await, ClientLine::Command(WireCommand::PtySize { id: 7, .. })));
    rig.agent.event(AgentEvent::ToolOutput { id: "c1".into(), chunk: "Continue? ".into() }).await;
    terminal(&mut rig, |t| screen(t) == "Continue?").await;
    rig.drop_link().await;
    let t = terminal(&mut rig, |t| !t.interactive).await;
    assert!(t.status.starts_with("Not connected"));
    assert!(op(&rig, Op::Input(b"x".to_vec())).await.is_err());
    rig.reconnect().await;
    rig
}

#[tokio::test]
async fn a_reconnect_reattaches_the_same_terminal_without_duplicating_it() {
    let mut rig = lose_the_link().await;
    replay(&mut rig, true).await;
    rig.wire(WireEvent::Pending { ids: vec![21] }).await;
    rig.wire(WireEvent::PtyOpen { id: 21, tool: "c1".into() }).await;
    assert!(matches!(rig.agent.recv().await, ClientLine::Command(WireCommand::PtySize { id: 21, cols: 80, rows: 24 })));
    rig.wire(WireEvent::CaughtUp).await;
    let s = rig.until(|s| s.ready).await;
    let t = s.terminal.unwrap();
    assert!(t.interactive);
    assert_eq!(screen(&t), "Continue?", "the replayed output is not drawn twice");

    op(&rig, Op::Input(b"y".to_vec())).await.unwrap();
    assert!(matches!(input(&mut rig).await, (21, PtyInput::Bytes(b)) if b == b"y"), "input goes to the new request");
}

#[tokio::test]
async fn a_reconnect_that_finds_the_call_finished_closes_the_terminal_with_a_reason() {
    let mut rig = lose_the_link().await;
    replay(&mut rig, false).await;
    rig.wire(WireEvent::Pending { ids: vec![] }).await;
    rig.wire(WireEvent::CaughtUp).await;
    let t = terminal(&mut rig, |t| t.closed).await;
    assert_eq!(t.status, "The command finished");
    assert!(!t.interactive);
}

#[tokio::test]
async fn a_running_call_whose_terminal_is_not_offered_again_stays_readable_but_takes_no_input() {
    let mut rig = lose_the_link().await;
    replay(&mut rig, true).await;
    rig.wire(WireEvent::Pending { ids: vec![] }).await;
    rig.wire(WireEvent::CaughtUp).await;
    let t = terminal(&mut rig, |t| t.status.starts_with("Waiting for the agent")).await;
    assert!(!t.closed && !t.interactive);
    assert!(op(&rig, Op::Input(b"x".to_vec())).await.is_err());
    rig.agent.event(AgentEvent::ToolOutput { id: "c1".into(), chunk: "!".into() }).await;
    terminal(&mut rig, |t| screen(t) == "Continue? !").await;
}

#[tokio::test]
async fn input_and_pastes_are_capped_per_call_and_output_per_chunk() {
    let mut rig = open_terminal().await;
    let err = op(&rig, Op::Input(vec![b'a'; (4 << 10) + 1])).await.unwrap_err();
    assert!(err.contains("4 KiB"), "{err}");
    let err = op(&rig, Op::Paste("p".repeat((16 << 10) + 1))).await.unwrap_err();
    assert!(err.contains("16 KiB"), "{err}");

    op(&rig, Op::Resize { cols: 5, rows: 500 }).await.unwrap();
    assert!(matches!(input(&mut rig).await, (7, PtyInput::Resize { cols: 20, rows: 120 })));

    rig.agent.event(AgentEvent::ToolOutput { id: "c1".into(), chunk: "x".repeat((256 << 10) + 10) }).await;
    let t = terminal(&mut rig, |t| t.truncated).await;
    assert!(screen(&t).starts_with("xxx"));
}
