//! The window shell: the tabs (each a tile tree and two bars, `tiling.rs`), the session entities behind the session
//! tiles, focus, and the window's keys. `render_tile` is the one place that knows the view kinds: a session tile draws
//! its `SessionView`, the other views draw their tile chrome with a placeholder until their views are integrated.

use crate::bridge::Session;
use crate::keys::Run;
use crate::launch::{self, Started};
use crate::layouts::{self, LayoutNode, Layouts};
use crate::quit::Attached;
use crate::session::SessionView;
use crate::theme::{Theme, metrics, ty};
use crate::tiling::{Axis, Bar, BarMode, Dir, Focus, Node, Rect, Side, Tab, TileId};
use crate::views::session::ellipsis;
use crate::views::{Icon, ViewCtx, dim, icon, segmented, separator, small, text_field, ui};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Div, Entity, FocusHandle, Focusable, KeyDownEvent, MouseButton, MouseDownEvent, Render,
    Window, WindowControlArea, div, px,
};
use mu_common::paths;
use mu_front::agent_view::AgentView;
use mu_front::block::{BlockId, Fold};
use mu_front::keymap::Keymap;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::rc::Rc;

/// A session tile's key in the shell: what a view names the session it shows by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SessionKey(pub u64);

/// What a tile or a bar shows.
#[derive(Clone, Debug, PartialEq)]
pub enum ViewKind {
    /// A session: its transcript, requests and composer.
    Session(SessionKey),
    /// The agent list.
    Agents,
    /// The jobs of the session the focus has reached.
    Jobs { session: SessionKey },
    /// A review of the session's branch. Unpinned, it follows the last focused session.
    Review { session: SessionKey, pinned: bool },
    /// The plan of the session. Unpinned, it follows the last focused session.
    Plan { session: SessionKey, pinned: bool },
    /// The files the session touched. Unpinned, it follows the last focused session.
    Files { session: SessionKey, pinned: bool },
    /// A subagent job's transcript.
    SubagentTranscript { session: SessionKey, job: String },
    /// A tool call's full output.
    ToolOutput { session: SessionKey, block: BlockId },
    /// The memory editor.
    Memory { session: SessionKey },
}

impl ViewKind {
    /// The session the view shows, if it shows one.
    pub fn session(&self) -> Option<SessionKey> {
        match self {
            ViewKind::Agents => None,
            ViewKind::Session(s) => Some(*s),
            ViewKind::Jobs { session }
            | ViewKind::Review { session, .. }
            | ViewKind::Plan { session, .. }
            | ViewKind::Files { session, .. }
            | ViewKind::SubagentTranscript { session, .. }
            | ViewKind::ToolOutput { session, .. }
            | ViewKind::Memory { session } => Some(*session),
        }
    }

    /// Whether the view shows the session the focus last reached (not a pinned one).
    pub fn follows_focus(&self) -> bool {
        match self {
            ViewKind::Jobs { .. } => true,
            ViewKind::Review { pinned, .. } | ViewKind::Plan { pinned, .. } | ViewKind::Files { pinned, .. } => !pinned,
            _ => false,
        }
    }

    pub(crate) fn retarget(&mut self, s: SessionKey) {
        if !self.follows_focus() {
            return;
        }
        match self {
            ViewKind::Jobs { session }
            | ViewKind::Review { session, .. }
            | ViewKind::Plan { session, .. }
            | ViewKind::Files { session, .. } => *session = s,
            _ => {}
        }
    }

    /// The name a bar's segmented control and a placeholder show.
    pub fn label(&self) -> &'static str {
        match self {
            ViewKind::Session(_) => "Session",
            ViewKind::Agents => "Agent list",
            ViewKind::Jobs { .. } => "Jobs",
            ViewKind::Review { .. } => "Review",
            ViewKind::Plan { .. } => "Plan",
            ViewKind::Files { .. } => "Files",
            ViewKind::SubagentTranscript { .. } => "Subagent",
            ViewKind::ToolOutput { .. } => "Tool output",
            ViewKind::Memory { .. } => "Memory",
        }
    }
}

/// How a new session's agent view draws, from the app's settings.
#[derive(Clone, Copy, Debug)]
pub struct AgentOptions {
    pub show_thinking: bool,
    pub smooth: bool,
    pub fold: Fold,
}

/// The width of a lone session tile as a share of the window's (the content fills the tile).
const MAX_TILE_SHARE: f32 = 0.6;
/// The keys that resize a tile step by this share of the tab.
const STEP: f32 = 0.05;
const HOST_OS: gpui::OperatingSystem =
    if cfg!(target_os = "macos") { gpui::OperatingSystem::Mac } else { gpui::OperatingSystem::Linux };

/// A pane of the split view. Panes meet at 1 pt dividers (HIG split-views#macOS), so they have no corners, borders
/// or shadows of their own.
fn panel() -> Div {
    div().relative().overflow_hidden()
}

/// The divider between panes.
fn divider(t: &Theme, axis: Axis) -> Div {
    let d = div().flex_none().bg(t.separator);
    match axis {
        Axis::Row => d.w(px(metrics::DIVIDER)).h_full(),
        Axis::Col => d.h(px(metrics::DIVIDER)).w_full(),
    }
}

pub struct Shell {
    km: Rc<Keymap>,
    theme: Theme,
    opts: AgentOptions,
    tabs: Vec<Tab>,
    active: usize,
    /// The session entities, by key. An entry is dropped when no tab shows its session: that detaches it.
    sessions: BTreeMap<SessionKey, Entity<SessionView>>,
    next_key: u64,
    focus: FocusHandle,
    /// A message for the status bar, until the next action.
    note: Option<String>,
}

impl Focusable for Shell {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Shell {
    /// A shell with no tab yet: `new_tab` opens the first one.
    pub fn new(km: Rc<Keymap>, theme: Theme, opts: AgentOptions, cx: &mut Context<Self>) -> Self {
        Self {
            km,
            theme,
            opts,
            tabs: Vec::new(),
            active: 0,
            sessions: BTreeMap::new(),
            next_key: 0,
            focus: cx.focus_handle(),
            note: None,
        }
    }

    /// The shell the scenes draw: `tabs` over `sessions` (the views the session tiles show), with the focus the tabs
    /// set.
    pub(crate) fn scene(
        km: Rc<Keymap>,
        theme: Theme,
        sessions: BTreeMap<SessionKey, Entity<SessionView>>,
        tabs: Vec<Tab>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let next_key = sessions.keys().map(|k| k.0 + 1).max().unwrap_or(0);
        let opts = AgentOptions { show_thinking: true, smooth: false, fold: Fold::Folded };
        let mut s = Self { km, theme, opts, tabs, active: 0, sessions, next_key, focus: cx.focus_handle(), note: None };
        s.after_change(window, cx);
        s
    }

    /// Opens a tab with a new session, started as a new agent.
    pub fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.new_session(window, cx);
        self.tabs.push(Tab::new(ViewKind::Session(key)));
        self.active = self.tabs.len() - 1;
        self.start(key, window, cx);
        self.after_change(window, cx);
    }

    /// The agent `id` in a session tile, attaching one first unless a session already has it. The caller puts the key
    /// in a tile.
    pub fn attach_agent(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) -> SessionKey {
        let existing = self.sessions.iter().find(|(_, v)| v.read(cx).agent_id() == Some(id.as_str())).map(|(k, _)| *k);
        if let Some(key) = existing {
            return key;
        }
        let key = self.new_session(window, cx);
        let mu = launch::mu_binary();
        self.attach(key, id, false, &mu, window, cx);
        key
    }

    /// The sessions the app's attached agents are, for quitting.
    pub fn attached(&self, cx: &App) -> Vec<Attached> {
        self.sessions.values().filter_map(|v| v.read(cx).attached()).collect()
    }

    fn new_session(&mut self, window: &mut Window, cx: &mut Context<Self>) -> SessionKey {
        let key = SessionKey(self.next_key);
        self.next_key += 1;
        let agent = AgentView::new(self.opts.show_thinking, self.opts.smooth).with_fold(self.opts.fold);
        let (km, t) = (self.km.clone(), self.theme.clone());
        let view = cx.new(|cx| SessionView::new(agent, km, t, window, cx));
        self.sessions.insert(key, view);
        key
    }

    /// Starts a new agent in the background and attaches the session to it. A failure is shown in the tile.
    fn start(&mut self, key: SessionKey, window: &mut Window, cx: &mut Context<Self>) {
        let mu = launch::mu_binary();
        let cwd = launch::start_dir();
        cx.spawn_in(window, async move |this, cx| {
            let started =
                cx.background_executor().spawn(async move { launch::start_agent(&mu, &cwd).map(|id| (id, mu)) }).await;
            let _ = this.update_in(cx, |this, window, cx| match started {
                Ok((id, mu)) => this.attach(key, id, true, &mu, window, cx),
                Err(why) => this.failed(key, format!("the agent did not start: {why}"), window, cx),
            });
        })
        .detach();
    }

    /// Attaches the session to the agent `id`. `started` records the agent as one the app started, which quitting
    /// stops.
    fn attach(
        &mut self,
        key: SessionKey,
        id: String,
        started: bool,
        mu: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if started && let Err(e) = Started::add(&Started::path(), &id) {
            let why = format!("cannot record the agent in {}: {e}", Started::path().display());
            return self.failed(key, why, window, cx);
        }
        match Session::start(launch::link_to(mu, &id)) {
            Ok(session) => {
                if let Some(view) = self.sessions.get(&key).cloned() {
                    view.update(cx, |v, cx| {
                        v.set_agent_id(id);
                        v.attach(session, window, cx);
                    });
                }
            }
            Err(e) => self.failed(key, format!("cannot start the session's thread: {e}"), window, cx),
        }
    }

    fn failed(&mut self, key: SessionKey, why: String, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.sessions.get(&key).cloned() {
            view.update(cx, |v, cx| v.start_failed(why, window, cx));
        }
    }

    fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    fn go_tab(&mut self, n: usize) {
        if n < self.tabs.len() {
            self.active = n;
        }
    }

    /// The session the focus has reached, when a session tile or bar has it and no tab name is being typed.
    fn focused_session(&self) -> Option<SessionKey> {
        let tab = self.tabs.get(self.active)?;
        if tab.renaming {
            return None;
        }
        match tab.focused_view()? {
            ViewKind::Session(k) => Some(*k),
            _ => None,
        }
    }

    /// The sessions no tab shows are dropped, which detaches them.
    fn release(&mut self) {
        let live: BTreeSet<SessionKey> =
            self.tabs.iter().flat_map(|t| t.views()).filter_map(ViewKind::session).collect();
        self.sessions.retain(|k, _| live.contains(k));
    }

    /// After anything changed: the sessions that are dropped go, each session tile is told whether it has the focus,
    /// and the shell takes the keys when no session does.
    fn after_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.release();
        let shown = self.focused_session();
        for (key, view) in &self.sessions {
            let on = Some(*key) == shown;
            view.update(cx, |v, cx| v.set_tile(on, !on, window, cx));
        }
        if shown.is_none() && !self.focus.is_focused(window) {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    fn focus_view(&mut self, f: Focus, window: &mut Window, cx: &mut Context<Self>) {
        self.tab_mut().set_focus(f);
        self.after_change(window, cx);
    }

    fn split(&mut self, axis: Option<Axis>, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab().focused_tile().is_none() {
            return;
        }
        let key = self.new_session(window, cx);
        if self.tab_mut().split(axis, ViewKind::Session(key)).is_some() {
            self.start(key, window, cx);
        }
    }

    /// The tab's name, or else its first session's title.
    fn tab_title(&self, n: usize, cx: &App) -> String {
        let tab = &self.tabs[n];
        tab.name
            .clone()
            .or_else(|| tab.first_session().and_then(|k| self.sessions.get(&k)).map(|v| v.read(cx).title()))
            .unwrap_or_else(|| "New tab".into())
    }

    /// The window's actions. Keys the focused session takes itself never reach here.
    fn window_action(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.is_empty() {
            return;
        }
        self.note = None;
        match name {
            "new_tab" => self.new_tab(window, cx),
            "close_tab" => {
                if self.tabs.len() > 1 {
                    self.tabs.remove(self.active);
                    self.active = self.active.min(self.tabs.len() - 1);
                }
            }
            "next_tab" => self.go_tab((self.active + 1) % self.tabs.len()),
            "prev_tab" => self.go_tab((self.active + self.tabs.len() - 1) % self.tabs.len()),
            "rename_tab" => {
                let title = self.tab_title(self.active, cx);
                let tab = self.tab_mut();
                tab.name = Some(title);
                tab.renaming = true;
            }
            "split" => self.split(None, window, cx),
            "split_right" => self.split(Some(Axis::Row), window, cx),
            "split_down" => self.split(Some(Axis::Col), window, cx),
            "close_tile" => {
                if let Err(why) = self.tab_mut().close_tile() {
                    self.note = Some(why.into());
                }
            }
            "focus_next" => self.tab_mut().focus_cycle(true),
            "focus_prev" => self.tab_mut().focus_cycle(false),
            "focus_left" => self.tab_mut().focus_dir(Dir::Left),
            "focus_right" => self.tab_mut().focus_dir(Dir::Right),
            "focus_up" => self.tab_mut().focus_dir(Dir::Up),
            "focus_down" => self.tab_mut().focus_dir(Dir::Down),
            "swap_left" => self.tab_mut().swap(Dir::Left),
            "swap_right" => self.tab_mut().swap(Dir::Right),
            "swap_up" => self.tab_mut().swap(Dir::Up),
            "swap_down" => self.tab_mut().swap(Dir::Down),
            "taller" => self.tab_mut().resize(Axis::Col, STEP),
            "shorter" => self.tab_mut().resize(Axis::Col, -STEP),
            "wider" => self.tab_mut().resize(Axis::Row, STEP),
            "narrower" => self.tab_mut().resize(Axis::Row, -STEP),
            "zoom" => self.tab_mut().toggle_zoom(),
            "toggle_left_bar" => self.toggle_bar(Side::Left),
            "toggle_right_bar" => self.toggle_bar(Side::Right),
            "open_view" => self.open_view(),
            "pin_view" => self.pin_view(),
            "save_layout" => self.save_layout_picker(),
            "switch_layout" => self.switch_layout_picker(),
            "agent_palette" => self.agent_palette(),
            "full_palette" => self.full_palette(),
            "next_request" => self.next_request(),
            n => {
                if let Some(i) = n.strip_prefix("tab_").and_then(|i| i.parse::<usize>().ok()) {
                    self.go_tab(i.saturating_sub(1));
                }
            }
        }
        self.after_change(window, cx);
    }

    /// Ctrl+X b and Cmd+P: the agent palette, narrowed to agents and sessions.
    // integrator: the agent palette (Phase 4 step 3).
    fn agent_palette(&mut self) {}

    // integrator: the palette over every action, slash commands, agents, layouts and views (Phase 4 step 3).
    fn full_palette(&mut self) {}

    // integrator: jump to the oldest request waiting on you, in the floating panel (Phase 4 step 5).
    fn next_request(&mut self) {}

    // integrator: the view picker (Phase 4 step 3); it opens a view in the focused tile.
    fn open_view(&mut self) {}

    // integrator: pins the focused review, plan or files view. `Tab::pin` is ready for it.
    fn pin_view(&mut self) {}

    // integrator: the save-layout picker, which asks for a name and calls `save_layout`.
    fn save_layout_picker(&mut self) {}

    // integrator: the switch-layout picker, which calls `apply_layout`.
    fn switch_layout_picker(&mut self) {}

    // integrator: the menu button's menus (the menu bar's popovers, Phase 4 step 3).
    fn open_menu(&mut self) {}

    fn toggle_bar(&mut self, side: Side) {
        let default = match side {
            Side::Left => ViewKind::Agents,
            Side::Right => match self.tab().last_session {
                Some(session) => ViewKind::Jobs { session },
                None => ViewKind::Agents,
            },
        };
        self.tab_mut().toggle_bar(side, default);
    }

    /// The active tab's arrangement as a layout. Tiles on agents that are not attached are left out.
    pub fn layout_snapshot(&self, cx: &App) -> Option<LayoutNode> {
        let tab = self.tabs.get(self.active)?;
        let agent_of = |k: SessionKey| self.sessions.get(&k).and_then(|v| v.read(cx).agent_id().map(str::to_string));
        layouts::snapshot(&tab.root, &tab.tiles, &agent_of)
    }

    /// Saves the active tab's arrangement under `name`, replacing a layout of that name.
    pub fn save_layout(&self, name: &str, cx: &App) -> Result<(), String> {
        let node = self.layout_snapshot(cx).ok_or("nothing to save: no tile is attached to an agent")?;
        let mut layouts = Layouts::load();
        layouts.save_as(name, node).map_err(|e| format!("cannot save the layout {name}: {e}"))
    }

    /// Shows the layout `name` in the active tab: its agents are attached (or found attached) and its tiles replace
    /// the tab's.
    pub fn apply_layout(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        let node = Layouts::load().get(name).cloned().ok_or_else(|| format!("there is no layout named {name}"))?;
        let built = {
            let mut attach = |id: &str| self.attach_agent(id.to_string(), window, cx);
            layouts::build(&node, &mut attach)
        };
        let (root, tiles, last) = built.ok_or_else(|| format!("the layout {name} shows nothing"))?;
        self.tab_mut().set_arrangement(root, tiles, last);
        self.after_change(window, cx);
        Ok(())
    }

    /// Keys on the window: a tab name being typed takes them, and Enter or Escape ends it.
    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.get(self.active).is_none_or(|t| !t.renaming) {
            return;
        }
        let ks = &ev.keystroke;
        let typed = ks
            .key_char
            .as_deref()
            .filter(|_| !ks.modifiers.control && !ks.modifiers.alt && !ks.modifiers.platform)
            .filter(|c| !c.chars().any(char::is_control));
        let tab = self.tab_mut();
        match (ks.key.as_str(), typed) {
            ("enter" | "escape", _) => tab.renaming = false,
            ("backspace", _) => {
                if let Some(name) = tab.name.as_mut() {
                    name.pop();
                }
            }
            (_, Some(c)) => tab.name.get_or_insert_with(String::new).push_str(c),
            _ => return,
        }
        cx.stop_propagation();
        self.after_change(window, cx);
    }

    /// The view a tile shows. Each view's own drawing is integrated here; until then the tile chrome holds a
    /// placeholder. A session tile draws its entity.
    fn render_tile(&self, kind: &ViewKind, focused: bool) -> AnyElement {
        if let ViewKind::Session(k) = kind
            && let Some(view) = self.sessions.get(k)
        {
            return view.clone().into_any_element();
        }
        self.placeholder(kind, focused)
    }

    fn placeholder(&self, kind: &ViewKind, focused: bool) -> AnyElement {
        let t = &self.theme;
        let c = ViewCtx { t, focused, dimmed: !focused };
        let label = kind.label();
        let header = ui(t)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(metrics::GRID))
            .h(px(metrics::ROW_H))
            .px(px(metrics::PAD))
            .child(div().flex_1().min_w_0().truncate().font_weight(ty::BODY.emphasized).child(label))
            .child(ellipsis(t));
        let body = div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .child(small(t).child(format!("{label} is not in the app yet")));
        dim(&c, div().flex().flex_col().size_full().child(header).child(separator(t)).child(body)).into_any_element()
    }

    fn render_node(
        &self,
        node: &Node,
        tab: &Tab,
        vw: f32,
        rects: &[(TileId, Rect)],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = &self.theme;
        match node {
            Node::Leaf(id) => self.render_leaf(*id, tab, vw, rects, cx),
            Node::Split { axis, ratio, a, b } => {
                let part = |n: &Node, grow: f32, cx: &mut Context<Self>| {
                    let c = div().flex_basis(px(0.)).flex_grow(grow).flex_shrink(1.0).min_w_0().min_h_0();
                    let c = match axis {
                        Axis::Row => c.h_full(),
                        Axis::Col => c.w_full(),
                    };
                    c.child(self.render_node(n, tab, vw, rects, cx))
                };
                let first = part(a, *ratio, cx);
                let second = part(b, 1.0 - ratio, cx);
                let d = div().flex().size_full();
                let d = match axis {
                    Axis::Row => d.flex_row(),
                    Axis::Col => d.flex_col(),
                };
                d.child(first).child(divider(t, *axis)).child(second).into_any_element()
            }
        }
    }

    fn render_leaf(
        &self,
        id: TileId,
        tab: &Tab,
        vw: f32,
        rects: &[(TileId, Rect)],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = &self.theme;
        let Some(kind) = tab.kind(id) else { return div().into_any_element() };
        let focused = tab.focus == Focus::Tile(id);
        // A lone tile (the only one shown, zoomed or not) is capped, and the chrome shows either side of it.
        let lone = rects.len() == 1;
        let max = if lone && matches!(kind, ViewKind::Session(_)) { vw * MAX_TILE_SHARE } else { f32::MAX };
        let pane = panel()
            .id(("tile", id))
            .h_full()
            .w_full()
            .max_w(px(max))
            .bg(if focused { t.window } else { t.sunk })
            .when(lone && max < f32::MAX, |d| d.border_x_1().border_color(t.separator))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, window, cx| this.focus_view(Focus::Tile(id), window, cx)),
            )
            .child(self.render_tile(kind, focused));
        div().size_full().flex().justify_center().child(pane).into_any_element()
    }

    /// A bar holds one view, or several stacked or tabbed. The view that takes the keys is the bar's selected one.
    fn render_bar(&self, tab: &Tab, side: Side, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (bar, on) = match side {
            Side::Left => (tab.left.as_ref(), tab.left_on),
            Side::Right => (tab.right.as_ref(), tab.right_on),
        };
        let bar: &Bar = bar.filter(|_| on)?;
        let sel = bar.selected.min(bar.views.len().checked_sub(1)?);
        let t = &self.theme;
        let bar_focused = tab.focus == Focus::Bar(side);
        let w = match side {
            Side::Left => metrics::LEFT_BAR_W,
            Side::Right => metrics::RIGHT_BAR_W,
        };
        let section = |i: usize, kind: &ViewKind, cx: &mut Context<Self>| {
            let focused = bar_focused && i == sel;
            panel()
                .flex_1()
                .min_h_0()
                .w_full()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                        this.focus_view(Focus::Bar(side), window, cx)
                    }),
                )
                .child(self.render_tile(kind, focused))
        };
        let body = match bar.mode {
            BarMode::Stacked => {
                let mut col = div().flex().flex_col().size_full().min_h_0();
                for (i, v) in bar.views.iter().enumerate() {
                    if i > 0 {
                        col = col.child(divider(t, Axis::Col));
                    }
                    col = col.child(section(i, v, cx));
                }
                col.into_any_element()
            }
            BarMode::Tabbed => {
                let labels: Vec<&'static str> = bar.views.iter().map(ViewKind::label).collect();
                div()
                    .flex()
                    .flex_col()
                    .size_full()
                    .min_h_0()
                    .child(div().flex_none().p(px(metrics::PAD)).child(segmented(t, &labels, sel).w_full()))
                    .child(section(sel, &bar.views[sel], cx))
                    .into_any_element()
            }
        };
        Some(
            panel()
                .w(px(w))
                .h_full()
                .flex_none()
                .bg(if bar_focused { t.window } else { t.sunk })
                .child(body)
                .into_any_element(),
        )
    }

    /// A tab's label: its name, and while its sessions need you, a flag with their count.
    fn tab_label(&self, n: usize, cx: &App) -> Div {
        let t = &self.theme;
        let tab = &self.tabs[n];
        let waiting =
            tab.sessions().iter().filter(|s| self.sessions.get(s).is_some_and(|v| v.read(cx).needs_you())).count();
        div().flex().items_center().gap(px(metrics::GRID)).child(self.tab_title(n, cx)).when(waiting > 0, |d| {
            d.child(
                small(t)
                    .flex()
                    .items_center()
                    .text_color(t.warn)
                    .child(icon(Icon::Flag, ty::SUBHEADLINE, t.warn))
                    .child(waiting.to_string()),
            )
        })
    }

    /// The tab bar, in the title bar after the window controls: it drags the window like a title bar does.
    fn render_tab_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.theme;
        let mut bar = ui(t)
            .flex()
            .flex_none()
            .items_center()
            .h(px(metrics::TITLE_BAR_H))
            .pl(px(metrics::TRAFFIC_LIGHTS_W))
            .pr(px(metrics::PAD))
            .gap(px(metrics::GRID))
            .window_control_area(WindowControlArea::Drag)
            .text_color(t.secondary);
        for (n, tab) in self.tabs.iter().enumerate() {
            let active = n == self.active;
            // A tab being renamed holds its field in place of its title; the field has its own fill.
            let label = if active && tab.renaming {
                text_field(t, tab.name.as_deref().unwrap_or(""), "", true, false).into_any_element()
            } else {
                self.tab_label(n, cx).into_any_element()
            };
            bar = bar.child(
                div()
                    .flex()
                    .items_center()
                    .h(px(metrics::CONTROL_H))
                    .px(px(metrics::STACK))
                    .rounded(px(metrics::RADIUS))
                    .when(active && !tab.renaming, |d| d.bg(t.fill).text_color(t.label))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                            this.go_tab(n);
                            this.after_change(window, cx);
                        }),
                    )
                    .child(label),
            );
        }
        bar = bar.child(
            div()
                .id("new-tab")
                .flex()
                .items_center()
                .justify_center()
                .size(px(metrics::CONTROL_H))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, window, cx| this.new_tab(window, cx)),
                )
                .child(icon(Icon::Plus, ty::BODY, t.tertiary)),
        );
        // On macOS the menus are the platform's; elsewhere a menu button opens the same menus.
        if cfg!(not(target_os = "macos")) {
            bar = bar.child(div().flex_1()).child(
                div()
                    .id("menu-button")
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(metrics::CONTROL_H))
                    .rounded(px(metrics::RADIUS))
                    .hover(|d| d.bg(t.fill_faint))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _: &MouseDownEvent, _, cx| {
                            this.open_menu();
                            cx.notify();
                        }),
                    )
                    .child(icon(Icon::Menu, ty::BODY, t.secondary)),
            );
        }
        bar.into_any_element()
    }

    /// The status bar covers the whole app: the profile, how many sessions run or need you, and the last message.
    fn render_status_bar(&self, window: &Window, cx: &App) -> AnyElement {
        let t = &self.theme;
        let running = self.sessions.values().filter(|v| v.read(cx).running()).count();
        let need = self.sessions.values().filter(|v| v.read(cx).needs_you()).count();
        let profile = paths::profile().map_or_else(|| "μ".to_string(), |p| format!("μ {p}"));
        let pending = window
            .pending_input_keystrokes()
            .map(|k| k.iter().map(|k| k.unparse(HOST_OS)).collect::<Vec<_>>().join(" "))
            .unwrap_or_default();
        let item = || div().flex().items_center().gap(px(metrics::GRID));
        let left = div()
            .flex()
            .items_center()
            .gap(px(metrics::PAD))
            .child(item().text_color(t.label).child(profile))
            // Like the TUI's footer, a count that is zero is left out.
            .when(running > 0, |d| {
                d.child(item().child(icon(Icon::Loader, ty::SUBHEADLINE, t.accent)).child(format!("{running} running")))
            })
            .when(need > 0, |d| {
                d.child(
                    item()
                        .text_color(t.warn)
                        .child(icon(Icon::Flag, ty::SUBHEADLINE, t.warn))
                        .child(format!("{need} need you")),
                )
            });
        small(t)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(metrics::STACK))
            .h(px(metrics::STATUS_BAR_H))
            .px(px(metrics::PAD))
            .child(left)
            .when(!pending.is_empty(), |d| d.child(div().text_color(t.accent).child(format!("{pending} …"))))
            .when_some(self.note.clone(), |d, n| d.child(div().child(n)))
            .child(div().flex_1())
            .into_any_element()
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme.clone();
        let Some(tab) = self.tabs.get(self.active) else {
            return div().size_full().bg(t.chrome).into_any_element();
        };
        let vw: f32 = window.viewport_size().width.into();
        let rects = tab.rects();
        let main = match tab.zoom {
            Some(z) => self.render_leaf(z, tab, vw, &rects, cx),
            None => self.render_node(&tab.root, tab, vw, &rects, cx),
        };
        let body = div()
            .flex()
            .flex_row()
            .flex_1()
            .min_h_0()
            .border_y_1()
            .border_color(t.separator)
            .when_some(self.render_bar(tab, Side::Left, cx), |d, b| d.child(b).child(divider(&t, Axis::Row)))
            .child(div().flex_1().min_w_0().h_full().child(main))
            .when_some(self.render_bar(tab, Side::Right, cx), |d, b| d.child(divider(&t, Axis::Row)).child(b));

        div()
            .key_context("window")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(t.chrome)
            .text_color(t.text)
            .on_action(cx.listener(|this, run: &Run, window, cx| {
                if run.ctx == "window" {
                    this.window_action(run.name, window, cx);
                }
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| this.on_key(ev, window, cx)))
            .child(self.render_tab_bar(cx))
            .child(body)
            .child(self.render_status_bar(window, cx))
            .into_any_element()
    }
}
