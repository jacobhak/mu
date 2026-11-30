//! One session in a tile: the agent's events applied to an `AgentView`, the requests they open (docked above the
//! composer), the composer, and the keys. Its end of the bridge (`bridge.rs`) is a task on the I/O thread; this is the
//! window's end, on GPUI's thread. Every change goes through `on_out` (what the agent or the bridge sends), `on_run`
//! and `on_key` (the keyboard), or `on_composer` (what was submitted).
//!
//! `let _ = this.update(..)` in a task, here and in the other files of the app: the error is the entity or its window
//! having closed while the task waited, and then there is nothing left to update.

use crate::bridge::{Ended, HostProxy, Session, SessionOut};
use crate::child::{self, ChildEvent, Editors, Running, Started};
use crate::cursor::{Cursor, Out as CursorOut};
use crate::guard;
use crate::keys::{self, Run};
use crate::launch::AgentStart;
use crate::notify;
use crate::palette::{self, Item, Kind};
use crate::setup;
use crate::theme::{Theme, metrics, ty};
use crate::views::composer::{Chip, Choices, ComposerEvent, ComposerView, render_composer};
use crate::views::context;
use crate::views::dock::{ConnState, Dock, ReviewDock, SecretState, SecretStatus};
use crate::views::floating;
use crate::views::quicklook;
use crate::views::request::{self, Click, Press};
use crate::views::session as tile;
use crate::views::transcript::{self, Toggle, TranscriptState, UnitKey};
use crate::views::{ViewCtx, dim, mono, separator};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable, FollowMode, KeyDownEvent,
    ListAlignment, ListState, MouseButton, MouseDownEvent, Render, Subscription, Task, WeakEntity, Window, div, list,
    px,
};
use mu_base::config::NotifyKind;
use mu_base::events::{AgentEvent, Command};
use mu_base::message::{Image, UserInput};
use mu_base::models::Thinking;
use mu_base::permissions::PermissionMode;
use mu_front::agent_view::{AgentView, Effect};
use mu_front::ask::AskState;
use mu_front::block::{Block, BlockId, Fold, NoticeTone};
use mu_front::child::{ChildThen, Effect as ChildEffect, HostEdit, RunChild, child_done, reply as child_reply};
use mu_front::composer::Action;
use mu_front::composer::route::{Delivery, Route};
use mu_front::dialogs::Dialogs;
use mu_front::host::completion::{COMPLETIONS, Completions, EXPAND, Expanded};
use mu_front::host::images::{IMAGE_BYTES, ImageBytes, ImageReply};
use mu_front::host::plans::{READ_FILE, ReadFile};
use mu_front::host::sessions::SESSION_COST;
use mu_front::host::{HostInfo, Pushed};
use mu_front::keymap::{self, Keymap};
use mu_front::keys::{Key, KeyCode, Mods};
use mu_front::review::{Review, ReviewResult};
use serde_json::json;
use std::cell::RefCell;
use std::path::PathBuf;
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
}

/// The first message of a draft, from the send until the agent echoes it.
struct First {
    input: UserInput,
    /// The block that shows it meanwhile.
    shown: Option<BlockId>,
    sent: bool,
}

/// What a session asks of the window: a list for the palette, or a native attach.
pub enum SessionEvent {
    /// A draft's first message: the window starts an agent with `start` in `cwd` and attaches the tile to it.
    StartAgent {
        start: AgentStart,
        cwd: PathBuf,
    },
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
    /// The agent's web search call needs a backend: the web setup flow opens, and the call is answered when it ends.
    WebSetup(Rc<RefCell<Option<tokio::sync::oneshot::Sender<bool>>>>),
    /// A value the host pushed (a sign-in's link or end): the setup flow it belongs to takes it.
    Pushed(Pushed),
    /// The agent's host answered the first connection: its startup offers may be asked for.
    Connected,
    /// The connection's button: close this tile, or attach to the agent again (as its controller).
    CloseTile,
    Reattach,
    /// A view of this session in the focused tile (`Open in Tile`).
    OpenView(&'static str),
    /// The tile menu's `Stop Agent…`: the shell asks, and stops the agent.
    StopAgent,
    /// A block of this session in a tile of its own (the context menu's `Open Block in Tile`, the cursor's `o`).
    OpenBlock(BlockId),
    /// A file of the agent's host was written back after an external edit: views of it read it again.
    HostFileWritten(PathBuf),
}

impl EventEmitter<SessionEvent> for SessionView {}

pub struct SessionView {
    t: Theme,
    km: Rc<Keymap>,
    focus: FocusHandle,
    composer: Entity<ComposerView>,
    /// The bridge's end; `None` until the agent is started.
    session: Option<Session>,
    host: Option<HostProxy>,
    host_name: String,
    /// The id of the agent this tile attached to, when the app started it (`Started`).
    agent_id: Option<String>,
    /// The tile has no agent yet (a new tab or split), until its first message starts one.
    draft: Option<Draft>,
    first: Option<First>,
    /// The message of the last start that failed, for `Try Again`.
    failed_first: Option<UserInput>,
    /// The `⋯` menu of the tile's header.
    menu: tile::Menu,
    /// When the menu last closed on a click outside it: the click on the `⋯` that closed it is not a reopening.
    menu_closed: Option<Instant>,
    cwd: PathBuf,
    agent: AgentView,
    dialogs: Dialogs<Dock>,
    /// The connection's state while it is not live; `None` when it is.
    conn: Option<ConnState>,
    /// The bridge has ended: nothing more is sent.
    ended: bool,
    /// Queued messages the composer could not take back yet (it was in use).
    held_back: Vec<UserInput>,
    cursor: Option<Cursor>,
    /// The pointer's selection in the transcript, and its context menu.
    pointer: pointer::Pointer,
    /// The private directories holding the copies `/open` made for the system's app; they go with the tile.
    opened: Vec<PathBuf>,
    transcript: TranscriptState,
    /// The transcript's units, drawn by a virtual list: only those in view are built.
    list: ListState,
    /// What the list holds, by key: a change in them is told to the list (`sync_units`).
    unit_keys: Vec<UnitKey>,
    /// A page of earlier history is being read (`history.rs`).
    paging: bool,
    /// The tile has the focus, as the last frame saw it.
    focused: bool,
    animating: bool,
    /// The tile is on screen (a tile of another tab ticks nothing).
    visible: bool,
    /// No timers: a scene draws the state as it is.
    pub(crate) still: bool,
    timer: Option<Task<()>>,
    /// The shell's tile has the focus: this session takes the keys. Set by `set_tile`.
    tile_focus: bool,
    /// The shell's tile is unfocused: the tile's content fades (`views::dim`), but not a waiting request.
    dimmed: bool,
    /// `$VISUAL` and `$EDITOR` as the window reads them (`child::run`).
    editors: Editors,
    /// The program the window runs for the agent, if any (`RunChild`); its exit comes back through `child_event`.
    child: Option<Running>,
    _subs: Vec<Subscription>,
}

impl Focusable for SessionView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SessionView {
    /// A tile with no agent yet: `attach` gives it one. `agent` is the view the agent's events go to.
    pub fn new(agent: AgentView, km: Rc<Keymap>, t: Theme, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let host_name = mu_common::host::name();
        let composer = cx.new(|cx| ComposerView::new(km.clone(), &t, window, cx));
        composer.update(cx, |c, _| c.set_choices(Choices::default()));
        let sub = cx.subscribe_in(&composer, window, |this, _, ev: &ComposerEvent, window, cx| {
            this.on_composer(ev, window, cx)
        });
        let mut this = Self {
            t,
            km,
            focus: cx.focus_handle(),
            composer,
            session: None,
            host: None,
            host_name: host_name.clone(),
            agent_id: None,
            draft: None,
            first: None,
            failed_first: None,
            menu: tile::Menu::default(),
            menu_closed: None,
            cwd: crate::launch::start_dir(),
            agent,
            dialogs: Dialogs::default(),
            conn: Some(ConnState::Attaching { host: host_name, messages: None }),
            ended: false,
            held_back: Vec::new(),
            cursor: None,
            pointer: pointer::Pointer::default(),
            opened: Vec::new(),
            transcript: TranscriptState::default(),
            list: {
                // Anchored at the bottom, and following the end until the reader scrolls up.
                let list = ListState::new(0, ListAlignment::Bottom, px(OVERDRAW));
                list.set_follow_mode(FollowMode::Tail);
                list
            },
            unit_keys: Vec::new(),
            paging: false,
            focused: false,
            animating: false,
            visible: true,
            still: false,
            timer: None,
            tile_focus: false,
            dimmed: false,
            editors: Editors::from_env(),
            child: None,
            _subs: vec![sub],
        };
        this.transcript.pty_fit = Some(Self::pty_fit(cx));
        {
            let weak: WeakEntity<Self> = cx.weak_entity();
            this.transcript.pointer = Some(Rc::new(move |touch, window, cx: &mut App| {
                let _ = weak.update(cx, |s, cx| s.touch(touch, window, cx));
            }));
        }
        // Earlier history is read when the reader scrolls near the top, not by a frame.
        let weak: WeakEntity<Self> = cx.weak_entity();
        this.list.set_scroll_handler(move |_, window, cx| {
            let weak = weak.clone();
            window.defer(cx, move |_, cx| {
                let _ = weak.update(cx, |this, cx| this.page_if_needed(cx));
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
        self.host = host;
        self.draft = Some(Draft { settings });
        self.refresh_commands(window, cx);
        self.settle(window, cx);
    }

    /// The tile has no agent yet.
    pub fn is_draft(&self) -> bool {
        self.draft.is_some()
    }

    /// The first message of a draft: it shows at once, and an agent starts for it.
    fn start_from_draft(&mut self, input: UserInput, cx: &mut Context<Self>) {
        let Some(draft) = &self.draft else { return };
        let start = draft.settings.start.clone();
        let shown = self.show_sending(&input);
        self.first = Some(First { input, shown: Some(shown), sent: false });
        self.conn = Some(ConnState::Starting { host: self.host_name.clone() });
        cx.emit(SessionEvent::StartAgent { start, cwd: self.cwd.clone() });
    }

    /// The prompt as the transcript shows it while the agent has not echoed it.
    fn show_sending(&mut self, input: &UserInput) -> BlockId {
        let images = input.images.iter().map(mu_front::block::ImageRef::of).collect();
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
                    tile::Item::Detach => cx.emit(SessionEvent::CloseTile),
                    tile::Item::Stop => cx.emit(SessionEvent::StopAgent),
                }
            }
        }
        cx.notify();
    }

    /// The agent did not start: the message is back in the composer, and the dock says why.
    pub fn start_failed_draft(&mut self, why: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(first) = self.first.take() else { return self.start_failed(why, window, cx) };
        if let Some(id) = first.shown {
            self.agent.drop_local(id);
        }
        self.conn = Some(ConnState::StartFailed { host: self.host_name.clone(), why });
        self.failed_first = Some(first.input.clone());
        self.restore(vec![first.input], window, cx);
        self.settle(window, cx);
    }

    /// The failed start's `Try Again`: the message that was sent goes again, as the first message of the draft.
    fn start_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.failed_first.take() else { return };
        self.composer.update(cx, |c, cx| c.set_text("", window, cx));
        self.conn = None;
        self.start_from_draft(input, cx);
    }

    /// The history is read: a draft's first message goes to its new agent, and shows again (a replay empties what
    /// the client added) until the agent's own echo replaces it.
    fn send_first(&mut self) {
        let Some(first) = self.first.as_mut().filter(|f| !f.sent) else { return };
        first.sent = true;
        let input = first.input.clone();
        let shown = self.show_sending(&input);
        if let Some(first) = self.first.as_mut() {
            first.shown = Some(shown);
        }
        self.agent.running = true;
        self.send(Command::Prompt(input));
    }

    /// The agent echoed the first message: the stand-in goes.
    fn first_echoed(&mut self) {
        if let Some(first) = self.first.take()
            && let Some(id) = first.shown
        {
            self.agent.drop_local(id);
        }
    }

    /// Records the agent this tile is attached to, so quitting knows whether the app started it.
    pub fn set_agent_id(&mut self, id: String) {
        self.agent_id = Some(id);
    }

    pub fn agent_id(&self) -> Option<&str> {
        self.agent_id.as_deref()
    }

    /// Settings changed a key: the tile and its composer read keys with the new keymap.
    pub fn set_keymap(&mut self, km: Rc<Keymap>, cx: &mut Context<Self>) {
        self.composer.update(cx, |c, _| c.set_keymap(km.clone()));
        self.km = km;
        cx.notify();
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
        self.tile_focus = focused;
        self.dimmed = dimmed;
        self.sync_focus(window, cx);
        cx.notify();
    }

    /// A request waits in the tile: the tile needs the user.
    pub fn needs_you(&self) -> bool {
        self.request_docked()
    }

    /// A turn is running.
    pub fn running(&self) -> bool {
        self.agent.running
    }

    /// The view is catching up on what the agent sent while it was away: nothing notifies.
    pub fn catching_up(&self) -> bool {
        self.agent.catching_up
    }

    /// The agent's session from the bridge: its events come in through `on_out`, which `drain` feeds.
    pub fn attach(&mut self, mut session: Session, window: &mut Window, cx: &mut Context<Self>) {
        self.draft = None;
        // An attach after a detach starts the tile's connection afresh.
        self.ended = false;
        self.conn = Some(ConnState::Attaching { host: self.host_name.clone(), messages: None });
        let mut output = session.take_output();
        self.host = Some(session.host());
        self.session = Some(session);
        cx.spawn_in(window, async move |this, cx| {
            while let Some(first) = output.recv().await {
                // What has already arrived is taken together (a history replay is thousands of messages) and
                // the window gets a turn between batches, so it never waits on a long replay.
                let mut batch = vec![first];
                while batch.len() < BATCH {
                    match output.try_recv() {
                        Ok(more) => batch.push(more),
                        Err(_) => break,
                    }
                }
                let full = batch.len() == BATCH;
                let alive = this.update_in(cx, |this, window, cx| {
                    for out in batch {
                        this.take_out(out, window, cx);
                    }
                    this.settle(window, cx);
                });
                if alive.is_err() {
                    break;
                }
                if full {
                    cx.background_executor().timer(std::time::Duration::from_millis(1)).await;
                }
            }
        })
        .detach();
    }

    /// The agent did not start: the reason is shown in the tile.
    pub fn start_failed(&mut self, why: String, window: &mut Window, cx: &mut Context<Self>) {
        self.agent.local(Block::Error { text: why });
        self.conn = Some(ConnState::Exited { host: self.host_name.clone() });
        self.ended = true;
        self.settle(window, cx);
    }

    /// Puts `text` in the composer, unsent: the agent list's message goes this way, and sending it asks to take
    /// control when another connection has the session.
    pub fn draft(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.composer.update(cx, |c, cx| c.set_text(text, window, cx));
    }

    // ------------------------------------------------------------------ what the agent and the bridge send

    pub fn on_out(&mut self, out: SessionOut, window: &mut Window, cx: &mut Context<Self>) {
        self.take_out(out, window, cx);
        self.settle(window, cx);
    }

    /// One message from the bridge, without the settling that follows a change: a replay's messages come in
    /// batches and settle once.
    fn take_out(&mut self, out: SessionOut, window: &mut Window, cx: &mut Context<Self>) {
        match out {
            SessionOut::Connected(info) => self.connected(info, window, cx),
            SessionOut::Event(e) => self.on_event(e, window, cx),
            SessionOut::Secret(ask) => {
                let state = SecretState { ask, text: String::new(), status: SecretStatus::First };
                self.dialogs.open(Dock::Secret(Box::new(state)));
            }
            SessionOut::Notice(text) => self.notice(&text),
            SessionOut::Pushed(p) => cx.emit(SessionEvent::Pushed(p)),
            SessionOut::Ended(end) => self.ended_by(end),
        }
    }

    fn connected(&mut self, info: HostInfo, window: &mut Window, cx: &mut Context<Self>) {
        self.agent.set_home(Some(info.home.display().to_string()));
        self.composer.update(cx, |c, _| c.set_cwd(&info.cwd));
        self.cwd = info.cwd;
        self.conn = Some(ConnState::Attaching { host: self.host_name.clone(), messages: None });
        self.refresh_commands(window, cx);
        cx.emit(SessionEvent::Connected);
    }

    /// The `/` menu's entries, from the host: again when the directory changes (its paths complete from it).
    pub fn refresh_commands(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(host) = self.host.clone() else { return };
        cx.spawn_in(window, async move |this, cx| {
            let reply = host.call(COMPLETIONS, serde_json::Value::Null).await;
            let _ = this.update_in(cx, |this, window, cx| {
                match reply.and_then(|v| serde_json::from_value::<Completions>(v).map_err(|e| e.to_string())) {
                    Ok(c) => {
                        if let Some(e) = c.error {
                            this.error(&e);
                        }
                        let choices = Choices::of(&c.entries);
                        let entries = palette::offered(c.entries);
                        this.composer.update(cx, |composer, cx| {
                            composer.set_choices(choices);
                            composer.set_commands(entries, window, cx);
                        });
                    }
                    Err(e) => this.error(&format!("cannot read the completion list: {e}")),
                }
            });
        })
        .detach();
    }

    fn ended_by(&mut self, end: Ended) {
        let host = self.host_name.clone();
        match end {
            Ended::Over => {
                if !matches!(self.conn, Some(ConnState::Exited { .. })) {
                    self.conn = Some(ConnState::Detached { host });
                }
            }
            Ended::Failed(why) => {
                self.agent.local(Block::Error { text: why });
                self.conn = Some(ConnState::Exited { host });
            }
        }
        self.ended = true;
    }

    fn on_event(&mut self, e: AgentEvent, window: &mut Window, cx: &mut Context<Self>) {
        let host = self.host_name.clone();
        let notice = match &e {
            AgentEvent::Notice(t) => Some(t.clone()),
            _ => None,
        };
        if matches!(e, AgentEvent::PtyOpen { .. }) {
            self.fit_pty_to_window(window);
        }
        let streams = !matches!(e, AgentEvent::Status(_));
        let caught_up = matches!(e, AgentEvent::Replay(false));
        if matches!(e, AgentEvent::UserPrompt { .. }) {
            self.first_echoed();
        }
        if matches!(e, AgentEvent::Exit) {
            self.conn = Some(ConnState::Exited { host: host.clone() });
        }
        // The turn's start is cleared by its end, so a finished turn's run time is read before the event.
        let started = self.agent.turn_started;
        let fx = self.agent.on_event(e);
        self.emit_notices(&fx, started, cx);
        match notice.as_deref() {
            Some(text) => {
                if let Some(secs) = retry_secs(text) {
                    self.conn = Some(ConnState::Reconnecting { host, secs });
                }
            }
            None if !matches!(self.conn, Some(ConnState::Exited { .. } | ConnState::Detached { .. })) => {
                self.conn = self.agent.catching_up.then_some(ConnState::Attaching { host, messages: None });
            }
            None => {}
        }
        for f in fx {
            self.apply(f, window, cx);
        }
        if caught_up {
            self.send_first();
        }
        if streams && !self.list.is_following_tail() {
            self.transcript.new_output = true;
        }
    }

    /// The reducer's notices, for the window to post (`SessionEvent::Notify`), with the detail each kind shows.
    fn emit_notices(&self, fx: &[Effect], started: Option<Instant>, cx: &mut Context<Self>) {
        for f in fx {
            let Effect::Notify(kind) = f else { continue };
            let detail = match kind {
                NotifyKind::Request => fx.iter().find_map(request_text).unwrap_or_default(),
                NotifyKind::TurnEnd => started.map(|t| notify::elapsed(t.elapsed())).unwrap_or_default(),
                NotifyKind::TurnFailed => self.last_error().unwrap_or_default(),
                NotifyKind::JobDone | NotifyKind::Locked => String::new(),
            };
            cx.emit(SessionEvent::Notify { kind: *kind, detail });
        }
    }

    /// The first line of the transcript's latest error.
    fn last_error(&self) -> Option<String> {
        self.agent.entries().iter().rev().find_map(|e| match &e.block {
            Block::Error { text } => text.lines().next().map(str::to_string),
            _ => None,
        })
    }

    /// What the reducer left for the window: the requests, the images, the working directory.
    fn apply(&mut self, effect: Effect, window: &mut Window, cx: &mut Context<Self>) {
        match effect {
            // The notices went out as `SessionEvent::Notify` (`emit_notices`).
            Effect::Notify(_) | Effect::JobsChanged | Effect::JobOutput(_) => {}
            Effect::Restarted => self.cursor = None,
            Effect::ImageBytes { block, index, blob } => {
                let Some(host) = self.host.clone() else { return };
                let args = serde_json::to_value(ImageBytes { blob }).unwrap_or_default();
                cx.spawn_in(window, async move |this, cx| {
                    let image = match host.call(IMAGE_BYTES, args).await {
                        Ok(v) => serde_json::from_value::<ImageReply>(v)
                            .ok()
                            .map(|r| Image { data: r.data_b64, ..Default::default() }),
                        Err(_) => None,
                    };
                    let _ = this.update(cx, |this, cx| {
                        this.agent.local_image(block, index, image);
                        cx.notify();
                    });
                })
                .detach();
            }
            Effect::Cwd(p) => {
                self.composer.update(cx, |c, _| c.set_cwd(&p));
                self.cwd = p;
                self.refresh_commands(window, cx);
            }
            Effect::Ask { questions, reply } => {
                if questions.is_empty() {
                    // The agent gave up waiting (its receiver is gone) when this fails.
                    let _ = reply.send(Some(vec![]));
                    return;
                }
                self.dialogs.set_aside_approval();
                self.dialogs.open(Dock::Ask(Box::new(AskState::new(questions, reply))));
            }
            Effect::Approve { request, reply } => self.dialogs.start_approve(request, reply),
            Effect::Review { request, reply } => {
                self.dialogs.set_aside_approval();
                let context = self
                    .agent
                    .status
                    .context_tokens
                    .filter(|_| self.agent.status.context_window > 0)
                    .map(|t| (t, self.agent.status.context_window as u64));
                let review = Review::new(request, context, Vec::new());
                self.dialogs.open(Dock::Review(Box::new(ReviewDock::new(review, reply, false))));
            }
            Effect::WebSetup { reply } => cx.emit(SessionEvent::WebSetup(Rc::new(RefCell::new(Some(reply))))),
            Effect::PlanList(list) => {
                let items = palette::plans(&list);
                self.list(Kind::Plans, items, "no parked plans for this repository", cx);
            }
            Effect::RewindPoints(points) => {
                let items = palette::rewind(&points);
                self.list(Kind::Rewind, items, "no prompt or reply to go back to", cx);
            }
            Effect::SubagentCost(row) => {
                let name = row.name.clone();
                match (row.session.clone(), self.host.clone()) {
                    (Some(path), Some(host)) => {
                        let args = json!(path);
                        cx.spawn_in(window, async move |this, cx| {
                            let cost =
                                host.call(SESSION_COST, args).await.ok().and_then(|v| serde_json::from_value(v).ok());
                            let _ = this.update(cx, |this, cx| {
                                this.agent.subagent_cost(&name, cost);
                                cx.notify();
                            });
                        })
                        .detach();
                    }
                    _ => self.agent.subagent_cost(&name, None),
                }
            }
            Effect::TurnEnded { aborted } => self.agent.turn_aborted = aborted,
            Effect::Restore { queued } => {
                if !self.agent.turn_aborted {
                    self.notice("queued messages were not sent; they are back in the composer");
                }
                self.restore(queued, window, cx);
            }
            Effect::Popped(input) => self.restore(vec![input], window, cx),
        }
    }

    fn restore(&mut self, items: Vec<UserInput>, window: &mut Window, cx: &mut Context<Self>) {
        if items.is_empty() {
            return;
        }
        if let Err(back) = self.composer.update(cx, |c, cx| c.restore(items, window, cx)) {
            self.held_back.extend(back);
        }
    }

    // ------------------------------------------------------------------ the keyboard

    /// Keys the composer did not take: the dock's, the transcript cursor's and the terminal's, in that order.
    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = keys::key_of(&ev.keystroke) else { return };
        let handled = if self.request_docked() {
            self.dock_key(key, window, cx)
        } else if key == Key::plain(KeyCode::Esc) && self.cursor.is_none() && self.pointer.is_active() {
            self.dismiss(cx);
            true
        } else if let Some(t) = self.child.as_ref().and_then(|c| c.terminal.as_ref()) {
            t.key(key, &self.km);
            true
        } else if self.cursor.is_some() {
            self.cursor_key(key, window, cx)
        } else if let Some(p) = self.agent.pty.as_ref() {
            p.key(key, &self.km);
            true
        } else if key == Key::plain(KeyCode::Esc) && self.attaching_host().is_some() {
            // Gives up attaching: the bridge ends when its session is dropped, and the tile shows it detached.
            self.session = None;
            true
        } else {
            false
        };
        if handled {
            cx.stop_propagation();
        }
        self.settle(window, cx);
    }

    /// The window's and the session's bound actions. The composer's own keys never reach here.
    fn on_run(&mut self, run: &Run, window: &mut Window, cx: &mut Context<Self>) {
        // An action stops at its first listener unless it propagates: the window's actions reach the shell from here.
        cx.propagate();
        match (run.ctx, run.name) {
            ("chat", "abort") => {
                if self.agent.running {
                    self.send(Command::Cancel);
                }
            }
            ("chat", "cycle_thinking") => {
                self.send(Command::CycleThinking);
            }
            ("chat", "pop_queue") => {
                self.send(Command::PopQueue);
            }
            ("chat", "toggle_thinking") => self.toggle_thinking(),
            ("chat", "toggle_expanded") => self.toggle_expanded(),
            ("chat", "reply") => self.enter_cursor(),
            ("chat", "edit_external") => self.edit_composer(window, cx),
            ("reply", name) => self.cursor_run(name, window, cx),
            // Queue, history and completion are the composer's own keys (`on_composer`). The window's actions are the
            // shell's, which sees the same key (`shell.rs`).
            ("window", _) | ("menu", _) => {}
            _ => {}
        }
        self.settle(window, cx);
    }

    fn dock_key(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(shown) = self.dialogs.shown.take() else { return false };
        match shown {
            Dock::Ask(a) => {
                let (rest, _said) = (*a).key(key, &self.km);
                self.dialogs.shown = rest.map(|r| Dock::Ask(Box::new(r)));
            }
            Dock::Approve(a) => {
                let (rest, _said) = (*a).key(key, &self.km);
                self.dialogs.shown = rest.map(|r| Dock::Approve(Box::new(r)));
            }
            Dock::Review(mut r) => match r.review.on_key(key, &self.km) {
                ReviewResult::Pending => self.dialogs.shown = Some(Dock::Review(r)),
                ReviewResult::Copy => {
                    cx.write_to_clipboard(ClipboardItem::new_string(r.review.content().to_string()));
                    self.dialogs.shown = Some(Dock::Review(r));
                }
                ReviewResult::Edit => {
                    let file = r.review.file.clone();
                    self.dialogs.shown = Some(Dock::Review(r));
                    match file {
                        Some(file) => self.edit_host_file(file, false, "plan", ChildThen::DocEdit, window, cx),
                        None => self.notice("this document is not a file, so there is nothing to edit"),
                    }
                }
                ReviewResult::Cancelled => {
                    if r.review.cancel_turn {
                        self.send(Command::Cancel);
                    }
                    let notice = std::mem::take(&mut r.review.cancel_notice);
                    if !notice.is_empty() {
                        self.notice(&notice);
                    }
                }
                ReviewResult::Decided(choice) => {
                    if let Some(tx) = r.reply.take() {
                        // The agent gave up waiting (its receiver is gone) when this fails.
                        let _ = tx.send(choice);
                    }
                }
            },
            Dock::Secret(mut s) => match key.code {
                KeyCode::Enter => {
                    let SecretState { ask, text, .. } = *s;
                    // The agent gave up waiting (its receiver is gone) when this fails.
                    let _ = ask.reply.send(Some(Zeroizing::new(text)));
                }
                KeyCode::Esc => {
                    let SecretState { ask, .. } = *s;
                    // The agent gave up waiting (its receiver is gone) when this fails.
                    let _ = ask.reply.send(None);
                }
                KeyCode::Backspace => {
                    s.text.pop();
                    self.dialogs.shown = Some(Dock::Secret(s));
                }
                KeyCode::Char(c) if !key.mods.intersects(Mods::CTRL | Mods::ALT | Mods::SUPER) => {
                    s.text.push(c);
                    self.dialogs.shown = Some(Dock::Secret(s));
                }
                _ => self.dialogs.shown = Some(Dock::Secret(s)),
            },
            Dock::Connection(c) => {
                self.dialogs.shown = Some(Dock::Connection(c));
                return false;
            }
        }
        true
    }

    /// What a click in the dock stands for: the key the same control has (a row's number, the choose key, the
    /// cancel key), pressed as a key would be, so a click and a key can never differ.
    fn dock_press(&mut self, press: Press, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Dock::Connection(state)) = &self.dialogs.shown {
            let state = state.clone();
            return self.connection_press(&state, press, window, cx);
        }
        let km = self.km.clone();
        let bind = |b: &'static keymap::Bind| km.seqs(b).first().and_then(|s| s.single()).map(|c| c.key());
        let (select, review) = match &self.dialogs.shown {
            Some(Dock::Ask(_) | Dock::Approve(_)) => (true, false),
            Some(Dock::Review(_)) => (false, true),
            _ => (false, false),
        };
        let keys: Vec<Key> = match press {
            Press::Primary if select => bind(&keymap::SELECT_CHOOSE).into_iter().collect(),
            Press::Primary if review => bind(&keymap::REVIEW_CONFIRM).into_iter().collect(),
            Press::Primary => vec![Key::plain(KeyCode::Enter)],
            Press::Cancel if select => bind(&keymap::SELECT_CANCEL).into_iter().collect(),
            Press::Cancel if review => bind(&keymap::REVIEW_CANCEL).into_iter().collect(),
            Press::Cancel => vec![Key::plain(KeyCode::Esc)],
            Press::Other(label) if label == "Back" => bind(&keymap::SELECT_BACK).into_iter().collect(),
            Press::Other(label) if label == "Open in Tile" => {
                cx.emit(SessionEvent::OpenView("review"));
                Vec::new()
            }
            Press::Other(_) => Vec::new(),
            Press::Row(i) => self.row_keys(i),
        };
        for key in keys {
            self.dock_key(key, window, cx);
        }
        self.settle(window, cx);
    }

    /// The keys a click on row `i` of the docked request presses: its number (a confirm's `y` or `n`, a multiple
    /// choice's Space after moving to it), or a move to the row and Return for the free-text and skip rows.
    fn row_keys(&mut self, i: usize) -> Vec<Key> {
        let digit =
            |i: usize| char::from_digit(i as u32 + 1, 10).filter(|_| i < 9).map(|c| Key::plain(KeyCode::Char(c)));
        match self.dialogs.shown.as_mut() {
            Some(Dock::Ask(a)) => {
                let q = a.question();
                let (items, multi, confirm) = (q.options.len(), q.multi, q.confirm);
                if i >= items {
                    a.select_mut().sel = i;
                    return vec![Key::plain(KeyCode::Enter)];
                }
                if multi {
                    a.select_mut().select_row(i);
                    vec![Key::plain(KeyCode::Char(' '))]
                } else if confirm {
                    vec![Key::plain(KeyCode::Char(if i == 0 { 'y' } else { 'n' }))]
                } else {
                    digit(i).into_iter().collect()
                }
            }
            Some(Dock::Approve(a)) => match digit(i) {
                Some(k) => vec![k],
                None => {
                    a.select_mut().select_row(i);
                    Vec::new()
                }
            },
            Some(Dock::Review(_)) => digit(i).into_iter().collect(),
            _ => Vec::new(),
        }
    }

    /// A button of the connection's state.
    fn connection_press(&mut self, state: &ConnState, press: Press, window: &mut Window, cx: &mut Context<Self>) {
        match (state, press) {
            (ConnState::Attaching { .. } | ConnState::Reconnecting { .. }, Press::Cancel) => {
                // Gives up: the bridge ends when its session is dropped, and the tile shows it detached.
                self.session = None;
                self.conn = Some(ConnState::Detached { host: self.host_name.clone() });
                self.ended = true;
            }
            (_, Press::Cancel | Press::Other(_)) if state.buttons().0.contains(&"Close Tile") => {
                cx.emit(SessionEvent::CloseTile);
            }
            (ConnState::Detached { .. } | ConnState::Controlled { .. } | ConnState::Busy { .. }, Press::Primary) => {
                cx.emit(SessionEvent::Reattach);
            }
            (ConnState::StartFailed { .. }, Press::Primary) => self.start_again(window, cx),
            _ => {}
        }
        self.settle(window, cx);
    }

    fn cursor_key(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(c) = self.cursor.as_mut() else { return false };
        let out = c.key(&key, &self.agent, &self.km);
        self.cursor_out(out, window, cx);
        true
    }

    /// A `reply` bind the keymap ran while the transcript cursor is on.
    fn cursor_run(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.cursor.as_mut() else { return };
        let out = c.run(name, &self.agent);
        self.cursor_out(out, window, cx);
    }

    /// What the cursor answers: it leaves, quotes, copies or folds, and the view follows it.
    fn cursor_out(&mut self, out: CursorOut, window: &mut Window, cx: &mut Context<Self>) {
        match out {
            CursorOut::Nothing => {}
            CursorOut::Leave => self.cursor = None,
            CursorOut::Quote(texts) => {
                self.cursor = None;
                self.composer.update(cx, |c, cx| c.quote(&texts, window, cx));
            }
            CursorOut::Copy(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            CursorOut::Fold(id) => transcript::toggle(&mut self.agent, id),
            CursorOut::Open(id) => cx.emit(SessionEvent::OpenBlock(id)),
        }
        self.reveal_cursor();
    }

    fn enter_cursor(&mut self) {
        if self.cursor.is_none() && !self.request_docked() {
            self.cursor = Some(Cursor::default());
            self.reveal_cursor();
        }
    }

    // ------------------------------------------------------------------ programs the window runs

    /// The composer's external editor: the text goes to a private file, and the editor's result comes back as the
    /// composer's text.
    fn edit_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).text(cx);
        // The private file is written in the background; the editor starts once it is there.
        let file = guard::spawn(cx.background_executor(), move || child::private_file(&text));
        cx.spawn_in(window, async move |this, cx| {
            let file = file.await;
            let _ = this.update_in(cx, |this, window, cx| match file {
                Ok(path) => {
                    let run = RunChild {
                        argv: vec![path.clone().into_os_string()],
                        env: Vec::new(),
                        cwd: None,
                        then: ChildThen::ComposerEdit(path),
                    };
                    this.run_program(run, window, cx);
                }
                Err(e) => this.error(&format!("cannot create temp file: {e}")),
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
        let Some(host) = self.host.clone() else { return self.notice("not connected: the file cannot be read") };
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
            let _ = this.update_in(cx, |this, window, cx| match made {
                Err(e) => this.error(&format!("cannot read {what}: {e}")),
                Ok((before, Ok(tmp))) => {
                    let run = RunChild {
                        argv: vec![tmp.clone().into_os_string()],
                        env: Vec::new(),
                        cwd: None,
                        then: then(HostEdit { host: host_path, tmp, before }),
                    };
                    this.run_program(run, window, cx);
                }
                Ok((_, Err(e))) => this.error(&format!("cannot create temp file: {e}")),
            });
        })
        .detach();
    }

    /// Runs `run` for the agent: `$VISUAL` on its own while the dock waits (Cancel kills it), `$EDITOR` in a terminal
    /// on this tile, or the default app (Done ends the wait). `mu --attach` is a native session, not a program.
    fn run_program(&mut self, run: RunChild, window: &mut Window, cx: &mut Context<Self>) {
        if self.child.is_some() {
            return self.notice("another program already has the window");
        }
        if matches!(run.then, ChildThen::Attach) {
            let command = run.argv.get(2).map(|c| c.to_string_lossy().into_owned()).unwrap_or_default();
            return cx.emit(SessionEvent::Attach(command));
        }
        let size = self.size(window);
        match child::run(run, &self.editors, size) {
            // A session taken over is a native tile: the agent list takes it (`t`) and attaches the tile.
            Started::Native(_) => cx.emit(SessionEvent::OpenView("agents")),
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
                        let _ = this.update_in(cx, |this, window, cx| {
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
                        let _ = this.update_in(cx, |this, window, cx| {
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
        let cell_w = ty::CODE.size * 0.6;
        ((f32::from(s.width) / cell_w).max(0.0) as usize, (f32::from(s.height) / ty::CODE.line).max(0.0) as usize)
    }

    // ------------------------------------------------------------------ slash commands and the palette's lists

    /// A slash command, typed or picked: `line` is the command and its argument, without the slash.
    fn slash(&mut self, line: &str, window: &mut Window, cx: &mut Context<Self>) {
        let mut words = line.trim().trim_start_matches('/').splitn(2, char::is_whitespace);
        let name = words.next().unwrap_or("");
        let arg = words.next().unwrap_or("").trim();
        match (name, arg.is_empty()) {
            // A flow on another machine's agent runs through the session, which a turn keeps busy; one on this
            // machine runs through the host process, which no turn touches.
            ("login" | "logout" | "web" | "mcp" | "model", _)
                if self.agent.running && self.host_name != mu_common::host::name() =>
            {
                self.notice("busy — Esc to abort first")
            }
            // A subcommand that needs a server, typed without one, picks it from the list.
            ("mcp", _)
                if matches!(arg, "" | "remove" | "rm" | "enable" | "disable" | "reconnect" | "test" | "login") =>
            {
                cx.emit(SessionEvent::Setup(setup::Start::Mcp))
            }
            ("login", true) => cx.emit(SessionEvent::Setup(setup::Start::Login)),
            ("login", false) if arg == "chatgpt" => cx.emit(SessionEvent::Setup(setup::Start::ChatGpt)),
            ("web", true) => cx.emit(SessionEvent::Setup(setup::Start::Web)),
            ("logout", true) => cx.emit(SessionEvent::Setup(setup::Start::Logout)),
            ("memory", true) => cx.emit(SessionEvent::Setup(setup::Start::Memory)),
            ("model", true) => cx.emit(SessionEvent::Setup(setup::Start::Models)),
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
            ("rename", true) => self.notice("usage: /rename <name>"),
            ("rename", false) => {
                self.send(Command::Rename(arg.to_string()));
            }
            ("fork", _) => {
                self.send(Command::Fork);
            }
            ("compact", _) => {
                self.send(Command::Compact((!arg.is_empty()).then(|| arg.to_string())));
            }
            ("resume", true) => self.load_resume(cx),
            ("plans", _) => {
                self.command(Command::ListPlans);
            }
            ("rewind", _) => {
                self.command(Command::ListRewind);
            }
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
            _ if self.agent.running => self.notice("busy — Esc to abort first"),
            _ => self.expand_slash(name, arg, line, cx),
        }
    }

    /// A command that is not a built-in (a skill, a user command): the host expands it to the prompt it stands for,
    /// or to a mode.
    fn expand_slash(&mut self, name: &str, arg: &str, line: &str, cx: &mut Context<Self>) {
        let Some(host) = self.host.clone() else { return self.notice("not connected: the command cannot be expanded") };
        let (name, shown, args) =
            (name.to_string(), format!("/{}", line.trim().trim_start_matches('/')), json!((name, arg)));
        cx.spawn(async move |this, cx| {
            let reply = host.call(EXPAND, args).await;
            let _ = this.update(cx, |this, cx| {
                match reply.and_then(|v| serde_json::from_value::<Expanded>(v).map_err(|e| e.to_string())) {
                    Ok(Expanded::Prompt(text)) => {
                        this.agent.running = true;
                        this.send(Command::Prompt(UserInput { text, images: Vec::new(), command: Some(shown) }));
                    }
                    Ok(Expanded::Mode { name, prompt }) => {
                        this.send(Command::Mode { name, prompt });
                    }
                    Ok(Expanded::UnknownSkill) => {
                        this.error(&format!("unknown skill {}", name.trim_start_matches("skill:")))
                    }
                    Ok(Expanded::UnknownCommand) => this.error(&format!("unknown command /{name}")),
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

    /// `/resume`: this directory's sessions, from the host.
    fn load_resume(&mut self, cx: &mut Context<Self>) {
        let Some(host) = self.host.clone() else { return self.notice("not connected: there is no list to show") };
        cx.spawn(async move |this, cx| {
            let items = palette::load_sessions(&host).await;
            let _ = this.update(cx, |this, cx| match items {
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
                self.command(Command::Rewind(value.to_string()));
            }
            Kind::Plans => {
                self.command(Command::OpenPlan(value.to_string()));
            }
            Kind::Copy => {
                cx.write_to_clipboard(ClipboardItem::new_string(value.to_string()));
                self.notice("copied");
            }
            Kind::Open => self.open_file(value, window, cx),
            Kind::Views | Kind::SwitchLayout | Kind::SaveLayout => {}
        }
    }

    // ------------------------------------------------------------------ what the other views read

    /// Says `text` in the transcript, as a notice.
    pub fn say(&mut self, text: &str) {
        self.notice(text);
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

    pub fn host_name(&self) -> &str {
        &self.host_name
    }

    pub fn cwd(&self) -> &std::path::Path {
        &self.cwd
    }

    fn toggle_thinking(&mut self) {
        let show = !self.agent.thinking_default();
        self.agent.set_thinking_default(show);
    }

    fn toggle_expanded(&mut self) {
        let f = Fold::from(!self.agent.default_fold.expanded());
        self.agent.set_default_fold(f);
    }

    // ------------------------------------------------------------------ what was submitted

    fn on_composer(&mut self, ev: &ComposerEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            ComposerEvent::Submitted(route) => self.submit(route.clone(), window, cx),
            ComposerEvent::Abort => {
                if self.agent.running {
                    self.send(Command::Cancel);
                }
            }
            ComposerEvent::CycleThinking => {
                self.send(Command::CycleThinking);
            }
            ComposerEvent::PopQueue => {
                self.send(Command::PopQueue);
            }
            ComposerEvent::Key(action) => self.composer_key(action, window, cx),
            ComposerEvent::Error(e) => self.error(e),
            ComposerEvent::Chose(chip, value) => self.chose(*chip, value, window, cx),
        }
        self.settle(window, cx);
    }

    /// A value picked from a chip: a draft's settings change (they are what its agent starts with), and a running
    /// agent is told to switch.
    fn chose(&mut self, chip: Chip, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(draft) = self.draft.as_mut() {
            let (start, status) = (&mut draft.settings.start, &mut self.agent.status);
            match chip {
                Chip::Model => {
                    start.model = Some(value.to_string());
                    status.model_id = value.to_string();
                    status.model_name = value.trim_start_matches('@').to_string();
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
        let command = match chip {
            Chip::Model => Some(Command::SetModel(value.to_string())),
            Chip::Thinking => Thinking::parse(value).map(Command::SetThinking),
            Chip::Mode => PermissionMode::parse(value).map(Command::SetPermissionMode),
        };
        match command {
            Some(c) => {
                self.send(c);
            }
            None => self.error(&format!("\"{value}\" is not a value this setting takes")),
        }
    }

    fn submit(&mut self, route: Route, window: &mut Window, cx: &mut Context<Self>) {
        match route {
            Route::Wizard(_) | Route::Nothing => {}
            Route::Send { input, .. } if self.draft.is_some() => self.start_from_draft(input, cx),
            Route::Bash { .. } if self.draft.is_some() => {
                self.notice("this tile has no agent yet: send a message to start one");
            }
            Route::NoModel(input) => {
                self.notice("no model is chosen for this session yet");
                self.restore(vec![input], window, cx);
            }
            Route::Bash { cmd, include } => {
                if self.agent.running {
                    self.notice("busy — Esc to abort first");
                } else if !cmd.is_empty() {
                    self.agent.running = true;
                    self.send(Command::Bash { cmd, include });
                }
            }
            Route::Slash(cmd) => self.slash(&cmd, window, cx),
            Route::Send { input, delivery, .. } => self.deliver(input, delivery),
        }
    }

    fn deliver(&mut self, input: UserInput, how: Delivery) {
        let cmd = match how {
            Delivery::Prompt => {
                self.agent.running = true;
                Command::Prompt(input)
            }
            Delivery::Steer => Command::Steer(input),
            Delivery::FollowUp => Command::FollowUp(input),
        };
        self.send(cmd);
    }

    fn composer_key(&mut self, action: &Action, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            Action::Reply => self.enter_cursor(),
            Action::ToggleThinking => self.toggle_thinking(),
            Action::ToggleExpanded => self.toggle_expanded(),
            Action::EditExternal => self.edit_composer(window, cx),
            Action::PasteImage => {
                self.paste_image(window, cx);
            }
            Action::ModelPicker => self.composer.update(cx, |c, cx| c.toggle_chip(Chip::Model, cx)),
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

    /// Sends a command to the agent. `false` when the bridge has ended: the tile says so.
    fn send(&mut self, c: Command) -> bool {
        let sent = !self.ended && self.session.as_ref().is_some_and(|s| s.send(c));
        if !sent {
            if self.draft.is_some() {
                self.notice("this tile has no agent yet: send a message to start one");
            } else {
                self.notice("not connected: the message was not sent");
            }
        }
        sent
    }

    // ------------------------------------------------------------------ the notices and the state the tile shows

    fn notice(&mut self, text: &str) {
        self.agent.local(Block::Notice { text: text.to_string(), tone: NoticeTone::Info });
    }

    pub fn error(&mut self, text: &str) {
        self.agent.local(Block::Error { text: text.to_string() });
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
            Some(Dock::Connection(c)) => c.line(),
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
            Some(Dock::Connection(_)) => "connection",
        }
    }

    /// Everything the transcript says, one block per line.
    #[cfg(test)]
    pub(crate) fn transcript_text(&self) -> String {
        let blocks: Vec<String> =
            self.agent.entries().iter().filter_map(|e| crate::cursor::text_of(&e.block)).collect();
        blocks.join("\n")
    }

    /// What the composer holds.
    #[cfg(test)]
    pub(crate) fn composer_text(&self, cx: &App) -> String {
        self.composer.read(cx).text(cx)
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
        matches!(&self.dialogs.shown, Some(d) if !matches!(d, Dock::Connection(_)))
    }

    /// The composer takes the keys unless a request, the cursor or a terminal has them.
    fn wants_composer(&self) -> bool {
        !self.request_docked() && self.cursor.is_none() && self.agent.pty.is_none() && self.child.is_none()
    }

    /// The dialogs after anything changed: stale ones close, the next queued one opens, and the connection's state
    /// shows when no request does (it never holds a request back).
    fn settle_dialogs(&mut self) {
        self.dialogs.close_stale();
        if matches!(self.dialogs.shown, Some(Dock::Connection(_))) {
            self.dialogs.shown = None;
        }
        self.dialogs.open_next();
        if self.dialogs.shown.is_none() {
            self.dialogs.shown =
                self.conn.clone().filter(|c| !matches!(c, ConnState::Attaching { .. })).map(Dock::Connection);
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
        let composer_focused = self.composer.read(cx).has_focus(window, cx);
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
        self.composer.update(cx, |c, cx| c.sync(agent, receded, None, attaching.as_deref(), window, cx));
        if !self.held_back.is_empty() && !self.composer.read(cx).has_focus(window, cx) {
            let items = std::mem::take(&mut self.held_back);
            self.restore(items, window, cx);
        }
    }

    /// After anything changed: the dialogs, the composer and the focus follow it, and the frames run while needed.
    fn settle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settle_dialogs();
        self.sync_history();
        self.sync_units();
        self.page_if_needed(cx);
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
                    let _ = this.update(cx, |this, _| this.animating = false);
                    break;
                };
                cx.background_executor().timer(every).await;
                let more = this.update_in(cx, |this, _, cx| {
                    this.agent.tick(Instant::now());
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

    /// How fast the frame loop must run now.
    pub(crate) fn pace(&self) -> Pace {
        if !self.visible {
            Pace::Still
        } else if self.agent.revealing() {
            Pace::Reveal
        } else if self.agent.busy() || self.agent.retry_wait.is_some() {
            Pace::Clock
        } else {
            Pace::Still
        }
    }

    /// The tile is on screen, or no longer is: a hidden tile ticks nothing, and ticks again when it is shown.
    pub fn set_visible(&mut self, visible: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.visible != visible {
            self.visible = visible;
            self.animate(window, cx);
        }
    }

    // ------------------------------------------------------------------ the frame

    pub fn title(&self) -> String {
        if self.draft.is_some() {
            return "New session".into();
        }
        crate::watch::session_title(self.agent.status.title.as_deref(), &self.cwd.to_string_lossy())
            .unwrap_or_else(|| "Untitled".into())
    }

    fn key_mode(&self) -> &'static str {
        if self.request_docked() {
            "dock"
        } else if self.cursor.is_some() {
            "reply"
        } else if self.agent.pty.is_some() {
            "pty"
        } else {
            "chat"
        }
    }

    /// Tells the list what the transcript's units are now: units that came, went or changed above or below what
    /// the reader sees are spliced in or out, so the reader's place holds (the list keeps it by unit, not by pixel).
    fn sync_units(&mut self) {
        let keys = if self.agent.catching_up || self.draft.is_some() {
            Vec::new()
        } else {
            transcript::keys(&self.agent, &self.transcript)
        };
        if keys == self.unit_keys {
            return;
        }
        let old = &self.unit_keys;
        let most = old.len().min(keys.len());
        let head = old.iter().zip(&keys).take_while(|(a, b)| a == b).count();
        let tail = old.iter().rev().zip(keys.iter().rev()).take(most - head).take_while(|(a, b)| a == b).count();
        let (gone, came) = (head..old.len() - tail, head..keys.len() - tail);
        if gone.len() == came.len() {
            self.list.remeasure_items(gone);
        } else {
            self.list.splice(gone, came.len());
        }
        self.unit_keys = keys;
    }

    /// Brings the transcript cursor's block into the viewport.
    fn reveal_cursor(&mut self) {
        let Some(id) = self.cursor.as_ref().and_then(|c| c.at) else { return };
        self.sync_units();
        let Some(i) = transcript::unit_index(&self.unit_keys, id) else { return };
        // The list follows the end while it is there; the cursor's block is wanted wherever it is.
        self.list.pause_following_tail();
        self.list.scroll_to_reveal_item(i);
    }

    /// The unit `ix` of the list, for the list to measure and paint.
    fn render_unit(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let _frame = crate::guard::Render::begin();
        self.transcript.cursor = self.cursor.as_ref().and_then(|c| c.at);
        let toggle = Self::toggle_fn(cx);
        let c = ViewCtx { t: &self.t, focused: self.focused, dimmed: self.dimmed };
        let unit = transcript::render_unit(&c, &self.agent, &self.transcript, &toggle, &self.unit_keys, ix);
        // The pictures the unit drew an icon for are asked for once the frame is done: images that are never shown
        // are never fetched.
        let wanted = std::mem::take(&mut *self.transcript.wanted.borrow_mut());
        if !wanted.is_empty() {
            cx.defer_in(window, move |this, window, cx| {
                for (id, index) in wanted {
                    if let Some(f) = this.agent.want_image(id, index) {
                        this.apply(f, window, cx);
                    }
                }
            });
        }
        unit
    }

    /// A terminal that opens before its card is laid out is sized to the window; the card's own width takes over
    /// from its first frame (`fit_pty`).
    fn fit_pty_to_window(&mut self, window: &Window) {
        let s = window.viewport_size();
        self.fit_pty(s.width, s.height);
    }

    /// The terminal's size follows its card: its columns from the card's width, its rows from how much of the list
    /// the card can have, in the cells the terminal uses (its own text metrics). The terminal hears of a change only.
    fn fit_pty(&mut self, width: gpui::Pixels, height: gpui::Pixels) {
        let cell_w = ty::CODE.size * 0.6;
        let cols = (f32::from(width) / cell_w).max(0.0) as usize;
        let rows = (f32::from(height) / ty::CODE.line).max(0.0) as usize;
        self.agent.set_size(cols, rows);
    }

    /// What the live terminal card tells of its width as it is laid out: the terminal is sized by it, after the frame.
    fn pty_fit(cx: &mut Context<Self>) -> crate::views::pty::Fit {
        let weak: WeakEntity<Self> = cx.weak_entity();
        Rc::new(move |width, window, cx: &mut App| {
            let weak = weak.clone();
            window.defer(cx, move |_, cx| {
                let _ = weak.update(cx, |this, _| {
                    let height = this.list.viewport_bounds().size.height;
                    this.fit_pty(width, height);
                });
            });
        })
    }

    fn toggle_fn(cx: &mut Context<Self>) -> Toggle {
        let weak: WeakEntity<Self> = cx.weak_entity();
        Rc::new(move |id, _window, cx: &mut App| {
            let _ = weak.update(cx, |s, cx| {
                transcript::toggle(&mut s.agent, id);
                cx.notify();
            });
        })
    }
}

impl Render for SessionView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _frame = crate::guard::Render::begin();
        // Reading back or returning to the end changes what the window may hold.
        if self.list.is_following_tail() == self.agent.browsing() {
            self.sync_history();
        }
        if self.list.is_following_tail() {
            self.transcript.new_output = false;
        }
        self.sync_units();
        self.sync_marks();
        self.focused = self.focus.contains_focused(window, cx) || self.composer.read(cx).has_focus(window, cx);
        let focused = self.focused;
        let mode = self.key_mode();
        let title = self.title();
        let c = ViewCtx { t: &self.t, focused, dimmed: self.dimmed };

        let weak: WeakEntity<Self> = cx.weak_entity();
        let menu_pick: tile::Pick = Rc::new(move |press, window, cx: &mut App| {
            let _ = weak.update(cx, |s, cx| s.menu_press(press, window, cx));
        });
        self.menu.has_agent = self.draft.is_none() && self.agent_id.is_some();
        let header = dim(&c, tile::header(&c, &title, &self.host_name, &self.menu, Some(&menu_pick)));
        // The history is drawn once it is all read, not as each message arrives. The units are a virtual list: the
        // list builds those in view, anchored at the bottom, and keeps following the end until the reader scrolls.
        // The padding is the column's; under the last unit it leaves room for the pill.
        let below = metrics::PAD + if self.transcript.new_output { metrics::CONTROL_H_SM + metrics::PAD } else { 0.0 };
        let units =
            list(self.list.clone(), cx.processor(|this, ix: usize, window, cx| this.render_unit(ix, window, cx)))
                .flex_1()
                .min_h_0()
                .px(px(metrics::PAD))
                .pt(px(metrics::PAD))
                .pb(px(below));
        let mut transcript_area = div().relative().flex().flex_col().flex_1().min_h_0().child(units);
        if self.transcript.new_output {
            transcript_area = transcript_area.child(transcript::pill(c.t));
        }
        // The composer floats over the bottom of the body. An invisible copy holds its height in the flow (a hidden
        // element is laid out but not painted, so the field's input is registered once, by the visible copy): the
        // transcript and the dock keep clear of it, in the same frame. The dock is never dimmed.
        let weak: WeakEntity<Self> = cx.weak_entity();
        let act: floating::Act = Rc::new(move |cancel, _window, cx: &mut App| {
            let _ = weak.update(cx, |s, cx| {
                s.child_stop(cancel);
                cx.notify();
            });
        });
        let weak: WeakEntity<Self> = cx.weak_entity();
        let press: Click = Rc::new(move |press, window, cx: &mut App| {
            let _ = weak.update(cx, |s, cx| s.dock_press(press, window, cx));
        });
        let dock: Option<AnyElement> = request::dock(&c, &self.dialogs, &self.km, Some(&press))
            .or_else(|| self.child_line().map(|(line, mode)| floating::editing(&c, &line, mode, Some(act))));
        let floating = dim(&c, div().child(render_composer(&c, self.composer.read(cx), &self.agent)));
        let body = div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(match self.child_screen() {
                Some((rows, _)) => program_screen(&c, &rows),
                None => dim(&c, transcript_area).into_any_element(),
            })
            .children(dock.map(|d| div().flex().flex_col().flex_shrink(1.0).child(d)))
            .child(div().flex_none().child(floating));

        let weak: WeakEntity<Self> = cx.weak_entity();
        let pick: context::Pick = Rc::new(move |press, window, cx: &mut App| {
            let _ = weak.update(cx, |s, cx| s.context_press(press, window, cx));
        });
        let weak: WeakEntity<Self> = cx.weak_entity();
        let close: quicklook::Close = Rc::new(move |_, cx: &mut App| {
            let _ = weak.update(cx, |s, cx| {
                s.pointer.quick = None;
                cx.notify();
            });
        });
        let quick = self.quick_image().map(|(n, img)| quicklook::view(&c, &img, n, &close));
        let context_menu = self.pointer.menu.as_ref().map(|m| context::view(c.t, &self.menu_items(), m.at, &pick));
        div()
            .track_focus(&self.focus)
            .key_context("window")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .min_h_0()
            // Before the children: a press in the transcript starts its selection afresh, and one elsewhere (the
            // composer) lets go of it. An open menu stays for its own click.
            .capture_any_mouse_down(cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                if ev.button == MouseButton::Left && this.pointer.menu.is_none() {
                    this.clear_pointer(cx);
                }
            }))
            // Cmd+C copies the pointer's selection; with none, the key is the composer's.
            .capture_action(cx.listener(|this, _: &gpui_component::input::Copy, _, cx| {
                if this.copy_selection(cx) {
                    cx.stop_propagation();
                }
            }))
            // Cmd+V with only a picture on the clipboard attaches it; text is the engine's paste.
            .capture_action(cx.listener(|this, _: &gpui_component::input::Paste, window, cx| {
                if this.paste_image(window, cx) {
                    cx.stop_propagation();
                }
            }))
            // Files dropped on the tile are attached.
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, window, cx| {
                this.attach_files(paths.paths().to_vec(), window, cx)
            }))
            .on_action(cx.listener(|this, run: &Run, window, cx| this.on_run(run, window, cx)))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| this.on_key(ev, window, cx)))
            .child(
                div()
                    .key_context(mode)
                    .size_full()
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .child(header)
                    .child(separator(c.t))
                    .child(body),
            )
            .children(quick)
            .children(context_menu)
    }
}

/// A program's screen in the tile: its text rows as the program printed them.
fn program_screen(c: &ViewCtx, rows: &[String]) -> AnyElement {
    let mut screen = mono(c.t)
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .px(px(metrics::PAD))
        .py(px(metrics::PAD))
        .text_color(c.t.secondary);
    for row in rows {
        let line = if row.is_empty() { " ".to_string() } else { row.clone() };
        screen = screen.child(div().flex_none().whitespace_nowrap().child(line));
    }
    dim(c, div().flex().flex_col().flex_1().min_h_0().child(screen)).into_any_element()
}

/// The seconds of a reconnect notice: `connection lost; reconnecting in 2s (Ctrl-C quits)`.
fn retry_secs(text: &str) -> Option<u64> {
    text.strip_prefix("connection lost; reconnecting in ")?.split('s').next()?.parse().ok()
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

mod history;
mod images;
mod open;
mod pointer;

#[cfg(test)]
mod tests;
