//! Scenes of the window shell (`mu-gui --shots`, area "Shell"): the workspace. Each is the real `Shell` over real
//! session tiles fed the events the agent would send; the other views
//! are the tile chrome's placeholders until they are integrated.

use super::{Scene, fixtures};
use crate::bridge::SessionOut;
use crate::decorations::Csd;
use crate::session::SessionView;
use crate::shell::{SessionKey, Shell, ViewKind};
use crate::theme::Theme;
use crate::tiling::{Axis, Bar, BarMode, Focus, Side, Tab};
use gpui::prelude::*;
use gpui::{AnyElement, App, Entity, Window, div};
use mu_base::events::AgentEvent;
use mu_base::permissions::{ApprovalDecision, ApprovalRequest};
use mu_front::keymap::Keymap;
use std::collections::BTreeMap;
use std::rc::Rc;
use tokio::sync::oneshot;

pub fn scenes() -> Vec<Scene> {
    vec![
        Scene {
            area: "Shell",
            name: "default layout",
            width: 1100.0,
            height: 640.0,
            light: true,
            build: default_layout,
        },
        Scene { area: "Shell", name: "tiles only", width: 960.0, height: 600.0, light: false, build: tiles_only },
        #[cfg(target_os = "linux")]
        Scene { area: "Shell", name: "Linux menu", width: 960.0, height: 600.0, light: false, build: menu_bar },
        #[cfg(target_os = "linux")]
        Scene { area: "Shell", name: "Linux menu narrow", width: 520.0, height: 420.0, light: false, build: menu_bar },
        Scene { area: "Shell", name: "stacked bar", width: 1100.0, height: 700.0, light: false, build: stacked_bar },
        Scene { area: "Shell", name: "tabbed bar", width: 1100.0, height: 640.0, light: false, build: tabbed_bar },
        Scene { area: "Shell", name: "tabs and a request", width: 1100.0, height: 640.0, light: false, build: tabs },
        Scene { area: "Shell", name: "zoomed tile", width: 960.0, height: 600.0, light: false, build: zoomed },
        Scene { area: "Shell", name: "narrow window", width: 520.0, height: 420.0, light: false, build: narrow },
        Scene {
            area: "Shell",
            name: "Linux window controls",
            width: 960.0,
            height: 600.0,
            light: false,
            build: linux_controls,
        },
        Scene {
            area: "Shell",
            name: "Linux controls on the left",
            width: 960.0,
            height: 600.0,
            light: false,
            build: linux_left,
        },
    ]
}

/// The session views of one scene, by key, drawn in the palette `t`.
struct Sessions<'a> {
    t: &'a Theme,
    /// What each session is shown, by key: the views are made with the shell, once.
    shown: Vec<Vec<AgentEvent>>,
    /// Client-side decorations to draw, as a Linux desktop without server-side ones leaves to the app.
    csd: Option<Csd>,
    menu: bool,
}

impl<'a> Sessions<'a> {
    fn new(t: &'a Theme) -> Self {
        Self { t, shown: Vec::new(), csd: None, menu: false }
    }

    /// A session that has been shown `events`, with no timers so the scene settles.
    fn add(&mut self, events: Vec<AgentEvent>, _window: &mut Window, _cx: &mut App) -> SessionKey {
        self.shown.push(events);
        SessionKey(self.shown.len() as u64 - 1)
    }

    /// The shell over `tabs`, which the scene opens on. Made once: a scene is drawn again until it settles, and a new
    /// shell with new sessions each time would never settle.
    fn shell(self, tabs: Vec<Tab>, window: &mut Window, cx: &mut App) -> AnyElement {
        let (km, t, shown, csd) = (Rc::new(Keymap::defaults()), self.t.clone(), self.shown, self.csd);
        let shell = window.use_keyed_state("scene-shell", cx, move |window, cx| {
            let mut map: BTreeMap<SessionKey, Entity<SessionView>> = BTreeMap::new();
            for (i, events) in shown.into_iter().enumerate() {
                let (km, t) = (km.clone(), t.clone());
                let home = mu_common::paths::Home::from_env();
                let view =
                    cx.new(|cx| SessionView::new(fixtures::view(Vec::<AgentEvent>::new()), km, t, home, window, cx));
                view.update(cx, |v, cx| {
                    v.still = true;
                    for e in events {
                        v.on_out(SessionOut::Event(e), window, cx);
                    }
                });
                map.insert(SessionKey(i as u64), view);
            }
            let mut shell = Shell::scene(km, t, map, tabs, window, cx);
            shell.scene_rows(super::agents::listing(), cx);
            shell.scene_csd = csd;
            if self.menu {
                let view = crate::menus::MENUS.iter().position(|m| m.title == "View");
                shell.open_menu(view, window, cx);
            }
            shell
        });
        div().size_full().child(shell).into_any_element()
    }
}

/// A tab of two tiles side by side, the first focused.
fn pair(a: SessionKey, b: SessionKey) -> Tab {
    let mut tab = Tab::new(ViewKind::Session(a));
    tab.split(Some(Axis::Row), ViewKind::Session(b));
    tab.set_focus(Focus::Tile(0));
    tab
}

fn with_bar(mut tab: Tab, side: Side, bar: Bar, focus: Option<Focus>) -> Tab {
    match side {
        Side::Left => {
            tab.left = Some(bar);
            tab.left_on = true;
        }
        Side::Right => {
            tab.right = Some(bar);
            tab.right_on = true;
        }
    }
    if let Some(f) = focus {
        tab.set_focus(f);
    }
    tab
}

fn turn(reply: &str) -> Vec<AgentEvent> {
    vec![
        AgentEvent::Status(super::session::status()),
        AgentEvent::UserPrompt {
            text: "make attach reconnect without asking when the client id is the same, and add a test".into(),
            images: Vec::new(),
            command: None,
        },
        AgentEvent::Text(reply.into()),
        AgentEvent::BlockEnd,
    ]
}

const REPLY: &str = "The agent already ignores `reconnect`. A hello with the same client id takes over without `Busy`, \
                     and two connections test it.";

fn default_layout(t: &Theme, window: &mut Window, cx: &mut App) -> AnyElement {
    let mut s = Sessions::new(t);
    let a = s.add(turn(REPLY), window, cx);
    let b = s.add(turn("Two connections race on `take()`; checking the order of the hello."), window, cx);
    let tab = with_bar(pair(a, b), Side::Left, Bar::one(ViewKind::Agents), None);
    s.shell(vec![tab], window, cx)
}

fn tiles_only(t: &Theme, window: &mut Window, cx: &mut App) -> AnyElement {
    let mut s = Sessions::new(t);
    let a = s.add(turn(REPLY), window, cx);
    let b = s.add(turn("The deploy finished on test-cluster."), window, cx);
    s.shell(vec![pair(a, b)], window, cx)
}

fn stacked_bar(t: &Theme, window: &mut Window, cx: &mut App) -> AnyElement {
    let mut s = Sessions::new(t);
    let a = s.add(turn(REPLY), window, cx);
    let b = s.add(turn("The deploy finished on test-cluster."), window, cx);
    let bar = Bar { views: vec![ViewKind::Agents, ViewKind::Jobs { session: a }], mode: BarMode::Stacked, selected: 0 };
    let tab = with_bar(pair(a, b), Side::Left, bar, Some(Focus::Bar(Side::Left)));
    s.shell(vec![tab], window, cx)
}

fn tabbed_bar(t: &Theme, window: &mut Window, cx: &mut App) -> AnyElement {
    let mut s = Sessions::new(t);
    let a = s.add(turn(REPLY), window, cx);
    let b = s.add(turn("The deploy finished on test-cluster."), window, cx);
    let views = vec![ViewKind::Agents, ViewKind::Jobs { session: a }, ViewKind::Files { session: a, pinned: false }];
    let bar = Bar { views, mode: BarMode::Tabbed, selected: 1 };
    let tab = with_bar(pair(a, b), Side::Left, bar, Some(Focus::Bar(Side::Left)));
    s.shell(vec![tab], window, cx)
}

/// Three tabs, the first waiting on a request: its tab carries the flag and the count.
fn tabs(t: &Theme, window: &mut Window, cx: &mut App) -> AnyElement {
    let mut s = Sessions::new(t);
    let mut waiting = turn(REPLY);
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
    waiting.push(AgentEvent::Approve { request, reply });
    let design = s.add(waiting, window, cx);
    let release = s.add(turn("The release notes are drafted."), window, cx);
    let docs = s.add(turn("The docs pass is done."), window, cx);
    let named = |key: SessionKey, name: &str| {
        let mut tab = Tab::new(ViewKind::Session(key));
        tab.name = Some(name.into());
        tab
    };
    let tabs = vec![named(design, "Design"), named(release, "Release"), named(docs, "Docs")];
    s.shell(tabs, window, cx)
}

fn zoomed(t: &Theme, window: &mut Window, cx: &mut App) -> AnyElement {
    let mut s = Sessions::new(t);
    let a = s.add(turn(REPLY), window, cx);
    let b = s.add(turn("The deploy finished on test-cluster."), window, cx);
    let mut tab = pair(a, b);
    tab.toggle_zoom();
    s.shell(vec![tab], window, cx)
}

#[cfg(target_os = "linux")]
fn menu_bar(t: &Theme, window: &mut Window, cx: &mut App) -> AnyElement {
    let mut s = Sessions::new(t);
    s.menu = true;
    let a = s.add(turn(REPLY), window, cx);
    s.shell(vec![Tab::new(ViewKind::Session(a))], window, cx)
}

fn linux_controls(t: &Theme, window: &mut Window, cx: &mut App) -> AnyElement {
    let mut s = Sessions::new(t);
    s.csd = Some(Csd::floating());
    let a = s.add(turn(REPLY), window, cx);
    let tab = with_bar(Tab::new(ViewKind::Session(a)), Side::Left, Bar::one(ViewKind::Agents), None);
    s.shell(vec![tab], window, cx)
}

fn linux_left(t: &Theme, window: &mut Window, cx: &mut App) -> AnyElement {
    use gpui::{WindowButton, WindowButtonLayout};
    let mut s = Sessions::new(t);
    let left = [Some(WindowButton::Close), Some(WindowButton::Minimize), Some(WindowButton::Maximize)];
    s.csd = Some(Csd { layout: WindowButtonLayout { left, right: [None; 3] }, ..Csd::floating() });
    let a = s.add(turn(REPLY), window, cx);
    s.shell(vec![Tab::new(ViewKind::Session(a))], window, cx)
}

fn narrow(t: &Theme, window: &mut Window, cx: &mut App) -> AnyElement {
    let mut s = Sessions::new(t);
    let a = s.add(turn(REPLY), window, cx);
    s.shell(vec![Tab::new(ViewKind::Session(a))], window, cx)
}
