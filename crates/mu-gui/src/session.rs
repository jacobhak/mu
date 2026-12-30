//! One session in a tile: the agent's events applied to an `AgentView`, the requests they open (docked above the
//! composer), the composer, and the keys. Its end of the bridge (`bridge.rs`) is a task on the I/O thread; this is the
//! window's end, on GPUI's thread. Every change goes through `on_out` (what the agent or the bridge sends), `on_run`
//! and `on_key` (the keyboard), or `on_composer` (what was submitted).
//!
//! `let _ = this.update(..)` in a task, here and in the other files of the app: the error is the entity or its window
//! having closed while the task waited, and then there is nothing left to update.

use crate::binding::{Act, Binding, Phase, Seen, Target};
use crate::bridge::{Ended, HostProxy, Session, SessionOut};
use crate::child::{self, ChildEvent, Editors, Running, Started};
use crate::cursor::{Cursor, Out as CursorOut};
use crate::guard;
use crate::keys::{self, Prim, Run};
use crate::launch::AgentStart;
use crate::lifecycle::Intent;
use crate::palette::{self, Item, Kind};
use crate::pane::Pane;
use crate::places::{DraftHost, Places};
use crate::setup;
use crate::theme::{Theme, metrics, ty};
use crate::ux::{self, Alert, Confirmed, Outcome, Refusal};
use crate::views::composer::{Chip, Choices, ComposerEvent, ComposerView, render_composer};
use crate::views::context;
use crate::views::dock::{ConnState, Dock, ReviewDock, SecretState, SecretStatus};
use crate::views::floating;
use crate::views::onboarding::{self, Card};
use crate::views::request::{self, Click, Press};
use crate::views::session as tile;
use crate::views::transcript::{self, RowId, Toggle, TranscriptState, UnitKey};
use crate::views::{ViewCtx, dim, mono, separator};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable, FollowMode, KeyDownEvent,
    ListAlignment, ListState, MouseButton, MouseDownEvent, Render, StyleRefinement, Subscription, Task, WeakEntity,
    Window, div, list, px,
};
use mu_base::config::{AskLayout, NotifyKind};
use mu_base::events::{AgentEvent, Command};
use mu_base::message::{Image, UserInput};
use mu_base::models::Thinking;
use mu_base::permissions::PermissionMode;
use mu_common::paths::Home;
use mu_front::agent_view::{AgentView, Effect};
use mu_front::ask::AskState;
use mu_front::block::{Block, BlockId, CallState, Fold, ImageRef, NoticeTone};
use mu_front::child::{ChildThen, Effect as ChildEffect, HostEdit, RunChild, child_done, reply as child_reply};
use mu_front::composer::Action;
use mu_front::composer::route::{Delivery, Route};
use mu_front::dialogs::Dialogs;
use mu_front::host::completion::{COMPLETIONS, Completions, EXPAND, Expanded, PLUGINS, PluginRow, SKILLS, SkillRow};
use mu_front::host::images::{IMAGE_BYTES, ImageBytes, ImageReply};
use mu_front::host::models::{
    MODEL_ROWS, ModelRows, PLAN_TIERS, REFRESH_SOURCE, REFRESH_SOURCES, SET_MODEL_EXCLUDED, SetModelExcluded, Tier,
    plan_tiers,
};
use mu_front::host::onboarding::Readiness;
use mu_front::host::plans::{READ_FILE, ReadFile};
use mu_front::host::{HostInfo, Pushed};
use mu_front::keymap::{self, Keymap};
use mu_front::keys::Key;
use mu_front::review::{Review, ReviewResult};
use serde_json::json;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::unbounded_channel;
use zeroize::Zeroizing;

/// How often the view redraws while text is being revealed.
const FRAME: Duration = Duration::from_millis(33);
/// How often it redraws while only a clock moves (a turn's or a call's elapsed seconds, a retry's countdown).
const SECOND: Duration = Duration::from_secs(1);

/// How fast the frame loop runs: nothing on screen moves, only a clock does, or text is being revealed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pace {
    Still,
    Clock,
    Reveal,
}

impl Pace {
    fn every(self) -> Option<Duration> {
        match self {
            Pace::Still => None,
            Pace::Clock => Some(SECOND),
            Pace::Reveal => Some(FRAME),
        }
    }
}

/// The most messages from the bridge taken before the window gets a turn.
const BATCH: usize = 256;
/// How far above and below the viewport, in pixels, the list measures units it does not paint.
const OVERDRAW: f32 = 600.0;

/// What a draft tile starts its agent with, and what its chips show until it has an agent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DraftSettings {
    pub start: AgentStart,
    pub model_label: String,
    pub thinking_label: String,
    pub permissions: PermissionMode,
}

impl DraftSettings {
    /// The settings a new tile starts with, from the config: the `default` model role, the permission mode.
    pub fn from_config(cfg: &mu_base::config::Configs) -> Self {
        let model = cfg.role("default");
        let permissions = cfg.mu.permissions.mode;
        let (id, thinking) = match model.as_deref().map(|m| m.split_once(':').unwrap_or((m, ""))) {
            Some((id, thinking)) => (id.to_string(), thinking.to_string()),
            None => ("default".to_string(), String::new()),
        };
        Self {
            start: AgentStart { model, thinking: None, permissions: Some(permissions.as_str().to_string()) },
            model_label: id,
            thinking_label: if thinking.is_empty() { "default".into() } else { thinking },
            permissions,
        }
    }
}

/// A tile with no agent: what it will start with. It has no session and no bridge until the first message.
struct Draft {
    settings: DraftSettings,
    /// The machine the agent will start on, and the folder on it.
    host: DraftHost,
    dir: PathBuf,
    /// The folder on this machine, kept while the draft is on a remote so that coming back finds it again.
    local_dir: PathBuf,
    /// When a click outside last closed a pop-up, and which: the click on its button that follows is the same
    /// gesture.
    place_closed: Option<(Instant, tile::Open)>,
    /// What the host and folder pop-ups offer.
    places: Places,
    /// The pop-up open under its button, its highlighted row, and the path typed in "Other Folder…".
    open: Option<tile::Open>,
    sel: usize,
    typing: Option<String>,
    /// The permission mode was chosen for this draft, not inherited from the config.
    mode_chosen: bool,
    /// Live directory candidates for the "Other Folder…" field.
    dir_complete: Option<DirCompletion>,
}

struct DirCompletion {
    tx: Option<tokio::sync::mpsc::UnboundedSender<String>>,
    dirs: Vec<String>,
    sel: Option<usize>,
    loading: bool,
    error: Option<String>,
    _task: Option<Task<()>>,
}

/// Normalises what is typed in "Other Folder…" into a `complete_dirs` query on the draft's host.
fn dir_query(typed: &str) -> String {
    let trimmed = typed.trim();
    if trimmed.is_empty() || trimmed == "~" {
        "~/".into()
    } else if trimmed.starts_with('/') || trimmed.starts_with('~') {
        trimmed.into()
    } else {
        format!("~/{trimmed}")
    }
}

/// Longest common prefix of `items`, on a UTF-8 character boundary.
fn common_prefix(items: &[String]) -> String {
    let Some((first, rest)) = items.split_first() else { return String::new() };
    let mut len = first.len();
    for item in rest {
        len = first
            .char_indices()
            .zip(item.chars())
            .take_while(|&((_, a), b)| a == b)
            .last()
            .map_or(0, |((i, a), _)| i + a.len_utf8())
            .min(len);
        if len == 0 {
            break;
        }
    }
    first[..len].to_string()
}

/// What pressing Tab fills into "Other Folder…" given `typed`, `dirs`, and an arrow-highlighted `sel`.
fn tab_complete(typed: &str, dirs: &[String], sel: Option<usize>) -> Option<String> {
    if dirs.is_empty() {
        return None;
    }
    if let Some(i) = sel
        && let Some(picked) = dirs.get(i)
    {
        return Some(picked.clone());
    }
    if dirs.len() == 1 {
        return Some(dirs[0].clone());
    }
    let query = dir_query(typed);
    let lcp = common_prefix(dirs);
    if lcp.len() > query.len() { Some(lcp) } else { Some(dirs[0].clone()) }
}

/// Normalises a confirmed folder path: keeps `/` as `/`, `~/` as `~`, otherwise strips trailing `/`.
fn clean_dir(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed == "/" {
        "/"
    } else if trimmed == "~/" {
        "~"
    } else {
        trimmed.trim_end_matches('/')
    }
}

async fn remote_dir_worker(
    home: Home,
    target: crate::places::DirTarget,
    mut queries: tokio::sync::mpsc::UnboundedReceiver<String>,
    results: tokio::sync::mpsc::UnboundedSender<(String, Result<Vec<String>, String>)>,
) {
    let (cmd, key, host_only) = match target {
        crate::places::DirTarget::Host(cmd) => (cmd, None, true),
        crate::places::DirTarget::Observer { command, key } => (command, key, false),
    };
    let link = mu_front::attach::Link::new(&home, cmd, key);
    let (notice, _) = tokio::sync::mpsc::unbounded_channel();
    let host = mu_common::host::name();
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let who = mu_front::attach::Who {
        client: format!("dir-complete-{host}-{}-{n}", std::process::id()),
        host,
        version: env!("CARGO_PKG_VERSION").into(),
    };
    let join = mu_front::attach::Join {
        reconnect: false,
        take: false,
        role: if host_only { mu_base::wire::Role::Control } else { mu_base::wire::Role::Observe },
        attend: false,
        host_only,
        history: mu_base::wire::History::None,
        deferred_tools: false,
    };
    let mut conn = match mu_front::attach::connect(&link, &notice, &who, join).await {
        Ok((conn, _)) => conn,
        Err(why) => {
            let msg = match why {
                mu_front::attach::Refused::Failed(msg) => msg,
                mu_front::attach::Refused::Wire(_) => "Update mu on this host to list folders.".into(),
                mu_front::attach::Refused::Busy { host, .. } => format!("Busy with {host}."),
            };
            ux::gone::send(results.send((String::new(), Err(msg))));
            return;
        }
    };
    let mut calls = mu_front::attach::HostCalls { conn: &mut conn, next: 0 };
    while let Some(mut query) = queries.recv().await {
        while let Ok(newer) = queries.try_recv() {
            query = newer;
        }
        let reply = calls
            .call_with_timeout(
                mu_front::host::cwd::COMPLETE_DIRS,
                mu_front::host::encode(&query),
                Duration::from_secs(5),
            )
            .await;
        let outcome: Result<Vec<String>, String> = mu_front::host::decode(reply);
        if results.send((query, outcome)).is_err() {
            break;
        }
    }
}

/// The commands that give a remote agent the settings its draft showed.
fn settings_commands(start: &AgentStart) -> Vec<Command> {
    let thinking = start.thinking.as_deref().and_then(Thinking::parse).map(Command::SetThinking);
    let mode = start.permissions.as_deref().and_then(PermissionMode::parse).map(Command::SetPermissionMode);
    thinking.into_iter().chain(mode).collect()
}

/// Replaces the mode a draft inherited from this app's config with what the agent's host says applies.
fn saved_mode_commands(before: &mut Vec<Command>, r: &Readiness, current: PermissionMode) {
    if r.new_profile || r.permissions_flag.is_some() {
        before.retain(|c| !matches!(c, Command::SetPermissionMode(_)));
    }
    if r.new_profile
        && r.permissions_flag.is_none()
        && let Some(mode) = r.saved_permission
        && mode != current
    {
        before.push(Command::SetPermissionMode(mode));
    }
}

/// The first message of a draft, from the send until the agent echoes it.
struct First {
    input: UserInput,
    /// The block that shows it meanwhile.
    shown: Option<BlockId>,
    sent: bool,
    /// What a remote agent is set to before the message reaches it: its thinking and permission mode, which the
    /// remote's start command has no flags for.
    before: Vec<Command>,
}

/// What a session asks of the window: a list for the palette, or a native attach.
pub enum SessionEvent {
    /// A read session's first message: the window starts an agent on its file and attaches the tile to it.
    ResumeRead {
        path: PathBuf,
        cwd: PathBuf,
    },
    /// An archive action on the tile's session: the strip's button, the menu, or a slash command.
    Lifecycle(crate::lifecycle::Intent),
    /// A shown archive control was pressed: the request it was drawn with, which a changed session refuses.
    LifecycleRequest(mu_base::lifecycle::Request),
    /// The agent says what its session is now.
    Membership(mu_base::lifecycle::SessionRow),
    /// A draft's first message: the window starts an agent with `start` in `cwd` and attaches the tile to it.
    StartAgent {
        start: AgentStart,
        cwd: PathBuf,
        host: DraftHost,
    },
    /// The host pop-up's `Add Remote…`: the window opens the form.
    AddRemote,
    /// A row of the setup checklist was pressed.
    SetupStep(onboarding::Step),
    /// Return on an empty message in a draft that shows the checklist: the checklist takes the keys.
    FocusSetup,
    /// A first task waits for the window to ask the agent's host whether it can go.
    CheckFirst,
    /// The draft gave up waiting for its agent: whatever the start makes is not attached.
    CancelStart,
    /// The user confirmed a host in the draft's picker.
    PickedHost(DraftHost),
    PickedFolder(DraftHost, PathBuf),
    /// A draft's remote disappeared from the roster and fell back to this machine.
    DraftHostFallback,
    /// A narrowed list for the palette (`/resume`, `/plans`, `/rewind`, `/copy`, `/open`).
    Picker {
        kind: Kind,
        items: Vec<Item>,
    },
    /// `mu --attach COMMAND` runs as a native session tile on the agent the command names.
    Attach(String),
    /// The agent reached a point the user may want to know of (after the `[notify]` switches). `detail` is the
    /// kind's text (`notify::describe`); the window decides whether to post it.
    Notify {
        kind: NotifyKind,
        detail: String,
    },
    /// A setup command (`/login`, `/web`, `/mcp add`): the window opens its flow in the floating panel.
    Setup(setup::Start),
    /// An argument-bearing setup command on this session's host.
    SetupCommand {
        name: String,
        arg: String,
    },
    /// The agent's web search call needs a backend: the web setup flow opens, and the call is answered when it ends.
    WebSetup(Rc<RefCell<Option<tokio::sync::oneshot::Sender<bool>>>>),
    /// A value the host pushed (a sign-in's link or end): the setup flow it belongs to takes it.
    Pushed(Pushed),
    /// The agent's host answered the first connection: its startup offers may be asked for.
    Connected,
    LocalSessionMoved {
        from: String,
        to: String,
    },
    /// The connection's button: close this tile, attach to the agent again (as its controller), restart an exited or
    /// dead agent on its session, or start a new draft in place of an exited one.
    CloseTile,
    Reattach,
    RestartAgent,
    /// A wire mismatch's `Update`: the window runs the update of the remote `host` and attaches again when it is done.
    UpdateHost(String),
    NewAgent,
    /// A view of this session in the focused tile (`Open in Tile`).
    OpenView(&'static str),
    /// The session bar's PR badge: the window opens the PR panel for this session, or closes it.
    TogglePr,
    /// `/reload`: reload the window's config from disk as well as the agent's.
    ReloadConfig,
    OpenPrRef(mu_base::prlink::PrTarget),
    /// The tile menu's `Stop Agent`: stops the agent.
    StopAgent,
    /// A block of this session in a tile of its own (the context menu's `Open Block in Tile`, the cursor's `o`).
    OpenBlock(BlockId),
    /// Open an image in the window. `block` identifies a transcript image whose bytes may still be arriving.
    QuickLook {
        image: ImageRef,
        number: usize,
        block: Option<BlockId>,
    },
    QuickLookFile {
        file: PathBuf,
        title: String,
        mime: String,
        bytes: u64,
    },
    /// A file of the agent's host was written back after an external edit: views of it read it again.
    HostFileWritten(PathBuf),
    /// `/remote` and its arguments: the window lists, starts, opens and acts on agents of the remotes.
    Remote(String),
    /// `/move NAME`: the window confirms and moves the session from its bound host.
    Move(String),
}

impl EventEmitter<SessionEvent> for SessionView {}

pub struct SessionView {
    t: Theme,
    km: Rc<Keymap>,
    /// `[gui] shortcut_hints`: the tile draws the primary key beside its controls.
    hints: bool,
    focus: FocusHandle,
    composer: Entity<ComposerView>,
    /// The bridge's end; `None` until the agent is started.
    session: Option<Session>,
    host: Option<HostProxy>,
    /// What has been read from `host` for the composer's menu and pickers.
    lists: events::Lists,
    host_name: String,
    binding: Option<Binding>,
    /// The session file this tile was asked to resume (kept even if the first resume attempt fails).
    resume_session: Option<PathBuf>,
    /// The todo overlay shows its checklist (its header folds it).
    todo_open: bool,
    /// The next `PlanList` opens the `/deliver` picker rather than `/plans`.
    pick_deliver: bool,
    /// The tile has no agent yet (a new tab or split), until its first message starts one.
    draft: Option<Draft>,
    first: Option<First>,
    /// The message of the last start that failed, for `Try Again`.
    failed_first: Option<UserInput>,
    /// The first-run checklist, while this draft needs one (`shell/onboarding.rs`).
    setup_card: Option<Card>,
    /// The window checks a session's first task before it goes.
    gate_first: bool,
    /// The pending first task is unchecked; true when its permission mode was chosen for it.
    unchecked: Option<bool>,
    checking: bool,
    /// A task was held back on an attached agent; the value is the agent's `--permissions` override.
    held: Option<Option<PermissionMode>>,
    /// A permission mode was chosen for the running agent.
    mode_picked: bool,
    /// The `⋯` menu of the tile's header.
    menu: tile::Menu,
    /// When the menu last closed on a click outside it: the click on the `⋯` that closed it is not a reopening.
    menu_closed: Option<Instant>,
    cwd: PathBuf,
    agent: AgentView,
    pub(crate) quota_received_at: i64,
    child_usage: std::collections::HashMap<String, events::UsageRead>,
    tree_spend: Option<Task<()>>,
    dialogs: Dialogs<Dock>,
    /// The connection's state while it is not live; `None` when it is.
    conn: Option<ConnState>,
    reconnect_at: Option<Instant>,
    editing_reconnect: bool,
    /// The bridge has ended: nothing more is sent.
    ended: bool,
    /// The tile's remote offers an update from here: what a wire mismatch with it can be mended by.
    updatable: bool,
    /// The tile's remote offers `new` (with `--resume`) so an exited or dead agent there can be restarted in place.
    restartable: bool,
    /// Queued messages the composer could not take back yet (it was in use).
    held_back: Vec<UserInput>,
    schedule: schedule::Schedule,
    cursor: Option<Cursor>,
    reply: Option<crate::views::reply::State>,
    /// The pointer's selection in the transcript, and its context menu.
    pointer: pointer::Pointer,
    /// The private directories holding the copies `/open` made for the system's app; they go with the tile.
    opened: Vec<PathBuf>,
    transcript: TranscriptState,
    /// The transcript's units, drawn by a virtual list: only those in view are built.
    list: ListState,
    /// What the list holds, by key: a change in them is told to the list (`sync_units`).
    unit_keys: Vec<UnitKey>,
    /// The transcript as its own cached region: built when this view notifies, not on every frame of the window.
    transcript_pane: Entity<Pane<SessionView>>,
    /// The ask on screen's artifacts, and the surface that shows the highlighted one (a cached region of its own).
    artifacts: artifacts::State,
    artifact_pane: Entity<Pane<SessionView>>,
    /// Where an ask option's artifact is drawn (`[gui] ask_layout`).
    ask_layout: AskLayout,
    /// A page of earlier history is being read (`history.rs`).
    paging: bool,
    history_generation: u64,
    /// How many outputs are being read from the host, whether or not their rows are still there.
    body_fetches: usize,
    /// An action waiting for the outputs of stubbed results to be read again (`history.rs`).
    reading: Option<history::Reading>,
    /// The output tiles that show one of this session's results (`history.rs`).
    shown_outputs: Vec<(WeakEntity<crate::tile_views::TileView>, BlockId)>,
    /// Incremented on every full replay (`Effect::Restarted`) so older output tiles do not bind to new blocks.
    replay_epoch: u64,
    /// The stored session this tile reads, until an agent is started for it.
    cold: Option<lifecycle::Cold>,
    /// The host's row of the session on screen, as last heard.
    membership: Option<mu_base::lifecycle::SessionRow>,
    /// The tile has the focus, as the last frame saw it.
    focused: bool,
    animating: bool,
    /// The tile is on screen (a tile of another tab ticks nothing).
    visible: bool,
    /// The window holding this tile is active (an inactive window pauses animations and timers).
    window_active: bool,
    /// What the agent was last told about the user being at this tile.
    presence: presence::Presence,
    /// No timers: a scene draws the state as it is.
    pub(crate) still: bool,
    timer: Option<Task<()>>,
    /// Drains the active bridge's output channel; replaced on reattach so a prior connection's `Ended` is dropped.
    drain_task: Option<Task<()>>,
    /// The shell's tile has the focus: this session takes the keys. Set by `set_tile`.
    tile_focus: bool,
    /// The shell's tile is unfocused: the tile's content fades (`views::dim`), but not a waiting request.
    dimmed: bool,
    /// True while shown inside the floating request panel, which draws its own header.
    floating: bool,
    /// `$VISUAL` and `$EDITOR` as the window reads them (`child::run`).
    editors: Editors,
    /// The profile the programs this tile runs belong to.
    home: Home,
    /// The program the window runs for the agent, if any (`RunChild`); its exit comes back through `child_event`.
    child: Option<Running>,
    /// Scroll handle for the active request dock's document or context card.
    dock_scroll: gpui::ScrollHandle,
    choice_scroll: gpui::ScrollHandle,
    /// Scroll handle for this tile's todo overlay.
    todo_scroll: gpui::ScrollHandle,
    _subs: Vec<Subscription>,
}

impl Focusable for SessionView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SessionView {
    /// A tile with no agent yet: `attach` gives it one. `agent` is the view the agent's events go to.
    pub fn new(
        agent: AgentView,
        km: Rc<Keymap>,
        t: Theme,
        home: Home,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let host_name = mu_common::host::name();
        let store = crate::history::Store::of(cx, &home);
        let composer = cx.new(|cx| ComposerView::new(km.clone(), &t, store, window, cx));
        composer.update(cx, |c, _| {
            c.set_choices(Choices::default());
            c.set_blobs(home.clone());
        });
        let sub = cx.subscribe_in(&composer, window, |this, _, ev: &ComposerEvent, window, cx| {
            this.on_composer(ev, window, cx)
        });
        // The transcript is drawn with whether the tile has the keyboard (a terminal card's ring), and replays its
        // last frame until this view notifies: so a move of the focus in or out of the tile or its field notifies.
        let focus = cx.focus_handle();
        let field = composer.read(cx).field_focus(cx);
        let mut subs = vec![sub];
        for handle in [&focus, &field] {
            subs.push(cx.on_focus_in(handle, window, |_, _, cx| cx.notify()));
            subs.push(cx.on_focus_out(handle, window, |_, _, _, cx| cx.notify()));
        }
        let mut this = Self {
            t,
            km,
            hints: true,
            focus,
            composer,
            session: None,
            host: None,
            lists: events::Lists::default(),
            host_name: host_name.clone(),
            binding: None,
            resume_session: None,
            todo_open: true,
            pick_deliver: false,
            draft: None,
            first: None,
            failed_first: None,
            setup_card: None,
            gate_first: false,
            unchecked: None,
            checking: false,
            held: None,
            mode_picked: false,
            menu: tile::Menu::default(),
            menu_closed: None,
            cwd: crate::launch::start_dir(),
            agent,
            quota_received_at: mu_base::message::now_ms(),
            child_usage: Default::default(),
            tree_spend: None,
            dialogs: Dialogs::default(),
            conn: Some(ConnState::Attaching { host: host_name, messages: None }),
            reconnect_at: None,
            editing_reconnect: false,
            ended: false,
            updatable: false,
            restartable: false,
            held_back: Vec::new(),
            schedule: schedule::Schedule::default(),
            cursor: None,
            reply: None,
            pointer: pointer::Pointer::default(),
            opened: Vec::new(),
            transcript: TranscriptState { job_layout: transcript::JobLayout::Count, ..Default::default() },
            list: {
                // Anchored at the bottom, and following the end until the reader scrolls up.
                let list = ListState::new(0, ListAlignment::Bottom, px(OVERDRAW));
                list.set_follow_mode(FollowMode::Tail);
                list
            },
            unit_keys: Vec::new(),
            transcript_pane: Pane::new("transcript", &cx.entity(), Self::draw_transcript, cx),
            artifacts: artifacts::State::default(),
            artifact_pane: Pane::new("artifact", &cx.entity(), Self::draw_artifact, cx),
            ask_layout: AskLayout::default(),
            paging: false,
            history_generation: 0,
            body_fetches: 0,
            reading: None,
            shown_outputs: Vec::new(),
            replay_epoch: 0,
            cold: None,
            membership: None,
            focused: false,
            animating: false,
            visible: true,
            window_active: true,
            presence: presence::Presence::default(),
            still: false,
            timer: None,
            drain_task: None,
            tile_focus: false,
            dimmed: false,
            floating: false,
            editors: Editors::from_env(),
            home,
            child: None,
            dock_scroll: gpui::ScrollHandle::new(),
            choice_scroll: gpui::ScrollHandle::new(),
            todo_scroll: gpui::ScrollHandle::new(),
            _subs: subs,
        };
        this.transcript.pty_fit = Some(Self::pty_fit(cx));
        {
            let weak: WeakEntity<Self> = cx.weak_entity();
            this.transcript.pointer = Some(Rc::new(move |touch, window, cx: &mut App| {
                ux::gone::update(&weak, cx, |s, cx| s.touch(touch, window, cx));
            }));
        }
        // Earlier history is read when the reader scrolls near the top, not by a frame.
        let weak: WeakEntity<Self> = cx.weak_entity();
        this.list.set_scroll_handler(move |_, window, cx| {
            let weak = weak.clone();
            window.defer(cx, move |window, cx| {
                ux::gone::update(&weak, cx, |this, cx| {
                    this.sync_history();
                    let changed = this.sync_units();
                    this.page_if_needed(window, cx);
                    let clear_pill = this.list.is_following_tail() && this.transcript.new_output;
                    if clear_pill {
                        this.transcript.new_output = false;
                    }
                    if changed || clear_pill {
                        cx.notify();
                    }
                });
            });
        });
        this.settle(window, cx);
        this
    }

    /// Makes this tile a draft: it has no agent, starts none until its first message, and shows `settings` in its
    /// chips. `host` answers its host calls (the `/` menu, the setup flows) until an agent has one of its own.
    pub fn make_draft(
        &mut self,
        settings: DraftSettings,
        host: Option<HostProxy>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let status = &mut self.agent.status;
        status.model_id = settings.start.model.clone().unwrap_or_else(|| "default".into());
        status.model_name = settings.model_label.clone();
        status.thinking = settings.thinking_label.clone();
        status.permissions = settings.permissions;
        self.conn = None;
        self.child_usage.clear();
        self.tree_spend = None;
        self.host = host;
        self.draft = Some(Draft {
            settings,
            host: DraftHost::Local,
            dir: self.cwd.clone(),
            local_dir: self.cwd.clone(),
            place_closed: None,
            places: Places::default(),
            open: None,
            sel: 0,
            typing: None,
            mode_chosen: false,
            dir_complete: None,
        });
        self.forget_lists(window, cx);
        self.settle(window, cx);
    }

    /// The tile has no agent yet.
    pub fn is_draft(&self) -> bool {
        self.draft.is_some()
    }

    /// A first message waits for the agent it is starting: closing the tile would lose it.
    pub(crate) fn is_sending(&self) -> bool {
        self.first.is_some()
    }

    /// Whether this draft holds unsent work (typed text, attached images, or a first message starting an agent)
    /// that would be lost if the tile were dropped.
    pub(crate) fn has_draft_content(&self, cx: &App) -> bool {
        self.is_draft()
            && (!self.composer_text(cx).trim().is_empty()
                || !self.composer.read(cx).images().is_empty()
                || self.first.is_some())
    }

    /// The first message of a draft: it shows at once, and an agent starts for it.
    fn start_from_draft(&mut self, input: UserInput, cx: &mut Context<Self>) {
        self.setup_card = None;
        let Some(draft) = &self.draft else { return };
        let (start, host, cwd) = (draft.settings.start.clone(), draft.host.clone(), draft.dir.clone());
        let (on, before) = match &host {
            DraftHost::Local => (self.host_name.clone(), Vec::new()),
            DraftHost::Remote(name) => (name.clone(), settings_commands(&start)),
        };
        let shown = self.show_sending(&input);
        self.first = Some(First { input, shown: Some(shown), sent: false, before });
        (self.unchecked, self.checking) = (None, false);
        self.conn = Some(ConnState::Starting { host: on });
        cx.emit(SessionEvent::StartAgent { start, cwd, host });
    }

    /// The prompt as the transcript shows it while the agent has not echoed it.
    fn show_sending(&mut self, input: &UserInput) -> BlockId {
        let images = input.images.iter().map(|i| mu_front::block::ImageRef::of(&self.home, i)).collect();
        self.agent.local(Block::UserPrompt { text: input.text.clone(), command: None, images })
    }

    /// A click in the tile header: the `⋯` menu opens, closes, or runs one of its items.
    fn menu_press(&mut self, press: tile::Press, window: &mut Window, cx: &mut Context<Self>) {
        match press {
            tile::Press::Toggle => {
                let just_closed = self.menu_closed.is_some_and(|t| t.elapsed() < Duration::from_millis(250));
                self.menu.open = !self.menu.open && !just_closed;
            }
            tile::Press::Close => {
                if self.menu.open {
                    self.menu.open = false;
                    self.menu_closed = Some(Instant::now());
                }
            }
            tile::Press::Place(open) => self.toggle_place(open, window, cx),
            tile::Press::Row(n) => self.pick_place(n, window, cx),
            tile::Press::Dir(n) => self.pick_dir_candidate(n, window, cx),
            tile::Press::ConfirmDir => self.confirm_dir(window, cx),
            tile::Press::Dismiss => {
                if let Some(open) = self.close_place(window, cx)
                    && let Some(d) = &mut self.draft
                {
                    d.place_closed = Some((Instant::now(), open));
                }
            }
            tile::Press::Item(item) => {
                self.menu.open = false;
                match item {
                    tile::Item::Rename => {
                        self.composer.update(cx, |c, cx| {
                            c.set_text("/rename ", window, cx);
                            c.focus(window, cx);
                        });
                    }
                    tile::Item::Fork => {
                        self.send(Command::Fork);
                    }
                    tile::Item::Restart => self.request_restart(window, cx),
                    tile::Item::Lifecycle(_) => {
                        if let Some((_, request)) = self.menu.lifecycle.clone() {
                            cx.emit(SessionEvent::LifecycleRequest(request));
                        }
                    }
                    tile::Item::NewAgent => cx.emit(SessionEvent::NewAgent),
                    tile::Item::Detach => cx.emit(SessionEvent::CloseTile),
                    tile::Item::Stop => cx.emit(SessionEvent::StopAgent),
                }
            }
        }
        cx.notify();
    }

    /// A draft's host or folder button: its pop-up opens, or closes when it is the one open.
    fn toggle_place(&mut self, open: tile::Open, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = &self.draft else { return };
        let just_closed =
            d.place_closed.is_some_and(|(at, was)| was == open && at.elapsed() < Duration::from_millis(250));
        let was = d.open;
        self.close_place(window, cx);
        if was != Some(open)
            && !just_closed
            && let Some(d) = &mut self.draft
        {
            d.open = Some(open);
            if open == tile::Open::Folder
                && d.host == DraftHost::Local
                && let Some(hub) = crate::hub::Hub::of(cx, &self.home)
            {
                hub.update(cx, |h, cx| h.list_sessions(true, cx));
            }
            d.sel = match open {
                tile::Open::Host => d.places.hosts().iter().position(|h| *h == d.host).unwrap_or(0),
                tile::Open::Folder => d.places.folders(&d.host, &d.dir).iter().position(|p| *p == d.dir).unwrap_or(0),
            };
            self.menu.open = false;
            self.sync_focus(window, cx);
        }
        cx.notify();
    }

    /// Closes the open pop-up and the folder field in it, and gives the keys back to the composer. The pop-up that
    /// was open, if one was.
    fn close_place(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<tile::Open> {
        let d = self.draft.as_mut()?;
        let was = d.open.take();
        d.typing = None;
        d.dir_complete = None;
        if was.is_some() {
            self.sync_focus(window, cx);
            cx.notify();
        }
        was
    }

    fn start_dir_completion(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.draft.as_mut() else { return };
        let initial = dir_query(d.typing.as_deref().unwrap_or(""));
        let (q_tx, mut q_rx) = tokio::sync::mpsc::unbounded_channel();
        let (r_tx, mut r_rx) = tokio::sync::mpsc::unbounded_channel();
        ux::gone::send(q_tx.send(initial));
        let local = match &d.host {
            DraftHost::Local => {
                let Some(host) = self.host.clone() else { return };
                Some(cx.spawn(async move |_, _| {
                    while let Some(mut query) = q_rx.recv().await {
                        while let Ok(newer) = q_rx.try_recv() {
                            query = newer;
                        }
                        let reply = host.call(mu_front::host::cwd::COMPLETE_DIRS, mu_front::host::encode(&query)).await;
                        if r_tx.send((query, mu_front::host::decode(reply))).is_err() {
                            break;
                        }
                    }
                }))
            }
            DraftHost::Remote(host) => {
                let Some(target) = d.places.dir_target(host).cloned() else { return };
                let home = self.home.clone();
                if crate::io::connect(move || remote_dir_worker(home, target, q_rx, r_tx)).is_err() {
                    return;
                }
                None
            }
        };
        let task = cx.spawn(async move |this, cx| {
            let _local = local;
            while let Some((query, outcome)) = r_rx.recv().await {
                ux::gone::update(&this, cx, |this, cx| {
                    let Some(d) = this.draft.as_mut() else { return };
                    let Some(c) = d.dir_complete.as_mut() else { return };
                    if query.is_empty() {
                        c.loading = false;
                        c.error = outcome.err();
                        cx.notify();
                        return;
                    }
                    let current = d.typing.as_deref().map(dir_query);
                    if current.as_deref() == Some(query.as_str()) {
                        match outcome {
                            Ok(dirs) => {
                                c.dirs = dirs;
                                c.error = None;
                            }
                            Err(why) => {
                                c.dirs.clear();
                                c.error = Some(why);
                            }
                        }
                        c.loading = false;
                        c.sel = c.sel.filter(|i| *i < c.dirs.len());
                        cx.notify();
                    }
                });
            }
            ux::gone::update(&this, cx, |this, cx| {
                if let Some(c) = this.draft.as_mut().and_then(|d| d.dir_complete.as_mut())
                    && std::mem::take(&mut c.loading)
                {
                    cx.notify();
                }
            });
        });
        d.dir_complete = Some(DirCompletion {
            tx: Some(q_tx),
            dirs: Vec::new(),
            sel: None,
            loading: true,
            error: None,
            _task: Some(task),
        });
    }

    fn query_dir_completion(&mut self) {
        let Some(d) = self.draft.as_mut() else { return };
        let Some(typed) = d.typing.as_deref() else { return };
        let query = dir_query(typed);
        if let Some(c) = d.dir_complete.as_mut() {
            c.sel = None;
            if let Some(tx) = &c.tx {
                c.loading = true;
                ux::gone::send(tx.send(query));
            }
        }
    }

    fn pick_dir_candidate(&mut self, n: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picked) =
            self.draft.as_ref().and_then(|d| d.dir_complete.as_ref()).and_then(|c| c.dirs.get(n)).cloned()
        else {
            return;
        };
        if let Some(d) = self.draft.as_mut() {
            d.typing = Some(picked);
        }
        self.query_dir_completion();
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn confirm_dir(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.draft.as_mut() else { return };
        let selected = d.dir_complete.as_ref().and_then(|c| c.sel.and_then(|i| c.dirs.get(i)).cloned());
        let Some(raw) = selected.or_else(|| d.typing.clone()) else { return };
        let chosen = clean_dir(&raw);
        if !chosen.is_empty() {
            d.dir = match d.host {
                DraftHost::Local => {
                    let path = dir_query(chosen);
                    d.local_dir = self.home.expand_tilde(&path).unwrap_or_else(|| PathBuf::from(path));
                    d.local_dir.clone()
                }
                DraftHost::Remote(_) => PathBuf::from(chosen),
            };
            cx.emit(SessionEvent::PickedFolder(d.host.clone(), d.dir.clone()));
            self.close_place(window, cx);
        }
    }

    /// A row of the open pop-up: a host, a folder, or an option to add one.
    fn pick_place(&mut self, n: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = &mut self.draft else { return };
        match d.open {
            Some(tile::Open::Host) => {
                // The row after the hosts is `Add Remote…`.
                let Some(host) = d.places.hosts().into_iter().nth(n) else {
                    self.close_place(window, cx);
                    cx.emit(SessionEvent::AddRemote);
                    return;
                };
                d.dir = d.places.dir_on(&host, &d.local_dir);
                d.host = host.clone();
                cx.emit(SessionEvent::PickedHost(host));
                self.close_place(window, cx);
            }
            Some(tile::Open::Folder) => {
                let dirs = d.places.folders(&d.host, &d.dir);
                if let Some(dir) = dirs.get(n) {
                    d.dir = dir.clone();
                    if d.host == DraftHost::Local {
                        d.local_dir = d.dir.clone();
                    }
                    cx.emit(SessionEvent::PickedFolder(d.host.clone(), d.dir.clone()));
                    self.close_place(window, cx);
                } else {
                    d.typing = Some(String::new());
                    self.start_dir_completion(cx);
                    self.focus.focus(window, cx);
                }
            }
            None => return,
        }
        cx.notify();
    }

    /// A key typed into a draft's folder field: text, Backspace, Return (the draft starts there) or Esc. `false`
    /// when no field is open, so the key is not this field's.
    pub(super) fn place_key(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.draft.as_ref() else { return false };
        let Some(open) = d.open else { return false };
        if let Some(mut text) = d.typing.clone() {
            if keys::is(&key, Prim::Cancel) {
                self.close_place(window, cx);
                return true;
            } else if keys::is(&key, Prim::Submit) {
                self.confirm_dir(window, cx);
                return true;
            } else if keys::is(&key, Prim::Tab) {
                if let Some(next) = d.dir_complete.as_ref().and_then(|c| tab_complete(&text, &c.dirs, c.sel)) {
                    if let Some(d) = &mut self.draft {
                        d.typing = Some(next);
                    }
                    self.query_dir_completion();
                    cx.notify();
                }
                return true;
            } else if keys::is(&key, Prim::Down) || self.km.hit(&keymap::MENU_NEXT, &key) {
                if let Some(c) = self.draft.as_mut().and_then(|d| d.dir_complete.as_mut())
                    && !c.dirs.is_empty()
                {
                    c.sel = Some(match c.sel {
                        None => 0,
                        Some(i) => (i + 1) % c.dirs.len(),
                    });
                    cx.notify();
                }
                return true;
            } else if keys::is(&key, Prim::Up) || self.km.hit(&keymap::MENU_PREV, &key) {
                if let Some(c) = self.draft.as_mut().and_then(|d| d.dir_complete.as_mut())
                    && !c.dirs.is_empty()
                {
                    c.sel = Some(match c.sel {
                        None | Some(0) => c.dirs.len() - 1,
                        Some(i) => i - 1,
                    });
                    cx.notify();
                }
                return true;
            } else if keys::text_edit(&key) == Some(keys::Text::KillLine) {
                text.clear();
            } else if keys::is_any(&key, Prim::Backspace) {
                text.pop();
            } else if let Some(c) = keys::typed(&key) {
                text.push(c);
            } else {
                return true;
            }
            if let Some(d) = &mut self.draft {
                d.typing = Some(text);
            }
            self.query_dir_completion();
            cx.notify();
            return true;
        }
        let count = match open {
            tile::Open::Host => d.places.hosts().len() + 1,
            tile::Open::Folder => d.places.folders(&d.host, &d.dir).len() + 1,
        };
        if keys::is(&key, Prim::Cancel) || self.km.hit(&keymap::MENU_CLOSE, &key) {
            self.close_place(window, cx);
        } else if keys::is(&key, Prim::Submit) {
            let sel = d.sel.min(count.saturating_sub(1));
            self.pick_place(sel, window, cx);
        } else if (keys::is(&key, Prim::Up) || self.km.hit(&keymap::MENU_PREV, &key))
            && count > 0
            && let Some(d) = &mut self.draft
        {
            let cur = d.sel.min(count - 1);
            d.sel = if cur == 0 { count - 1 } else { cur - 1 };
            cx.notify();
        } else if (keys::is(&key, Prim::Down) || self.km.hit(&keymap::MENU_NEXT, &key))
            && count > 0
            && let Some(d) = &mut self.draft
        {
            let cur = d.sel.min(count - 1);
            d.sel = (cur + 1) % count;
            cx.notify();
        }
        true
    }

    /// Pasted text goes into the folder field, if one is open: its first line.
    pub(super) fn paste_into_place(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.draft.as_mut() else { return false };
        let Some(typed) = d.typing.as_mut() else { return false };
        if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
            typed.push_str(text.lines().next().map_or("", str::trim));
            self.query_dir_completion();
            cx.notify();
        }
        true
    }

    /// A draft on a remote that is no longer listed goes back to this machine.
    pub fn set_places(&mut self, places: Places, cx: &mut Context<Self>) {
        let Some(d) = &mut self.draft else { return };
        if d.places == places {
            return;
        }
        let folder_selection = (d.open == Some(tile::Open::Folder) && d.typing.is_none())
            .then(|| d.places.folders(&d.host, &d.dir).get(d.sel).cloned());
        let mut fell_back = false;
        if let DraftHost::Remote(name) = &d.host
            && !places.hosts().contains(&DraftHost::Remote(name.clone()))
        {
            (d.host, d.dir) = (DraftHost::Local, d.local_dir.clone());
            fell_back = true;
        }
        if let Some(selected) = folder_selection {
            let folders = places.folders(&d.host, &d.dir);
            d.sel = match selected {
                Some(path) => folders
                    .iter()
                    .position(|p| *p == path)
                    .or_else(|| folders.iter().position(|p| *p == d.dir))
                    .unwrap_or(0),
                None => folders.len(),
            };
        }
        d.places = places;
        if fell_back {
            cx.emit(SessionEvent::DraftHostFallback);
        }
        cx.notify();
    }

    /// A draft's `Cancel` while its agent starts: the message is back in the composer, the tile is a draft again, and
    /// the window drops what the start makes.
    fn cancel_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.conn = None;
        let Some(first) = self.first.take() else { return };
        if let Some(id) = first.shown {
            self.agent.drop_local(id);
        }
        self.restore(vec![first.input], window, cx);
        self.notice("Start cancelled: the message is back in the composer");
        cx.emit(SessionEvent::CancelStart);
    }

    /// The first message is not sent yet (setup is unfinished): it goes back to the composer.
    pub(crate) fn hold_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(first) = self.first.take() else { return };
        if let Some(id) = first.shown {
            self.agent.drop_local(id);
        }
        self.unchecked = None;
        self.conn = None;
        self.restore(vec![first.input], window, cx);
        self.settle(window, cx);
    }

    /// What a draft will start with, where.
    pub(crate) fn draft_start(&self) -> Option<(AgentStart, DraftHost)> {
        self.draft.as_ref().map(|d| (d.settings.start.clone(), d.host.clone()))
    }

    /// The model setup chose: a draft's, or the one a held attached agent switches to.
    pub(crate) fn set_draft_model(&mut self, selector: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.draft.is_some() || self.held.is_some() {
            self.chose(Chip::Model, selector, window, cx);
        }
        if self.draft.is_none() && self.held.is_some() {
            self.agent.status.model_id = mu_base::models::split_level(selector).0;
        }
    }

    /// Shows `spec` (a model with an optional level; none is the host's unnamed default) in a draft's chips without
    /// choosing it: the agent still starts with its host's default.
    pub(crate) fn show_default_model(&mut self, spec: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.draft.as_ref() else { return };
        let (id, level) = spec.map_or(("default".to_string(), None), mu_base::models::split_level);
        let status = &mut self.agent.status;
        let thinking = match (&draft.settings.start.thinking, level) {
            (Some(_), _) => status.thinking.clone(),
            (None, Some(level)) => level.as_str().to_string(),
            (None, None) => "default".to_string(),
        };
        let name = id.trim_start_matches('@').to_string();
        if (&status.model_id, &status.model_name, &status.thinking) == (&id, &name, &thinking) {
            return;
        }
        status.persistent = self.composer.read(cx).model_takes_persistent(&id);
        (status.model_id, status.model_name, status.thinking) = (id, name, thinking);
        self.composer.update(cx, |c, cx| c.sync(&self.agent, false, None, None, window, cx));
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn model_chip(&self) -> (String, String) {
        (self.agent.status.model_name.clone(), self.agent.status.thinking.clone())
    }

    /// The profile's saved mode, for a draft that did not choose its own.
    pub(crate) fn inherit_draft_permissions(
        &mut self,
        mode: PermissionMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(draft) = self.draft.as_mut().filter(|d| !d.mode_chosen) else { return };
        if draft.settings.start.permissions.as_deref() == Some(mode.as_str()) && self.agent.status.permissions == mode {
            return;
        }
        draft.settings.start.permissions = Some(mode.as_str().to_string());
        self.agent.status.permissions = mode;
        self.composer.update(cx, |c, cx| c.sync(&self.agent, false, None, None, window, cx));
    }

    /// The setup checklist saved `mode`: it replaces a draft's choice, and a held agent without a `--permissions`
    /// override takes it.
    pub(crate) fn save_permissions(&mut self, mode: PermissionMode, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(draft) = self.draft.as_mut() {
            draft.mode_chosen = false;
            self.inherit_draft_permissions(mode, window, cx);
        } else if self.held == Some(None) {
            self.mode_picked = false;
            self.send(Command::SetPermissionMode(mode));
        }
    }

    pub(crate) fn set_gate_first(&mut self, on: bool) {
        self.gate_first = on;
    }

    /// The draft's host cannot be asked before the agent exists: the agent's is, before the first task goes.
    pub(crate) fn check_on_attach(&mut self) {
        self.unchecked = Some(self.draft.as_ref().is_some_and(|d| d.mode_chosen));
    }

    /// Brings options captured at send time up to date with a permission choice saved since.
    pub(crate) fn refresh_captured(&mut self, start: &mut AgentStart) {
        let Some(draft) = self.draft.as_ref().filter(|d| !d.mode_chosen) else { return };
        start.permissions.clone_from(&draft.settings.start.permissions);
        if matches!(draft.host, DraftHost::Remote(_))
            && let Some(first) = self.first.as_mut()
        {
            first.before = settings_commands(start);
        }
    }

    /// What setup is for: a draft's options and host, or those of an attached agent whose task was held.
    pub(crate) fn setup_target(&self) -> Option<(AgentStart, DraftHost)> {
        self.draft_start().or_else(|| {
            self.held?;
            let start = AgentStart { model: self.agent_model(), ..AgentStart::default() };
            Some((start, self.attached_host()))
        })
    }

    pub(crate) fn agent_model(&self) -> Option<String> {
        Some(self.agent.status.model_id.clone()).filter(|m| !m.is_empty() && m != "default")
    }

    pub(crate) fn attached_host(&self) -> DraftHost {
        match self.target() {
            Some(Target::Remote { host, .. }) => DraftHost::Remote(host.clone()),
            _ => DraftHost::Local,
        }
    }

    pub(crate) fn is_checking(&self) -> bool {
        self.checking && self.first.is_some()
    }

    /// The checked first task goes. `r` is `None` for a host that cannot be asked.
    pub(crate) fn release_first(&mut self, r: Option<&Readiness>, window: &mut Window, cx: &mut Context<Self>) {
        self.checking = false;
        self.held = None;
        let chosen = self.unchecked.take().unwrap_or(false) || self.mode_picked;
        if let Some(first) = self.first.as_mut() {
            if !chosen && let Some(r) = r {
                saved_mode_commands(&mut first.before, r, self.agent.status.permissions);
            }
            if let Some(id) = first.shown.take() {
                self.agent.drop_local(id);
            }
        }
        self.send_first(window, cx);
        self.settle(window, cx);
    }

    /// The first task of an attached agent cannot go yet: it returns to the composer. The agent keeps the settings
    /// its draft showed, except an inherited mode the host's saved choice or `--permissions` overrides.
    pub(crate) fn hold_first(&mut self, r: Option<&Readiness>, window: &mut Window, cx: &mut Context<Self>) {
        self.checking = false;
        let chosen = self.unchecked.take().unwrap_or(false) || self.mode_picked;
        self.mode_picked = chosen;
        let Some(mut first) = self.first.take() else { return };
        if let Some(id) = first.shown {
            self.agent.drop_local(id);
        }
        if !chosen {
            match r {
                Some(r) => saved_mode_commands(&mut first.before, r, self.agent.status.permissions),
                None => first.before.retain(|c| !matches!(c, Command::SetPermissionMode(_))),
            }
        }
        for c in first.before {
            self.send(c);
        }
        self.held = r.map(|r| r.permissions_flag);
        self.restore(vec![first.input], window, cx);
        self.settle(window, cx);
    }

    fn has_prompt(&self) -> bool {
        let shown = self.first.as_ref().and_then(|f| f.shown);
        self.agent.earlier().is_some()
            || self.agent.entries().iter().any(|e| Some(e.id) != shown && matches!(e.block, Block::UserPrompt { .. }))
    }

    /// The host pop-up opens, as its header button does.
    pub(crate) fn open_host_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_place(tile::Open::Host, window, cx);
    }

    pub(crate) fn set_setup_card(&mut self, card: Option<Card>, cx: &mut Context<Self>) {
        if self.setup_card != card {
            self.setup_card = card;
            cx.notify();
        }
    }

    #[cfg(test)]
    pub(crate) fn setup_card(&self) -> Option<&Card> {
        self.setup_card.as_ref()
    }

    /// The agent did not start: the message is back in the composer, and the dock says why.
    pub fn start_failed_draft(&mut self, why: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(first) = self.first.take() else { return self.start_failed(why, window, cx) };
        if let Some(id) = first.shown {
            self.agent.drop_local(id);
        }
        let host = match self.draft.as_ref().map(|d| &d.host) {
            Some(DraftHost::Remote(name)) => name.clone(),
            _ => self.host_name.clone(),
        };
        self.conn = Some(ConnState::StartFailed { host, why });
        self.failed_first = Some(first.input.clone());
        self.restore(vec![first.input], window, cx);
        self.settle(window, cx);
    }

    /// The failed start's `Try Again`: the message that was sent goes again, as the first message of the draft.
    fn start_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.failed_first.take() else { return };
        self.composer.update(cx, |c, cx| c.set_text("", window, cx));
        self.conn = None;
        if self.cold.is_some() {
            return self.send_to_read(input, window, cx);
        }
        self.start_from_draft(input, cx);
    }

    /// The history is read: a draft's first message goes to its new agent, and shows again (a replay empties what
    /// the client added) until the agent's own echo replaces it.
    fn send_first(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.first.as_ref().filter(|f| !f.sent).map(|f| f.input.clone()) else { return };
        if self.unchecked.is_some() {
            if self.gate_first && !self.agent.observing && !self.has_prompt() {
                if !self.checking {
                    self.checking = true;
                    let shown = self.show_sending(&input);
                    if let Some(first) = self.first.as_mut() {
                        first.shown = Some(shown);
                    }
                    cx.emit(SessionEvent::CheckFirst);
                }
                return;
            }
            self.unchecked = None;
        }
        if let Some(first) = self.first.as_mut() {
            first.sent = true;
        }
        let shown = self.show_sending(&input);
        if let Some(first) = self.first.as_mut() {
            first.shown = Some(shown);
        }
        // gate: allow(swallowed-error) no first message pending means no commands were held back
        let before = self.first.as_mut().map(|f| std::mem::take(&mut f.before)).unwrap_or_default();
        for c in before {
            self.send(c);
        }
        if self.send(Command::Prompt(input.clone())) {
            self.agent.running = true;
        } else {
            self.first_echoed();
            self.restore(vec![input], window, cx);
        }
    }

    /// The agent echoed the first message: the stand-in goes.
    fn first_echoed(&mut self) {
        // A prompt replayed from a session's history is not the echo of one that has not gone yet.
        if let Some(first) = self.first.take_if(|f| f.sent)
            && let Some(id) = first.shown
        {
            self.agent.drop_local(id);
        }
    }

    pub fn set_agent_id(&mut self, id: String) {
        self.bind(Target::Local { id });
    }

    /// Preserve the poll streak when rebinding to the same target.
    pub fn bind(&mut self, target: Target) {
        if self.binding.as_ref().is_none_or(|b| b.target != target) {
            self.binding = Some(Binding::new(target));
        }
    }

    pub fn target(&self) -> Option<&Target> {
        self.binding.as_ref().map(|b| &b.target)
    }

    /// The active bridge's handshake id, not the tile's saved agent or the machine's name.
    pub fn client_id(&self) -> Option<&str> {
        if self.ended { None } else { self.session.as_ref().and_then(Session::client_id) }
    }

    pub fn row_key(&self) -> Option<String> {
        self.target().map(Target::row_key).or_else(|| self.cold.as_ref().and_then(|_| self.session_id()))
    }

    pub fn phase(&self) -> Phase {
        match &self.conn {
            None if self.draft.is_some() => Phase::Draft,
            None => Phase::Live,
            Some(ConnState::Attaching { .. }) => Phase::Attaching,
            Some(ConnState::Reconnecting { .. }) => Phase::Reconnecting,
            Some(ConnState::Detached { .. }) => Phase::Detached,
            Some(ConnState::Exited { .. }) => Phase::Exited,
            Some(ConnState::Starting { .. } | ConnState::Restarting { .. } | ConnState::Moving { .. }) => {
                Phase::Starting
            }
            Some(ConnState::StartFailed { .. } | ConnState::WireMismatch { .. }) => Phase::Failed,
        }
    }

    pub fn observe(&mut self, seen: Seen, asked: Instant) -> Act {
        let phase = self.phase();
        self.binding.as_mut().map_or(Act::Keep, |b| b.observe(phase, seen, asked, Instant::now()))
    }

    pub fn agent_gone(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.session = None;
        self.host = None;
        self.drain_task = None;
        self.ended = true;
        self.agent.running = false;
        self.agent.catching_up = false;
        let host = self.host_name.clone();
        self.notice(&format!("The agent on {host} is no longer running"));
        self.conn = Some(ConnState::Exited { host, can_restart: self.can_restart() });
        self.settle(window, cx);
    }

    /// Use the same reconnect path as `/reconnect` even if the transport still looks open.
    pub fn reconnect_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(host) = self.host.clone() else { return };
        cx.spawn_in(window, async move |this, cx| {
            if let Err(e) = host.call(mu_front::host::startup::RECONNECT, serde_json::Value::Null).await {
                ux::gone::update(&this, cx, |this, cx| {
                    this.error(&format!("Cannot reconnect: {e}"));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Records the local session file and working directory this tile is resuming, so a failed resume can be retried.
    pub fn set_resume_target(&mut self, path: PathBuf, cwd: Option<PathBuf>) {
        self.resume_session = Some(path);
        if let Some(cwd) = cwd.filter(|c| !c.as_os_str().is_empty()) {
            self.cwd = cwd;
        }
    }

    /// Even an unknown remote folder (empty) must replace the local start directory if the attach fails.
    pub fn set_cwd(&mut self, cwd: PathBuf) {
        self.cwd = cwd;
    }

    pub fn move_client(&self) -> Outcome<&str> {
        if self.schedule.pending() {
            return Err(Refusal::new("Cancel scheduled prompts before moving this session"));
        }
        if self.running()
            || self.needs_you()
            || self.jobs_active()
            || self.child.is_some()
            || self.agent.pty.is_some()
            || !self.agent.queued.steer.is_empty()
            || !self.agent.queued.follow_up.is_empty()
        {
            return Err(Refusal::new("Wait for the session to become idle before moving it"));
        }
        if self.phase() != Phase::Live || self.catching_up() {
            return Err(Refusal::new("Connect to the session before moving it"));
        }
        if self.is_observing() {
            return Err(Refusal::new("Restart the agent to move the session: this one only lets a single client send"));
        }
        self.client_id().ok_or_else(|| Refusal::new("Connect to the session before moving it"))
    }

    pub fn begin_move(
        &mut self,
        destination: String,
        _: Confirmed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Outcome<Session> {
        // Keep draining until the bridge ends, so it can deliver Exit before closing the transport.
        if !self.session.as_ref().is_some_and(|session| session.send(Command::Exit)) {
            return Err(Refusal::new("The connection closed before the move could start"));
        }
        let session = self.session.take().expect("the session just accepted Exit");
        self.host = None;
        self.conn = Some(ConnState::Moving { destination });
        self.settle(window, cx);
        Ok(session)
    }

    pub fn end_move(&mut self) {
        self.drain_task = None;
    }

    pub fn moved_to(&mut self, row: &mu_front::host::sessions::LiveRow) {
        self.resume_session = None;
        self.agent.status.session_path = None;
        if row.host.is_none() {
            self.set_host_name(mu_common::host::name());
            self.set_resume_target(row.live.path.clone(), row.live.cwd.clone());
            self.agent.status.session_path = Some(row.live.path.to_string_lossy().into_owned());
        }
    }

    /// Whether this tile knows a session it can restart in place when its agent dies.
    pub fn can_restart(&self) -> bool {
        self.draft.is_none() && (self.restartable || self.agent_id().is_some() || self.resume_session.is_some())
    }

    /// The local session (file path or agent id) and working directory to resume when restarting a local agent.
    pub fn restart_target(&self) -> Option<(PathBuf, PathBuf)> {
        let session = self
            .agent
            .status
            .session_path
            .as_ref()
            .map(PathBuf::from)
            .or_else(|| self.resume_session.clone())
            .or_else(|| self.agent_id().map(PathBuf::from))?;
        Some((session, self.cwd.clone()))
    }

    /// Tells the shell to restart this tile's agent in place, dropping any stuck reconnect loop first.
    pub(super) fn request_restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_restart() {
            return;
        }
        self.begin_restart(window, cx);
        cx.emit(SessionEvent::RestartAgent);
    }

    /// Enters the restarting state while the shell spawns the replacement agent.
    pub fn begin_restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.child_usage.clear();
        self.tree_spend = None;
        self.session = None;
        self.drain_task = None;
        self.ended = false;
        self.agent.catching_up = false;
        self.conn = Some(ConnState::Restarting { host: self.host_name.clone() });
        self.settle(window, cx);
    }

    /// Cancels an in-flight restart and returns the dock to the exited state.
    pub(super) fn cancel_restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ended = true;
        self.conn = Some(ConnState::Exited { host: self.host_name.clone(), can_restart: self.can_restart() });
        self.notice("Restart cancelled");
        cx.emit(SessionEvent::CancelStart);
        self.settle(window, cx);
    }

    /// The restart failed: shows the error in the transcript and returns the dock to the exited state.
    pub fn restart_failed(&mut self, why: String, window: &mut Window, cx: &mut Context<Self>) {
        self.agent.local(Block::Error { text: why });
        self.ended = true;
        self.conn = Some(ConnState::Exited { host: self.host_name.clone(), can_restart: self.can_restart() });
        self.settle(window, cx);
    }

    /// The id of the tile's agent, when it is this machine's.
    pub fn agent_id(&self) -> Option<&str> {
        self.target().and_then(Target::local_id)
    }

    /// Settings changed a key: the tile and its composer read keys with the new keymap.
    pub fn set_keymap(&mut self, km: Rc<Keymap>, cx: &mut Context<Self>) {
        self.composer.update(cx, |c, _| c.set_keymap(km.clone()));
        self.km = km;
        cx.notify();
    }

    /// `[gui] shortcut_hints` changed: the tile, its composer and the cached transcript draw (or drop) the hints.
    pub fn set_hints(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.hints != on {
            self.hints = on;
            cx.notify();
        }
    }

    pub fn set_show_thinking(&mut self, show: bool, cx: &mut Context<Self>) {
        if self.agent.stream.show_thinking() != show {
            self.agent.set_thinking_default(show);
            cx.notify();
        }
    }

    pub fn set_smooth_streaming(&mut self, smooth: bool) {
        self.agent.set_smooth_streaming(smooth);
    }

    pub fn set_default_fold(&mut self, fold: Fold) {
        self.agent.set_default_fold(fold);
        self.transcript.depth =
            if fold.expanded() { transcript::FoldDepth::Expanded } else { transcript::FoldDepth::Compact };
    }

    /// The app's theme changed (`/theme`): the tile draws with it from the next frame.
    pub fn set_theme(&mut self, t: Theme, cx: &mut Context<Self>) {
        self.t = t;
        cx.notify();
    }

    /// The shell's tile state: whether this session's tile has the focus (it then takes the keys) and whether it is
    /// dimmed.
    pub fn set_tile(&mut self, focused: bool, dimmed: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.tile_focus == focused && self.dimmed == dimmed {
            return;
        }
        let moved = self.tile_focus != focused;
        self.tile_focus = focused;
        self.dimmed = dimmed;
        if moved {
            self.sync_presence();
        }
        self.sync_focus(window, cx);
        cx.notify();
    }

    /// Whether this session is currently shown inside the floating request panel (which provides its own header).
    pub fn set_floating(&mut self, floating: bool, cx: &mut Context<Self>) {
        if self.floating == floating {
            return;
        }
        self.floating = floating;
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn tile_focused(&self) -> bool {
        self.tile_focus
    }

    /// A request waits in the tile: the tile needs the user.
    pub fn needs_you(&self) -> bool {
        self.request_docked()
    }

    /// A turn is running.
    pub fn running(&self) -> bool {
        self.agent.running
    }

    /// A background job is active.
    pub fn jobs_active(&self) -> bool {
        self.agent.jobs.iter().any(|j| j.state.is_active())
    }

    /// The view is catching up on what the agent sent while it was away: nothing notifies.
    pub fn catching_up(&self) -> bool {
        self.agent.catching_up
    }

    pub fn is_observing(&self) -> bool {
        self.agent.observing
    }

    /// The agent's session from the bridge: its events come in through `on_out`, which `drain` feeds.
    pub fn attach(&mut self, mut session: Session, window: &mut Window, cx: &mut Context<Self>) {
        self.draft = None;
        self.cold = None;
        // An attach after a detach starts the tile's connection afresh.
        self.ended = false;
        self.conn = Some(ConnState::Attaching { host: self.host_name.clone(), messages: None });
        let mut output = session.take_output();
        self.child_usage.clear();
        self.tree_spend = None;
        self.lists.reset();
        self.host = Some(session.host());
        self.session = Some(session);
        self.presence.forget();
        self.sync_presence();
        self.drain_task = Some(cx.spawn_in(window, async move |this, cx| {
            while let Some(first) = output.recv().await {
                // What has already arrived is taken together (a history replay is thousands of messages) and
                // the window gets a turn between batches, so it never waits on a long replay.
                let mut batch = vec![first];
                while batch.len() < BATCH {
                    match output.try_recv() {
                        Ok(more) => batch.push(more),
                        // gate: allow(swallowed-error) nothing more is queued (or the agent's channel closed): the batch ends
                        Err(_) => break,
                    }
                }
                let full = batch.len() == BATCH;
                let alive = this.update_in(cx, |this, window, cx| this.on_batch(batch, window, cx));
                if alive.is_err() {
                    break;
                }
                if full {
                    cx.background_executor().timer(std::time::Duration::from_millis(1)).await;
                }
            }
        }));
        // The attach's state shows at once (a wire mismatch's banner goes), not with the first thing the agent says.
        self.settle(window, cx);
    }

    /// The agent did not start: the reason is shown in the tile.
    pub fn start_failed(&mut self, why: String, window: &mut Window, cx: &mut Context<Self>) {
        self.agent.local(Block::Error { text: why });
        self.conn = Some(ConnState::Exited { host: self.host_name.clone(), can_restart: self.can_restart() });
        self.ended = true;
        self.settle(window, cx);
    }

    /// Puts `text` in the composer, unsent: the agent list's message goes this way.
    pub fn draft(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.composer.update(cx, |c, cx| c.set_text(text, window, cx));
    }

    pub(super) fn restore_draft(&mut self, draft: UserInput, window: &mut Window, cx: &mut Context<Self>) {
        if draft.pasted.is_empty() && draft.images.is_empty() {
            self.draft(&draft.text, window, cx);
        } else {
            self.restore(vec![draft], window, cx);
        }
    }

    // ------------------------------------------------------------------ programs the window runs

    /// The composer's external editor: the text goes to a private file, and the editor's result comes back as the
    /// composer's text.
    fn edit_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).display_text(cx);
        // The private file is written in the background; the editor starts once it is there.
        let file = guard::spawn(cx.background_executor(), move || child::private_file(&text));
        cx.spawn_in(window, async move |this, cx| {
            let file = file.await;
            ux::gone::update_in(&this, cx, |this, window, cx| match file {
                Ok(path) => {
                    let run = RunChild {
                        argv: vec![path.clone().into_os_string()],
                        env: Vec::new(),
                        cwd: None,
                        then: ChildThen::ComposerEdit(path),
                    };
                    this.run_program(run, window, cx);
                }
                Err(e) => this.error(&format!("Cannot create temp file: {e}")),
            });
        })
        .detach();
    }

    /// Edits a host file here: the host sends its text, the editor works on a private copy, and a changed text is
    /// written back when the editor exits (`child_done`).
    pub fn edit_host_file(
        &mut self,
        host_path: PathBuf,
        missing_ok: bool,
        what: &'static str,
        then: fn(HostEdit) -> ChildThen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(host) = self.host.clone() else { return self.notice("Not connected: the file cannot be read") };
        let args = ReadFile { path: host_path.clone(), missing_ok };
        cx.spawn_in(window, async move |this, cx| {
            let read: Result<String, String> = crate::views::plan::call(&host, READ_FILE, &args).await;
            let made = match read {
                Ok(before) => {
                    let text = before.clone();
                    let tmp = guard::spawn(cx.background_executor(), move || child::private_file(&text)).await;
                    Ok((before, tmp))
                }
                Err(e) => Err(e),
            };
            ux::gone::update_in(&this, cx, |this, window, cx| match made {
                Err(e) => this.error(&format!("Cannot read {what}: {e}")),
                Ok((before, Ok(tmp))) => {
                    let run = RunChild {
                        argv: vec![tmp.clone().into_os_string()],
                        env: Vec::new(),
                        cwd: None,
                        then: then(HostEdit { host: host_path, tmp, before }),
                    };
                    this.run_program(run, window, cx);
                }
                Ok((_, Err(e))) => this.error(&format!("Cannot create temp file: {e}")),
            });
        })
        .detach();
    }

    /// Runs `run` for the agent: `$VISUAL` on its own while the dock waits (Cancel kills it), `$EDITOR` in a terminal
    /// on this tile, or the default app (Done ends the wait). `mu --attach` is a native session, not a program.
    fn run_program(&mut self, run: RunChild, window: &mut Window, cx: &mut Context<Self>) {
        self.run_program_at_line(run, None, window, cx);
    }

    fn run_program_at_line(&mut self, run: RunChild, line: Option<u32>, window: &mut Window, cx: &mut Context<Self>) {
        if self.child.is_some() {
            return self.notice("Another program already has the window");
        }
        if matches!(run.then, ChildThen::Attach) {
            let Some(command) = run.argv.get(2).map(|c| c.to_string_lossy().into_owned()) else {
                self.error("Cannot attach: the command has no attach line.");
                return cx.notify();
            };
            return cx.emit(SessionEvent::Attach(command));
        }
        let size = self.size(window);
        let started = match line {
            Some(line) => child::run_at_line(&self.home, run, &self.editors, size, Some(line)),
            None => child::run(&self.home, run, &self.editors, size),
        };
        match started {
            // A session taken over is a native tile: the agent list takes it (`t`) and attaches the tile.
            Started::Native => cx.emit(SessionEvent::OpenView("agents")),
            Started::Failed(fx) => self.child_effects(fx, window, cx),
            Started::Running(mut running) => {
                let mut events = std::mem::replace(&mut running.events, unbounded_channel().1);
                self.child = Some(*running);
                cx.spawn_in(window, async move |this, cx| {
                    while let Some(ev) = events.recv().await {
                        let last = matches!(ev, ChildEvent::Exited(_));
                        if this.update_in(cx, |this, window, cx| this.child_event(ev, window, cx)).is_err() || last {
                            break;
                        }
                    }
                })
                .detach();
            }
        }
        cx.notify();
    }

    /// The program's screen, or its exit, from the events of `run_program`.
    fn child_event(&mut self, ev: ChildEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            ChildEvent::Output(text) => {
                if let Some(t) = self.child.as_mut().and_then(|c| c.terminal.as_mut()) {
                    t.feed(&text);
                }
            }
            ChildEvent::Exited(status) => {
                if let Some(running) = self.child.take() {
                    // What an exit means reads and removes the files the program worked on: not on this thread.
                    let done = guard::spawn(cx.background_executor(), move || child_done(running.then, status));
                    cx.spawn_in(window, async move |this, cx| {
                        let fx = done.await;
                        ux::gone::update_in(&this, cx, |this, window, cx| {
                            this.child_effects(fx, window, cx);
                            this.settle(window, cx);
                        });
                    })
                    .detach();
                }
            }
        }
        self.settle(window, cx);
    }

    /// What a program's exit, or a host call it asked for, leaves for the window.
    fn child_effects(&mut self, fx: Vec<ChildEffect>, window: &mut Window, cx: &mut Context<Self>) {
        for e in fx {
            match e {
                ChildEffect::Notice(t) => self.notice(&t),
                ChildEffect::Error(t) => self.error(&t),
                ChildEffect::SetComposer(t) => self.composer.update(cx, |c, cx| c.set_text(&t, window, cx)),
                ChildEffect::OpenSessions => cx.emit(SessionEvent::OpenView("agents")),
                ChildEffect::SetReview(text) => {
                    if let Some(Dock::Review(r)) = &mut self.dialogs.shown {
                        r.review.content = text;
                    }
                }
                ChildEffect::HostCall { name, args, next } => {
                    let Some(host) = self.host.clone() else { continue };
                    let written = (name == mu_front::host::plans::WRITE_FILE)
                        .then(|| args["path"].as_str().map(PathBuf::from))
                        .flatten();
                    cx.spawn_in(window, async move |this, cx| {
                        let reply = host.call(name, args).await;
                        let ok = reply.is_ok();
                        ux::gone::update_in(&this, cx, |this, window, cx| {
                            this.child_effects(child_reply(next, reply), window, cx);
                            if let Some(path) = written.filter(|_| ok) {
                                cx.emit(SessionEvent::HostFileWritten(path));
                            }
                        });
                    })
                    .detach();
                }
            }
        }
    }

    /// The dock's Cancel (`cancel`: kills the program) or Done (ends a default app's wait).
    pub fn child_stop(&mut self, cancel: bool) {
        if let Some(c) = &self.child {
            if cancel { c.cancel() } else { c.done() }
        }
    }

    /// The program the tile runs, if it is drawn in the tile (`$EDITOR`): its screen rows and cursor.
    pub fn child_screen(&self) -> Option<(Vec<String>, (usize, usize))> {
        let s = self.child.as_ref()?.terminal.as_ref()?.screen();
        Some((s.text_rows(), s.cursor))
    }

    /// The program's line and kind, when the dock shows it (the terminal is drawn in the tile instead).
    pub fn child_line(&self) -> Option<(String, child::Mode)> {
        let c = self.child.as_ref().filter(|c| c.terminal.is_none())?;
        Some((c.line.clone(), c.mode))
    }

    /// The window's size in terminal cells, as a child's terminal is drawn.
    fn size(&self, window: &Window) -> (usize, usize) {
        let s = window.viewport_size();
        let z = crate::zoom::factor(window);
        let cell_w = ty::CODE.size * 0.6 * z;
        ((f32::from(s.width) / cell_w).max(0.0) as usize, (f32::from(s.height) / (ty::CODE.line * z)).max(0.0) as usize)
    }

    // ------------------------------------------------------------------ slash commands and the palette's lists

    /// A slash command, typed or picked: `line` is the command and its argument, without the slash.
    fn slash(&mut self, line: &str, window: &mut Window, cx: &mut Context<Self>) {
        let mut words = line.trim().trim_start_matches('/').splitn(2, char::is_whitespace);
        let name = words.next().unwrap_or("");
        let arg = words.next().unwrap_or("").trim();
        if let Some(why) = mu_front::commands::busy_refusal(name, arg, self.agent.running) {
            return self.notice(why);
        }
        if self.slash_arguments(name, arg, cx) {
            return;
        }
        match (name, arg.is_empty()) {
            // A subcommand that needs a server, typed without one, picks it from the list.
            ("mcp", _)
                if matches!(arg, "" | "remove" | "rm" | "enable" | "disable" | "reconnect" | "test" | "login") =>
            {
                cx.emit(SessionEvent::Setup(setup::Start::Mcp))
            }
            ("context", true) => cx.emit(SessionEvent::SetupCommand { name: "context".into(), arg: String::new() }),
            ("usage", true) => cx.emit(SessionEvent::OpenView("usage")),
            ("usage", false) => self.notice("Usage: /usage"),
            ("login", true) => cx.emit(SessionEvent::Setup(setup::Start::Login)),
            ("dependencies", true) => cx.emit(SessionEvent::Setup(setup::Start::Dependencies)),
            ("login", false) if arg == "chatgpt" => cx.emit(SessionEvent::Setup(setup::Start::ChatGpt)),
            ("web", true) => cx.emit(SessionEvent::Setup(setup::Start::Web)),
            ("logout", true) => cx.emit(SessionEvent::Setup(setup::Start::Logout)),
            ("memory", true) => cx.emit(SessionEvent::Setup(setup::Start::Memory)),
            ("roles", true) => cx.emit(SessionEvent::Setup(setup::Start::Models)),
            ("model", true) => self.composer.update(cx, |c, cx| c.toggle_chip(Chip::Model, window, cx)),
            ("model", false) => self.choose_model(arg, window, cx),
            ("modelset", true) => cx.emit(SessionEvent::Setup(setup::Start::ModelSets)),
            ("theme", true) => cx.emit(SessionEvent::Setup(setup::Start::Theme)),
            ("mcp", false) if arg == "add" => cx.emit(SessionEvent::Setup(setup::Start::McpAdd)),
            ("mcp", false) if arg == "import" => cx.emit(SessionEvent::Setup(setup::Start::McpImport)),
            ("image" | "upload", _) => self.attach_command(arg, window, cx),
            ("open", true) => {
                let items = palette::recent_files(&self.agent.recent_files.iter().cloned().collect::<Vec<_>>());
                self.list(Kind::Open, items, "the agent has not touched or mentioned a file yet: /open <path>", cx);
            }
            ("open", false) => self.open_file(arg, window, cx),
            ("remote", _) => cx.emit(SessionEvent::Remote(arg.to_string())),
            ("move", true) => self.notice("Usage: /move NAME (use local for this computer)"),
            ("move", false) => cx.emit(SessionEvent::Move(arg.to_string())),
            ("schedule", _) => self.schedule_cmd(arg, window, cx),
            ("rename", true) => self.notice("Usage: /rename <name>"),
            ("rename", false) => {
                self.send(Command::Rename(arg.to_string()));
            }
            ("fork", _) => {
                self.send(Command::Fork);
            }
            ("handoff", _) => {
                if arg == "--local" {
                    self.send(Command::Handoff);
                } else {
                    self.error("Usage: /handoff --local");
                }
            }
            ("compact", _) => {
                if self.agent.running {
                    self.notice("Compaction queued for the next step");
                }
                self.send(Command::Compact((!arg.is_empty()).then(|| arg.to_string())));
            }
            ("resume", true) => self.load_resume(cx),
            ("plans", _) => {
                self.pick_deliver = false;
                self.command(Command::ListPlans);
            }
            ("deliver", true) => {
                if self.command(Command::ListPlans) {
                    self.pick_deliver = true;
                }
            }
            ("deliver", false) => {
                self.send(Command::Deliver(arg.to_string()));
            }
            ("rewind", _) => {
                self.command(Command::ListRewind);
            }
            ("retry", true) => {
                self.send(Command::Retry);
            }
            ("debug", false) if arg == "request" => {
                let report = self.agent.request.report(Instant::now());
                self.notice(&report);
            }
            ("debug", _) => self.notice("Usage: /debug request"),
            ("review", _) => {
                if self.send(Command::Review((!arg.is_empty()).then(|| arg.to_string()))) {
                    self.agent.running = true;
                }
            }
            ("archive", _) => match arg {
                "" => cx.emit(SessionEvent::Lifecycle(Intent::Archive)),
                "when-finished" => cx.emit(SessionEvent::Lifecycle(Intent::WhenFinished)),
                "cancel" => cx.emit(SessionEvent::Lifecycle(Intent::Cancel)),
                _ => self.error("Usage: /archive [when-finished|cancel]"),
            },
            ("unarchive", true) => cx.emit(SessionEvent::Lifecycle(Intent::Unarchive)),
            ("unarchive", false) => self.error("Usage: /unarchive"),
            ("cd", true) => {
                let dir = self.cwd().display().to_string();
                self.notice(&dir);
            }
            ("cd", false) => {
                let path = self
                    .agent
                    .home()
                    .and_then(|h| mu_common::paths::expand_tilde(arg, Path::new(h)))
                    .unwrap_or_else(|| self.cwd.join(arg));
                self.send(Command::SetCwd(path));
            }
            ("refresh", _) => {
                if !(arg.is_empty() || arg == "status") {
                    self.error("Usage: /refresh [status]");
                } else if self.send(Command::RefreshStatus) && self.agent.running {
                    self.notice("Status refresh queued until the current turn finishes");
                }
            }
            ("reload", true) => {
                cx.emit(SessionEvent::ReloadConfig);
                self.send(Command::ReloadConfig);
            }
            ("session", true) => self.show_session(),
            ("skills", true) => self.load_skills(cx),
            ("plugins", true) => self.load_plugins(cx),
            ("copy", true) => {
                let items = palette::copy(self.agent.replies(), &self.agent.bash_cmds);
                self.list(Kind::Copy, items, "nothing to copy yet", cx);
            }
            _ if palette::APP_COMMANDS.contains(&name) => {
                self.notice(&format!("/{name} does not take \"{arg}\" in the app"))
            }
            _ if mu_front::commands::find(name).is_some() => {
                self.notice(&format!("/{name} is not available in the desktop app"))
            }
            _ => self.expand_slash(name, arg, line, window, cx),
        }
    }

    /// A command that is not a built-in (a skill, a user command): the host expands it to the prompt it stands for,
    /// or to a mode.
    fn expand_slash(&mut self, name: &str, arg: &str, line: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(host) = self.host.clone() else { return self.notice("Not connected: the command cannot be expanded") };
        let (name, shown, args) =
            (name.to_string(), format!("/{}", line.trim().trim_start_matches('/')), json!((name, arg)));
        cx.spawn_in(window, async move |this, cx| {
            let reply = host.call(EXPAND, args).await;
            ux::gone::update_in(&this, cx, |this, window, cx| {
                match reply.and_then(|v| serde_json::from_value::<Expanded>(v).map_err(|e| e.to_string())) {
                    Ok(Expanded::Prompt(text)) => {
                        let input = UserInput { text, command: Some(shown), ..Default::default() };
                        if this.cold.is_some() {
                            this.send_to_read(input, window, cx);
                        } else if this.agent.running {
                            this.send(Command::Steer(input));
                        } else if this.send(Command::Prompt(input)) {
                            this.agent.running = true;
                        }
                    }
                    Ok(Expanded::Mode { name, prompt }) => {
                        if this.agent.running {
                            this.notice(mu_front::commands::BUSY);
                        } else {
                            this.send(Command::Mode { name, prompt });
                        }
                    }
                    Ok(Expanded::UnknownSkill) => {
                        this.error(&format!("Unknown skill {}", name.trim_start_matches("skill:")))
                    }
                    Ok(Expanded::UnknownCommand) => this.error(&format!("Unknown command /{name}")),
                    Err(e) => this.error(&e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The palette's slash command, run here as if typed. One that takes an argument is typed into the composer.
    pub fn send_slash(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if text.ends_with(' ') {
            self.composer.update(cx, |c, cx| c.set_text(text, window, cx));
        } else {
            self.slash(text, window, cx);
        }
    }

    /// `/session`: session path, title, `local://` directory and prompt-cache summary.
    fn show_session(&mut self) {
        let p = self.agent.status.session_path.as_deref().unwrap_or("No session yet");
        let t = self.agent.status.title.as_deref().unwrap_or("(untitled)");
        let mut out = format!("{p}\n{t}");
        if let Some(d) = &self.agent.status.local_dir {
            // gate: allow(banned-copy) /session reports the session's local:// directory URI
            out.push_str(&format!("\nlocal://  {d}"));
        }
        if let Some(c) = &self.agent.status.cache {
            out.push('\n');
            out.push_str(&mu_front::cache::cache_summary(c, mu_base::message::now_ms()));
        }
        self.notice(&out);
    }

    /// `/skills`: loaded skills from the host.
    fn load_skills(&mut self, cx: &mut Context<Self>) {
        let Some(host) = self.host.clone() else { return self.notice("Not connected: there is no list to show") };
        cx.spawn(async move |this, cx| {
            let reply = host.call(SKILLS, json!(())).await;
            ux::gone::update(&this, cx, |this, cx| {
                match reply.and_then(|v| serde_json::from_value::<Vec<SkillRow>>(v).map_err(|e| e.to_string())) {
                    Ok(rows) => {
                        let lines: Vec<String> = rows
                            .iter()
                            .map(|s| {
                                format!("{}{}: {}", s.name, if s.hidden { " (hidden)" } else { "" }, s.description)
                            })
                            .collect();
                        this.notice(&if lines.is_empty() { "No skills".into() } else { lines.join("\n") });
                    }
                    Err(e) => this.error(&e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `/plugins`: loaded plugins from the host.
    fn load_plugins(&mut self, cx: &mut Context<Self>) {
        let Some(host) = self.host.clone() else { return self.notice("Not connected: there is no list to show") };
        cx.spawn(async move |this, cx| {
            let reply = host.call(PLUGINS, json!(())).await;
            ux::gone::update(&this, cx, |this, cx| {
                match reply.and_then(|v| serde_json::from_value::<Vec<PluginRow>>(v).map_err(|e| e.to_string())) {
                    Ok(rows) => {
                        let lines: Vec<String> = rows
                            .into_iter()
                            .map(|r| {
                                let extra = if r.extra.is_empty() { r.extra } else { format!(" · {}", r.extra) };
                                format!(
                                    "{} · {} · {}{extra}",
                                    r.name,
                                    r.label,
                                    if r.running { "running" } else { "stopped" }
                                )
                            })
                            .collect();
                        this.notice(&if lines.is_empty() { "No plugins".into() } else { lines.join("\n") });
                    }
                    Err(e) => this.error(&e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// `/resume`: this directory's sessions, from the host.
    fn load_resume(&mut self, cx: &mut Context<Self>) {
        let Some(host) = self.host.clone() else { return self.notice("Not connected: there is no list to show") };
        cx.spawn(async move |this, cx| {
            let items = palette::load_sessions(&host).await;
            ux::gone::update(&this, cx, |this, cx| match items {
                Ok(items) => this.list(Kind::Resume, items, "no sessions to resume here", cx),
                Err(e) => this.error(&e),
            });
        })
        .detach();
    }

    /// A narrowed palette of `items`, or a notice when there is nothing to choose.
    fn list(&mut self, kind: Kind, items: Vec<Item>, empty: &str, cx: &mut Context<Self>) {
        if items.is_empty() {
            return self.notice(empty);
        }
        cx.emit(SessionEvent::Picker { kind, items });
    }

    /// A row the narrowed palette gave back, done as the TUI's list does it.
    pub fn pick(&mut self, kind: Kind, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        match kind {
            Kind::Resume => {
                self.command(Command::Resume(PathBuf::from(value)));
            }
            Kind::Rewind => {
                // gate: allow(destructive-without-confirmed) the user typed /rewind and picked the point from the list
                self.command(Command::Rewind(value.to_string()));
            }
            Kind::Plans => {
                self.command(Command::OpenPlan(value.to_string()));
            }
            Kind::Deliver => {
                self.command(Command::Deliver(value.to_string()));
            }
            Kind::Copy => {
                cx.write_to_clipboard(ClipboardItem::new_string(value.to_string()));
                self.notice("Copied");
            }
            Kind::Open => self.open_file(value, window, cx),
            Kind::Views | Kind::SwitchLayout | Kind::SaveLayout | Kind::Profile | Kind::WindowProfile => {}
        }
    }

    // ------------------------------------------------------------------ what the other views read

    /// Says `text` in the transcript, as a notice.
    pub fn say(&mut self, text: &str) {
        self.notice(text);
    }

    /// Sends `text` to the agent as the user's message: a prompt while it is idle, a follow-up while it runs. A
    /// session this window only watches (an older agent that serves one client), or that has no agent, refuses.
    pub fn send_prompt(&mut self, text: &str) -> Outcome {
        if self.agent.observing {
            return Err(Refusal::new("Restart the agent to send: this one only lets a single client send"));
        }
        let input = UserInput::from(text.to_string());
        let idle = !self.agent.running;
        self.try_send(if idle { Command::Prompt(input) } else { Command::FollowUp(input) })?;
        self.agent.running = true;
        Ok(())
    }

    /// Sends `c` to the agent. `false` when the session is not connected (the tile says so).
    pub fn command(&mut self, c: Command) -> bool {
        self.send(c)
    }

    pub fn agent(&self) -> &AgentView {
        &self.agent
    }

    pub fn host(&self) -> Option<HostProxy> {
        self.host.clone()
    }

    /// Names the machine the agent runs on, for a tile that attaches to one elsewhere: the header and the
    /// connection's lines say it.
    pub fn set_host_name(&mut self, name: String) {
        self.host_name = name;
    }

    /// Whether the tile's remote offers an update from here. A wire mismatch shown meanwhile offers it too.
    pub fn set_updatable(&mut self, updatable: bool, cx: &mut Context<Self>) {
        if self.updatable == updatable {
            return;
        }
        self.updatable = updatable;
        if let Some(ConnState::WireMismatch { mismatch, can_update, .. }) = &mut self.conn {
            *can_update = updatable && mismatch.agent_behind();
        }
        self.settle_dialogs();
        cx.notify();
    }

    /// Whether the tile's remote offers `new` so an exited or dead agent there can be restarted in place.
    pub fn set_restartable(&mut self, restartable: bool, cx: &mut Context<Self>) {
        if self.restartable == restartable {
            return;
        }
        self.restartable = restartable;
        let can = self.can_restart();
        match &mut self.conn {
            Some(ConnState::Exited { can_restart, .. }) | Some(ConnState::Reconnecting { can_restart, .. }) => {
                *can_restart = can;
            }
            _ => {}
        }
        self.settle_dialogs();
        cx.notify();
    }

    /// The session's PR for the session bar's badge (`None` hides it).
    pub fn set_pr(&mut self, pr: Option<crate::views::pr::PrMark>, cx: &mut Context<Self>) {
        self.composer.update(cx, |c, cx| c.set_pr(pr, cx));
    }

    /// Links the references in the replies against `scope` (the session's repository and directory), or stops
    /// (`None`).
    pub fn set_refs(&mut self, scope: Option<std::sync::Arc<dyn mu_front::github::RefSource>>, cx: &mut Context<Self>) {
        let weak = cx.weak_entity();
        self.transcript.refs = scope.map(|scope| {
            crate::views::markdown::Refs::with_prs(
                scope,
                Rc::new(move |target, _, cx| {
                    ux::gone::update(&weak, cx, |_, cx| cx.emit(SessionEvent::OpenPrRef(target)));
                }),
            )
        });
        self.rescoped(cx);
    }

    pub(crate) fn reference_actions(&self) -> Vec<palette::Item> {
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        if let Some(refs) = &self.transcript.refs {
            for info in self
                .agent
                .replies()
                .iter()
                .rev()
                .flat_map(|reply| refs.chips(&self.t, &mu_front::text::markdown::Markdown::new(reply.clone())))
            {
                if seen.insert(info.url.clone()) {
                    out.push(info);
                }
            }
        }
        for entry in self.agent.entries().iter().rev() {
            let text = match &entry.block {
                mu_front::block::Block::Notice { text, .. } | mu_front::block::Block::Error { text } => text.as_str(),
                _ => continue,
            };
            for url in crate::views::markdown::bare_urls(text) {
                if seen.insert(url.clone()) {
                    out.push(mu_front::github::RefInfo {
                        kind: mu_front::github::RefKind::Commit,
                        title: url.clone(),
                        url,
                    });
                }
            }
        }
        out.into_iter().enumerate().map(|(i, info)| palette::Item::Reference { number: i + 1, info }).collect()
    }

    /// The scope's repository or directory changed: every unit is built again, as a reference that was plain text
    /// may be a chip now.
    pub fn rescoped(&mut self, cx: &mut Context<Self>) {
        self.transcript.pending.borrow_mut().clear();
        self.transcript.refs_epoch += 1;
        cx.notify();
    }

    /// What the references resolved to has changed: the units that held one still waiting for an answer are built
    /// again, and no other.
    pub fn refs_changed(&mut self, cx: &mut Context<Self>) {
        let waiting: Vec<mu_front::block::BlockId> = self.transcript.pending.borrow().iter().copied().collect();
        if waiting.is_empty() {
            return;
        }
        self.sync_units();
        for id in waiting {
            if let Some(i) = transcript::unit_index(&self.unit_keys, id) {
                self.list.remeasure_items(i..i + 1);
            }
        }
        cx.notify();
    }

    pub fn host_name(&self) -> &str {
        &self.host_name
    }

    /// The machine this tile currently targets: a remote draft's chosen remote, else the session's host.
    pub fn effective_host_name(&self) -> &str {
        match self.draft.as_ref().map(|d| &d.host) {
            Some(DraftHost::Remote(name)) => name.as_str(),
            _ => &self.host_name,
        }
    }

    /// Replaces the host proxy for a draft (when switching between local and remote) and drops the old host's lists.
    pub fn set_host(&mut self, host: Option<HostProxy>, window: &mut Window, cx: &mut Context<Self>) {
        self.host = host;
        self.forget_lists(window, cx);
        cx.notify();
    }

    /// The profile the window this tile is in runs under.
    pub fn home(&self) -> &Home {
        &self.home
    }

    /// What a draft's header shows and its open pop-up offers.
    fn place(&self) -> Option<tile::Place> {
        use crate::views::composer::PickItem;
        let d = self.draft.as_ref()?;
        let home = mu_common::paths::home();
        let (home, host) = match &d.host {
            DraftHost::Local => (Some(home.as_path()), self.host_name.clone()),
            DraftHost::Remote(name) => (None, name.clone()),
        };
        let items = match d.open {
            Some(tile::Open::Host) => {
                let hosts = d.places.hosts();
                let add = hosts.len();
                let sel = d.sel.min(add);
                let mut rows: Vec<PickItem> = hosts
                    .into_iter()
                    .enumerate()
                    .map(|(i, h)| {
                        let label = match &h {
                            DraftHost::Local => self.host_name.clone(),
                            DraftHost::Remote(name) => name.clone(),
                        };
                        PickItem { label, on: h == d.host, selected: i == sel, separator: false }
                    })
                    .collect();
                rows.push(PickItem { label: "Add Remote…".into(), on: false, selected: sel == add, separator: true });
                rows
            }
            Some(tile::Open::Folder) => {
                let dirs = d.places.folders(&d.host, &d.dir);
                let names = crate::places::folder_names(&dirs, home);
                let sel = d.sel.min(dirs.len());
                let mut rows: Vec<PickItem> = dirs
                    .iter()
                    .zip(names)
                    .enumerate()
                    .map(|(i, (dir, name))| PickItem {
                        label: name,
                        on: *dir == d.dir,
                        selected: i == sel,
                        separator: false,
                    })
                    .collect();
                rows.push(PickItem {
                    label: "Other Folder…".into(),
                    on: false,
                    selected: sel == dirs.len(),
                    separator: true,
                });
                rows
            }
            None => Vec::new(),
        };
        let (dirs, dir_sel, dirs_loading, dirs_error) = d
            .dir_complete
            .as_ref()
            .map_or_else(|| (Vec::new(), None, false, None), |c| (c.dirs.clone(), c.sel, c.loading, c.error.clone()));
        Some(tile::Place {
            folder: crate::places::folder_name(&d.dir, home),
            host,
            open: d.open,
            items,
            typing: d.typing.clone(),
            dirs,
            dir_sel,
            dirs_loading,
            dirs_error,
        })
    }

    /// The labels of the open pop-up's rows, and the host and folder the draft will start with (the tests).
    #[cfg(test)]
    pub(crate) fn place_rows(&self) -> Vec<String> {
        self.place().map(|p| p.items.into_iter().map(|i| i.label).collect()).unwrap_or_default()
    }

    #[cfg(test)]
    pub(crate) fn draft_place(&self) -> Option<(DraftHost, PathBuf)> {
        self.draft.as_ref().map(|d| (d.host.clone(), d.dir.clone()))
    }

    #[cfg(test)]
    pub(crate) fn set_dir_candidates(&mut self, dirs: Vec<String>) {
        if let Some(d) = self.draft.as_mut() {
            d.dir_complete =
                Some(DirCompletion { tx: None, dirs, sel: None, loading: false, error: None, _task: None });
        }
    }

    #[cfg(test)]
    pub(crate) fn draft_typing(&self) -> Option<String> {
        self.draft.as_ref().and_then(|d| d.typing.clone())
    }

    /// Puts a draft on `host`, using its default folder unless `dir` is given (`/remote new`).
    pub fn set_draft_host(&mut self, host: DraftHost, dir: Option<PathBuf>, cx: &mut Context<Self>) {
        let Some(d) = &mut self.draft else { return };
        d.dir = dir.unwrap_or_else(|| d.places.dir_on(&host, &d.local_dir));
        if host == DraftHost::Local {
            d.local_dir = d.dir.clone();
        }
        d.host = host;
        cx.notify();
    }

    /// A draft's host and folder, as the pop-ups set them (the tests).
    #[cfg(test)]
    pub(crate) fn set_place(&mut self, host: DraftHost, dir: PathBuf) {
        if let Some(d) = &mut self.draft {
            if host == DraftHost::Local {
                d.local_dir = dir.clone();
            }
            (d.host, d.dir) = (host, dir);
        }
    }

    /// The draft shows its host and folder as a scene sets them: no keys, no poll.
    #[cfg(feature = "shots")]
    pub(crate) fn scene_place(
        &mut self,
        host: DraftHost,
        dir: PathBuf,
        places: Places,
        open: Option<tile::Open>,
        typing: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if let Some(d) = &mut self.draft {
            d.sel = match open {
                Some(tile::Open::Host) => places.hosts().iter().position(|h| *h == host).unwrap_or(0),
                Some(tile::Open::Folder) => places.folders(&host, &dir).iter().position(|p| *p == dir).unwrap_or(0),
                None => 0,
            };
            (d.host, d.dir, d.places, d.open, d.typing) = (host, dir, places, open, typing);
        }
        cx.notify();
    }

    /// A message typed and not yet sent, as a scene sets it.
    #[cfg(feature = "shots")]
    pub(crate) fn scene_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.composer.update(cx, |c, cx| c.set_text(text, window, cx));
    }

    /// The folder the tile works in: a draft's chosen one, else where its agent runs.
    pub fn cwd(&self) -> &std::path::Path {
        self.draft.as_ref().map_or(&self.cwd, |d| &d.dir)
    }

    fn toggle_thinking(&mut self) {
        let show = !self.agent.thinking_default();
        self.agent.set_thinking_default(show);
    }

    /// Scrolls to the end and follows it again (the "new output" pill). False when the view already follows the end.
    pub(crate) fn jump_to_end(&mut self) -> bool {
        if self.list.is_following_tail() && !self.transcript.new_output {
            return false;
        }
        self.list.set_follow_mode(FollowMode::Tail);
        if let Some(last) = self.unit_keys.len().checked_sub(1) {
            self.list.scroll_to_reveal_item(last);
        }
        self.transcript.new_output = false;
        true
    }

    fn toggle_expanded(&mut self) {
        let next = match self.transcript.depth {
            transcript::FoldDepth::Compact => transcript::FoldDepth::Outline,
            transcript::FoldDepth::Outline => transcript::FoldDepth::Expanded,
            transcript::FoldDepth::Expanded => transcript::FoldDepth::Compact,
        };
        self.transcript.depth = next;
        let f = Fold::from(next == transcript::FoldDepth::Expanded);
        self.agent.set_default_fold(f);
        self.transcript.folds.clear();
        self.transcript.job_folds.clear();
    }

    // ------------------------------------------------------------------ what was submitted

    fn on_composer(&mut self, ev: &ComposerEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            ComposerEvent::Submitted(route) => self.submit(route.clone(), window, cx),
            // Esc scrolled up from the end goes back to it; at the end it stops the turn.
            ComposerEvent::Abort => self.abort(window, cx),
            ComposerEvent::Stop => self.abort_turn(window, cx),
            ComposerEvent::CycleThinking => self.cycle_thinking(window, cx),
            ComposerEvent::PopQueue => {
                self.send(Command::PopQueue);
            }
            ComposerEvent::Key(action) => self.composer_key(action, window, cx),
            ComposerEvent::Error(e) => self.error(e),
            ComposerEvent::Preview(n) => self.preview_attachment(*n, cx),
            ComposerEvent::Chose(chip, value) => self.chose(*chip, value, window, cx),
            ComposerEvent::SetModelExcluded { id, excluded } => {
                self.set_model_excluded(id.clone(), *excluded, window, cx)
            }
            // Nothing on screen changes until the reply, so there is nothing to settle.
            ComposerEvent::CommandsWanted => return self.want_commands(window, cx),
            ComposerEvent::ChipWanted(chip) => self.chip_wanted(*chip, window, cx),
            ComposerEvent::ChipOpened(chip) => self.chip_opened(*chip, window, cx),
            ComposerEvent::PrBadge => cx.emit(SessionEvent::TogglePr),
            ComposerEvent::FocusConnection { backwards } => {
                if let Some(Dock::Connection(_, focus)) = &mut self.dialogs.shown {
                    self.editing_reconnect = false;
                    *focus = if *backwards { Default::default() } else { ux::buttons::ButtonFocus::at(0) };
                }
            }
        }
        self.settle(window, cx);
    }

    /// Cycles thinking level: on a draft tile updates draft settings directly; on a live agent sends CycleThinking.
    pub(super) fn cycle_thinking(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.draft.is_some() {
            let list = self.composer.read(cx).choices.thinking_offered().to_vec();
            if list.is_empty() {
                return self.cycle_once_listed(window, cx);
            }
            let cur = self.agent.status.thinking.as_str();
            let pos = list.iter().position(|t| t == cur).map_or(0, |i| (i + 1) % list.len());
            let next = list[pos].clone();
            self.chose(Chip::Thinking, &next, window, cx);
        } else {
            self.send(Command::CycleThinking);
        }
    }

    /// A value picked from a chip: a draft's settings change (they are what its agent starts with), and a running
    /// agent is told to switch.
    fn chose(&mut self, chip: Chip, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(draft) = self.draft.as_mut() {
            let resolved =
                (chip == Chip::Model).then(|| self.composer.read(cx).role_value(value).map(str::to_string)).flatten();
            draft.mode_chosen |= chip == Chip::Mode && PermissionMode::parse(value).is_some();
            let (start, status) = (&mut draft.settings.start, &mut self.agent.status);
            match chip {
                Chip::Model => {
                    self.lists.role = None;
                    start.model = Some(value.to_string());
                    let spec = resolved.as_deref().unwrap_or(value);
                    let (id, level) = mu_base::models::split_level(spec);
                    status.persistent = self.composer.read(cx).model_takes_persistent(&id);
                    status.model_id = id.clone();
                    status.model_name = id.trim_start_matches('@').to_string();
                    if let Some(level) = level {
                        start.thinking = None;
                        status.thinking = level.as_str().to_string();
                    }
                    if status.thinking == "persistent" && !status.persistent {
                        status.thinking = "max".into();
                    }
                }
                Chip::Thinking => {
                    start.thinking = Some(value.to_string());
                    status.thinking = value.to_string();
                }
                Chip::Mode => {
                    start.permissions = Some(value.to_string());
                    if let Some(mode) = PermissionMode::parse(value) {
                        status.permissions = mode;
                    }
                }
            }
            return self.composer.update(cx, |c, cx| c.sync(&self.agent, false, None, None, window, cx));
        }
        // A chip is the command it stands for (`/model`, `/thinking`, `/permissions`) and is refused when that
        // command is, as the terminal does: the agent would otherwise queue the switch behind the turn unseen.
        let name = match chip {
            Chip::Model => "model",
            Chip::Thinking => "thinking",
            Chip::Mode => "permissions",
        };
        if let Some(why) = mu_front::commands::busy_refusal(name, "", self.agent.running) {
            return self.notice(why);
        }
        let command = match chip {
            Chip::Model => Some(Command::SetModel(value.to_string())),
            Chip::Thinking => Thinking::parse(value).map(Command::SetThinking),
            Chip::Mode => PermissionMode::parse(value).map(Command::SetPermissionMode),
        };
        match command {
            Some(c) => {
                self.mode_picked |= chip == Chip::Mode;
                if matches!(chip, Chip::Model) && self.agent.running {
                    self.notice(&format!("Switching to {value} at the next step"));
                }
                self.send(c);
            }
            None => self.error(&format!("\"{value}\" is not a value this setting takes")),
        }
    }

    fn submit(&mut self, route: Route, window: &mut Window, cx: &mut Context<Self>) {
        match route {
            Route::Nothing if self.setup_card.is_some() => cx.emit(SessionEvent::FocusSetup),
            Route::Wizard(_) | Route::Nothing => {}
            Route::Send { input, .. } if self.lists.role.is_some() => {
                self.notice("Waiting for the host to resolve the model role. Send again once it is selected.");
                self.restore(vec![input], window, cx);
            }
            Route::Send { input, .. } if self.draft.is_some() => self.start_from_draft(input, cx),
            Route::Bash { .. } if self.draft.is_some() => {
                self.notice("This tile has no agent yet: send a message to start one");
            }
            Route::NoModel(input) => {
                self.notice("No model is chosen for this session");
                self.restore(vec![input], window, cx);
            }
            Route::Bash { cmd, include } => {
                if self.agent.running {
                    self.notice(mu_front::commands::BUSY);
                } else if !cmd.is_empty() && self.send(Command::Bash { cmd, include }) {
                    self.agent.running = true;
                }
            }
            Route::Slash(cmd) => self.slash(&cmd, window, cx),
            Route::Send { input, delivery, .. } => self.deliver(input, delivery, window, cx),
        }
    }

    /// A message that was not sent goes back to the composer, with the notice `send` posted.
    fn deliver(&mut self, input: UserInput, how: Delivery, window: &mut Window, cx: &mut Context<Self>) {
        if self.cold.is_some() {
            return self.send_to_read(input, window, cx);
        }
        let prompt = matches!(how, Delivery::Prompt);
        if prompt && self.gate_first && !self.ended && self.session.is_some() && !self.agent.observing {
            if self.first.as_ref().is_some_and(|f| !f.sent) {
                self.notice("Checking that the first message can go. Send again after it.");
                return self.restore(vec![input], window, cx);
            }
            if !self.has_prompt() {
                self.first = Some(First { input, shown: None, sent: false, before: Vec::new() });
                (self.unchecked, self.checking) = (Some(false), false);
                // Until the history is read, the end of the replay sends it.
                if !self.agent.catching_up && !matches!(self.conn, Some(ConnState::Attaching { .. })) {
                    self.send_first(window, cx);
                }
                return;
            }
        }
        let cmd = match how {
            Delivery::Prompt => Command::Prompt(input.clone()),
            Delivery::Steer => Command::Steer(input.clone()),
            Delivery::FollowUp => Command::FollowUp(input.clone()),
        };
        if !self.send(cmd) {
            self.restore(vec![input], window, cx);
        } else if prompt {
            self.agent.running = true;
        }
    }

    fn composer_key(&mut self, action: &Action, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            Action::Reply => self.open_reply(None, window, cx),
            Action::RestartRequest => self.restart_request(),
            Action::ToggleThinking => self.toggle_thinking(),
            Action::ToggleExpanded => self.toggle_expanded(),
            Action::EditExternal => self.edit_composer(window, cx),
            Action::PasteImage => {
                self.paste_image(window, cx);
            }
            Action::ModelPicker => self.composer.update(cx, |c, cx| c.toggle_chip(Chip::Model, window, cx)),
            Action::Jobs => cx.emit(SessionEvent::OpenView("jobs")),
            // The composer's own sends (`Send`), and the job marks, which only a jobs panel sets.
            Action::None
            | Action::Redraw
            | Action::Submit(_)
            | Action::QueueFollowUp(_)
            | Action::Abort
            | Action::CycleThinking
            | Action::PopQueue
            | Action::JobFocus(_)
            | Action::JobCancel => {}
        }
    }

    /// Sends a command to the agent, or says why it cannot: no agent yet, or the bridge has ended.
    fn try_send(&mut self, c: Command) -> Outcome {
        if self.draft.is_some() {
            return Err(Refusal::new("This tile has no agent yet: send a message to start one"));
        }
        if self.cold.is_some() {
            return Err(Refusal::new("This session is only being read: send a message to continue it first"));
        }
        let message = matches!(c, Command::Prompt(_) | Command::Steer(_) | Command::FollowUp(_));
        if !self.ended && self.session.as_ref().is_some_and(|s| s.send(c)) {
            if message {
                self.jump_to_end();
            }
            Ok(())
        } else {
            Err(Refusal::failed("Not connected: the message was not sent"))
        }
    }

    fn can_restart_request(&self) -> bool {
        !self.ended
            && self.cold.is_none()
            && self.phase() == Phase::Live
            && !self.agent.catching_up
            && !self.request_docked()
            && self.agent.request.trace.as_ref().is_some_and(|trace| trace.live())
    }

    fn restart_request(&mut self) {
        if self.can_restart_request() {
            self.send(Command::RestartRequest);
        }
    }

    /// Esc: from a scrolled-up view back to the end; at the end it stops the turn, and a running bash command only
    /// once a native alert says so.
    pub(super) fn abort(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_place(window, cx).is_some() || self.jump_to_end() {
            return;
        }
        self.abort_turn(window, cx);
    }

    /// Stops the running turn directly (Stop button, or Esc at the end of the transcript). A running bash command
    /// stops only once a native alert says so.
    pub(super) fn abort_turn(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.agent.running {
            return;
        }
        let command = self
            .agent
            .open_calls()
            .into_iter()
            .find(|(_, c)| c.name == "bash" && c.state == CallState::Running)
            .map(|(_, c)| c.args["command"].as_str().unwrap_or("").to_string());
        match command {
            None => {
                // gate: allow(destructive-without-confirmed) the user's own stop with no command running; an unanswered prompt returns to the composer
                self.send(Command::Withdraw);
            }
            Some(command) => {
                let first = command.lines().next().unwrap_or("");
                let detail = format!("`{first}` stops where it is. Its output so far stays in the card.");
                let alert = Alert::new("Stop the running command?", detail, "Stop Command").cancel("Keep Running");
                crate::ux::confirm(window, cx, alert, |this, yes, _, _| this.stop_turn(yes));
            }
        }
    }

    /// Cancels the turn, which kills the command it runs.
    fn stop_turn(&mut self, _: Confirmed) {
        self.send(Command::Cancel);
    }

    /// `try_send`, with the refusal shown in the transcript. `false` when nothing was sent.
    fn send(&mut self, c: Command) -> bool {
        match self.try_send(c) {
            Ok(()) => true,
            Err(refusal) => {
                let note = refusal.note();
                if note.is_error() {
                    self.error(&note.text)
                } else {
                    self.notice(&note.text)
                }
                false
            }
        }
    }

    // ------------------------------------------------------------------ the notices and the state the tile shows

    fn notice(&mut self, text: &str) {
        self.agent.local(Block::Notice { text: text.to_string(), tone: NoticeTone::Info });
        self.sync_units();
    }

    pub fn error(&mut self, text: &str) {
        self.agent.local(Block::Error { text: text.to_string() });
        self.sync_units();
    }

    /// The composer shows bullets while a setup flow takes a secret, and what it holds again after.
    pub fn set_masked(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.composer.update(cx, |c, cx| c.set_masked(on, window, cx));
    }

    /// The composer has the keys.
    #[cfg(test)]
    pub(crate) fn composer_focused(&self, window: &Window, cx: &App) -> bool {
        self.composer.read(cx).has_focus(window, cx)
    }

    /// The line the dock shows in place of a request: the connection's state.
    #[cfg(test)]
    pub(crate) fn dock_line(&self) -> String {
        match &self.dialogs.shown {
            Some(Dock::Connection(c, _)) => c.line().to_string(),
            _ => String::new(),
        }
    }

    /// The tile is attached to its agent and has read its history: it takes a message.
    #[cfg(test)]
    pub(crate) fn ready(&self) -> bool {
        self.session.is_some() && !self.ended && self.attaching_host().is_none() && !self.agent.catching_up
    }

    /// The plan the agent asked to review, if one is docked: its title and its text. The plan view shows it as the
    /// current plan document.
    pub fn plan_under_review(&self) -> Option<(String, String)> {
        match &self.dialogs.shown {
            Some(Dock::Review(r)) => Some((r.review.title.clone(), r.review.content.clone())),
            _ => None,
        }
    }

    /// Which request is docked: `ask`, `approve`, `review`, `secret`, `connection`, or none.
    #[cfg(test)]
    pub(crate) fn dock_name(&self) -> &'static str {
        match &self.dialogs.shown {
            None => "none",
            Some(Dock::Ask(_)) => "ask",
            Some(Dock::Approve(_)) => "approve",
            Some(Dock::Review(_)) => "review",
            Some(Dock::Secret(_)) => "secret",
            Some(Dock::CommandSecret(_)) => "command_secret",
            Some(Dock::Connection(..)) => "connection",
        }
    }

    /// A window of `cap` bytes instead of `WINDOW_CAP_BYTES`, for a journey that fills it with little text.
    #[cfg(test)]
    pub(crate) fn set_window_cap(&mut self, cap: usize) {
        self.agent.set_retention(mu_front::agent_view::Retention::Window { cap });
    }

    /// Everything the transcript says, one block per line.
    #[cfg(test)]
    pub(crate) fn transcript_text(&self) -> String {
        let blocks: Vec<String> =
            self.agent.entries().iter().filter_map(|e| crate::cursor::text_of(&e.block)).collect();
        blocks.join("\n")
    }

    /// Visible draft text, with paste markers left unexpanded.
    pub(crate) fn composer_text(&self, cx: &App) -> String {
        self.composer.read(cx).display_text(cx)
    }

    pub(super) fn composer_draft(&self, cx: &App) -> UserInput {
        self.composer.read(cx).draft_snapshot(cx)
    }

    /// How many pictures the composer has attached.
    #[cfg(test)]
    pub(crate) fn composer_images(&self, cx: &App) -> usize {
        self.composer.read(cx).images().len()
    }

    /// The model choices currently loaded into the composer's model picker.
    #[cfg(test)]
    pub(crate) fn model_choices(&self, cx: &App) -> Vec<String> {
        self.composer.read(cx).choices.models.clone()
    }

    /// The rows of the open chip picker.
    #[cfg(test)]
    pub(crate) fn picker_labels(&self, cx: &App) -> Vec<String> {
        self.composer.read(cx).picker_labels()
    }

    /// The docked question's note or free-text row takes the keystrokes.
    #[cfg(test)]
    pub(crate) fn dock_is_typing(&self) -> bool {
        matches!(&self.dialogs.shown, Some(Dock::Ask(a)) if a.select().is_typing())
    }

    /// The host the session is attaching to, until its history is read. The tile shows no dock for it: the
    /// composer says so in its placeholder, and the transcript appears once it is read.
    fn attaching_host(&self) -> Option<String> {
        match &self.conn {
            Some(ConnState::Attaching { host, .. }) => Some(host.clone()),
            _ => None,
        }
    }

    /// A request is docked above the composer (not a connection's state).
    fn request_docked(&self) -> bool {
        matches!(&self.dialogs.shown, Some(d) if !matches!(d, Dock::Connection(..)))
    }

    pub fn wants_composer(&self) -> bool {
        let dock_allows_typing = match &self.dialogs.shown {
            None | Some(Dock::Connection(ConnState::Attaching { .. }, _)) => true,
            Some(Dock::Connection(ConnState::Reconnecting { .. } | ConnState::Exited { .. }, _)) => {
                self.editing_reconnect
            }
            _ => false,
        };
        dock_allows_typing
            && self.cursor.is_none()
            && self.reply.is_none()
            && self.agent.pty.is_none()
            && self.child.is_none()
            && !self.pointer.takes_keys()
            && !self.menu.open
            && !self.draft.as_ref().is_some_and(|d| d.open.is_some())
    }

    /// The dialogs after anything changed: stale ones close, the next queued one opens, and the connection's state
    /// shows when no request does (it never holds a request back).
    fn settle_dialogs(&mut self) {
        self.dialogs.close_stale();
        let prev_conn = match self.dialogs.shown.take() {
            Some(Dock::Connection(c, focus)) => Some((std::mem::discriminant(&c), focus)),
            other => {
                self.dialogs.shown = other;
                None
            }
        };
        self.dialogs.open_next();
        if self.dialogs.shown.is_none() {
            // Attaching to this machine takes no time worth a box; to another one it may, and the box says what is
            // happening and can give up.
            let here = mu_common::host::name();
            self.dialogs.shown =
                self.conn.clone().filter(|c| !matches!(c, ConnState::Attaching { host, .. } if *host == here)).map(
                    |c| {
                        let focus = match prev_conn {
                            Some((d, f)) if d == std::mem::discriminant(&c) => f,
                            _ => crate::ux::buttons::ButtonFocus::default(),
                        };
                        Dock::Connection(c, focus)
                    },
                );
        }
    }

    /// Gives the composer the keys when this tile is the focused one and nothing else in it has them.
    pub fn ensure_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_focus(window, cx);
    }

    fn sync_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Only the focused tile takes the keys: the others never pull the focus to themselves.
        if !self.tile_focus {
            return;
        }
        let composer = self.composer.read(cx);
        let composer_focused = composer.has_focus(window, cx) || composer.picker_has_focus(window);
        if self.wants_composer() {
            if !composer_focused {
                self.composer.update(cx, |c, cx| c.focus(window, cx));
            }
        } else if composer_focused || !self.focus.contains_focused(window, cx) {
            window.focus(&self.focus, cx);
        }
    }

    fn sync_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receded = self.request_docked();
        let agent = &self.agent;
        let attaching = self.attaching_host();
        self.composer.update(cx, |c, cx| {
            c.tab_to_connection = self.editing_reconnect;
            c.sync(agent, receded, None, attaching.as_deref(), window, cx);
        });
        if !self.held_back.is_empty() && !self.composer.read(cx).has_focus(window, cx) {
            let items = std::mem::take(&mut self.held_back);
            self.restore(items, window, cx);
        }
    }

    /// After anything changed: the dialogs, the composer and the focus follow it, and the frames run while needed.
    fn settle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.deliver_scheduled();
        // A confirmed exit must not take the keys from a draft or undo a deliberate Tab to the buttons.
        if !matches!(self.conn, Some(ConnState::Reconnecting { .. } | ConnState::Exited { .. })) {
            self.editing_reconnect = false;
        } else if !matches!(
            self.dialogs.shown,
            Some(Dock::Connection(ConnState::Reconnecting { .. } | ConnState::Exited { .. }, _))
        ) {
            let composer = self.composer.read(cx);
            self.editing_reconnect = !composer.text(cx).is_empty() || !composer.images().is_empty();
        }
        self.settle_dialogs();
        self.sync_artifacts(cx);
        self.sync_history();
        self.sync_units();
        self.sync_bodies(window, cx);
        self.page_if_needed(window, cx);
        self.sync_composer(window, cx);
        self.sync_focus(window, cx);
        self.animate(window, cx);
        cx.notify();
    }

    /// Redraws on a timer only while something on screen moves: text being revealed at the frame rate, a clock
    /// (elapsed seconds, a retry's countdown) once a second, and nothing when the tile is not on screen.
    fn animate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.still || self.animating || self.pace() == Pace::Still {
            return;
        }
        self.animating = true;
        let task = cx.spawn_in(window, async move |this, cx| {
            loop {
                let Ok(Some(every)) = this.read_with(cx, |this, _| this.pace().every()) else {
                    ux::gone::update(&this, cx, |this, _| this.animating = false);
                    break;
                };
                cx.background_executor().timer(every).await;
                let more = this.update_in(cx, |this, _, cx| {
                    let now = Instant::now();
                    this.agent.tick(now);
                    this.tick_reconnect(now);
                    this.sync_units();
                    let more = this.pace() != Pace::Still;
                    this.animating = more;
                    cx.notify();
                    more
                });
                if !matches!(more, Ok(true)) {
                    break;
                }
            }
        });
        self.timer = Some(task);
    }

    fn tick_reconnect(&mut self, now: Instant) {
        let (Some(until), Some(ConnState::Reconnecting { secs, .. })) = (self.reconnect_at, &mut self.conn) else {
            return;
        };
        let left = until.saturating_duration_since(now).as_secs_f64().ceil() as u64;
        if *secs != left {
            *secs = left;
            self.settle_dialogs();
        }
    }

    /// How fast the frame loop must run now.
    pub(crate) fn pace(&self) -> Pace {
        if !self.visible || !self.window_active {
            Pace::Still
        } else if self.agent.revealing() {
            Pace::Reveal
        } else if self.agent.busy()
            || self.agent.retry_wait.is_some()
            || matches!(self.conn, Some(ConnState::Reconnecting { secs: 1.., .. }))
        {
            Pace::Clock
        } else {
            Pace::Still
        }
    }

    /// The tile is on screen, or no longer is: a hidden tile ticks nothing, and ticks again when it is shown.
    pub fn set_visible(&mut self, visible: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.visible != visible {
            self.visible = visible;
            self.sync_presence();
            if visible {
                self.tick_reconnect(Instant::now());
            }
            self.follow_spend(window, cx);
            self.animate(window, cx);
        }
    }

    /// The window became active or inactive: an inactive window pauses timers and redraws cached panes at rest so
    /// compositor spinners stop submitting GPU frames.
    pub fn set_window_active(&mut self, active: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.window_active == active {
            return;
        }
        self.window_active = active;
        self.sync_presence();
        if active && self.visible {
            let now = Instant::now();
            self.agent.tick(now);
            self.tick_reconnect(now);
            self.sync_units();
            self.animate(window, cx);
        }
        self.follow_spend(window, cx);
        if self.visible {
            cx.notify();
        }
    }

    // ------------------------------------------------------------------ the frame

    pub fn title(&self) -> String {
        self.named_title().unwrap_or_else(|| crate::watch::NEW_SESSION.into())
    }

    /// The session's title: the agent's, else its first prompt as a line; `None` while it has neither.
    pub fn named_title(&self) -> Option<String> {
        if self.draft.is_some() {
            return None;
        }
        let prompt = self.agent.entries().iter().find_map(|e| match &e.block {
            Block::UserPrompt { text, .. } => Some(text.as_str()),
            _ => None,
        });
        // gate: allow(swallowed-error) no prompt yet: the title falls back to the status title or the placeholder
        crate::watch::session_title(self.agent.status.title.as_deref(), prompt.unwrap_or_default())
    }

    /// The tile is attached, has read what its agent had, and found no message in it: the agent waits for its first.
    pub fn awaiting_first_message(&self) -> bool {
        self.draft.is_none()
            && self.session.is_some()
            && !self.ended
            && self.attaching_host().is_none()
            && !self.agent.catching_up
            && self.named_title().is_none()
    }

    fn key_mode(&self) -> &'static str {
        if self.request_docked() {
            "dock"
        } else if self.reply.is_some() || self.cursor.is_some() {
            "reply"
        } else if self.agent.pty.is_some() {
            "pty"
        } else {
            "chat"
        }
    }
}

/// What a reconnect notice from `mu_front::attach::drive` reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ReconnectInfo {
    pub secs: u64,
    pub attempts: u32,
    pub gone: bool,
}

fn parse_u64(s: &str) -> Option<u64> {
    // gate: allow(swallowed-error) text that is no countdown is None: it is not a reconnect notice
    s.parse().ok()
}

/// Parses a reconnect notice: either the initial `attach::RECONNECT_NOTICE` (`connection lost; reconnecting in Ns`)
/// or a failed retry (`reconnecting failed (attempt K): <why>; trying again in Ns`).
pub(super) fn reconnect_info(text: &str) -> Option<ReconnectInfo> {
    if matches!(text, "dropping the connection; reconnecting now…" | "reconnecting now…") {
        return Some(ReconnectInfo { secs: 0, attempts: 0, gone: false });
    }
    if let Some(rest) = text.strip_prefix(mu_front::attach::RECONNECT_NOTICE) {
        let secs = if rest == "…" { 0 } else { parse_u64(rest.strip_prefix(" in ")?.split('s').next()?)? };
        return Some(ReconnectInfo { secs, attempts: 0, gone: false });
    }
    let rest = text.strip_prefix("reconnecting failed (attempt ")?;
    let (num, after) = rest.split_once("): ")?;
    let attempts = u32::try_from(parse_u64(num)?).unwrap_or(u32::MAX);
    let (why, tail) = after.rsplit_once("; trying again in ")?;
    let secs = parse_u64(tail.split('s').next()?)?;
    Some(ReconnectInfo { secs, attempts, gone: agent_is_gone(why) })
}

/// Whether a reconnect failure means the host answered that the agent does not exist (not a network blip).
fn agent_is_gone(why: &str) -> bool {
    let lower = why.to_ascii_lowercase();
    why.contains("no agent with a session starting ")
        || (lower.contains("cannot connect to ") && lower.contains("connection refused"))
}

/// The seconds of a reconnect notice (`attach::RECONNECT_NOTICE` or a failed retry).
#[cfg(test)]
fn retry_secs(text: &str) -> Option<u64> {
    reconnect_info(text).map(|r| r.secs)
}

/// What a request effect asks, as the notification says it: the question, the approval's `<tool>: <summary>`.
fn request_text(f: &Effect) -> Option<String> {
    match f {
        Effect::Ask { questions, .. } => questions.first().map(|q| format!("Question: {}", q.question)),
        Effect::Approve { request, .. } => Some(format!("Approve {}", request.title)),
        Effect::Review { .. } => Some("Plan ready for review".into()),
        Effect::WebSetup { .. } => Some("Web search setup needs you".into()),
        _ => None,
    }
}

mod artifacts;
mod commands;
mod events;
mod history;
mod images;
mod lifecycle;
pub(crate) use images::is_picture;
mod input;
pub(crate) mod open;
mod pointer;
mod presence;
mod presentations;
mod render;
mod reply;
mod schedule;

#[cfg(test)]
mod tests;
