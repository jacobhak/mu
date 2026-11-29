//! Scenes of the session tile (`mu-gui --shots`): the whole tile as the app shows it: at rest with the composer and
//! its session bar, mid-turn with a streamed reply, an approval waiting in the dock, and the connection lost. Each
//! is a real `SessionView` fed the events the agent would send; its timers are off, so the scene settles.
use super::{Scene, fixtures};
use crate::session::SessionView;
use crate::theme::Theme;
use gpui::prelude::*;
use gpui::{AnyElement, App, Window, div};
use mu_base::events::{AgentEvent, GitInfo, StatusSnapshot};
use mu_base::permissions::{ApprovalDecision, ApprovalRequest, PermissionMode};
use mu_front::keymap::Keymap;
use std::rc::Rc;
use tokio::sync::oneshot;

pub fn scenes() -> Vec<Scene> {
    vec![
        Scene { area: "Session", name: "at rest", width: 960.0, height: 600.0, light: true, build: at_rest },
        Scene { area: "Session", name: "mid-turn", width: 960.0, height: 600.0, light: false, build: mid_turn },
        Scene { area: "Session", name: "approval waiting", width: 960.0, height: 600.0, light: false, build: approval },
        Scene {
            area: "Session",
            name: "connection lost",
            width: 960.0,
            height: 600.0,
            light: false,
            build: connection_lost,
        },
    ]
}

/// The status line's facts: a model, the git counts, some context used, a cost.
pub(super) fn status() -> StatusSnapshot {
    StatusSnapshot {
        model_id: "anthropic/haiku-5.5".into(),
        model_name: "Haiku 5.5".into(),
        thinking: "high".into(),
        permissions: PermissionMode::Ask,
        context_window: 1_000_000,
        context_tokens: Some(410_000),
        cost: 3.10,
        git: Some(GitInfo {
            branch: Some("gui-design".into()),
            dirty: 2,
            staged: 0,
            untracked: 0,
            ahead: 0,
            behind: 0,
        }),
        ..Default::default()
    }
}

/// A tile shown the `events`, drawn in the palette `t`, with the window's focus and no timers.
fn tile(t: &Theme, window: &mut Window, cx: &mut App, events: Vec<AgentEvent>) -> AnyElement {
    let agent = fixtures::view(Vec::new());
    let view = cx.new(|cx| SessionView::new(agent, Rc::new(Keymap::defaults()), t.clone(), window, cx));
    view.update(cx, |v, cx| {
        v.still = true;
        for e in events {
            v.on_out(crate::bridge::SessionOut::Event(e), window, cx);
        }
    });
    div().size_full().child(view).into_any_element()
}

fn turn() -> Vec<AgentEvent> {
    vec![
        AgentEvent::Status(status()),
        AgentEvent::UserPrompt {
            text: "make attach reconnect without asking when the client id is the same, and add a test".into(),
            images: Vec::new(),
            command: None,
        },
        AgentEvent::Text(
            "The agent already ignores `reconnect` (it matches the hello with `..`). I'll make a hello with the same \
             client id take over without `Busy`, and test it with two connections."
                .into(),
        ),
        AgentEvent::BlockEnd,
    ]
}

fn at_rest(t: &Theme, window: &mut Window, cx: &mut App) -> AnyElement {
    tile(t, window, cx, turn())
}

fn mid_turn(t: &Theme, window: &mut Window, cx: &mut App) -> AnyElement {
    let mut events = turn();
    events.push(AgentEvent::Text("Two connections race on `take()`; checking the order of the hello".into()));
    tile(t, window, cx, events)
}

fn approval(t: &Theme, window: &mut Window, cx: &mut App) -> AnyElement {
    let request = ApprovalRequest {
        tool: "bash".into(),
        call_id: "c1".into(),
        title: "bash: git push origin HEAD:refs/heads/fix/attach-reconnect".into(),
        reason: "not covered by your rules (mode: ask)".into(),
        body: "git push origin HEAD:refs/heads/fix/attach-reconnect".into(),
        from: Some("CheckMacOS".into()),
        grant: None,
        models: Vec::new(),
    };
    let (reply, answer) = oneshot::channel::<ApprovalDecision>();
    // The scene keeps the request open: a dropped answer would close the dock.
    std::mem::forget(answer);
    let mut events = turn();
    events.push(AgentEvent::Approve { request, reply });
    tile(t, window, cx, events)
}

fn connection_lost(t: &Theme, window: &mut Window, cx: &mut App) -> AnyElement {
    let mut events = turn();
    events.push(AgentEvent::Notice("connection lost; reconnecting in 2s (Ctrl-C quits)".into()));
    tile(t, window, cx, events)
}
