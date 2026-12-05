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
use crate::places::{DraftHost, Places};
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
    ListAlignment, ListState, MouseButton, MouseDownEvent, PathPromptOptions, Render, Subscription, Task, WeakEntity,
    Window, div, list, px,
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
use mu_front::host::models::{MODEL_ROWS, ModelRows, PLAN_TIERS, REFRESH_SOURCE, REFRESH_SOURCES, Tier, plan_tiers};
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
    /// The machine the agent will start on, and the folder on it.
    host: DraftHost,
    dir: PathBuf,
    /// The folder on this machine, kept while the draft is on a remote so that coming back finds it again.
    local_dir: PathBuf,
    /// When a click outside last closed a pop-up, and which: the click on its button that follows is the same
    /// gesture.
    place_closed: Option<(Instant, tile::Open)>,
    /// What the host and folder pop-ups offer: the last poll's remotes and recent folders.
    places: Places,
    /// The pop-up open under its button, and the path typed in "Other Folder…".
    open: Option<tile::Open>,
    typing: Option<String>,
}

/// The commands that give a remote agent the settings its draft showed.
fn settings_commands(start: &AgentStart) -> Vec<Command> {
    let thinking = start.thinking.as_deref().and_then(Thinking::parse).map(Command::SetThinking);
    let mode = start.permissions.as_deref().and_then(PermissionMode::parse).map(Command::SetPermissionMode);
    thinking.into_iter().chain(mode).collect()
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
    /// A draft's first message: the window starts an agent with `start` in `cwd` and attaches the tile to it.
    StartAgent {
        start: AgentStart,
        cwd: PathBuf,
        host: DraftHost,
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
    /// `/remote` and its arguments: the window lists, starts, opens and acts on agents of the remotes.
    Remote(String),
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
    /// The todo overlay shows its checklist (its header folds it).
    todo_open: bool,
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
    /// Scroll handle for the active request dock's document or context card.
    dock_scroll: gpui::ScrollHandle,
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
            todo_open: true,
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
            dock_scroll: gpui::ScrollHandle::new(),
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
        self.draft = Some(Draft {
            settings,
            host: DraftHost::Local,
            dir: self.cwd.clone(),
            local_dir: self.cwd.clone(),
            place_closed: None,
            places: Places::default(),
            open: None,
            typing: None,
        });
        self.refresh_commands(window, cx);
        self.refresh_model_sources(window, cx);
        self.settle(window, cx);
    }

    /// The tile has no agent yet.
    pub fn is_draft(&self) -> bool {
        self.draft.is_some()
    }

    /// The first message of a draft: it shows at once, and an agent starts for it.
    fn start_from_draft(&mut self, input: UserInput, cx: &mut Context<Self>) {
        let Some(draft) = &self.draft else { return };
        let (start, host, cwd) = (draft.settings.start.clone(), draft.host.clone(), draft.dir.clone());
        let (on, before) = match &host {
            DraftHost::Local => (self.host_name.clone(), Vec::new()),
            DraftHost::Remote(name) => (name.clone(), settings_commands(&start)),
        };
        let shown = self.show_sending(&input);
        self.first = Some(First { input, shown: Some(shown), sent: false, before });
        self.conn = Some(ConnState::Starting { host: on });
        cx.emit(SessionEvent::StartAgent { start, cwd, host });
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
            tile::Press::Place(open) => self.toggle_place(open, window, cx),
            tile::Press::Row(n) => self.pick_place(n, window, cx),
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
            self.menu.open = false;
        }
        cx.notify();
    }

    /// Closes the open pop-up and the folder field in it, and gives the keys back to the composer. The pop-up that
    /// was open, if one was.
    fn close_place(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<tile::Open> {
        let d = self.draft.as_mut()?;
        let was = d.open.take();
        if d.typing.take().is_some() {
            self.composer.update(cx, |c, cx| c.focus(window, cx));
        }
        if was.is_some() {
            cx.notify();
        }
        was
    }

    /// A row of the open pop-up: a host (the draft moves there, to the folder an agent last ran in on it), a folder,
    /// or the last row, which asks for one that is not listed.
    fn pick_place(&mut self, n: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = &mut self.draft else { return };
        match d.open {
            Some(tile::Open::Host) => {
                let Some(host) = d.places.hosts().into_iter().nth(n) else { return };
                d.dir = d.places.dir_on(&host, &d.local_dir);
                d.host = host;
                self.close_place(window, cx);
            }
            Some(tile::Open::Folder) => {
                let dirs = d.places.folders(&d.host, &d.dir);
                if let Some(dir) = dirs.get(n) {
                    d.dir = dir.clone();
                    if d.host == DraftHost::Local {
                        d.local_dir = d.dir.clone();
                    }
                    self.close_place(window, cx);
                } else if d.host == DraftHost::Local {
                    self.close_place(window, cx);
                    self.choose_folder(window, cx);
                } else {
                    d.typing = Some(String::new());
                    self.focus.focus(window, cx);
                }
            }
            None => return,
        }
        cx.notify();
    }

    /// The OS folder chooser for a draft on this machine; what it returns is the draft's folder.
    fn choose_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn_in(window, async move |this, cx| match chosen.await {
            Ok(Ok(Some(paths))) => {
                let _ = this.update(cx, |this, cx| {
                    if let (Some(dir), Some(d)) = (paths.into_iter().next(), this.draft.as_mut())
                        && d.host == DraftHost::Local
                    {
                        (d.dir, d.local_dir) = (dir.clone(), dir);
                        cx.notify();
                    }
                });
            }
            Ok(Err(e)) => {
                let _ = this.update(cx, |this, cx| {
                    this.error(&format!("cannot open the folder chooser: {e}"));
                    cx.notify();
                });
            }
            // Cancelled, or the chooser went away.
            Ok(Ok(None)) | Err(_) => {}
        })
        .detach();
    }

    /// A key typed into a draft's folder field: text, Backspace, Return (the draft starts there) or Esc. `false`
    /// when no field is open, so the key is not this field's.
    pub(super) fn place_key(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(text) = self.draft.as_ref().and_then(|d| d.typing.as_ref()) else { return false };
        let mut text = text.clone();
        match key.code {
            KeyCode::Esc => {
                self.close_place(window, cx);
                return true;
            }
            KeyCode::Enter => {
                let typed = text.trim();
                if !typed.is_empty()
                    && let Some(d) = &mut self.draft
                {
                    d.dir = PathBuf::from(typed);
                    self.close_place(window, cx);
                }
                return true;
            }
            KeyCode::Backspace => {
                text.pop();
            }
            KeyCode::Char('u') if key.mods == Mods::CTRL => text.clear(),
            KeyCode::Char(c) if !key.mods.intersects(Mods::CTRL | Mods::ALT | Mods::SUPER) => text.push(c),
            _ => return true,
        }
        if let Some(d) = &mut self.draft {
            d.typing = Some(text);
        }
        cx.notify();
        true
    }

    /// Pasted text goes into the folder field, if one is open: its first line.
    pub(super) fn paste_into_place(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(d) = self.draft.as_mut() else { return false };
        let Some(typed) = d.typing.as_mut() else { return false };
        if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
            typed.push_str(text.lines().next().unwrap_or_default().trim());
            cx.notify();
        }
        true
    }

    /// The remotes and recent folders a draft's pop-ups offer, from the last poll. A draft on a remote the poll no
    /// longer lists goes back to this machine.
    pub fn set_places(&mut self, places: Places, cx: &mut Context<Self>) {
        let Some(d) = &mut self.draft else { return };
        if d.places == places {
            return;
        }
        if let DraftHost::Remote(name) = &d.host
            && !places.hosts().contains(&DraftHost::Remote(name.clone()))
        {
            (d.host, d.dir) = (DraftHost::Local, d.local_dir.clone());
        }
        d.places = places;
        cx.notify();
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
        let before = self.first.as_mut().map(|f| std::mem::take(&mut f.before)).unwrap_or_default();
        for c in before {
            self.send(c);
        }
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
                self.notice(mu_front::commands::BUSY)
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
            ("remote", _) => cx.emit(SessionEvent::Remote(arg.to_string())),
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
            _ if self.agent.running => self.notice(mu_front::commands::BUSY),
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
            Kind::Views | Kind::SwitchLayout | Kind::SaveLayout | Kind::Profile => {}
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

    /// Names the machine the agent runs on, for a tile that attaches to one elsewhere: the header and the
    /// connection's lines say it.
    pub fn set_host_name(&mut self, name: String) {
        self.host_name = name;
    }

    pub fn host_name(&self) -> &str {
        &self.host_name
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
        let item = |label: String, on: bool| PickItem { label, on, selected: on, separator: false };
        let items = match d.open {
            Some(tile::Open::Host) => d
                .places
                .hosts()
                .into_iter()
                .map(|h| match &h {
                    DraftHost::Local => item(self.host_name.clone(), h == d.host),
                    DraftHost::Remote(name) => item(name.clone(), h == d.host),
                })
                .collect(),
            Some(tile::Open::Folder) => {
                let dirs = d.places.folders(&d.host, &d.dir);
                let names = crate::places::folder_names(&dirs, home);
                let last = match d.host {
                    DraftHost::Local => "Choose Folder…",
                    DraftHost::Remote(_) => "Other Folder…",
                };
                let mut rows: Vec<PickItem> =
                    dirs.iter().zip(names).map(|(dir, name)| item(name, *dir == d.dir)).collect();
                rows.push(PickItem { separator: true, ..item(last.into(), false) });
                rows
            }
            None => Vec::new(),
        };
        Some(tile::Place {
            folder: crate::places::folder_name(&d.dir, home),
            host,
            open: d.open,
            items,
            typing: d.typing.clone(),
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

    /// Puts a draft on `host`, in `dir` or, when none is given, where an agent last ran on it (`/remote new`).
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
            (d.host, d.dir, d.places, d.open, d.typing) = (host, dir, places, open, typing);
        }
        cx.notify();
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
        let f = Fold::from(!self.agent.default_fold.expanded());
        self.agent.set_default_fold(f);
    }

    // ------------------------------------------------------------------ what was submitted

    fn on_composer(&mut self, ev: &ComposerEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            ComposerEvent::Submitted(route) => self.submit(route.clone(), window, cx),
            // Esc scrolled up from the end goes back to it; at the end it stops the turn.
            ComposerEvent::Abort => {
                if self.close_place(window, cx).is_none() && !self.jump_to_end() && self.agent.running {
                    self.send(Command::Cancel);
                }
            }
            ComposerEvent::CycleThinking => self.cycle_thinking(window, cx),
            ComposerEvent::PopQueue => {
                self.send(Command::PopQueue);
            }
            ComposerEvent::Key(action) => self.composer_key(action, window, cx),
            ComposerEvent::Error(e) => self.error(e),
            ComposerEvent::Preview(n) => {
                self.pointer.quick = None;
                self.pointer.quick_draft = Some(*n);
                cx.notify();
            }
            ComposerEvent::Chose(chip, value) => self.chose(*chip, value, window, cx),
            ComposerEvent::ModelsWanted => self.load_models(true, window, cx),
        }
        self.settle(window, cx);
    }

    /// Cycles thinking level: on a draft tile updates draft settings directly; on a live agent sends CycleThinking.
    pub(super) fn cycle_thinking(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.draft.is_some() {
            let list = self.composer.read(cx).choices.thinking.clone();
            if list.is_empty() {
                return;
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
        // A chip is the command it stands for (`/switch`, `/thinking`, `/permissions`) and is refused when that
        // command is, as the terminal does: the agent would otherwise queue the switch behind the turn unseen.
        let name = match chip {
            Chip::Model => "switch",
            Chip::Thinking => "thinking",
            Chip::Mode => "permissions",
        };
        if let Some(why) = mu_front::commands::busy_refusal(name, self.agent.running) {
            return self.notice(why);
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
                    self.notice(mu_front::commands::BUSY);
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
    pub(crate) fn composer_text(&self, cx: &App) -> String {
        self.composer.read(cx).text(cx)
    }

    /// How many pictures the composer has attached.
    #[cfg(test)]
    pub(crate) fn composer_images(&self, cx: &App) -> usize {
        self.composer.read(cx).images().len()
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

    /// The composer takes the keys unless a request, connection dock, overlay, cursor or terminal has them.
    pub fn wants_composer(&self) -> bool {
        !self.request_docked()
            && !matches!(self.dialogs.shown, Some(Dock::Connection(_)))
            && self.cursor.is_none()
            && self.agent.pty.is_none()
            && self.child.is_none()
            && !self.pointer.is_active()
            && !self.menu.open
            && !self.draft.as_ref().is_some_and(|d| d.typing.is_some())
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
            // Attaching to this machine takes no time worth a box; to another one it may, and the box says what is
            // happening and can give up.
            let here = mu_common::host::name();
            self.dialogs.shown = self
                .conn
                .clone()
                .filter(|c| !matches!(c, ConnState::Attaching { host, .. } if *host == here))
                .map(Dock::Connection);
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
        } else if self.cursor.is_some() {
            "reply"
        } else if self.agent.pty.is_some() {
            "pty"
        } else {
            "chat"
        }
    }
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

mod events;
mod history;
mod images;
mod input;
mod open;
mod pointer;
mod render;

#[cfg(test)]
mod tests;
