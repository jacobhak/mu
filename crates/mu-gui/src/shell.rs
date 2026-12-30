//! The window shell: the tabs (each a tile tree and two bars, `tiling.rs`), the session entities behind the session
//! tiles, the other views' entities (`tile_views.rs`), the palette and the floating request panel over the window,
//! focus, and the window's keys. `render_tile` is the one place that knows the view kinds.
//!
//! `let _ = this.update(..)` in a task: the error is the shell or its window having closed while the task waited, and
//! then there is nothing left to update.

use crate::binding::Target;
use crate::bridge::{HostProxy, Session};
use crate::guard;
use crate::hosts::{HostConn, HostOut};
use crate::hub::{Hub, HubEvent};
use crate::keys::{self, Prim, Run};
use crate::launch::{self, AgentRow, Started};
use crate::layouts::{self, LayoutNode, Layouts};
use crate::menus;
use crate::notify::{self, Event, Notifier, Seen};
use crate::palette::{self, Item, Kind, Mode, Outcome, Palette};
use crate::places::DraftHost;
use crate::session::{DraftSettings, SessionEvent, SessionView};
use crate::settings::config;
use crate::setup::{self, Act, Delete, Setup};
use crate::theme::{Theme, metrics, ty};
use crate::tile_views::{TileEvent, TileView};
use crate::tiling::{Axis, Bar, BarMode, Dir, Focus, Node, Rect, Side, Tab, TileId};
use crate::ux::{self, Refusal, Sentence};
use crate::views::agents::{Listing, Outcome as AgentOutcome, Shape as AgentShape};
use crate::views::floating::{self, FloatingPanel, Press, WaitingRef};
use crate::views::line::{Line, LineEvent};
use crate::views::quicklook;
use crate::views::{Icon, ViewCtx, dim, icon, separator, small, text_field, ui};
use crate::watch::{self, Roster};
use crate::windows;
use crate::workspace::{SavedAttach, SavedSession};
use crate::zoom::{self, pt};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, Context, Div, Entity, FocusHandle, Focusable, KeyDownEvent, MouseDownEvent, Pixels, Point,
    Render, Subscription, WeakEntity, Window, WindowControlArea, div,
};
use mu_base::config::{AgentGroup, AgentScope, Configs, MuGui, MuNotify, NotifyKind, OpenSession};
use mu_base::events::Command;
use mu_base::message::UserInput;
use mu_base::wire::Role;
use mu_common::paths::{self, Home};
use mu_front::agent_view::{AgentView, Retention};
use mu_front::attach::Link;
use mu_front::block::{BlockId, Fold, ImageRef};
use mu_front::flow::Tag;
use mu_front::host::sessions::{
    ACTION_WAIT, Actions, LiveRow, Maintain, MaintainArgs, MaintainResult, NewAgentArgs, maintain, run_action,
    start_on_remote,
};
use mu_front::host::startup::{self, ImportOffer, Startup};
use mu_front::host::{Pushed, decode};
use mu_front::keymap::{self, Keymap};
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

pub(super) const UNOWNED_PR: SessionKey = SessionKey(u64::MAX);

/// What a tile or a bar shows.
#[derive(Clone, Debug, PartialEq)]
pub enum ViewKind {
    PullRequests,
    /// A session: its transcript, requests and composer.
    Session(SessionKey),
    /// The agent list.
    Agents,
    /// Usage across the window's profile.
    Usage,
    /// The jobs of the session the focus has reached.
    Jobs {
        session: SessionKey,
    },
    /// The session's pull request: its checks, reviews, comments and stack. It follows the last focused session.
    Pr {
        session: SessionKey,
    },
    PrDiff {
        session: SessionKey,
    },
    /// A review of the session's branch. Unpinned, it follows the last focused session.
    Review {
        session: SessionKey,
        pinned: bool,
    },
    /// The plan of the session. Unpinned, it follows the last focused session.
    Plan {
        session: SessionKey,
        pinned: bool,
    },
    /// The files the session touched. Unpinned, it follows the last focused session.
    Files {
        session: SessionKey,
        pinned: bool,
    },
    /// A subagent job's transcript.
    SubagentTranscript {
        session: SessionKey,
        job: String,
    },
    /// A tool call's full output.
    ToolOutput {
        session: SessionKey,
        block: BlockId,
    },
    /// The memory editor, on `file` (the first memory file the plugin lists when none is named).
    Memory {
        session: SessionKey,
        file: Option<PathBuf>,
    },
}

impl ViewKind {
    /// The session the view shows, if it shows one.
    pub fn session(&self) -> Option<SessionKey> {
        match self {
            ViewKind::Agents | ViewKind::Usage | ViewKind::PullRequests => None,
            ViewKind::Session(s) => Some(*s),
            ViewKind::Jobs { session }
            | ViewKind::PrDiff { session }
            | ViewKind::Pr { session }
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
            ViewKind::Jobs { .. } | ViewKind::Pr { .. } => true,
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
            | ViewKind::Pr { session }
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
            ViewKind::Usage => "Usage",
            ViewKind::PullRequests => "Pull requests",
            ViewKind::Jobs { .. } => "Jobs",
            ViewKind::Pr { .. } => "Pull request",
            ViewKind::PrDiff { .. } => "PR diff",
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
    /// `[gui]`: the agent list's scope and limit, and what the agent number keys count.
    pub gui: MuGui,
}

/// The keys that resize a tile step by this share of the tab.
const STEP: f32 = 0.05;

fn host_os() -> gpui::OperatingSystem {
    if crate::keys::mac() { gpui::OperatingSystem::Mac } else { gpui::OperatingSystem::Linux }
}

/// A directory as a tab names it: its last component, `~` for the home directory.
fn project_name(cwd: &Path) -> Option<String> {
    if std::env::var_os("HOME").is_some_and(|h| Path::new(&h) == cwd) {
        return Some("~".into());
    }
    cwd.file_name().map(|n| n.to_string_lossy().into_owned())
}

/// A pane of the split view. Panes meet at 1 pt dividers (HIG split-views#macOS), so they have no corners, borders
/// or shadows of their own.
fn panel() -> Div {
    div().relative().overflow_hidden()
}

/// The divider between panes.
fn divider(t: &Theme, axis: Axis) -> Div {
    let d = div().flex_none().bg(t.separator);
    match axis {
        Axis::Row => d.w(pt(metrics::DIVIDER)).h_full(),
        Axis::Col => d.h(pt(metrics::DIVIDER)).w_full(),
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

struct QuickLook {
    viewer: Entity<quicklook::Viewer>,
    focus: FocusHandle,
    /// A remote transcript image: keep its source until the bytes arrive.
    loading: Option<(SessionKey, BlockId, usize)>,
    _viewer_sub: Subscription,
    _keys: Subscription,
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
    note: Option<Sentence>,
    palette: Option<Overlay>,
    app_menu: Option<app_menu::AppMenu>,
    palette_generation: u64,
    /// The `Add Remote…` form, and the draft waiting for the remote it added to be listed.
    add_remote: Option<add_remote::AddRemote>,
    added_remote: Option<(SessionKey, String)>,
    /// First-run setup of the drafts, and the gate on their first message.
    onboarding: onboarding::Onboarding,
    quick_look: Option<QuickLook>,
    /// The session the floating panel shows.
    float: Option<SessionKey>,
    /// The panel's session has had a request since it was opened: once it has none, the panel closes itself.
    float_saw_request: bool,
    notifier: Notifier,
    /// The clicks on posted notifications, until `listen` takes them.
    clicks: Option<UnboundedReceiver<notify::Click>>,
    /// Sessions with an event the window did not show since they were last shown: the `Unread` badge.
    unread: BTreeSet<SessionKey>,
    /// The agent list: the last poll's rows, and the observers of the listed agents no tile shows.
    roster: Roster,
    /// Rows a scene shows in place of the roster's.
    fixed_rows: Option<Listing>,
    /// The agent list's folded projects and opened "Show more" rows (its `project_rows` is `[gui]`'s).
    agent_shape: AgentShape,
    /// What this profile's windows share (the poll, the followers and their notifications, the history).
    hub: Entity<Hub>,
    _hub: Subscription,
    /// The connections to the hosts' processes (`mu host --stdio`), by host name; started on first use.
    hosts: BTreeMap<String, HostConn>,
    /// Row keys for stored sessions opened before an agent is bound.
    opened: BTreeMap<SessionKey, String>,
    /// The sessions with an archive request in flight.
    acting: BTreeSet<lifecycle::Place>,
    undo: Option<lifecycle::Undo>,
    /// By remote, the listed agents and their last writes as of the last read of its sessions that worked.
    asked: BTreeMap<String, Vec<(String, i64)>>,
    /// The remotes whose sessions are being read now.
    reading: BTreeSet<String>,
    /// The remotes whose last read failed, which has been said.
    unread_hosts: BTreeSet<String>,
    /// Draft sessions displaced from a tile when switching to another session: kept alive so neither the draft nor
    /// its composer text is lost, and listed in the sidebar until explicitly closed or promoted to a live agent.
    parked_drafts: BTreeSet<SessionKey>,
    /// Unsent composer text saved when a live session is detached from all tiles, keyed by its row key, and restored
    /// when the session is opened again.
    composer_drafts: HashMap<String, UserInput>,
    /// The remotes whose update runs now.
    updating: BTreeSet<String>,
    /// Sessions whose tile the user closed, until `release` sees whether any tile still shows them.
    closing: BTreeSet<SessionKey>,
    /// Candidates for `[gui] close_agent`, checked against remaining tiles before prompting or stopping.
    closed: Vec<Closed>,
    /// Sessions whose agent is being started (a resume), and since when: the workspace is not written until each
    /// has told its session file (or half a minute has passed), as its tile has no agent to be saved by before.
    starting: BTreeMap<SessionKey, Instant>,
    /// Sessions whose dead agent is being restarted in place, stamped so Cancel drops the in-flight start.
    restarting: BTreeMap<SessionKey, Instant>,
    /// The workspace is recorded as it changes (the app; not a scene or a test).
    persist: bool,
    /// The workspace last recorded.
    ws_last: Option<crate::workspace::Workspace>,
    activation: Option<Subscription>,
    /// The setup flows, and the panel's focus, which takes the keys while it is open.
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
    /// The client-side decorations a scene draws in place of the window's own.
    pub(crate) scene_csd: Option<crate::decorations::Csd>,
    left_bar_width: f32,
    right_bar_width: Option<f32>,
    /// The setup panel's text field when the screen has one that is not a secret.
    setup_line: Option<Entity<Line>>,
    _setup_line_sub: Option<Subscription>,
    /// The tab's previous name while renaming it, so Esc restores it.
    rename_before: Option<Option<String>>,
    /// Incremented on every profile switch so stale background polls/writes/loads are ignored.
    profile_generation: u64,
    /// The profile this window runs under: its config, state files and every child it starts.
    home: Home,
    /// The pull requests of the sessions (`shell/prs.rs`).
    prs: prs::Prs,
    quotas: Option<(Entity<Quotas>, Subscription)>,
    /// Last `[theme] source` applied from `config.toml`, so unrelated config reloads keep `/theme`.
    last_theme_source: String,
    /// Last `[keys]` applied from `config.toml`, to skip rebuilding keymaps on unrelated edits.
    last_keys: mu_base::config::MuKeys,
}

#[derive(Clone, Debug, PartialEq)]
struct Closed {
    row: String,
    title: String,
    host: String,
}

/// The target and starting geometry of a resize gesture.
enum Drag {
    Split {
        path: Vec<bool>,
        axis: Axis,
        bounds: Rc<Cell<Bounds<Pixels>>>,
    },
    LeftBar {
        start_x: Pixels,
        width: f32,
    },
    RightBar {
        start_x: Pixels,
        width: f32,
    },
    /// A press on the tab bar of a client-decorated window: its first drag moves the window.
    Window,
}

impl Focusable for Shell {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Shell {
    /// A shell with no tab yet: `new_tab` opens the first one.
    pub fn new(
        km: Rc<Keymap>,
        theme: Theme,
        opts: AgentOptions,
        layouts: Layouts,
        home: Home,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (clicks_tx, clicks) = unbounded_channel();
        let setup = Setup::new(km.clone());
        let notify_switches = opts.notify;
        let (hub, _hub) = Self::join_hub(&home, notify_switches, window, cx);
        let last_theme_source = theme.name.to_string();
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
            app_menu: None,
            palette_generation: 0,
            add_remote: None,
            added_remote: None,
            onboarding: onboarding::Onboarding::gating(),
            quick_look: None,
            float: None,
            float_saw_request: false,
            notifier: Notifier::new(notify_switches, Box::new(notify::Os), clicks_tx),
            clicks: Some(clicks),
            unread: BTreeSet::new(),
            roster: hub.read(cx).roster().clone(),
            fixed_rows: None,
            agent_shape: AgentShape::default(),
            hub,
            _hub,
            hosts: BTreeMap::new(),
            opened: BTreeMap::new(),
            acting: BTreeSet::new(),
            undo: None,
            asked: BTreeMap::new(),
            reading: BTreeSet::new(),
            unread_hosts: BTreeSet::new(),
            parked_drafts: BTreeSet::new(),
            composer_drafts: HashMap::new(),
            updating: BTreeSet::new(),
            closing: BTreeSet::new(),
            closed: Vec::new(),
            starting: BTreeMap::new(),
            restarting: BTreeMap::new(),
            persist: false,
            ws_last: None,
            activation: None,
            setup,
            setup_focus: cx.focus_handle(),
            setup_key: None,
            web_reply: None,
            offered: BTreeSet::new(),
            offers: VecDeque::new(),
            layouts,
            drag: None,
            scene_csd: None,
            left_bar_width: metrics::LEFT_BAR_W,
            right_bar_width: None,
            setup_line: None,
            _setup_line_sub: None,
            rename_before: None,
            profile_generation: 0,
            home,
            prs: prs::Prs::off(),
            quotas: None,
            last_theme_source,
            last_keys: Default::default(),
        }
    }

    /// The profile's hub, joined as a member; its events reach the window.
    fn join_hub(
        home: &Home,
        notify: MuNotify,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<Hub>, Subscription) {
        let weak = cx.weak_entity();
        let hub = Hub::join(cx, home, notify, weak);
        let sub = cx.subscribe_in(&hub, window, |this, hub, ev: &HubEvent, window, cx| match ev {
            HubEvent::Polled { local, remote } => this.on_polled(*local, remote.as_ref(), window, cx),
            HubEvent::RecentProjectsChanged => this.feed_places(cx),
            HubEvent::Changed => {
                this.sync_prs(cx);
                this.push_listing(cx);
                cx.notify();
            }
            // A remote archive changes nothing a source lists, so its sessions are read again on a timer.
            HubEvent::Tick => this.learn_remote(true, window, cx),
            HubEvent::ConfigReloaded => {
                let res = hub.read(cx).reloaded_config().cloned();
                match res {
                    Some(Ok(cfg)) => this.apply_config(&cfg, window, cx),
                    Some(Err(errs)) => {
                        if let Some(first) = errs.first() {
                            this.note = Some(format!("config reload failed: {first}").into());
                            cx.notify();
                        }
                    }
                    None => {}
                }
            }
        });
        (hub, sub)
    }

    /// The hub this window shares with the others on its profile (the tests).
    #[cfg(test)]
    pub(crate) fn hub(&self) -> Entity<Hub> {
        self.hub.clone()
    }

    /// The palette this window draws with (the tests).
    #[cfg(test)]
    pub(crate) fn theme_name(&self) -> &'static str {
        self.theme.name
    }

    /// The zoom this window draws at, in percent (the tests).
    #[cfg(test)]
    pub(crate) fn zoom_percent(&self) -> u16 {
        self.opts.gui.zoom
    }

    /// The keymap this window's keys are bound from (the tests).
    #[cfg(test)]
    pub(crate) fn keymap(&self) -> Rc<Keymap> {
        self.km.clone()
    }

    /// The profile this window runs under (the tests).
    #[cfg(test)]
    pub fn home(&self) -> &Home {
        &self.home
    }

    /// The `mu` binary under this window's profile.
    fn mu(&self) -> launch::Mu {
        launch::Mu::new(&self.home)
    }

    /// The shell the scenes draw: `tabs` over `sessions` (the views the session tiles show), with the focus the tabs
    /// set.
    #[cfg(feature = "shots")]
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
            gui: MuGui::default(),
        };
        let (hub, _hub) = Self::join_hub(&Home::from_env(), opts.notify, window, cx);
        let last_theme_source = theme.name.to_string();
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
            app_menu: None,
            palette_generation: 0,
            quick_look: None,
            float: None,
            float_saw_request: false,
            notifier: Notifier::quiet(),
            clicks: None,
            unread: BTreeSet::new(),
            roster: Roster::default(),
            fixed_rows: None,
            agent_shape: AgentShape::default(),
            hub,
            _hub,
            hosts: BTreeMap::new(),
            opened: BTreeMap::new(),
            acting: BTreeSet::new(),
            undo: None,
            asked: BTreeMap::new(),
            reading: BTreeSet::new(),
            unread_hosts: BTreeSet::new(),
            parked_drafts: BTreeSet::new(),
            composer_drafts: HashMap::new(),
            updating: BTreeSet::new(),
            closing: BTreeSet::new(),
            closed: Vec::new(),
            starting: BTreeMap::new(),
            restarting: BTreeMap::new(),
            persist: false,
            ws_last: None,
            activation: None,
            add_remote: None,
            added_remote: None,
            onboarding: Default::default(),
            setup: Setup::new(scene_km),
            setup_focus: cx.focus_handle(),
            setup_key: None,
            web_reply: None,
            offered: BTreeSet::new(),
            offers: VecDeque::new(),
            layouts: Layouts::empty(),
            drag: None,
            scene_csd: None,
            left_bar_width: metrics::LEFT_BAR_W,
            right_bar_width: None,
            setup_line: None,
            _setup_line_sub: None,
            rename_before: None,
            profile_generation: 0,
            home: Home::from_env(),
            prs: prs::Prs::off(),
            quotas: None,
            last_theme_source,
            last_keys: Default::default(),
        };
        s.after_change(window, cx);
        s
    }

    /// Opens a tab with a new session, started as a new agent.
    pub fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_draft_tab(window, cx);
    }

    /// A tab with a new draft; the draft's key.
    fn new_draft_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> SessionKey {
        let key = self.new_draft(window, cx);
        self.push_tab(ViewKind::Session(key));
        self.after_change(window, cx);
        key
    }

    /// A new tab showing `kind`, which comes forward. It shows the window's left bar like the others.
    pub(super) fn push_tab(&mut self, kind: ViewKind) {
        let mut tab = Tab::new(kind);
        if let Some(cur) = self.tabs.get(self.active) {
            tab.adopt_left(cur.left.clone(), cur.left_on);
        }
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
    }

    /// The left bar is the window's: every tab takes the active tab's, whichever tab changed it.
    fn share_left_bar(&mut self) {
        let Some(cur) = self.tabs.get(self.active) else { return };
        let (left, on) = (cur.left.clone(), cur.left_on);
        for (i, tab) in self.tabs.iter_mut().enumerate() {
            if i != self.active && (tab.left_on != on || tab.left != left) {
                tab.adopt_left(left.clone(), on);
            }
        }
    }

    /// Shows tab `n`. A focus on the left bar stays on it.
    fn switch_tab(&mut self, n: usize) {
        let on_bar = self.tabs.get(self.active).is_some_and(|t| t.focus == Focus::Bar(Side::Left));
        self.active = n;
        if on_bar {
            self.tab_mut().set_focus(Focus::Bar(Side::Left));
        }
    }

    /// A session with no agent: a draft, which shows its settings and starts an agent at its first message. It needs
    /// no session and no bridge, and closing it costs nothing.
    fn new_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) -> SessionKey {
        let preferred = match &self.hub.read(cx).last_used_host {
            DraftHost::Remote(name) if self.roster.targets.contains_key(name) => DraftHost::Remote(name.clone()),
            _ => DraftHost::Local,
        };
        self.new_draft_on(preferred, None, window, cx)
    }

    /// A draft tile targeting `host` (and optional `dir`), wired to that host's `mu host --stdio` process.
    pub(super) fn new_draft_on(
        &mut self,
        host: DraftHost,
        dir: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SessionKey {
        let key = self.new_session(window, cx);
        let proxy = self.host_for(&host, window, cx);
        let settings = self.opts.draft.clone();
        if let Some(view) = self.sessions.get(&key).cloned() {
            view.update(cx, |v, cx| v.make_draft(settings, proxy, window, cx));
        }
        self.feed_places(cx);
        if (host != DraftHost::Local || dir.is_some())
            && let Some(view) = self.sessions.get(&key)
        {
            view.update(cx, |v, cx| v.set_draft_host(host, dir, cx));
        }
        self.show_default_models(window, cx);
        key
    }

    /// The host process proxy for `host`: this machine's host process, or a remote's (`roster.host_commands`, falling
    /// back to an already-attached session on that remote).
    fn host_for(&mut self, host: &DraftHost, window: &mut Window, cx: &mut Context<Self>) -> Option<HostProxy> {
        match host {
            DraftHost::Local => Some(self.local_host(window, cx)),
            DraftHost::Remote(name) => self.remote_host(name, window, cx),
        }
    }

    /// A remote's host process (`mu host --stdio`), started on first use from `roster.host_commands`.
    fn remote_host(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) -> Option<HostProxy> {
        if let Some(conn) = self.hosts.get(name) {
            return Some(conn.proxy.clone());
        }
        if let Some(cmd) = self.roster.host_commands.get(name).cloned() {
            let link = Link::new(&self.home, cmd, None);
            return Some(self.start_host(name.to_string(), HostConn::start(link), window, cx));
        }
        self.sessions
            .values()
            .find(|v| !v.read(cx).is_draft() && v.read(cx).host_name() == name)
            .and_then(|v| v.read(cx).host())
    }

    /// This machine's host process, started on first use: its proxy answers host calls with no session behind
    /// them, and what it pushes goes to the setup flow.
    pub fn local_host(&mut self, window: &mut Window, cx: &mut Context<Self>) -> HostProxy {
        let name = mu_common::host::name();
        if let Some(conn) = self.hosts.get(&name) {
            return conn.proxy.clone();
        }
        let started = HostConn::local(&self.mu());
        self.start_host(name, started, window, cx)
    }

    fn start_host(
        &mut self,
        name: String,
        started: std::io::Result<(HostConn, tokio::sync::mpsc::UnboundedReceiver<HostOut>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> HostProxy {
        match started {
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
                self.note = Some(format!("Cannot start the host: {e}").into());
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
                self.note = Some(
                    format!("The host {name} is not reachable ({why}); trying again in {} s", retry.as_secs()).into(),
                );
                cx.notify();
            }
            HostOut::Notice(text) => {
                self.note = Some(format!("{name}: {}", Sentence::new(&text)).into());
                cx.notify();
            }
            HostOut::Connected(_) => cx.notify(),
        }
    }

    /// A draft's first message: starts an agent in the background and attaches the tile to it. A failure puts the
    /// message back in the composer and says why in the dock.
    #[allow(clippy::too_many_arguments)]
    fn start_draft(
        &mut self,
        key: SessionKey,
        stamp: Instant,
        start: launch::AgentStart,
        cwd: PathBuf,
        host: DraftHost,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let DraftHost::Remote(name) = host {
            return self.start_remote_draft(key, stamp, name, start, cwd, window, cx);
        }
        let mu = self.mu();
        let project = cwd.clone();
        cx.spawn_in(window, async move |this, cx| {
            let started = guard::spawn(cx.background_executor(), move || {
                start_recorded(mu, |mu| launch::start_agent(mu, &cwd, &start))
            })
            .await;
            ux::gone::update_in(&this, cx, |this, window, cx| {
                // A start the tile gave up on (`Cancel`) is not attached: its agent is stopped.
                if this.starting.get(&key) != Some(&stamp) {
                    // gate: allow(swallowed-error) the user cancelled this start: its failure has no tile to show in
                    let Ok((id, mu)) = started else { return };
                    this.stop_unattached(mu, id, cx);
                    return;
                }
                this.starting.remove(&key);
                match started {
                    Ok((id, mu)) => {
                        this.hub.update(cx, |h, cx| h.remember_project(DraftHost::Local, project, cx));
                        this.attach(key, id, true, &mu, window, cx);
                    }
                    Err(why) => {
                        if let Some(view) = this.sessions.get(&key).cloned() {
                            view.update(cx, |v, cx| v.start_failed_draft(why, window, cx));
                        }
                    }
                }
            });
        })
        .detach();
    }

    /// A draft's first message on remote `name`: the source's `new` command starts an agent in `dir` there, off the
    /// UI thread, and the tile attaches to the row it prints. The agent is not recorded as one the app started, so
    /// quitting never stops it.
    #[allow(clippy::too_many_arguments)]
    fn start_remote_draft(
        &mut self,
        key: SessionKey,
        stamp: Instant,
        name: String,
        start: launch::AgentStart,
        dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let argv = self.roster.targets.get(&name).cloned();
        let host = DraftHost::Remote(name.clone());
        let mut args = vec!["--dir".to_string(), dir.display().to_string()];
        // The model is the host's own default unless the draft's chip was changed from this machine's, or setup
        // chose it for this session.
        let pinned = self.onboarding.pinned.contains(&key);
        if let Some(model) = start.model.filter(|m| pinned || Some(m) != self.opts.draft.start.model.as_ref()) {
            args.extend(["--model".to_string(), model]);
        }
        let home = mu_common::paths::home();
        let profile = self.home.clone();
        cx.spawn_in(window, async move |this, cx| {
            let started = guard::spawn(cx.background_executor(), move || {
                start_on_remote_blocking(&profile, argv, NewAgentArgs { remote: name, args }, &home)
            })
            .await;
            ux::gone::update_in(&this, cx, |this, window, cx| {
                if this.starting.get(&key) != Some(&stamp) {
                    return;
                }
                this.starting.remove(&key);
                let attached = started.and_then(|(row, actions)| {
                    let project = row.live.cwd.clone().unwrap_or(dir);
                    this.attach_started(key, row, actions, window, cx)?;
                    this.hub.update(cx, |h, cx| h.remember_project(host, project, cx));
                    Ok(())
                });
                if let Err(why) = attached
                    && let Some(view) = this.sessions.get(&key).cloned()
                {
                    view.update(cx, |v, cx| v.start_failed_draft(why, window, cx));
                }
            });
        })
        .detach();
    }

    /// The tile of a draft attaches to the agent a remote just started: its actions are kept, the list shows it at
    /// once, and the tile controls it.
    fn attach_started(
        &mut self,
        key: SessionKey,
        row: LiveRow,
        actions: Actions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let link = remote_link(&self.home, &row)?;
        let row_key = watch::row_key(&row);
        let saved = saved_remote(&row);
        self.roster.actions.insert(watch::remote_key(&row), actions);
        if !self.roster.remote.iter().any(|r| watch::row_key(r) == row_key) {
            self.roster.remote.push(row);
        }
        if let Some(saved) = saved {
            self.bind_remote(key, &row_key, saved, cx);
        }
        self.attach_link(key, None, link, Role::Control, window, cx);
        self.hub.read(cx).refresh_sources();
        self.push_listing(cx);
        Ok(())
    }

    fn bind_remote(&self, key: SessionKey, row: &str, saved: SavedSession, cx: &mut Context<Self>) {
        if let Some(view) = self.sessions.get(&key) {
            view.update(cx, |v, _| {
                if let Some(host) = saved.attach.as_ref().and_then(|a| a.host.clone()) {
                    v.set_host_name(host);
                }
                v.set_cwd(saved.cwd.clone());
                v.bind(Target::remote(row, saved));
            });
        }
    }

    /// The agent `id` in a session tile, attaching one first unless a session already has it. The caller puts the key
    /// in a tile.
    pub fn attach_agent(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) -> SessionKey {
        let existing = self.sessions.iter().find(|(_, v)| v.read(cx).agent_id() == Some(id.as_str())).map(|(k, _)| *k);
        if let Some(key) = existing {
            return key;
        }
        let key = self.new_session(window, cx);
        let mu = self.mu();
        self.attach(key, id.clone(), false, &mu, window, cx);
        self.restore_composer_draft(key, &id, window, cx);
        key
    }

    /// A session of this window shows the agent `id`.
    fn shows_agent(&self, id: &str, cx: &App) -> bool {
        self.sessions.values().any(|v| v.read(cx).agent_id() == Some(id))
    }

    /// Another window of this profile shows the row `key`: that window comes forward on its tile, and nothing is
    /// attached here. A draft is only ever its own window's.
    pub(crate) fn bring_forward_elsewhere(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        if key.starts_with(watch::DRAFT_KEY) {
            return false;
        }
        let Some((entry, session)) = crate::windows::showing(cx, &self.home, key, cx.entity_id()) else {
            return false;
        };
        let Some(shell) = entry.shell() else { return false };
        ux::gone::window(&entry.handle, cx, |_, window, cx| {
            shell.update(cx, |s, cx| s.focus_session(session, window, cx));
        });
        true
    }

    /// Opens the agent `id` (from the palette or the agent list), attaching one first if needed.
    pub fn show_agent(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.shows_agent(&id, cx) && self.bring_forward_elsewhere(&id, cx) {
            return;
        }
        let key = self.attach_agent(id, window, cx);
        self.open_session(key, None, window, cx);
        self.after_change(window, cx);
    }

    fn new_session(&mut self, window: &mut Window, cx: &mut Context<Self>) -> SessionKey {
        let key = SessionKey(self.next_key);
        self.next_key += 1;
        let agent = AgentView::new(self.opts.show_thinking, self.opts.smooth)
            .with_blobs(self.home.clone())
            .with_fold(self.opts.fold)
            .with_retention(Retention::Window { cap: mu_front::limits::WINDOW_CAP_BYTES })
            .with_notify(self.opts.notify);
        let (km, t) = (self.km.clone(), self.theme.clone());
        let home = self.home.clone();
        let view = cx.new(|cx| SessionView::new(agent, km, t, home, window, cx));
        let hints = self.opts.gui.shortcut_hints;
        view.update(cx, |v, cx| v.set_hints(hints, cx));
        view.update(cx, |v, cx| v.set_ask_layout(self.opts.gui.ask_layout, cx));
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
        mu: &launch::Mu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let link = launch::link_to(mu, &id);
        if !self.attach_link(key, Some(id.clone()), link, Role::Control, window, cx) && started {
            self.stop_unattached(mu.clone(), id, cx);
        }
    }

    /// No tile will ever show this agent: it is stopped and forgotten, not left running.
    fn stop_unattached(&mut self, mu: launch::Mu, id: String, cx: &mut Context<Self>) {
        guard::spawn(cx.background_executor(), move || {
            // gate: allow(destructive-without-confirmed) cleans up an agent this app just started that no tile shows
            if launch::stop_agent(&mu, &id).is_ok() {
                // Best effort: an id left in the file names an agent that is stopped, which quitting finds
                // nothing to stop.
                // gate: allow(destructive-without-confirmed) forgets an agent this app just stopped itself
                ux::best_effort(Started::remove(&Started::path(mu.home()), &id));
            }
        })
        .detach();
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
        self.finish_attach(key, id, Session::start_as(link, role), window, cx)
    }

    fn finish_attach(
        &mut self,
        key: SessionKey,
        id: Option<String>,
        started: std::io::Result<Session>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match started {
            Ok(session) => {
                let restartable = self.is_restartable_remote(key, cx);
                if let Some(view) = self.sessions.get(&key).cloned() {
                    let updatable = self.offers_update(view.read(cx).host_name());
                    view.update(cx, |v, cx| {
                        if let Some(id) = id {
                            v.set_agent_id(id);
                        }
                        v.set_updatable(updatable, cx);
                        v.set_restartable(restartable, cx);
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
        self.starting.remove(&key);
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
            self.switch_tab(n);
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
        if self.palette.is_some() || self.setup.open() || self.add_remote.is_some() || self.setup_sheet_open() {
            None
        } else if self.float.is_some() {
            self.float
        } else {
            self.focused_session()
        }
    }

    /// The user acted in the window: the session that has the focus tells its agent the user is there.
    fn pulse_presence(&self, cx: &mut Context<Self>) {
        if let Some(view) = self.shown_session().and_then(|k| self.sessions.get(&k)) {
            view.update(cx, |v, _| v.pulse_presence());
        }
    }

    /// What the tile views and the sessions are told after anything changed: the dropped entities go, the new ones
    /// are made, and each view learns whether it has the focus.
    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.share_left_bar();
        self.release(cx);
        self.settle_closed(window, cx);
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
            let floating = self.float == Some(*key);
            view.update(cx, |v, cx| {
                v.set_visible(shown, window, cx);
                v.set_floating(floating, cx);
                v.set_tile(on && self.quick_look.is_none() && self.app_menu.is_none(), dimmed, window, cx)
            });
        }
        self.sync_prs(cx);
        self.push_listing(cx);
        self.sync_views(window, cx);
        self.sync_onboarding(window, cx);
        self.focus_now(window, cx);
        self.sync_menus(window, cx);
        self.persist_workspace(window, cx);
    }

    /// The check marks of the menu bar for this window: the active tab's sidebars and the shown session's display
    /// switches; none while the window has no tab.
    fn menu_marks(&self, cx: &App) -> menus::Marks {
        let Some(tab) = self.tabs.get(self.active) else { return menus::Marks::default() };
        let shown = self.shown_session().or(tab.last_session).and_then(|k| self.sessions.get(&k));
        let (thinking, expanded) = shown.map_or((false, false), |v| {
            let agent = v.read(cx).agent();
            (agent.thinking_default(), agent.default_fold.expanded())
        });
        let methods = self.shown_session().or(tab.last_session).and_then(|session| {
            self.views
                .iter()
                .find(|h| h.kind == ViewKind::Pr { session })?
                .view
                .read(cx)
                .pr_panel()?
                .read(cx)
                .menu_methods(cx)
        });
        menus::Marks { left_bar: tab.left_on, right_bar: tab.right_on, thinking, expanded, methods }
    }

    /// The menu bar's check marks follow the window the user is in: another window's changes leave it alone.
    fn sync_menus(&self, window: &Window, cx: &mut Context<Self>) {
        if !self.tabs.is_empty() && windows::is_front(cx, window) {
            let marks = self.menu_marks(cx);
            menus::show(cx, marks);
        }
    }

    /// This window is the one the user is in: the app's keys, menus and zoom are its profile's. The keys are bound
    /// again only when this window's differ from the ones in effect.
    pub(super) fn take_app(&self, cx: &mut Context<Self>) {
        crate::zoom::follow(cx, self.opts.gui.zoom);
        let marks = self.menu_marks(cx);
        if crate::keys::follow(cx, &self.km) {
            menus::set_menus(cx, marks);
        } else {
            menus::show(cx, marks);
        }
    }

    /// Parks a draft session that was replaced in a tile by another view so neither the draft nor its composer text
    /// is lost when switching sessions. Empty drafts are not parked.
    pub(super) fn park_displaced_draft(&mut self, old: Option<ViewKind>, new: &ViewKind, cx: &App) {
        if let ViewKind::Session(k) = new {
            self.parked_drafts.remove(k);
        }
        if let Some(ViewKind::Session(k)) = old
            && ViewKind::Session(k) != *new
            && self.sessions.get(&k).is_some_and(|v| v.read(cx).has_draft_content(cx))
        {
            self.parked_drafts.insert(k);
        }
    }

    /// Restores any unsent composer text that was saved when `row_key` was previously detached.
    pub(super) fn restore_composer_draft(
        &mut self,
        session: SessionKey,
        row_key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(draft) = self.composer_drafts.remove(row_key)
            && let Some(view) = self.sessions.get(&session).cloned()
        {
            view.update(cx, |v, cx| v.restore_draft(draft, window, cx));
        }
    }

    /// The sessions no tab shows are dropped, which detaches them, except the floating panel's session and parked
    /// draft sessions. Unsent composer text on a detached live session is saved and restored if opened again.
    fn release(&mut self, cx: &App) {
        self.parked_drafts.retain(|k| self.sessions.get(k).is_some_and(|v| v.read(cx).has_draft_content(cx)));
        let mut live: BTreeSet<SessionKey> =
            self.tabs.iter().flat_map(|t| t.views()).filter_map(ViewKind::session).collect();
        live.extend(self.float);
        live.extend(self.parked_drafts.iter().copied());
        for (k, view) in &self.sessions {
            if !live.contains(k) {
                let s = view.read(cx);
                if self.closing.contains(k)
                    && let Some(closed) = self.idle_agent_of(s)
                {
                    self.closed.push(closed);
                }
                let row_key = self.opened.get(k).cloned().or_else(|| s.row_key());
                if let Some(rk) = row_key {
                    let draft = s.composer_draft(cx);
                    if draft.text.is_empty() && draft.images.is_empty() {
                        self.composer_drafts.remove(&rk);
                    } else {
                        self.composer_drafts.insert(rk, draft);
                    }
                }
            }
        }
        if self.add_remote.as_ref().is_some_and(|f| !live.contains(&f.session)) {
            self.add_remote = None;
        }
        self.added_remote.take_if(|(k, _)| !live.contains(k));
        self.release_onboarding(&live);
        if self.setup_key.is_some_and(|k| !live.contains(&k)) {
            self.setup_key = None;
            self.setup = Setup::new(self.km.clone());
        }
        self.closing.clear();
        self.sessions.retain(|k, _| live.contains(k));
        self.starting.retain(|k, _| live.contains(k));
        self.restarting.retain(|k, _| live.contains(k));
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
            let (t, km) = (self.theme.clone(), self.km.clone());
            let view = cx.new(|cx| TileView::new(kind.clone(), t, km, cx));
            let (hints, counts) = (self.opts.gui.shortcut_hints, self.opts.gui.jump_counts);
            view.update(cx, |v, cx| v.set_hints(hints, counts, cx));
            if kind == ViewKind::Usage {
                let host = self.local_host(window, cx);
                let home = self.home.clone();
                view.update(cx, |v, cx| v.start_usage(home, host, cx));
            }
            let sub = cx
                .subscribe_in(&view, window, |this, _, ev: &TileEvent, window, cx| this.on_tile_event(ev, window, cx));
            self.views.push(Held { kind, view, _sub: sub });
        }
    }

    /// Tells each view its session, its focus and whether it is a tile.
    fn sync_views(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else { return };
        let covered = self.quick_look.is_some()
            || self.app_menu.is_some()
            || self.palette.is_some()
            || self.float.is_some()
            || self.setup.open()
            || self.add_remote.is_some()
            || self.setup_sheet_open();
        let focused = if covered { None } else { tab.focused_view().cloned() };
        let tiles: Vec<ViewKind> = tab.tiles.values().cloned().collect();
        for h in &self.views {
            let is_focused = focused.as_ref() == Some(&h.kind);
            let session = h.kind.session().and_then(|k| self.sessions.get(&k).cloned());
            let wide = tiles.contains(&h.kind);
            // Only unfocused split tiles dim; sidebars stay full brightness so they remain readable and never flash.
            let dimmed = wide && focused.is_some() && !is_focused;
            h.view.update(cx, |v, cx| v.sync(session, is_focused, dimmed, wide, window, cx));
        }
    }

    /// The keyboard goes where the focus is: the palette's field, the setup panel, the floating session, the focused
    /// tile's view, or the shell's own keys when no session has them.
    fn focus_now(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.app_menu.is_some() {
            return;
        }
        if let Some(quick) = &self.quick_look {
            if !quick.focus.contains_focused(window, cx) {
                window.focus(&quick.focus, cx);
            }
            return;
        }
        // A field inside a handle holds the keys the handle's view takes: the focus stays there.
        if let Some(p) = &self.palette {
            let line_focus = p.line.read(cx).focus_handle(cx);
            if !line_focus.is_focused(window) {
                window.focus(&line_focus, cx);
            }
            return;
        }
        if self.setup.open() {
            if let Some(line) = &self.setup_line {
                let line_focus = line.read(cx).focus_handle(cx);
                if !line_focus.is_focused(window) {
                    window.focus(&line_focus, cx);
                }
            } else if !self.setup_focus.contains_focused(window, cx) {
                window.focus(&self.setup_focus, cx);
            }
            return;
        }
        if self.setup_keys_focus(window, cx) {
            return;
        }
        if let Some(form) = &self.add_remote {
            let (name, host) = (form.name.read(cx).focus_handle(cx), form.host.read(cx).focus_handle(cx));
            if !name.is_focused(window) && !host.is_focused(window) {
                window.focus(&name, cx);
            }
            return;
        }
        if let Some(key) = self.float {
            if let Some(view) = self.sessions.get(&key).cloned() {
                view.update(cx, |v, cx| v.ensure_focus(window, cx));
            }
            return;
        }
        let Some(tab) = self.tabs.get(self.active) else { return };
        let focused = tab.focused_view().cloned();
        if let Some(h) = focused.and_then(|k| self.views.iter().find(|h| h.kind == k)) {
            h.view.update(cx, |v, cx| v.focus_view(window, cx));
            return;
        }
        if self.shown_session().is_none() && !self.focus.is_focused(window) {
            window.focus(&self.focus, cx);
        }
    }

    /// Nothing has the keys (no focus, or only the shell's own handle, as after a click on blank space): the shown
    /// session's composer takes them, else the view the focus belongs to.
    pub fn focus_default(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.app_menu.is_some() {
            return;
        }
        if self.quick_look.is_some() {
            return self.focus_now(window, cx);
        }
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
        self.refresh_quick_look(key, cx);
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

    fn open_quick_look(
        &mut self,
        viewer: Entity<quicklook::Viewer>,
        loading: Option<(SessionKey, BlockId, usize)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.quick_look.is_some() {
            return;
        }
        let weak = cx.weak_entity();
        let id = window.window_handle().window_id();
        // Raw keystrokes go to Quick Look before the window keymap can dispatch app zoom or a tile command.
        let keys = cx.intercept_keystrokes(move |ev, window, cx| {
            if id != window.window_handle().window_id() {
                return;
            }
            ux::gone::update(&weak, cx, |this, cx| {
                let Some(quick) = &this.quick_look else { return };
                if keys::key_of(&ev.keystroke).is_some_and(|key| keys::is(&key, Prim::Cancel)) {
                    this.close_quick_look(window, cx);
                    cx.stop_propagation();
                } else if quick.viewer.update(cx, |viewer, cx| viewer.key(&ev.keystroke, window, cx)) {
                    cx.stop_propagation();
                }
            });
        });
        let viewer_sub = cx.observe(&viewer, |_, _, cx| cx.notify());
        let focus = cx.focus_handle();
        self.quick_look = Some(QuickLook { viewer, focus, loading, _viewer_sub: viewer_sub, _keys: keys });
        self.drag = None;
        self.after_change(window, cx);
    }

    fn close_quick_look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.quick_look.take().is_some() {
            window.focus(&self.focus, cx);
            self.after_change(window, cx);
        }
    }

    fn refresh_quick_look(&mut self, key: SessionKey, cx: &mut Context<Self>) {
        let Some(quick) = &mut self.quick_look else { return };
        let Some((source, block, index)) = quick.loading else { return };
        if source != key {
            return;
        }
        let image = self.sessions.get(&key).and_then(|v| v.read(cx).transcript_image(block, index));
        if let Some(image) = image.filter(|image| image.held()) {
            (quick.viewer, quick._viewer_sub) = Self::quick_viewer(image.clone(), index + 1, cx);
            quick.loading = None;
        }
    }

    fn quick_viewer(
        image: ImageRef,
        number: usize,
        cx: &mut Context<Self>,
    ) -> (Entity<quicklook::Viewer>, Subscription) {
        let viewer = cx.new(|cx| quicklook::Viewer::new(image, number, cx));
        let changed = cx.observe(&viewer, |_, _, cx| cx.notify());
        (viewer, changed)
    }

    /// What a session asks of the window: a list for the palette, or a native attach.
    fn on_session_event(&mut self, key: SessionKey, ev: &SessionEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            SessionEvent::ResumeRead { path, cwd } => {
                self.resume_read_session(key, path.clone(), cwd.clone(), window, cx)
            }
            SessionEvent::Lifecycle(intent) => {
                self.archive_tile(key, *intent, window, cx);
                self.after_change(window, cx);
            }
            SessionEvent::LifecycleRequest(request) => {
                self.request_tile(key, request.clone(), window, cx);
                self.after_change(window, cx);
            }
            SessionEvent::Membership(row) => {
                let remote = self.sessions.get(&key).and_then(|v| match v.read(cx).target() {
                    Some(Target::Remote { host, .. }) => Some(host.clone()),
                    _ => None,
                });
                self.hub.update(cx, |h, cx| h.apply_row(remote, row.clone(), cx));
            }
            SessionEvent::StartAgent { start, cwd, host } => {
                self.hub.update(cx, |hub, _| hub.last_used_host = host.clone());
                self.added_remote.take_if(|(k, _)| *k == key);
                let stamp = Instant::now();
                self.starting.insert(key, stamp);
                self.gated_start(key, stamp, start.clone(), cwd.clone(), host.clone(), window, cx)
            }
            SessionEvent::SetupStep(step) => self.setup_step(key, *step, window, cx),
            SessionEvent::FocusSetup => self.focus_card(key, window, cx),
            SessionEvent::CheckFirst => self.check_first(key, window, cx),
            SessionEvent::CancelStart => {
                self.starting.remove(&key);
                self.restarting.remove(&key);
            }
            SessionEvent::AddRemote => self.open_add_remote(key, window, cx),
            SessionEvent::PickedHost(host) => {
                self.added_remote.take_if(|(k, _)| *k == key);
                self.hub.update(cx, |hub, _| hub.last_used_host = host.clone());
                let proxy = self.host_for(host, window, cx);
                if let Some(view) = self.sessions.get(&key).cloned() {
                    view.update(cx, |v, cx| v.set_host(proxy, window, cx));
                }
                self.show_default_models(window, cx);
            }
            SessionEvent::PickedFolder(host, dir) => {
                self.hub.update(cx, |h, cx| h.remember_project(host.clone(), dir.clone(), cx));
            }
            SessionEvent::DraftHostFallback => {
                let proxy = Some(self.local_host(window, cx));
                if let Some(view) = self.sessions.get(&key).cloned() {
                    view.update(cx, |v, cx| v.set_host(proxy, window, cx));
                }
                self.show_default_models(window, cx);
            }
            SessionEvent::Picker { kind, items } => {
                self.open_palette(Mode::Narrow(*kind), items.clone(), Some(key), window, cx);
            }
            SessionEvent::QuickLook { image, number, block } => {
                let loading = block.filter(|_| !image.held()).map(|block| (key, block, *number - 1));
                if self.quick_look.is_none() {
                    let viewer = cx.new(|cx| quicklook::Viewer::new(image.clone(), *number, cx));
                    self.open_quick_look(viewer, loading, window, cx);
                    self.refresh_quick_look(key, cx);
                }
            }
            SessionEvent::QuickLookFile { file, title, mime, bytes } => {
                if self.quick_look.is_none() {
                    let viewer =
                        cx.new(|cx| quicklook::Viewer::from_file(file.clone(), title.clone(), mime, *bytes, cx));
                    self.open_quick_look(viewer, None, window, cx);
                }
            }
            SessionEvent::Attach(command) => self.attach_command(command.clone(), window, cx),
            SessionEvent::Notify { kind, detail } => self.on_notify(key, *kind, detail, window, cx),
            SessionEvent::Setup(start) => self.start_setup(key, *start, None, window, cx),
            SessionEvent::SetupCommand { name, arg } => self.start_setup_command(key, name, arg, window, cx),
            SessionEvent::WebSetup(reply) => {
                // Another call waiting on a flow is told no: one flow runs at a time.
                self.web_done(false);
                self.web_reply = reply.take();
                self.start_setup(key, setup::Start::Web, None, window, cx);
            }
            SessionEvent::Connected => self.connected_session(key, window, cx),
            SessionEvent::LocalSessionMoved { from, to } => {
                let path = Started::path(&self.home);
                let (from, to) = (from.clone(), to.clone());
                cx.spawn(async move |this, cx| {
                    let saved = guard::spawn(cx.background_executor(), move || Started::moved(&path, &from, &to)).await;
                    if let Err(why) = saved {
                        ux::gone::update(&this, cx, |this, cx| {
                            this.note = Some(format!("Cannot track the agent's new session: {why}").into());
                            cx.notify();
                        });
                    }
                })
                .detach();
                self.poll(cx);
            }
            SessionEvent::CloseTile => self.close_session_tile(key, window, cx),
            SessionEvent::NewAgent => self.new_agent_in_tile(key, window, cx),
            SessionEvent::RestartAgent => self.restart_agent(key, window, cx),
            SessionEvent::StopAgent => {
                let done = self.stop_session_agent(key, window, cx);
                self.refused(done);
            }
            SessionEvent::Remote(arg) => self.remote_command(key, arg, window, cx),
            SessionEvent::Move(destination) => self.confirm_move(key, destination, window, cx),
            SessionEvent::Reattach => self.reattach(key, window, cx),
            SessionEvent::UpdateHost(host) => self.update_remotes(vec![host.clone()], Some(key), window, cx),
            SessionEvent::OpenView(name) => {
                self.open_view(name, Some(key), cx);
                self.after_change(window, cx);
            }
            SessionEvent::OpenPrRef(pr) => self.open_pinned_pr(key, pr.clone(), window, cx),
            SessionEvent::TogglePr => {
                self.tab_mut().toggle_pr(key);
                self.after_change(window, cx);
            }
            SessionEvent::ReloadConfig => {
                self.hub.update(cx, |h, cx| h.reload_config(cx));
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
            while let Some(click) = clicks.recv().await {
                if this.update_in(cx, |s, window, cx| s.notification_clicked(click, window, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn notification_clicked(&mut self, click: notify::Click, window: &mut Window, cx: &mut Context<Self>) {
        match click {
            notify::Click::Session(key) => self.focus_session(key, window, cx),
            notify::Click::Pr { row, pr, profile_generation } if profile_generation == self.profile_generation => {
                self.open_notified_pr(&row, pr, window, cx);
            }
            notify::Click::Pr { .. } => {}
        }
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
        self.attach_link(key, None, Link::new(&self.home, command, None), Role::Control, window, cx);
        self.put_focused(ViewKind::Session(key), cx);
        self.after_change(window, cx);
    }

    // ------------------------------------------------------------------ what the tests read

    /// How many followers the app holds, and what the one of agent `id` has seen (the tests).
    #[cfg(test)]
    pub(crate) fn followers(&self, id: &str, cx: &App) -> (usize, Option<watch::AgentStatus>) {
        let w = self.hub.read(cx).watch().read(cx);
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

    #[cfg(test)]
    pub(crate) fn active_tab(&self) -> usize {
        self.active
    }

    /// The status bar's note (the tests).
    #[cfg(test)]
    pub(crate) fn note_text(&self) -> String {
        self.note.as_ref().map(ToString::to_string).unwrap_or_default()
    }

    /// The names of the window's tabs, `None` for one without a name (the tests).
    #[cfg(test)]
    pub(crate) fn tab_names(&self) -> Vec<Option<String>> {
        self.tabs.iter().map(|t| t.name.clone()).collect()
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

    /// The remotes that can start an agent, as the last poll found them (the tests).
    #[cfg(test)]
    pub(crate) fn remote_targets(&self) -> Vec<String> {
        let mut names: Vec<String> = self.roster.targets.keys().cloned().collect();
        names.sort();
        names
    }

    /// The ids the remotes' agents have in the last poll, as `/remote` takes them (the tests).
    #[cfg(test)]
    pub(crate) fn remote_agent_ids(&self) -> Vec<String> {
        self.roster.remote.iter().map(|r| r.agent_id()).collect()
    }

    fn cancel_rename(&mut self) {
        if let Some(tab) = self.tabs.get_mut(self.active)
            && tab.renaming
        {
            if let Some(before) = self.rename_before.take() {
                tab.name = before;
            }
            tab.renaming = false;
        }
    }

    fn focus_view(&mut self, f: Focus, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_rename();
        self.tab_mut().set_focus(f);
        self.after_change(window, cx);
    }

    fn bar_select(&mut self, side: Side, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_rename();
        let tab = self.tab_mut();
        let bar = match side {
            Side::Left => tab.left.as_mut(),
            Side::Right => tab.right.as_mut(),
        };
        if let Some(bar) = bar
            && idx < bar.views.len()
        {
            bar.selected = idx;
        }
        tab.set_focus(Focus::Bar(side));
        self.after_change(window, cx);
    }

    fn split(&mut self, axis: Option<Axis>, window: &mut Window, cx: &mut Context<Self>) -> ux::Outcome {
        let key = self.new_draft(window, cx);
        let kind = ViewKind::Session(key);
        if axis.is_some() {
            if self.tab().focused_tile().is_none() {
                let target = self.open_target();
                self.tab_mut().set_focus(Focus::Tile(target));
            }
            self.tab_mut().split(axis, kind);
        } else {
            self.place_session(kind, self.opts.gui.open_session, false, window, cx);
        }
        Ok(())
    }

    /// Puts `kind` in the focused tile, or in the focused bar's selected view. `false` when neither has the focus.
    pub(super) fn put_focused(&mut self, kind: ViewKind, cx: &App) -> bool {
        let old = {
            let tab = self.tab_mut();
            match tab.focus {
                Focus::Tile(i) if tab.tiles.contains_key(&i) => {
                    let prev = tab.tiles.insert(i, kind.clone());
                    let f = tab.focus;
                    tab.set_focus(f);
                    Some(prev)
                }
                Focus::Bar(side) => {
                    let bar = match side {
                        Side::Left => tab.left.as_mut(),
                        Side::Right => tab.right.as_mut(),
                    };
                    match bar {
                        Some(bar) if !bar.views.is_empty() => {
                            let sel = bar.selected.min(bar.views.len() - 1);
                            let prev = std::mem::replace(&mut bar.views[sel], kind.clone());
                            Some(Some(prev))
                        }
                        _ => None,
                    }
                }
                Focus::Tile(_) => None,
            }
        };
        let Some(prev) = old else { return false };
        self.park_displaced_draft(prev, &kind, cx);
        true
    }

    /// The tab's name, or else the project: the directory its first session works in (`~` for the home directory).
    fn tab_title(&self, n: usize, cx: &App) -> String {
        let tab = &self.tabs[n];
        tab.name
            .clone()
            .or_else(|| {
                let session = self.sessions.get(&tab.first_session()?)?;
                project_name(session.read(cx).cwd())
            })
            .unwrap_or_else(|| "New tab".into())
    }

    /// The window's actions. Keys the focused session takes itself never reach here. False when `name` is not an
    /// action of the shell's (Quit and Settings are the app's, `app.rs`).
    fn window_action(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match self.try_window_action(name, window, cx) {
            None => false,
            Some(done) => {
                if let Err(why) = done {
                    self.note = Some(why.to_string().into());
                    cx.notify();
                }
                true
            }
        }
    }

    /// A menu item that runs a slash command (`Rename Session…`, `Fork Session`) in the active session.
    fn menu_slash(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        match self.focused_session().or(self.tab().last_session).and_then(|k| self.sessions.get(&k)).cloned() {
            Some(view) => view.update(cx, |v, cx| v.send_slash(text, window, cx)),
            None => {
                self.note = Some("Focus a session first: the command runs in it.".into());
                cx.notify();
            }
        }
    }

    /// Forwards a `chat` action (from a menu or the palette) to the active session when focus is outside it.
    pub(super) fn run_chat_action(&mut self, run: &Run, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(key) = self.focused_session().or(self.tab().last_session) else {
            self.note = Some("Focus a session first: the command runs in it.".into());
            cx.notify();
            return true;
        };
        let Some(view) = self.sessions.get(&key).cloned() else { return false };
        let wants_focus = matches!(
            run.name,
            "model_picker"
                | "mode_picker"
                | "folder_picker"
                | "host_picker"
                | "reply"
                | "browse_transcript"
                | "edit_external"
                | "pop_queue"
        );
        if wants_focus
            && self.focused_session() != Some(key)
            && let Some((&id, _)) = self.tab().tiles.iter().find(|(_, k)| **k == ViewKind::Session(key))
        {
            self.tab_mut().set_focus(Focus::Tile(id));
            self.after_change(window, cx);
        }
        view.update(cx, |v, cx| v.on_run(run, window, cx));
        self.after_change(window, cx);
        true
    }

    /// `None` when `name` is no action of the shell's; else what the action did: a change, or why it did nothing.
    fn try_window_action(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) -> Option<ux::Outcome> {
        if self.tabs.is_empty() {
            return None;
        }
        self.note = None;
        let done = match name {
            "new_tab" => {
                self.new_tab(window, cx);
                Ok(())
            }
            "close_tab" => self.close_tab(),
            "next_tab" => self.go_tab_by(1),
            "prev_tab" => self.go_tab_by(self.tabs.len() - 1),
            "rename_tab" => {
                let title = self.tab_title(self.active, cx);
                self.rename_before = Some(self.tab().name.clone());
                let tab = self.tab_mut();
                tab.name = Some(title);
                tab.renaming = true;
                Ok(())
            }
            "split" => self.split(None, window, cx),
            "split_right" => self.split(Some(Axis::Row), window, cx),
            "split_down" => self.split(Some(Axis::Col), window, cx),
            "close_tile" => match self.tab().focus {
                Focus::Bar(_) => {
                    Err(Refusal::new("A sidebar has the focus, not a tile. Toggle the sidebar to hide it."))
                }
                Focus::Tile(_) => self.close_focused(),
            },
            "stop_agent" => match self.focused_session().or(self.tab().last_session) {
                Some(key) => self.stop_session_agent(key, window, cx),
                None => Err(Refusal::new("The focused tile is not a session: there is no agent to stop.")),
            },
            "archive_session" => match self.focused_session().or(self.tab().last_session) {
                Some(key) => {
                    self.archive_tile(key, crate::lifecycle::Intent::Toggle, window, cx);
                    Ok(())
                }
                None => Err(Refusal::new("The focused tile is not a session: there is nothing to archive.")),
            },
            "focus_next" => self.cycle_focus(true),
            "focus_prev" => self.cycle_focus(false),
            "focus_left" => self.move_focus(Dir::Left),
            "focus_right" => self.move_focus(Dir::Right),
            "focus_up" => self.move_focus(Dir::Up),
            "focus_down" => self.move_focus(Dir::Down),
            "swap_left" => self.swap_tile(Dir::Left),
            "swap_right" => self.swap_tile(Dir::Right),
            "swap_up" => self.swap_tile(Dir::Up),
            "swap_down" => self.swap_tile(Dir::Down),
            "taller" => self.resize_focused(Axis::Col, STEP, window),
            "shorter" => self.resize_focused(Axis::Col, -STEP, window),
            "wider" => self.resize_focused(Axis::Row, STEP, window),
            "narrower" => self.resize_focused(Axis::Row, -STEP, window),
            "zoom" => {
                let tab = self.tab_mut();
                if tab.zoom.is_none() && tab.focused_tile().is_none() {
                    Err(Refusal::new("A sidebar has the focus: only a tile zooms."))
                } else {
                    tab.toggle_zoom();
                    Ok(())
                }
            }
            "zoom_window" => {
                window.zoom_window();
                Ok(())
            }
            "zoom_in" => self.zoom_app(zoom::step(self.opts.gui.zoom, true), cx),
            "zoom_out" => self.zoom_app(zoom::step(self.opts.gui.zoom, false), cx),
            "zoom_reset" => self.zoom_app(zoom::DEFAULT, cx),
            "toggle_left_bar" => {
                self.toggle_bar(Side::Left);
                Ok(())
            }
            "toggle_right_bar" => {
                self.toggle_bar(Side::Right);
                Ok(())
            }
            "focus_left_bar" => self.focus_left_bar(),
            "focus_right_bar" => self.focus_right_bar(),
            "cycle_agent_scope" => {
                self.cycle_agent_scope(cx);
                Ok(())
            }
            "cycle_agent_group" => {
                self.cycle_agent_group(cx);
                Ok(())
            }
            "open_view" => {
                self.open_view_picker(window, cx);
                Ok(())
            }
            n if n == keymap::WINDOW_SHOW_PR.name => self.show_pr().map(|_| ()),
            n if n == keymap::WINDOW_SHOW_PULL_REQUESTS.name => {
                self.open_view("pull_requests", None, cx);
                Ok(())
            }
            "pin_view" => self.pin_view(),
            "save_layout" => {
                self.save_layout_picker(window, cx);
                Ok(())
            }
            "switch_layout" => {
                self.switch_layout_picker(window, cx);
                Ok(())
            }
            "switch_profile" => {
                self.switch_profile_picker(window, cx);
                Ok(())
            }
            "agent_palette" => {
                self.agent_palette(window, cx);
                Ok(())
            }
            n if n.starts_with("agent_") => {
                // gate: allow(swallowed-error) a name that is no number is not an action of this shell (None)
                let i = n.strip_prefix("agent_").and_then(|i| i.parse::<usize>().ok())?;
                self.jump_to_agent(i.saturating_sub(1), window, cx)
            }
            "full_palette" => {
                self.full_palette(window, cx);
                Ok(())
            }
            "next_request" => self.next_request(window, cx),
            n => {
                // gate: allow(swallowed-error) a name that is no number is not an action of this shell (None)
                let i = n.strip_prefix("tab_").and_then(|i| i.parse::<usize>().ok())?;
                self.go_tab_to(i.saturating_sub(1))
            }
        };
        self.after_change(window, cx);
        Some(done)
    }

    fn close_tab(&mut self) -> ux::Outcome {
        if self.tabs.len() < 2 {
            return Err(Refusal::new("This is the only tab: it stays. Close the tile, or quit."));
        }
        let removed = self.tabs.remove(self.active);
        for s in removed.sessions() {
            self.parked_drafts.remove(&s);
            self.closing.insert(s);
        }
        self.active = self.active.min(self.tabs.len() - 1);
        Ok(())
    }

    /// The tab `by` places on, wrapping (`by` of `len - 1` is the one before).
    fn go_tab_by(&mut self, by: usize) -> ux::Outcome {
        if self.tabs.len() < 2 {
            return Err(Refusal::new("There is only one tab."));
        }
        self.switch_tab((self.active + by) % self.tabs.len());
        Ok(())
    }

    /// Tab number `n + 1`.
    fn go_tab_to(&mut self, n: usize) -> ux::Outcome {
        if n >= self.tabs.len() {
            return Err(Refusal::new(format!("There is no tab {}.", n + 1)));
        }
        if n == self.active {
            return Err(Refusal::new(format!("Tab {} is already shown.", n + 1)));
        }
        self.switch_tab(n);
        Ok(())
    }

    fn cycle_focus(&mut self, forward: bool) -> ux::Outcome {
        let tab = self.tab_mut();
        let before = tab.focus;
        tab.focus_cycle(forward);
        if tab.focus == before {
            return Err(Refusal::new("There is only one tile."));
        }
        Ok(())
    }

    fn move_focus(&mut self, dir: Dir) -> ux::Outcome {
        let tab = self.tab_mut();
        let mark = |t: &Tab| (t.focus, t.left.as_ref().map(|b| b.selected), t.right.as_ref().map(|b| b.selected));
        let before = mark(tab);
        tab.focus_dir(dir);
        if mark(tab) == before {
            return Err(Refusal::new(format!("Nothing to focus {}.", Self::way(dir))));
        }
        Ok(())
    }

    fn swap_tile(&mut self, dir: Dir) -> ux::Outcome {
        let tab = self.tab_mut();
        if tab.focused_tile().is_none() {
            return Err(Refusal::new("A sidebar has the focus: only a tile swaps."));
        }
        let before = tab.focus;
        tab.swap(dir);
        if tab.focus == before {
            return Err(Refusal::new(format!("No tile {} to swap with.", Self::way(dir))));
        }
        Ok(())
    }

    fn resize_focused(&mut self, axis: Axis, delta: f32, window: &Window) -> ux::Outcome {
        if let Focus::Bar(side) = self.tab().focus {
            if axis != Axis::Row {
                return Err(Refusal::new("Only the sidebar’s width can change (try Wider or Narrower)."));
            }
            let viewport = f32::from(window.viewport_size().width) / crate::zoom::factor(window);
            let [left, right] = self.bar_widths(self.tab(), viewport);
            let width = match side {
                Side::Left => left,
                Side::Right => right,
            };
            if width.is_some_and(|width| self.set_bar_width(side, viewport, width + delta * viewport)) {
                return Ok(());
            }
            return Err(Refusal::new("This edge cannot move that way."));
        }
        let tab = self.tab_mut();
        let before = tab.root.clone();
        tab.resize(axis, delta);
        if tab.root == before {
            return Err(Refusal::new("This edge cannot move that way."));
        }
        Ok(())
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
    /// else the first one there. Host calls run independently of turns on both local and remote agents.
    pub fn setup_on_host(
        &mut self,
        host: &str,
        start: setup::Start,
        item: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let focused = self.focused_session();
        let cands: Vec<SessionKey> =
            self.sessions.iter().filter(|(_, v)| v.read(cx).host_name() == host).map(|(k, _)| *k).collect();
        let key = pick_on_host(&cands, focused, host)?;
        self.focus_session(key, window, cx);
        self.start_setup(key, start, item, window, cx);
        Ok(())
    }

    /// The host the setup flow's calls go to: this machine's host process when the flow's session is on this machine,
    /// else the session's own host (its agent or remote draft host process).
    fn setup_host(&self, cx: &App) -> Option<HostProxy> {
        let session = self.setup_view()?;
        let s = session.read(cx);
        let host = s.effective_host_name();
        if host == mu_common::host::name()
            && let Some(conn) = self.hosts.get(host)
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
            let done = self.close_focused();
            self.refused(done);
            self.after_change(window, cx);
        }
    }

    /// Replaces an exited session `key` in place with a fresh draft in the same folder and host.
    fn new_agent_in_tile(&mut self, key: SessionKey, window: &mut Window, cx: &mut Context<Self>) {
        let place = self.sessions.get(&key).map(|v| {
            let v = v.read(cx);
            let host = if v.host_name() == mu_common::host::name() || !self.roster.targets.contains_key(v.host_name()) {
                DraftHost::Local
            } else {
                DraftHost::Remote(v.host_name().to_string())
            };
            let cwd = v.cwd().to_path_buf();
            (host, (!cwd.as_os_str().is_empty()).then_some(cwd))
        });
        let (host, dir) = place.unwrap_or((DraftHost::Local, None));
        let draft = self.new_draft_on(host, dir, window, cx);
        let old = ViewKind::Session(key);
        let next = ViewKind::Session(draft);
        for (i, tab) in self.tabs.iter_mut().enumerate() {
            let mut focused = None;
            for (id, kind) in &mut tab.tiles {
                if *kind == old {
                    *kind = next.clone();
                    if i == self.active {
                        focused = Some(*id);
                    }
                }
            }
            if let Some(id) = focused {
                tab.set_focus(Focus::Tile(id));
            }
        }
        if self.float == Some(key) {
            self.float = Some(draft);
        }
        self.after_change(window, cx);
    }

    /// Whether the remote tile `key` can restart its dead agent via its remote's `new --resume` command.
    pub(super) fn is_restartable_remote(&self, key: SessionKey, cx: &App) -> bool {
        let Some(saved) = self.saved_remote_of(key, cx) else { return false };
        let has_id = saved.file.file_stem().is_some_and(|s| !s.is_empty());
        let host = saved.attach.as_ref().and_then(|a| a.host.as_deref());
        has_id && host.is_some_and(|h| self.roster.targets.contains_key(h))
    }

    /// Restarts an exited or dead agent in place for tile `key`, resuming its session locally or on its remote.
    fn restart_agent(&mut self, key: SessionKey, window: &mut Window, cx: &mut Context<Self>) {
        let stamp = Instant::now();
        self.restarting.insert(key, stamp);
        if let Some(saved) = self.saved_remote_of(key, cx) {
            return self.restart_remote_agent(key, stamp, saved, window, cx);
        }
        let target = self.sessions.get(&key).and_then(|v| v.read(cx).restart_target());
        let Some((session, cwd)) = target else {
            self.restarting.remove(&key);
            if let Some(view) = self.sessions.get(&key).cloned() {
                view.update(cx, |v, cx| {
                    v.restart_failed("Cannot restart: this tile has no session to resume.".into(), window, cx)
                });
            }
            return;
        };
        let mu = self.mu();
        let generation = self.profile_generation;
        cx.spawn_in(window, async move |this, cx| {
            let started = guard::spawn(cx.background_executor(), move || {
                let cwd = if guard::is_dir(&cwd) { cwd } else { paths::home() };
                match launch::session_holder(&mu, &session) {
                    Some(id) => Ok((id, mu, false)),
                    None => {
                        start_recorded(mu, |mu| launch::resume_agent(mu, &cwd, &session)).map(|(id, mu)| (id, mu, true))
                    }
                }
            })
            .await;
            ux::gone::update_in(&this, cx, |this, window, cx| {
                if this.profile_generation != generation || this.restarting.get(&key) != Some(&stamp) {
                    match started {
                        // A newer restart of this tile may have attached to the same agent: it owns it now.
                        Ok((id, mu, true)) if !this.restarting.contains_key(&key) => this.stop_unattached(mu, id, cx),
                        Ok(_) => {}
                        Err(why) => {
                            this.note = Some(format!("Cancelled restart did not complete: {why}").into());
                        }
                    }
                    return;
                }
                this.restarting.remove(&key);
                match started {
                    Ok((id, mu, newly_started)) => {
                        let link = launch::link_to(&mu, &id);
                        if !this.attach_link(key, Some(id.clone()), link, Role::Control, window, cx) && newly_started {
                            this.stop_unattached(mu, id, cx);
                        }
                        this.poll(cx);
                    }
                    Err(why) => {
                        if let Some(view) = this.sessions.get(&key).cloned() {
                            view.update(cx, |v, cx| v.restart_failed(why, window, cx));
                        }
                    }
                }
            });
        })
        .detach();
    }

    /// Restarts an exited or dead agent on its remote via the remote's `new --resume <id>` command.
    fn restart_remote_agent(
        &mut self,
        key: SessionKey,
        stamp: Instant,
        saved: SavedSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let remote_name = saved
            .attach
            .as_ref()
            .and_then(|a| a.host.clone())
            .or_else(|| self.sessions.get(&key).map(|v| v.read(cx).host_name().to_string()))
            .filter(|s| !s.is_empty());
        let remote_id = saved.file.file_stem().map(|s| s.to_string_lossy().into_owned()).filter(|s| !s.is_empty());
        let (Some(remote_name), Some(remote_id)) = (remote_name, remote_id) else {
            self.restarting.remove(&key);
            if let Some(view) = self.sessions.get(&key).cloned() {
                view.update(cx, |v, cx| {
                    v.restart_failed("Cannot restart: this remote session has no id.".into(), window, cx)
                });
            }
            return;
        };
        let argv = self.roster.targets.get(&remote_name).cloned();
        let dir = self
            .sessions
            .get(&key)
            .map(|v| v.read(cx).cwd().to_path_buf())
            .filter(|d| !d.as_os_str().is_empty())
            .or_else(|| (!saved.cwd.as_os_str().is_empty()).then_some(saved.cwd));
        let mut args = vec!["--resume".to_string(), remote_id];
        if let Some(dir) = dir {
            args.extend(["--dir".to_string(), dir.display().to_string()]);
        }
        let home = mu_common::paths::home();
        let profile = self.home.clone();
        let generation = self.profile_generation;
        cx.spawn_in(window, async move |this, cx| {
            let started = guard::spawn(cx.background_executor(), move || {
                start_on_remote_blocking(&profile, argv, NewAgentArgs { remote: remote_name, args }, &home)
            })
            .await;
            ux::gone::update_in(&this, cx, |this, window, cx| {
                if this.profile_generation != generation || this.restarting.get(&key) != Some(&stamp) {
                    return;
                }
                this.restarting.remove(&key);
                let attached = started.and_then(|(row, actions)| this.attach_started(key, row, actions, window, cx));
                match attached {
                    Ok(()) => this.poll(cx),
                    Err(why) => {
                        if let Some(view) = this.sessions.get(&key).cloned() {
                            view.update(cx, |v, cx| v.restart_failed(why, window, cx));
                        }
                    }
                }
            });
        })
        .detach();
    }

    /// The session `key` attaches to its agent again, as its controller (a detached tile's `Attach`).
    fn reattach(&mut self, key: SessionKey, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(a) = self.saved_remote_of(key, cx).and_then(|s| s.attach) {
            let link = attach_link_of(&self.home, &a.command, a.helper.as_deref(), a.state_key.as_deref());
            self.attach_link(key, None, link, Role::Control, window, cx);
            return;
        }
        let Some(id) = self.sessions.get(&key).and_then(|v| v.read(cx).agent_id().map(str::to_string)) else { return };
        let link = launch::link_to(&self.mu(), &id);
        self.attach_link(key, Some(id), link, Role::Control, window, cx);
    }

    pub(super) fn saved_remote_of(&self, key: SessionKey, cx: &App) -> Option<SavedSession> {
        self.sessions.get(&key)?.read(cx).target()?.saved().cloned()
    }

    /// Shows why an action did nothing, in the status bar.
    pub(super) fn refused(&mut self, done: ux::Outcome) {
        if let Err(why) = done {
            self.note = Some(why.to_string().into());
        }
    }

    /// Closes the focused tile (a bar is hidden instead). The last tile stays.
    fn close_focused(&mut self) -> ux::Outcome {
        match self.tab().focus {
            Focus::Bar(side) => {
                self.toggle_bar(side);
                Ok(())
            }
            Focus::Tile(_) => {
                let closing = self.tab().focused_view().and_then(|kind| match kind {
                    ViewKind::PrDiff { .. } => None,
                    _ => kind.session(),
                });
                if let Err(why) = self.tab_mut().close_tile() {
                    if self.tabs.len() > 1 { self.close_tab() } else { Err(Refusal::new(why)) }
                } else {
                    if let Some(k) = closing {
                        self.parked_drafts.remove(&k);
                        self.closing.insert(k);
                    }
                    Ok(())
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
            TileEvent::Close => {
                let done = self.close_focused();
                self.refused(done);
            }
            TileEvent::Agents(outcome) => self.agents_action(outcome.clone(), window, cx),
            TileEvent::Pr { session, ev } => return self.pr_event(*session, ev.clone(), window, cx),
            TileEvent::PrReview { session, detail } => self.pr_review_updated(*session, detail, cx),
            TileEvent::Pulls(ev) => self.pulls_event(ev, window, cx),
            TileEvent::Beside(kind) => {
                if self.tab_mut().split(Some(Axis::Row), kind.clone()).is_none() {
                    self.note = Some("no tile is focused to open the view beside".into());
                }
            }
        }
        self.after_change(window, cx);
    }

    /// Puts the named view in the focused tile. It shows the session the picker named, else the last one focused.
    fn open_view(&mut self, name: &str, target: Option<SessionKey>, cx: &App) {
        if name == "usage" {
            if let Some(i) = self.tabs.iter().position(|tab| tab.tiles.values().any(|k| *k == ViewKind::Usage)) {
                self.active = i;
                if let Some(id) = self.tab().tiles.iter().find_map(|(id, k)| (*k == ViewKind::Usage).then_some(*id)) {
                    self.tab_mut().set_focus(Focus::Tile(id));
                }
            } else {
                self.push_tab(ViewKind::Usage);
                self.tab_mut().name = Some("Usage".into());
            }
            return;
        }
        if name == "pull_requests" {
            let existing = self.tabs.iter().enumerate().find_map(|(i, tab)| {
                tab.tiles.iter().find_map(|(&id, view)| (*view == ViewKind::PullRequests).then_some((i, id)))
            });
            if let Some((i, id)) = existing {
                self.active = i;
                self.tab_mut().set_focus(Focus::Tile(id));
            } else {
                self.push_tab(ViewKind::PullRequests);
            }
            return;
        }
        let Some(session) = target.or(self.tab().last_session) else {
            self.note = Some("no session to show".into());
            return;
        };
        let kind = match name {
            "session" => ViewKind::Session(session),
            "agents" => ViewKind::Agents,
            "jobs" => ViewKind::Jobs { session },
            "pr" => ViewKind::Pr { session },
            "review" => ViewKind::Review { session, pinned: false },
            "plan" => ViewKind::Plan { session, pinned: false },
            "files" => ViewKind::Files { session, pinned: false },
            _ => return,
        };
        if !self.put_focused(kind, cx) {
            self.note = Some("no tile is focused to show the view in".into());
        }
    }

    pub(crate) fn show_usage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_view("usage", None, cx);
        self.after_change(window, cx);
    }

    /// Pins the focused review, plan or files view to its session, or unpins it.
    fn pin_view(&mut self) -> ux::Outcome {
        self.tab_mut().pin().map_err(Refusal::new)
    }

    /// A direction, in a sentence.
    fn way(dir: Dir) -> &'static str {
        match dir {
            Dir::Left => "left",
            Dir::Right => "right",
            Dir::Up => "up",
            Dir::Down => "down",
        }
    }

    /// Another window on this profile zoomed: this one follows (the zoom is the profile's).
    fn set_zoom(&mut self, percent: u16, cx: &mut Context<Self>) {
        self.opts.gui.zoom = percent;
        cx.notify();
    }

    /// Zooms the windows on this profile to `percent` and writes it to `[gui] zoom`, so the next start keeps it.
    fn zoom_app(&mut self, percent: u16, cx: &mut Context<Self>) -> ux::Outcome {
        if percent == zoom::clamp(self.opts.gui.zoom) {
            return Err(Refusal::new(match percent {
                zoom::MAX => format!("The app is at its largest, {}%.", zoom::MAX),
                zoom::MIN => format!("The app is at its smallest, {}%.", zoom::MIN),
                _ => "The app is already at its actual size.".to_string(),
            }));
        }
        self.opts.gui.zoom = percent;
        zoom::follow(cx, percent);
        let (me, home) = (cx.entity_id(), self.home.clone());
        cx.defer(move |cx| {
            for shell in windows::on_profile(cx, &home).iter().filter_map(windows::Entry::shell) {
                if shell.entity_id() != me {
                    shell.update(cx, |s, cx| s.set_zoom(percent, cx));
                }
            }
        });
        zoom::refresh(cx);
        cx.notify();
        if self.persist {
            let path = self.home.config_path();
            let saved = guard::spawn(cx.background_executor(), move || config::write_zoom(&path, percent));
            cx.spawn(async move |this, cx| {
                if let Err(why) = saved.await {
                    ux::gone::update(&this, cx, |this, cx| {
                        this.note = Some(format!("The zoom was not saved: {why}").into());
                        cx.notify();
                    });
                }
            })
            .detach();
        }
        Ok(())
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

    fn focus_right_bar(&mut self) -> ux::Outcome {
        let focus = Focus::Bar(Side::Right);
        if self.tab().right_on && self.tab().focus == focus {
            return Err(Refusal::new("The right sidebar has the focus already."));
        }
        if !self.tab().right_on {
            self.toggle_bar(Side::Right);
        }
        self.tab_mut().set_focus(focus);
        Ok(())
    }

    /// The active tab's arrangement as a layout. Tiles on agents that are not attached are left out.
    pub fn layout_snapshot(&self, cx: &App) -> Option<LayoutNode> {
        let tab = self.tabs.get(self.active)?;
        let agent_of = |k: SessionKey| self.sessions.get(&k).and_then(|v| v.read(cx).agent_id().map(str::to_string));
        layouts::snapshot(&tab.root, &tab.tiles, &agent_of)
    }

    /// Switches this window in place to `target` (`None` = default profile), and no other window: parks this
    /// window's layout under the profile it leaves, closes Settings, detaches sessions/hosts/watchers (leaving
    /// agents running), takes the new profile as this window's own, and loads its config and layouts. The window
    /// opens the new profile's parked layout, which it claims (the tiles of agents another window shows are left
    /// out), else a new tab.
    pub fn switch_profile(&mut self, target: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let target = target.filter(|s| !s.is_empty());
        if let Some(ref name) = target
            && !paths::valid_profile_name(name)
        {
            self.note = Some(format!("invalid profile name: {name}").into());
            cx.notify();
            return;
        }
        let label = target.as_deref().unwrap_or("default").to_string();
        if target.as_deref() == self.home.profile() {
            self.note = Some(format!("already on profile {label}").into());
            cx.notify();
            return;
        }

        self.profile_generation += 1;
        let generation = self.profile_generation;
        if self.persist && !self.tabs.is_empty() {
            let left = self.workspace_snapshot(window, cx);
            crate::windows::park(cx, &self.home, left);
        }
        let was_persisting = self.persist;
        self.persist = false;
        let left = self.home.clone();
        self.start_prs(false, window, cx);
        let followed_quotas = self.quotas.take().is_some();
        let me = cx.entity_id();
        self.hub.update(cx, |h, _| h.leave(me));

        self.palette = None;
        self.add_remote = None;
        self.added_remote = None;
        self.quick_look = None;
        self.float = None;
        self.float_saw_request = false;
        self.setup_key = None;
        self.setup_line = None;
        self._setup_line_sub = None;
        self.web_reply = None;
        self.offered.clear();
        self.offers.clear();
        self.sessions.clear();
        self.session_subs.clear();
        self.waiting.clear();
        self.unread.clear();
        self.opened.clear();
        self.acting.clear();
        self.undo = None;
        self.asked.clear();
        self.reading.clear();
        self.unread_hosts.clear();
        self.parked_drafts.clear();
        self.composer_drafts.clear();
        self.starting.clear();
        self.restarting.clear();
        self.views.clear();
        self.hosts.clear();
        self.roster = Roster::default();
        self.agent_shape = AgentShape::default();
        self.ws_last = None;
        self.tabs = vec![Tab::new(ViewKind::Agents)];
        self.active = 0;
        self.note = Some(format!("switching to profile {label}…").into());
        cx.notify();

        self.home = self.home.clone().with_profile(target.clone());
        (self.hub, self._hub) = Self::join_hub(&self.home, self.opts.notify, window, cx);
        if followed_quotas {
            self.start_quotas(cx);
        }
        crate::windows::set_home(cx, window, &self.home);
        crate::settings::close_unused(cx, &left);
        let claim = crate::windows::claim(cx, &self.home, Some(me));
        let home = self.home.clone();
        let create_dir = target.is_some();
        cx.spawn_in(window, async move |this, cx| {
            let loaded = guard::spawn(cx.background_executor(), move || {
                let mut problems = Vec::new();
                if create_dir && let Err(e) = std::fs::create_dir_all(home.profile_home()) {
                    problems.push(format!("the profile's folder could not be created: {e}"));
                }
                let cfg = Configs::load_in(&home);
                let layouts = Layouts::load(&home);
                let workspace = match claim.read() {
                    Ok(w) => w.map(|w| (w, crate::hub::Local::restore(&home))),
                    Err(why) => {
                        problems.push(why);
                        None
                    }
                };
                (cfg, layouts, workspace, problems)
            })
            .await;
            ux::gone::update_in(&this, cx, |this, window, cx| {
                if this.profile_generation != generation {
                    return;
                }
                let (cfg, layouts, workspace, mut problems) = loaded;
                this.layouts = layouts;
                this.apply_config(&cfg, window, cx);
                let restored = match &workspace {
                    Some((saved, (Ok(live), _))) => this.restore_workspace(saved, live, window, cx),
                    Some((_, (Err(why), _))) => {
                        problems.push(format!(
                            "the window's last layout was not restored, as the agents cannot be listed: {why}"
                        ));
                        false
                    }
                    None => false,
                };
                if !restored {
                    this.tabs.clear();
                    this.new_tab(window, cx);
                    this.show_agent_list(window, cx);
                }
                this.persist = was_persisting;
                this.note = Some(
                    match problems.is_empty() {
                        true => format!("switched to profile {label}"),
                        false => format!("switched to profile {label}, but {}", problems.join("; ")),
                    }
                    .into(),
                );
                let seed = workspace.and_then(|(_, (rows, stream))| stream.map(|stream| (stream, rows)));
                this.hub.update(cx, |h, cx| h.start(seed, cx));
                this.focus_default(window, cx);
                this.after_change(window, cx);
            });
        })
        .detach();
    }

    /// Saves the active tab's arrangement under `name`, replacing a layout of that name. The file is written in the
    /// background; the status bar says when it is done, or why it could not be.
    pub fn save_layout(&mut self, name: &str, cx: &mut Context<Self>) -> Result<(), String> {
        let node = self.layout_snapshot(cx).ok_or("nothing to save: no tile is attached to an agent")?;
        let (layouts, name) = (self.layouts.clone(), name.to_string());
        cx.spawn(async move |this, cx| {
            let named = name.clone();
            let saved = guard::spawn(cx.background_executor(), move || layouts.saved(&named, node)).await;
            ux::gone::update(&this, cx, |this, cx| {
                match saved {
                    Ok(layouts) => {
                        this.layouts = layouts;
                        this.note = Some(format!("saved the layout {name}").into());
                    }
                    Err(e) => this.note = Some(format!("cannot save the layout {name}: {e}").into()),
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

    /// Keys on the window: Escape closes the floating panel (a request it holds takes Escape first, in the dock), `o`
    /// promotes it into a tile, and a tab name being typed takes the keys (Enter keeps, Escape reverts).
    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &ev.keystroke;
        let Some(pressed) = keys::key_of(ks) else { return };
        if cfg!(target_os = "linux") && keys::is(&pressed, Prim::Menu) && self.quick_look.is_none() {
            cx.stop_propagation();
            return self.open_menu((!Self::compact_menu(window)).then_some(0), window, cx);
        }
        if let Some(float) = self.float
            && self.palette.is_none()
            && self.add_remote.is_none()
            && !self.setup.open()
        {
            if self.km.hit(&keymap::FLOAT_CLOSE, &pressed) {
                cx.stop_propagation();
                return self.close_float(window, cx);
            }
            if self.km.hit(&keymap::FLOAT_OPEN_IN_TILE, &pressed)
                && self.sessions.get(&float).is_none_or(|v| !v.read(cx).wants_composer())
            {
                cx.stop_propagation();
                return self.open_float_in_tile(window, cx);
            }
        }
        if self.tabs.get(self.active).is_none_or(|t| !t.renaming) {
            return;
        }
        if self.km.hit(&keymap::RENAME_KEEP, &pressed) {
            self.tab_mut().renaming = false;
            self.rename_before = None;
        } else if self.km.hit(&keymap::RENAME_CANCEL, &pressed) {
            self.cancel_rename();
        } else if keys::is(&pressed, Prim::Backspace) {
            if let Some(name) = self.tab_mut().name.as_mut() {
                name.pop();
            }
        } else if let Some(c) = typed(ks) {
            self.tab_mut().name.get_or_insert_with(String::new).push_str(c);
        } else {
            return;
        }
        cx.stop_propagation();
        self.after_change(window, cx);
    }
}

/// Runs `start` (which makes a detached agent with `mu`) and records the agent as this app's, so that quitting stops
/// it whatever happens next; a start that cannot be recorded is stopped.
fn start_recorded(
    mu: launch::Mu,
    start: impl FnOnce(&launch::Mu) -> Result<String, String>,
) -> Result<(String, launch::Mu), String> {
    let id = start(&mu)?;
    let file = Started::path(mu.home());
    if let Err(e) = Started::add(&file, &id) {
        // Best effort: the start is reported as failed either way, and a stop that fails leaves what `mu agent list`
        // shows as an orphan.
        // gate: allow(destructive-without-confirmed) undoes the start of an agent this app just made and could not record
        return Err(match launch::stop_agent(&mu, &id) {
            Ok(_) => format!("cannot record the agent in {}: {e}", file.display()),
            Err(stop) => {
                format!("cannot record the agent in {}: {e}; it could not be stopped either: {stop}", file.display())
            }
        });
    }
    Ok((id, mu))
}

/// `start_on_remote` run to its end on a runtime of its own (on a background thread).
fn start_on_remote_blocking(
    home: &Home,
    argv: Option<Vec<String>>,
    args: NewAgentArgs,
    cwd: &Path,
) -> Result<(LiveRow, Actions), String> {
    let rt = mu_base::runtime::current_thread_runtime().map_err(|e| e.to_string())?;
    rt.block_on(start_on_remote(home, argv, args, cwd))
}

/// `maintain` run to its end on a runtime of its own (on a background thread).
fn maintain_blocking(
    home: &Home,
    known: HashMap<String, Maintain>,
    args: MaintainArgs,
) -> Result<Vec<MaintainResult>, String> {
    let rt = mu_base::runtime::current_thread_runtime().map_err(|e| e.to_string())?;
    rt.block_on(maintain(home, known, args))
}

/// A row action's command, run to its end on a runtime of its own (on a background thread).
pub(crate) fn run_blocking(home: &Home, argv: &[String]) -> Result<String, String> {
    run_blocking_with(home, argv, None)
}

/// `run_blocking` with `input` on the command's stdin.
fn run_blocking_with(home: &Home, argv: &[String], input: Option<String>) -> Result<String, String> {
    match mu_base::runtime::current_thread_runtime() {
        Ok(rt) => rt.block_on(run_action(home, argv, input, None, ACTION_WAIT)),
        Err(e) => Err(e.to_string()),
    }
}

/// The link that opens a row of another machine: its attach command, with its helper in `MU_ATTACH_HELPER` as
/// `mu --attach` takes it, and the row's state key.
fn remote_link(home: &Home, row: &LiveRow) -> Result<Link, String> {
    let line = row.attach.as_deref().ok_or_else(|| format!("{} offers no way to open it here", watch::row_key(row)))?;
    Ok(attach_link_of(home, line, row.helper.as_deref(), row.state_key.as_deref()))
}

/// The link of an attach command, its helper and its state key.
fn attach_link_of(home: &Home, command: &str, helper: Option<&str>, state_key: Option<&str>) -> Link {
    let line = match helper {
        Some(helper) => format!("MU_ATTACH_HELPER={} {command}", mu_common::text::sh_quote(helper)),
        None => command.to_string(),
    };
    Link::new(home, line, state_key.map(PathBuf::from))
}

/// What the workspace keeps of a tile that shows `row`: how to attach to it again. `None` when the row has no attach.
fn saved_remote(row: &LiveRow) -> Option<SavedSession> {
    Some(SavedSession {
        file: row.live.path.clone(),
        // gate: allow(swallowed-error) a row without a cwd saves an empty one, as its tile shows none
        cwd: row.live.cwd.clone().unwrap_or_default(),
        attach: Some(SavedAttach {
            command: row.attach.clone()?,
            helper: row.helper.clone(),
            state_key: row.state_key.clone(),
            host: Some(row.host_label().to_string()),
        }),
    })
}

/// The session a setup flow starts on, from the host's sessions: the focused one when it is on that host,
/// else the first one there.
fn pick_on_host(cands: &[SessionKey], focused: Option<SessionKey>, host: &str) -> Result<SessionKey, String> {
    focused
        .filter(|k| cands.contains(k))
        .or_else(|| cands.first().copied())
        .ok_or_else(|| format!("Open a session on {host} first."))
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

mod add_remote;
mod agents;
mod app_menu;
mod lifecycle;
mod menu_view;
mod migration;
mod onboarding;
mod overlays;
mod prs;
mod quotas;
pub(crate) use quotas::Quotas;
mod render;
mod restore;
mod setup_panel;

#[cfg(test)]
mod tests;
