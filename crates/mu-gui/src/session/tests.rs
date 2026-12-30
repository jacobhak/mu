//! The session tile in a headless GPUI window.

use super::*;
use crate::bridge::Session;
use gpui::{Entity, TestAppContext, VisualTestContext};
use mu_base::config::NotifyKind;
use mu_base::events::{AgentEvent, AskOption, AskQuestion, PtyInput};
use mu_base::permissions::{ApprovalDecision, ApprovalRequest, ApprovalScope};
use mu_common::paths::Home;
use mu_front::attach::Link;
use mu_front::host::Reply;
use mu_front::keys::KeyCode;
use serde_json::json;
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::oneshot;

fn setup(cx: &mut TestAppContext) -> (Entity<SessionView>, &mut VisualTestContext) {
    cx.update(gpui_component::init);
    // The view's home is read from the environment: a test's state belongs in the test home.
    mu_testutil::home();
    let (view, vcx) = cx.add_window_view(|window, cx| {
        let agent = AgentView::new(true, false).with_home(Some("/Users/me".into()));
        SessionView::new(agent, Rc::new(Keymap::defaults()), Theme::build(0), Home::from_env(), window, cx)
    });
    // The shell gives the focus to a tile; a lone view here is the focused tile, so it takes the keys.
    view.update_in(vcx, |v, window, cx| v.set_tile(true, false, window, cx));
    (view, vcx)
}

fn feed(vcx: &mut VisualTestContext, view: &Entity<SessionView>, out: SessionOut) {
    view.update_in(vcx, |v, window, cx| v.on_out(out, window, cx));
}

fn event(vcx: &mut VisualTestContext, view: &Entity<SessionView>, e: AgentEvent) {
    feed(vcx, view, SessionOut::Event(e));
}

/// A key the way the window delivers it: the dock takes it, then the tile settles what the answer changed.
fn key(vcx: &mut VisualTestContext, view: &Entity<SessionView>, k: Key) -> bool {
    view.update_in(vcx, |v, window, cx| {
        let handled = v.dock_key(k, window, cx);
        v.settle(window, cx);
        handled
    })
}

fn notices(view: &SessionView) -> Vec<String> {
    view.agent
        .entries()
        .iter()
        .filter_map(|e| match &e.block {
            Block::Notice { text, .. } | Block::Error { text } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn approval(tool: &str, body: &str) -> ApprovalRequest {
    ApprovalRequest {
        tool: tool.into(),
        call_id: "c1".into(),
        title: format!("{tool}: {body}"),
        reason: "ask mode: bash needs approval".into(),
        body: body.into(),
        from: None,
        grant: None,
        models: Vec::new(),
        secret: None,
    }
}

fn question(q: &str, options: &[&str]) -> AskQuestion {
    AskQuestion {
        question: q.into(),
        context: None,
        header: None,
        options: options
            .iter()
            .map(|o| AskOption { label: (*o).into(), description: None, preview: None, kind: None, artifact: None })
            .collect(),
        multi: false,
        recommended: None,
        confirm: false,
        skippable: false,
    }
}

fn subagent_on_host() -> mu_base::events::SubagentStatus {
    mu_base::events::SubagentStatus {
        name: "review".into(),
        agent: "task".into(),
        tools: 0,
        last: String::new(),
        state: mu_base::events::SubagentState::Running,
        kind: mu_base::events::JobKind::Subagent,
        cwd: PathBuf::from("/remote"),
        task: "review the diff".into(),
        started: std::time::SystemTime::now(),
        ended: None,
        delivered: false,
        note: None,
        session: Some(PathBuf::from("/remote/child.jsonl")),
        model: None,
        ports: Vec::new(),
        call: None,
        result_line: None,
    }
}

#[gpui::test]
fn an_archive_control_asks_for_what_it_showed_not_what_the_session_has_become(cx: &mut TestAppContext) {
    use mu_base::lifecycle::{
        Group, Observation, OfferToken, Quiet, Request, Revision, RowState, SessionId, SessionRow, WorkToken,
    };
    let (view, vcx) = setup(cx);
    let row = |state: RowState| SessionRow {
        id: SessionId("abc".into()),
        path: "/s/abc.jsonl".into(),
        title: "Title".into(),
        cwd: "/w".into(),
        modified: 0,
        group: Group::Idle,
        observation: Observation::Current { row: state },
    };
    let asked = Rc::new(RefCell::new(Vec::new()));
    let seen = asked.clone();
    let _sub = vcx.update(|_, cx| {
        cx.subscribe(&view, move |_, ev: &SessionEvent, _| {
            if let SessionEvent::LifecycleRequest(request) = ev {
                seen.borrow_mut().push(request.clone());
            }
        })
    });
    let work = WorkToken { revision: Revision(1), runtime: "r".into(), work: "w".into() };
    view.update(vcx, |v, cx| {
        v.agent.status.session_path = Some("/s/abc.jsonl".into());
        v.set_membership(row(RowState::Working { work: work.clone(), pending: None }), cx);
    });
    vcx.run_until_parked();
    // The work finishes after the menu was drawn and before the press.
    view.update_in(vcx, |v, window, cx| {
        v.membership = Some(row(RowState::Idle { revision: Revision(2), holder: Quiet::Dormant, offer: None }));
        let item = v.menu.items().into_iter().find(|i| matches!(i, crate::views::session::Item::Lifecycle(_)));
        v.menu_press(crate::views::session::Press::Item(item.expect("the archive item")), window, cx);
    });
    vcx.run_until_parked();
    assert_eq!(*asked.borrow(), [Request::ArchiveAfter { work }]);

    asked.borrow_mut().clear();
    let offer = OfferToken { revision: Revision(2), reply: "m1".into() };
    let offered = RowState::Idle { revision: Revision(2), holder: Quiet::Dormant, offer: Some(offer.clone()) };
    view.update(vcx, |v, cx| v.set_membership(row(offered), cx));
    vcx.run_until_parked();
    let button = vcx.debug_bounds("strip-archive").expect("the offer's button");
    vcx.simulate_click(button.center(), gpui::Modifiers::none());
    assert_eq!(*asked.borrow(), [Request::Accept { offer }]);
}

// The session footer polls independently of the transcript's usage reads.
fn next_usage_call(
    calls: &mut tokio::sync::mpsc::UnboundedReceiver<crate::bridge::SessionIn>,
) -> crate::bridge::SessionIn {
    use crate::bridge::SessionIn;
    use mu_front::host::sessions::{Spend, TREE_COST};
    loop {
        match calls.try_recv().expect("usage read") {
            SessionIn::HostCall { name, reply, .. } if name == TREE_COST => {
                let _ = reply.send(Ok(json!(Spend::default())));
            }
            call => return call,
        }
    }
}

#[gpui::test]
fn a_subagents_host_usage_updates_while_running_and_is_read_again_at_finish(cx: &mut TestAppContext) {
    use crate::bridge::SessionIn;
    use mu_base::events::SubagentState;
    use mu_front::block::{CostState, JobBlock, State};
    use mu_front::host::sessions::{TAIL_READ, TailArgs, TailDelta};

    let (view, vcx) = setup(cx);
    let (tx, mut calls) = unbounded_channel();
    view.update(vcx, |v, _| v.host = Some(HostProxy::new(tx)));
    let mut row = subagent_on_host();
    let path = row.session.clone().unwrap();

    let mut next_read = |offset, caught_up| {
        let SessionIn::HostCall { name, args, reply } = next_usage_call(&mut calls) else {
            panic!("expected a host call");
        };
        assert_eq!(name, TAIL_READ);
        assert_eq!(
            serde_json::from_value::<TailArgs>(args).unwrap(),
            TailArgs { path: path.clone(), offset, caught_up, messages: false }
        );
        reply
    };

    event(vcx, &view, AgentEvent::HistoryCheckpoint);
    event(vcx, &view, AgentEvent::Jobs(vec![row.clone()]));
    vcx.run_until_parked();
    next_read(0, false)
        .send(Ok(json!(TailDelta {
            offset: 100,
            caught_up: true,
            cost: 0.25,
            context: Some(90),
            tokens: 100,
            ..Default::default()
        })))
        .unwrap();
    vcx.run_until_parked();
    view.read_with(vcx, |v, _| {
        assert!(matches!(
            v.agent.job_row(&row, std::time::SystemTime::now()),
            JobBlock::Row { tokens: Some(100), context: Some(90), cost: CostState::Known(0.25), .. }
        ));
    });

    event(vcx, &view, AgentEvent::ReplayRetained);
    event(vcx, &view, AgentEvent::Jobs(vec![row.clone()]));
    event(vcx, &view, AgentEvent::Replay(false));
    view.read_with(vcx, |v, _| {
        assert!(
            matches!(
                v.agent.job_row(&row, std::time::SystemTime::now()),
                JobBlock::Row { tokens: Some(100), context: Some(90), cost: CostState::Known(0.25), .. }
            ),
            "reconnecting must not blank usage while the child is waiting"
        );
    });

    vcx.executor().advance_clock(crate::limits::CHILD_USAGE_POLL);
    vcx.run_until_parked();
    let unfinished_read = next_read(100, true);
    row.state = SubagentState::Done;
    event(vcx, &view, AgentEvent::Jobs(vec![row]));
    vcx.run_until_parked();
    let first_final = next_read(100, false);
    // A reply to a poll started while the job was running must not close or overwrite the finished row.
    let _ = unfinished_read.send(Ok(json!(TailDelta {
        from: 100,
        offset: 200,
        tokens: 999,
        context: None,
        ..Default::default()
    })));
    first_final
        .send(Ok(json!(TailDelta {
            from: 100,
            offset: 200,
            cost: 0.125,
            context: Some(60),
            tokens: 80,
            ..Default::default()
        })))
        .unwrap();
    vcx.run_until_parked();
    next_read(200, false)
        .send(Ok(json!(TailDelta {
            from: 200,
            offset: 250,
            caught_up: true,
            cost: 0.125,
            context: Some(30),
            tokens: 45,
            ..Default::default()
        })))
        .unwrap();
    vcx.run_until_parked();
    view.read_with(vcx, |v, _| {
        let entry = v.agent.entries().last().expect("finished job row");
        assert_eq!(entry.state, State::Closed);
        assert!(matches!(
            &entry.block,
            Block::Job(JobBlock::Row { tokens: Some(225), context: Some(30), cost: CostState::Known(0.5), .. })
        ));
    });
}

#[gpui::test]
fn a_finished_subagent_can_still_show_cost_when_the_usage_read_fails(cx: &mut TestAppContext) {
    use crate::bridge::SessionIn;
    use mu_base::events::SubagentState;
    use mu_front::block::{CostState, JobBlock, State};
    use mu_front::host::sessions::{SESSION_COST, TAIL_READ};

    let (view, vcx) = setup(cx);
    let (tx, mut calls) = unbounded_channel();
    view.update(vcx, |v, _| v.host = Some(HostProxy::new(tx)));
    let mut row = subagent_on_host();
    row.state = SubagentState::Done;
    let path = row.session.clone().unwrap();
    event(vcx, &view, AgentEvent::Jobs(vec![row]));
    vcx.run_until_parked();
    let SessionIn::HostCall { name, reply, .. } = next_usage_call(&mut calls) else {
        panic!("expected a host call");
    };
    assert_eq!(name, TAIL_READ);
    reply.send(Err("tail unavailable".into())).unwrap();
    vcx.run_until_parked();
    let SessionIn::HostCall { name, args, reply } = next_usage_call(&mut calls) else {
        panic!("expected a host call");
    };
    assert_eq!(name, SESSION_COST);
    assert_eq!(args, json!(path));
    reply.send(Ok(json!(0.25))).unwrap();
    vcx.run_until_parked();
    view.read_with(vcx, |v, _| {
        let entry = v.agent.entries().last().expect("finished job row");
        assert_eq!(entry.state, State::Closed);
        assert!(matches!(
            &entry.block,
            Block::Job(JobBlock::Row { tokens: None, context: None, cost: CostState::Known(0.25), .. })
        ));
    });
}
#[gpui::test]
fn attaching_shows_its_state_with_a_cancel_and_the_replay_is_drawn_once_read(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    view.update(vcx, |v, _| v.set_host_name("dev-vm".into()));
    feed(vcx, &view, SessionOut::Connected(connected_info()));
    view.read_with(vcx, |v, _| {
        assert!(v.attaching_host().is_some(), "still attaching");
        assert_eq!(v.dock_name(), "connection");
        assert_eq!(v.conn.as_ref().map(|c| c.buttons().0), Some(&["Cancel"][..]), "and a way out");
    });
    event(vcx, &view, AgentEvent::Replay(true));
    crate::views::transcript::BUILT.with(|n| n.set(0));
    for i in 0..300 {
        event(vcx, &view, AgentEvent::Notice(format!("old {i}")));
    }
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    view.read_with(vcx, |v, _| {
        assert!(v.agent.catching_up && v.attaching_host().is_some() && v.dock_name() == "connection");
        assert!(v.unit_keys.is_empty(), "the list holds nothing of a replay that is still being read");
    });
    assert_eq!(crate::views::transcript::BUILT.with(|n| n.get()), 0, "and nothing of it is drawn");
    event(vcx, &view, AgentEvent::Replay(false));
    event(vcx, &view, AgentEvent::Notice("live".into()));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    view.read_with(vcx, |v, _| {
        assert!(!v.agent.catching_up && v.attaching_host().is_none(), "caught up");
        assert_eq!(v.dock_name(), "none", "the connection dock is gone");
        assert_eq!(notices(v).len(), 301);
        assert!(!v.unit_keys.is_empty());
    });
    assert!(crate::views::transcript::BUILT.with(|n| n.get()) > 0, "the replay is drawn once read");
}

#[gpui::test]
fn esc_while_attaching_lets_go_of_the_session(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    view.update(vcx, |v, _| v.set_host_name("dev-vm".into()));
    // The session's own thread wakes the window's task when it ends: the scheduler must allow a wake from outside.
    vcx.executor().allow_parking();
    // A command that never answers the hello: the session stays attaching.
    let session = Session::start(Link::new(&Home::from_env(), "exec sleep 30".into(), None)).unwrap();
    view.update_in(vcx, |v, window, cx| {
        v.attach(session, window, cx);
        v.settle(window, cx);
    });
    view.read_with(vcx, |v, _| assert!(v.attaching_host().is_some() && v.session.is_some()));
    vcx.simulate_keystrokes("escape");
    view.read_with(vcx, |v, _| {
        assert!(v.session.is_none(), "Esc gave up attaching");
        assert!(v.attaching_host().is_none(), "no 'attaching' left on screen");
        assert_eq!(v.dock_line(), format!("Detached · the agent on {} keeps running", v.host_name));
    });
}

/// What each pending state turns into for each way out, and what the tile then shows.
#[gpui::test]
fn every_pending_state_can_be_left_by_esc_and_by_its_button(cx: &mut TestAppContext) {
    #[derive(Clone, Copy, Debug)]
    enum Out {
        Esc,
        Button,
    }
    let host = |v: &SessionView| v.host_name.clone();
    for out in [Out::Esc, Out::Button] {
        for state in ["attaching", "reconnecting", "starting"] {
            let (view, vcx) = setup(cx);
            view.update(vcx, |v, _| v.set_host_name("dev-vm".into()));
            view.update_in(vcx, |v, window, cx| {
                if state == "starting" {
                    v.make_draft(DraftSettings::default(), None, window, cx);
                    v.conn = Some(ConnState::Starting { host: host(v) });
                    v.first =
                        Some(First { input: UserInput::from("hello"), shown: None, sent: false, before: Vec::new() });
                } else if state == "reconnecting" {
                    v.conn = Some(ConnState::Reconnecting { host: host(v), secs: 3, can_restart: false });
                } else {
                    v.conn = Some(ConnState::Attaching { host: host(v), messages: None });
                }
                v.settle(window, cx);
            });
            view.read_with(vcx, |v, _| assert_eq!(v.dock_name(), "connection", "{state}: the state is shown"));
            let cancelled = Rc::new(RefCell::new(false));
            let seen = cancelled.clone();
            let _sub = vcx.update(|_, cx| {
                cx.subscribe(&view, move |_, ev: &SessionEvent, _| {
                    if matches!(ev, SessionEvent::CancelStart) {
                        *seen.borrow_mut() = true;
                    }
                })
            });
            match out {
                Out::Esc => {
                    view.update_in(vcx, |v, window, cx| v.on_key(&esc(), window, cx));
                }
                Out::Button => view.update_in(vcx, |v, window, cx| v.dock_press(Press::Cancel, window, cx)),
            }
            view.read_with(vcx, |v, cx| match state {
                "starting" => {
                    assert!(v.conn.is_none() && v.is_draft() && v.first.is_none(), "{out:?} {state}: a draft again");
                    assert_eq!(v.composer_text(cx), "hello", "{out:?}: the message is back");
                    assert!(notices(v).iter().any(|n| n.starts_with("Start cancelled")), "{out:?}: and it says so");
                    assert!(*cancelled.borrow(), "{out:?}: the window is told");
                }
                _ => {
                    assert!(v.session.is_none() && v.ended, "{out:?} {state}: let go");
                    assert_eq!(
                        v.dock_line(),
                        format!("Detached · the agent on {} keeps running", v.host_name),
                        "{out:?} {state}: shown"
                    );
                    assert!(v.attaching_host().is_none());
                }
            });
        }
    }
}

fn esc() -> KeyDownEvent {
    KeyDownEvent { keystroke: gpui::Keystroke::parse("escape").unwrap(), is_held: false, prefer_character_input: false }
}

#[gpui::test]
fn a_failed_start_survives_unrelated_events(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    let failed = ConnState::StartFailed { host: "devbox".into(), why: "no space".into() };
    view.update_in(vcx, |v, window, cx| {
        v.conn = Some(failed.clone());
        v.settle(window, cx);
    });
    event(vcx, &view, AgentEvent::Replay(true));
    event(vcx, &view, AgentEvent::Replay(false));
    view.read_with(vcx, |v, _| {
        assert_eq!(v.conn, Some(failed));
        assert_eq!(v.dock_name(), "connection");
    });
}

/// A send that fails leaves no turn running and says why; the message comes back where it can.
#[gpui::test]
fn a_failed_send_leaves_running_false_with_a_notice(cx: &mut TestAppContext) {
    use mu_front::composer::route::Delivery;
    let prompt = Route::Send { input: UserInput::from("hi"), delivery: Delivery::Prompt, observe: None };
    for (name, route) in [("bash", Route::Bash { cmd: "ls".into(), include: false }), ("prompt", prompt)] {
        let (view, vcx) = setup(cx);
        view.update_in(vcx, |v, window, cx| {
            v.ended = true;
            v.submit(route, window, cx);
        });
        view.read_with(vcx, |v, cx| {
            assert!(!v.agent.running, "{name}: nothing runs");
            assert!(notices(v).iter().any(|n| n.starts_with("Not connected")), "{name}: the notice");
            if name == "prompt" {
                assert_eq!(v.composer_text(cx), "hi", "the message is back in the composer");
            }
        });
    }
}

#[gpui::test]
fn the_first_message_of_a_start_that_cannot_be_sent_comes_back(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    view.update_in(vcx, |v, window, cx| {
        v.ended = true;
        v.first = Some(First { input: UserInput::from("first"), shown: None, sent: false, before: Vec::new() });
        v.send_first(window, cx);
    });
    view.read_with(vcx, |v, cx| {
        assert!(!v.agent.running);
        assert_eq!(v.composer_text(cx), "first");
        assert!(v.first.is_none());
    });
}

#[gpui::test]
fn bash_command_well_wraps_and_can_be_opened_without_output(cx: &mut TestAppContext) {
    use mu_base::tool::{BashMeta, ToolMeta, ToolOutput};
    let (view, vcx) = setup(cx);
    let command = format!("echo {}", "word ".repeat(100));
    event(
        vcx,
        &view,
        AgentEvent::ToolStart { id: "b".into(), name: "bash".into(), args: json!({"command": command}), builtin: true },
    );
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("bash-command").is_none(), "running command starts folded");
    assert!(vcx.debug_bounds("bash-summary").is_some(), "a folded card names its command in the header");
    view.update_in(vcx, |v, window, cx| {
        let id = v.agent.entries()[0].id;
        v.fold_row(RowId::block(id), true, window, cx);
        v.settle(window, cx);
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let running = vcx.debug_bounds("bash-command").expect("running command is visible");
    assert!(f32::from(running.size.height) > 40.0, "long command wraps: {running:?}");
    let mut output = ToolOutput::ok("");
    output.meta = Some(ToolMeta::Bash(BashMeta::default()));
    event(vcx, &view, AgentEvent::ToolEnd { id: "b".into(), name: "bash".into(), output });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let expanded = vcx.debug_bounds("bash-command").expect("command stays open after completion without output");
    assert_eq!(expanded.size.height, running.size.height);
    assert!(vcx.debug_bounds("bash-summary").is_none(), "an open card shows its command once, in the well");
}

#[gpui::test]
fn a_failed_bash_row_keeps_its_title_in_a_narrow_tile_and_wraps_its_facts(cx: &mut TestAppContext) {
    use mu_base::tool::{BashMeta, ToolMeta, ToolOutput};
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(gpui::size(gpui::px(320.0), gpui::px(600.0)));
    let args = json!({"command": "cargo clippy -p mu -- -D warnings", "timeout": 60});
    event(vcx, &view, AgentEvent::ToolStart { id: "b".into(), name: "bash".into(), args, builtin: true });
    let mut output = ToolOutput::err("");
    output.meta = Some(ToolMeta::Bash(BashMeta { exit_code: Some(101), wall_secs: Some(18.0), ..BashMeta::default() }));
    event(vcx, &view, AgentEvent::ToolEnd { id: "b".into(), name: "bash".into(), output });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let title = vcx.debug_bounds("bash-title").expect("the row's title is drawn");
    assert!(f32::from(title.size.width) > 120.0, "the title keeps its room: {title:?}");
}

#[gpui::test]
fn streamed_bash_arguments_update_the_card_before_tool_start(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    event(vcx, &view, AgentEvent::ToolCallStart { id: "b".into(), name: "bash".into(), builtin: true });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let first = view.read_with(vcx, |v, _| v.unit_keys.clone());
    event(vcx, &view, AgentEvent::ToolCallDelta { id: "b".into(), json: "{\"command\":\"echo first\\nsecond".into() });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    view.read_with(vcx, |v, _| {
        assert_ne!(v.unit_keys, first, "changed arguments remeasure the list unit");
        let (_, call) = v.agent.open_calls()[0];
        assert_eq!(call.args["command"], "echo first\nsecond");
    });
    assert!(vcx.debug_bounds("bash-summary").is_some(), "streamed command updates the summary");
    assert!(vcx.debug_bounds("bash-command").is_none(), "streaming does not open the command");
}

#[gpui::test]
fn the_notices_reach_the_window_with_their_detail(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    let got: Rc<RefCell<Vec<(NotifyKind, String)>>> = Rc::default();
    let sink = got.clone();
    let _sub = vcx.update(|_, cx| {
        cx.subscribe(&view, move |_, ev: &SessionEvent, _| {
            if let SessionEvent::Notify { kind, detail } = ev {
                sink.borrow_mut().push((*kind, detail.clone()));
            }
        })
    });
    event(vcx, &view, AgentEvent::TurnStart);
    event(vcx, &view, AgentEvent::TurnEnd { aborted: false });
    event(vcx, &view, AgentEvent::Approve { request: approval("bash", "touch a.txt"), reply: oneshot::channel().0 });
    assert_eq!(
        *got.borrow(),
        [(NotifyKind::TurnEnd, "0s".to_string()), (NotifyKind::Request, "Approve bash: touch a.txt".to_string())],
        "a finished turn with its run time, then the request with what it asks"
    );
}

#[gpui::test]
fn an_approval_docks_and_the_dock_keys_answer_it(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    let (tx, mut rx) = oneshot::channel();
    event(vcx, &view, AgentEvent::Approve { request: approval("bash", "touch a.txt"), reply: tx });
    assert!(view.read_with(vcx, |v, _| v.request_docked()), "the approval docks above the composer");
    assert!(view.read_with(vcx, |v, _| !v.wants_composer()), "the composer gives up the keys");
    key(vcx, &view, Key::plain(KeyCode::Char('y')));
    assert!(key(vcx, &view, Key::plain(KeyCode::Enter)));
    assert!(matches!(rx.try_recv(), Ok(ApprovalDecision::Allow { scope: ApprovalScope::Once, .. })));
    assert!(view.read_with(vcx, |v, _| !v.request_docked()), "answered: the dock closes");
    assert!(view.read_with(vcx, |v, _| v.wants_composer()), "and the composer has the keys back");
}

#[gpui::test]
fn a_command_secret_docks_masks_input_and_sends_once(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    let (tx, mut rx) = oneshot::channel();
    let mut req = approval("bash", "gh pr checks 482");
    req.body = format!("{}echo done\n", ":\n".repeat(45));
    req.secret = Some(Box::new(mu_base::permissions::SecretRequest {
        label: "GitHub token".into(),
        env: "GH_TOKEN".into(),
        cwd: "/home/test/code/web".into(),
        host: "This Mac".into(),
    }));
    event(vcx, &view, AgentEvent::Approve { request: req, reply: tx });
    assert_eq!(view.read_with(vcx, |v, _| v.dock_name()), "command_secret");
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("command-secret-details").is_some());
    assert!(view.read_with(vcx, |v, _| f32::from(v.dock_scroll.max_offset().y)) > 0.0);
    key(vcx, &view, Key::plain(KeyCode::PageDown));
    assert!(view.read_with(vcx, |v, _| f32::from(v.dock_scroll.offset().y)) < 0.0);
    assert!(rx.try_recv().is_err(), "scrolling the command does not approve it");
    // Empty Return does not submit.
    key(vcx, &view, Key::plain(KeyCode::Enter));
    assert!(rx.try_recv().is_err(), "empty submit is ignored");
    assert_eq!(view.read_with(vcx, |v, _| v.dock_name()), "command_secret");
    // Type a secret, backspace one char, retype, then Return.
    for c in "ghp_tok9".chars() {
        key(vcx, &view, Key::plain(KeyCode::Char(c)));
    }
    key(vcx, &view, Key::plain(KeyCode::Backspace));
    key(vcx, &view, Key::plain(KeyCode::Char('X')));
    key(vcx, &view, Key::plain(KeyCode::Enter));
    match rx.try_recv() {
        Ok(ApprovalDecision::Allow { scope: ApprovalScope::Once, secret: Some(s), .. }) => {
            assert_eq!(s.expose(), "ghp_tokX");
        }
        other => panic!("expected Allow with secret, got {other:?}"),
    }
    assert_eq!(view.read_with(vcx, |v, _| v.dock_name()), "none");
}

#[gpui::test]
fn a_command_secret_cancels_on_escape(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    let (tx, mut rx) = oneshot::channel();
    let mut req = approval("bash", "gh pr checks 482");
    req.secret = Some(Box::new(mu_base::permissions::SecretRequest {
        label: "GitHub token".into(),
        env: "GH_TOKEN".into(),
        cwd: "~/code/web".into(),
        host: "This Mac".into(),
    }));
    event(vcx, &view, AgentEvent::Approve { request: req, reply: tx });
    key(vcx, &view, Key::plain(KeyCode::Char('x')));
    key(vcx, &view, Key::plain(KeyCode::Esc));
    assert!(matches!(rx.try_recv(), Ok(ApprovalDecision::Deny { note: None })));
    assert_eq!(view.read_with(vcx, |v, _| v.dock_name()), "none");
}

/// A plan longer than the window scrolls inside the dock's card: the dock keeps to the room the transcript leaves
/// instead of growing past the window, and the wheel and the page keys move the document.
#[gpui::test]
fn a_long_plan_in_the_dock_scrolls(cx: &mut TestAppContext) {
    use mu_base::events::{ActionInput, ActionSpec, ReviewRequest};
    use mu_front::keys::KeyCode;
    let (view, vcx) = setup(cx);
    let content = (1..=300).map(|i| format!("{i}. step number {i}\n")).collect::<String>();
    let action = |id: &str, label: &str| ActionSpec {
        id: id.into(),
        label: label.into(),
        disabled: false,
        input: ActionInput::None,
        keeps_context: false,
        approves: false,
    };
    let request = ReviewRequest {
        header: "Plan review".into(),
        title: "Long".into(),
        uri: None,
        file: None,
        content,
        note: None,
        actions: vec![action("execute", "Approve and execute"), action("park", "Park plan")],
        default: 0,
        models: false,
        cancel_turn: false,
        cancel_notice: String::new(),
    };
    let (reply, _answer) = oneshot::channel();
    event(vcx, &view, AgentEvent::Review { request, reply });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let window = vcx.update(|window, _| window.viewport_size().height);
    let field = vcx.debug_bounds("composer-field").expect("the composer is drawn");
    assert!(field.bottom() <= window, "the dock does not push the composer out of the window");
    let max = view.read_with(vcx, |v, _| f32::from(v.dock_scroll.max_offset().y));
    assert!(max > 0.0, "the document is taller than its card, so it scrolls");
    key(vcx, &view, Key::plain(KeyCode::PageDown));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let at = view.read_with(vcx, |v, _| f32::from(v.dock_scroll.offset().y));
    assert!(at < 0.0, "Page Down moved the document");
    key(vcx, &view, Key::plain(KeyCode::Char(' ')));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let spaced = view.read_with(vcx, |v, _| f32::from(v.dock_scroll.offset().y));
    assert!(spaced < at, "Space pages down, as Page Down does");
    key(vcx, &view, Key::plain(KeyCode::Home));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let top = view.read_with(vcx, |v, _| f32::from(v.dock_scroll.offset().y));
    assert_eq!(top, 0.0, "Home goes to the top");
    key(vcx, &view, Key::plain(KeyCode::Tab));
    for code in [KeyCode::Down, KeyCode::Char('j')] {
        let before = view.read_with(vcx, |v, _| f32::from(v.dock_scroll.offset().y));
        key(vcx, &view, Key::plain(code));
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        let after = view.read_with(vcx, |v, _| f32::from(v.dock_scroll.offset().y));
        assert!(after < before, "{code:?} scrolls the document once it has the keys");
    }
    let focus = |vcx: &mut VisualTestContext| {
        view.read_with(vcx, |v, _| match &v.dialogs.shown {
            Some(Dock::Review(r)) => r.review.focus,
            _ => panic!("the plan is docked"),
        })
    };
    assert_eq!(focus(vcx), mu_front::review::Focus::Body, "scrolling keeps the document's keys");
    key(vcx, &view, Key::plain(KeyCode::End));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    key(vcx, &view, Key::plain(KeyCode::Down));
    assert_eq!(focus(vcx), mu_front::review::Focus::Actions, "Down at the end of the document moves to the actions");
}

/// A model picked from its chip during a turn is accepted and sent to apply at the next step.
#[gpui::test]
fn the_model_chip_switches_at_the_next_step_during_a_turn(cx: &mut TestAppContext) {
    use crate::bridge::SessionIn;
    use crate::views::composer::Chip;
    let (view, vcx) = setup(cx);
    let (session, mut rx) = Session::channel();
    view.update_in(vcx, |v, window, cx| {
        v.session = Some(session);
        v.agent.running = true;
        v.chose(Chip::Model, "anthropic/other", window, cx);
        v.chose(Chip::Thinking, "low", window, cx);
    });
    assert!(matches!(rx.try_recv(), Ok(SessionIn::Command(Command::SetModel(m))) if m == "anthropic/other"));
    assert!(matches!(rx.try_recv(), Ok(SessionIn::Command(Command::SetThinking(_)))));
    let said = view.read_with(vcx, |v, _| notices(v));
    assert!(said.iter().any(|n| n.contains("Switching to anthropic/other at the next step")), "{said:?}");
}

/// "Approve and execute" continues on the role the model control names: the review is docked with the host's
/// plan tiers, and Left picks the role before the current one.
#[gpui::test]
fn approving_a_plan_continues_on_the_role_the_tier_control_names(cx: &mut TestAppContext) {
    use mu_base::events::{ActionInput, ActionSpec, ReviewRequest};
    use mu_front::host::models::Tier;
    use mu_front::keys::KeyCode;
    let (view, vcx) = setup(cx);
    let request = ReviewRequest {
        header: "Plan review".into(),
        title: "T".into(),
        uri: None,
        file: None,
        content: "a plan".into(),
        note: None,
        actions: vec![ActionSpec {
            id: "execute".into(),
            label: "Approve and execute".into(),
            disabled: false,
            input: ActionInput::None,
            keeps_context: false,
            approves: true,
        }],
        default: 0,
        models: true,
        cancel_turn: false,
        cancel_notice: String::new(),
    };
    let tiers = vec![
        Tier { role: "smol".into(), detail: "fast".into(), model: Some("@smol".into()) },
        Tier { role: "default".into(), detail: "the session's".into(), model: None },
    ];
    let (reply, mut answer) = oneshot::channel();
    view.update(vcx, |v, cx| v.open_review(request, reply, None, tiers, cx));
    assert!(view.read_with(vcx, |v, _| matches!(&v.dialogs.shown, Some(Dock::Review(r)) if r.review.slider())));
    key(vcx, &view, Key::plain(KeyCode::Left));
    key(vcx, &view, Key::plain(KeyCode::Enter));
    let choice = answer.try_recv().expect("the decision reached the reply handle");
    assert_eq!((choice.id.as_str(), choice.model.as_deref()), ("execute", Some("@smol")));
}

/// Refining a plan: the action that wants a note opens the field, the typed text goes with Enter, and the
/// decision reaches the agent's reply handle whatever the document's scroll state or the focus was.
#[gpui::test]
fn refining_a_plan_sends_the_note_on_the_reply_handle(cx: &mut TestAppContext) {
    use mu_base::events::{ActionInput, ActionSpec, ReviewRequest};
    use mu_front::keys::KeyCode;
    let (view, vcx) = setup(cx);
    let content = (1..=200).map(|i| format!("{i}. step {i}\n")).collect::<String>();
    let action = |id: &str, label: &str, input| ActionSpec {
        id: id.into(),
        label: label.into(),
        disabled: false,
        input,
        keeps_context: false,
        approves: false,
    };
    let request = ReviewRequest {
        header: "Plan review".into(),
        title: "Long".into(),
        uri: None,
        file: None,
        content,
        note: None,
        actions: vec![
            action("execute", "Approve and execute", ActionInput::None),
            action("park", "Park plan", ActionInput::None),
            action("refine", "Refine plan", ActionInput::Required),
        ],
        default: 0,
        models: false,
        cancel_turn: false,
        cancel_notice: String::new(),
    };
    let (reply, mut answer) = oneshot::channel();
    event(vcx, &view, AgentEvent::Review { request, reply });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    key(vcx, &view, Key::plain(KeyCode::PageDown));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    key(vcx, &view, Key::plain(KeyCode::Char('3')));
    assert!(view.read_with(vcx, |v, _| v.request_docked()), "the note is asked for first");
    for c in "tighter".chars() {
        key(vcx, &view, Key::plain(KeyCode::Char(c)));
    }
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    key(vcx, &view, Key::plain(KeyCode::Enter));
    let choice = answer.try_recv().expect("the decision reached the reply handle");
    assert_eq!((choice.id.as_str(), choice.text.as_deref()), ("refine", Some("tighter")));
    assert!(view.read_with(vcx, |v, _| !v.request_docked()), "answered: the dock closes");
}

#[gpui::test]
fn a_passphrase_is_typed_into_the_dock_and_sent(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    let (tx, mut rx) = oneshot::channel();
    let ask = mu_front::attach::SecretAsk { prompt: "passphrase".into(), reply: tx };
    feed(vcx, &view, SessionOut::Secret(ask));
    for c in "sekrit".chars() {
        key(vcx, &view, Key::plain(KeyCode::Char(c)));
    }
    key(vcx, &view, Key::plain(KeyCode::Backspace));
    key(vcx, &view, Key::plain(KeyCode::Enter));
    let sent = rx.try_recv().expect("answered").expect("a passphrase");
    assert_eq!(sent.as_str(), "sekri", "the last character is removed, the rest is sent");
}

#[gpui::test]
fn a_second_request_waits_behind_the_first(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    let (t1, mut r1) = oneshot::channel();
    let (t2, _r2) = oneshot::channel();
    event(vcx, &view, AgentEvent::Approve { request: approval("bash", "one"), reply: t1 });
    event(vcx, &view, AgentEvent::Approve { request: approval("bash", "two"), reply: t2 });
    view.read_with(vcx, |v, _| assert_eq!(v.dialogs.approvals_len(), 1, "the second one waits"));
    key(vcx, &view, Key::plain(KeyCode::Char('n')));
    key(vcx, &view, Key::plain(KeyCode::Enter));
    assert!(matches!(r1.try_recv(), Ok(ApprovalDecision::Deny { .. })));
    view.read_with(vcx, |v, _| assert!(v.request_docked(), "the next one is docked now"));
}

#[gpui::test]
fn a_dropped_connection_shows_its_state_in_the_dock(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    event(vcx, &view, AgentEvent::Notice("connection lost; reconnecting in 2s (Ctrl-C quits)".into()));
    view.read_with(vcx, |v, _| {
        assert_eq!(v.conn, Some(ConnState::Reconnecting { host: v.host_name.clone(), secs: 2, can_restart: false }));
        assert!(matches!(v.dialogs.shown, Some(Dock::Connection(..))), "the state is the dock");
        assert!(!v.request_docked(), "but no request");
    });
    view.update(vcx, |v, _| {
        let deadline = v.reconnect_at.unwrap();
        v.tick_reconnect(deadline - Duration::from_secs(1));
        assert!(v.dock_line().ends_with("reconnecting in 1s"));
        v.tick_reconnect(deadline);
        assert!(v.dock_line().ends_with("reconnecting…"));
    });
    event(
        vcx,
        &view,
        AgentEvent::Notice(
            "reconnecting failed (attempt 1): ssh: timeout; trying again in 4s · /reconnect retries now, Ctrl-C quits"
                .into(),
        ),
    );
    view.read_with(vcx, |v, _| {
        assert_eq!(
            v.conn,
            Some(ConnState::Reconnecting { host: v.host_name.clone(), secs: 4, can_restart: false }),
            "failed retry updates the backoff countdown"
        );
    });
    event(vcx, &view, AgentEvent::Replay(false));
    view.read_with(vcx, |v, _| assert!(v.conn.is_none(), "live again"));
    event(vcx, &view, AgentEvent::Notice("dropping the connection; reconnecting now…".into()));
    view.read_with(vcx, |v, _| assert!(v.dock_line().ends_with("reconnecting…")));
}

#[gpui::test]
fn repeated_gone_reconnect_failures_give_up_and_offer_restart(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    view.update(vcx, |v, _| {
        v.set_agent_id("dead-1".into());
        v.agent.running = true;
    });
    for (attempt, secs) in [(1, 2), (2, 4)] {
        event(
            vcx,
            &view,
            AgentEvent::Notice(format!(
                "reconnecting failed (attempt {attempt}): no agent with a session starting dead-1 is running; trying again in {secs}s · /reconnect retries now, Ctrl-C quits"
            )),
        );
        view.read_with(vcx, |v, _| {
            assert_eq!(
                v.conn,
                Some(ConnState::Reconnecting { host: v.host_name.clone(), secs, can_restart: true }),
                "early attempts stay reconnecting with Restart offered"
            );
        });
    }
    event(
        vcx,
        &view,
        AgentEvent::Notice(
            "reconnecting failed (attempt 3): no agent with a session starting dead-1 is running; trying again in 8s · /reconnect retries now, Ctrl-C quits"
                .into(),
        ),
    );
    view.read_with(vcx, |v, _| {
        assert_eq!(v.conn, Some(ConnState::Exited { host: v.host_name.clone(), can_restart: true }));
        assert!(v.ended && !v.agent.running, "marks ended and stops showing a running turn");
    });

    // Pressing Enter requests a restart; Esc during Restarting cancels back to Exited.
    let events = Rc::new(RefCell::new(Vec::new()));
    let seen = events.clone();
    let _sub = vcx.update(|_, cx| {
        cx.subscribe(&view, move |_, ev: &SessionEvent, _| match ev {
            SessionEvent::RestartAgent => seen.borrow_mut().push("restart"),
            SessionEvent::CancelStart => seen.borrow_mut().push("cancel"),
            _ => {}
        })
    });
    view.update_in(vcx, |v, window, cx| v.dock_press(Press::Primary, window, cx));
    view.read_with(vcx, |v, _| {
        assert_eq!(v.conn, Some(ConnState::Restarting { host: v.host_name.clone() }));
        assert_eq!(events.borrow().as_slice(), ["restart"]);
    });
    view.update_in(vcx, |v, window, cx| v.dock_press(Press::Cancel, window, cx));
    view.read_with(vcx, |v, _| {
        assert_eq!(v.conn, Some(ConnState::Exited { host: v.host_name.clone(), can_restart: true }));
        assert_eq!(events.borrow().as_slice(), ["restart", "cancel"]);
    });
}

#[gpui::test]
fn a_tile_with_nothing_to_restart_keeps_retrying_when_the_agent_is_gone(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    for attempt in 1..=5 {
        event(
            vcx,
            &view,
            AgentEvent::Notice(format!(
                "reconnecting failed (attempt {attempt}): no agent with a session starting x is running; trying again in 8s"
            )),
        );
    }
    view.read_with(vcx, |v, _| {
        assert_eq!(v.conn, Some(ConnState::Reconnecting { host: v.host_name.clone(), secs: 8, can_restart: false }));
    });
}

#[gpui::test]
fn a_terminal_takes_the_keys_while_it_is_open(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    let (input, mut keys) = tokio::sync::mpsc::unbounded_channel();
    let (reply, _size) = oneshot::channel();
    event(vcx, &view, AgentEvent::PtyOpen { id: "p1".into(), input, reply });
    view.read_with(vcx, |v, _| assert!(v.agent.pty.is_some() && !v.wants_composer(), "the terminal has the keys"));
    vcx.simulate_keystrokes("x");
    assert!(matches!(keys.try_recv(), Ok(PtyInput::Bytes(b)) if b == b"x"), "the key went to the program");
}

#[gpui::test]
fn reply_picker_quotes_one_sentence_and_skips_trailing_notices(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::keys::install(cx, &mu_base::config::MuKeys::default());
    });
    let (view, vcx) = setup(cx);
    event(vcx, &view, AgentEvent::Text("First sentence. Second sentence.".into()));
    event(vcx, &view, AgentEvent::BlockEnd);
    event(vcx, &view, AgentEvent::Notice("done".into()));
    vcx.simulate_keystrokes("ctrl-r home enter");
    view.read_with(vcx, |v, cx| {
        assert_eq!(v.composer.read(cx).text(cx).trim(), "> First sentence.");
        assert!(v.wants_composer());
    });
}

#[gpui::test]
fn reply_picker_opens_the_clicked_reply_even_when_a_paragraph_repeats(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    for first in ["Original.", "Later."] {
        event(vcx, &view, AgentEvent::Text(format!("{first}\n\nSame ending.")));
        event(vcx, &view, AgentEvent::BlockEnd);
    }
    view.update_in(vcx, |v, window, cx| {
        let id = v.agent.entries()[1].id;
        v.open_reply(Some(id), window, cx);
    });
    vcx.simulate_keystrokes("home enter");
    view.read_with(vcx, |v, cx| assert_eq!(v.composer.read(cx).text(cx).trim(), "> Original."));
}

#[test]
fn a_retry_wait_reads_its_seconds_from_the_reconnect_notice() {
    assert_eq!(retry_secs(&mu_front::attach::reconnect_notice(Duration::ZERO, "")), Some(0));
    assert_eq!(retry_secs("connection lost; reconnecting in 2s (Ctrl-C quits)"), Some(2));
    assert_eq!(retry_secs("connection lost; reconnecting in 30s (Ctrl-C quits)"), Some(30));
    assert_eq!(retry_secs("not connected: waiting to reconnect"), None);
    let sent = mu_front::attach::reconnect_notice(Duration::from_secs(7), "/reconnect retries now, Ctrl-C quits");
    assert_eq!(retry_secs(&sent), Some(7));
    let failed = "reconnecting failed (attempt 2): no agent with a session starting abc is running; trying again in 4s · /reconnect retries now, Ctrl-C quits";
    assert_eq!(reconnect_info(failed), Some(ReconnectInfo { secs: 4, attempts: 2, gone: true }));
    let stale_sock = "reconnecting failed (attempt 3): cannot connect to /tmp/abc.sock: Connection refused (os error 111); trying again in 8s · /reconnect retries now, Ctrl-C quits";
    assert_eq!(reconnect_info(stale_sock), Some(ReconnectInfo { secs: 8, attempts: 3, gone: true }));
    let network = "reconnecting failed (attempt 3): ssh: connect to host devbox: Operation timed out; trying again in 8s · /reconnect retries now, Ctrl-C quits";
    assert_eq!(reconnect_info(network), Some(ReconnectInfo { secs: 8, attempts: 3, gone: false }));
}

fn connected_info() -> HostInfo {
    serde_json::from_value(json!({"home": "/h", "profile_home": "/p", "tmp": "/t", "cwd": "/work"})).unwrap()
}

#[gpui::test]
fn a_program_the_window_runs_shows_its_line_and_its_exit_returns_the_text(cx: &mut TestAppContext) {
    use crate::child::Editors;
    let dir = mu_testutil::tmp();
    let program = dir.path().join("visual.sh");
    mu_testutil::write_executable(&program, "#!/bin/sh\nsleep 30\n");
    let (view, vcx) = setup(cx);
    // The program's own thread wakes the window's task: the scheduler must not call that a nondeterministic test.
    vcx.executor().allow_parking();
    view.update(vcx, |v, _| v.editors = Editors { visual: Some(program.display().to_string()), editor: None });
    view.update_in(vcx, |v, window, cx| v.edit_composer(window, cx));
    // The private file is written in the background, and the program starts when it is there.
    vcx.run_until_parked();
    view.read_with(vcx, |v, _| {
        assert_eq!(v.child_line().map(|(line, _)| line), Some("Editing in visual.sh…".to_string()));
        assert!(!v.wants_composer(), "the program holds the window");
    });
    // The program's file is the composer's text, which the editor saves before it exits.
    let file = view.read_with(vcx, |v, _| match v.child.as_ref().map(|c| &c.then) {
        Some(ChildThen::ComposerEdit(path)) => path.clone(),
        _ => panic!("the composer's text is the program's file"),
    });
    std::fs::write(&file, "edited text\n").unwrap();
    let exit = <std::process::ExitStatus as std::os::unix::process::ExitStatusExt>::from_raw(0);
    view.update_in(vcx, |v, window, cx| v.child_event(ChildEvent::Exited(Ok(exit)), window, cx));
    // What the exit means reads the file in the background.
    vcx.run_until_parked();
    view.read_with(vcx, |v, cx| {
        assert!(v.child_line().is_none() && v.child.is_none(), "the program is done");
        assert_eq!(v.composer.read(cx).text(cx), "edited text", "its text is the composer's");
    });
}

/// No offered slash command is a stub: every built-in the app lists runs, and none ends in a "not available" notice.
#[gpui::test]
fn every_offered_slash_command_has_a_handler(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    for name in palette::APP_COMMANDS {
        let before = view.read_with(vcx, |v, _| notices(v).len());
        view.update_in(vcx, |v, window, cx| v.slash(name, window, cx));
        vcx.run_until_parked();
        let said = view.read_with(vcx, |v, _| notices(v).split_off(before));
        assert!(
            !said.iter().any(|t| t.contains("not available") || t.contains("does not take")),
            "/{name} is offered but not handled: {said:?}"
        );
    }
}

/// A built-in the app does not run says so when typed, and is not offered; a skill or user command is expanded by
/// the host, so it is offered.
#[gpui::test]
fn commands_the_app_does_not_run_are_not_offered(cx: &mut TestAppContext) {
    let entry = |name: &str| mu_front::host::complete::Entry {
        name: name.into(),
        desc: String::new(),
        needs_arg: false,
        args: Vec::new(),
        arg_descs: Vec::new(),
        paths: false,
        sub: Vec::new(),
    };
    let names = |v: Vec<mu_front::host::complete::Entry>| v.into_iter().map(|e| e.name).collect::<Vec<_>>();
    assert_eq!(
        names(palette::offered(vec![
            entry("roles"),
            entry("model"),
            entry("modelset"),
            entry("skill:deploy"),
            entry("hotkeys"),
        ])),
        ["roles", "model", "modelset", "skill:deploy"]
    );
    let mut legacy = vec![entry("model"), entry("switch")];
    palette::normalize_model_commands(&mut legacy);
    assert_eq!(names(palette::offered(legacy)), ["roles", "model"]);
    let (view, vcx) = setup(cx);
    view.update_in(vcx, |v, window, cx| v.slash("hotkeys", window, cx));
    let said = view.read_with(vcx, |v, _| notices(v));
    assert!(said.iter().any(|t| t == "/hotkeys is not available in the desktop app"), "{said:?}");
}

#[gpui::test]
fn slash_arguments_reach_setup_and_remote_busy_commands_are_refused(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    let commands = Rc::new(RefCell::new(Vec::new()));
    let seen = commands.clone();
    let role_editors = Rc::new(RefCell::new(0));
    let opened = role_editors.clone();
    let _sub = vcx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &SessionEvent, _| match event {
            SessionEvent::SetupCommand { name, arg } => seen.borrow_mut().push((name.clone(), arg.clone())),
            SessionEvent::Setup(setup::Start::Models) => *opened.borrow_mut() += 1,
            _ => {}
        })
    });
    view.update_in(vcx, |v, window, cx| v.slash("roles", window, cx));
    assert_eq!(*role_editors.borrow(), 1, "/roles opens the role editor");
    for line in [
        "/theme  dark",
        "roles @writer",
        "modelset work",
        "login chatgpt",
        "logout provider",
        "mcp enable server",
        "context",
        "context trust ~/notes",
    ] {
        view.update_in(vcx, |v, window, cx| v.slash(line, window, cx));
    }
    assert_eq!(
        *commands.borrow(),
        [
            ("theme", "dark"),
            ("roles", "@writer"),
            ("modelset", "work"),
            ("login", "chatgpt"),
            ("logout", "provider"),
            ("mcp", "enable server"),
            ("context", ""),
            ("context", "trust ~/notes")
        ]
        .map(|(name, arg)| (name.to_string(), arg.to_string()))
    );
    view.update(vcx, |v, _| {
        v.host_name = "a-remote-host".into();
        v.agent.running = true;
    });
    for line in ["roles @writer", "login provider", "logout provider", "mcp test server"] {
        view.update_in(vcx, |v, window, cx| v.slash(line, window, cx));
    }
    assert_eq!(commands.borrow().len(), 12, "remote setup commands run while a turn is active");
    view.read_with(vcx, |v, _| {
        assert!(!notices(v).iter().any(|n| n.as_str() == mu_front::commands::BUSY));
    });
    view.update_in(vcx, |v, window, cx| v.slash("copy invalid", window, cx));
    view.read_with(vcx, |v, _| assert!(notices(v).iter().any(|n| n == "Usage: /copy [code|cmd|link|local]")));
}

#[gpui::test]
fn schedule_lists_cancels_and_ignores_cancelled_timers(cx: &mut TestAppContext) {
    use crate::bridge::SessionIn;
    let (view, vcx) = setup(cx);
    let (session, mut rx) = Session::channel();
    view.update(vcx, |v, _| {
        v.session = Some(session);
        v.agent.status.model_id = "provider/model".into();
    });
    for line in ["schedule 2s later", "schedule 1s first", "schedule list", "schedule cancel 1", "schedule list"] {
        view.update_in(vcx, |v, window, cx| v.slash(line, window, cx));
    }
    view.read_with(vcx, |v, _| {
        let said = notices(v);
        assert!(
            said.iter()
                .any(|n| n.contains("1 · in") && n.contains("first") && n.contains("2 · in") && n.contains("later"))
        );
        assert!(said.iter().any(|n| n == "Cancelled: first"));
        assert!(said.iter().any(|n| n.starts_with("1 · in") && n.ends_with("later")));
    });
    view.update_in(vcx, |v, window, cx| v.slash("schedule cancel all", window, cx));
    vcx.run_until_parked();
    vcx.executor().advance_clock(Duration::from_secs(3));
    vcx.run_until_parked();
    view.update_in(vcx, |v, window, cx| v.slash("schedule list", window, cx));
    view.read_with(vcx, |v, _| assert_eq!(notices(v).last().unwrap(), "No scheduled prompts"));
    assert!(!matches!(rx.try_recv(), Ok(SessionIn::Command(_))));
}

#[gpui::test]
fn scheduled_prompt_waits_for_turn_end_then_is_sent_once(cx: &mut TestAppContext) {
    use crate::bridge::SessionIn;
    let (view, vcx) = setup(cx);
    let (session, mut rx) = Session::channel();
    view.update(vcx, |v, _| {
        v.session = Some(session);
        v.agent.status.model_id = "provider/model".into();
        v.agent.running = true;
    });
    view.update_in(vcx, |v, window, cx| v.slash("schedule 1s follow up", window, cx));
    vcx.run_until_parked();
    vcx.executor().advance_clock(Duration::from_secs(1));
    vcx.run_until_parked();
    view.update_in(vcx, |v, window, cx| v.slash("schedule list", window, cx));
    view.read_with(vcx, |v, _| {
        assert!(notices(v).iter().any(|n| n.contains("waiting for the turn to end") && n.contains("follow up")));
    });
    assert!(rx.try_recv().is_err());
    event(vcx, &view, AgentEvent::TurnEnd { aborted: false });
    assert!(matches!(rx.try_recv(), Ok(SessionIn::Command(Command::Prompt(input))) if input.text == "follow up"));
    view.read_with(vcx, |v, _| assert!(v.agent.running));
    view.update_in(vcx, |v, window, cx| v.slash("schedule list", window, cx));
    view.read_with(vcx, |v, _| assert_eq!(notices(v).last().unwrap(), "No scheduled prompts"));
    assert!(rx.try_recv().is_err());
}

fn presence_told(rx: &mut UnboundedReceiver<crate::bridge::SessionIn>) -> Vec<bool> {
    let mut told = Vec::new();
    while let Ok(crate::bridge::SessionIn::Command(Command::Presence(on))) = rx.try_recv() {
        told.push(on);
    }
    told
}

#[test]
fn presence_is_sent_on_change_and_pulses_are_throttled() {
    use super::presence::{PULSE_EVERY, Presence};
    let t0 = Instant::now();
    let mut p = Presence::default();
    assert_eq!(p.due(false, t0), None, "nothing to retract before the agent was told anything");
    assert_eq!(p.due(true, t0), Some(true));
    p.told(true, t0);
    assert_eq!(p.due(true, t0 + PULSE_EVERY / 2), None, "a pulse inside the throttle is dropped");
    assert_eq!(p.due(true, t0 + PULSE_EVERY), Some(true));
    assert_eq!(p.due(false, t0), Some(false), "blur is never throttled");
    p.told(false, t0);
    assert_eq!(p.due(false, t0 + PULSE_EVERY), None, "blur is sent once");
    assert_eq!(p.due(true, t0), Some(true), "a return is never throttled");
    p.told(true, t0);
    p.forget();
    assert_eq!(p.due(true, t0), Some(true), "a new connection is told again");
}

#[gpui::test]
fn the_agent_is_told_when_the_user_arrives_and_leaves_the_tile(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    let (session, mut rx) = Session::channel();
    // `setup` leaves the tile focused; an attach tells the agent so.
    view.update_in(vcx, |v, window, cx| v.attach(session, window, cx));
    assert_eq!(presence_told(&mut rx), [true], "attaching to a focused tile says the user is there");

    view.update_in(vcx, |v, window, cx| v.set_window_active(false, window, cx));
    assert_eq!(presence_told(&mut rx), [false], "a deactivated window");
    view.update_in(vcx, |v, window, cx| v.set_window_active(true, window, cx));
    assert_eq!(presence_told(&mut rx), [true]);

    view.update_in(vcx, |v, window, cx| v.set_tile(false, true, window, cx));
    assert_eq!(presence_told(&mut rx), [false], "another tile has the focus");
    // Dimming alone is not the user coming back.
    view.update_in(vcx, |v, window, cx| v.set_tile(false, false, window, cx));
    view.update(vcx, |v, _| v.pulse_presence());
    assert!(presence_told(&mut rx).is_empty(), "an unfocused tile neither pulses nor repeats a blur");

    view.update_in(vcx, |v, window, cx| v.set_tile(true, false, window, cx));
    assert_eq!(presence_told(&mut rx), [true]);
    view.update_in(vcx, |v, window, cx| v.set_visible(false, window, cx));
    assert_eq!(presence_told(&mut rx), [false], "a tile of another tab");
}

#[gpui::test]
fn an_inactive_window_does_not_pulse_and_a_draft_is_not_told(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    let (session, mut rx) = Session::channel();
    view.update_in(vcx, |v, window, cx| {
        v.attach(session, window, cx);
        v.set_window_active(false, window, cx);
    });
    presence_told(&mut rx);
    view.update(vcx, |v, _| v.pulse_presence());
    assert!(presence_told(&mut rx).is_empty(), "no action reaches a window that is not active");

    view.update_in(vcx, |v, window, cx| {
        v.make_draft(DraftSettings::default(), None, window, cx);
        v.set_window_active(true, window, cx);
    });
    assert!(presence_told(&mut rx).is_empty(), "a tile with no agent yet has no one to tell");
}

#[gpui::test]
fn a_stalled_request_shows_no_phase_and_restarts_only_while_it_is_live(cx: &mut TestAppContext) {
    use crate::bridge::SessionIn;
    use mu_base::request::RequestUpdate;

    let (view, vcx) = setup(cx);
    let (session, mut rx) = Session::channel();
    view.update(vcx, |v, _| {
        v.session = Some(session);
        v.still = true;
    });
    event(vcx, &view, AgentEvent::TurnStart);
    view.update(vcx, |v, cx| {
        let at = Instant::now() - Duration::from_secs(120);
        let sent = AgentEvent::Request(RequestUpdate::Sent { model: "anthropic/test".into() });
        v.agent.on_event_at(sent, at);
        cx.notify();
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("request-phase").is_none());
    assert!(vcx.debug_bounds("restart-request").is_none());
    view.update_in(vcx, |v, window, cx| v.on_run(&Run { ctx: "chat", name: "restart_request" }, window, cx));
    assert!(matches!(rx.try_recv(), Ok(SessionIn::Command(Command::RestartRequest))));

    event(vcx, &view, AgentEvent::Request(RequestUpdate::Ended));
    view.update_in(vcx, |v, window, cx| {
        assert!(v.running());
        v.on_run(&Run { ctx: "chat", name: "restart_request" }, window, cx);
    });
    assert!(rx.try_recv().is_err(), "retry must do nothing while only the turn is still running");
}

#[gpui::test]
fn model_retry_review_deliver_cd_and_refresh_send_their_commands(cx: &mut TestAppContext) {
    use crate::bridge::SessionIn;
    use mu_base::events::{PlanMeta, Status};

    let (view, vcx) = setup(cx);
    let (session, mut rx) = Session::channel();
    let host = session.host();
    view.update(vcx, |v, _| {
        v.session = Some(session);
        v.host = Some(host);
        v.cwd = PathBuf::from("/work/repo");
        v.agent.set_home(Some("/home/me".into()));
    });
    let next_cmd = |rx: &mut UnboundedReceiver<SessionIn>| match rx.try_recv() {
        Ok(SessionIn::Command(c)) => c,
        _ => panic!("expected command"),
    };

    view.update_in(vcx, |v, window, cx| v.slash("model @writer", window, cx));
    assert!(matches!(next_cmd(&mut rx), Command::SetModel(id) if id == "@writer"));

    view.update_in(vcx, |v, window, cx| v.slash("retry", window, cx));
    assert!(matches!(next_cmd(&mut rx), Command::Retry));

    view.update_in(vcx, |v, window, cx| v.slash("handoff --local", window, cx));
    assert!(matches!(next_cmd(&mut rx), Command::Handoff));

    view.update_in(vcx, |v, window, cx| v.slash("review check edge cases", window, cx));
    assert!(matches!(next_cmd(&mut rx), Command::Review(Some(f)) if f == "check edge cases"));
    view.read_with(vcx, |v, _| assert!(v.agent.running, "/review starts a turn"));

    // Non-busy_ok commands are refused while a turn runs; /model and /refresh queue with a notice,
    // and bare /cd prints the working directory.
    for cmd in ["retry", "review", "deliver p1", "cd /tmp", "fork", "rewind", "handoff --local"] {
        let before = view.read_with(vcx, |v, _| notices(v).len());
        view.update_in(vcx, |v, window, cx| v.slash(cmd, window, cx));
        let said = view.read_with(vcx, |v, _| notices(v).split_off(before));
        assert!(said.iter().any(|t| t == mu_front::commands::BUSY), "/{cmd} while busy: {said:?}");
    }
    view.update_in(vcx, |v, window, cx| v.slash("cd", window, cx));
    view.read_with(vcx, |v, _| assert_eq!(notices(v).last().unwrap(), "/work/repo"));
    view.update_in(vcx, |v, window, cx| v.slash("model @writer", window, cx));
    assert!(matches!(next_cmd(&mut rx), Command::SetModel(id) if id == "@writer"));
    view.read_with(vcx, |v, _| {
        assert!(notices(v).iter().any(|t| t.contains("Switching to @writer at the next step")));
    });
    view.update_in(vcx, |v, window, cx| v.slash("refresh", window, cx));
    assert!(matches!(next_cmd(&mut rx), Command::RefreshStatus));
    view.update_in(vcx, |v, window, cx| v.slash("reload", window, cx));
    assert!(matches!(next_cmd(&mut rx), Command::ReloadConfig));
    view.read_with(vcx, |v, _| {
        assert!(notices(v).iter().any(|t| t.contains("Status refresh queued")));
    });

    view.update(vcx, |v, _| v.agent.running = false);
    view.update_in(vcx, |v, window, cx| v.slash("refresh bogus", window, cx));
    view.read_with(vcx, |v, _| {
        assert!(
            v.agent
                .entries()
                .iter()
                .any(|e| matches!(&e.block, Block::Error { text } if text.contains("Usage: /refresh")))
        );
    });

    // /cd bare shows cwd; /cd <path> expands ~ against the agent's home or joins cwd.
    view.update_in(vcx, |v, window, cx| v.slash("cd", window, cx));
    view.read_with(vcx, |v, _| assert!(notices(v).iter().any(|t| t == "/work/repo")));
    view.update_in(vcx, |v, window, cx| v.slash("cd sub", window, cx));
    assert!(matches!(next_cmd(&mut rx), Command::SetCwd(p) if p == std::path::Path::new("/work/repo/sub")));
    view.update_in(vcx, |v, window, cx| v.slash("cd ~/other", window, cx));
    assert!(matches!(next_cmd(&mut rx), Command::SetCwd(p) if p == std::path::Path::new("/home/me/other")));

    // /deliver <id> sends Deliver directly; bare /deliver lists plans and opens Kind::Deliver.
    view.update_in(vcx, |v, window, cx| v.slash("deliver plan-7", window, cx));
    assert!(matches!(next_cmd(&mut rx), Command::Deliver(id) if id == "plan-7"));

    let picked_kind = Rc::new(RefCell::new(None::<Kind>));
    let slot = picked_kind.clone();
    let _sub = vcx.update(|_, cx| {
        cx.subscribe(&view, move |_, e, _| {
            if let SessionEvent::Picker { kind, .. } = e {
                *slot.borrow_mut() = Some(*kind);
            }
        })
    });
    view.update_in(vcx, |v, window, cx| v.slash("deliver", window, cx));
    assert!(matches!(next_cmd(&mut rx), Command::ListPlans));
    event(
        vcx,
        &view,
        AgentEvent::PlanList(vec![PlanMeta {
            id: "plan-9".into(),
            title: "Ship charts".into(),
            status: Status::Pending,
            repo: PathBuf::from("/work/repo"),
            base: None,
            read: vec![],
            session: None,
            created: "2026-12-06T00:00:00Z".into(),
            updated: "2026-12-06T00:00:00Z".into(),
            hash: "h".into(),
            approved: None,
            mode: "plan".into(),
        }]),
    );
    assert_eq!(*picked_kind.borrow(), Some(Kind::Deliver));
    view.update_in(vcx, |v, window, cx| v.pick(Kind::Deliver, "plan-9", window, cx));
    assert!(matches!(next_cmd(&mut rx), Command::Deliver(id) if id == "plan-9"));
}

#[gpui::test]
fn session_skills_and_plugins_report_state_in_notices(cx: &mut TestAppContext) {
    use crate::bridge::{HostProxy, SessionIn};
    use mu_base::events::CacheStatus;
    use mu_front::host::completion::{PLUGINS, PluginRow, SKILLS, SkillRow};

    let (view, vcx) = setup(cx);
    let (tx, mut calls) = tokio::sync::mpsc::unbounded_channel();
    view.update(vcx, |v, _| {
        v.host = Some(HostProxy::new(tx));
        v.agent.status.session_path = Some("/tmp/s1.jsonl".into());
        v.agent.status.title = Some("GUI parity".into());
        v.agent.status.local_dir = Some("/tmp/local".into());
        v.agent.status.cache = Some(CacheStatus {
            input: 100,
            cache_read: 900,
            cache_write: 0,
            at_ms: mu_base::message::now_ms(),
            changed: None,
        });
    });

    view.update_in(vcx, |v, window, cx| v.slash("session", window, cx));
    view.read_with(vcx, |v, _| {
        let last = notices(v).pop().expect("session notice");
        assert!(last.contains("/tmp/s1.jsonl"), "{last}");
        assert!(last.contains("GUI parity"), "{last}");
        assert!(last.contains("local://  /tmp/local"), "{last}");
        assert!(last.contains("Prompt cache: last reply read 90%"), "{last}");
    });

    view.update_in(vcx, |v, window, cx| v.slash("skills", window, cx));
    vcx.run_until_parked();
    match calls.try_recv() {
        Ok(SessionIn::HostCall { name, reply, .. }) if name == SKILLS => {
            let rows = vec![SkillRow { name: "wt".into(), hidden: false, description: "Worktree flow".into() }];
            let _ = reply.send(Ok(serde_json::to_value(&rows).unwrap()));
        }
        _ => panic!("expected SKILLS call"),
    }
    vcx.run_until_parked();
    view.read_with(vcx, |v, _| {
        assert!(notices(v).iter().any(|t| t == "wt: Worktree flow"), "{:?}", notices(v));
    });

    view.update_in(vcx, |v, window, cx| v.slash("plugins", window, cx));
    vcx.run_until_parked();
    match calls.try_recv() {
        Ok(SessionIn::HostCall { name, reply, .. }) if name == PLUGINS => {
            let rows = vec![PluginRow {
                name: "ghost".into(),
                label: "Ghost text".into(),
                running: true,
                extra: "ready".into(),
            }];
            let _ = reply.send(Ok(serde_json::to_value(&rows).unwrap()));
        }
        _ => panic!("expected PLUGINS call"),
    }
    vcx.run_until_parked();
    view.read_with(vcx, |v, _| {
        assert!(notices(v).iter().any(|t| t == "ghost · Ghost text · running · ready"), "{:?}", notices(v));
    });
}

/// The frame loop runs only while something on screen moves: a clock once a second, a reveal at the frame rate, and
/// nothing for an idle tile or one that is not on screen.
#[gpui::test]
fn the_frame_loop_runs_only_while_something_moves(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    view.read_with(vcx, |v, _| assert_eq!(v.pace(), Pace::Still, "an idle tile ticks nothing"));
    event(vcx, &view, AgentEvent::TurnStart);
    view.read_with(vcx, |v, _| assert_eq!(v.pace(), Pace::Clock, "a turn waiting on the model: its elapsed time"));
    view.update_in(vcx, |v, window, cx| v.set_visible(false, window, cx));
    view.read_with(vcx, |v, _| assert_eq!(v.pace(), Pace::Still, "a tile that is not on screen"));
    view.update_in(vcx, |v, window, cx| v.set_visible(true, window, cx));
    view.update_in(vcx, |v, window, cx| v.set_window_active(false, window, cx));
    view.read_with(vcx, |v, _| assert_eq!(v.pace(), Pace::Still, "an inactive window ticks nothing"));
    view.update_in(vcx, |v, window, cx| v.set_window_active(true, window, cx));
    view.read_with(vcx, |v, _| assert_eq!(v.pace(), Pace::Clock, "returning focus resumes the clock"));
}

#[gpui::test]
fn idle_sessions_read_tree_spend_once_without_polling(cx: &mut TestAppContext) {
    use crate::bridge::SessionIn;
    use mu_front::host::sessions::{Spend, TREE_COST};

    let (view, vcx) = setup(cx);
    let (tx, mut calls) = unbounded_channel();
    view.update(vcx, |v, _| v.host = Some(HostProxy::new(tx)));
    event(
        vcx,
        &view,
        AgentEvent::Status(mu_base::events::StatusSnapshot {
            session_path: Some("/tmp/idle-session.jsonl".into()),
            ..Default::default()
        }),
    );
    vcx.run_until_parked();
    let SessionIn::HostCall { name, reply, .. } = calls.try_recv().expect("initial tree_cost read") else {
        panic!("expected a host call");
    };
    assert_eq!(name, TREE_COST);
    reply.send(Ok(json!(Spend::default()))).unwrap();
    vcx.run_until_parked();

    vcx.executor().advance_clock(crate::limits::CHILD_USAGE_POLL * 3);
    vcx.run_until_parked();
    assert!(calls.try_recv().is_err(), "an idle session with no running subagents must not keep polling tree_cost");
}

#[gpui::test]
fn text_being_revealed_runs_the_frame_loop_at_the_frame_rate(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let (view, vcx) = cx.add_window_view(|window, cx| {
        SessionView::new(
            AgentView::new(true, true),
            Rc::new(Keymap::defaults()),
            Theme::build(0),
            Home::from_env(),
            window,
            cx,
        )
    });
    event(vcx, &view, AgentEvent::TurnStart);
    event(vcx, &view, AgentEvent::Text("a long reply that is revealed a few characters at a time".into()));
    view.read_with(vcx, |v, _| assert_eq!(v.pace(), Pace::Reveal));
}

/// What a model's message that thinks, says something and then calls a tool streams as, with the reply revealed a
/// few characters at a time: all of it is in the transcript, text before the call.
#[gpui::test]
fn text_a_reply_says_before_its_tool_call_stays_when_the_call_starts(cx: &mut TestAppContext) {
    a_reply_that_thinks_says_something_and_calls_a_tool(cx, true);
}

/// The same with thinking folded away, as the app shows it by default ("Thought for 0s"), and with the prompt
/// that was sent while a tool ran taken in between the tool's result and the reply.
#[gpui::test]
fn text_before_a_tool_call_stays_when_thinking_is_hidden(cx: &mut TestAppContext) {
    a_reply_that_thinks_says_something_and_calls_a_tool(cx, false);
}

fn a_reply_that_thinks_says_something_and_calls_a_tool(cx: &mut TestAppContext, show_thinking: bool) {
    cx.update(gpui_component::init);
    let (view, vcx) = cx.add_window_view(|window, cx| {
        SessionView::new(
            AgentView::new(show_thinking, true),
            Rc::new(Keymap::defaults()),
            Theme::build(0),
            Home::from_env(),
            window,
            cx,
        )
    });
    let said = "One job, bg_372: a loop that runs the failing test twelve times.";
    event(vcx, &view, AgentEvent::TurnStart);
    event(
        vcx,
        &view,
        AgentEvent::ToolStart {
            id: "b".into(),
            name: "bash".into(),
            args: json!({"command": "sleep 60", "async": true}),
            builtin: true,
        },
    );
    event(
        vcx,
        &view,
        AgentEvent::ToolEnd {
            id: "b".into(),
            name: "bash".into(),
            output: mu_base::tool::ToolOutput::ok("started job"),
        },
    );
    event(
        vcx,
        &view,
        AgentEvent::UserPrompt { text: "what are you running now?".into(), images: vec![], command: None },
    );
    event(vcx, &view, AgentEvent::Thinking("answer what is running".into()));
    event(vcx, &view, AgentEvent::Thought { secs: 0 });
    event(vcx, &view, AgentEvent::Text(said.into()));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    event(vcx, &view, AgentEvent::ToolCallStart { id: "w".into(), name: "wait".into(), builtin: true });
    event(vcx, &view, AgentEvent::ToolCallDelta { id: "w".into(), json: "{\"ids\":[\"bg_372\"]}".into() });
    event(vcx, &view, AgentEvent::BlockEnd);
    event(
        vcx,
        &view,
        AgentEvent::ToolStart { id: "w".into(), name: "wait".into(), args: json!({"ids": ["bg_372"]}), builtin: true },
    );
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    view.read_with(vcx, |v, _| {
        let prose: Vec<&str> = v
            .agent
            .entries()
            .iter()
            .filter_map(|e| match &e.block {
                Block::Prose { md, .. } => Some(md.src.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(prose, [said], "the reply's text is in the transcript: {:?}", v.agent.entries().len());
        assert!(v.unit_keys.len() >= 3, "the list has the thought, the text and the call: {:?}", v.unit_keys);
    });
}

/// A transcript of thousands of units builds only those in view, however long it is, and a frame builds the same
/// few again and again (the list keeps the rest as heights).
#[gpui::test]
fn a_long_transcript_builds_only_the_units_in_view(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    event(vcx, &view, AgentEvent::Replay(true));
    for i in 0..3000 {
        event(vcx, &view, AgentEvent::Notice(format!("note {i}")));
    }
    event(vcx, &view, AgentEvent::Replay(false));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let built = crate::views::transcript::BUILT.with(|n| n.replace(0));
    assert!(built > 0, "something is drawn");
    assert!(built < 300, "{built} units built for a screen of a 3000-unit transcript");
    let at_end = view.read_with(vcx, |v, _| v.list.is_following_tail());
    assert!(at_end, "the list follows the end");
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let again = crate::views::transcript::BUILT.with(|n| n.replace(0));
    assert!(again < 100, "{again} units built for a second frame");
}

#[gpui::test]
fn queued_text_does_not_redraw_the_transcript_before_the_next_frame(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    view.update(vcx, |v, _| v.set_smooth_streaming(true));
    event(vcx, &view, AgentEvent::TurnStart);
    event(vcx, &view, AgentEvent::Text("first ".into()));
    let draw = |vcx: &mut VisualTestContext| vcx.update(|window, cx| window.draw(cx).clear(cx));
    draw(vcx);
    let before = crate::pane::draws("transcript");
    event(vcx, &view, AgentEvent::Text("second".into()));
    draw(vcx);
    assert_eq!(crate::pane::draws("transcript"), before, "the second chunk is still queued");
    event(vcx, &view, AgentEvent::BlockEnd);
    draw(vcx);
    assert!(crate::pane::draws("transcript") > before);
    view.read_with(vcx, |v, _| assert_eq!(v.agent.replies(), ["first second"]));
}

/// A reply streaming into a 2,000-unit transcript builds only the units in view for each frame, the streaming
/// text's parse is kept for as long as it does not change, and an idle window does nothing at all.
#[gpui::test]
fn a_streaming_reply_in_a_long_session_costs_a_few_units_a_frame(cx: &mut TestAppContext) {
    use crate::views::transcript::BUILT;
    let (view, vcx) = setup(cx);
    event(vcx, &view, AgentEvent::Replay(true));
    for i in 0..2000 {
        event(vcx, &view, AgentEvent::Notice(format!("note {i}")));
    }
    event(vcx, &view, AgentEvent::Replay(false));
    event(vcx, &view, AgentEvent::TurnStart);
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    BUILT.with(|n| n.set(0));
    let mut most = 0;
    for i in 0..100 {
        event(vcx, &view, AgentEvent::Text(format!("word{i} ")));
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        most = most.max(BUILT.with(|n| n.replace(0)));
    }
    // The test window is 1920 x 1080: about 85 one-line units are in view.
    assert!(most < 120, "a frame of a streaming reply built {most} units");
    // Nothing changed: the next frame reuses everything, so it builds only what is in view, and sets nothing going.
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let idle = BUILT.with(|n| n.replace(0));
    assert!(idle < 120, "an idle frame built {idle} units");
    view.read_with(vcx, |v, _| assert_eq!(v.pace(), Pace::Clock, "waiting on the model: a clock, once a second"));
}

/// A tile attaching to another machine says so, in the dock, with a way to give up; one attaching here shows
/// nothing, since that takes no time.
#[gpui::test]
fn attaching_to_another_machine_shows_the_connection_dock_and_attaching_here_does_not(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    view.update_in(vcx, |v, window, cx| v.settle(window, cx));
    assert_eq!(view.read_with(vcx, |v, _| v.dock_name()), "none", "attaching to this machine");
    view.update_in(vcx, |v, window, cx| {
        v.set_host_name("dev-vm".into());
        v.conn = Some(ConnState::Attaching { host: "dev-vm".into(), messages: None });
        v.settle(window, cx);
    });
    assert_eq!(view.read_with(vcx, |v, _| v.dock_name()), "connection", "attaching to dev-vm");
    assert_eq!(view.read_with(vcx, |v, _| v.dock_line()), "Attaching to dev-vm");
    view.update_in(vcx, |v, window, cx| {
        v.dock_press(Press::Cancel, window, cx);
        v.settle(window, cx);
    });
    assert!(view.read_with(vcx, |v, _| v.dock_line().contains("Detached")), "Cancel gives up the attach");
}

/// What a draft says (a refused `/remote`, "this tile has no agent yet") is drawn in it, not kept out of sight.
#[gpui::test]
fn a_draft_shows_what_it_says(cx: &mut TestAppContext) {
    let (view, vcx) = draft_with_places(cx);
    assert!(view.read_with(vcx, |v, _| v.unit_keys.is_empty()), "a new draft has nothing to show");
    view.update_in(vcx, |v, window, cx| {
        v.say("no agent on a remote matches zzz");
        v.settle(window, cx);
    });
    assert_eq!(view.read_with(vcx, |v, _| v.unit_keys.len()), 1, "the notice is a unit of the draft's transcript");
}

fn draft_with_places(cx: &mut TestAppContext) -> (Entity<SessionView>, &mut VisualTestContext) {
    let (view, vcx) = setup(cx);
    view.update_in(vcx, |v, window, cx| {
        v.make_draft(DraftSettings::default(), None, window, cx);
        v.set_place(DraftHost::Local, "/work/here".into());
        let places = Places::stamped(
            vec!["dev-vm".into(), "gpu-box".into()],
            vec![(9, "/work/here".into()), (5, "/work/other".into())],
            vec![("dev-vm".into(), 7, "/srv/app".into())],
        );
        v.set_places(places, cx);
    });
    (view, vcx)
}

fn press_place(vcx: &mut VisualTestContext, view: &Entity<SessionView>, press: tile::Press) {
    view.update_in(vcx, |v, window, cx| v.menu_press(press, window, cx));
}

fn draft_place(vcx: &mut VisualTestContext, view: &Entity<SessionView>) -> (DraftHost, PathBuf) {
    view.read_with(vcx, |v, _| v.draft_place()).expect("a draft")
}

fn remote(name: &str) -> DraftHost {
    DraftHost::Remote(name.into())
}

/// A key as the tile's key handler sees it, and whether the draft's folder field took it.
fn typed(vcx: &mut VisualTestContext, view: &Entity<SessionView>, k: Key) -> bool {
    view.update_in(vcx, |v, window, cx| {
        let taken = v.place_key(k, window, cx);
        v.settle(window, cx);
        taken
    })
}

#[gpui::test]
fn a_drafts_host_pop_up_moves_it_to_the_remote_and_back(cx: &mut TestAppContext) {
    let (view, vcx) = draft_with_places(cx);
    press_place(vcx, &view, tile::Press::Place(tile::Open::Host));
    let rows = view.read_with(vcx, |v, _| v.place_rows());
    assert_eq!(rows.len(), 4, "this machine, the remotes by name, then Add Remote: {rows:?}");
    press_place(vcx, &view, tile::Press::Row(1));
    assert_eq!(
        draft_place(vcx, &view),
        (remote("dev-vm"), "/srv/app".into()),
        "a remote starts where an agent last ran on it"
    );
    assert!(view.read_with(vcx, |v, _| v.place_rows().is_empty()), "choosing closes the pop-up");
    press_place(vcx, &view, tile::Press::Place(tile::Open::Host));
    press_place(vcx, &view, tile::Press::Row(2));
    assert_eq!(draft_place(vcx, &view), (remote("gpu-box"), "~".into()), "a remote with no agent starts at home");
    press_place(vcx, &view, tile::Press::Place(tile::Open::Host));
    press_place(vcx, &view, tile::Press::Row(0));
    assert_eq!(draft_place(vcx, &view), (DraftHost::Local, "/work/here".into()), "back here, the folder it had");
}

#[gpui::test]
fn a_drafts_folder_pop_up_picks_a_listed_folder_and_this_machine_keeps_it(cx: &mut TestAppContext) {
    let (view, vcx) = draft_with_places(cx);
    press_place(vcx, &view, tile::Press::Place(tile::Open::Folder));
    let rows = view.read_with(vcx, |v, _| v.place_rows());
    assert_eq!(rows, ["here", "other", "Other Folder…"]);
    press_place(vcx, &view, tile::Press::Row(1));
    assert_eq!(draft_place(vcx, &view), (DraftHost::Local, "/work/other".into()));
    press_place(vcx, &view, tile::Press::Place(tile::Open::Host));
    press_place(vcx, &view, tile::Press::Row(1));
    press_place(vcx, &view, tile::Press::Place(tile::Open::Host));
    press_place(vcx, &view, tile::Press::Row(0));
    assert_eq!(draft_place(vcx, &view).1, PathBuf::from("/work/other"), "the folder chosen on this machine stays");
}

#[gpui::test]
fn a_local_folder_under_home_survives_switching_hosts(cx: &mut TestAppContext) {
    let (view, vcx) = draft_with_places(cx);
    press_place(vcx, &view, tile::Press::Place(tile::Open::Folder));
    press_place(vcx, &view, tile::Press::Row(2));
    for c in "~/my project/".chars() {
        assert!(typed(vcx, &view, Key::plain(KeyCode::Char(c))));
    }
    assert!(typed(vcx, &view, Key::plain(KeyCode::Enter)));
    for row in [1, 0] {
        press_place(vcx, &view, tile::Press::Place(tile::Open::Host));
        press_place(vcx, &view, tile::Press::Row(row));
    }
    assert_eq!(draft_place(vcx, &view), (DraftHost::Local, mu_common::paths::home().join("my project")));
}

#[gpui::test]
fn another_folder_on_a_remote_is_typed_and_taken_with_return(cx: &mut TestAppContext) {
    let (view, vcx) = draft_with_places(cx);
    press_place(vcx, &view, tile::Press::Place(tile::Open::Host));
    press_place(vcx, &view, tile::Press::Row(1));
    press_place(vcx, &view, tile::Press::Place(tile::Open::Folder));
    let last = view.read_with(vcx, |v, _| v.place_rows()).len() - 1;
    assert_eq!(view.read_with(vcx, |v, _| v.place_rows()[last].clone()), "Other Folder…");
    press_place(vcx, &view, tile::Press::Row(last));
    for c in "/srv/x".chars() {
        assert!(typed(vcx, &view, Key::plain(KeyCode::Char(c))), "the field takes {c}");
    }
    typed(vcx, &view, Key::plain(KeyCode::Backspace));
    typed(vcx, &view, Key::plain(KeyCode::Char('y')));
    assert_eq!(draft_place(vcx, &view), (remote("dev-vm"), "/srv/app".into()), "nothing changes until Return");
    assert!(typed(vcx, &view, Key::plain(KeyCode::Enter)));
    assert_eq!(draft_place(vcx, &view), (remote("dev-vm"), "/srv/y".into()));
    assert!(!typed(vcx, &view, Key::plain(KeyCode::Char('z'))), "with the field closed, the keys are not its");
}

#[gpui::test]
fn folder_field_offers_tab_completion_arrows_and_click_navigation(cx: &mut TestAppContext) {
    let (view, vcx) = draft_with_places(cx);
    press_place(vcx, &view, tile::Press::Place(tile::Open::Host));
    press_place(vcx, &view, tile::Press::Row(1));
    press_place(vcx, &view, tile::Press::Place(tile::Open::Folder));
    let last = view.read_with(vcx, |v, _| v.place_rows()).len() - 1;
    press_place(vcx, &view, tile::Press::Row(last));

    // Tab completes common prefix first, then the first candidate on a second Tab.
    view.update(vcx, |v, _| v.set_dir_candidates(vec!["~/code-a/".into(), "~/code-b/".into()]));
    assert!(typed(vcx, &view, Key::plain(KeyCode::Tab)));
    assert_eq!(view.read_with(vcx, |v, _| v.draft_typing()).as_deref(), Some("~/code-"));
    assert!(typed(vcx, &view, Key::plain(KeyCode::Tab)));
    assert_eq!(view.read_with(vcx, |v, _| v.draft_typing()).as_deref(), Some("~/code-a/"));

    // Clicking a candidate fills it into the field for further drilling.
    view.update(vcx, |v, _| v.set_dir_candidates(vec!["~/code-a/one/".into(), "~/code-a/two/".into()]));
    press_place(vcx, &view, tile::Press::Dir(1));
    assert_eq!(view.read_with(vcx, |v, _| v.draft_typing()).as_deref(), Some("~/code-a/two/"));

    // Down selects a row and Return confirms it (stripping trailing slash).
    view.update(vcx, |v, _| v.set_dir_candidates(vec!["~/code-a/two/alpha/".into(), "~/code-a/two/beta/".into()]));
    assert!(typed(vcx, &view, Key::plain(KeyCode::Down)));
    assert!(typed(vcx, &view, Key::plain(KeyCode::Down)));
    assert!(typed(vcx, &view, Key::plain(KeyCode::Enter)));
    assert_eq!(draft_place(vcx, &view), (remote("dev-vm"), "~/code-a/two/beta".into()));
}

#[gpui::test]
fn escape_and_a_click_outside_close_a_pop_up_and_the_field_keeps_nothing(cx: &mut TestAppContext) {
    let (view, vcx) = draft_with_places(cx);
    press_place(vcx, &view, tile::Press::Place(tile::Open::Host));
    press_place(vcx, &view, tile::Press::Row(1));
    press_place(vcx, &view, tile::Press::Place(tile::Open::Folder));
    let last = view.read_with(vcx, |v, _| v.place_rows()).len() - 1;
    press_place(vcx, &view, tile::Press::Row(last));
    typed(vcx, &view, Key::plain(KeyCode::Char('q')));
    typed(vcx, &view, Key::plain(KeyCode::Esc));
    assert_eq!(draft_place(vcx, &view), (remote("dev-vm"), "/srv/app".into()), "Esc drops what was typed");
    press_place(vcx, &view, tile::Press::Place(tile::Open::Folder));
    press_place(vcx, &view, tile::Press::Dismiss);
    assert!(view.read_with(vcx, |v, _| v.place_rows().is_empty()), "a click outside closes it");
    // The click on the button that follows the same press does not open it again.
    press_place(vcx, &view, tile::Press::Place(tile::Open::Folder));
    assert!(view.read_with(vcx, |v, _| v.place_rows().is_empty()));
    // Another button is a new gesture.
    press_place(vcx, &view, tile::Press::Place(tile::Open::Folder));
    press_place(vcx, &view, tile::Press::Dismiss);
    press_place(vcx, &view, tile::Press::Place(tile::Open::Host));
    assert_eq!(view.read_with(vcx, |v, _| v.place_rows().len()), 4, "the host pop-up opens");
}

#[gpui::test]
fn a_remote_that_leaves_the_poll_takes_its_drafts_back_to_this_machine(cx: &mut TestAppContext) {
    let (view, vcx) = draft_with_places(cx);
    press_place(vcx, &view, tile::Press::Place(tile::Open::Host));
    press_place(vcx, &view, tile::Press::Row(1));
    view.update(vcx, |v, cx| v.set_places(Places::stamped(vec!["gpu-box".into()], Vec::new(), Vec::new()), cx));
    assert_eq!(draft_place(vcx, &view), (DraftHost::Local, "/work/here".into()));
}

/// A reader who browsed back and returns to the end lets the window shrink at once: the turns browsing kept come
/// off in the same sync, not at the next event or page that happens to come.
#[gpui::test]
fn the_window_lets_go_of_old_turns_as_soon_as_the_reader_is_back_at_the_end(cx: &mut TestAppContext) {
    const CAP: usize = 16 * 1024;
    cx.update(gpui_component::init);
    let (view, vcx) = cx.add_window_view(|window, cx| {
        let agent = AgentView::new(true, false).with_retention(mu_front::agent_view::Retention::Window { cap: CAP });
        SessionView::new(agent, Rc::new(Keymap::defaults()), Theme::build(0), Home::from_env(), window, cx)
    });
    let turn = |vcx: &mut VisualTestContext, i: usize| {
        event(vcx, &view, AgentEvent::TurnMark { leaf: Some(format!("leaf{i}")) });
        event(vcx, &view, AgentEvent::TurnStart);
        let text = format!("q{i} {}", "p".repeat(512));
        event(vcx, &view, AgentEvent::UserPrompt { text, images: Vec::new(), command: None });
        event(vcx, &view, AgentEvent::Text("r".repeat(512)));
        event(vcx, &view, AgentEvent::BlockEnd);
        event(vcx, &view, AgentEvent::TurnEnd { aborted: false });
    };
    let draw = |vcx: &mut VisualTestContext| vcx.update(|window, cx| window.draw(cx).clear(cx));
    let wheel = |vcx: &mut VisualTestContext, dy: f32| {
        let centre = vcx.update(|w, _| w.viewport_size()).center();
        vcx.simulate_event(gpui::ScrollEvent {
            position: centre,
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(dy))),
            ..Default::default()
        });
    };
    let scroll = |vcx: &mut VisualTestContext, dy: f32| {
        wheel(vcx, dy);
        draw(vcx);
    };
    for i in 0..3 {
        turn(vcx, i);
    }
    draw(vcx);
    // Reading back: the list leaves the end, and the window may grow past its size while the reader is there.
    for _ in 0..5 {
        scroll(vcx, 4000.);
    }
    assert!(!view.read_with(vcx, |v, _| v.list.is_following_tail()), "scrolled back");
    for i in 3..40 {
        turn(vcx, i);
    }
    draw(vcx);
    let held = view.read_with(vcx, |v, _| v.agent.held_bytes());
    assert!(held > CAP, "browsing holds more than the window's size: {held} of {CAP}");
    // Back at the end: the scroll that gets there lets the extra turns go, before this view draws again (in the
    // window a tile draws only when it notifies; here it is the root, which every draw builds).
    for _ in 0..200 {
        wheel(vcx, -4000.);
        if view.read_with(vcx, |v, _| v.list.is_following_tail()) {
            break;
        }
        draw(vcx);
    }
    assert!(view.read_with(vcx, |v, _| v.list.is_following_tail()), "back at the end");
    let (browsing, held) = view.read_with(vcx, |v, _| (v.agent.browsing(), v.agent.held_bytes()));
    assert!(!browsing && held <= CAP, "back at the end the window holds {held} bytes of {CAP}");
}

/// The transcript costs milliseconds to build and the window draws for many reasons that do not touch it. While it
/// has not changed it is replayed, not built: a focused composer's caret blinks, and the window draws for each.
#[gpui::test]
fn the_transcript_is_not_built_again_while_only_the_caret_blinks(cx: &mut TestAppContext) {
    use crate::pane;
    let (view, vcx) = setup(cx);
    for i in 0..30 {
        event(vcx, &view, AgentEvent::Notice(format!("note {i}")));
    }
    view.update_in(vcx, |v, window, cx| {
        v.composer.update(cx, |c, cx| c.focus(window, cx));
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let built = pane::draws("transcript");
    assert!(built > 0, "the first frame builds it");
    for _ in 0..20 {
        vcx.executor().advance_clock(Duration::from_millis(500));
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    }
    assert_eq!(pane::draws("transcript"), built, "ten seconds of blinking built the transcript again");
    event(vcx, &view, AgentEvent::Notice("a new note".into()));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(pane::draws("transcript") > built, "a change to it builds it");
}

/// A reference in a reply is text until GitHub says it exists. The answer that comes later builds the transcript
/// again only while some reply waited for it: a transcript with nothing waiting is left as it is.
#[gpui::test]
fn a_reference_that_resolves_later_builds_the_transcript_again_only_while_a_reply_waits_for_it(
    cx: &mut TestAppContext,
) {
    use crate::pane;
    use mu_front::github::{PrService, PrState, RefInfo, RefKey, RefKind, RefSource, RefState, Repo};
    let (view, vcx) = setup(cx);
    let svc = PrService::fixed();
    let repo = Repo::github("acme", "mu");
    let scope: std::sync::Arc<dyn RefSource> = svc.scope(Some(repo.clone()), None);
    view.update(vcx, |v, cx| v.set_refs(Some(scope), cx));
    event(vcx, &view, AgentEvent::Text("see #214 for the chips".into()));
    event(vcx, &view, AgentEvent::BlockEnd);
    let draw = |vcx: &mut VisualTestContext| vcx.update(|window, cx| window.draw(cx).clear(cx));
    draw(vcx);
    let waiting = view.read_with(vcx, |v, _| v.transcript.pending.borrow().len());
    assert_eq!(waiting, 1, "the reply asked about #214 and has no answer");

    let before = pane::draws("transcript");
    view.update(vcx, |v, cx| v.refs_changed(cx));
    draw(vcx);
    assert!(pane::draws("transcript") > before, "the reply that waits is built again");

    let url = "https://github.com/acme/mu/pull/214".to_string();
    let info = RefInfo { kind: RefKind::Pr(PrState::Open), title: "Chips".into(), url };
    svc.set_ref(RefKey::number(&repo, 214), RefState::Resolved(info));
    let before = pane::draws("transcript");
    view.update(vcx, |v, cx| v.refs_changed(cx));
    draw(vcx);
    assert!(pane::draws("transcript") > before, "the answer builds it again");
    assert_eq!(view.read_with(vcx, |v, _| v.transcript.pending.borrow().len()), 0, "nothing waits any more");

    let settled = pane::draws("transcript");
    view.update(vcx, |v, cx| v.refs_changed(cx));
    draw(vcx);
    assert_eq!(pane::draws("transcript"), settled, "another change finds nothing waiting: nothing is built");
}

/// A reply with a chip in it is selected by a drag like any other prose, and what it copies is what it shows.
#[gpui::test]
fn a_drag_over_a_reply_with_a_chip_selects_and_copies_the_visible_text(cx: &mut TestAppContext) {
    use crate::views::markdown::{self, TextTouch};
    use crate::views::transcript::Touch;
    use mu_front::github::{PrService, PrState, RefInfo, RefKey, RefKind, RefSource, RefState, Repo};
    let (view, vcx) = setup(cx);
    let svc = PrService::fixed();
    let repo = Repo::github("acme", "mu");
    let url = "https://github.com/acme/mu/pull/214".to_string();
    let info = RefInfo { kind: RefKind::Pr(PrState::Open), title: "Chips".into(), url: url.clone() };
    svc.set_ref(RefKey::number(&repo, 214), RefState::Resolved(info));
    let scope: std::sync::Arc<dyn RefSource> = svc.scope(Some(repo), None);
    view.update(vcx, |v, cx| v.set_refs(Some(scope), cx));
    let line = format!("fixed in {url} today");
    event(vcx, &view, AgentEvent::Text(line.clone()));
    event(vcx, &view, AgentEvent::BlockEnd);
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let id = view.read_with(vcx, |v, _| v.agent.entries().last().expect("the reply").id);
    let (from, to) = (9, 9 + url.len());
    view.update_in(vcx, |v, window, cx| {
        let down = TextTouch::Down {
            span: 1,
            offset: from,
            click_count: 1,
            word: markdown::word_range(&line, from),
            len: line.len(),
        };
        let target = crate::views::transcript::TextTarget::Block(id);
        let spans = markdown::rendered_text(
            &mu_front::text::markdown::Markdown::new(&line),
            true,
            v.transcript.refs.as_deref(),
        );
        v.touch(Touch::Rendered(target.clone(), down, spans.clone()), window, cx);
        let over = TextTouch::Over { span: 1, offset: to, word: markdown::word_range(&line, to), len: line.len() };
        v.touch(Touch::Rendered(target, over, spans), window, cx);
        assert!(v.copy_selection(cx), "the drag selected the chip's text");
    });
    assert_eq!(vcx.read_from_clipboard().and_then(|c| c.text()), Some("#214".into()));
}

/// The session bar says a stack whole while its measured width has room for it, and collapsed (`#… › #214 › …`) when it
/// has not; a bar that gets wide again says it whole.
#[gpui::test]
fn the_session_bar_collapses_a_stack_by_its_measured_width(cx: &mut TestAppContext) {
    use crate::views::pr::PrMark;
    use mu_front::github::{ChecksRollup, PrState, ReviewDecision};
    let (view, vcx) = setup(cx);
    let mark = PrMark {
        number: 214,
        state: PrState::Open,
        badge: PrState::Open,
        checks: ChecksRollup::Passing,
        review: ReviewDecision::Approved,
        title: "Chips".into(),
        url: "https://github.com/acme/mu/pull/214".into(),
        stack: vec![212, 214, 215],
        at: 1,
        other: 0,
        other_prs: Vec::new(),
    };
    view.update(vcx, |v, cx| v.set_pr(Some(mark), cx));
    let settle = |vcx: &mut VisualTestContext| {
        for _ in 0..4 {
            vcx.update(|window, cx| window.draw(cx).clear(cx));
            vcx.run_until_parked();
        }
    };
    let compact = |vcx: &mut VisualTestContext| view.read_with(vcx, |v, cx| v.composer.read(cx).compact());
    settle(vcx);
    assert!(!compact(vcx), "a wide window has room for the whole chain");
    vcx.simulate_resize(gpui::size(gpui::px(60.0), gpui::px(600.0)));
    settle(vcx);
    assert!(compact(vcx), "a bar this short collapses the stack");
    vcx.simulate_resize(gpui::size(gpui::px(1920.0), gpui::px(1080.0)));
    settle(vcx);
    assert!(!compact(vcx), "wide again: the whole chain");
}

/// Esc while the reader is scrolled up from the end (the "new output" pill on show) goes back to the end; the turn
/// runs on, and only an Esc at the end stops it.
#[gpui::test]
fn esc_away_from_the_end_jumps_to_it_instead_of_stopping_the_turn(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    event(vcx, &view, AgentEvent::TurnStart);
    vcx.run_until_parked();
    view.update(vcx, |v, _| {
        v.list.pause_following_tail();
        v.transcript.new_output = true;
    });
    vcx.simulate_keystrokes("escape");
    view.read_with(vcx, |v, _| {
        assert!(v.list.is_following_tail() && !v.transcript.new_output, "back at the end");
        assert!(v.agent.running, "the turn runs on");
    });
    view.update(vcx, |v, _| assert!(!v.jump_to_end(), "at the end, Esc is the turn's"));
}

/// Every tile's composer reads the app's prompt history and adds to it: what the file held is there for the first
/// Up, and what a tile submits is in the store, for the others.
#[gpui::test]
fn the_composer_reads_and_adds_to_the_apps_prompt_history(cx: &mut TestAppContext) {
    mu_testutil::home();
    let store = crate::history::Store::new(None);
    store.fill(vec!["an earlier prompt".into()]);
    cx.update(|cx| crate::history::Store::set(cx, &mu_common::paths::Home::from_env(), store.clone()));
    let (view, vcx) = setup(cx);
    // Attached: Esc is the composer's, not the attach's cancel.
    view.update_in(vcx, |v, window, cx| {
        v.conn = None;
        v.settle(window, cx);
    });
    vcx.run_until_parked();
    vcx.simulate_keystrokes("up");
    vcx.run_until_parked();
    view.read_with(vcx, |v, cx| assert_eq!(v.composer_text(cx), "an earlier prompt"));
    vcx.simulate_keystrokes("escape");
    vcx.simulate_input(" and more");
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    let (prompts, _) = store.since(u64::MAX).unwrap();
    assert_eq!(prompts.last().map(String::as_str), Some("an earlier prompt and more"), "{prompts:?}");
}

/// The transcript cursor runs on the keymap's own contexts: Ctrl+R enters it, the tile's context is `reply` while
/// it is on, and its keys (the binds of `reply`, and a digit's count) move it, through the real bindings.
#[gpui::test]
fn the_transcript_cursor_is_the_reply_context_and_its_keys_are_the_keymaps(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::keys::install(cx, &mu_base::config::MuKeys::default());
    });
    let (view, vcx) = setup(cx);
    for i in 0..5 {
        event(vcx, &view, AgentEvent::Notice(format!("note {i}")));
    }
    vcx.run_until_parked();
    let at = |vcx: &mut VisualTestContext| {
        view.read_with(vcx, |v, _| {
            let row = v.cursor.as_ref().and_then(|c| c.at)?;
            crate::cursor::index(&v.unit_keys, row)
        })
    };
    vcx.simulate_keystrokes("ctrl-r");
    view.read_with(vcx, |v, _| assert_eq!(v.key_mode(), "reply", "the cursor's context is the keymap's"));
    vcx.simulate_keystrokes("k");
    assert_eq!(at(vcx), Some(3), "k moves up one block, from the end");
    vcx.simulate_keystrokes("2 k");
    assert_eq!(at(vcx), Some(1), "a count moves by that many");
    vcx.simulate_keystrokes("g g");
    assert_eq!(at(vcx), Some(0), "g g goes to the top");
    vcx.simulate_keystrokes("G");
    assert_eq!(at(vcx), Some(4));
    vcx.simulate_keystrokes("escape");
    view.read_with(vcx, |v, _| assert!(v.cursor.is_none() && v.key_mode() == "chat", "Esc leaves the cursor"));
}

#[gpui::test]
fn reply_jumps_skip_prompts_in_both_directions(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    event(vcx, &view, AgentEvent::user_prompt("question"));
    event(vcx, &view, AgentEvent::Text("answer".into()));
    event(vcx, &view, AgentEvent::BlockEnd);
    event(vcx, &view, AgentEvent::user_prompt("next question"));
    event(vcx, &view, AgentEvent::Text("next answer".into()));
    event(vcx, &view, AgentEvent::BlockEnd);
    let replies = view.read_with(vcx, |v, _| {
        v.agent
            .entries()
            .iter()
            .filter(|e| matches!(e.block, Block::Prose { .. }))
            .map(|e| RowId::block(e.id))
            .collect::<Vec<_>>()
    });
    assert_eq!(replies.len(), 2);
    view.update_in(vcx, |v, window, cx| {
        v.enter_cursor();
        v.settle(window, cx);
    });
    vcx.simulate_keystrokes("shift-tab");
    view.read_with(vcx, |v, _| assert_eq!(v.transcript.cursor, Some(replies[0])));
    vcx.simulate_keystrokes("tab");
    view.read_with(vcx, |v, _| assert_eq!(v.transcript.cursor, Some(replies[1])));
}

/// A chip is a pop-up button: a click opens its picker, a click on a row chooses, and a draft's settings (what its
/// agent starts with) change, with the chip showing it.
#[gpui::test]
fn a_chip_opens_its_picker_and_a_choice_changes_the_drafts_settings(cx: &mut TestAppContext) {
    use crate::views::composer::Choices;
    use gpui::Modifiers;
    let (view, vcx) = setup(cx);
    view.update_in(vcx, |v, window, cx| {
        v.make_draft(DraftSettings::default(), None, window, cx);
        v.composer.update(cx, |c, _| {
            c.set_choices(Choices {
                models: vec!["@fast".into(), "opus-5".into()],
                roles: 1,
                thinking: vec!["off".into(), "high".into()],
                modes: vec!["ask".into(), "yolo".into()],
                persistent: false,
            })
        });
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let click = |vcx: &mut VisualTestContext, selector: &'static str| {
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        let b = vcx.debug_bounds(selector).unwrap_or_else(|| panic!("nothing is drawn as {selector}"));
        vcx.simulate_click(b.center(), Modifiers::none());
    };
    click(vcx, "chip-thinking");
    click(vcx, "chip-choice-1");
    view.read_with(vcx, |v, _| {
        assert_eq!(v.draft.as_ref().and_then(|d| d.settings.start.thinking.as_deref()), Some("high"));
        assert_eq!(v.agent.status.thinking, "high", "the chip shows the choice");
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("chip-mode").is_none(), "mode chip is hidden at the default permission mode");
    view.update_in(vcx, |v, window, cx| {
        v.composer.update(cx, |c, cx| c.toggle_chip(crate::views::composer::Chip::Mode, window, cx))
    });
    click(vcx, "chip-choice-0");
    view.read_with(vcx, |v, _| {
        assert_eq!(v.draft.as_ref().and_then(|d| d.settings.start.permissions.as_deref()), Some("ask"));
    });
    click(vcx, "chip-mode");
    click(vcx, "chip-choice-1");
    view.read_with(vcx, |v, _| {
        assert_eq!(v.draft.as_ref().and_then(|d| d.settings.start.permissions.as_deref()), Some("yolo"));
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("chip-choice-0").is_none(), "the picker closes once a row is chosen");
    assert!(vcx.debug_bounds("chip-mode").is_none(), "mode chip hides again once returned to default");
}

/// Picking a `@role` from the model chip in a draft resolves to the role's configured model and thinking level at
/// once, while keeping `@role` as the start setting so the agent gets its failover chain.
#[gpui::test]
fn picking_a_model_role_in_a_draft_resolves_immediately(cx: &mut TestAppContext) {
    use crate::views::composer::Chip;
    use mu_base::roles::RoleView;
    use mu_front::host::models::{ModelKind, ModelRow, ModelRows};
    let (view, vcx) = setup(cx);
    let role = |name: &str, value: &str| RoleView {
        name: name.into(),
        purpose: String::new(),
        used_by: String::new(),
        value: Some(value.into()),
        fallback: None,
        unset: String::new(),
        agents: Vec::new(),
        description: None,
        fallbacks: Vec::new(),
        delegate: false,
        custom: false,
        other_sets: Vec::new(),
    };
    let rows = ModelRows {
        excluded: None,
        persistent: Vec::new(),
        roles: vec![role("default", "anthropic/claude-opus-4-6:high"), role("smol", "anthropic/claude-haiku-4-5")],
        rows: vec![
            ModelRow { id: "anthropic/claude-opus-4-6".into(), kind: ModelKind::Listed },
            ModelRow { id: "anthropic/claude-haiku-4-5".into(), kind: ModelKind::Listed },
        ],
        error: None,
    };
    view.update_in(vcx, |v, window, cx| {
        v.make_draft(DraftSettings::default(), None, window, cx);
        v.composer.update(cx, |c, _| c.set_models(&rows));
        v.chose(Chip::Thinking, "low", window, cx);
        v.chose(Chip::Model, "@default", window, cx);
    });
    view.read_with(vcx, |v, _| {
        let start = &v.draft.as_ref().unwrap().settings.start;
        assert_eq!(start.model.as_deref(), Some("@default"));
        assert_eq!(start.thinking, None, "a role with an explicit level clears any prior thinking override");
        assert_eq!(v.agent.status.model_id, "anthropic/claude-opus-4-6");
        assert_eq!(v.agent.status.model_name, "anthropic/claude-opus-4-6");
        assert_eq!(v.agent.status.thinking, "high");
    });
    view.update_in(vcx, |v, window, cx| {
        v.chose(Chip::Model, "@smol", window, cx);
    });
    view.read_with(vcx, |v, _| {
        assert_eq!(v.agent.status.model_id, "anthropic/claude-haiku-4-5");
        assert_eq!(v.agent.status.model_name, "anthropic/claude-haiku-4-5");
        assert_eq!(v.agent.status.thinking, "high", "a role without a level keeps the current thinking");
    });

    let (tx, mut calls) = tokio::sync::mpsc::unbounded_channel();
    view.update_in(vcx, |v, window, cx| {
        v.set_host(Some(crate::bridge::HostProxy::new(tx)), window, cx);
        v.chose(Chip::Thinking, "low", window, cx);
        v.slash("model @default", window, cx);
    });
    let mut pending = host_calls(vcx, &mut calls);
    assert_eq!(names(&pending), [mu_front::host::models::MODEL_ROWS]);
    pending.remove(0).1.send(Ok(json!(rows))).unwrap();
    vcx.run_until_parked();
    view.read_with(vcx, |v, cx| {
        let start = &v.draft.as_ref().unwrap().settings.start;
        assert_eq!(start.model.as_deref(), Some("@default"));
        assert_eq!(start.thinking, None);
        assert_eq!(v.agent.status.thinking, "high");
        assert_eq!(v.composer.read(cx).picker(), None);
    });
    assert!(host_calls(vcx, &mut calls).is_empty());
}

/// `/model` retries a failed model list and opens the picker once the list is there; if it fails again it says why.
#[gpui::test]
fn bare_model_command_retries_the_model_list_and_opens_the_picker(cx: &mut TestAppContext) {
    use crate::bridge::{HostProxy, SessionIn};
    use mu_front::host::models::{MODEL_ROWS, ModelKind, ModelRow, ModelRows};
    let (view, vcx) = setup(cx);
    let (tx, mut calls) = tokio::sync::mpsc::unbounded_channel();
    view.update_in(vcx, |v, window, cx| {
        v.make_draft(DraftSettings::default(), Some(HostProxy::new(tx)), window, cx);
    });
    // Answers every pending call: `models` to the model list, an error to the rest. Returns how many lists were asked.
    let answer = |vcx: &mut VisualTestContext, calls: &mut UnboundedReceiver<SessionIn>, models: Reply| {
        vcx.run_until_parked();
        let mut asked = 0;
        while let Ok(SessionIn::HostCall { name, reply, .. }) = calls.try_recv() {
            if name == MODEL_ROWS {
                asked += 1;
                let _ = reply.send(models.clone());
            } else {
                let _ = reply.send(Err("not answered".into()));
            }
        }
        vcx.run_until_parked();
        asked
    };
    let lost = || Err::<serde_json::Value, String>("the connection to the agent was lost".into());
    assert_eq!(answer(vcx, &mut calls, lost()), 0, "nothing is read before it is used");
    let open = |vcx: &mut VisualTestContext| {
        view.update_in(vcx, |v, window, cx| v.slash("model", window, cx));
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    };

    open(vcx);
    assert_eq!(answer(vcx, &mut calls, lost()), 1, "read again on open");
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("chip-choice-0").is_none(), "nothing to pick from yet");
    view.read_with(vcx, |v, _| {
        assert!(notices(v).iter().any(|n| n.contains("Cannot list models")), "the failed read is reported");
    });

    open(vcx);
    let rows = ModelRows {
        excluded: None,
        persistent: Vec::new(),
        roles: Vec::new(),
        rows: vec![ModelRow { id: "anthropic/claude-opus-5-5".into(), kind: ModelKind::Listed }],
        error: None,
    };
    assert_eq!(answer(vcx, &mut calls, Ok(serde_json::to_value(&rows).unwrap())), 1);
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("chip-choice-0").is_some(), "the picker opens with the list");

    vcx.simulate_keystrokes("escape");
    view.update_in(vcx, |v, window, cx| {
        v.on_composer(&ComposerEvent::Submitted(Route::Slash("model".into())), window, cx);
        assert!(v.composer.read(cx).picker_has_focus(window), "the cached picker keeps keyboard focus");
    });
}

#[gpui::test]
fn a_saved_permission_replaces_an_inherited_one_but_not_a_chosen_one(cx: &mut TestAppContext) {
    use crate::views::composer::Chip;
    let (view, vcx) = setup(cx);
    view.update_in(vcx, |v, window, cx| {
        v.make_draft(DraftSettings::default(), None, window, cx);
        let mode = |v: &SessionView| v.draft_start().and_then(|(s, _)| s.permissions);
        v.inherit_draft_permissions(PermissionMode::Yolo, window, cx);
        v.set_place(DraftHost::Remote("box".into()), "/w".into());
        v.start_from_draft(UserInput::from("go"), cx);
        let mut captured = v.draft_start().unwrap().0;

        // The host's answer arrives after the send captured the options.
        v.inherit_draft_permissions(PermissionMode::Ask, window, cx);
        v.refresh_captured(&mut captured);
        assert_eq!(captured.permissions.as_deref(), Some("ask"));
        assert!(matches!(v.first.as_ref().unwrap().before[..], [Command::SetPermissionMode(PermissionMode::Ask)]));

        v.chose(Chip::Mode, "yolo", window, cx);
        v.inherit_draft_permissions(PermissionMode::Ask, window, cx);
        assert_eq!(mode(v).as_deref(), Some("yolo"));
        v.save_permissions(PermissionMode::Ask, window, cx);
        assert_eq!(mode(v).as_deref(), Some("ask"));
    });
}

/// A draft on a host whose calls arrive on the returned receiver.
fn draft_with_host(
    cx: &mut TestAppContext,
) -> (Entity<SessionView>, &mut VisualTestContext, UnboundedReceiver<crate::bridge::SessionIn>) {
    let (view, vcx) = setup(cx);
    let (tx, calls) = tokio::sync::mpsc::unbounded_channel();
    view.update_in(vcx, |v, window, cx| {
        v.make_draft(DraftSettings::default(), Some(crate::bridge::HostProxy::new(tx)), window, cx);
    });
    (view, vcx, calls)
}

fn host_calls(
    vcx: &mut VisualTestContext,
    calls: &mut UnboundedReceiver<crate::bridge::SessionIn>,
) -> Vec<(String, oneshot::Sender<Reply>)> {
    vcx.run_until_parked();
    std::iter::from_fn(|| calls.try_recv().ok())
        .filter_map(|call| match call {
            crate::bridge::SessionIn::HostCall { name, reply, .. } => Some((name, reply)),
            _ => None,
        })
        .collect()
}

fn names(calls: &[(String, oneshot::Sender<Reply>)]) -> Vec<&str> {
    calls.iter().map(|c| c.0.as_str()).collect()
}

fn listed_completions() -> Reply {
    let entry = |name: &str, args: &[&str]| json!({"name": name, "desc": "", "needs_arg": false, "args": args, "arg_descs": []});
    Ok(
        json!({"entries": [entry("thinking", &["off", "low", "high"]), entry("permissions", &["ask", "yolo"])], "error": null}),
    )
}

fn type_text(vcx: &mut VisualTestContext, view: &Entity<SessionView>, text: &str) {
    view.update_in(vcx, |v, window, cx| v.composer.update(cx, |c, cx| c.set_text(text, window, cx)));
}

#[gpui::test]
fn connecting_and_changing_directory_read_no_composer_lists(cx: &mut TestAppContext) {
    let (view, vcx, mut calls) = draft_with_host(cx);
    assert_eq!(names(&host_calls(vcx, &mut calls)), Vec::<&str>::new());
    feed(vcx, &view, SessionOut::Connected(connected_info()));
    view.update_in(vcx, |v, window, cx| v.refresh_commands(window, cx));
    assert_eq!(names(&host_calls(vcx, &mut calls)), Vec::<&str>::new());
}

#[gpui::test]
fn typing_cancels_a_picker_that_is_waiting_on_the_host(cx: &mut TestAppContext) {
    let (view, vcx, mut calls) = draft_with_host(cx);
    view.update_in(vcx, |v, window, cx| {
        v.composer.update(cx, |c, cx| c.toggle_chip(Chip::Mode, window, cx));
    });
    let mut pending = host_calls(vcx, &mut calls);
    type_text(vcx, &view, "continue typing");
    pending.remove(0).1.send(listed_completions()).unwrap();
    vcx.run_until_parked();
    view.read_with(vcx, |v, cx| {
        assert_eq!(v.composer.read(cx).picker(), None);
        assert_eq!(v.composer_text(cx), "continue typing");
    });
}

#[gpui::test]
fn typing_a_slash_reads_the_commands_once(cx: &mut TestAppContext) {
    use mu_front::host::completion::COMPLETIONS;
    let (view, vcx, mut calls) = draft_with_host(cx);
    type_text(vcx, &view, "/");
    let mut first = host_calls(vcx, &mut calls);
    assert_eq!(names(&first), [COMPLETIONS]);
    type_text(vcx, &view, "");
    type_text(vcx, &view, "/");
    assert_eq!(names(&host_calls(vcx, &mut calls)), Vec::<&str>::new(), "the read in flight is shared");
    let _ = first.remove(0).1.send(listed_completions());
    vcx.run_until_parked();
    type_text(vcx, &view, "");
    type_text(vcx, &view, "/");
    assert_eq!(names(&host_calls(vcx, &mut calls)), Vec::<&str>::new(), "what was read is used again");
    view.update_in(vcx, |v, window, cx| v.refresh_commands(window, cx));
    assert_eq!(names(&host_calls(vcx, &mut calls)), [COMPLETIONS], "a change is read while the menu shows");
}

#[gpui::test]
fn cycling_thinking_and_opening_the_mode_picker_wait_for_their_lists(cx: &mut TestAppContext) {
    use crate::views::composer::Chip;
    use mu_front::host::completion::COMPLETIONS;
    let (view, vcx, mut calls) = draft_with_host(cx);
    view.update_in(vcx, |v, window, cx| {
        v.cycle_thinking(window, cx);
        v.composer.update(cx, |c, cx| c.toggle_chip(Chip::Mode, window, cx));
    });
    let mut first = host_calls(vcx, &mut calls);
    assert_eq!(names(&first), [COMPLETIONS]);
    let _ = first.remove(0).1.send(listed_completions());
    vcx.run_until_parked();
    view.update_in(vcx, |v, window, cx| {
        assert_eq!(v.draft.as_ref().and_then(|d| d.settings.start.thinking.as_deref()), Some("off"));
        assert!(v.composer.read(cx).picker_has_focus(window));
    });
    assert!(host_calls(vcx, &mut calls).is_empty());
    vcx.simulate_keystrokes("right");
    assert_eq!(names(&host_calls(vcx, &mut calls)), [mu_front::host::models::MODEL_ROWS]);
}

#[gpui::test]
fn opening_the_model_picker_reads_the_list_and_refreshes_the_sources_once(cx: &mut TestAppContext) {
    use mu_front::host::models::{MODEL_ROWS, ModelKind, ModelRow, ModelRows, REFRESH_SOURCES};
    let (view, vcx, mut calls) = draft_with_host(cx);
    view.update_in(vcx, |v, window, cx| {
        v.slash("model", window, cx);
        v.slash("model", window, cx);
    });
    let mut first = host_calls(vcx, &mut calls);
    assert_eq!(names(&first), [MODEL_ROWS]);
    let rows = ModelRows {
        excluded: None,
        persistent: Vec::new(),
        roles: Vec::new(),
        rows: vec![ModelRow { id: "anthropic/claude-opus-5-5".into(), kind: ModelKind::Listed }],
        error: None,
    };
    let _ = first.remove(0).1.send(Ok(json!(rows)));
    let after = host_calls(vcx, &mut calls);
    assert_eq!(names(&after), [REFRESH_SOURCES]);
}

#[gpui::test]
fn a_reply_from_the_host_the_tile_left_is_dropped(cx: &mut TestAppContext) {
    use mu_front::host::completion::COMPLETIONS;
    let (view, vcx, mut old_calls) = draft_with_host(cx);
    type_text(vcx, &view, "/");
    let mut old = host_calls(vcx, &mut old_calls);
    let (tx, mut calls) = tokio::sync::mpsc::unbounded_channel();
    view.update_in(vcx, |v, window, cx| v.set_host(Some(crate::bridge::HostProxy::new(tx)), window, cx));
    assert_eq!(names(&host_calls(vcx, &mut calls)), [COMPLETIONS], "the typed command completes from the new host");
    let _ = old.remove(0).1.send(Err("gone".into()));
    vcx.run_until_parked();
    view.read_with(vcx, |v, _| assert!(!notices(v).iter().any(|n| n.contains("gone"))));
}

fn hidden_rows(excluded: Option<&[&str]>) -> Reply {
    use mu_front::host::models::{ModelKind, ModelRow, ModelRows};
    let row = |id: &str| ModelRow { id: id.into(), kind: ModelKind::Listed };
    Ok(json!(ModelRows {
        excluded: excluded.map(|e| e.iter().map(|m| m.to_string()).collect()),
        roles: Vec::new(),
        rows: vec![row("a/one"), row("b/two")],
        error: None,
        persistent: Vec::new(),
    }))
}

fn labels(vcx: &mut VisualTestContext, view: &Entity<SessionView>) -> Vec<String> {
    view.read_with(vcx, |v, cx| v.composer.read(cx).picker_labels())
}

/// Opens the model picker with `rows` and leaves the source refresh unanswered.
fn open_models(
    vcx: &mut VisualTestContext,
    view: &Entity<SessionView>,
    calls: &mut UnboundedReceiver<crate::bridge::SessionIn>,
    rows: Reply,
) -> oneshot::Sender<Reply> {
    view.update_in(vcx, |v, window, cx| v.slash("model", window, cx));
    let mut read = host_calls(vcx, calls);
    read.remove(0).1.send(rows).unwrap();
    host_calls(vcx, calls).remove(0).1
}

#[gpui::test]
fn the_visibility_list_hides_a_model_without_switching_and_a_stale_read_does_not_undo_it(cx: &mut TestAppContext) {
    use mu_front::host::models::{MODEL_ROWS, REFRESH_SOURCE, SET_MODEL_EXCLUDED};
    let (view, vcx, mut calls) = draft_with_host(cx);
    let sources = open_models(vcx, &view, &mut calls, hidden_rows(Some(&[])));
    sources.send(Ok(json!(["gateway"]))).unwrap();
    let mut refresh = host_calls(vcx, &mut calls);
    assert_eq!(names(&refresh), [REFRESH_SOURCE]);
    refresh.remove(0).1.send(Ok(json!(null))).unwrap();
    let mut stale = host_calls(vcx, &mut calls);
    assert_eq!(names(&stale), [MODEL_ROWS]);

    // End is the footer row; the first row of the list it opens is a/one.
    vcx.simulate_keystrokes("end enter enter");
    let mut write = host_calls(vcx, &mut calls);
    assert_eq!(names(&write), [SET_MODEL_EXCLUDED]);
    write.remove(0).1.send(hidden_rows(Some(&["a/one"]))).unwrap();
    stale.remove(0).1.send(hidden_rows(Some(&[]))).unwrap();
    vcx.run_until_parked();
    assert_eq!(labels(vcx, &view), ["a/one", "b/two"], "the visibility list has every model");

    vcx.simulate_keystrokes("escape");
    assert_eq!(labels(vcx, &view), ["b/two"]);
    view.read_with(vcx, |v, _| {
        assert_eq!(v.draft.as_ref().and_then(|d| d.settings.start.model.as_deref()), None, "nothing was switched to");
    });
}

#[gpui::test]
fn reopening_the_model_picker_reads_another_clients_exclusions_without_discovery(cx: &mut TestAppContext) {
    let (view, vcx, mut calls) = draft_with_host(cx);
    open_models(vcx, &view, &mut calls, hidden_rows(Some(&[]))).send(Ok(json!([]))).unwrap();
    vcx.run_until_parked();
    vcx.simulate_keystrokes("escape");
    view.update_in(vcx, |v, window, cx| v.slash("model", window, cx));
    for (name, reply) in host_calls(vcx, &mut calls) {
        let result = if name == MODEL_ROWS { hidden_rows(Some(&["a/one"])) } else { Ok(json!([])) };
        reply.send(result).unwrap();
    }
    vcx.run_until_parked();
    assert_eq!(labels(vcx, &view), ["b/two"]);
}

#[gpui::test]
fn a_failed_visibility_change_is_reported_and_one_from_a_left_host_is_dropped(cx: &mut TestAppContext) {
    let (view, vcx, mut calls) = draft_with_host(cx);
    let _sources = open_models(vcx, &view, &mut calls, hidden_rows(Some(&[])));
    vcx.simulate_keystrokes("end enter enter");
    host_calls(vcx, &mut calls).remove(0).1.send(Err("disk full".into())).unwrap();
    vcx.run_until_parked();
    view.read_with(vcx, |v, _| {
        assert!(notices(v).iter().any(|n| n == "Cannot hide a/one: disk full"), "{:?}", notices(v));
    });

    vcx.simulate_keystrokes("enter");
    let mut write = host_calls(vcx, &mut calls);
    let (tx, _new_calls) = tokio::sync::mpsc::unbounded_channel();
    view.update_in(vcx, |v, window, cx| v.set_host(Some(crate::bridge::HostProxy::new(tx)), window, cx));
    write.remove(0).1.send(Err("gone".into())).unwrap();
    vcx.run_until_parked();
    view.read_with(vcx, |v, cx| {
        assert!(!notices(v).iter().any(|n| n.contains("gone")));
        assert_eq!(v.composer.read(cx).excluded_models(), None);
    });
}

#[gpui::test]
fn every_model_hidden_can_be_shown_again_and_an_old_host_has_no_controls(cx: &mut TestAppContext) {
    use mu_front::host::models::SET_MODEL_EXCLUDED;
    let (view, vcx, mut calls) = draft_with_host(cx);
    let _sources = open_models(vcx, &view, &mut calls, hidden_rows(Some(&["a/one", "b/two"])));
    assert!(labels(vcx, &view).is_empty());
    // The footer is the only row.
    vcx.simulate_keystrokes("enter");
    assert_eq!(labels(vcx, &view), ["a/one", "b/two"]);
    vcx.simulate_keystrokes("down enter");
    let write = host_calls(vcx, &mut calls);
    assert_eq!(names(&write), [SET_MODEL_EXCLUDED]);

    let (view, vcx, mut calls) = draft_with_host(cx);
    let _sources = open_models(vcx, &view, &mut calls, hidden_rows(None));
    // End is the last model: Enter switches to it.
    vcx.simulate_keystrokes("end enter");
    assert!(host_calls(vcx, &mut calls).is_empty());
    view.read_with(vcx, |v, _| {
        assert_eq!(v.draft.as_ref().and_then(|d| d.settings.start.model.as_deref()), Some("b/two"));
    });
}

/// Opening the model picker when `model_rows` is empty refreshes model sources before reporting no models.
#[gpui::test]
fn opening_empty_model_picker_refreshes_model_sources_before_giving_up(cx: &mut TestAppContext) {
    use crate::bridge::{HostProxy, SessionIn};
    use mu_front::host::models::{MODEL_ROWS, ModelKind, ModelRow, ModelRows, REFRESH_SOURCE, REFRESH_SOURCES};
    let (view, vcx) = setup(cx);
    let (tx, mut calls) = tokio::sync::mpsc::unbounded_channel();
    view.update_in(vcx, |v, window, cx| {
        v.make_draft(DraftSettings::default(), Some(HostProxy::new(tx)), window, cx);
    });
    let empty = serde_json::to_value(ModelRows::default()).unwrap();
    let populated = serde_json::to_value(ModelRows {
        excluded: None,
        persistent: Vec::new(),
        roles: Vec::new(),
        rows: vec![ModelRow { id: "claude-code/sonnet".into(), kind: ModelKind::Listed }],
        error: None,
    })
    .unwrap();

    assert!(host_calls(vcx, &mut calls).is_empty());
    let mut refreshed = false;
    view.update_in(vcx, |v, window, cx| v.slash("model", window, cx));
    for _ in 0..8 {
        vcx.run_until_parked();
        let mut any = false;
        while let Ok(SessionIn::HostCall { name, reply, .. }) = calls.try_recv() {
            any = true;
            let answer = match name.as_str() {
                MODEL_ROWS => Ok(if refreshed { populated.clone() } else { empty.clone() }),
                REFRESH_SOURCES => Ok(serde_json::json!(["claude-code"])),
                REFRESH_SOURCE => {
                    refreshed = true;
                    Ok(serde_json::Value::Null)
                }
                _ => Ok(serde_json::Value::Null),
            };
            let _ = reply.send(answer);
        }
        if !any {
            break;
        }
    }
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(refreshed, "opening an empty model picker must refresh model sources");
    assert!(vcx.debug_bounds("chip-choice-0").is_some(), "the picker opens once sources find models");
    view.read_with(vcx, |v, _| {
        assert!(
            !notices(v).iter().any(|n| n.contains("No models available")),
            "should not report no models when refresh found them: {:?}",
            notices(v)
        );
    });
}

/// The agent's todo list is drawn over the tile, not in the transcript, and its header folds it.
#[gpui::test]
fn the_todo_list_is_an_overlay_that_folds(cx: &mut TestAppContext) {
    use gpui::Modifiers;
    use mu_base::todo::{Phase, Status, Task};
    let (view, vcx) = setup(cx);
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("todo-overlay-head").is_none(), "no list, no overlay");
    let task = |content: &str, status| Task { content: content.into(), status, blocker: None };
    let phase = Phase {
        name: "Tasks".into(),
        tasks: vec![task("first", Status::Completed), task("second", Status::InProgress)],
    };
    event(vcx, &view, AgentEvent::Todo(serde_json::to_value(vec![phase]).unwrap()));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let keys = view.read_with(vcx, |v, _| crate::views::transcript::keys(&v.agent, &v.transcript));
    assert!(keys.is_empty(), "the list is not a unit of the transcript");
    let head = vcx.debug_bounds("todo-overlay-head").expect("the overlay is drawn");
    view.update_in(vcx, |v, window, cx| v.set_tile(false, true, window, cx));
    let body = vcx.debug_bounds("todo-overlay-body").unwrap();
    vcx.update(|window, cx| {
        window.draw(cx).clear(cx);
        let scale = window.scale_factor();
        let panel = window
            .painted_quads()
            .into_iter()
            .find(|q| {
                q.bounds.contains(&head.center().scale(scale))
                    && q.bounds.contains(&body.center().scale(scale))
                    && q.bounds.size.width < window.viewport_size().width.scale(scale)
            })
            .expect("one panel covers the header and tasks");
        assert_eq!(panel.background.as_solid().unwrap().a, 1.0, "a dimmed todo must hide the transcript");
    });
    vcx.simulate_click(head.center(), Modifiers::none());
    view.read_with(vcx, |v, _| assert!(!v.todo_open, "a click on the header folds the list"));
}

/// Each tile's todo overlay owns its scroll state: scrolling a long list works even when another visible tile has a
/// shorter todo list, and does not scroll the transcript beneath it.
#[gpui::test]
fn a_long_todo_list_scrolls_independently_per_tile(cx: &mut TestAppContext) {
    use mu_base::todo::{Phase, Status, Task};
    struct Two {
        short: Entity<SessionView>,
        long: Entity<SessionView>,
    }
    impl Render for Two {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .flex()
                .flex_row()
                .size_full()
                .child(div().flex_1().h_full().child(self.short.clone()))
                .child(div().flex_1().h_full().child(self.long.clone()))
        }
    }
    cx.update(gpui_component::init);
    let (root, vcx) = cx.add_window_view(|window, cx| {
        let mk = |window: &mut Window, cx: &mut Context<Two>| {
            cx.new(|cx| {
                SessionView::new(
                    AgentView::new(true, false),
                    Rc::new(Keymap::defaults()),
                    Theme::build(0),
                    Home::from_env(),
                    window,
                    cx,
                )
            })
        };
        Two { short: mk(window, cx), long: mk(window, cx) }
    });
    let (short, long) = root.read_with(vcx, |r, _| (r.short.clone(), r.long.clone()));
    for i in 0..20 {
        event(vcx, &long, AgentEvent::TurnStart);
        event(vcx, &long, AgentEvent::UserPrompt { text: format!("prompt {i}"), images: Vec::new(), command: None });
        event(vcx, &long, AgentEvent::Text(format!("reply {i}\nline 2\nline 3")));
        event(vcx, &long, AgentEvent::BlockEnd);
        event(vcx, &long, AgentEvent::TurnEnd { aborted: false });
    }
    let mk_phase = |n: usize| {
        let tasks = (0..n)
            .map(|i| Task {
                content: format!("Task number {i} with enough text to wrap onto two lines in the overlay"),
                status: Status::Pending,
                blocker: None,
            })
            .collect();
        vec![Phase { name: "Tasks".into(), tasks }]
    };
    event(vcx, &short, AgentEvent::Todo(serde_json::to_value(mk_phase(2)).unwrap()));
    event(vcx, &long, AgentEvent::Todo(serde_json::to_value(mk_phase(20)).unwrap()));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let max = long.read_with(vcx, |v, _| f32::from(v.todo_scroll.max_offset().y));
    assert!(max > 0.0, "the long todo list overflows its overlay");
    let body = vcx.debug_bounds("todo-overlay-body").expect("long todo body is drawn");
    vcx.simulate_event(gpui::ScrollEvent {
        position: body.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-120.))),
        ..Default::default()
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let long_y = long.read_with(vcx, |v, _| f32::from(v.todo_scroll.offset().y));
    let short_y = short.read_with(vcx, |v, _| f32::from(v.todo_scroll.offset().y));
    assert!(long_y < 0.0, "scrolling over the long todo overlay moves it, got {long_y}");
    assert_eq!(short_y, 0.0, "the other tile's todo overlay stays at the top");
    // Scrolling up over the overlay does not scroll the transcript underneath it.
    vcx.simulate_event(gpui::ScrollEvent {
        position: body.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(400.))),
        ..Default::default()
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(long.read_with(vcx, |v, _| v.list.is_following_tail()), "the overlay occludes the transcript");
}

/// Opening a chip's picker gives it the keys even when the field did not have them (a click on the chip, with the
/// focus on the tile).
#[gpui::test]
fn opening_a_chip_picker_takes_the_focus_for_its_keys(cx: &mut TestAppContext) {
    use crate::views::composer::Choices;
    use gpui::Modifiers;
    let (view, vcx) = setup(cx);
    view.update_in(vcx, |v, window, cx| {
        v.make_draft(DraftSettings::default(), None, window, cx);
        v.composer.update(cx, |c, _| {
            c.set_choices(Choices {
                models: Vec::new(),
                roles: 0,
                thinking: vec!["off".into(), "low".into(), "high".into()],
                modes: vec!["ask".into()],
                persistent: false,
            })
        });
        window.focus(&v.focus, cx);
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let composer = view.read_with(vcx, |v, _| v.composer.clone());
    vcx.update(|window, cx| assert!(!composer.read(cx).has_focus(window, cx), "the field lacks focus"));
    let b = vcx.debug_bounds("chip-thinking").expect("the chip is drawn");
    vcx.simulate_click(b.center(), Modifiers::none());
    vcx.simulate_keystrokes("down enter");
    vcx.run_until_parked();
    view.read_with(vcx, |v, _| {
        assert_eq!(v.draft.as_ref().and_then(|d| d.settings.start.thinking.as_deref()), Some("low"));
    });
}

/// An open chip picker takes the keys: Down and Up move the highlight, Enter chooses it, Esc closes it, and none of
/// them reach the field (Enter does not send, Up does not walk the history).
#[gpui::test]
fn a_chip_picker_is_chosen_from_with_the_keys(cx: &mut TestAppContext) {
    use crate::views::composer::{Chip, Choices};
    let (view, vcx) = setup(cx);
    view.update_in(vcx, |v, window, cx| {
        v.make_draft(DraftSettings::default(), None, window, cx);
        v.composer.update(cx, |c, cx| {
            c.set_choices(Choices {
                models: Vec::new(),
                roles: 0,
                thinking: vec!["off".into(), "low".into(), "high".into()],
                modes: vec!["ask".into(), "yolo".into()],
                persistent: false,
            });
            c.open_chip(Some(Chip::Thinking), cx);
        });
    });
    vcx.run_until_parked();
    vcx.simulate_keystrokes("down down");
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    view.read_with(vcx, |v, cx| {
        assert_eq!(v.draft.as_ref().and_then(|d| d.settings.start.thinking.as_deref()), Some("high"));
        assert_eq!(v.composer_text(cx), "", "the keys were the picker's");
    });
    assert!(vcx.debug_bounds("chip-choice-0").is_none(), "the picker closes once a row is chosen");
    view.update_in(vcx, |v, _, cx| v.composer.update(cx, |c, cx| c.open_chip(Some(Chip::Mode), cx)));
    vcx.run_until_parked();
    vcx.simulate_keystrokes("down escape");
    vcx.run_until_parked();
    view.read_with(vcx, |v, _| {
        assert_eq!(v.draft.as_ref().and_then(|d| d.settings.start.permissions.as_deref()), None, "Esc chose nothing");
    });
}

#[gpui::test]
fn pointer_text_selection_copies_characters_words_and_transitions_across_blocks(cx: &mut TestAppContext) {
    use crate::views::markdown::{self, TextTouch};
    use crate::views::transcript::Touch;

    let (view, vcx) = setup(cx);
    event(vcx, &view, AgentEvent::UserPrompt { text: "first prompt here".into(), images: Vec::new(), command: None });
    event(vcx, &view, AgentEvent::Text("alpha beta gamma".into()));
    event(vcx, &view, AgentEvent::BlockEnd);
    let ids: Vec<mu_front::block::BlockId> =
        view.read_with(vcx, |v, _| v.agent.entries().iter().map(|e| e.id).collect());
    assert!(ids.len() >= 2, "prompt and prose blocks exist");
    let (prompt_id, prose_id) = (ids[0], ids[1]);
    let line = "alpha beta gamma";
    let prose = |touch| {
        Touch::Rendered(
            crate::views::transcript::TextTarget::Block(prose_id),
            touch,
            markdown::RenderedText::line(line),
        )
    };

    // Character drag inside prose: "beta" (bytes 6..10).
    view.update_in(vcx, |v, window, cx| {
        v.touch(
            prose(TextTouch::Down {
                span: 1,
                offset: 6,
                click_count: 1,
                word: markdown::word_range(line, 6),
                len: line.len(),
            }),
            window,
            cx,
        );
        v.touch(
            prose(TextTouch::Over { span: 1, offset: 10, word: markdown::word_range(line, 10), len: line.len() }),
            window,
            cx,
        );
        assert!(v.copy_selection(cx), "character selection copies");
        assert!(v.transcript.selected.is_empty(), "in-block selection does not whole-tint the block");
        assert!(v.transcript.text_selection.is_some());
    });
    assert_eq!(vcx.read_from_clipboard().and_then(|c| c.text()), Some("beta".into()));

    // Double-click word selection: "gamma" (bytes 11..16).
    view.update_in(vcx, |v, window, cx| {
        v.touch(
            prose(TextTouch::Down {
                span: 1,
                offset: 13,
                click_count: 2,
                word: markdown::word_range(line, 13),
                len: line.len(),
            }),
            window,
            cx,
        );
        assert!(v.copy_selection(cx), "double-click word selection copies");
    });
    assert_eq!(vcx.read_from_clipboard().and_then(|c| c.text()), Some("gamma".into()));

    // Dragging across into the prompt block transitions to whole-block selection.
    view.update_in(vcx, |v, window, cx| {
        v.touch(
            Touch::Rendered(
                crate::views::transcript::TextTarget::Block(prompt_id),
                TextTouch::Over { span: 1, offset: 3, word: 0..5, len: 17 },
                markdown::RenderedText::line("first prompt here"),
            ),
            window,
            cx,
        );
        assert!(v.transcript.text_selection.is_none(), "cross-block drag clears in-block selection");
        assert!([prompt_id, prose_id].iter().all(|id| v.transcript.selected.iter().any(|r| r.anchor == *id)));
        assert!(v.copy_selection(cx), "cross-block selection copies both blocks");
    });
    assert_eq!(vcx.read_from_clipboard().and_then(|c| c.text()), Some("first prompt here\n\nalpha beta gamma".into()));
}

#[gpui::test]
fn ctrl_o_cycles_compact_outline_and_expanded_depths(cx: &mut TestAppContext) {
    use crate::views::transcript::{FoldDepth, RowKind, keys};
    let (view, vcx) = setup(cx);
    event(
        vcx,
        &view,
        AgentEvent::ToolStart {
            id: "b1".into(),
            name: "bash".into(),
            args: json!({"command": "echo hi"}),
            builtin: true,
        },
    );
    event(
        vcx,
        &view,
        AgentEvent::ToolEnd { id: "b1".into(), name: "bash".into(), output: mu_base::tool::ToolOutput::ok("hi") },
    );
    event(
        vcx,
        &view,
        AgentEvent::ToolStart { id: "r1".into(), name: "read".into(), args: json!({"path": "a.rs"}), builtin: true },
    );
    event(
        vcx,
        &view,
        AgentEvent::ToolEnd { id: "r1".into(), name: "read".into(), output: mu_base::tool::ToolOutput::ok("a") },
    );

    view.read_with(vcx, |v, _| {
        assert_eq!(v.transcript.depth, FoldDepth::Compact);
        let vis = keys(&v.agent, &v.transcript);
        assert_eq!(vis.len(), 1, "Compact collapses the work group to one row");
        assert_eq!(vis[0].row().map(|r| r.kind), Some(RowKind::Work));
    });

    // 1st Ctrl+O: Outline (groups open, tool details still collapsed).
    view.update(vcx, |v, _| v.toggle_expanded());
    view.read_with(vcx, |v, _| {
        assert_eq!(v.transcript.depth, FoldDepth::Outline);
        let vis = keys(&v.agent, &v.transcript);
        assert_eq!(vis.len(), 3, "Outline expands the group to show its tool rows");
        assert_eq!(vis[1].expanded(), Some(false), "bash detail stays folded in Outline");
    });

    // 2nd Ctrl+O: Expanded (groups open AND tool details open).
    view.update(vcx, |v, _| v.toggle_expanded());
    view.read_with(vcx, |v, _| {
        assert_eq!(v.transcript.depth, FoldDepth::Expanded);
        let vis = keys(&v.agent, &v.transcript);
        assert_eq!(vis.len(), 3);
        assert_eq!(vis[1].expanded(), Some(true), "bash detail opens in Expanded");
    });

    // 3rd Ctrl+O: back to Compact.
    view.update(vcx, |v, _| v.toggle_expanded());
    view.read_with(vcx, |v, _| {
        assert_eq!(v.transcript.depth, FoldDepth::Compact);
        let vis = keys(&v.agent, &v.transcript);
        assert_eq!(vis.len(), 1, "3rd press returns to Compact");
    });
}

#[gpui::test]
fn pointer_text_selection_copies_from_live_background_command(cx: &mut TestAppContext) {
    use crate::views::markdown::{self, TextTouch};
    use crate::views::transcript::Touch;
    let (view, vcx) = setup(cx);
    let status = mu_base::events::SubagentStatus {
        name: "bg-1".into(),
        agent: "bash".into(),
        kind: mu_base::events::JobKind::Bash,
        task: "cargo test -p mu-gui".into(),
        state: mu_base::events::SubagentState::Running,
        started: std::time::SystemTime::now(),
        ended: None,
        tools: 0,
        last: "ok".into(),
        note: None,
        cwd: std::path::PathBuf::from("/repo"),
        session: None,
        ports: Vec::new(),
        call: None,
        model: None,
        delivered: false,
        result_line: None,
    };
    event(vcx, &view, AgentEvent::Jobs(vec![status]));
    view.update(vcx, |v, _| {
        v.agent.job_out.insert("bg-1".into(), "running 3 tests\ntest alpha ... ok".into());
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));

    let cmd_line = "$ cargo test -p mu-gui";
    let job = |touch| {
        Touch::Rendered(
            crate::views::transcript::TextTarget::Job(Rc::from("bg-1")),
            touch,
            markdown::RenderedText::line(cmd_line),
        )
    };
    view.update_in(vcx, |v, window, cx| {
        v.touch(
            job(TextTouch::Down {
                span: 1,
                offset: 2,
                click_count: 1,
                word: markdown::word_range(cmd_line, 2),
                len: cmd_line.len(),
            }),
            window,
            cx,
        );
        v.touch(
            job(TextTouch::Over { span: 1, offset: 12, word: markdown::word_range(cmd_line, 12), len: cmd_line.len() }),
            window,
            cx,
        );
        assert!(v.copy_selection(cx), "character selection in live background command copies");
    });
    assert_eq!(vcx.read_from_clipboard().and_then(|c| c.text()), Some("cargo test".into()));
}

#[gpui::test]
fn live_background_bash_job_starts_compact_and_toggles_expanded(cx: &mut TestAppContext) {
    use crate::views::transcript::{COMPACT_JOB_TAIL, FoldDepth, Touch, job_expanded, job_visible_tail};
    let (view, vcx) = setup(cx);
    let status = mu_base::events::SubagentStatus {
        name: "bg-long".into(),
        agent: "bash".into(),
        kind: mu_base::events::JobKind::Bash,
        state: mu_base::events::SubagentState::Running,
        tools: 0,
        last: String::new(),
        task: "uv run e2e".into(),
        note: None,
        started: std::time::SystemTime::now(),
        ended: None,
        session: None,
        cwd: std::path::PathBuf::from("/tmp"),
        ports: Vec::new(),
        call: None,
        model: None,
        delivered: false,
        result_line: None,
    };
    event(vcx, &view, AgentEvent::Jobs(vec![status]));
    let ten_lines = (1..=10).map(|i| format!("warning line {i}")).collect::<Vec<_>>().join("\n");
    view.update(vcx, |v, _| {
        v.agent.job_out.insert("bg-long".into(), ten_lines);
    });

    view.read_with(vcx, |v, _| {
        assert!(!job_expanded(&v.transcript, "bg-long"));
        let tail = job_visible_tail(&v.agent, &v.transcript, "bg-long");
        assert_eq!(tail.len(), COMPACT_JOB_TAIL);
        assert_eq!(tail.last().map(String::as_str), Some("warning line 10"));
    });

    view.update_in(vcx, |v, window, cx| {
        v.touch(Touch::ToggleJob(Rc::from("bg-long")), window, cx);
    });
    view.read_with(vcx, |v, _| {
        assert!(job_expanded(&v.transcript, "bg-long"));
        let tail = job_visible_tail(&v.agent, &v.transcript, "bg-long");
        assert_eq!(tail.len(), v.transcript.limits.bash_tail);
    });

    view.update(vcx, |v, _| {
        v.toggle_expanded();
        assert_eq!(v.transcript.depth, FoldDepth::Outline);
        assert!(!job_expanded(&v.transcript, "bg-long"));
        v.toggle_expanded();
        assert_eq!(v.transcript.depth, FoldDepth::Expanded);
        assert!(job_expanded(&v.transcript, "bg-long"));
    });
}

#[gpui::test]
fn live_subagents_group_and_toggle(cx: &mut TestAppContext) {
    use mu_base::events::{JobKind, SubagentState};
    use transcript::{FoldDepth, Touch, job_expanded, job_group_expanded};

    let (view, vcx) = setup(cx);
    // Include a subagent literally named "subagents" to verify group and item fold keys never collide.
    let mut runner = subagent_on_host();
    runner.name = "subagents".into();
    runner.state = SubagentState::Running;
    let mut medical = subagent_on_host();
    medical.name = "Medical".into();
    medical.state = SubagentState::Queued;
    event(vcx, &view, AgentEvent::Jobs(vec![runner, medical]));
    draw(vcx);

    view.read_with(vcx, |v, _| {
        assert!(!job_group_expanded(&v.transcript, JobKind::Subagent));
        assert_eq!(v.unit_keys.iter().filter(|k| k.is_live_job()).count(), 1);
    });
    assert!(vcx.debug_bounds("subagents-toggle").is_some());

    view.update_in(vcx, |v, window, cx| {
        v.touch(Touch::ToggleJobGroup(JobKind::Subagent), window, cx);
    });
    view.read_with(vcx, |v, _| {
        assert!(job_group_expanded(&v.transcript, JobKind::Subagent));
        assert!(!job_expanded(&v.transcript, "subagents"));
        assert_eq!(v.unit_keys.iter().filter(|k| k.is_live_job()).count(), 3);
    });

    view.update_in(vcx, |v, window, cx| {
        v.touch(Touch::ToggleJob(Rc::from("subagents")), window, cx);
    });
    view.read_with(vcx, |v, _| {
        assert!(job_group_expanded(&v.transcript, JobKind::Subagent));
        assert!(job_expanded(&v.transcript, "subagents"));
        assert!(!job_expanded(&v.transcript, "Medical"));
    });

    view.update(vcx, |v, _| {
        v.toggle_expanded();
        assert_eq!(v.transcript.depth, FoldDepth::Outline);
        assert!(job_group_expanded(&v.transcript, JobKind::Subagent));
        assert!(!job_expanded(&v.transcript, "subagents"));
        v.toggle_expanded();
        assert_eq!(v.transcript.depth, FoldDepth::Expanded);
        assert!(job_expanded(&v.transcript, "subagents"));
    });
}

#[gpui::test]
fn selectable_live_job_text_toggles_on_single_click_but_not_selection(cx: &mut TestAppContext) {
    use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, point, size};
    use transcript::{JobLayout, job_expanded};

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(size(px(660.), px(720.)));
    event(vcx, &view, AgentEvent::user_prompt("Which tests are left?"));
    event(vcx, &view, AgentEvent::TurnStart);
    event(vcx, &view, AgentEvent::Jobs(many_running_jobs(2)));
    event(vcx, &view, AgentEvent::JobOutput { id: "job-0".into(), tail: "all tests passed".into() });
    draw(vcx);
    let chrome = view.read_with(vcx, |v, _| px(720.) - v.list.viewport_bounds().size.height);
    vcx.simulate_resize(size(px(660.), chrome + px(440.)));
    for _ in 0..3 {
        draw(vcx);
    }
    view.read_with(vcx, |v, _| assert!(matches!(v.transcript.job_layout, JobLayout::Preview(_))));

    let none = Modifiers::none();
    let left = MouseButton::Left;
    let text_at = |vcx: &mut VisualTestContext, name| {
        let b = vcx.debug_bounds(name).unwrap_or_else(|| panic!("missing {name}"));
        point(b.left() + px(5.), b.center().y)
    };
    let assert_open = |vcx: &mut VisualTestContext, name, open| {
        view.read_with(vcx, |v, _| assert_eq!(job_expanded(&v.transcript, name), open, "{name}"));
    };
    for field in ["compact-job-name", "compact-job-command", "compact-job-tail"] {
        let at = text_at(vcx, field);
        vcx.simulate_click(at, none);
        draw(vcx);
        assert_open(vcx, "job-0", true);
        let title = text_at(vcx, "bash-job-title");
        vcx.simulate_click(title, none);
        draw(vcx);
        assert_open(vcx, "job-0", false);
    }
    for open in [true, false] {
        let title = text_at(vcx, "subagent-job-title");
        vcx.simulate_click(title, none);
        draw(vcx);
        assert_open(vcx, "job-1", open);
    }

    let at = text_at(vcx, "compact-job-command");
    vcx.simulate_mouse_down(at, left, none);
    draw(vcx);
    vcx.simulate_mouse_move(point(at.x + px(45.), at.y), left, none);
    view.read_with(vcx, |v, _| assert!(v.transcript.text_selection.is_some()));
    draw(vcx);
    vcx.simulate_mouse_move(at, left, none);
    vcx.simulate_mouse_up(at, left, none);
    assert_open(vcx, "job-0", false);

    for click_count in [2, 3] {
        vcx.simulate_event(MouseDownEvent {
            position: at,
            button: left,
            modifiers: none,
            click_count,
            first_mouse: false,
        });
        draw(vcx);
        vcx.simulate_event(MouseUpEvent { position: at, button: left, modifiers: none, click_count });
        assert_open(vcx, "job-0", false);
        view.read_with(vcx, |v, _| assert!(v.transcript.text_selection.is_some()));
    }
}

#[gpui::test]
fn collapsed_subagent_group_stays_visible_in_short_tile(cx: &mut TestAppContext) {
    use mu_base::events::SubagentState;
    use transcript::JobLayout;

    let (view, vcx) = setup(cx);
    vcx.simulate_resize(gpui::size(px(660.), px(520.)));
    event(vcx, &view, AgentEvent::user_prompt("Run trials"));
    event(vcx, &view, AgentEvent::TurnStart);
    event(vcx, &view, AgentEvent::Text("Started workers.".into()));
    let jobs: Vec<_> = (0..8)
        .map(|i| {
            let mut s = subagent_on_host();
            s.name = format!("Worker{i}");
            s.state = if i == 0 { SubagentState::Running } else { SubagentState::Queued };
            s
        })
        .collect();
    event(vcx, &view, AgentEvent::Jobs(jobs));
    for _ in 0..3 {
        draw(vcx);
    }
    view.read_with(vcx, |v, _| {
        assert_ne!(v.transcript.job_layout, JobLayout::Count, "1 collapsed group fits without hiding behind Count");
        assert_eq!(v.unit_keys.iter().filter(|k| k.is_live_job()).count(), 1);
    });
    assert!(vcx.debug_bounds("subagents-toggle").is_some());
}

/// `count` running jobs, alternately background commands and subagents, each named `job-N`.
fn many_running_jobs(count: usize) -> Vec<mu_base::events::SubagentStatus> {
    use mu_base::events::JobKind;
    (0..count)
        .map(|i| {
            let mut s = subagent_on_host();
            s.name = format!("job-{i}");
            s.session = None;
            s.cwd = PathBuf::from("/repo");
            s.task = format!("task number {i}");
            if i % 2 == 0 {
                s.kind = JobKind::Bash;
                s.agent = "bash".into();
            }
            s
        })
        .collect()
}

fn draw(vcx: &mut VisualTestContext) {
    vcx.update(|window, cx| window.draw(cx).clear(cx));
}

fn assert_prompt_and_reply_in_view(view: &Entity<SessionView>, vcx: &mut VisualTestContext) {
    let (viewport, layout) = view.read_with(vcx, |v, _| (v.list.viewport_bounds(), v.transcript.job_layout));
    for name in ["block-prompt", "block-reply"] {
        let b = vcx.debug_bounds(name).unwrap_or_else(|| panic!("{name} missing in {layout:?}"));
        assert!(
            b.size.height > px(0.) && b.top() >= viewport.top() && b.bottom() <= viewport.bottom(),
            "{name} {b:?} outside {viewport:?} in {layout:?}"
        );
    }
}

#[gpui::test]
fn a_prompt_and_its_streaming_reply_stay_in_view_while_many_jobs_run(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    let jobs = many_running_jobs(60);
    event(vcx, &view, AgentEvent::Jobs(jobs.clone()));
    for job in jobs.iter().filter(|j| j.kind == mu_base::events::JobKind::Bash) {
        let tail = (0..8).map(|n| format!("{} line {n}", job.name)).collect::<Vec<_>>().join("\n");
        event(vcx, &view, AgentEvent::JobOutput { id: job.name.clone(), tail });
    }
    draw(vcx);
    event(vcx, &view, AgentEvent::user_prompt("please check everything"));
    event(vcx, &view, AgentEvent::TurnStart);
    draw(vcx);
    view.read_with(vcx, |v, _| assert!(v.agent.running));
    for text in ["Checking", " the session tests."] {
        event(vcx, &view, AgentEvent::Text(text.into()));
        draw(vcx);
        assert_prompt_and_reply_in_view(&view, vcx);
        event(vcx, &view, AgentEvent::JobOutput { id: "job-0".into(), tail: "more output".into() });
    }
}

#[gpui::test]
fn live_jobs_compress_and_recover_as_the_tile_resizes(cx: &mut TestAppContext) {
    use transcript::JobLayout;
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(gpui::size(px(660.), px(1100.)));
    event(vcx, &view, AgentEvent::user_prompt("Which tests are left?"));
    event(vcx, &view, AgentEvent::TurnStart);
    event(vcx, &view, AgentEvent::Text("Only the session tests.".into()));
    event(vcx, &view, AgentEvent::Jobs(many_running_jobs(3)));
    event(
        vcx,
        &view,
        AgentEvent::JobOutput { id: "job-0".into(), tail: "a line\na second line\nthe last line".into() },
    );
    // Open the background-jobs group so all 3 active jobs compete for vertical space as the tile shrinks.
    view.update_in(vcx, |v, window, cx| {
        v.touch(transcript::Touch::ToggleJobGroup(mu_base::events::JobKind::Bash), window, cx);
    });
    draw(vcx);
    let chrome = view.read_with(vcx, |v, _| px(1100.) - v.list.viewport_bounds().size.height);
    for (height, expected) in [(1100., 4), (580., 4), (380., 4), (235., 1), (185., 0), (1100., 4)] {
        vcx.simulate_resize(gpui::size(px(660.), chrome + px(height)));
        // The list measures the turn, then redraws at the density it can fit.
        for _ in 0..3 {
            draw(vcx);
        }
        for _ in 0..2 {
            draw(vcx);
            assert_prompt_and_reply_in_view(&view, vcx);
            assert_eq!(vcx.debug_bounds("active-job-count").is_some(), expected == 0);
            view.read_with(vcx, |v, _| {
                assert_eq!(v.unit_keys.iter().filter(|k| k.is_live_job()).count(), expected, "height {height}");
                let layout = v.transcript.job_layout;
                assert!(
                    matches!(
                        (height as usize, layout),
                        (1100, JobLayout::Card(_))
                            | (580, JobLayout::Preview(_))
                            | (380, JobLayout::Line)
                            | (235, JobLayout::Chips)
                            | (185, JobLayout::Count)
                    ),
                    "height {height}: {layout:?}"
                );
            });
        }
    }
}

#[gpui::test]
fn live_jobs_yield_to_a_growing_reply(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(gpui::size(px(660.), px(720.)));
    event(vcx, &view, AgentEvent::user_prompt("Which tests are left?"));
    event(vcx, &view, AgentEvent::TurnStart);
    event(vcx, &view, AgentEvent::Jobs(many_running_jobs(3)));
    event(vcx, &view, AgentEvent::Text("The tests are running.".into()));
    view.update_in(vcx, |v, window, cx| {
        v.touch(transcript::Touch::ToggleJobGroup(mu_base::events::JobKind::Bash), window, cx);
    });
    for _ in 0..3 {
        draw(vcx);
    }
    let initial = view.read_with(vcx, |v, _| v.transcript.job_layout);
    assert!(matches!(initial, transcript::JobLayout::Preview(_)));
    event(vcx, &view, AgentEvent::Text(" The session tests are still waiting for the build to finish.".repeat(10)));
    for _ in 0..3 {
        draw(vcx);
    }
    assert_prompt_and_reply_in_view(&view, vcx);
    view.read_with(vcx, |v, _| {
        assert!(matches!(
            v.transcript.job_layout,
            transcript::JobLayout::Line | transcript::JobLayout::Chips | transcript::JobLayout::Count
        ))
    });
}

#[gpui::test]
fn live_job_stays_visible_after_turn_started_without_a_prompt(cx: &mut TestAppContext) {
    use transcript::JobLayout;
    let (view, vcx) = setup(cx);
    // At 600px tall, overflow layout only fits Preview for 1 job, whereas measuring from Block::Woken fits Card.
    vcx.simulate_resize(gpui::size(px(660.), px(600.)));
    event(vcx, &view, AgentEvent::user_prompt("Run the storage benchmark"));
    event(vcx, &view, AgentEvent::TurnStart);
    let long_reply =
        (0..45).map(|i| format!("Benchmark step {i} completed on local NVMe.")).collect::<Vec<_>>().join("\n\n");
    event(vcx, &view, AgentEvent::Text(long_reply));
    event(vcx, &view, AgentEvent::TurnEnd { aborted: false });
    event(vcx, &view, AgentEvent::Woken { jobs: false, notify: false });
    event(vcx, &view, AgentEvent::TurnStart);
    event(vcx, &view, AgentEvent::Notice("bg_52 output matched: Finished `dev` profile".into()));
    event(vcx, &view, AgentEvent::Jobs(many_running_jobs(1)));
    for _ in 0..4 {
        draw(vcx);
    }
    assert!(vcx.debug_bounds("active-job-count").is_none(), "job should render in transcript, not collapse to count");
    view.read_with(vcx, |v, _| {
        assert!(
            matches!(v.transcript.job_layout, JobLayout::Card(_)),
            "short woken turn should measure from Block::Woken, not overflow: {:?}",
            v.transcript.job_layout
        );
        assert!(v.transcript.turn_overflows.is_none());
        assert_eq!(v.unit_keys.iter().filter(|k| k.is_live_job()).count(), 1);
    });
}

#[gpui::test]
fn live_job_stays_visible_when_single_turn_exceeds_viewport(cx: &mut TestAppContext) {
    use transcript::JobLayout;
    let (view, vcx) = setup(cx);
    vcx.simulate_resize(gpui::size(px(660.), px(760.)));
    event(vcx, &view, AgentEvent::user_prompt("Run the full suite"));
    event(vcx, &view, AgentEvent::TurnStart);
    let long_reply = (0..50)
        .map(|i| format!("Long reply paragraph {i} pushing the prompt off screen."))
        .collect::<Vec<_>>()
        .join("\n\n");
    event(vcx, &view, AgentEvent::Text(long_reply));
    event(vcx, &view, AgentEvent::Jobs(many_running_jobs(1)));
    for _ in 0..4 {
        draw(vcx);
    }
    let settled = view.read_with(vcx, |v, _| v.transcript.job_layout);
    assert_ne!(settled, JobLayout::Count, "tall turn in a tall tile should still show the live job");
    assert!(vcx.debug_bounds("active-job-count").is_none());
    // Subsequent draws must not oscillate back to Count.
    for _ in 0..3 {
        draw(vcx);
        view.read_with(vcx, |v, _| {
            assert_eq!(v.transcript.job_layout, settled);
            assert_eq!(v.unit_keys.iter().filter(|k| k.is_live_job()).count(), 1);
        });
    }
}

#[gpui::test]
fn sending_while_browsing_with_many_running_jobs_shows_the_prompt_and_reply(cx: &mut TestAppContext) {
    let (view, vcx) = setup(cx);
    let (session, _rx) = Session::channel();
    view.update(vcx, |v, _| v.session = Some(session));
    event(vcx, &view, AgentEvent::Replay(true));
    for i in 0..200 {
        event(vcx, &view, AgentEvent::Notice(format!("earlier note {i}")));
    }
    event(vcx, &view, AgentEvent::Replay(false));
    let status = mu_base::events::StatusSnapshot { model_id: "anthropic/haiku-5.5".into(), ..Default::default() };
    event(vcx, &view, AgentEvent::Status(status));
    event(vcx, &view, AgentEvent::Jobs(many_running_jobs(60)));
    draw(vcx);
    view.update(vcx, |v, _| {
        v.list.pause_following_tail();
        v.list.scroll_to(gpui::ListOffset { item_ix: 0, offset_in_item: gpui::px(0.) });
    });
    draw(vcx);
    view.read_with(vcx, |v, _| assert!(!v.list.is_following_tail(), "the reader is browsing"));

    vcx.update(|window, cx| {
        view.update(cx, |v, cx| v.composer.update(cx, |c, cx| c.set_text("while browsing", window, cx)));
    });
    vcx.simulate_keystrokes("enter");
    view.read_with(vcx, |v, _| assert!(v.agent.running, "the enter submitted: {:?}", notices(v).last()));
    event(vcx, &view, AgentEvent::user_prompt("while browsing"));
    event(vcx, &view, AgentEvent::TurnStart);
    event(vcx, &view, AgentEvent::Text("reply streaming".into()));
    draw(vcx);
    view.read_with(vcx, |v, _| {
        assert!(v.list.is_following_tail(), "sending brings the reader back to the end");
    });
    assert_prompt_and_reply_in_view(&view, vcx);
}

#[gpui::test]
fn read_tool_result_image_renders_thumbnail_and_requests_quicklook(cx: &mut TestAppContext) {
    use crate::views::transcript::Touch;
    const PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00,
        0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00,
        0x0a, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d,
        0xb4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];
    let (view, vcx) = setup(cx);
    let img = mu_base::image::from_bytes(PNG.to_vec()).expect("store png blob");
    let mut output = mu_base::tool::ToolOutput::ok("Image: pic.png (image/png, 67 bytes)");
    output.images.push(img);
    event(
        vcx,
        &view,
        AgentEvent::ToolStart { id: "r1".into(), name: "read".into(), args: json!({"path": "pic.png"}), builtin: true },
    );
    event(vcx, &view, AgentEvent::ToolEnd { id: "r1".into(), name: "read".into(), output });
    vcx.update(|window, cx| window.draw(cx).clear(cx));

    assert!(vcx.debug_bounds("thumbnail").is_some(), "read tool result should render an inline image thumbnail");
    let block_id = view.read_with(vcx, |v, _| v.agent.entries().last().expect("result entry").id);
    let preview = Rc::new(RefCell::new(None));
    let seen = preview.clone();
    let _sub = vcx.update(|_, cx| {
        cx.subscribe(&view, move |_, ev, _| {
            if let SessionEvent::QuickLook { image, number, block } = ev {
                *seen.borrow_mut() = Some((image.clone(), *number, *block));
            }
        })
    });
    view.update_in(vcx, |v, window, cx| v.touch(Touch::Image(block_id, 0), window, cx));
    let (image, number, block) = preview.borrow_mut().take().expect("the thumbnail asks the window to open Quick Look");
    assert_eq!((number, block), (1, Some(block_id)));
    assert!(image.held(), "the read image is available locally");
    assert_eq!(image.mime, "image/png");
}

fn click_screenshot_link(cx: &mut TestAppContext, text: &str, expected: &str) {
    use crate::bridge::{HostProxy, SessionIn};
    use base64::Engine as _;
    use gpui::Modifiers;
    use mu_front::host::files::{READ_BYTES, ReadReply};
    let (view, vcx) = setup(cx);
    let (tx, mut calls) = tokio::sync::mpsc::unbounded_channel();
    view.update(vcx, |v, _| {
        v.host = Some(HostProxy::new(tx));
        v.set_host_name("dev-vm".into());
        v.cwd = PathBuf::from("/work/repo");
    });
    event(vcx, &view, AgentEvent::Replay(true));
    event(vcx, &view, AgentEvent::TurnStart);
    event(vcx, &view, AgentEvent::Text(text.into()));
    event(vcx, &view, AgentEvent::TurnEnd { aborted: false });
    event(vcx, &view, AgentEvent::Replay(false));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    artifacts::handed();
    let link = vcx.debug_bounds("markdown-link-text").expect("a clickable link");
    vcx.simulate_click(gpui::point(link.left() + gpui::px(10.0), link.center().y), Modifiers::none());
    vcx.run_until_parked();
    let Ok(SessionIn::HostCall { name, args, reply }) = calls.try_recv() else { panic!("no host request for {text}") };
    assert_eq!(name, READ_BYTES);
    assert_eq!(args["path"], expected);
    let data_b64 = base64::engine::general_purpose::STANDARD.encode(artifacts::PNG);
    let data = ReadReply { size: artifacts::PNG.len() as u64, data_b64 };
    reply.send(Ok(serde_json::to_value(data).unwrap())).unwrap();
    vcx.run_until_parked();
    let opened = artifacts::handed();
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0].file_name(), Path::new(expected).file_name());
    assert_ne!(opened[0], Path::new(expected));
    assert_eq!(std::fs::read(&opened[0]).unwrap(), artifacts::PNG);
}

#[gpui::test]
fn relative_screenshot_link_in_table_reads_from_agent_cwd(cx: &mut TestAppContext) {
    click_screenshot_link(
        cx,
        "| iPhone 17 |\n|---|\n| [View screenshot](ios/build/screenshots/iphone.png) |",
        "/work/repo/ios/build/screenshots/iphone.png",
    );
}

#[gpui::test]
fn file_screenshot_link_in_list_reads_from_agent(cx: &mut TestAppContext) {
    click_screenshot_link(cx, "- [iPad](file:///some/remote/ipad.png)", "/some/remote/ipad.png");
}

#[gpui::test]
fn bare_absolute_and_file_model_links_read_from_remote_agent(cx: &mut TestAppContext) {
    click_screenshot_link(cx, "- [Full rack STL](</home/user/models/rack-v3.stl>)", "/home/user/models/rack-v3.stl");
    click_screenshot_link(cx, "- [STEP file](file:///some/remote/rack-v3.step)", "/some/remote/rack-v3.step");
    click_screenshot_link(cx, "- [Editable model](~/models/rack-v3.sc)", "/Users/me/models/rack-v3.sc");
}

#[gpui::test]
fn bare_absolute_file_link_opens_directly_when_local(cx: &mut TestAppContext) {
    use gpui::Modifiers;
    let dir = mu_testutil::tmp();
    let target = dir.path().join("rack-v3.stl");
    std::fs::write(&target, b"solid test\nendsolid test\n").unwrap();
    let (view, vcx) = setup(cx);
    let md = format!("- [Full rack STL](<{}>)", target.display());
    event(vcx, &view, AgentEvent::Replay(true));
    event(vcx, &view, AgentEvent::TurnStart);
    event(vcx, &view, AgentEvent::Text(md));
    event(vcx, &view, AgentEvent::TurnEnd { aborted: false });
    event(vcx, &view, AgentEvent::Replay(false));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    artifacts::handed();
    let link = vcx.debug_bounds("markdown-link-text").expect("a clickable link");
    vcx.simulate_click(gpui::point(link.left() + gpui::px(10.0), link.center().y), Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(artifacts::handed(), [std::fs::canonicalize(&target).unwrap()]);
}

// ---------------------------------------------------------------------------------------------------- ask artifacts

mod artifacts {
    use super::*;
    use crate::pane;
    use mu_base::config::AskLayout;
    use mu_base::events::{Answer, Artifact};
    use mu_front::host::images::{IMAGE_BYTES, ImageReply};
    use mu_front::limits::ARTIFACT_PAGE_BYTES;

    /// `super::event`, once the test holds its turn on the environment: the view's home is the one the blobs are in.
    fn event(vcx: &mut VisualTestContext, view: &Entity<SessionView>, ev: AgentEvent) {
        view.update(vcx, |v, _| v.home = Home::from_env());
        super::event(vcx, view, ev)
    }

    pub(super) const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89";

    /// A directory of a test's files, and the shared turn on the environment that its blob store needs: the store is
    /// under `MU_HOME`, which an end-to-end test moves.
    struct Kept {
        dir: mu_testutil::TempDir,
        _turn: Rc<std::sync::RwLockReadGuard<'static, ()>>,
    }

    impl Kept {
        fn path(&self) -> &Path {
            self.dir.path()
        }
    }

    /// The turn of the test running on this thread: one for all its `artifact` calls, released when the last of them
    /// is dropped, so no thread holds it past its test.
    fn turn() -> Rc<std::sync::RwLockReadGuard<'static, ()>> {
        thread_local! {
            static HELD: std::cell::RefCell<std::rc::Weak<std::sync::RwLockReadGuard<'static, ()>>> =
                const { std::cell::RefCell::new(std::rc::Weak::new()) };
        }
        HELD.with(|held| {
            let mut held = held.borrow_mut();
            held.upgrade().unwrap_or_else(|| {
                let turn = Rc::new(crate::e2e::env_turn());
                *held = Rc::downgrade(&turn);
                turn
            })
        })
    }

    /// The artifact of `bytes` kept as `name` in a directory of its own, as the tool would load it.
    fn artifact(name: &str, bytes: &[u8]) -> (Kept, Artifact) {
        let turn = turn();
        mu_testutil::home();
        let dir = mu_testutil::tmp();
        std::fs::write(dir.path().join(name), bytes).unwrap();
        let loaded = mu_base::artifact::load(name, |n| dir.path().join(n)).unwrap();
        (Kept { dir, _turn: turn }, loaded)
    }

    fn url(target: &str) -> Artifact {
        mu_base::artifact::load(target, |p| PathBuf::from(p)).unwrap()
    }

    fn ask(labels: &[&str], artifacts: Vec<Option<Artifact>>) -> (AgentEvent, oneshot::Receiver<Option<Vec<Answer>>>) {
        let mut q = question("Which one?", labels);
        for (o, a) in q.options.iter_mut().zip(artifacts) {
            o.artifact = a;
        }
        let (reply, rx) = oneshot::channel();
        (AgentEvent::Ask { questions: vec![q], reply }, rx)
    }

    /// What was handed to the system's app since the last call.
    pub(super) fn handed() -> Vec<PathBuf> {
        super::super::artifacts::HANDED.with(|h| std::mem::take(&mut *h.borrow_mut()))
    }

    fn state(vcx: &mut VisualTestContext, view: &Entity<SessionView>) -> String {
        view.read_with(vcx, |v, _| v.artifact_state())
    }

    fn press(vcx: &mut VisualTestContext, view: &Entity<SessionView>, code: KeyCode) {
        assert!(key(vcx, view, Key::plain(code)), "{code:?} reaches the ask");
        vcx.run_until_parked();
    }

    fn draw(vcx: &mut VisualTestContext) {
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    }

    #[gpui::test]
    fn a_long_sketch_choice_wraps_and_click_or_space_previews_without_answering(cx: &mut TestAppContext) {
        let (view, vcx) = setup(cx);
        let (_dir, image) = artifact("sketch.png", PNG);
        let (mut ask, mut rx) = ask(&["Compact", "Inline"], vec![Some(image.clone()), Some(image.clone())]);
        let AgentEvent::Ask { questions, .. } = &mut ask else { unreachable!() };
        questions[0].options[0].description = Some("Keep this explanation readable in a narrow tile. ".repeat(30));
        let previews = Rc::new(RefCell::new(Vec::new()));
        let seen = previews.clone();
        let _sub = vcx.update(|_, cx| {
            cx.subscribe(&view, move |_, ev, _| {
                if let SessionEvent::QuickLook { image, number, .. } = ev {
                    seen.borrow_mut().push((*number, image.data.clone()));
                }
            })
        });
        event(vcx, &view, ask);
        vcx.run_until_parked();
        draw(vcx);
        let row = vcx.debug_bounds("dock-row-0").unwrap();
        press(vcx, &view, KeyCode::PageDown);
        draw(vcx);
        assert!(
            vcx.debug_bounds("dock-row-0").unwrap().origin.y < row.origin.y,
            "page down reveals more of the choice"
        );
        let picture = vcx.debug_bounds("artifact-surface").unwrap();
        vcx.simulate_click(picture.center(), gpui::Modifiers::none());
        press(vcx, &view, KeyCode::Right);
        press(vcx, &view, KeyCode::Char(' '));
        let seen = previews.borrow();
        assert_eq!(seen.iter().map(|(n, _)| *n).collect::<Vec<_>>(), [1, 2]);
        assert!(seen.iter().all(|(_, data)| mu_base::image::blob_hash(data) == Some(image.blob.as_str())));
        assert!(rx.try_recv().is_err());
    }

    #[gpui::test]
    fn three_images_fill_the_tile_and_the_arrows_follow_them_until_a_digit_answers(cx: &mut TestAppContext) {
        let (view, vcx) = setup(cx);
        let held: Vec<_> = (1..=3u8).map(|n| artifact(&format!("{n}.png"), &[PNG, &[n; 40]].concat())).collect();
        let (event_, mut rx) = ask(&["One", "Two", "Three"], held.iter().map(|(_, a)| Some(a.clone())).collect());
        event(vcx, &view, event_);
        vcx.run_until_parked();
        draw(vcx);
        assert_eq!(state(vcx, &view), "One: image");
        view.read_with(vcx, |v, _| {
            assert!(v.ask_with_artifacts() && !v.artifact_pane_shown(), "layout A: no pane beside the tile");
        });
        assert!(vcx.debug_bounds("dock-row-2").is_some(), "the strip has its three options");
        assert!(vcx.debug_bounds("artifact-surface").is_some(), "the artifact fills the tile's body");
        press(vcx, &view, KeyCode::Right);
        assert_eq!(state(vcx, &view), "Two: image", "→ shows the next option's artifact");
        press(vcx, &view, KeyCode::Left);
        press(vcx, &view, KeyCode::Left);
        assert_eq!(state(vcx, &view), "One: image", "← from the first goes to Other, which keeps the artifact");
        press(vcx, &view, KeyCode::Left);
        assert_eq!(state(vcx, &view), "Three: image", "← wraps");
        // The switcher highlights too.
        view.update_in(vcx, |v, window, cx| v.highlight_option(1, window, cx));
        assert_eq!(state(vcx, &view), "Two: image");
        press(vcx, &view, KeyCode::Char('3'));
        match rx.try_recv() {
            Ok(Some(answers)) => assert!(matches!(&answers[0], Answer::Options(p) if p == &["Three"]), "{answers:?}"),
            other => panic!("{other:?}"),
        }
        view.read_with(vcx, |v, _| assert_eq!(v.artifact_state(), "none", "the artifacts go with the ask"));
    }

    #[gpui::test]
    fn the_strip_offers_other_and_skip_and_the_artifact_stays_while_they_are_highlighted(cx: &mut TestAppContext) {
        let (view, vcx) = setup(cx);
        let held: Vec<_> = (1..=2u8).map(|n| artifact(&format!("{n}.png"), &[PNG, &[n; 40]].concat())).collect();
        let mut q = question("Which one?", &["One", "Two"]);
        q.skippable = true;
        for (o, (_, a)) in q.options.iter_mut().zip(&held) {
            o.artifact = Some(a.clone());
        }
        let (reply, mut rx) = oneshot::channel();
        event(vcx, &view, AgentEvent::Ask { questions: vec![q], reply });
        vcx.run_until_parked();
        draw(vcx);
        assert!(vcx.debug_bounds("dock-row-2").is_some(), "Other is a row of the strip");
        assert!(vcx.debug_bounds("dock-row-3").is_some(), "Skip is a row of the strip");
        press(vcx, &view, KeyCode::Right);
        press(vcx, &view, KeyCode::Right);
        draw(vcx);
        assert_eq!(state(vcx, &view), "Two: image", "the artifact stays while Other is highlighted");
        assert!(vcx.debug_bounds("artifact-surface").is_some());
        press(vcx, &view, KeyCode::Enter);
        for c in "hi".chars() {
            press(vcx, &view, KeyCode::Char(c));
        }
        press(vcx, &view, KeyCode::Enter);
        match rx.try_recv() {
            Ok(Some(answers)) => assert!(matches!(&answers[0], Answer::Custom(t) if t == "hi"), "{answers:?}"),
            other => panic!("{other:?}"),
        }
        let (event_, mut rx) = ask(&["One", "Two"], held.iter().map(|(_, a)| Some(a.clone())).collect());
        let AgentEvent::Ask { mut questions, reply } = event_ else { unreachable!() };
        questions[0].skippable = true;
        event(vcx, &view, AgentEvent::Ask { questions, reply });
        for _ in 0..3 {
            press(vcx, &view, KeyCode::Right);
        }
        press(vcx, &view, KeyCode::Enter);
        match rx.try_recv() {
            Ok(Some(answers)) => assert!(matches!(&answers[0], Answer::Skipped), "{answers:?}"),
            other => panic!("{other:?}"),
        }
    }

    #[gpui::test]
    fn a_note_goes_with_tab_and_arrows_edit_it_instead_of_moving(cx: &mut TestAppContext) {
        let (view, vcx) = setup(cx);
        let (_dir, a) = artifact("a.png", PNG);
        let (event_, mut rx) = ask(&["One", "Two"], vec![Some(a.clone()), Some(a)]);
        event(vcx, &view, event_);
        press(vcx, &view, KeyCode::Tab);
        for c in "ok".chars() {
            press(vcx, &view, KeyCode::Char(c));
        }
        press(vcx, &view, KeyCode::Enter);
        match rx.try_recv() {
            Ok(Some(answers)) => {
                assert!(matches!(&answers[0], Answer::Noted { picks, note } if picks == &["One"] && note == "ok"))
            }
            other => panic!("{other:?}"),
        }
    }

    #[gpui::test]
    fn a_document_is_read_a_part_at_a_time_and_space_goes_through_it(cx: &mut TestAppContext) {
        let (view, vcx) = setup(cx);
        let line = "word ".repeat(15) + "\n";
        let text = line.repeat(ARTIFACT_PAGE_BYTES * 5 / line.len() / 2);
        let (_dir, doc) = artifact("big.md", text.as_bytes());
        let (_dir2, short) = artifact("short.txt", b"just\nthis");
        let (event_, _rx) = ask(&["Long", "Short"], vec![Some(doc.clone()), Some(short)]);
        event(vcx, &view, event_);
        vcx.run_until_parked();
        let size = text.len();
        let first = state(vcx, &view);
        assert!(first.starts_with("Long: document 0.."), "{first}");
        assert!(first.ends_with(&format!("of {size}")), "{first}");
        view.read_with(vcx, |v, _| {
            let held = v.artifacts.doc.as_ref().and_then(|d| d.page.as_ref()).map(|(p, _)| p.text.len());
            assert!(
                held.is_some_and(|n| n <= ARTIFACT_PAGE_BYTES && n > ARTIFACT_PAGE_BYTES / 2),
                "one part is held: {held:?}"
            );
        });
        // Space scrolls a screenful and, at the end of the part, goes on to the next part; Shift+Space at the top of
        // a part goes back.
        let mut second = state(vcx, &view);
        for _ in 0..200 {
            if second != first {
                break;
            }
            press(vcx, &view, KeyCode::Char(' '));
            second = state(vcx, &view);
        }
        assert!(second.starts_with("Long: document ") && !second.starts_with("Long: document 0.."), "{second}");
        assert!(key(vcx, &view, Key::new(KeyCode::Char(' '), mu_front::keys::Mods::SHIFT)));
        vcx.run_until_parked();
        assert_eq!(state(vcx, &view), first, "Shift+Space is back at the first part");
        press(vcx, &view, KeyCode::Right);
        assert_eq!(state(vcx, &view), "Short: document 0..9 of 9", "a short document is one part");
        assert!(view.read_with(vcx, |v, _| v.artifacts.doc.as_ref().is_some_and(|d| d.before.is_empty())));
    }

    #[gpui::test]
    fn a_page_is_a_card_that_opens_once_asked_and_says_so(cx: &mut TestAppContext) {
        let (view, vcx) = setup(cx);
        let (_dir, html) = artifact("page.html", b"<h1>hi</h1>");
        let (event_, _rx) = ask(&["Site", "File"], vec![Some(url("https://example.com/a")), Some(html)]);
        event(vcx, &view, event_);
        vcx.run_until_parked();
        draw(vcx);
        assert_eq!(state(vcx, &view), "Site: link");
        assert!(vcx.debug_bounds("artifact-open").is_some(), "the card has its button");
        view.read_with(vcx, |v, _| assert!(v.artifacts.opened.is_empty()));
        press(vcx, &view, KeyCode::Char('o'));
        view.read_with(vcx, |v, _| assert!(v.artifacts.opened.contains("https://example.com/a"), "o opens it"));
        assert_eq!(vcx.opened_url().as_deref(), Some("https://example.com/a"));
        press(vcx, &view, KeyCode::Right);
        view.read_with(vcx, |v, _| assert!(v.artifacts.opened.len() == 1, "the other card is not opened"));
    }

    #[gpui::test]
    fn a_remote_agents_blob_is_asked_for_once_and_kept_in_the_local_store(cx: &mut TestAppContext) {
        use crate::bridge::{HostProxy, SessionIn};
        let (view, vcx) = setup(cx);
        let (tx, mut calls) = tokio::sync::mpsc::unbounded_channel();
        view.update(vcx, |v, _| {
            v.host = Some(HostProxy::new(tx));
            v.set_host_name("dev-vm".into());
        });
        let (_dir, a) = artifact("far.md", b"# from the other machine");
        // This machine has no such blob: it is the agent's.
        let file = mu_base::image::blob_path_in(&Home::from_env(), &a.blob).expect("stored by the tool");
        let bytes = std::fs::read(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        let (event_, _rx) = ask(&["Far", "Plain"], vec![Some(a.clone()), None]);
        event(vcx, &view, event_);
        vcx.run_until_parked();
        assert_eq!(state(vcx, &view), "Far: fetching");
        match calls.try_recv() {
            Ok(SessionIn::HostCall { name, args, reply }) if name == IMAGE_BYTES => {
                assert_eq!(args["blob"], a.blob.as_str());
                use base64::Engine as _;
                let data_b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                let _ = reply.send(Ok(serde_json::to_value(ImageReply { data_b64 }).unwrap()));
            }
            _ => panic!("expected an image_bytes call"),
        }
        vcx.run_until_parked();
        assert_eq!(state(vcx, &view), "Far: document 0..24 of 24");
        assert!(mu_base::image::blob_path_in(&Home::from_env(), &a.blob).is_some(), "kept in the local blob store");
        assert!(calls.try_recv().is_err(), "asked once");
        press(vcx, &view, KeyCode::Right);
        assert_eq!(state(vcx, &view), "Plain: nothing", "an option with no artifact says so");
    }

    #[gpui::test]
    fn o_on_a_remote_file_opens_a_copy_as_the_cards_button_does(cx: &mut TestAppContext) {
        use crate::bridge::{HostProxy, SessionIn};
        use mu_front::host::files::{READ_BYTES, ReadReply};
        let (view, vcx) = setup(cx);
        let (tx, mut calls) = tokio::sync::mpsc::unbounded_channel();
        view.update(vcx, |v, _| {
            v.host = Some(HostProxy::new(tx));
            v.set_host_name("dev-vm".into());
        });
        let (_dir, html) = artifact("page.html", b"<h1>hi</h1>");
        let target = html.target.clone();
        let (event_, _rx) = ask(&["File", "Site"], vec![Some(html), Some(url("https://example.com/"))]);
        event(vcx, &view, event_);
        draw(vcx);
        handed();
        press(vcx, &view, KeyCode::Char('o'));
        match calls.try_recv() {
            Ok(SessionIn::HostCall { name, args, reply }) if name == READ_BYTES => {
                assert_eq!(args["path"], target.as_str(), "the agent's file is asked for");
                use base64::Engine as _;
                let data_b64 = base64::engine::general_purpose::STANDARD.encode(b"<h1>hi</h1>");
                let _ = reply.send(Ok(serde_json::to_value(ReadReply { size: 11, data_b64 }).unwrap()));
            }
            _ => panic!("expected a read_bytes call"),
        }
        vcx.run_until_parked();
        view.update(vcx, |v, _| {
            assert!(v.artifacts.opened.contains(&target), "the copy is opened");
            assert_eq!(v.opened.len(), 1, "in a directory of its own");
            assert_eq!(handed(), [v.opened[0].join("page.html")], "the copy, not the agent's path, goes to the app");
            for dir in v.opened.drain(..) {
                let _ = std::fs::remove_dir_all(dir);
            }
        });
        press(vcx, &view, KeyCode::Right);
        press(vcx, &view, KeyCode::Char('o'));
        view.read_with(vcx, |v, _| assert_eq!(v.artifacts.opened.len(), 2, "a page opens from anywhere"));
    }

    #[gpui::test]
    fn o_on_a_local_file_opens_it(cx: &mut TestAppContext) {
        let (view, vcx) = setup(cx);
        let (_dir, html) = artifact("page.html", b"<h1>hi</h1>");
        let target = html.target.clone();
        let (event_, _rx) = ask(&["File", "Site"], vec![Some(html), None]);
        event(vcx, &view, event_);
        handed();
        press(vcx, &view, KeyCode::Char('o'));
        view.read_with(vcx, |v, _| assert!(v.artifacts.opened.contains(&target)));
        assert_eq!(handed(), [std::fs::canonicalize(&target).unwrap()]);
    }

    #[gpui::test]
    fn a_file_that_would_run_is_refused_by_name_and_through_a_symlink(cx: &mut TestAppContext) {
        let (view, vcx) = setup(cx);
        let (dir, script) = artifact("run.sh", b"echo hi");
        let link = dir.path().join("notes.txt");
        std::os::unix::fs::symlink(&script.target, &link).unwrap();
        let mut through = script.clone();
        through.target = link.to_string_lossy().into_owned();
        handed();
        for x in [script, through] {
            view.update(vcx, |v, cx| v.open_artifact(x, cx));
            vcx.run_until_parked();
        }
        assert!(handed().is_empty(), "nothing was handed to the system");
        view.read_with(vcx, |v, _| {
            assert!(v.artifacts.opened.is_empty(), "nothing was handed to the system");
            let refused = notices(v).iter().filter(|n| n.contains("Refusing to open a sh file")).count();
            assert_eq!(refused, 2, "both say why: {:?}", notices(v));
        });
    }

    #[gpui::test]
    fn an_address_that_is_not_a_plain_web_page_is_refused(cx: &mut TestAppContext) {
        let (view, vcx) = setup(cx);
        let mut x = url("https://example.com/");
        x.target = "https://example.com/a b".into();
        handed();
        view.update(vcx, |v, cx| v.open_artifact(x, cx));
        vcx.run_until_parked();
        assert_eq!(vcx.opened_url(), None);
        assert!(handed().is_empty());
        view.read_with(vcx, |v, _| {
            assert!(v.artifacts.opened.is_empty());
            assert!(notices(v).iter().any(|n| n.contains("Cannot open https://example.com/a b")), "{:?}", notices(v));
        });
    }

    #[gpui::test]
    fn layout_b_puts_the_artifact_in_a_pane_beside_the_tile_that_the_x_closes_until_the_highlight_moves(
        cx: &mut TestAppContext,
    ) {
        let (view, vcx) = setup(cx);
        view.update(vcx, |v, cx| v.set_ask_layout(AskLayout::Beside, cx));
        let held: Vec<_> = (1..=2u8).map(|n| artifact(&format!("{n}.png"), &[PNG, &[n; 40]].concat())).collect();
        let (event_, _rx) = ask(&["One", "Two"], held.iter().map(|(_, a)| Some(a.clone())).collect());
        event(vcx, &view, event_);
        vcx.run_until_parked();
        draw(vcx);
        view.read_with(vcx, |v, _| assert!(v.artifact_pane_shown()));
        assert!(vcx.debug_bounds("artifact-close").is_some(), "the pane has its X");
        assert!(vcx.debug_bounds("dock-row-1").is_some(), "the options are in the session's dock");
        let (pane, strip) = (vcx.debug_bounds("artifact-surface").unwrap(), vcx.debug_bounds("dock-row-0").unwrap());
        assert!(pane.left() > strip.left(), "the artifact is beside the session, not over it");
        view.update(vcx, |v, cx| v.close_artifact_pane(cx));
        view.read_with(vcx, |v, _| assert!(!v.artifact_pane_shown()));
        press(vcx, &view, KeyCode::Down);
        view.read_with(vcx, |v, _| assert!(v.artifact_pane_shown(), "moving the highlight shows it again"));
        assert_eq!(state(vcx, &view), "Two: image");
    }

    #[gpui::test]
    fn the_layout_follows_the_preference_while_an_ask_is_up_and_a_plain_ask_keeps_its_dialog(cx: &mut TestAppContext) {
        let (view, vcx) = setup(cx);
        let (_dir, a) = artifact("a.png", PNG);
        let (event_, _rx) = ask(&["One", "Two"], vec![Some(a), None]);
        event(vcx, &view, event_);
        view.read_with(vcx, |v, _| {
            let Some(Dock::Ask(a)) = &v.dialogs.shown else { panic!("an ask") };
            assert_eq!(a.strip(), Some(mu_front::ask::StripFlow::Row), "the default is A: options side by side");
        });
        view.update(vcx, |v, cx| v.set_ask_layout(AskLayout::Beside, cx));
        view.read_with(vcx, |v, _| {
            let Some(Dock::Ask(a)) = &v.dialogs.shown else { panic!("an ask") };
            assert_eq!(a.strip(), Some(mu_front::ask::StripFlow::Column));
        });
        press(vcx, &view, KeyCode::Char('1'));
        let (event_, _rx) = ask(&["One", "Two"], vec![None, None]);
        event(vcx, &view, event_);
        draw(vcx);
        view.read_with(vcx, |v, _| assert!(!v.ask_with_artifacts() && !v.artifact_pane_shown()));
        assert!(vcx.debug_bounds("artifact-surface").is_none(), "no artifact, no surface");
        assert!(vcx.debug_bounds("dock-row-2").is_some(), "today's dialog also has its free-text row");
    }

    /// The surface is a region of its own: it costs a build, so the frames the window draws for other reasons (a
    /// caret blinking) replay it, and only a change of what it shows builds it again.
    #[gpui::test]
    fn the_artifact_surface_is_not_built_again_while_only_the_caret_blinks(cx: &mut TestAppContext) {
        let (view, vcx) = setup(cx);
        let (_dir, a) = artifact("a.png", PNG);
        let (_dir2, b) = artifact("b.md", b"# b");
        let (event_, _rx) = ask(&["One", "Two"], vec![Some(a), Some(b)]);
        event(vcx, &view, event_);
        view.update_in(vcx, |v, window, cx| v.composer.update(cx, |c, cx| c.focus(window, cx)));
        vcx.run_until_parked();
        draw(vcx);
        let built = pane::draws("artifact");
        assert!(built > 0, "the first frame builds it");
        for _ in 0..20 {
            vcx.executor().advance_clock(Duration::from_millis(500));
            vcx.run_until_parked();
            draw(vcx);
        }
        assert_eq!(pane::draws("artifact"), built, "ten seconds of blinking built the surface again");
        press(vcx, &view, KeyCode::Right);
        draw(vcx);
        assert!(pane::draws("artifact") > built, "a move of the highlight builds it");
    }

    #[gpui::test]
    fn notice_urls_are_clickable_selectable_and_in_palette_references(cx: &mut TestAppContext) {
        let (view, vcx) = setup(cx);
        let msg = "Baseten API keys: create one at https://app.baseten.co/settings/api_keys";
        view.update_in(vcx, |v, _, cx| {
            v.notice(msg);
            cx.notify();
        });
        draw(vcx);

        assert!(vcx.debug_bounds("plain-link-text").is_some(), "notice URL renders as a clickable link");

        let refs = view.read_with(vcx, |v, _| v.reference_actions());
        assert!(
            refs.iter().any(|it| matches!(
                it,
                crate::palette::Item::Reference { info, .. } if info.url == "https://app.baseten.co/settings/api_keys"
            )),
            "notice URL is exposed to the command palette for keyboard-first opening: {refs:?}"
        );

        let block_id = view.read_with(vcx, |v, _| v.agent.entries().last().expect("notice entry").id);
        let url_start = msg.find("https://").unwrap();
        let notice = |touch| {
            crate::views::transcript::Touch::Rendered(
                crate::views::transcript::TextTarget::Block(block_id),
                touch,
                crate::views::markdown::RenderedText::line(msg),
            )
        };
        let url_end = msg.len();
        view.update_in(vcx, |v, window, cx| {
            v.touch(
                notice(crate::views::markdown::TextTouch::Down {
                    span: 1,
                    offset: url_start,
                    click_count: 1,
                    word: url_start..url_end,
                    len: msg.len(),
                }),
                window,
                cx,
            );
            v.touch(
                notice(crate::views::markdown::TextTouch::Over {
                    span: 1,
                    offset: url_end,
                    word: url_start..url_end,
                    len: msg.len(),
                }),
                window,
                cx,
            );
        });
        let copied = view.update_in(vcx, |v, _, cx| v.copy_selection(cx));
        assert!(copied, "text selection inside a notice can be copied");
        let clip = vcx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()));
        assert_eq!(clip.as_deref(), Some("https://app.baseten.co/settings/api_keys"));
    }
}

// ------------------------------------------------------------------ outputs the window let go of

mod stubbed_outputs {
    use super::*;
    use crate::bridge::SessionIn;
    use crate::views::context::{Item, Press};
    use crate::views::transcript::RowKind;
    use mu_base::tool::{BashMeta, ToolMeta, ToolOutput};
    use mu_front::agent_view::Body;
    use mu_front::host::history::{HISTORY_PAGE, Page, PageArgs};

    pub(super) fn bash_output(text: &str) -> ToolOutput {
        let mut out = ToolOutput::ok(text);
        out.meta = Some(ToolMeta::Bash(BashMeta {
            output_end: text.len(),
            exit_code: Some(0),
            wall_secs: Some(1.0),
            ..Default::default()
        }));
        out
    }

    /// The `ToolEnd` of call `id` as stored history sends it: a stub that names session entry `e-<id>`.
    pub(super) fn stub_end(id: &str, text: &str) -> AgentEvent {
        let mut events = [AgentEvent::ToolEnd { id: id.into(), name: "bash".into(), output: bash_output(text) }];
        mu_base::wire::compact_tools(&mut events, |id, _| format!("e-{id}"));
        let [end] = events;
        end
    }

    pub(super) fn start(id: &str, command: &str) -> AgentEvent {
        AgentEvent::ToolStart { id: id.into(), name: "bash".into(), args: json!({"command": command}), builtin: true }
    }

    /// A tile whose host the test answers, holding the stubbed result of `bash cargo test` (output `alpha\nbeta`),
    /// with the tool rows open.
    pub(super) fn stubbed(
        cx: &mut TestAppContext,
    ) -> (Entity<SessionView>, &mut VisualTestContext, tokio::sync::mpsc::UnboundedReceiver<SessionIn>, BlockId) {
        let (view, vcx) = setup(cx);
        let (tx, calls) = unbounded_channel();
        view.update(vcx, |v, _| {
            v.host = Some(HostProxy::new(tx));
            v.agent.status.session_path = Some("/s/abc.jsonl".into());
        });
        event(vcx, &view, AgentEvent::TurnMark { leaf: None });
        event(vcx, &view, start("b1", "cargo test"));
        event(vcx, &view, stub_end("b1", "alpha\nbeta"));
        event(vcx, &view, AgentEvent::Text("done".into()));
        event(vcx, &view, AgentEvent::BlockEnd);
        // The groups open and the tool rows stay folded: nothing asks for the output of the result.
        view.update(vcx, |v, _| v.toggle_expanded());
        view.update_in(vcx, |v, window, cx| v.settle(window, cx));
        let id = view.read_with(vcx, |v, _| {
            v.agent.entries().iter().find(|e| matches!(e.block, Block::Result { .. })).map(|e| e.id).unwrap()
        });
        (view, vcx, calls, id)
    }

    type Reply = oneshot::Sender<Result<serde_json::Value, String>>;

    /// The reads the tile has asked the host for since, with their reply handles (the footer's cost reads are
    /// answered and left out).
    pub(super) fn reads(calls: &mut tokio::sync::mpsc::UnboundedReceiver<SessionIn>) -> Vec<(PageArgs, Reply)> {
        let mut asked = Vec::new();
        while let Ok(SessionIn::HostCall { name, args, reply }) = calls.try_recv() {
            if name == HISTORY_PAGE {
                asked.push((serde_json::from_value(args).unwrap(), reply));
            } else if name == mu_front::host::sessions::TREE_COST {
                let _ = reply.send(Ok(json!(mu_front::host::sessions::Spend::default())));
            }
        }
        asked
    }

    /// The first read the tile asked the host for.
    pub(super) fn read_asked(calls: &mut tokio::sync::mpsc::UnboundedReceiver<SessionIn>) -> (PageArgs, Reply) {
        let mut asked = reads(calls);
        assert!(!asked.is_empty(), "the tile asked for a read");
        asked.remove(0)
    }

    fn clipboard(vcx: &mut VisualTestContext) -> Option<String> {
        vcx.read_from_clipboard().and_then(|c| c.text())
    }

    /// The row of the result `id` itself, not the group of calls it is in.
    fn result_row(v: &SessionView, id: BlockId) -> RowId {
        let own = |k: &&UnitKey| k.row().is_some_and(|r| r.kind == RowKind::Block && r.anchor == id);
        v.unit_keys.iter().find(own).and_then(UnitKey::row).expect("its row")
    }

    /// The view starts over, as a replay does, and its blocks come again: the tool rows open.
    fn replay_open(view: &Entity<SessionView>, vcx: &mut VisualTestContext) {
        event(vcx, view, AgentEvent::Replay(true));
        view.update(vcx, |v, _| {
            v.agent.set_default_fold(Fold::from(true));
            v.agent.status.session_path = Some("/s/abc.jsonl".into());
        });
    }

    fn point_at(view: &Entity<SessionView>, vcx: &mut VisualTestContext, id: BlockId) {
        view.update_in(vcx, |v, window, cx| {
            v.enter_cursor();
            v.settle(window, cx);
            let row = result_row(v, id);
            v.cursor.as_mut().expect("the cursor").point(row);
        });
    }

    #[gpui::test]
    fn copying_the_row_of_a_stubbed_result_reads_its_output_first(cx: &mut TestAppContext) {
        let (view, vcx, mut calls, id) = stubbed(cx);
        vcx.write_to_clipboard(gpui::ClipboardItem::new_string("before".into()));
        point_at(&view, vcx, id);
        view.update_in(vcx, |v, window, cx| v.cursor_run("copy", window, cx));
        vcx.run_until_parked();
        assert_eq!(clipboard(vcx).as_deref(), Some("before"), "nothing is copied while the output is read");
        let (args, reply) = read_asked(&mut calls);
        assert_eq!((args.upto.as_deref(), args.tool.as_deref()), (Some("e-b1"), Some("b1")));
        reply.send(Ok(serde_json::to_value(bash_output("alpha\nbeta")).unwrap())).unwrap();
        vcx.run_until_parked();
        assert_eq!(clipboard(vcx).as_deref(), Some("$ cargo test\nalpha\nbeta"));
        view.read_with(vcx, |v, _| assert!(v.reading.is_none()));
    }

    #[gpui::test]
    fn opening_the_output_tile_of_a_stubbed_result_reads_the_output_first(cx: &mut TestAppContext) {
        let (view, vcx, mut calls, id) = stubbed(cx);
        let opened = Rc::new(RefCell::new(Vec::new()));
        let seen = opened.clone();
        let _sub = vcx.update(|_, cx| {
            cx.subscribe(&view, move |_, ev: &SessionEvent, _| {
                if let SessionEvent::OpenBlock(id) = ev {
                    seen.borrow_mut().push(*id);
                }
            })
        });
        point_at(&view, vcx, id);
        view.update_in(vcx, |v, window, cx| v.cursor_run("open_in_tile", window, cx));
        vcx.run_until_parked();
        assert!(opened.borrow().is_empty(), "the tile would have shown no output");
        let (_, reply) = read_asked(&mut calls);
        reply.send(Ok(serde_json::to_value(bash_output("alpha\nbeta")).unwrap())).unwrap();
        vcx.run_until_parked();
        assert_eq!(*opened.borrow(), [id]);
    }

    /// An output tile on a stubbed result reads its output, and the window keeps it while the tile is open.
    #[gpui::test]
    fn an_output_tile_reads_the_output_of_its_stubbed_result_and_keeps_it_while_it_is_open(cx: &mut TestAppContext) {
        use crate::shell::{SessionKey, ViewKind};
        use crate::tile_views::TileView;
        use mu_front::agent_view::Body;
        let (view, vcx, mut calls, id) = stubbed(cx);
        let kind = ViewKind::ToolOutput { session: SessionKey(1), block: id };
        let km = Rc::new(Keymap::defaults());
        let tile = vcx.update(|_, cx| cx.new(|cx| TileView::new(kind, Theme::build(0), km, cx)));
        let shown = view.clone();
        tile.update_in(vcx, |t, window, cx| t.sync(Some(shown), true, false, true, window, cx));
        vcx.run_until_parked();
        let (args, reply) = read_asked(&mut calls);
        assert_eq!((args.upto.as_deref(), args.tool.as_deref()), (Some("e-b1"), Some("b1")));
        reply.send(Ok(serde_json::to_value(bash_output("alpha\nbeta")).unwrap())).unwrap();
        vcx.run_until_parked();
        let body = |vcx: &mut VisualTestContext| view.read_with(vcx, |v, _| v.agent.body(id).cloned());
        assert_eq!(body(vcx), Some(Body::Held));

        // A window too small for the output keeps it while the tile shows it, and lets it go once the tile is gone.
        let squeeze = |vcx: &mut VisualTestContext| {
            view.update_in(vcx, |v, window, cx| {
                v.set_window_cap(1);
                v.sync_history();
                v.sync_bodies(window, cx);
                v.sync_history();
            })
        };
        squeeze(vcx);
        assert_eq!(body(vcx), Some(Body::Held), "the tile's output stays");
        drop(tile);
        vcx.run_until_parked();
        squeeze(vcx);
        assert_eq!(body(vcx), Some(Body::Stub), "with the tile closed the window lets it go");
    }

    #[gpui::test]
    fn the_context_menu_offers_and_runs_its_output_actions_on_a_stubbed_result(cx: &mut TestAppContext) {
        let (view, vcx, mut calls, id) = stubbed(cx);
        view.update(vcx, |v, _| {
            v.pointer.menu =
                Some(crate::session::pointer::Menu { at: gpui::point(gpui::px(1.0), gpui::px(1.0)), block: id });
            assert!(v.menu_items().contains(&Item::Open), "{:?}", v.menu_items());
            assert!(v.menu_items().contains(&Item::Copy));
        });
        vcx.write_to_clipboard(gpui::ClipboardItem::new_string("before".into()));
        view.update_in(vcx, |v, window, cx| v.context_press(Press::Item(Item::CopyBlock), window, cx));
        vcx.run_until_parked();
        assert_eq!(clipboard(vcx).as_deref(), Some("before"));
        let (_, reply) = read_asked(&mut calls);
        reply.send(Ok(serde_json::to_value(bash_output("alpha\nbeta")).unwrap())).unwrap();
        vcx.run_until_parked();
        assert_eq!(clipboard(vcx).as_deref(), Some("$ cargo test\nalpha\nbeta"));
    }

    #[gpui::test]
    fn an_action_whose_output_cannot_be_read_does_nothing_and_says_so(cx: &mut TestAppContext) {
        let (view, vcx, mut calls, id) = stubbed(cx);
        vcx.write_to_clipboard(gpui::ClipboardItem::new_string("before".into()));
        point_at(&view, vcx, id);
        view.update_in(vcx, |v, window, cx| v.cursor_run("copy", window, cx));
        vcx.run_until_parked();
        let (_, reply) = read_asked(&mut calls);
        reply.send(Err("the session has no result of b1 at e-b1".into())).unwrap();
        vcx.run_until_parked();
        assert_eq!(clipboard(vcx).as_deref(), Some("before"));
        view.read_with(vcx, |v, _| {
            assert!(v.reading.is_none());
            assert!(notices(v).iter().any(|n| n.starts_with("The output could not be read")), "{:?}", notices(v));
        });
    }

    #[gpui::test]
    fn a_read_for_a_view_that_began_afresh_is_not_for_its_new_blocks(cx: &mut TestAppContext) {
        let (view, vcx, mut calls, _) = stubbed(cx);
        view.update_in(vcx, |v, window, cx| {
            let id = v.agent.entries().iter().find(|e| matches!(e.block, Block::Result { .. })).unwrap().id;
            v.fold_row(result_row(v, id), true, window, cx);
        });
        vcx.run_until_parked();
        let (_, stale) = read_asked(&mut calls);
        // The replay starts the view over: the same ids and tokens are used for the blocks that come again.
        replay_open(&view, vcx);
        event(vcx, &view, AgentEvent::TurnMark { leaf: None });
        event(vcx, &view, start("b1", "cargo test"));
        event(vcx, &view, stub_end("b1", "alpha\nbeta"));
        event(vcx, &view, AgentEvent::Replay(false));
        view.update_in(vcx, |v, window, cx| v.settle(window, cx));
        vcx.run_until_parked();
        let (_, fresh) = read_asked(&mut calls);
        let id = view.read_with(vcx, |v, _| {
            let id = v.agent.entries().iter().find(|e| matches!(e.block, Block::Result { .. })).unwrap().id;
            assert_eq!(v.agent.body(id), Some(&Body::Loading), "the rows are open and asked for again");
            id
        });
        stale.send(Err("the connection was lost".into())).unwrap();
        vcx.run_until_parked();
        view.read_with(vcx, |v, _| {
            assert_eq!(v.agent.body(id), Some(&Body::Loading), "the stale answer is not about this row");
            assert_eq!(v.body_fetches, 1);
        });
        fresh.send(Ok(serde_json::to_value(bash_output("alpha\nbeta")).unwrap())).unwrap();
        vcx.run_until_parked();
        view.read_with(vcx, |v, _| {
            assert_eq!(v.agent.body(id), Some(&Body::Held));
            assert_eq!(v.body_fetches, 0);
        });
    }

    #[gpui::test]
    fn opening_a_row_on_an_earlier_page_reads_its_output(cx: &mut TestAppContext) {
        let (view, vcx) = setup(cx);
        let (tx, mut calls) = unbounded_channel();
        view.update(vcx, |v, _| {
            v.host = Some(HostProxy::new(tx));
            v.agent.status.session_path = Some("/s/abc.jsonl".into());
        });
        event(vcx, &view, AgentEvent::Earlier { upto: "e-page".into() });
        event(vcx, &view, AgentEvent::TurnMark { leaf: Some("leaf1".into()) });
        event(vcx, &view, AgentEvent::UserPrompt { text: "now".into(), images: Vec::new(), command: None });
        event(vcx, &view, AgentEvent::Text("reply".into()));
        event(vcx, &view, AgentEvent::BlockEnd);
        view.update_in(vcx, |v, window, cx| {
            v.toggle_expanded();
            v.toggle_expanded();
            v.settle(window, cx);
        });
        vcx.run_until_parked();
        let (args, reply) = read_asked(&mut calls);
        assert_eq!((args.upto.as_deref(), args.tool), (Some("e-page"), None));
        let page = Page {
            events: vec![
                AgentEvent::TurnMark { leaf: None },
                AgentEvent::UserPrompt { text: "before".into(), images: Vec::new(), command: None },
                start("p1", "ls"),
                stub_end("p1", "one\ntwo"),
                AgentEvent::Text("older".into()),
                AgentEvent::BlockEnd,
            ],
            earlier: None,
        };
        reply.send(Ok(serde_json::to_value(page).unwrap())).unwrap();
        vcx.run_until_parked();
        let (args, _) = read_asked(&mut calls);
        assert_eq!((args.upto.as_deref(), args.tool.as_deref()), (Some("e-p1"), Some("p1")));
        view.read_with(vcx, |v, _| {
            let id = v.agent.entries().iter().find(|e| matches!(e.block, Block::Result { .. })).unwrap().id;
            assert_eq!(v.agent.body(id), Some(&Body::Loading));
        });
    }

    #[gpui::test]
    fn at_most_body_fetches_reads_are_out_at_once_even_when_their_rows_are_gone(cx: &mut TestAppContext) {
        use mu_front::limits::BODY_FETCHES;
        let (view, vcx) = setup(cx);
        let (tx, mut calls) = unbounded_channel();
        view.update(vcx, |v, _| {
            v.host = Some(HostProxy::new(tx));
            v.agent.status.session_path = Some("/s/abc.jsonl".into());
        });
        event(vcx, &view, AgentEvent::TurnMark { leaf: None });
        for n in 0..BODY_FETCHES + 2 {
            event(vcx, &view, start(&format!("b{n}"), "ls"));
            event(vcx, &view, stub_end(&format!("b{n}"), "x"));
        }
        event(vcx, &view, AgentEvent::Text("done".into()));
        event(vcx, &view, AgentEvent::BlockEnd);
        view.update_in(vcx, |v, window, cx| {
            v.toggle_expanded();
            v.toggle_expanded();
            v.settle(window, cx);
        });
        vcx.run_until_parked();
        let replies: Vec<_> = reads(&mut calls).into_iter().map(|(_, reply)| reply).collect();
        assert_eq!(replies.len(), BODY_FETCHES, "the rest wait for a read to end");
        // The rows go (a replay), and the reads are still out: no more are started for what comes next.
        replay_open(&view, vcx);
        event(vcx, &view, AgentEvent::TurnMark { leaf: None });
        for n in 0..2 {
            event(vcx, &view, start(&format!("n{n}"), "ls"));
            event(vcx, &view, stub_end(&format!("n{n}"), "x"));
        }
        event(vcx, &view, AgentEvent::Text("done".into()));
        event(vcx, &view, AgentEvent::BlockEnd);
        event(vcx, &view, AgentEvent::Replay(false));
        view.update_in(vcx, |v, window, cx| v.settle(window, cx));
        vcx.run_until_parked();
        view.read_with(vcx, |v, _| {
            let open = v.unit_keys.iter().filter(|k| k.open_tool().is_some()).count();
            assert_eq!(open, 2, "the rows that came after the replay are open");
        });
        assert!(reads(&mut calls).is_empty(), "the reads that are out still count");
        for reply in replies {
            reply.send(Err("gone".into())).unwrap();
        }
        vcx.run_until_parked();
        assert!(!reads(&mut calls).is_empty(), "a slot is free once a read ends");
    }

    /// The `ToolEnd` of a `fetch` call as stored history sends it: a stub that names session entry `e-<id>`.
    fn fetch_stub_end(id: &str, text: &str) -> AgentEvent {
        let mut events = [AgentEvent::ToolEnd { id: id.into(), name: "fetch".into(), output: ToolOutput::ok(text) }];
        mu_base::wire::compact_tools(&mut events, |id, _| format!("e-{id}"));
        let [end] = events;
        end
    }

    fn fetch_start(id: &str) -> AgentEvent {
        AgentEvent::ToolStart { id: id.into(), name: "fetch".into(), args: json!({"url": id}), builtin: true }
    }

    /// A tile holding the stubbed results `b1` and `b2` (what `end` makes of them), the tool rows folded.
    fn two_stubbed<'a>(
        cx: &'a mut TestAppContext,
        call: fn(&str) -> AgentEvent,
        end: fn(&str, &str) -> AgentEvent,
        texts: [&str; 2],
    ) -> (Entity<SessionView>, &'a mut VisualTestContext, tokio::sync::mpsc::UnboundedReceiver<SessionIn>, [BlockId; 2])
    {
        let (view, vcx) = setup(cx);
        let (tx, calls) = unbounded_channel();
        view.update(vcx, |v, _| {
            v.host = Some(HostProxy::new(tx));
            v.agent.status.session_path = Some("/s/abc.jsonl".into());
        });
        event(vcx, &view, AgentEvent::TurnMark { leaf: None });
        for (id, text) in ["b1", "b2"].into_iter().zip(texts) {
            event(vcx, &view, call(id));
            event(vcx, &view, end(id, text));
        }
        event(vcx, &view, AgentEvent::Text("done".into()));
        event(vcx, &view, AgentEvent::BlockEnd);
        view.update(vcx, |v, _| v.toggle_expanded());
        view.update_in(vcx, |v, window, cx| v.settle(window, cx));
        let ids: Vec<BlockId> = view.read_with(vcx, |v, _| {
            v.agent.entries().iter().filter(|e| matches!(e.block, Block::Result { .. })).map(|e| e.id).collect()
        });
        (view, vcx, calls, [ids[0], ids[1]])
    }

    fn bash_call(id: &str) -> AgentEvent {
        start(id, "cargo test")
    }

    #[gpui::test]
    fn copying_two_results_when_the_window_fits_one_ends_with_both_outputs(cx: &mut TestAppContext) {
        let (a_text, b_text) = (format!("alpha {}", "a".repeat(4000)), format!("beta {}", "b".repeat(4000)));
        let (view, vcx, mut calls, [a, b]) = two_stubbed(cx, bash_call, stub_end, [&a_text, &b_text]);
        view.update_in(vcx, |v, window, cx| {
            // `a` is held already (a row of it was opened once); the window has room for one of the two.
            assert!(v.agent.install_body(a, "e-b1", &bash_output(&a_text)));
            v.set_window_cap(6_000);
            v.sync_history();
            assert_eq!(v.agent.body(a), Some(&Body::Held));
            v.enter_cursor();
            v.settle(window, cx);
            let (row_a, row_b) = (result_row(v, a), result_row(v, b));
            let cursor = v.cursor.as_mut().expect("the cursor");
            cursor.point(row_a);
            cursor.marks.extend([row_a, row_b]);
        });
        vcx.write_to_clipboard(gpui::ClipboardItem::new_string("before".into()));
        view.update_in(vcx, |v, window, cx| v.cursor_run("copy", window, cx));
        vcx.run_until_parked();
        let asked = reads(&mut calls);
        assert_eq!(asked.iter().map(|(a, _)| a.tool.as_deref()).collect::<Vec<_>>(), [Some("b2")]);
        for (_, reply) in asked {
            reply.send(Ok(serde_json::to_value(bash_output(&b_text)).unwrap())).unwrap();
        }
        vcx.run_until_parked();
        let copied = clipboard(vcx).unwrap_or_default();
        assert!(copied.contains(&a_text) && copied.contains(&b_text), "both outputs: {} bytes", copied.len());
        view.read_with(vcx, |v, _| assert!(v.reading.is_none()));
    }

    #[gpui::test]
    fn the_context_menu_copies_a_selection_of_stubbed_results_only_once_all_their_outputs_are_read(
        cx: &mut TestAppContext,
    ) {
        use crate::views::transcript::Touch;
        let (view, vcx, mut calls, [a, b]) =
            two_stubbed(cx, fetch_start, fetch_stub_end, ["first page", "second page"]);
        view.update_in(vcx, |v, window, cx| {
            v.touch(Touch::Down(vec![a]), window, cx);
            v.touch(Touch::Over(vec![b]), window, cx);
            v.pointer.menu =
                Some(crate::session::pointer::Menu { at: gpui::point(gpui::px(1.0), gpui::px(1.0)), block: a });
            let items = v.menu_items();
            assert!(items.contains(&Item::Copy) && items.contains(&Item::QuoteSelection), "{items:?}");
        });
        vcx.write_to_clipboard(gpui::ClipboardItem::new_string("before".into()));
        view.update_in(vcx, |v, window, cx| v.context_press(Press::Item(Item::Copy), window, cx));
        vcx.run_until_parked();
        assert_eq!(clipboard(vcx).as_deref(), Some("before"));
        let asked = reads(&mut calls);
        let mut tools: Vec<_> = asked.iter().map(|(a, _)| a.tool.clone().unwrap()).collect();
        tools.sort();
        assert_eq!(tools, ["b1", "b2"], "the whole selection is read, not only the block the menu is on");
        for (args, reply) in asked {
            let text = if args.tool.as_deref() == Some("b1") { "first page" } else { "second page" };
            reply.send(Ok(serde_json::to_value(ToolOutput::ok(text)).unwrap())).unwrap();
        }
        vcx.run_until_parked();
        let copied = clipboard(vcx).unwrap_or_default();
        assert!(copied.contains("first page") && copied.contains("second page"), "{copied}");
    }

    #[gpui::test]
    fn the_context_menu_offers_copy_and_quote_for_a_stub_that_has_no_text_until_it_is_read(cx: &mut TestAppContext) {
        let (view, vcx, mut calls, [a, _]) =
            two_stubbed(cx, fetch_start, fetch_stub_end, ["first page", "second page"]);
        view.update(vcx, |v, _| {
            v.pointer.menu =
                Some(crate::session::pointer::Menu { at: gpui::point(gpui::px(1.0), gpui::px(1.0)), block: a });
            let items = v.menu_items();
            for item in [Item::Copy, Item::CopyBlock, Item::Quote] {
                assert!(items.contains(&item), "{item:?} in {items:?}");
            }
        });
        vcx.write_to_clipboard(gpui::ClipboardItem::new_string("before".into()));
        view.update_in(vcx, |v, window, cx| v.context_press(Press::Item(Item::CopyBlock), window, cx));
        vcx.run_until_parked();
        assert_eq!(clipboard(vcx).as_deref(), Some("before"));
        let (args, reply) = read_asked(&mut calls);
        assert_eq!((args.upto.as_deref(), args.tool.as_deref()), (Some("e-b1"), Some("b1")));
        reply.send(Ok(serde_json::to_value(ToolOutput::ok("first page")).unwrap())).unwrap();
        vcx.run_until_parked();
        assert_eq!(clipboard(vcx).as_deref(), Some("first page"));
    }

    #[gpui::test]
    fn a_click_cancels_the_action_that_waits_for_an_output(cx: &mut TestAppContext) {
        use crate::views::transcript::Touch;
        let (view, vcx, mut calls, id) = stubbed(cx);
        vcx.write_to_clipboard(gpui::ClipboardItem::new_string("before".into()));
        point_at(&view, vcx, id);
        view.update_in(vcx, |v, window, cx| v.cursor_run("copy", window, cx));
        vcx.run_until_parked();
        let (_, reply) = read_asked(&mut calls);
        view.read_with(vcx, |v, _| assert!(v.reading.is_some()));
        view.update_in(vcx, |v, window, cx| {
            let row = result_row(v, id);
            v.touch(Touch::Row(row), window, cx);
        });
        view.read_with(vcx, |v, _| assert!(v.reading.is_none(), "the click is the newer intent"));
        reply.send(Ok(serde_json::to_value(bash_output("alpha\nbeta")).unwrap())).unwrap();
        vcx.run_until_parked();
        assert_eq!(clipboard(vcx).as_deref(), Some("before"), "the copy that was waiting did not happen");
        view.read_with(vcx, |v, _| assert_eq!(v.agent.body(id), Some(&Body::Held), "the output is read all the same"));
    }

    #[gpui::test]
    fn an_output_tile_does_not_rebind_to_a_new_result_after_a_full_replay(cx: &mut TestAppContext) {
        use crate::shell::{SessionKey, ViewKind};
        use crate::tile_views::TileView;
        let (view, vcx, mut calls, id) = stubbed(cx);
        let kind = ViewKind::ToolOutput { session: SessionKey(1), block: id };
        let tile =
            vcx.update(|_, cx| cx.new(|cx| TileView::new(kind, Theme::build(0), Rc::new(Keymap::defaults()), cx)));
        let sync = |vcx: &mut VisualTestContext| {
            let shown = view.clone();
            tile.update_in(vcx, |t, window, cx| t.sync(Some(shown), true, false, true, window, cx));
            vcx.run_until_parked();
        };
        sync(vcx);
        let (_, reply) = read_asked(&mut calls);
        reply.send(Ok(serde_json::to_value(bash_output("alpha\nbeta")).unwrap())).unwrap();
        vcx.run_until_parked();
        // The view starts over: the same numeric id now names another result, so the old tile stays stale.
        event(vcx, &view, AgentEvent::Replay(true));
        view.update(vcx, |v, _| v.agent.status.session_path = Some("/s/abc.jsonl".into()));
        event(vcx, &view, AgentEvent::TurnMark { leaf: None });
        event(vcx, &view, start("n1", "ls"));
        event(vcx, &view, stub_end("n1", "one\ntwo"));
        event(vcx, &view, AgentEvent::Replay(false));
        view.update_in(vcx, |v, window, cx| v.settle(window, cx));
        vcx.run_until_parked();
        sync(vcx);
        assert!(
            reads(&mut calls).is_empty(),
            "a full replay invalidates the old tile rather than showing another tool"
        );
        view.read_with(vcx, |v, _| assert!(v.shown_outputs.is_empty()));
    }
}
