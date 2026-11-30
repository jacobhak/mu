//! The window shell: the tabs (each a tile tree and two bars, `tiling.rs`), the session entities behind the session
//! tiles, the other views' entities (`tile_views.rs`), the palette and the floating request panel over the window,
//! focus, and the window's keys. `render_tile` is the one place that knows the view kinds.
//!
//! `let _ = this.update(..)` in a task: the error is the shell or its window having closed while the task waited, and
//! then there is nothing left to update.

use crate::bridge::{HostProxy, Session};
use crate::guard;
use crate::hosts::{HostConn, HostOut};
use crate::keys::Run;
use crate::launch::{self, AgentRow, Started};
use crate::layouts::{self, LayoutNode, Layouts};
use crate::notify::{self, Event, Notifier, Seen};
use crate::palette::{self, Item, Kind, Mode, Outcome, Palette};
use crate::session::{DraftSettings, SessionEvent, SessionView};
use crate::setup::{self, Act, Delete, Setup};
use crate::theme::{Theme, metrics, ty};
use crate::tile_views::{TileEvent, TileView};
use crate::tiling::{Axis, Bar, BarMode, Dir, Focus, Node, Rect, Side, Tab, TileId};
use crate::views::agents::{Listing, Outcome as AgentOutcome};
use crate::views::floating::{self, FloatingPanel, Press, WaitingRef};
use crate::views::line::{Line, LineEvent};
use crate::views::{Icon, ViewCtx, dim, icon, segmented, separator, small, text_field, ui};
use crate::watch::{self, Roster, Watch, WatchEvent};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, Context, Div, Entity, FocusHandle, Focusable, KeyDownEvent, MouseButton, MouseDownEvent,
    Pixels, Point, PromptButton, PromptLevel, Render, Subscription, WeakEntity, Window, WindowControlArea, div, px,
};
use mu_base::config::{Configs, MuNotify, NotifyKind};
use mu_base::events::Command;
use mu_base::wire::Role;
use mu_common::paths;
use mu_front::agent_view::{AgentView, Retention};
use mu_front::attach::Link;
use mu_front::block::{BlockId, Fold};
use mu_front::flow::Tag;
use mu_front::host::sessions::{ACTION_WAIT, LiveRow, Remote, remote_rows, run_action};
use mu_front::host::startup::{self, ImportOffer, Startup};
use mu_front::host::{Pushed, decode};
use mu_front::keymap::Keymap;
use std::cell::Cell;
use std::collections::VecDeque;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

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
    /// The memory editor, on `file` (the first memory file the plugin lists when none is named).
    Memory { session: SessionKey, file: Option<PathBuf> },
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
            | ViewKind::Memory { session, .. } => Some(*session),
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

    /// Whether the shell holds an entity for the view (the session and the agent list are drawn by the shell).
    fn has_entity(&self) -> bool {
        !matches!(self, ViewKind::Session(_))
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

/// How a new session's agent view draws, and what a new tile starts with, from the app's settings.
#[derive(Clone, Debug)]
pub struct AgentOptions {
    pub show_thinking: bool,
    pub smooth: bool,
    pub fold: Fold,
    /// The `[notify]` switches the agent views gate their notices by, and the notifier posts by.
    pub notify: MuNotify,
    /// What a draft tile shows in its chips and starts its agent with.
    pub draft: DraftSettings,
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

/// The entity of a tile view, with its subscription to the view's events.
struct Held {
    kind: ViewKind,
    view: Entity<TileView>,
    _sub: Subscription,
}

/// The palette over the window: its model, the focus its keys go to, the session its picks act on, and which
/// opening it is (a load that finishes after the palette closed does nothing).
struct Overlay {
    model: Palette,
    focus: FocusHandle,
    /// The query field, which edits the text the model filters by.
    line: Entity<Line>,
    _line_sub: Subscription,
    target: Option<SessionKey>,
    generation: u64,
}

pub struct Shell {
    km: Rc<Keymap>,
    theme: Theme,
    opts: AgentOptions,
    tabs: Vec<Tab>,
    active: usize,
    /// The session entities, by key. An entry is dropped when no tab shows its session (or the floating panel does):
    /// that detaches it.
    sessions: BTreeMap<SessionKey, Entity<SessionView>>,
    /// Each session's subscriptions (its changes and its events), dropped with it.
    session_subs: BTreeMap<SessionKey, Vec<Subscription>>,
    /// When each session's request came, for the jump to the oldest (`next_request`).
    waiting: BTreeMap<SessionKey, Instant>,
    /// The entities of the views that are not sessions, one per kind.
    views: Vec<Held>,
    next_key: u64,
    focus: FocusHandle,
    /// A message for the status bar, until the next action.
    note: Option<String>,
    palette: Option<Overlay>,
    palette_generation: u64,
    /// The session the floating panel shows.
    float: Option<SessionKey>,
    /// The panel's session has had a request since it was opened: once it has none, the panel closes itself.
    float_saw_request: bool,
    notifier: Notifier,
    /// The clicks on posted notifications, until `listen` takes them.
    clicks: Option<UnboundedReceiver<SessionKey>>,
    /// Sessions with an event the window did not show since they were last shown: the `Unread` badge.
    unread: BTreeSet<SessionKey>,
    /// The agent list: the last poll's rows, and the observers of the listed agents no tile shows.
    roster: Roster,
    /// Rows a scene shows in place of the roster's.
    fixed_rows: Option<Listing>,
    watch: Entity<Watch>,
    _watch: Subscription,
    /// The connections to the hosts' processes (`mu host --stdio`), by host name; started on first use.
    hosts: BTreeMap<String, HostConn>,
    /// The sessions the list opened, by the row they were opened on (a remote row has no agent id here).
    opened: BTreeMap<SessionKey, String>,
    /// The notifications of the observers name a session by key, and an agent with no tile has none: one is made
    /// for each such agent, the first time it notifies.
    watch_keys: BTreeMap<String, SessionKey>,
    /// `[sessions] sources`, which each poll reads.
    sources: Vec<Vec<String>>,
    polling: bool,
    activation: Option<Subscription>,
    /// The setup flows (gui-wireframes 7c), and the panel's focus, which takes the keys while it is open.
    setup: Setup,
    setup_focus: FocusHandle,
    /// The session whose host the setup flow calls; its tile shows the flow's notices.
    setup_key: Option<SessionKey>,
    /// The agent's web search call, waiting on the setup flow it asked for.
    web_reply: Option<tokio::sync::oneshot::Sender<bool>>,
    /// The hosts whose startup offers were asked for (once per start), and the offers waiting to show.
    offered: BTreeSet<String>,
    offers: VecDeque<(SessionKey, String, setup::Offer)>,
    /// The saved layouts as the app last knew them: read before the window existed, and replaced by each save.
    layouts: Layouts,
    /// The divider under the pointer's button, while it is dragged.
    drag: Option<Drag>,
    /// The setup panel's text field when the screen has one that is not a secret.
    setup_line: Option<Entity<Line>>,
    _setup_line_sub: Option<Subscription>,
}

/// A split being resized: its place in the tile tree, its direction, and its bounds as the last frame drew them.
struct Drag {
    path: Vec<bool>,
    axis: Axis,
    bounds: Rc<Cell<Bounds<Pixels>>>,
}

impl Focusable for Shell {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Shell {
    /// A shell with no tab yet: `new_tab` opens the first one.
    pub fn new(km: Rc<Keymap>, theme: Theme, opts: AgentOptions, layouts: Layouts, cx: &mut Context<Self>) -> Self {
        let (clicks_tx, clicks) = unbounded_channel();
        let setup = Setup::new(km.clone());
        let notify_switches = opts.notify;
        let watch = cx.new(|_| Watch::new(notify_switches));
        let _watch = cx.subscribe(&watch, |this, _, ev: &WatchEvent, cx| this.on_watch(ev, cx));
        Self {
            km,
            theme,
            opts,
            tabs: Vec::new(),
            active: 0,
            sessions: BTreeMap::new(),
            session_subs: BTreeMap::new(),
            waiting: BTreeMap::new(),
            views: Vec::new(),
            next_key: 0,
            focus: cx.focus_handle(),
            note: None,
            palette: None,
            palette_generation: 0,
            float: None,
            float_saw_request: false,
            notifier: Notifier::new(notify_switches, Box::new(notify::Os), clicks_tx),
            clicks: Some(clicks),
            unread: BTreeSet::new(),
            roster: Roster::default(),
            fixed_rows: None,
            watch,
            _watch,
            hosts: BTreeMap::new(),
            opened: BTreeMap::new(),
            watch_keys: BTreeMap::new(),
            sources: Vec::new(),
            polling: false,
            activation: None,
            setup,
            setup_focus: cx.focus_handle(),
            setup_key: None,
            web_reply: None,
            offered: BTreeSet::new(),
            offers: VecDeque::new(),
            layouts,
            drag: None,
            setup_line: None,
            _setup_line_sub: None,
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
        let scene_km = km.clone();
        let opts = AgentOptions {
            show_thinking: true,
            smooth: false,
            fold: Fold::Folded,
            notify: MuNotify::default(),
            draft: DraftSettings::default(),
        };
        let watch = cx.new(|_| Watch::new(opts.notify));
        let _watch = cx.subscribe(&watch, |this, _, ev: &WatchEvent, cx| this.on_watch(ev, cx));
        let mut s = Self {
            km,
            theme,
            opts,
            tabs,
            active: 0,
            sessions,
            session_subs: BTreeMap::new(),
            waiting: BTreeMap::new(),
            views: Vec::new(),
            next_key,
            focus: cx.focus_handle(),
            note: None,
            palette: None,
            palette_generation: 0,
            float: None,
            float_saw_request: false,
            notifier: Notifier::quiet(),
            clicks: None,
            unread: BTreeSet::new(),
            roster: Roster::default(),
            fixed_rows: None,
            watch,
            _watch,
            hosts: BTreeMap::new(),
            opened: BTreeMap::new(),
            watch_keys: BTreeMap::new(),
            sources: Vec::new(),
            polling: false,
            activation: None,
            setup: Setup::new(scene_km),
            setup_focus: cx.focus_handle(),
            setup_key: None,
            web_reply: None,
            offered: BTreeSet::new(),
            offers: VecDeque::new(),
            layouts: Layouts::empty(),
            drag: None,
            setup_line: None,
            _setup_line_sub: None,
        };
        s.after_change(window, cx);
        s
    }

    /// Opens a tab with a new session, started as a new agent.
    pub fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.new_draft(window, cx);
        self.tabs.push(Tab::new(ViewKind::Session(key)));
        self.active = self.tabs.len() - 1;
        self.after_change(window, cx);
    }

    /// A session with no agent: a draft, which shows its settings and starts an agent at its first message. It needs
    /// no session and no bridge, and closing it costs nothing.
    fn new_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) -> SessionKey {
        let key = self.new_session(window, cx);
        let host = self.local_host(window, cx);
        let settings = self.opts.draft.clone();
        if let Some(view) = self.sessions.get(&key).cloned() {
            view.update(cx, |v, cx| v.make_draft(settings, Some(host), window, cx));
        }
        key
    }

    /// This machine's host process, started on first use: its proxy answers host calls with no session behind
    /// them, and what it pushes goes to the setup flow.
    pub fn local_host(&mut self, window: &mut Window, cx: &mut Context<Self>) -> HostProxy {
        let name = mu_common::host::name();
        if let Some(conn) = self.hosts.get(&name) {
            return conn.proxy.clone();
        }
        match HostConn::local(&launch::mu_binary()) {
            Ok((conn, mut output)) => {
                let proxy = conn.proxy.clone();
                self.hosts.insert(name.clone(), conn);
                cx.spawn_in(window, async move |this, cx| {
                    while let Some(out) = output.recv().await {
                        let name = name.clone();
                        let alive = this.update_in(cx, |this, window, cx| this.on_host_out(&name, out, window, cx));
                        if alive.is_err() {
                            break;
                        }
                    }
                })
                .detach();
                proxy
            }
            Err(e) => {
                // A proxy whose thread is gone answers every call with an error, which the caller shows.
                self.note = Some(format!("cannot start the host process: {e}"));
                HostProxy::new(unbounded_channel().0)
            }
        }
    }

    /// What a host connection reported: its state, or a value it pushed for a setup flow.
    fn on_host_out(&mut self, name: &str, out: HostOut, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(conn) = self.hosts.get_mut(name) {
            conn.on_out(&out);
        }
        match out {
            HostOut::Pushed(p) => {
                let acts = self.setup.pushed(Pushed { name: p.name, data: p.data });
                self.run_setup(acts, window, cx);
            }
            HostOut::Lost { why, retry } => {
                self.note = Some(format!(
                    "the host process of {name} is not reachable ({why}); trying again in {} s",
                    retry.as_secs()
                ));
                cx.notify();
            }
            HostOut::Notice(text) => {
                self.note = Some(format!("{name}: {text}"));
                cx.notify();
            }
            HostOut::Connected(_) => cx.notify(),
        }
    }

    /// A draft's first message: starts an agent in the background and attaches the tile to it. A failure puts the
    /// message back in the composer and says why in the dock.
    fn start_draft(
        &mut self,
        key: SessionKey,
        start: launch::AgentStart,
        cwd: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mu = launch::mu_binary();
        cx.spawn_in(window, async move |this, cx| {
            // The agent is recorded as this app's before the tile attaches, so that quitting stops it whatever
            // happens next; a start that cannot be recorded is stopped.
            let started = guard::spawn(cx.background_executor(), move || {
                let id = launch::start_agent(&mu, &cwd, &start)?;
                let file = Started::path();
                if let Err(e) = Started::add(&file, &id) {
                    // Best effort: the start is reported as failed either way, and a stop that fails leaves what
                    // `mu agent list` shows as an orphan.
                    let _ = launch::stop_agent(&mu, &id);
                    return Err(format!("cannot record the agent in {}: {e}", file.display()));
                }
                Ok((id, mu))
            })
            .await;
            let _ = this.update_in(cx, |this, window, cx| match started {
                Ok((id, mu)) => this.attach(key, id, true, &mu, window, cx),
                Err(why) => {
                    if let Some(view) = this.sessions.get(&key).cloned() {
                        view.update(cx, |v, cx| v.start_failed_draft(why, window, cx));
                    }
                }
            });
        })
        .detach();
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

    /// The agent `id` in the focused tile (a row of the palette or the agent list).
    pub fn show_agent(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.attach_agent(id, window, cx);
        self.put_focused(ViewKind::Session(key));
        self.after_change(window, cx);
    }

    fn new_session(&mut self, window: &mut Window, cx: &mut Context<Self>) -> SessionKey {
        let key = SessionKey(self.next_key);
        self.next_key += 1;
        let agent = AgentView::new(self.opts.show_thinking, self.opts.smooth)
            .with_fold(self.opts.fold)
            .with_retention(Retention::Window { cap: mu_front::limits::WINDOW_CAP_BYTES })
            .with_notify(self.opts.notify);
        let (km, t) = (self.km.clone(), self.theme.clone());
        let view = cx.new(|cx| SessionView::new(agent, km, t, window, cx));
        let changed = cx.observe_in(&view, window, move |this, _, window, cx| this.on_session_changed(key, window, cx));
        let event = cx.subscribe_in(&view, window, move |this, _, ev: &SessionEvent, window, cx| {
            this.on_session_event(key, ev, window, cx)
        });
        self.session_subs.insert(key, vec![changed, event]);
        self.sessions.insert(key, view);
        key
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
        let link = launch::link_to(mu, &id);
        let role = if started { Role::Control } else { Role::Observe };
        if !self.attach_link(key, Some(id.clone()), link, role, window, cx) && started {
            // No tile will ever show this agent: it is stopped and forgotten, not left running.
            let mu = mu.to_path_buf();
            guard::spawn(cx.background_executor(), move || {
                if launch::stop_agent(&mu, &id).is_ok() {
                    // Best effort: an id left in the file names an agent that is stopped, which quitting finds
                    // nothing to stop.
                    let _ = Started::remove(&Started::path(), &id);
                }
            })
            .detach();
        }
    }

    /// Starts the session's thread on `link`, in `role`. `id` is the agent's id, when the link names one.
    fn attach_link(
        &mut self,
        key: SessionKey,
        id: Option<String>,
        link: Link,
        role: Role,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match Session::start_as(link, role) {
            Ok(session) => {
                if let Some(view) = self.sessions.get(&key).cloned() {
                    view.update(cx, |v, cx| {
                        if let Some(id) = id {
                            v.set_agent_id(id);
                        }
                        v.attach(session, window, cx);
                    });
                }
                true
            }
            Err(e) => {
                self.failed(key, format!("cannot start the session's thread: {e}"), window, cx);
                false
            }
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

    /// The session that takes the keys: the palette has them when open, then the floating panel's session, then the
    /// focused session.
    fn shown_session(&self) -> Option<SessionKey> {
        if self.palette.is_some() || self.setup.open() {
            None
        } else if self.float.is_some() {
            self.float
        } else {
            self.focused_session()
        }
    }

    /// What the tile views and the sessions are told after anything changed: the dropped entities go, the new ones
    /// are made, and each view learns whether it has the focus.
    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.release();
        self.ensure_views(window, cx);
        let visible = self.visible_sessions();
        self.unread.retain(|k| !visible.contains(k));
        let shown = self.shown_session();
        // The floating panel leaves the tiles as they are; the scrim dims them.
        let dim_others = shown.is_some() && self.float.is_none();
        for (key, view) in &self.sessions {
            let on = Some(*key) == shown;
            let dimmed = dim_others && !on;
            let shown = visible.contains(key);
            view.update(cx, |v, cx| {
                v.set_visible(shown, window, cx);
                v.set_tile(on, dimmed, window, cx)
            });
        }
        self.sync_views(window, cx);
        self.push_listing(cx);
        self.focus_now(window, cx);
    }

    /// The sessions no tab shows are dropped, which detaches them, except the floating panel's session.
    fn release(&mut self) {
        let mut live: BTreeSet<SessionKey> =
            self.tabs.iter().flat_map(|t| t.views()).filter_map(ViewKind::session).collect();
        live.extend(self.float);
        if self.setup_key.is_some_and(|k| !live.contains(&k)) {
            self.setup_key = None;
            self.setup = Setup::new(self.km.clone());
        }
        self.sessions.retain(|k, _| live.contains(k));
        self.session_subs.retain(|k, _| live.contains(k));
        self.waiting.retain(|k, _| live.contains(k));
        self.opened.retain(|k, _| live.contains(k));
        self.unread.retain(|k| live.contains(k));
        if self.float.is_some_and(|k| !live.contains(&k)) {
            self.float = None;
        }
        let views: Vec<ViewKind> = self.tabs.iter().flat_map(|t| t.views()).cloned().collect();
        self.views.retain(|h| views.contains(&h.kind));
    }

    /// Makes an entity for each view a tab shows that has none yet.
    fn ensure_views(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let kinds: Vec<ViewKind> =
            self.tabs.iter().flat_map(|t| t.views()).filter(|k| k.has_entity()).cloned().collect();
        for kind in kinds {
            if self.views.iter().any(|h| h.kind == kind) {
                continue;
            }
            let t = self.theme.clone();
            let view = cx.new(|cx| TileView::new(kind.clone(), t, cx));
            let sub = cx
                .subscribe_in(&view, window, |this, _, ev: &TileEvent, window, cx| this.on_tile_event(ev, window, cx));
            self.views.push(Held { kind, view, _sub: sub });
        }
    }

    /// Tells each view its session, its focus and whether it is a tile.
    fn sync_views(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else { return };
        let focused = if self.palette.is_some() || self.float.is_some() || self.setup.open() {
            None
        } else {
            tab.focused_view().cloned()
        };
        let tiles: Vec<ViewKind> = tab.tiles.values().cloned().collect();
        for h in &self.views {
            let is_focused = focused.as_ref() == Some(&h.kind);
            let session = h.kind.session().and_then(|k| self.sessions.get(&k).cloned());
            let wide = tiles.contains(&h.kind);
            let dimmed = focused.is_some() && !is_focused;
            h.view.update(cx, |v, cx| v.sync(session, is_focused, dimmed, wide, window, cx));
        }
    }

    /// The keyboard goes where the focus is: the palette's field, the focused tile's view (the jobs view), or the
    /// shell's own keys when no session has them.
    fn focus_now(&self, window: &mut Window, cx: &mut Context<Self>) {
        // A field inside a handle holds the keys the handle's view takes: the focus stays there.
        if let Some(p) = &self.palette {
            if !p.focus.contains_focused(window, cx) {
                window.focus(&p.line.read(cx).focus_handle(cx), cx);
            }
            return;
        }
        if self.setup.open() {
            if !self.setup_focus.contains_focused(window, cx) {
                window.focus(&self.setup_focus, cx);
            }
            return;
        }
        if self.float.is_some() {
            return;
        }
        let Some(tab) = self.tabs.get(self.active) else { return };
        let focused = tab.focused_view().cloned();
        let jobs = focused.filter(|k| matches!(k, ViewKind::Jobs { .. } | ViewKind::Agents));
        if let Some(h) = jobs.and_then(|k| self.views.iter().find(|h| h.kind == k)) {
            let handle = h.view.read(cx).focus.clone();
            if !handle.contains_focused(window, cx) {
                window.focus(&handle, cx);
            }
            return;
        }
        if self.shown_session().is_none() && !self.focus.is_focused(window) {
            window.focus(&self.focus, cx);
        }
    }

    /// Nothing has the keys (no focus, or only the shell's own handle, as after a click on blank space): the shown
    /// session's composer takes them, else the view the focus belongs to.
    pub fn focus_default(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let idle = window.focused(cx).is_none_or(|h| h == self.focus);
        if !idle {
            return;
        }
        match self.shown_session().and_then(|k| self.sessions.get(&k).cloned()) {
            Some(view) => view.update(cx, |v, cx| v.ensure_focus(window, cx)),
            None => self.focus_now(window, cx),
        }
    }

    /// After anything changed: the views and the focus follow it, and the window redraws.
    fn after_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh(window, cx);
        cx.notify();
    }

    /// A session changed: its request, if it waits, is timed for the jump; the panel closes once its request is
    /// answered; and the views follow.
    fn on_session_changed(&mut self, key: SessionKey, window: &mut Window, cx: &mut Context<Self>) {
        let needs = self.sessions.get(&key).is_some_and(|v| v.read(cx).needs_you());
        match (needs, self.waiting.contains_key(&key)) {
            (true, false) => {
                self.waiting.insert(key, Instant::now());
            }
            (false, true) => {
                self.waiting.remove(&key);
            }
            _ => {}
        }
        if self.float == Some(key) {
            if needs {
                self.float_saw_request = true;
            } else if self.float_saw_request {
                self.float = None;
                self.float_saw_request = false;
            }
        }
        self.refresh(window, cx);
        cx.notify();
    }

    /// What a session asks of the window: a list for the palette, or a native attach.
    fn on_session_event(&mut self, key: SessionKey, ev: &SessionEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            SessionEvent::StartAgent { start, cwd } => self.start_draft(key, start.clone(), cwd.clone(), window, cx),
            SessionEvent::Picker { kind, items } => {
                self.open_palette(Mode::Narrow(*kind), items.clone(), Some(key), window, cx);
            }
            SessionEvent::Attach(command) => self.attach_command(command.clone(), window, cx),
            SessionEvent::Notify { kind, detail } => self.on_notify(key, *kind, detail, window, cx),
            SessionEvent::Setup(start) => self.start_setup(key, *start, None, window, cx),
            SessionEvent::WebSetup(reply) => {
                // Another call waiting on a flow is told no: one flow runs at a time.
                self.web_done(false);
                self.web_reply = reply.take();
                self.start_setup(key, setup::Start::Web, None, window, cx);
            }
            SessionEvent::Connected => self.connected_session(key, window, cx),
            SessionEvent::CloseTile => self.close_session_tile(key, window, cx),
            SessionEvent::StopAgent => self.stop_session_agent(key, window, cx),
            SessionEvent::Reattach => self.reattach(key, window, cx),
            SessionEvent::OpenView(name) => {
                self.open_view(name, Some(key));
                self.after_change(window, cx);
            }
            SessionEvent::HostFileWritten(path) => {
                for held in &self.views {
                    held.view.update(cx, |v, cx| v.file_written(path, window, cx));
                }
            }
            SessionEvent::OpenBlock(block) => {
                let kind = ViewKind::ToolOutput { session: key, block: *block };
                if self.tab_mut().split(Some(Axis::Row), kind).is_none() {
                    self.note = Some("no tile is focused to open the block beside".into());
                }
                self.after_change(window, cx);
            }
            SessionEvent::Pushed(p) => {
                let acts = self.setup.pushed(Pushed { name: p.name.clone(), data: p.data.clone() });
                self.run_setup(acts, window, cx);
            }
        }
    }

    /// `/login`, `/web` or `/mcp add` typed or picked in a session: its flow opens in the floating panel, and the
    /// session's host is the one it calls.
    /// `item` is the label of the row the flow opens on (Settings' per-item rows).
    fn start_setup(
        &mut self,
        key: SessionKey,
        start: setup::Start,
        item: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((host, cwd, mode)) = self.sessions.get(&key).map(|v| {
            let v = v.read(cx);
            (v.host_name().to_string(), v.cwd().to_path_buf(), v.agent().status.mode.clone())
        }) else {
            self.note = Some("the session this was asked in is closed, so nothing was started".into());
            self.web_done(false);
            cx.notify();
            return;
        };
        if host == mu_common::host::name() {
            // Its calls go to the host process, which a flow on this machine needs started.
            self.local_host(window, cx);
        }
        self.setup_key = Some(key);
        self.setup.theme_is(self.theme.name);
        self.setup.mode_is(mode);
        let acts = self.setup.start_at(start, Some(host), &cwd, item);
        self.run_setup(acts, window, cx);
    }

    /// Settings wrote the config: the window takes its theme and its keys now, as `/theme` does, not at the next start.
    pub fn apply_config(&mut self, cfg: &Configs, window: &mut Window, cx: &mut Context<Self>) {
        self.apply_theme(&cfg.mu.theme.source, window, cx);
        // The warnings (an unknown action, a clash) are Settings' own to show: its Keys pane lists them.
        let _ = crate::keys::install(cx, &cfg.mu.keys);
        let km = Rc::new(Keymap::build(&cfg.mu.keys).0);
        self.km = km.clone();
        self.setup.keys_are(km.clone());
        for s in self.sessions.values() {
            s.update(cx, |s, cx| s.set_keymap(km.clone(), cx));
        }
        self.after_change(window, cx);
    }

    /// The window shows the palette `name` (`/theme`'s preview, its choice, or Esc's restore): the shell, the sessions
    /// and the views draw with it, and the text engine takes its colours.
    fn apply_theme(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = crate::theme::palette_names().iter().position(|n| *n == name) else { return };
        let t = Theme::build(i);
        if t.name == self.theme.name {
            return;
        }
        crate::views::composer::input::sync_theme(&t, cx);
        for s in self.sessions.values() {
            s.update(cx, |s, cx| s.set_theme(t.clone(), cx));
        }
        for h in &self.views {
            h.view.update(cx, |v, cx| v.set_theme(t.clone(), cx));
        }
        let lines = self.palette.iter().map(|p| p.line.clone()).chain(self.setup_line.clone());
        for line in lines {
            line.update(cx, |l, cx| l.set_theme(t.clone(), cx));
        }
        self.theme = t;
        self.after_change(window, cx);
    }

    /// The setup panel's text field follows its screen: made when a screen has a plain field, dropped when it has
    /// none, and told the text when the flow changes it (a field emptied after a paste).
    fn sync_setup_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match (self.setup.plain_field(), self.setup_line.clone()) {
            (Some((placeholder, text)), None) => {
                let t = self.theme.clone();
                let line = cx.new(|cx| Line::new(&t, &placeholder, &text, window, cx));
                self._setup_line_sub = Some(cx.subscribe_in(&line, window, |this, _, ev: &LineEvent, window, cx| {
                    match ev {
                        LineEvent::Changed(text) => this.setup.set_text(text),
                        LineEvent::Enter => {
                            let acts = this.setup.choose(None);
                            this.run_setup(acts, window, cx);
                        }
                    }
                    cx.notify();
                }));
                line.update(cx, |l, cx| l.focus(window, cx));
                self.setup_line = Some(line);
            }
            (Some((_, text)), Some(line)) => {
                if line.read(cx).text(cx) != text {
                    line.update(cx, |l, cx| l.set_text(&text, window, cx));
                }
            }
            (None, Some(_)) => {
                self.setup_line = None;
                self._setup_line_sub = None;
                if self.setup.open() {
                    window.focus(&self.setup_focus, cx);
                }
            }
            (None, None) => {}
        }
    }

    /// Carries out what the setup driver asked: a call on the session's bridge, lines in its transcript, the
    /// browser, the composer's bullets, the agent's refreshes. Then the panel and the focus follow the driver.
    fn run_setup(&mut self, acts: Vec<Act>, window: &mut Window, cx: &mut Context<Self>) {
        self.run_setup_acts(acts, window, cx);
        self.sync_setup_line(window, cx);
    }

    fn run_setup_acts(&mut self, acts: Vec<Act>, window: &mut Window, cx: &mut Context<Self>) {
        for act in acts {
            let view = self.setup_view();
            match act {
                Act::Call { tag, name, args } => self.setup_call(tag, name, args, window, cx),
                Act::Say(text) => {
                    if let Some(v) = view {
                        v.update(cx, |s, _| s.say(&text));
                    }
                }
                Act::Fail(text) => {
                    if let Some(v) = view {
                        v.update(cx, |s, _| s.error(&text));
                    }
                }
                Act::Open { url, refused } => {
                    if !setup::open_link(&url, cx)
                        && let Some(v) = view
                    {
                        v.update(cx, |s, _| s.say(&refused));
                    }
                }
                Act::Mask(on) => {
                    if let Some(v) = view {
                        v.update(cx, |s, cx| s.set_masked(on, window, cx));
                    }
                }
                Act::RefreshModel => {
                    // A draft has no agent whose model could change.
                    if let Some(v) = view.filter(|v| !v.read(cx).is_draft()) {
                        v.update(cx, |s, _| {
                            s.command(Command::RefreshModel);
                        });
                    }
                }
                Act::RefreshTools => {
                    if let Some(v) = view.filter(|v| !v.read(cx).is_draft()) {
                        v.update(cx, |s, _| {
                            s.command(Command::RefreshTools);
                        });
                    }
                }
                Act::RefreshCommands => {
                    if let Some(v) = view {
                        v.update(cx, |s, cx| s.refresh_commands(window, cx));
                    }
                }
                Act::OpenMemory(path) => {
                    let Some(session) = self.setup_key else { continue };
                    // The editor opens beside the session, in a tile of its own.
                    let kind = ViewKind::Memory { session, file: Some(path) };
                    if self.tab_mut().split(None, kind).is_none() {
                        self.note = Some("no tile is focused to open the memory file beside".into());
                    }
                }
                Act::SetModel(model) => {
                    if let Some(v) = view {
                        v.update(cx, |s, _| {
                            s.command(Command::SetModel(model));
                        });
                    }
                }
                Act::Theme(name) => self.apply_theme(name, window, cx),
                Act::WebDone(ready) => self.web_done(ready),
                Act::SaveTheme(name) => {
                    if let Some(v) = view {
                        let saved = mu_base::config::save_theme_source(name);
                        v.update(cx, |s, _| match saved {
                            Ok(()) => s.say(&format!("theme {name}, saved to config.toml")),
                            Err(e) => s.error(&format!("theme {name} is on for this session, but not saved: {e}")),
                        });
                    }
                }
                Act::Confirm { title, detail, ok } => {
                    let buttons = [PromptButton::ok(ok), PromptButton::cancel("Cancel")];
                    let answer = window.prompt(PromptLevel::Warning, &title, Some(&detail), &buttons, cx);
                    cx.spawn_in(window, async move |this, cx| {
                        let yes = matches!(answer.await, Ok(0));
                        let _ = this.update_in(cx, |s, window, cx| {
                            let acts = s.setup.confirmed(yes);
                            s.run_setup(acts, window, cx);
                        });
                    })
                    .detach();
                }
            }
        }
        if !self.setup.open() {
            self.setup_key = None;
            // A flow closed some other way leaves the waiting call told no.
            self.web_done(false);
            self.show_offers(window, cx);
        }
        self.after_change(window, cx);
    }

    /// The web search setup an agent's call waits on ended: the call is answered.
    fn web_done(&mut self, ready: bool) {
        if let Some(reply) = self.web_reply.take() {
            // The agent's call has gone (its turn was aborted) when this fails.
            let _ = reply.send(ready);
        }
    }

    /// A session's host answered its first connection: its startup offers are asked for, once per host and start.
    fn connected_session(&mut self, key: SessionKey, window: &mut Window, cx: &mut Context<Self>) {
        let Some((name, host)) =
            self.sessions.get(&key).map(|v| (v.read(cx).host_name().to_string(), v.read(cx).host()))
        else {
            return;
        };
        let Some(host) = host else { return };
        if !self.offered.insert(name.clone()) {
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            let reply = host.call(startup::STARTUP, serde_json::Value::Null).await;
            let _ = this.update_in(cx, |s, window, cx| {
                if let Ok(start) = decode::<Startup>(reply) {
                    s.queue_offers(key, name, start, window, cx);
                }
            });
        })
        .detach();
    }

    fn queue_offers(
        &mut self,
        key: SessionKey,
        host: String,
        start: Startup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let import: Vec<ImportOffer> = start.import_offer.into_iter().chain(start.pi_import_offer).collect();
        if !import.is_empty() {
            self.offers.push_back((key, host.clone(), setup::Offer::Import(import)));
        }
        if !start.untrusted_mcp.is_empty() {
            self.offers.push_back((key, host, setup::Offer::Trust(start.untrusted_mcp)));
        }
        self.show_offers(window, cx);
    }

    /// The next startup offer shows when no panel does, over the session that was offered it.
    fn show_offers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.setup.open() {
            return;
        }
        if let Some((key, host, offer)) = self.offers.pop_front() {
            self.setup_key = Some(key);
            self.setup.show_offer(host, offer);
            self.after_change(window, cx);
        }
    }

    /// The host call of the setup driver, made on the session's bridge; its answer comes back to the driver.
    fn setup_call(
        &mut self,
        tag: Tag,
        name: &'static str,
        args: serde_json::Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let host = self.setup_host(cx);
        let Some(host) = host else {
            let acts = self.setup.reply(tag, Err("not connected to the agent yet".into()));
            return self.run_setup(acts, window, cx);
        };
        cx.spawn_in(window, async move |this, cx| {
            let reply = host.call(name, args).await;
            let _ = this.update_in(cx, |s, window, cx| {
                let acts = s.setup.reply(tag, reply);
                s.run_setup(acts, window, cx);
            });
        })
        .detach();
    }

    fn setup_view(&self) -> Option<Entity<SessionView>> {
        self.setup_key.and_then(|k| self.sessions.get(&k).cloned())
    }

    /// The panel's keys: its context's actions (`select`, `wizard`, `editor`), and typed text for its field.
    fn setup_action(&mut self, run: &Run, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(run.ctx, "select" | "wizard" | "editor") {
            cx.propagate();
            return;
        }
        let acts = match run.name {
            "cancel" => self.setup.cancel(),
            "choose" | "submit" => self.setup.choose(None),
            "move_up" | "prev" => self.setup.step(-1),
            "move_down" | "next" => self.setup.step(1),
            _ => {
                cx.propagate();
                return;
            }
        };
        cx.stop_propagation();
        self.run_setup(acts, window, cx);
    }

    /// Typed text and Backspace go to the panel's field; the panel keeps the keys while it is open.
    fn setup_typed(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A screen with a live field edits its own text.
        if self.setup_line.is_some() {
            return;
        }
        let ks = &ev.keystroke;
        let m = &ks.modifiers;
        let paste = (ks.key == "v" && (m.platform || m.control)) || (ks.key == "insert" && m.shift);
        let acts = if !self.setup.has_field() && (paste || ks.key == "backspace" || m.control) {
            return;
        } else if paste {
            // A secret is one line: what a paste brings of line breaks and control characters is dropped.
            let text = cx.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default();
            let text: String = text.chars().filter(|c| !c.is_control()).collect();
            self.setup.type_text(Some(&text))
        } else if ks.key == "backspace" && (m.platform || m.control) || ks.key == "u" && m.control {
            self.setup.delete(Delete::Line)
        } else if ks.key == "backspace" && m.alt || ks.key == "w" && m.control {
            self.setup.delete(Delete::Word)
        } else if ks.key == "backspace" {
            self.setup.type_text(None)
        } else if let Some(text) = typed(ks) {
            self.setup.type_text(Some(text))
        } else {
            return;
        };
        cx.stop_propagation();
        self.run_setup(acts, window, cx);
        cx.notify();
    }

    /// A session's notice: it is marked unread when the window does not show the session, and the notifier posts it
    /// when the rules allow.
    fn on_notify(
        &mut self,
        key: SessionKey,
        kind: NotifyKind,
        detail: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self.sessions.get(&key) else { return };
        let (title, host, catching_up) = {
            let v = view.read(cx);
            (v.title(), v.host_name().to_string(), v.catching_up())
        };
        let visible = self.visible_sessions().contains(&key);
        if !visible {
            self.unread.insert(key);
        }
        let seen = Seen { focused: window.is_window_active(), visible, catching_up };
        self.notifier.handle(key, &Event { kind, title, host, detail: detail.to_string() }, seen);
        cx.notify();
    }

    /// The sessions the window shows: the active tab's session tiles, and the floating panel's session.
    fn visible_sessions(&self) -> Vec<SessionKey> {
        let mut shown: Vec<SessionKey> = self.tabs.get(self.active).map_or_else(Vec::new, |t| {
            t.tiles
                .values()
                .filter_map(|k| match k {
                    ViewKind::Session(s) => Some(*s),
                    _ => None,
                })
                .collect()
        });
        shown.extend(self.float);
        shown
    }

    /// The mark a session's row or tab shows: `Waiting` while a request waits on the user, else `Unread`.
    #[cfg(test)]
    pub fn badge(&self, key: SessionKey, cx: &App) -> notify::Badge {
        let needs = self.sessions.get(&key).is_some_and(|v| v.read(cx).needs_you());
        notify::badge(needs, self.unread.contains(&key))
    }

    /// Reads the clicks on the notifications, and focuses their sessions. Called once, with the window.
    pub fn listen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut clicks) = self.clicks.take() else { return };
        cx.spawn_in(window, async move |this, cx| {
            while let Some(key) = clicks.recv().await {
                if this.update_in(cx, |s, window, cx| s.focus_session(key, window, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Focuses a session that a notification is about. Its tile and tab come forward when a tile shows it. Otherwise
    /// the floating panel opens over the window with it: the waiting dialog, when a request waits.
    pub fn focus_session(&mut self, key: SessionKey, window: &mut Window, cx: &mut Context<Self>) {
        if !self.sessions.contains_key(&key) {
            return;
        }
        window.activate_window();
        let tile = self
            .tabs
            .iter()
            .enumerate()
            .find_map(|(i, t)| t.tiles.iter().find(|(_, k)| **k == ViewKind::Session(key)).map(|(id, _)| (i, *id)));
        match tile {
            Some((i, id)) => {
                self.active = i;
                self.tabs[i].set_focus(Focus::Tile(id));
                self.float = None;
                self.float_saw_request = false;
            }
            None => {
                let needs = self.sessions.get(&key).is_some_and(|v| v.read(cx).needs_you());
                self.float = Some(key);
                self.float_saw_request = needs;
            }
        }
        self.after_change(window, cx);
    }

    /// `mu --attach COMMAND` as a session tile in the focused tile: the link is the command itself.
    fn attach_command(&mut self, command: String, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.new_session(window, cx);
        self.attach_link(key, None, Link::new(command, None), Role::Observe, window, cx);
        self.put_focused(ViewKind::Session(key));
        self.after_change(window, cx);
    }

    // ------------------------------------------------------------------ the agent list

    /// The session sources `[sessions] sources` names: each poll reads their rows. Call it before `start_polling`.
    pub fn set_sources(&mut self, sources: Vec<Vec<String>>) {
        self.sources = sources;
    }

    /// How many followers the app holds, and what the one of agent `id` has seen (the tests).
    #[cfg(test)]
    pub(crate) fn followers(&self, id: &str, cx: &App) -> (usize, Option<watch::AgentStatus>) {
        let w = self.watch.read(cx);
        (w.len(), w.status(id))
    }

    /// The setup panel is open (the tests).
    #[cfg(test)]
    pub(crate) fn setup_open(&self) -> bool {
        self.setup.open()
    }

    /// The setup panel shows its first screen, not the wait for the host's answer (the tests).
    #[cfg(test)]
    pub(crate) fn setup_loaded(&self) -> bool {
        self.setup.panel().is_some_and(|p| !matches!(p, crate::views::setup::Panel::Loading(_)))
    }

    /// The setup panel's live text field exists, and what it holds (the tests).
    #[cfg(test)]
    pub(crate) fn setup_line_text(&self, cx: &App) -> Option<String> {
        self.setup_line.as_ref().map(|l| l.read(cx).text(cx))
    }

    /// The labels of the rows the setup panel lists (the tests).
    #[cfg(test)]
    pub(crate) fn setup_rows(&self) -> Vec<String> {
        match self.setup.panel() {
            Some(crate::views::setup::Panel::List(l)) => l.rows.into_iter().map(|r| r.label).collect(),
            _ => Vec::new(),
        }
    }

    /// The text the setup flow has for its field (the tests).
    #[cfg(test)]
    pub(crate) fn setup_plain_text(&self) -> Option<String> {
        self.setup.plain_field().map(|(_, t)| t)
    }

    /// How many tabs the window has (the tests).
    #[cfg(test)]
    pub(crate) fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    /// The agent list's view, when a tab shows it (the tests).
    #[cfg(test)]
    pub(crate) fn agent_list(&self) -> Option<Entity<crate::tile_views::TileView>> {
        self.views.iter().find(|h| h.kind == ViewKind::Agents).map(|h| h.view.clone())
    }

    /// The sessions the shell holds, for the tests.
    #[cfg(test)]
    pub(crate) fn session_views(&self) -> Vec<Entity<SessionView>> {
        self.sessions.values().cloned().collect()
    }

    /// Shows the agent list in the active tab's left bar, beside its session (the first window's layout).
    pub fn show_agent_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tab_mut().toggle_bar(Side::Left, ViewKind::Agents);
        self.after_change(window, cx);
    }

    /// Starts the list's polls: `mu agent list` and the session sources, every `POLL` and on each activation of the
    /// window. A poll runs off the UI thread, and none starts while another runs.
    pub fn start_polling(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.activation = Some(cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.poll(window, cx);
                this.focus_default(window, cx);
            }
        }));
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                if this.update_in(cx, |this, window, cx| this.poll(window, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        self.poll(window, cx);
    }

    /// Starts a poll, unless one runs. Its result comes back to `polled`.
    fn poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.polling {
            return;
        }
        self.polling = true;
        let mu = launch::mu_binary();
        let sources = self.sources.clone();
        cx.spawn_in(window, async move |this, cx| {
            let polled = guard::spawn(cx.background_executor(), move || fetch(&mu, &sources)).await;
            let _ = this.update_in(cx, |this, window, cx| this.polled(polled, window, cx));
        })
        .detach();
    }

    /// A poll's result: the rows are replaced (a failed `mu agent list` keeps the last ones), and the observers
    /// follow the listed agents that no tile shows.
    fn polled(&mut self, (local, remote): Polled, window: &mut Window, cx: &mut Context<Self>) {
        self.polling = false;
        match local {
            Ok(rows) => {
                self.roster.local = rows;
                self.roster.note = None;
            }
            Err(why) => self.roster.note = Some(why),
        }
        self.roster.remote = remote.rows;
        self.roster.actions = remote.actions;
        let tiled = self.tiled_agents(cx);
        let listed: Vec<(String, bool)> = self
            .roster
            .local
            .iter()
            .filter(|r| !tiled.contains(&r.id))
            .map(|r| (r.id.clone(), r.running || r.waiting))
            .collect();
        let mu = launch::mu_binary();
        self.watch.update(cx, |w, cx| w.sync(&listed, &mu, Instant::now(), cx));
        self.after_change(window, cx);
    }

    /// The agents the session tiles show, by id.
    fn tiled_agents(&self, cx: &App) -> Vec<String> {
        self.sessions.values().filter_map(|v| v.read(cx).agent_id().map(str::to_string)).collect()
    }

    /// The rows the list shows now: the last poll's, with what each tile (else each observer) says of its agent.
    fn listing(&self, cx: &App) -> Listing {
        if let Some(rows) = &self.fixed_rows {
            return rows.clone();
        }
        let mut shown = HashMap::new();
        for (key, view) in &self.sessions {
            let s = view.read(cx);
            if let Some(id) = s.agent_id() {
                let tile = watch::Shown {
                    running: s.running(),
                    waiting: s.needs_you(),
                    waiting_since: self.waiting.get(key).copied(),
                    cost: s.agent().status.cost,
                };
                shown.insert(id.to_string(), tile);
            }
        }
        let observers = self.watch.read(cx);
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        let home = paths::home().display().to_string();
        let facts = |id: &str| observers.status(id).unwrap_or_default();
        Listing::of(watch::rows(&self.roster, facts, &shown, &home, now))
    }

    /// The agent list shows `rows`, whatever the roster says (the scenes).
    #[cfg(feature = "shots")]
    pub(crate) fn scene_rows(&mut self, rows: Listing, cx: &mut Context<Self>) {
        self.fixed_rows = Some(rows);
        self.push_listing(cx);
    }

    /// Gives the agent list views the rows as they are now.
    fn push_listing(&self, cx: &mut Context<Self>) {
        let listing = self.listing(cx);
        for h in self.views.iter().filter(|h| h.kind == ViewKind::Agents) {
            h.view.update(cx, |v, cx| v.set_listing(listing.clone(), cx));
        }
    }

    /// An observer's facts changed: the list reads them again. A notification of a watched agent goes to the
    /// notifier, as a session's would, under the agent's own key.
    fn on_watch(&mut self, ev: &WatchEvent, cx: &mut Context<Self>) {
        match ev {
            WatchEvent::Changed => {
                self.push_listing(cx);
                cx.notify();
            }
            WatchEvent::Notify { agent, kind } => {
                let key = match self.watch_keys.get(agent) {
                    Some(k) => *k,
                    None => {
                        let k = SessionKey(self.next_key);
                        self.next_key += 1;
                        self.watch_keys.insert(agent.clone(), k);
                        k
                    }
                };
                let title = self
                    .roster
                    .local
                    .iter()
                    .find(|r| &r.id == agent)
                    .and_then(|r| crate::watch::session_title(r.title.as_deref(), &r.cwd));
                let event = Event {
                    kind: *kind,
                    title: title.unwrap_or_else(|| "Untitled".into()),
                    host: "here".into(),
                    detail: String::new(),
                };
                // No tile shows a watched agent: the notification is the only sign of it.
                let seen = Seen { focused: false, visible: false, catching_up: false };
                self.notifier.handle(key, &event, seen);
            }
        }
    }

    /// The list's row `key` opens in a session: the one that shows it, else a new one in the focused tile (or the
    /// tab's first tile when a bar has the focus). `take` takes control, asked first when another connection has it;
    /// `draft` puts text in the session's composer, unsent.
    fn open_agent(
        &mut self,
        key: &str,
        take: bool,
        draft: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let session = match self.session_of_row(key, cx) {
            Some(s) => s,
            None => match self.attach_row(key, take, window, cx) {
                Some(s) => s,
                None => return,
            },
        };
        if let Some(text) = draft
            && let Some(view) = self.sessions.get(&session).cloned()
        {
            view.update(cx, |v, cx| v.draft(&text, window, cx));
        }
        self.show_session(session);
        self.after_change(window, cx);
    }

    /// The session that shows the row `key`: one the list opened, or one attached to that agent.
    fn session_of_row(&self, key: &str, cx: &App) -> Option<SessionKey> {
        self.sessions
            .iter()
            .find(|(k, v)| self.opened.get(k).map(String::as_str) == Some(key) || v.read(cx).agent_id() == Some(key))
            .map(|(k, _)| *k)
    }

    /// Starts a session on the row `key`: a local agent by its id, a remote row by its attach command.
    fn attach_row(&mut self, key: &str, take: bool, window: &mut Window, cx: &mut Context<Self>) -> Option<SessionKey> {
        let role = if take { Role::Control } else { Role::Observe };
        let local = self.roster.local.iter().find(|r| r.id == key).map(|r| r.id.clone());
        let remote = self.roster.remote.iter().find(|r| watch::row_key(r) == key);
        let (link, id) = if let Some(id) = local {
            (launch::link_to(&launch::mu_binary(), &id), Some(id))
        } else if let Some(row) = remote {
            match remote_link(row) {
                Ok(link) => (link, None),
                Err(why) => {
                    self.note = Some(why);
                    return None;
                }
            }
        } else {
            self.note = Some(format!("{key} is not listed any more"));
            return None;
        };
        let session = self.new_session(window, cx);
        self.opened.insert(session, key.to_string());
        self.attach_link(session, id, link, role, window, cx);
        Some(session)
    }

    /// Shows the session `key`: the tile that holds it, in whichever tab, takes the focus and its tab comes forward;
    /// a bar of the active tab that holds it takes the focus; otherwise it goes in a tile.
    fn show_session(&mut self, key: SessionKey) {
        let kind = ViewKind::Session(key);
        let found = self
            .tabs
            .iter()
            .enumerate()
            .find_map(|(i, t)| t.tiles.iter().find(|(_, k)| **k == kind).map(|(id, _)| (i, *id)));
        if let Some((i, id)) = found {
            self.active = i;
            self.tabs[i].set_focus(Focus::Tile(id));
            return;
        }
        let tab = self.tab_mut();
        if tab.left.as_ref().is_some_and(|b| b.views.contains(&kind)) {
            tab.set_focus(Focus::Bar(Side::Left));
        } else if tab.right.as_ref().is_some_and(|b| b.views.contains(&kind)) {
            tab.set_focus(Focus::Bar(Side::Right));
        } else {
            self.put_in_tile(kind);
        }
    }

    /// Puts `kind` in the focused tile, or in the tab's first tile when a bar has the focus. `false` when the tab
    /// has no tile.
    fn put_in_tile(&mut self, kind: ViewKind) -> bool {
        let tab = self.tab_mut();
        let id = match tab.focus {
            Focus::Tile(i) if tab.tiles.contains_key(&i) => i,
            _ => match tab.tiles.keys().next() {
                Some(i) => *i,
                None => return false,
            },
        };
        tab.tiles.insert(id, kind);
        tab.set_focus(Focus::Tile(id));
        true
    }

    /// What the list asks of the window: a row opens, is taken over or gets a message, or its turn stops or it ends.
    fn agents_action(&mut self, outcome: AgentOutcome, window: &mut Window, cx: &mut Context<Self>) {
        match outcome {
            AgentOutcome::Close => self.close_focused(),
            AgentOutcome::Open(key) => self.open_agent(&key, false, None, window, cx),
            AgentOutcome::Take(key) => {
                // Taking an agent another connection controls ends that connection's control: asked first.
                let controller = self.roster.local.iter().find(|r| r.id == key).and_then(|r| r.client.clone());
                match controller {
                    Some(c) => {
                        let detail = format!("{} controls this agent now. Taking it over ends their control.", c.host);
                        self.confirm(
                            window,
                            cx,
                            "Take over this agent?",
                            &detail,
                            "Take Over",
                            move |this, window, cx| {
                                this.open_agent(&key, true, None, window, cx);
                                this.after_change(window, cx);
                            },
                        );
                    }
                    None => self.open_agent(&key, true, None, window, cx),
                }
            }
            AgentOutcome::Message { key, text } => self.open_agent(&key, false, Some(text), window, cx),
            AgentOutcome::Cancel(key) => {
                // A turn that is stopped is lost work: asked first when one runs.
                let running = self.roster.local.iter().find(|r| r.id == key).is_some_and(|r| r.running);
                if running {
                    let detail = "The agent's turn stops where it is. The agent stays.";
                    self.confirm(window, cx, "Stop this turn?", detail, "Stop Turn", move |this, _, cx| {
                        this.agent_command(&key, true, cx)
                    });
                } else {
                    self.agent_command(&key, true, cx);
                }
            }
            AgentOutcome::Terminate(key) => self.agent_command(&key, false, cx),
        }
        self.after_change(window, cx);
    }

    /// A native alert with `ok` as its default button and Cancel; `then` runs when `ok` is chosen.
    fn confirm(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        title: &str,
        detail: &str,
        ok: &str,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let answers = [PromptButton::ok(ok), PromptButton::cancel("Cancel")];
        let answer = window.prompt(PromptLevel::Warning, title, Some(detail), &answers, cx);
        cx.spawn_in(window, async move |this, cx| {
            if matches!(answer.await, Ok(0)) {
                let _ = this.update_in(cx, |this, window, cx| then(this, window, cx));
            }
        })
        .detach();
    }

    /// The tile menu's `Stop Agent…`: the agent of the session `key` exits once the alert says so.
    fn stop_session_agent(&mut self, key: SessionKey, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, title)) = self.sessions.get(&key).and_then(|v| {
            let v = v.read(cx);
            v.agent_id().map(|id| (id.to_string(), v.title()))
        }) else {
            return;
        };
        let detail = format!("{title} exits, and its work stops. Its conversation stays on disk.");
        self.confirm(window, cx, "Stop this agent?", &detail, "Stop Agent", move |this, _, cx| {
            this.agent_command(&id, false, cx)
        });
    }

    /// `s` (`cancel`: the turn stops) or `S` (the agent exits), for a local agent, or the row's own action on another
    /// machine. A failure is shown in the status bar.
    fn agent_command(&mut self, key: &str, cancel: bool, cx: &mut Context<Self>) {
        let remote = self.roster.remote.iter().find(|r| watch::row_key(r) == key).map(watch::remote_key);
        // An agent no row lists yet (one a tile just started) is still this machine's, by its id.
        let local = self
            .roster
            .local
            .iter()
            .find(|r| r.id == key)
            .map(|r| r.id.clone())
            .or_else(|| remote.is_none().then(|| key.to_string()));
        let job = if let Some(id) = local {
            let mu = launch::mu_binary();
            guard::spawn(cx.background_executor(), move || {
                if cancel { launch::cancel_agent(&mu, &id) } else { launch::stop_agent(&mu, &id) }
            })
        } else if let Some(name) = remote {
            let action = if cancel { "cancel" } else { "stop" };
            let Some(argv) = self.roster.actions.get(&name).and_then(|a| a.argv(action).cloned()) else {
                self.note = Some(format!("this row offers no {action}; the list may be out of date"));
                return;
            };
            guard::spawn(cx.background_executor(), move || run_blocking(&argv).map(drop))
        } else {
            return;
        };
        cx.spawn(async move |this, cx| {
            if let Err(why) = job.await {
                let _ = this.update(cx, |this, cx| {
                    this.note = Some(why);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn focus_view(&mut self, f: Focus, window: &mut Window, cx: &mut Context<Self>) {
        self.tab_mut().set_focus(f);
        self.after_change(window, cx);
    }

    fn split(&mut self, axis: Option<Axis>, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab().focused_tile().is_none() {
            return;
        }
        let key = self.new_draft(window, cx);
        self.tab_mut().split(axis, ViewKind::Session(key));
    }

    /// Puts `kind` in the focused tile, or in the focused bar's selected view. `false` when neither has the focus.
    fn put_focused(&mut self, kind: ViewKind) -> bool {
        let tab = self.tab_mut();
        match tab.focus {
            Focus::Tile(i) if tab.tiles.contains_key(&i) => {
                tab.tiles.insert(i, kind);
                let f = tab.focus;
                tab.set_focus(f);
                true
            }
            Focus::Bar(side) => {
                let bar = match side {
                    Side::Left => tab.left.as_mut(),
                    Side::Right => tab.right.as_mut(),
                };
                match bar {
                    Some(bar) if !bar.views.is_empty() => {
                        let sel = bar.selected.min(bar.views.len() - 1);
                        bar.views[sel] = kind;
                        true
                    }
                    _ => false,
                }
            }
            Focus::Tile(_) => false,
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

    /// The window's actions. Keys the focused session takes itself never reach here. False when `name` is not an
    /// action of the shell's (Quit and Settings are the app's, `app.rs`).
    fn window_action(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.tabs.is_empty() {
            return false;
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
            "close_tile" => self.close_focused(),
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
            "open_view" => self.open_view_picker(window, cx),
            "pin_view" => self.pin_view(),
            "save_layout" => self.save_layout_picker(window, cx),
            "switch_layout" => self.switch_layout_picker(window, cx),
            "agent_palette" => self.agent_palette(window, cx),
            "full_palette" => self.full_palette(window, cx),
            "next_request" => self.next_request(window, cx),
            n => match n.strip_prefix("tab_").and_then(|i| i.parse::<usize>().ok()) {
                Some(i) => self.go_tab(i.saturating_sub(1)),
                None => return false,
            },
        }
        self.after_change(window, cx);
        true
    }

    /// The hosts the Settings window lists: this machine first, through its host process (started now if it was not),
    /// then the other hosts the open sessions are on, once each, through their agents.
    pub fn settings_hosts(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<(String, HostProxy, std::path::PathBuf)> {
        let local = mu_common::host::name();
        let mut out = vec![(local.clone(), self.local_host(window, cx), launch::start_dir())];
        for view in self.sessions.values() {
            let s = view.read(cx);
            let Some(host) = s.host() else { continue };
            if out.iter().all(|(name, _, _)| name != s.host_name()) {
                out.push((s.host_name().to_string(), host, s.cwd().to_path_buf()));
            }
        }
        out
    }

    /// Starts a setup flow on `host` (the Settings window's rows), in the focused session when it is on that host,
    /// else the first one there. On this machine it runs through the host process, so it does not wait for a turn; on
    /// another machine it runs through an idle session's agent, and a session that runs a turn refuses.
    pub fn setup_on_host(
        &mut self,
        host: &str,
        start: setup::Start,
        item: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let focused = self.focused_session();
        let cands: Vec<(SessionKey, bool)> = self
            .sessions
            .iter()
            .filter(|(_, v)| v.read(cx).host_name() == host)
            .map(|(k, v)| (*k, v.read(cx).agent().running))
            .collect();
        let key = if host == mu_common::host::name() {
            focused
                .filter(|k| cands.iter().any(|(c, _)| c == k))
                .or_else(|| cands.first().map(|(k, _)| *k))
                .ok_or_else(|| format!("Open a session on {host} first."))?
        } else {
            pick_on_host(&cands, focused, host)?
        };
        self.focus_session(key, window, cx);
        self.start_setup(key, start, item, window, cx);
        Ok(())
    }

    /// The host the setup flow's calls go to: this machine's host process when the flow's session is on this machine,
    /// else the session's own host (its agent).
    fn setup_host(&self, cx: &App) -> Option<HostProxy> {
        let session = self.setup_view()?;
        let s = session.read(cx);
        if s.host_name() == mu_common::host::name()
            && let Some(conn) = self.hosts.get(s.host_name())
        {
            return Some(conn.proxy.clone());
        }
        s.host()
    }

    /// The tile of the session `key` closes (a connection's `Close Tile`); the last tile of the window stays.
    fn close_session_tile(&mut self, key: SessionKey, window: &mut Window, cx: &mut Context<Self>) {
        let tile = self.tab().tiles.iter().find(|(_, k)| **k == ViewKind::Session(key)).map(|(id, _)| *id);
        if let Some(id) = tile {
            self.tab_mut().set_focus(Focus::Tile(id));
            self.close_focused();
            self.after_change(window, cx);
        }
    }

    /// The session `key` attaches to its agent again, as its controller (a detached tile's `Attach`).
    fn reattach(&mut self, key: SessionKey, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.sessions.get(&key).and_then(|v| v.read(cx).agent_id().map(str::to_string)) else { return };
        let link = launch::link_to(&launch::mu_binary(), &id);
        self.attach_link(key, Some(id), link, Role::Control, window, cx);
    }

    /// Closes the focused tile (a bar is hidden instead). The last tile stays.
    fn close_focused(&mut self) {
        match self.tab().focus {
            Focus::Bar(side) => self.toggle_bar(side),
            Focus::Tile(_) => {
                if let Err(why) = self.tab_mut().close_tile() {
                    if self.tabs.len() > 1 {
                        self.tabs.remove(self.active);
                        self.active = self.active.min(self.tabs.len() - 1);
                    } else {
                        self.note = Some(why.into());
                    }
                }
            }
        }
    }

    /// Closing the focused tile would close the window: it is the only tile of the only tab.
    fn closes_window(&self) -> bool {
        self.tabs.len() == 1 && self.tab().tiles.len() == 1 && matches!(self.tab().focus, Focus::Tile(_))
    }

    /// A tile view's request: a close, or a view beside it.
    fn on_tile_event(&mut self, ev: &TileEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            TileEvent::Close => self.close_focused(),
            TileEvent::Agents(outcome) => self.agents_action(outcome.clone(), window, cx),
            TileEvent::Beside(kind) => {
                if self.tab_mut().split(Some(Axis::Row), kind.clone()).is_none() {
                    self.note = Some("no tile is focused to open the view beside".into());
                }
            }
        }
        self.after_change(window, cx);
    }

    /// Ctrl+X b and Cmd+P: the agent palette. The agents load in the background and the list fills when they come.
    fn agent_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.focused_session().or(self.tab().last_session);
        let generation = self.open_palette(Mode::Agent, Vec::new(), target, window, cx);
        self.load_agents(generation, cx);
    }

    /// The full palette: every action with its binding, the layouts, the views, and then the agents and the focused
    /// session's slash commands as they load.
    fn full_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.focused_session().or(self.tab().last_session);
        let mut items = palette::actions(&self.km, palette::MAC);
        items.extend(palette::layouts(&layout_list(&self.layouts)));
        items.extend(palette::views());
        let generation = self.open_palette(Mode::Full, items, target, window, cx);
        self.load_agents(generation, cx);
        let host = target.and_then(|k| self.sessions.get(&k)).and_then(|v| v.read(cx).host());
        if let Some(host) = host {
            cx.spawn(async move |this, cx| {
                let commands = palette::load_commands(&host).await;
                let _ = this.update(cx, |this, cx| {
                    if let Ok(items) = commands {
                        this.extend_palette(generation, items);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// `C-x v`: the views, narrowed, for the focused tile.
    fn open_view_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.focused_session().or(self.tab().last_session);
        self.open_palette(Mode::Narrow(Kind::Views), palette::views(), target, window, cx);
    }

    /// `C-x r w`: the layouts, narrowed; a typed name saves the arrangement under it.
    fn save_layout_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_palette(
            Mode::Narrow(Kind::SaveLayout),
            palette::layouts(&layout_list(&self.layouts)),
            None,
            window,
            cx,
        );
    }

    /// `C-x r j`: the layouts, narrowed, to switch to one.
    fn switch_layout_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_palette(
            Mode::Narrow(Kind::SwitchLayout),
            palette::layouts(&layout_list(&self.layouts)),
            None,
            window,
            cx,
        );
    }

    /// Opens the palette over the window with `items`, its picks acting on `target`. Returns the opening's generation.
    fn open_palette(
        &mut self,
        mode: Mode,
        items: Vec<Item>,
        target: Option<SessionKey>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> u64 {
        self.palette_generation += 1;
        let generation = self.palette_generation;
        let focus = cx.focus_handle();
        let model = Palette::new(mode, items, palette::MAC);
        let placeholder = crate::views::palette::placeholder(&model);
        let t = self.theme.clone();
        let line = cx.new(|cx| Line::new(&t, &placeholder, "", window, cx).bare());
        let _line_sub = cx.subscribe_in(&line, window, move |this, _, ev: &LineEvent, window, cx| {
            match ev {
                LineEvent::Changed(text) => {
                    if let Some(p) = this.palette.as_mut().filter(|p| p.generation == generation) {
                        p.model.set_query(text);
                    }
                }
                LineEvent::Enter => {
                    let outcome = this
                        .palette
                        .as_mut()
                        .filter(|p| p.generation == generation)
                        .and_then(|p| p.model.on_action("palette", "choose"));
                    if let Some(outcome) = outcome {
                        this.run_outcome(outcome, window, cx);
                    }
                }
            }
            cx.notify();
        });
        line.update(cx, |l, cx| l.focus(window, cx));
        self.palette = Some(Overlay { model, focus, line, _line_sub, target, generation });
        self.after_change(window, cx);
        generation
    }

    fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        self.after_change(window, cx);
    }

    /// The agents `mu agent list` shows, into the open palette of `generation`.
    fn load_agents(&mut self, generation: u64, cx: &mut Context<Self>) {
        let mu = launch::mu_binary();
        cx.spawn(async move |this, cx| {
            let rows = guard::spawn(cx.background_executor(), move || launch::list_agents(&mu)).await;
            let items = rows.map(|rows| palette::agents(&rows));
            let _ = this.update(cx, |this, cx| {
                match items {
                    Ok(items) => this.extend_palette(generation, items),
                    Err(e) => this.note = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Adds `items` to the palette if it is still the one of `generation`.
    fn extend_palette(&mut self, generation: u64, items: Vec<Item>) {
        if let Some(p) = self.palette.as_mut().filter(|p| p.generation == generation) {
            p.model.items.extend(items);
        }
    }

    /// A key the palette's own context takes: its actions, else the typed text (a query or a layout name).
    fn palette_action(&mut self, run: &Run, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(run.ctx, "palette" | "select") {
            cx.propagate();
            return;
        }
        let outcome = self.palette.as_mut().and_then(|p| p.model.on_action(run.ctx, run.name));
        match outcome {
            Some(outcome) => self.run_outcome(outcome, window, cx),
            None => {
                // Esc drops a typed layout name first: the field follows the model.
                if let Some(p) = &self.palette {
                    let (line, query) = (p.line.clone(), p.model.query.clone());
                    if line.read(cx).text(cx) != query {
                        line.update(cx, |l, cx| l.set_text(&query, window, cx));
                    }
                }
                cx.notify()
            }
        }
    }

    /// What choosing a palette row asks: the palette closes, then the shell carries it out.
    fn run_outcome(&mut self, outcome: Outcome, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.palette.as_ref().and_then(|p| p.target);
        self.close_palette(window, cx);
        match outcome {
            Outcome::Close => {}
            Outcome::RunAction { ctx, name } => {
                window.dispatch_action(Box::new(Run { ctx, name }), cx);
            }
            Outcome::SendSlash(text) => {
                if let Some(view) = target.and_then(|k| self.sessions.get(&k)).cloned() {
                    view.update(cx, |v, cx| v.send_slash(&text, window, cx));
                }
            }
            Outcome::AttachAgent(id) => self.show_agent(id, window, cx),
            Outcome::SwitchLayout(name) => {
                if let Err(why) = self.apply_layout(&name, window, cx) {
                    self.note = Some(why);
                }
            }
            Outcome::SaveLayout(name) => {
                if let Err(why) = self.save_layout(&name, cx) {
                    self.note = Some(why);
                }
            }
            Outcome::OpenView(name) => {
                self.open_view(name, target);
                self.after_change(window, cx);
            }
            Outcome::Picked(kind, value) => {
                if let Some(view) = target.and_then(|k| self.sessions.get(&k)).cloned() {
                    view.update(cx, |v, cx| v.pick(kind, &value, window, cx));
                }
            }
        }
    }

    /// Puts the named view in the focused tile. It shows the session the picker named, else the last one focused.
    fn open_view(&mut self, name: &str, target: Option<SessionKey>) {
        let Some(session) = target.or(self.tab().last_session) else {
            self.note = Some("no session to show".into());
            return;
        };
        let kind = match name {
            "session" => ViewKind::Session(session),
            "agents" => ViewKind::Agents,
            "jobs" => ViewKind::Jobs { session },
            "review" => ViewKind::Review { session, pinned: false },
            "plan" => ViewKind::Plan { session, pinned: false },
            "files" => ViewKind::Files { session, pinned: false },
            _ => return,
        };
        if !self.put_focused(kind) {
            self.note = Some("no tile is focused to show the view in".into());
        }
    }

    /// Pins the focused review, plan or files view to its session, or unpins it.
    fn pin_view(&mut self) {
        if let Err(why) = self.tab_mut().pin() {
            self.note = Some(why.into());
        }
    }

    /// The jump to the request that has waited longest, in the floating panel. Pressed again, it goes to the next one
    /// (another session, when one waits).
    fn next_request(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let waiting: Vec<WaitingRef<SessionKey>> = self
            .waiting
            .iter()
            .filter(|(k, _)| self.sessions.contains_key(k))
            .map(|(k, since)| WaitingRef { session: *k, since: *since })
            .collect();
        let others: Vec<WaitingRef<SessionKey>> =
            waiting.iter().copied().filter(|w| Some(w.session) != self.float).collect();
        let pick = if others.is_empty() { &waiting } else { &others };
        let Some(i) = floating::oldest_waiting(pick) else {
            self.note = Some("no request is waiting on you".into());
            return;
        };
        self.float = Some(pick[i].session);
        self.float_saw_request = true;
        self.after_change(window, cx);
    }

    /// The floating panel's Open in Tile: its session takes the focused tile.
    fn open_float_in_tile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.float.take() else { return };
        self.float_saw_request = false;
        if !self.put_focused(ViewKind::Session(key)) {
            self.note = Some("no tile is focused to open the session in".into());
        }
        self.after_change(window, cx);
    }

    fn close_float(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.float = None;
        self.float_saw_request = false;
        self.after_change(window, cx);
    }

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

    /// Saves the active tab's arrangement under `name`, replacing a layout of that name. The file is written in the
    /// background; the status bar says when it is done, or why it could not be.
    pub fn save_layout(&mut self, name: &str, cx: &mut Context<Self>) -> Result<(), String> {
        let node = self.layout_snapshot(cx).ok_or("nothing to save: no tile is attached to an agent")?;
        let (layouts, name) = (self.layouts.clone(), name.to_string());
        cx.spawn(async move |this, cx| {
            let named = name.clone();
            let saved = guard::spawn(cx.background_executor(), move || layouts.saved(&named, node)).await;
            let _ = this.update(cx, |this, cx| {
                match saved {
                    Ok(layouts) => {
                        this.layouts = layouts;
                        this.note = Some(format!("saved the layout {name}"));
                    }
                    Err(e) => this.note = Some(format!("cannot save the layout {name}: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }

    /// Shows the layout `name` in the active tab: its agents are attached (or found attached) and its tiles replace
    /// the tab's.
    pub fn apply_layout(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        let node = self.layouts.get(name).cloned().ok_or_else(|| format!("there is no layout named {name}"))?;
        let built = {
            let mut attach = |id: &str| self.attach_agent(id.to_string(), window, cx);
            layouts::build(&node, &mut attach)
        };
        let (root, tiles, last) = built.ok_or_else(|| format!("the layout {name} shows nothing"))?;
        self.tab_mut().set_arrangement(root, tiles, last);
        self.after_change(window, cx);
        Ok(())
    }

    /// Keys on the window: Escape closes the floating panel (a request it holds takes Escape first, in the dock), and
    /// a tab name being typed takes the keys, and Enter or Escape ends it.
    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.float.is_some() && self.palette.is_none() && ev.keystroke.key == "escape" {
            cx.stop_propagation();
            return self.close_float(window, cx);
        }
        if self.tabs.get(self.active).is_none_or(|t| !t.renaming) {
            return;
        }
        let ks = &ev.keystroke;
        let tab = self.tab_mut();
        match (ks.key.as_str(), typed(ks)) {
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

    /// The view a tile shows. A session tile draws its entity, the other views their own; a tile whose entity is gone
    /// (a session that ended) holds a placeholder.
    fn render_tile(&self, kind: &ViewKind, focused: bool) -> AnyElement {
        if let ViewKind::Session(k) = kind
            && let Some(view) = self.sessions.get(k)
        {
            return view.clone().into_any_element();
        }
        if let Some(h) = self.views.iter().find(|h| &h.kind == kind) {
            return h.view.clone().into_any_element();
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
            .child(div().flex_1().min_w_0().truncate().font_weight(ty::BODY.emphasized).child(label));
        let body =
            div().flex_1().flex().items_center().justify_center().child(small(t).child(format!("{label} is closed")));
        dim(&c, div().flex().flex_col().size_full().child(header).child(separator(t)).child(body)).into_any_element()
    }

    fn render_node(
        &self,
        node: &Node,
        path: &mut Vec<bool>,
        tab: &Tab,
        vw: f32,
        rects: &[(TileId, Rect)],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match node {
            Node::Leaf(id) => self.render_leaf(*id, tab, vw, rects, cx),
            Node::Split { axis, ratio, a, b } => {
                let mut part = |n: &Node, side: bool, grow: f32, cx: &mut Context<Self>| {
                    let c = div().flex_basis(px(0.)).flex_grow(grow).flex_shrink(1.0).min_w_0().min_h_0();
                    let c = match axis {
                        Axis::Row => c.h_full(),
                        Axis::Col => c.w_full(),
                    };
                    path.push(side);
                    let child = self.render_node(n, path, tab, vw, rects, cx);
                    path.pop();
                    c.child(child)
                };
                let first = part(a, false, *ratio, cx);
                let second = part(b, true, 1.0 - ratio, cx);
                let bounds = Rc::new(Cell::new(Bounds::default()));
                let handle = self.handle(*axis, path.clone(), bounds.clone(), cx);
                let measure = {
                    let bounds = bounds.clone();
                    gpui::canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {}).absolute().size_full()
                };
                let d = div().relative().flex().size_full();
                let d = match axis {
                    Axis::Row => d.flex_row(),
                    Axis::Col => d.flex_col(),
                };
                d.child(measure).child(first).child(handle).child(second).into_any_element()
            }
        }
    }

    /// A split's divider: a hairline with a few points either side that take the pointer, which turns to the resize
    /// cursor over it (NSSplitView's thin style: nothing else changes).
    fn handle(&self, axis: Axis, path: Vec<bool>, bounds: Rc<Cell<Bounds<Pixels>>>, cx: &mut Context<Self>) -> Div {
        let t = &self.theme;
        const GRAB: f32 = 3.0;
        let line = divider(t, axis);
        let h = div().flex_none().relative().occlude();
        let h = match axis {
            Axis::Row => h.w(px(GRAB)).ml(px(-(GRAB - metrics::DIVIDER))).h_full().cursor_col_resize(),
            Axis::Col => h.h(px(GRAB)).mt(px(-(GRAB - metrics::DIVIDER))).w_full().cursor_row_resize(),
        };
        let line = match axis {
            Axis::Row => line.absolute().right_0().top_0(),
            Axis::Col => line.absolute().bottom_0().left_0(),
        };
        h.debug_selector(|| "split-divider".to_string()).child(line).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                this.drag = Some(Drag { path: path.clone(), axis, bounds: bounds.clone() });
                cx.stop_propagation();
            }),
        )
    }

    /// The pointer moved with a divider held: its split takes the pointer's place as its ratio.
    fn drag_to(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = &self.drag else { return };
        let b = drag.bounds.get();
        let (from, size, pos) = match drag.axis {
            Axis::Row => (b.origin.x, b.size.width, at.x),
            Axis::Col => (b.origin.y, b.size.height, at.y),
        };
        let size: f32 = size.into();
        if size <= 0.0 {
            return;
        }
        let ratio = (f32::from(pos) - f32::from(from)) / size;
        let path = drag.path.clone();
        if self.tab_mut().set_ratio(&path, ratio) {
            cx.notify();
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
                    .cursor_pointer()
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
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, window, cx| this.new_tab(window, cx)),
                )
                .child(icon(Icon::Plus, ty::BODY, t.tertiary)),
        );
        // On macOS the menus are the platform's. Elsewhere there is no menu button until its menu is built (Phase 6).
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

    /// The palette over the window, under the title bar on a scrim (the sketch's `Place::Top`). Its keys are its own
    /// context's, and typed text goes to its query.
    fn render_palette(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.palette.as_ref()?;
        let c = ViewCtx { t: &self.theme, focused: true, dimmed: false };
        let list = crate::views::palette::view(&c, &p.model, Some(&p.line));
        Some(
            div()
                .key_context("palette")
                .track_focus(&p.focus)
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(metrics::TITLE_BAR_H + metrics::PAD_WIDE))
                .bg(self.theme.scrim)
                .on_action(cx.listener(|this, run: &Run, window, cx| this.palette_action(run, window, cx)))
                .child(list)
                .into_any_element(),
        )
    }

    /// The setup panel over the window (gui-wireframes 7a): the flow's screen, with the keys its context takes.
    fn render_setup(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let panel = self.setup.panel()?;
        let c = ViewCtx { t: &self.theme, focused: true, dimmed: false };
        let weak: WeakEntity<Self> = cx.weak_entity();
        let click: crate::views::setup::Click = Rc::new(move |hit, window, cx: &mut App| {
            let _ = weak.update(cx, |this, cx| {
                let acts = this.setup.press(hit);
                this.run_setup(acts, window, cx);
                cx.notify();
            });
        });
        let view = crate::views::setup::view(&c, &panel, Some(&click), self.setup_line.as_ref());
        Some(
            div()
                .key_context("select")
                .track_focus(&self.setup_focus)
                .absolute()
                .inset_0()
                .on_action(cx.listener(|this, run: &Run, window, cx| this.setup_action(run, window, cx)))
                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| this.setup_typed(ev, window, cx)))
                .child(if self.setup.scrim() {
                    floating::layer(&self.theme, view)
                } else {
                    // The theme picker has no scrim, so the preview behind it is true.
                    div().absolute().inset_0().flex().justify_center().items_center().child(view)
                })
                .into_any_element(),
        )
    }

    /// The floating panel over the window: the session with its request docked, its header's Open in Tile and
    /// Close. The session is the same entity its tile shows, if a tile shows it.
    fn render_float(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let key = self.float?;
        let view = self.sessions.get(&key)?.clone();
        let (title, host) = {
            let s = view.read(cx);
            (s.title(), s.host_name().to_string())
        };
        let weak: WeakEntity<Self> = cx.weak_entity();
        let (open_weak, close_weak) = (weak.clone(), weak);
        let on_open: Press = Rc::new(move |window: &mut Window, cx: &mut App| {
            let _ = open_weak.update(cx, |this, cx| this.open_float_in_tile(window, cx));
        });
        let on_close: Press = Rc::new(move |window: &mut Window, cx: &mut App| {
            let _ = close_weak.update(cx, |this, cx| this.close_float(window, cx));
        });
        let c = ViewCtx { t: &self.theme, focused: true, dimmed: false };
        let panel = FloatingPanel {
            title,
            host,
            body: view.into_any_element(),
            on_open: Some(on_open),
            on_close: Some(on_close),
        };
        Some(floating::layer(&self.theme, floating::view(&c, panel)).into_any_element())
    }
}

/// The agent list's poll interval.
const POLL: Duration = Duration::from_secs(2);

/// What one poll read: this machine's agents (or why they could not be listed), and the session sources' rows.
type Polled = (Result<Vec<AgentRow>, String>, Remote);

/// One poll, on a background thread: `mu agent list`, and the sources' rows when there are sources.
fn fetch(mu: &Path, sources: &[Vec<String>]) -> Polled {
    let local = launch::list_agents(mu);
    let remote = match sources.is_empty() {
        true => Remote::default(),
        false => mu_base::runtime::current_thread_runtime()
            .map_or_else(|_| Remote::default(), |rt| rt.block_on(remote_rows(sources))),
    };
    (local, remote)
}

/// A row action's command, run to its end on a runtime of its own (on a background thread).
fn run_blocking(argv: &[String]) -> Result<String, String> {
    match mu_base::runtime::current_thread_runtime() {
        Ok(rt) => rt.block_on(run_action(argv, None, None, ACTION_WAIT)),
        Err(e) => Err(e.to_string()),
    }
}

/// The link that opens a row of another machine: its attach command, with its helper in `MU_ATTACH_HELPER` as
/// `mu --attach` takes it, and the row's state key.
fn remote_link(row: &LiveRow) -> Result<Link, String> {
    let line = row.attach.clone().ok_or_else(|| format!("{} offers no way to open it here", watch::row_key(row)))?;
    let line = match &row.helper {
        Some(helper) => format!("MU_ATTACH_HELPER={} {line}", mu_common::text::sh_quote(helper)),
        None => line,
    };
    Ok(Link::new(line, row.state_key.as_ref().map(PathBuf::from)))
}

/// The session a setup flow starts on, from the host's sessions `(key, running)`: the focused one when it is idle,
/// else the first idle one.
fn pick_on_host(cands: &[(SessionKey, bool)], focused: Option<SessionKey>, host: &str) -> Result<SessionKey, String> {
    if cands.is_empty() {
        return Err(format!("Open a session on {host} first."));
    }
    let idle = |k: &SessionKey| cands.iter().any(|(c, running)| c == k && !running);
    focused
        .filter(idle)
        .or_else(|| cands.iter().find(|(_, running)| !running).map(|(k, _)| *k))
        .ok_or_else(|| format!("The session on {host} is busy: Esc to abort first."))
}

/// The text a key types, when it types one: no Ctrl or Cmd, and no control character. Option types characters on
/// macOS (`@`, `é`), and the key's `key_char` is then what it typed.
fn typed(ks: &gpui::Keystroke) -> Option<&str> {
    let option_types = cfg!(target_os = "macos");
    ks.key_char
        .as_deref()
        .filter(|_| !ks.modifiers.control && !ks.modifiers.platform && (option_types || !ks.modifiers.alt))
        .filter(|c| !c.chars().any(char::is_control))
}

/// The saved layouts, by name, with what they hold (nothing yet: the names are the detail).
fn layout_list(layouts: &Layouts) -> Vec<(String, String)> {
    layouts.names().into_iter().map(|n| (n.to_string(), String::new())).collect()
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
            None => self.render_node(&tab.root, &mut Vec::new(), tab, vw, &rects, cx),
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
                // Quit and Settings are the app's, handled past the window (`app.rs`): an action stops at its
                // first listener unless it propagates.
                let app_owned =
                    matches!(run.name, "quit" | "settings") || (run.name == "close_tile" && this.closes_window());
                if run.ctx == "window" && !app_owned {
                    if !this.window_action(run.name, window, cx) {
                        cx.propagate();
                    }
                } else {
                    cx.propagate();
                }
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| this.on_key(ev, window, cx)))
            .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, _, cx| {
                if ev.dragging() {
                    this.drag_to(ev.position, cx);
                }
            }))
            // A click on blank space focuses the shell's own handle: the composer takes the keys back. A held
            // divider lets go.
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if this.drag.take().is_some() {
                        return;
                    }
                    cx.defer_in(window, |this, window, cx| this.focus_default(window, cx))
                }),
            )
            .child(self.render_tab_bar(cx))
            .child(body)
            .child(self.render_status_bar(window, cx))
            .when_some(self.render_float(cx), |d, f| d.child(f))
            .when_some(self.render_palette(cx), |d, p| d.child(p))
            .when_some(self.render_setup(cx), |d, p| d.child(p))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests;
