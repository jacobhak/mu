//! Scenes of the session tile (`mu-gui --shots`): the whole tile as the app shows it: at rest with the composer and
//! its session bar, mid-turn with a streamed reply, an approval waiting in the dock, and the connection lost. Each
//! is a real `SessionView` fed the events the agent would send; its timers are off, so the scene settles.
use super::{Scene, fixtures};
use crate::places::{DraftHost, Places};
use crate::session::{DraftSettings, SessionView};
use crate::theme::{Theme, metrics, ty};
use crate::views::session::{self as tile, Open};
use crate::views::{Icon, ViewCtx, button, dock_frame, icon, separator, text_field, ui};
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, App, Window, div};
use mu_base::events::{AgentEvent, GitInfo, StatusSnapshot};
use mu_base::permissions::{ApprovalDecision, ApprovalRequest, PermissionMode};
use mu_base::request::{RequestUpdate, STALL_AFTER};
use mu_base::wire::WireMismatch;
use mu_front::agent_view::AgentView;
use mu_front::keymap::Keymap;
use std::rc::Rc;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

pub fn scenes() -> Vec<Scene> {
    vec![
        Scene { area: "Session", name: "at rest", width: 960.0, height: 600.0, light: true, build: at_rest },
        Scene {
            area: "Session",
            name: "wire mismatch, remote behind",
            width: 960.0,
            height: 600.0,
            light: true,
            build: remote_behind,
        },
        Scene {
            area: "Session",
            name: "wire mismatch, this mu behind",
            width: 960.0,
            height: 600.0,
            light: false,
            build: client_behind,
        },
        Scene { area: "Session", name: "mid-turn", width: 960.0, height: 600.0, light: false, build: mid_turn },
        Scene {
            area: "Session",
            name: "prompt taken back",
            width: 960.0,
            height: 600.0,
            light: false,
            build: prompt_taken_back,
        },
        Scene { area: "Session", name: "request waiting", width: 960.0, height: 600.0, light: false, build: stalled },
        Scene {
            area: "Session",
            name: "request waiting, narrow",
            width: 360.0,
            height: 520.0,
            light: true,
            build: stalled,
        },
        Scene { area: "Session", name: "approval waiting", width: 960.0, height: 600.0, light: false, build: approval },
        Scene {
            area: "Session",
            name: "connection lost",
            width: 960.0,
            height: 600.0,
            light: false,
            build: connection_lost,
        },
        Scene {
            area: "Session",
            name: "Drafts: remote host",
            width: 960.0,
            height: 420.0,
            light: false,
            build: draft_host,
        },
        Scene {
            area: "Session",
            name: "Drafts: other folder",
            width: 960.0,
            height: 420.0,
            light: false,
            build: draft_other_folder,
        },
        Scene {
            area: "Session",
            name: "Remote: a row just opened",
            width: 3.0 * TILE_W + 4.0 * metrics::PAD,
            height: 300.0 + 2.0 * metrics::PAD,
            light: false,
            build: remote_opening,
        },
    ]
}

const TILE_W: f32 = 400.0;

/// What a click on a remote agent's row shows while the tile attaches: today's (an unfocused, faded tile whose only
/// sign is its composer's placeholder, and the local machine's name in the header), then A, a focused tile with the
/// connection's own dock, and B, a focused tile with a spinner in the header and nothing else.
fn remote_opening(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let tile_of = |label: &'static str, focused: bool, host: &'static str, spinner: bool, dock: bool| {
        let c = ViewCtx { t, focused, dimmed: !focused, hints: super::hints() };
        let header = tile::header(&c, "New session", host, &tile::Menu::default(), None)
            .when(spinner, |h| h.child(icon(Icon::Loader, ty::BODY, t.accent)));
        let dock = dock.then(|| {
            dock_frame(t, false)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(pt(metrics::GRID))
                        .child(icon(Icon::Loader, ty::BODY, t.accent))
                        .child(ui(t).child("Attaching to dev-vm")),
                )
                .child(div().flex().justify_end().child(button(t, "Cancel", false)))
        });
        let placeholder = format!("Message mu — attaching to {host}…");
        div()
            .flex()
            .flex_col()
            .w(pt(TILE_W))
            .child(ui(t).px(pt(metrics::PAD)).pb(pt(metrics::GRID)).child(label))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .bg(t.window)
                    .border_1()
                    .border_color(if focused { t.focus_ring } else { t.border })
                    .rounded(pt(metrics::RADIUS))
                    .child(crate::views::dim(&c, header))
                    .child(separator(t))
                    .child(div().flex_1())
                    .children(dock)
                    .child(crate::views::dim(
                        &c,
                        div().p(pt(metrics::PAD)).child(text_field(t, "", &placeholder, false)),
                    )),
            )
    };
    div()
        .size_full()
        .flex()
        .gap(pt(metrics::PAD))
        .p(pt(metrics::PAD))
        .child(tile_of("Today", false, "Mac.home", false, false))
        .child(tile_of("A: focused, with the connection dock", true, "dev-vm", false, true))
        .child(tile_of("B: focused, a spinner in the header", true, "dev-vm", true, false))
        .into_any_element()
}

/// What the draft's pop-ups list: this machine's recent folders, and `dev-vm`'s and `gpu-box`'s agents'.
fn places() -> Places {
    let p = |s: &str| std::path::PathBuf::from(s);
    Places::stamped(
        vec!["gpu-box".into(), "dev-vm".into()],
        vec![(40, p("/Users/jacob/code/private/mu-gui")), (30, p("/Users/jacob/code/private/mu"))],
        vec![
            ("dev-vm".into(), 90, p("/home/jacob/code/private/mu-gui")),
            ("dev-vm".into(), 80, p("/home/jacob/code/private/mu")),
            ("dev-vm".into(), 70, p("/home/jacob/code/private/brewery")),
            ("gpu-box".into(), 1, p("/srv/train")),
        ],
    )
}

/// A tile with no agent, its host and folder as `host`, `dir`, with `open` hanging under its button.
fn draft(
    t: &Theme,
    window: &mut Window,
    cx: &mut App,
    host: DraftHost,
    dir: &str,
    open: Open,
    typing: Option<&str>,
) -> AnyElement {
    let typing = typing.map(str::to_string);
    let (t, dir) = (t.clone(), dir.to_string());
    // Made once: a scene is drawn again until it settles, and a new view each time would never settle.
    let view = window.use_keyed_state("scene-draft", cx, move |window, cx| {
        let home = mu_common::paths::Home::from_env();
        let mut v = SessionView::new(fixtures::view(Vec::new()), Rc::new(Keymap::defaults()), t, home, window, cx);
        v.still = true;
        v.make_draft(DraftSettings::default(), None, window, cx);
        v.scene_place(host, dir.into(), places(), Some(open), typing, cx);
        v
    });
    div().size_full().child(view).into_any_element()
}

/// The host pop-up: this machine, then the remotes by name.
fn draft_host(t: &Theme, window: &mut Window, cx: &mut App) -> AnyElement {
    draft(t, window, cx, DraftHost::Local, "/Users/jacob/code/private/mu-gui", Open::Host, None)
}

/// A draft on `dev-vm`, and the path being typed under its folder button.
fn draft_other_folder(t: &Theme, window: &mut Window, cx: &mut App) -> AnyElement {
    let (host, dir) = (DraftHost::Remote("dev-vm".into()), "/home/jacob/code/private/mu-gui");
    draft(t, window, cx, host, dir, Open::Folder, Some("~/code/private/mu-g"))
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
    tile_with(t, window, cx, fixtures::view(Vec::new()), events)
}

fn tile_with(t: &Theme, window: &mut Window, cx: &mut App, agent: AgentView, events: Vec<AgentEvent>) -> AnyElement {
    let t = t.clone();
    // Made once: a scene is drawn again until it settles, and a new view each time would never settle.
    let view = window.use_keyed_state("scene-tile", cx, move |window, cx| {
        let home = mu_common::paths::Home::from_env();
        let mut v = SessionView::new(agent, Rc::new(Keymap::defaults()), t, home, window, cx);
        v.still = true;
        for e in events {
            v.on_out(crate::bridge::SessionOut::Event(e), window, cx);
        }
        v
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

/// A tile of `devbox` whose first connection ended on a wire mismatch: the banner under the header, the transcript
/// dimmed beneath it. `updatable`: the remote offers an update from here.
fn mismatched(
    t: &Theme,
    window: &mut Window,
    cx: &mut App,
    id: &'static str,
    mismatch: WireMismatch,
    updatable: bool,
) -> AnyElement {
    let t = t.clone();
    let view = window.use_keyed_state(id, cx, move |window, cx| {
        let home = mu_common::paths::Home::from_env();
        let mut v = SessionView::new(fixtures::view(Vec::new()), Rc::new(Keymap::defaults()), t, home, window, cx);
        v.still = true;
        v.set_host_name("devbox".into());
        v.set_updatable(updatable, cx);
        for e in turn() {
            v.on_out(crate::bridge::SessionOut::Event(e), window, cx);
        }
        v.on_out(crate::bridge::SessionOut::Ended(crate::bridge::Ended::Wire(mismatch)), window, cx);
        v
    });
    div().size_full().child(view).into_any_element()
}

fn remote_behind(t: &Theme, window: &mut Window, cx: &mut App) -> AnyElement {
    mismatched(t, window, cx, "scene-wire-remote", WireMismatch { agent: (25, 25), client: (26, 27) }, true)
}

fn client_behind(t: &Theme, window: &mut Window, cx: &mut App) -> AnyElement {
    mismatched(t, window, cx, "scene-wire-client", WireMismatch { agent: (28, 29), client: (26, 27) }, true)
}

fn at_rest(t: &Theme, window: &mut Window, cx: &mut App) -> AnyElement {
    tile(t, window, cx, turn())
}

fn mid_turn(t: &Theme, window: &mut Window, cx: &mut App) -> AnyElement {
    let mut events = turn();
    events.push(AgentEvent::Text("Two connections race on `take()`; checking the order of the hello".into()));
    tile(t, window, cx, events)
}

fn prompt_taken_back(t: &Theme, window: &mut Window, cx: &mut App) -> AnyElement {
    let mut events = turn();
    let draft = "Check whether the attached client receives responses in order after reconnecting";
    events.extend([
        AgentEvent::TurnStart,
        AgentEvent::user_prompt(draft),
        AgentEvent::Withdrawn,
        AgentEvent::TurnEnd { aborted: true },
        AgentEvent::QueuePopped(draft.into()),
    ]);
    tile(t, window, cx, events)
}

fn stalled(t: &Theme, window: &mut Window, cx: &mut App) -> AnyElement {
    let model = status();
    let sent = Instant::now() - STALL_AFTER - Duration::from_secs(8);
    let mut agent = fixtures::view([AgentEvent::UserPrompt {
        text: "Find the reconnect handler and explain which session state it preserves after a lost connection.".into(),
        images: Vec::new(),
        command: None,
    }]);
    agent.on_event_at(AgentEvent::TurnStart, sent - Duration::from_secs(1));
    agent.on_event_at(AgentEvent::Request(RequestUpdate::Sent { model: model.model_id.clone() }), sent);
    agent.on_event_at(AgentEvent::Request(RequestUpdate::Headers { status: 200 }), sent + Duration::from_secs(2));
    tile_with(t, window, cx, agent, vec![AgentEvent::Status(model)])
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
        secret: None,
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
    let how = "/reconnect retries now, Ctrl-C quits";
    events.push(AgentEvent::Notice(mu_front::attach::reconnect_notice(Duration::from_secs(2), how)));
    tile(t, window, cx, events)
}
