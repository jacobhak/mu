//! The composer: the queue rows above one card that holds the typed text and the session bar. The `/` menu opens
//! above the whole block, so it covers the transcript and never the queue. `ComposerView` owns the text (through
//! the seam in `input.rs`) and mu-front's `Composer`; keys reach it through an interceptor, so they run before the
//! text engine's own bindings. Its events are what the session does with what was typed (`ComposerEvent`).

#[path = "input.rs"]
pub mod input;

use self::input::{Input, TextField};
use super::pr::{self, PrMark};
use super::transcript::picture_file;
use super::{
    Icon, ViewCtx, checkbox, icon, key_hint_inline, popover, prose, row, row_fg, scroll_list, separator, small,
    tabular, ui,
};
use crate::history::Store;
use crate::keys::{self, Prim};
use crate::theme::{Theme, metrics, ty};
use crate::ux::{self, copy, press};
use crate::zoom::{self, pt};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClipboardItem, Context, Div, EventEmitter, FocusHandle, Hsla, Keystroke, ObjectFit, SharedString,
    Subscription, WeakEntity, Window, deferred, div,
};
use gpui_component::input::InputEvent;
use mu_base::events::QueueState;
use mu_base::message::{Image, UserInput};
use mu_base::models::{ANTIGRAVITY_PROVIDER, CLAUDE_CODE_PROVIDER, CODEX_PROVIDER};
use mu_front::agent_view::AgentView;
use mu_front::block::ImageRef;
use mu_front::composer::route::{self, Route, RouteCx};
use mu_front::composer::{Action, Composer, Menu, ghost_after};
use mu_front::host::complete::Entry;
use mu_front::host::models::ModelRows;
use mu_front::host::usage::{AccountLimits, AntigravityGroup, LimitsSource};
use mu_front::keymap::{self, Keymap};
use mu_front::keys::{Key, Mods};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// The `[status]` defaults (`MuStatus`). A level is reached at its percent or its token count, whichever is
/// lower, as the TUI's `context_color` does.
const WARN_PERCENT: f64 = 50.0;
const WARN_TOKENS: u64 = 270_000;
const ERR_PERCENT: f64 = 70.0;
const ERR_TOKENS: u64 = 500_000;
/// How many rows a chip's picker shows before it scrolls.
const PICKER_ROWS: f32 = 12.0;

/// The session bar's chips that open a picker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chip {
    Model,
    Thinking,
    Mode,
}

/// What the chip pickers list: `/model` rows (roles first), `/thinking` levels, `/permissions` modes.
#[derive(Clone, Debug, Default)]
pub struct Choices {
    pub models: Vec<String>,
    /// How many of `models` are roles (`@smol`).
    pub roles: usize,
    pub thinking: Vec<String>,
    pub modes: Vec<String>,
    /// The model takes `persistent`; without it that level is not listed.
    pub persistent: bool,
}

impl Choices {
    /// The levels the model takes.
    pub fn thinking_offered(&self) -> &[String] {
        match self.thinking.split_last() {
            Some((last, rest)) if !self.persistent && last == "persistent" => rest,
            _ => &self.thinking,
        }
    }
    /// The choices the host's completion list holds: the arguments of `/model` (roles, `@name`, first),
    /// `/thinking` and `/permissions`.
    pub fn of(entries: &[Entry]) -> Choices {
        // gate: allow(swallowed-error) a command the host did not list has no arguments to offer: an empty list
        let args = |name: &str| entries.iter().find(|e| e.name == name).map(|e| e.args.clone()).unwrap_or_default();
        let mut models = args("model");
        // Roles first, as `/model` lists them.
        models.sort_by_key(|m| !m.starts_with('@'));
        let roles = models.iter().take_while(|m| m.starts_with('@')).count();
        Choices { models, roles, thinking: args("thinking"), modes: args("permissions"), persistent: false }
    }

    /// The model chip's rows as `/model` lists them: the roles that are set (`@name`), then the models.
    pub fn models_of(rows: &ModelRows) -> (Vec<String>, usize) {
        let mut models: Vec<String> =
            rows.roles.iter().filter(|r| r.value.is_some()).map(|r| format!("@{}", r.name)).collect();
        let roles = models.len();
        models.extend(rows.rows.iter().map(|m| m.id.clone()));
        (models, roles)
    }
}

/// What the composer tells the session.
pub enum ComposerEvent {
    /// Text was submitted (Enter, or Ctrl+Q for a follow-up): a prompt, a `/` command or a `!` line.
    Submitted(Route),
    /// Esc aborts the turn.
    Abort,
    /// The Stop button aborts the running turn directly (even when scrolled up).
    Stop,
    /// An attached picture's tile was clicked: the session shows it (by index into `ComposerView::images`).
    Preview(usize),
    /// Shift+Tab cycles the thinking level.
    CycleThinking,
    /// Shift+Up takes back the last queued message.
    PopQueue,
    /// A key the app handles itself (toggle thinking or tool output, the reply picker, jobs, paste an image...).
    Key(Action),
    /// A paste could not be read (an image path that does not load).
    Error(String),
    /// A value picked from a chip's picker: the model, thinking level or permission mode to change to.
    Chose(Chip, String),
    /// A checkbox of the model picker's visibility list: the host hides or shows the model.
    SetModelExcluded {
        id: String,
        excluded: bool,
    },
    /// The text now starts a `/` command: the session reads the menu's entries if it has not.
    CommandsWanted,
    /// A chip was opened with nothing listed: the session reads its list and opens the picker.
    ChipWanted(Chip),
    /// A chip's picker was opened: the session reads what it has not, and refreshes the models.
    ChipOpened(Chip),
    /// The session bar's PR badge was pressed: the window opens or closes the PR panel.
    PrBadge,
    FocusConnection {
        backwards: bool,
    },
}

/// The composer as the session shows it: the typed text, the commands and choices it completes from, and what
/// the agent is doing. Views read it (`render_composer`); the session changes it through its methods.
pub struct ComposerView {
    composer: Composer,
    /// The app's prompt history, and the version of it this composer holds.
    store: Store,
    seen: u64,
    input: Input,
    commands: Vec<Entry>,
    pub(crate) choices: Choices,
    persistent_models: Vec<String>,
    /// Configured `provider/model[:level]` for each `@role` from the host's model list.
    role_values: std::collections::HashMap<String, String>,
    km: Rc<Keymap>,
    weak: WeakEntity<Self>,
    /// The engine's text as the composer last saw it: a change to anything else was typed (or composed).
    last_text: String,
    /// Paste tokens are in the engine as labelled inline tokens (see `settle`).
    tokens_on: bool,
    placeholder: String,
    /// The host the session is attaching to: the placeholder says so.
    attaching: Option<String>,
    pub(crate) tab_to_connection: bool,
    grown: bool,
    receded: bool,
    observed: bool,
    running: bool,
    has_queue: bool,
    model_chosen: bool,
    editing: Option<&'static str>,
    chip: Option<Chip>,
    pub(crate) pending_chip: Option<Chip>,
    /// The highlighted row of the open chip's picker: the keys move it, Enter chooses it.
    chip_at: usize,
    /// The typed filter query while `Chip::Model` is open.
    chip_query: String,
    /// The models the host keeps out of the picker; `None` when it cannot hide any. Roles are always listed.
    excluded: Option<Vec<String>>,
    /// The model picker lists every model with a checkbox instead of switching.
    managing: bool,
    /// Focus handle for the open chip picker so macOS text input does not leak into `input`.
    chip_focus: FocusHandle,
    /// What each chip shows now (model id, thinking level, mode), which its picker opens on.
    current: [String; 3],
    /// The session's PR, which the bar says after the branch (`views::pr`).
    pr: Option<PrMark>,
    /// The bar is too short for the PR's whole stack: the badge collapses it.
    pr_compact: bool,
    /// How much of the branch name the last frame cut off, for the badge's room.
    branch_cut: Rc<Cell<f32>>,
    _subs: [Subscription; 2],
}

impl EventEmitter<ComposerEvent> for ComposerView {}

impl ComposerView {
    /// The keymap the composer's keys are read with, after Settings changed a key.
    pub fn set_keymap(&mut self, km: Rc<Keymap>) {
        self.km = km;
    }

    /// Keeps the images pasted into the composer in `home`'s profile's blob store.
    pub fn set_blobs(&mut self, home: mu_common::paths::Home) {
        self.composer.set_blobs(home);
    }

    /// The prompt history is the profile's (`history::Store`), shared by every composer of it. `km` is the keymap
    /// the composer's keys are read with: the app's, with the user's `[keys]`.
    pub fn new(km: Rc<Keymap>, t: &Theme, store: Store, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = Input::new(window, cx);
        input::sync_theme(t, cx);
        let mut composer = Composer::with_history(Vec::new(), None);
        composer.hold_images();
        let change = cx.subscribe_in(input.state(), window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::Change) {
                this.on_engine_change(window, cx);
            }
        });
        let weak = cx.weak_entity();
        let interceptor = weak.clone();
        let keys = cx.intercept_keystrokes(move |ev, window, cx| {
            let Some(this) = interceptor.upgrade() else { return };
            if this.update(cx, |this, cx| this.intercept(&ev.keystroke, window, cx)) {
                cx.stop_propagation();
            }
        });
        let placeholder = placeholder(None, None, false, false);
        input.set_placeholder(&placeholder, window, cx);
        Self {
            composer,
            store,
            seen: u64::MAX,
            input,
            commands: vec![],
            choices: Choices::default(),
            persistent_models: Vec::new(),
            role_values: std::collections::HashMap::new(),
            km,
            weak,
            last_text: String::new(),
            tokens_on: false,
            placeholder,
            attaching: None,
            tab_to_connection: false,
            grown: false,
            receded: false,
            observed: false,
            running: false,
            has_queue: false,
            model_chosen: false,
            editing: None,
            chip: None,
            pending_chip: None,
            chip_at: 0,
            chip_query: String::new(),
            excluded: None,
            managing: false,
            chip_focus: cx.focus_handle(),
            current: Default::default(),
            pr: None,
            pr_compact: false,
            branch_cut: Rc::new(Cell::new(0.0)),
            _subs: [change, keys],
        }
    }

    /// The session's PR for the bar's badge (`None` hides it).
    pub fn set_pr(&mut self, pr: Option<PrMark>, cx: &mut Context<Self>) {
        if self.pr != pr {
            self.pr = pr;
            cx.notify();
        }
    }

    /// The badge draws its stack collapsed, whatever the bar's width (a scene draws no frames to measure it by).
    #[cfg(feature = "shots")]
    pub fn set_compact(&mut self, compact: bool) {
        self.pr_compact = compact;
    }

    /// Whether the badge draws its stack collapsed: the bar measured itself too short for the whole of it.
    #[cfg(test)]
    pub fn compact(&self) -> bool {
        self.pr_compact
    }

    /// The completion list of the `/` menu (the host's `completion` call).
    pub fn set_commands(&mut self, commands: Vec<Entry>, window: &mut Window, cx: &mut Context<Self>) {
        self.commands = commands;
        self.edit(window, cx, |c, cmds, f| c.refresh(cmds, f));
    }

    /// The prompts submitted go into the shared history, and a history another composer (or the file's read) has
    /// changed is taken in, unless the history is being browsed.
    fn sync_history(&mut self, cx: &mut Context<Self>) {
        for (text, cwd) in self.composer.take_fresh() {
            self.store.record(&text, &cwd, cx.background_executor());
        }
        if self.composer.browse.is_none()
            && let Some((prompts, version)) = self.store.since(self.seen)
        {
            self.composer.replace_history(prompts);
            self.seen = version;
        }
    }

    /// The completion list's choices. The model list does not come with it (the host has no `/model` argument
    /// list, `set_models` fills it), so it is kept when the new choices have none.
    pub fn set_choices(&mut self, mut choices: Choices) {
        if choices.models.is_empty() {
            choices.models = std::mem::take(&mut self.choices.models);
            choices.roles = self.choices.roles;
        }
        choices.persistent = self.choices.persistent;
        self.choices = choices;
    }

    /// The model chip's rows, from the host's model list.
    pub fn set_models(&mut self, rows: &ModelRows) {
        // The highlight stays on its row, or on the footer, when the list is rebuilt under it.
        let kept = (self.chip == Some(Chip::Model)).then(|| {
            let items = self.items(Chip::Model, 0);
            let footer = self.has_footer(Chip::Model) && self.chip_at >= items.len();
            (footer, items.get(self.chip_at).map(|m| m.label.clone()))
        });
        let (models, roles) = Choices::models_of(rows);
        self.choices.models = models;
        self.choices.roles = roles;
        self.excluded.clone_from(&rows.excluded);
        self.managing &= self.excluded.is_some();
        if let Some((footer, label)) = kept {
            let items = self.items(Chip::Model, 0);
            self.chip_at = if footer {
                items.len()
            } else {
                items.iter().position(|m| Some(&m.label) == label.as_ref()).unwrap_or(self.chip_at.min(items.len()))
            };
        }
        self.persistent_models.clone_from(&rows.persistent);
        self.role_values =
            rows.roles.iter().filter_map(|r| r.value.as_ref().map(|v| (format!("@{}", r.name), v.clone()))).collect();
    }

    /// Drops the menu's entries and the pickers' lists when the tile switches to another host.
    pub fn forget_lists(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.choices = Choices::default();
        self.role_values.clear();
        self.persistent_models.clear();
        self.excluded = None;
        self.managing = false;
        self.chip = None;
        self.pending_chip = None;
        self.chip_query.clear();
        self.set_commands(Vec::new(), window, cx);
    }

    /// The chip whose picker is open.
    pub fn picker(&self) -> Option<Chip> {
        self.chip
    }

    /// Whether `which` has anything to pick from.
    pub fn has_choices(&self, which: Chip) -> bool {
        !self.list(which).is_empty()
    }

    /// The configured `provider/model[:level]` for a `@role`, if the host's model list had one.
    pub fn role_value(&self, role: &str) -> Option<&str> {
        self.role_values.get(role).map(String::as_str)
    }

    pub fn model_takes_persistent(&self, id: &str) -> bool {
        self.persistent_models.iter().any(|m| m == id)
    }

    /// Records the directory each prompt is written to the history with.
    pub fn set_cwd(&mut self, cwd: &std::path::Path) {
        self.composer.set_cwd(cwd);
    }

    /// Takes the composer's state from the agent and the session. `receded`: a request waits, so the composer
    /// takes no keys and looks inactive. `observed_by`: an older agent only allows viewing.
    pub fn sync(
        &mut self,
        agent: &AgentView,
        receded: bool,
        observed_by: Option<&str>,
        attaching: Option<&str>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.running = agent.running;
        self.has_queue = !agent.queued.steer.is_empty() || !agent.queued.follow_up.is_empty();
        self.composer.persistent_thinking = agent.status.persistent;
        self.choices.persistent = agent.status.persistent;
        self.model_chosen = !agent.status.model_id.is_empty();
        self.current = [
            agent.status.model_id.clone(),
            agent.status.thinking.clone(),
            format!("{:?}", agent.status.permissions).to_lowercase(),
        ];
        self.receded = receded;
        self.observed = observed_by.is_some() || agent.observing;
        self.attaching = attaching.map(str::to_string);
        let text = placeholder(observed_by, attaching, receded, self.composer.masked());
        if text != self.placeholder {
            self.input.set_placeholder(&text, window, cx);
            self.placeholder = text;
        }
    }

    /// The field has the keyboard. The session moves the focus off it while a request, the transcript cursor or a
    /// terminal has the keys: the field then takes none.
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.input.focus(window, cx);
    }

    pub fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.input.focused(window, cx)
    }

    pub fn picker_has_focus(&self, window: &Window) -> bool {
        self.chip.is_some() && self.chip_focus.is_focused(window)
    }

    /// The field's focus handle, for a view that redraws when the keyboard moves into or out of it.
    pub fn field_focus(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }

    /// Ctrl+G: the composer fills its tile, or goes back to its own height.
    pub fn toggle_grow(&mut self, cx: &mut Context<Self>) {
        self.grown = !self.grown;
        cx.notify();
    }

    /// An external editor has the prompt: "Editing in <app>…" takes the field's place. `None` gives it back.
    #[cfg(feature = "shots")]
    pub fn set_editing(&mut self, app: Option<&'static str>, cx: &mut Context<Self>) {
        self.editing = app;
        cx.notify();
    }

    /// The chip whose picker is open. The picker opens on the chip's current value.
    pub fn open_chip(&mut self, chip: Option<Chip>, cx: &mut Context<Self>) {
        self.chip = chip;
        self.pending_chip = None;
        self.chip_query.clear();
        self.managing = false;
        self.chip_at = chip.map_or(0, |c| self.current_at(c));
        cx.notify();
    }

    /// The row of the chip's current value, or the first row when it is not listed.
    fn current_at(&self, which: Chip) -> usize {
        self.items(which, 0).iter().position(|m| m.label == self.current[which as usize]).unwrap_or(0)
    }

    /// The values a chip's picker lists.
    fn list(&self, which: Chip) -> &[String] {
        match which {
            Chip::Model => &self.choices.models,
            Chip::Thinking => self.choices.thinking_offered(),
            Chip::Mode => &self.choices.modes,
        }
    }

    /// The rows of a chip's picker as it is now, `at` being the keys' row: the model picker leaves hidden models
    /// out, and its visibility list has every model and no role.
    fn items(&self, which: Chip, at: usize) -> Vec<PickItem> {
        let model = which == Chip::Model;
        let query = if model { self.chip_query.as_str() } else { "" };
        let skip = |i: usize, id: &str| {
            model && if self.managing { i < self.choices.roles } else { i >= self.choices.roles && self.is_hidden(id) }
        };
        chip_items_filtered(&self.choices, which, &self.current[which as usize], query, at, &skip)
    }

    fn is_hidden(&self, id: &str) -> bool {
        self.excluded.as_ref().is_some_and(|e| e.iter().any(|m| m == id))
    }

    /// The hidden models, as last read from the host.
    pub(crate) fn excluded_models(&self) -> Option<&Vec<String>> {
        self.excluded.as_ref()
    }

    /// The model picker has a row under its list, one past the last item: it opens or leaves the visibility list.
    fn has_footer(&self, which: Chip) -> bool {
        which == Chip::Model && self.excluded.is_some()
    }

    /// Swaps the open model picker between picking and the visibility list. The filter is kept.
    pub fn set_managing(&mut self, on: bool, cx: &mut Context<Self>) {
        self.managing = on && self.excluded.is_some();
        self.chip_at = if self.managing { 0 } else { self.current_at(Chip::Model) };
        cx.notify();
    }

    /// The labels the open picker lists.
    #[cfg(test)]
    pub(crate) fn picker_labels(&self) -> Vec<String> {
        self.chip.map_or_else(Vec::new, |c| self.items(c, 0).into_iter().map(|m| m.label).collect())
    }

    /// A row was chosen: the visibility list flips its model, a picker switches to the value.
    fn activate(&mut self, which: Chip, value: String, window: &mut Window, cx: &mut Context<Self>) {
        if which == Chip::Model && self.managing {
            let excluded = !self.is_hidden(&value);
            window.focus(&self.chip_focus, cx);
            cx.emit(ComposerEvent::SetModelExcluded { id: value, excluded });
        } else {
            self.choose(which, value, window, cx);
        }
    }

    /// A key for the open picker: Up and Down (Ctrl+P and Ctrl+N) move the highlight, wrapping; Home and End go to the
    /// ends; Enter chooses; Esc clears a filter first, then closes. Typing narrows `Chip::Model`.
    fn chip_key(&mut self, key: &Key, ks: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(which) = self.chip else { return false };
        let items = self.items(which, 0);
        let footer = self.has_footer(which);
        let n = items.len() + usize::from(footer);
        let at = self.chip_at.min(n.saturating_sub(1));
        let km = self.km.clone();
        let to = if km.hit(&keymap::SELECT_UP, key) {
            (at + n.saturating_sub(1)) % n.max(1)
        } else if km.hit(&keymap::SELECT_DOWN, key) {
            (at + 1) % n.max(1)
        } else if keys::is(key, Prim::Left) || keys::is(key, Prim::Right) {
            let order = [Chip::Model, Chip::Thinking, Chip::Mode];
            let pos = order.iter().position(|&c| c == which).unwrap_or(0);
            let step = if keys::is(key, Prim::Left) { order.len() - 1 } else { 1 };
            self.toggle_chip(order[(pos + step) % order.len()], window, cx);
            return true;
        } else if keys::is(key, Prim::Home) {
            0
        } else if keys::is(key, Prim::End) {
            n.saturating_sub(1)
        } else if km.hit(&keymap::SELECT_CHOOSE, key) {
            if footer && at == items.len() {
                self.set_managing(!self.managing, cx);
            } else if let Some(item) = items.get(at) {
                self.activate(which, item.label.clone(), window, cx);
            } else if which != Chip::Model || self.chip_query.is_empty() {
                self.close_chip(window, cx);
            }
            return true;
        } else if km.hit(&keymap::SELECT_CANCEL, key) {
            if which == Chip::Model && self.managing {
                self.set_managing(false, cx);
            } else if which == Chip::Model && !self.chip_query.is_empty() {
                self.chip_query.clear();
                self.chip_at = self.current_at(Chip::Model);
                cx.notify();
            } else {
                self.close_chip(window, cx);
            }
            return true;
        } else if keys::is(key, Prim::Backspace) && which == Chip::Model {
            if self.chip_query.pop().is_some() {
                self.chip_at = 0;
                cx.notify();
            }
            return true;
        } else {
            if which == Chip::Model
                && !ks.modifiers.control
                && !ks.modifiers.alt
                && !ks.modifiers.platform
                && let Some(text) = ks.key_char.as_deref()
                && !text.is_empty()
                && !text.chars().any(char::is_control)
            {
                self.chip_query.push_str(text);
                self.chip_at = 0;
                cx.notify();
                return true;
            }
            return false;
        };
        self.chip_at = to;
        cx.notify();
        true
    }

    /// Closes the open chip picker and restores focus to the composer field.
    fn close_chip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_chip(None, cx);
        self.input.focus(window, cx);
    }

    /// A click on a chip, or its key: its picker opens, or closes when it is the one open. A chip with nothing listed
    /// asks the session for its list. An open picker takes its own focus so typed filter text never enters the
    /// composer.
    pub fn toggle_chip(&mut self, which: Chip, window: &mut Window, cx: &mut Context<Self>) {
        if self.receded {
            return;
        }
        if !self.has_choices(which) {
            self.pending_chip = Some(which);
            cx.emit(ComposerEvent::ChipWanted(which));
            return;
        }
        let open = self.chip != Some(which);
        self.open_chip(open.then_some(which), cx);
        if open {
            window.focus(&self.chip_focus, cx);
            cx.emit(ComposerEvent::ChipOpened(which));
        } else {
            self.input.focus(window, cx);
        }
    }

    /// A row of a picker was clicked: the choice goes to the session, and the picker closes.
    fn choose(&mut self, which: Chip, value: String, window: &mut Window, cx: &mut Context<Self>) {
        self.chip = None;
        self.chip_query.clear();
        self.input.focus(window, cx);
        cx.emit(ComposerEvent::Chose(which, value));
        cx.notify();
    }

    pub fn set_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.edit(window, cx, |c, cmds, f| {
            c.set_text(text, f);
            c.refresh(cmds, f);
        });
    }

    /// Quotes (the reply picker's) go after the text, and the cursor goes under the first one.
    pub fn quote(&mut self, quotes: &[String], window: &mut Window, cx: &mut Context<Self>) {
        self.edit(window, cx, |c, _, f| c.append_quotes(quotes, f));
    }

    /// Queued messages go back into the field, as Shift+Up does. Refused (and returned) while a key or command is
    /// typed.
    pub fn restore(
        &mut self,
        items: Vec<UserInput>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), Vec<UserInput>> {
        self.edit(window, cx, |c, _, f| c.restore(items, f))
    }

    /// A secret is typed: the field shows bullets and nothing typed leaves the composer.
    pub fn set_masked(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.edit(window, cx, |c, _, f| c.set_masked(on, f));
        let text = placeholder(None, self.attaching.as_deref(), self.receded, on);
        self.input.set_placeholder(&text, window, cx);
        self.placeholder = text;
    }

    /// Attaches an image: the text is left alone, and the image goes with the next submit.
    pub fn attach_image(&mut self, img: Image, window: &mut Window, cx: &mut Context<Self>) {
        self.edit(window, cx, |c, _, f| c.attach_image(img, f));
    }

    /// The attached images, in the order they are sent.
    pub fn images(&self) -> &[Image] {
        self.composer.held_images()
    }

    /// Takes the attached image at `index` off the next submit.
    pub fn remove_image(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.composer.remove_held_image(index) {
            cx.notify();
        }
    }

    /// The field's text, as the engine holds it.
    pub fn text(&self, cx: &App) -> String {
        self.input.text(cx)
    }

    pub fn display_text(&self, cx: &App) -> String {
        self.composer.swap_tokens(&self.text(cx), false)
    }

    /// Saves an unsent draft without submitting it or recording it in history.
    pub fn draft_snapshot(&self, cx: &App) -> UserInput {
        if self.composer.masked() {
            return UserInput::default();
        }
        self.composer.draft_input(&self.text(cx))
    }

    /// A paste: long text becomes a paste token, a paste of image paths attaches the images.
    pub fn paste(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(e) = self.edit(window, cx, |c, cmds, f| c.on_paste(text, cmds, f)) {
            cx.emit(ComposerEvent::Error(e));
        }
    }

    /// Runs one composer operation on the field, then brings the field and the composer back in step.
    fn edit<R>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        op: impl FnOnce(&mut Composer, &[Entry], &mut TextField<'_, '_>) -> R,
    ) -> R {
        self.sync_history(cx);
        let was_command = self.last_text.starts_with('/');
        let Self { input, composer, commands, .. } = self;
        let r = input.with_field(window, cx, |f| op(composer, commands, f));
        self.settle(window, cx);
        if !was_command && self.last_text.starts_with('/') {
            cx.emit(ComposerEvent::CommandsWanted);
        }
        self.sync_history(cx);
        cx.notify();
        r
    }

    /// After an edit: paste tokens get their labels (the engine only has their characters), and the text the
    /// composer last saw is recorded, so the engine's own change event is not taken for typing.
    fn settle(&mut self, window: &mut Window, cx: &mut App) {
        let text = self.input.text(cx);
        let composer = &self.composer;
        let label_of = |c: char| {
            let s = c.to_string();
            let m = composer.swap_tokens(&s, false);
            (m != s).then_some(m)
        };
        let any = text.chars().any(|c| label_of(c).is_some());
        if any || self.tokens_on {
            self.input.relabel(label_of, window, cx);
        }
        self.tokens_on = any;
        if self.last_text != text {
            self.pending_chip = None;
        }
        self.last_text = text;
    }

    /// The engine changed by means other than the composer's keys: typed or composed text (the input method's),
    /// which the engine took itself. The menu and the prediction follow it.
    fn on_engine_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.text(cx);
        if text == self.last_text {
            return;
        }
        let typed = typed_char(&self.last_text, &text);
        // Typing is for the field: a picker left open would be answering keys it no longer takes.
        self.chip = None;
        self.composer.browse = None;
        self.composer.ghost = match (typed, self.composer.ghost.take()) {
            (Some(c), Some(g)) => ghost_after(&keys::char_key(c), &g),
            _ => None,
        };
        self.edit(window, cx, |c, cmds, f| c.refresh(cmds, f));
    }

    /// Keys before the engine sees them. True when the composer took the key (the engine and the keymap's own
    /// bindings do not then run). Typed characters and composing keys are the engine's.
    fn intercept(&mut self, ks: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(key) = keys::key_of(ks) else { return false };
        // The second key of a chord that began elsewhere (`Ctrl+X Left`, `Ctrl+X Enter`) is the keymap's, not the
        // field's: this runs before the keymap does, so it must stand aside while a chord is pending.
        if window.pending_input_keystrokes().is_some() {
            return false;
        }
        if self.receded || self.editing.is_some() || self.composer.masked() {
            return false;
        }
        if self.chip.is_some()
            && (self.chip_focus.is_focused(window) || self.input.focused(window, cx))
            && self.chip_key(&key, ks, window, cx)
        {
            return true;
        }
        if !self.input.focused(window, cx) {
            return false;
        }
        if self.input.composing(window, cx) {
            return false;
        }
        if self.tab_to_connection && (keys::is(&key, Prim::Tab) || keys::is_back_tab(&key)) {
            cx.emit(ComposerEvent::FocusConnection { backwards: keys::is_back_tab(&key) });
            return true;
        }
        if !takes_key(&key) {
            return false;
        }
        // Backspace at the very start of the field takes the last attached picture back, as chat apps do.
        if keys::is(&key, Prim::Backspace)
            && !self.composer.held_images().is_empty()
            && self.input.with_field(window, cx, |f| f.at_start())
        {
            let last = self.composer.held_images().len() - 1;
            self.remove_image(last, cx);
            return true;
        }
        // Alt+Shift+M opens the permission mode chip picker (Alt+M is model, Shift+Tab is thinking).
        if self.km.hit(&keymap::MODE_PICKER, &key) {
            self.toggle_chip(Chip::Mode, window, cx);
            return true;
        }
        // Ctrl+Shift+G grows/shrinks the composer; Ctrl+G stays bound to chat.edit_external.
        if self.km.hit(&keymap::TOGGLE_GROW, &key) {
            self.toggle_grow(cx);
            return true;
        }
        // Let Shift+Up extend text selection in multiline prompts when nothing is queued.
        if self.km.hit(&keymap::POP_QUEUE, &key) && !self.has_queue {
            return false;
        }
        // Ctrl+V is the image paste, but text on the clipboard is pasted as text, as Cmd+V does.
        if self.km.hit(&keymap::PASTE_IMAGE, &key)
            && let Some(text) = cx.read_from_clipboard().and_then(|c| c.text())
        {
            self.paste(&text, window, cx);
            return true;
        }
        let (running, km) = (self.running, self.km.clone());
        let (action, unhandled) = self.edit(window, cx, |c, cmds, f| {
            let action = c.on_key(&key, running, cmds, f, &km);
            (action, f.unhandled)
        });
        // Esc with nothing to abort is not the composer's: the window may use it (closing a panel, say).
        let esc_idle = keys::is_any(&key, Prim::Cancel) && action == Action::None;
        let took = !esc_idle && (!unhandled || action != Action::None);
        // Return on an empty message sends nothing, but the session hears it (a draft's setup checklist takes it).
        if action == Action::None && keys::is(&key, Prim::Submit) && self.text(cx).is_empty() {
            self.submit(UserInput::default(), false, cx);
        }
        self.dispatch(action, cx);
        took
    }

    fn dispatch(&mut self, action: Action, cx: &mut Context<Self>) {
        match action {
            Action::None | Action::Redraw => {}
            Action::Submit(input) => self.submit(input, false, cx),
            Action::QueueFollowUp(input) => self.submit(input, true, cx),
            Action::Abort => cx.emit(ComposerEvent::Abort),
            Action::CycleThinking => cx.emit(ComposerEvent::CycleThinking),
            Action::PopQueue => cx.emit(ComposerEvent::PopQueue),
            other => cx.emit(ComposerEvent::Key(other)),
        }
    }

    fn can_send(&self) -> bool {
        !self.receded
            && !self.observed
            && self.editing.is_none()
            && !self.composer.masked()
            && !self.composer.locked()
            && (!self.last_text.trim().is_empty() || !self.composer.held_images().is_empty())
    }

    fn send_click(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_send() {
            return;
        }
        self.chip = None;
        let (running, km) = (self.running, self.km.clone());
        let submit = Prim::Submit.key();
        let action = self.edit(window, cx, |c, cmds, f| c.on_key(&submit, running, cmds, f, &km));
        self.dispatch(action, cx);
        self.input.focus(window, cx);
    }

    fn submit(&mut self, input: UserInput, follow_up: bool, cx: &mut Context<Self>) {
        let rc = RouteCx { wizard: false, model_chosen: self.model_chosen, running: self.running, follow_up };
        cx.emit(ComposerEvent::Submitted(route::route(input, &rc)));
    }
}

/// Whether the composer decides a key. A typed character is the engine's (the input method takes it), and so is a
/// Command chord (copy, paste, select all): the engine's own bindings handle those, as they do in any text field.
pub fn takes_key(key: &Key) -> bool {
    !keys::is_char(key) || (key.mods.intersects(Mods::CTRL | Mods::ALT) && !key.mods.contains(Mods::SUPER))
}

/// The character typed when `new` is `old` with one char added at its end.
fn typed_char(old: &str, new: &str) -> Option<char> {
    let mut rest = new.strip_prefix(old)?.chars();
    let c = rest.next()?;
    rest.next().is_none().then_some(c)
}

/// The field's placeholder: what the composer is for right now.
// gate: allow(secret-bullets) the flag picks the placeholder's wording; no text passes through it
pub fn placeholder(observed_by: Option<&str>, attaching: Option<&str>, waiting: bool, masked: bool) -> String {
    if masked {
        "Paste the API key".into()
    } else if observed_by.is_some() {
        "Restart the agent to send from here".into()
    } else if let Some(host) = attaching {
        format!("Message mu — attaching to {host}…")
    } else if waiting {
        "Message mu — the agent waits for your answer above".into()
    } else {
        "Message mu — / for commands".into()
    }
}

/// One queued message as its row shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueueRow {
    /// `steer` or `after turn`.
    pub kind: &'static str,
    pub text: String,
    /// The newest row: it shows "shift+↑ edit".
    pub newest: bool,
}

/// The queue's rows: steers first, then the follow-ups, one line each.
pub fn queue_rows(queued: &QueueState) -> Vec<QueueRow> {
    let all: Vec<(&'static str, &UserInput)> =
        queued.steer.iter().map(|i| ("steer", i)).chain(queued.follow_up.iter().map(|i| ("after turn", i))).collect();
    let last = all.len().saturating_sub(1);
    all.into_iter()
        .enumerate()
        .map(|(n, (kind, input))| QueueRow {
            kind,
            text: input.text.split_whitespace().collect::<Vec<_>>().join(" "),
            newest: n == last,
        })
        .collect()
}

/// A picker's row: its label, whether it is the current value, and a hairline above it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickItem {
    pub label: String,
    pub on: bool,
    /// The row the keys are on: Enter chooses it.
    pub selected: bool,
    pub separator: bool,
}

/// The rows of a chip's picker. The model list is `/model`'s (roles first, with a hairline after them). `at` is the
/// row the keys are on.
#[cfg(test)]
pub fn chip_items(choices: &Choices, which: Chip, current: &str, at: usize) -> Vec<PickItem> {
    chip_items_filtered(choices, which, current, "", at, &|_, _| false)
}

/// The rows of a chip's picker, narrowed by whitespace-separated case-insensitive terms in `query` for `Chip::Model`,
/// without the values `skip` (given the index among the choices) leaves out.
pub fn chip_items_filtered(
    choices: &Choices,
    which: Chip,
    current: &str,
    query: &str,
    at: usize,
    skip: &dyn Fn(usize, &str) -> bool,
) -> Vec<PickItem> {
    let list = match which {
        Chip::Model => &choices.models,
        Chip::Thinking => choices.thinking_offered(),
        Chip::Mode => &choices.modes,
    };
    let terms: Vec<String> =
        if which == Chip::Model { query.split_whitespace().map(str::to_lowercase).collect() } else { Vec::new() };
    let mut out = Vec::new();
    let mut saw_role = false;
    let mut separated = false;
    for (i, m) in list.iter().enumerate() {
        if skip(i, m) {
            continue;
        }
        if !terms.is_empty() {
            let lower = m.to_lowercase();
            if !terms.iter().all(|term| lower.contains(term.as_str())) {
                continue;
            }
        }
        let is_role = which == Chip::Model && i < choices.roles;
        let separator = which == Chip::Model && !is_role && saw_role && !separated;
        if is_role {
            saw_role = true;
        }
        if separator {
            separated = true;
        }
        let shown_idx = out.len();
        out.push(PickItem { label: m.clone(), on: m == current, selected: shown_idx == at, separator });
    }
    out
}

/// A context window's size as its label: `1M`, `200k`.
pub fn window_label(size: u32) -> String {
    if size >= 1_000_000 && size % 1_000_000 == 0 {
        format!("{}M", size / 1_000_000)
    } else if size >= 1000 {
        format!("{}k", size / 1000)
    } else {
        size.to_string()
    }
}

/// What the session bar shows, read from the agent.
#[derive(Debug, PartialEq)]
pub struct BarFacts {
    pub timer: Option<String>,
    pub model: String,
    pub thinking: String,
    pub mode: String,
    pub branch: String,
    pub used: u64,
    pub size: u32,
    pub cost: String,
}

/// One quota window: `5h 34% 3h43m`.
#[derive(Debug, PartialEq)]
pub struct UsageFact {
    pub label: String,
    pub percent: i64,
    pub resets: String,
}

/// Time to a window's reset, as the terminal's status line writes it: minutes for the 5h window, hours and days
/// for the rest.
fn reset_text(label: &str, resets_in: Duration) -> String {
    let secs = resets_in.as_secs_f64();
    if label == "5h" {
        let m = (secs / 60.0).round() as u64;
        return if m < 60 {
            format!("{m}m")
        } else if m.is_multiple_of(60) {
            format!("{}h", m / 60)
        } else {
            format!("{}h{}m", m / 60, m % 60)
        };
    }
    let h = (secs / 3600.0).round() as u64;
    if h < 24 {
        format!("{h}h")
    } else if h.is_multiple_of(24) {
        format!("{}d", h / 24)
    } else {
        format!("{}d{}h", h / 24, h % 24)
    }
}

pub fn bar_facts(agent: &AgentView, now: Instant) -> BarFacts {
    let s = &agent.status;
    let (dirty, staged, untracked, branch) = s
        .git
        .as_ref()
        // gate: allow(swallowed-error) a detached head has no branch name to show: an empty string
        .map_or((0, 0, 0, String::new()), |g| (g.dirty, g.staged, g.untracked, g.branch.clone().unwrap_or_default()));
    let counts: String = [(dirty, '*'), (staged, '+'), (untracked, '?')]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, mark)| format!(" {mark}{n}"))
        .collect();
    let sub = agent.subagent_cost;
    BarFacts {
        timer: agent
            .running
            .then(|| agent.turn_started.map(|t| copy::duration(now.saturating_duration_since(t))))
            .flatten(),
        model: if s.model_name.is_empty() { s.model_id.clone() } else { s.model_name.clone() },
        thinking: s.thinking.clone(),
        mode: format!("{:?}", s.permissions).to_lowercase(),
        branch: format!("{branch}{counts}"),
        used: s.context_tokens.unwrap_or(0),
        size: s.context_window,
        cost: if sub > 0.0 {
            format!("${:.2} (+{sub:.2})", s.cost)
        } else if s.cost > 0.0 {
            format!("${:.2}", s.cost)
        } else {
            String::new()
        },
    }
}

fn usage_facts(agent: &AgentView, elapsed: Duration) -> Vec<UsageFact> {
    agent
        .status
        .usage
        .iter()
        .flat_map(|u| &u.windows)
        .map(|w| UsageFact {
            label: w.label.clone(),
            percent: w.used_percent.round() as i64,
            resets: reset_text(&w.label, w.resets_in.saturating_sub(elapsed)),
        })
        .collect()
}

#[derive(Debug, PartialEq)]
pub struct ProviderQuota {
    pub name: String,
    pub facts: Vec<UsageFact>,
    pub focused: bool,
}

fn quota_name(provider: &str, pool: Option<&str>) -> String {
    match (provider, pool) {
        ("anthropic", _) => "Claude",
        (CLAUDE_CODE_PROVIDER, _) => "Claude Code",
        (CODEX_PROVIDER, _) => "Codex",
        ("openai-codex", _) => "Codex (gateway)",
        (ANTIGRAVITY_PROVIDER, Some("gemini")) => "Antigravity Gemini",
        (ANTIGRAVITY_PROVIDER, Some("3p")) => "Antigravity Claude/GPT",
        (ANTIGRAVITY_PROVIDER, _) => "Antigravity",
        ("google-antigravity", _) => "Antigravity (gateway)",
        ("google-gemini-cli", _) => "Gemini CLI",
        ("github-copilot", _) => "Copilot",
        (other, _) => other,
    }
    .to_owned()
}

/// Prefer account-wide windows except for Claude Code, whose live status includes per-model limits.
fn account_quotas(account: &AccountLimits, now: i64) -> BTreeMap<(&str, Option<&str>), Vec<UsageFact>> {
    let antigravity = account.source == LimitsSource::Antigravity;
    let mut pools = BTreeMap::<_, Vec<_>>::new();
    for limit in &account.limits {
        let window = match limit.window_id.as_deref() {
            Some("retry-after") => continue,
            Some("weekly") => "7d",
            Some(id @ ("5h" | "7d" | "1d")) => id,
            _ => limit.window_label.as_deref().unwrap_or(&limit.label),
        };
        let Some(used) = limit.used_fraction.filter(|f| f.is_finite()) else { continue };
        let tier = limit.tier.as_deref();
        let (pool, model) = if antigravity { (tier, None) } else { (None, tier) };
        pools.entry((account.provider.as_str(), pool)).or_default().push((window, model, used, limit.resets_at));
    }
    pools
        .into_iter()
        .map(|(name, windows)| {
            let per_model =
                account.provider == CLAUDE_CODE_PROVIDER || windows.iter().all(|(_, model, ..)| model.is_some());
            let mut facts: Vec<UsageFact> = Vec::new();
            for (window, model, used, resets_at) in windows {
                if model.is_some() && !per_model {
                    continue;
                }
                let label = model.map_or_else(|| window.to_owned(), |m| format!("{window} {m}"));
                if facts.iter().any(|f| f.label == label) {
                    continue;
                }
                let resets = resets_at.map_or_else(String::new, |at| {
                    reset_text(window, Duration::from_millis(at.saturating_sub(now).max(0) as u64))
                });
                facts.push(UsageFact { label, percent: (used * 100.0).round() as i64, resets });
            }
            facts.sort_by_key(|f| f.label != "5h");
            (name, facts)
        })
        .collect()
}

/// The quota the session draws on; `None` with a native key.
fn quota_key(agent: &AgentView) -> Option<(&str, Option<&str>)> {
    let status = &agent.status;
    let key: &str = match &status.usage {
        Some(usage) => &usage.provider,
        None if !status.native => &status.model_id,
        None => return None,
    };
    let (provider, rest) = key.split_once('/').unwrap_or((key, ""));
    let pool = (provider == ANTIGRAVITY_PROVIDER)
        .then(|| AntigravityGroup::from_id(rest).unwrap_or_else(|| AntigravityGroup::of_model(rest)).id());
    Some((provider, pool))
}

/// One row per provider and quota pool. Live pushes can be newer than the profile's last refresh.
pub fn provider_quotas<'a>(
    accounts: &'a [AccountLimits],
    sessions: impl IntoIterator<Item = (&'a AgentView, i64)>,
    focused: Option<&AgentView>,
    now: i64,
) -> Vec<ProviderQuota> {
    let mut freshest = BTreeMap::new();
    for account in accounts {
        for (key, facts) in account_quotas(account, now) {
            if freshest.get(&key).is_none_or(|(at, _)| *at < account.fetched_at) {
                freshest.insert(key, (account.fetched_at, facts));
            }
        }
    }
    for (agent, at) in sessions {
        if agent.status.usage.is_some()
            && let Some(key) = quota_key(agent)
            && freshest.get(&key).is_none_or(|(prior, _)| *prior < at)
        {
            let elapsed = Duration::from_millis(now.saturating_sub(at).max(0) as u64);
            let facts = usage_facts(agent, elapsed);
            if !facts.is_empty() {
                freshest.insert(key, (at, facts));
            }
        }
    }
    let current = focused.and_then(quota_key);
    let mut quotas = freshest
        .into_iter()
        .map(|(key, (_, facts))| ProviderQuota { focused: current == Some(key), name: quota_name(key.0, key.1), facts })
        .collect::<Vec<_>>();
    quotas.sort_by(|a, b| a.name.cmp(&b.name));
    quotas
}

/// The quota windows as the TUI's footer writes them: warn from half used, err from 80%.
pub fn usage_row(t: &Theme, usage: &[UsageFact]) -> Div {
    div().flex().flex_none().whitespace_nowrap().gap(pt(metrics::STACK)).children(usage.iter().map(|u| {
        let level = match u.percent {
            80.. => t.err,
            50.. => t.warn,
            _ => t.secondary,
        };
        tabular(div().flex().gap(pt(metrics::GRID)))
            .child(div().text_color(t.tertiary).child(u.label.clone()))
            .child(div().text_color(level).child(format!("{}%", u.percent)))
            .child(div().text_color(t.tertiary).child(u.resets.clone()))
    }))
}

/// Context share in warn or err once it reaches that level; secondary otherwise.
fn ctx_colour(t: &Theme, used: u64, size: u32) -> Hsla {
    let size = size as f64;
    let share = used as f64 / size * 100.0;
    let reaches = |percent: f64, tokens: u64| share >= percent.min(tokens as f64 / size * 100.0);
    if reaches(ERR_PERCENT, ERR_TOKENS) {
        t.err
    } else if reaches(WARN_PERCENT, WARN_TOKENS) {
        t.warn
    } else {
        t.secondary
    }
}

/// The composer's element tree: queue rows, the input card, and the `/` menu over the block.
pub fn render_composer(c: &ViewCtx, view: &ComposerView, agent: &AgentView) -> AnyElement {
    let t = c.t;
    let rows = queue_rows(&agent.queued);
    let mut block = div()
        .relative()
        .flex()
        .flex_col()
        .w_full()
        .max_w(pt(metrics::PROSE_MAX_W + 2.0 * metrics::PAD))
        .mx_auto()
        .gap(pt(metrics::STACK))
        .p(pt(metrics::PAD));
    if view.grown {
        block = block.flex_1().min_h_0();
    }
    if !rows.is_empty() {
        block = block.child(queue(t, &rows, crate::keys::primary(&view.km, &keymap::POP_QUEUE)));
    }
    block = block.child(input_card(c, view, agent));
    if let Some(m) = &view.composer.menu {
        block = block.child(slash_menu(c, m));
    }
    block.into_any_element()
}

/// One row per queued message. Indented by the card's padding, so the queued text lines up with the typed text.
fn queue(t: &Theme, rows: &[QueueRow], edit_key: String) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(pt(metrics::GRID))
        .px(pt(metrics::PAD))
        .children(rows.iter().map(|q| queue_row(t, q, &edit_key)))
}

fn queue_row(t: &Theme, q: &QueueRow, edit_key: &str) -> Div {
    let mut r = div()
        .flex()
        .items_center()
        .gap(pt(metrics::GRID))
        .child(small(t).flex_none().font_weight(ty::SUBHEADLINE.emphasized).child(capitalised(q.kind)))
        .child(press::truncated("queue-text", ui(t).flex_1().child(q.text.clone()), q.text.clone()));
    if q.newest {
        r = r
            .child(small(t).flex_none().child("Edit"))
            .when(!edit_key.is_empty(), |d| d.child(key_hint_inline(t, edit_key)));
    }
    r
}

fn capitalised(s: &str) -> String {
    let mut it = s.chars();
    // gate: allow(swallowed-error) an empty string has nothing to capitalise
    it.next().map(|f| f.to_uppercase().chain(it).collect()).unwrap_or_default()
}

/// The input card: the field (or the external editor's row) and the session bar. It floats over the transcript
/// (the owner's decision): its own layer, a border, the overlay shadow. The border is the focus ring while it has
/// the keys; while a request waits it recedes.
fn input_card(c: &ViewCtx, view: &ComposerView, agent: &AgentView) -> Div {
    let t = c.t;
    let keys = c.focused && !view.receded && view.editing.is_none();
    let content: AnyElement = match view.editing {
        Some(app) => editing_row(t, app).into_any_element(),
        None => {
            let input_el: AnyElement = if view.grown {
                div()
                    .id("composer-field")
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .h_full()
                    .child(field(view, t))
                    .into_any_element()
            } else {
                div().flex_1().min_w_0().child(field(view, t)).into_any_element()
            };
            div()
                .flex()
                .items_end()
                .gap(pt(metrics::STACK))
                .when(view.grown, |d| d.flex_1().min_h_0())
                .child(input_el)
                .child(send_button(c, view))
                .into_any_element()
        }
    };
    let images = view.composer.held_images();
    div()
        .flex()
        .flex_col()
        .rounded(pt(metrics::CARD_RADIUS))
        .bg(t.raised)
        .border_1()
        .border_color(if keys { t.focus_ring } else { t.border })
        .shadow(t.overlay_shadow())
        .p(pt(metrics::PAD))
        .gap(pt(metrics::STACK))
        .when(view.grown, |d| d.flex_1().min_h_0())
        .children((!images.is_empty()).then(|| attachments(c, view)))
        .child(content)
        .child(session_bar(c, view, agent))
}

/// The attached pictures as a row of tiles above the field. A click opens one (`ComposerEvent::Preview`); the ×
/// on its corner, shown while the pointer is over it, takes it off the next submit.
fn attachments(c: &ViewCtx, view: &ComposerView) -> Div {
    let t = c.t;
    let tile = |n: usize, img: &Image| {
        let group: SharedString = format!("attachment-{n}").into();
        // Only the picture's file is looked up, by its blob reference: no store is read for a size.
        let r = ImageRef { mime: img.mime_type.clone(), bytes: img.bytes, data: img.data.clone(), blob: String::new() };
        let frame = div()
            .flex_none()
            .size(pt(metrics::THUMB))
            .rounded(pt(metrics::RADIUS))
            .overflow_hidden()
            .bg(t.fill)
            .flex()
            .items_center()
            .justify_center();
        let frame = match picture_file(&r) {
            Some(file) => frame.child(gpui::img(file).size_full().object_fit(ObjectFit::Cover)),
            None => frame.child(icon(Icon::Image, ty::TITLE2, t.tertiary)),
        };
        let open = view.weak.clone();
        let drop = view.weak.clone();
        let close = div()
            .absolute()
            .top(pt(3.0))
            .right(pt(3.0))
            .flex()
            .items_center()
            .justify_center()
            .size(pt(metrics::CONTROL_H_SM))
            .rounded(pt(metrics::capsule(metrics::CONTROL_H_SM)))
            .bg(t.raised)
            .border_1()
            .border_color(t.border)
            .invisible()
            .group_hover(group.clone(), |d| d.visible())
            .debug_selector(move || format!("attachment-remove-{n}"))
            .child(icon(Icon::X, ty::SUBHEADLINE, t.label));
        let close = press::tip(
            press::pressable_fill(
                press::item_id("attachment-remove", n),
                close,
                None,
                press::KeyRoute::Nav("Backspace at start of composer"),
                move |_, window, cx| {
                    cx.stop_propagation();
                    ux::gone::update(&drop, cx, |this, cx| {
                        this.remove_image(n, cx);
                        this.input.focus(window, cx);
                    });
                },
            ),
            "Remove image",
        );
        let hint = c.hint(&mu_front::keymap::PREVIEW_ATTACHMENT).map(|h| {
            div()
                .absolute()
                .bottom(pt(3.0))
                .left(pt(3.0))
                .px(pt(metrics::GRID / 2.0))
                .rounded(pt(metrics::RADIUS))
                .bg(t.raised)
                .child(h)
        });
        press::pressable_fill(
            press::item_id("attachment", n),
            div().group(group).relative().flex_none().debug_selector(move || format!("attachment-{n}")),
            None,
            press::KeyRoute::Bind(&mu_front::keymap::PREVIEW_ATTACHMENT),
            move |_, _, cx| {
                ux::gone::update(&open, cx, |_, cx| cx.emit(ComposerEvent::Preview(n)));
            },
        )
        .child(frame)
        .child(close)
        .children(hint)
    };
    div()
        .flex()
        .flex_wrap()
        .gap(pt(metrics::GRID))
        .children(view.composer.held_images().iter().enumerate().map(|(n, img)| tile(n, img)))
}

/// The typed text, drawn by the engine. A paste token is an inline token with its marker as the label. A secret is
/// bullets, drawn here: the engine is not rendered while the composer is masked.
fn field(view: &ComposerView, t: &Theme) -> Div {
    if view.composer.masked() {
        let n = view.last_text.chars().count();
        let shown = if n == 0 { view.placeholder.clone() } else { crate::ux::secret::bullets(n) };
        let colour = if n == 0 { t.secondary } else { t.text };
        return prose(t).flex().flex_col().min_w_0().w_full().child(div().text_color(colour).child(shown));
    }
    let chip_theme = t.clone();
    let weak = view.weak.clone();
    let element = view.input.element(
        view.grown,
        move |label: &str| token_chip(&chip_theme, label),
        move |item: &ClipboardItem, window: &mut Window, cx: &mut App| {
            let Some(text) = item.text() else { return false };
            let weak = weak.clone();
            // Deferred: the paste comes from inside the engine's own update.
            window.defer(cx, move |window, cx| {
                ux::gone::update(&weak, cx, |this, cx| this.paste(&text, window, cx));
            });
            true
        },
    );
    prose(t)
        .flex()
        .flex_col()
        .min_w_0()
        .w_full()
        .when(view.grown, |d| d.flex_1().min_h_0())
        .when(view.receded, |d| d.text_color(t.tertiary))
        .debug_selector(|| "composer-field".into())
        .child(element)
}

/// A paste token in the text: the chip the image attachments use, as the TUI's marker.
fn token_chip(t: &Theme, label: &str) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(pt(metrics::CONTROL_H_SM))
        .px(pt(metrics::GRID))
        .rounded(pt(metrics::capsule(metrics::CONTROL_H_SM)))
        .bg(t.fill)
        .child(small(t).text_color(t.label).child(label.to_string()))
}

/// "Editing in TextEdit…" with a spinner and Cancel, in place of the field while an external editor has the prompt.
fn editing_row(t: &Theme, app: &'static str) -> Div {
    div()
        .flex()
        .items_center()
        .gap(pt(metrics::GRID))
        .min_h(pt(metrics::CONTROL_H))
        .child(icon(Icon::Loader, ty::BODY, t.accent))
        .child(press::truncated(
            "editing-in",
            ui(t).flex_1().text_color(t.secondary).child(format!("Editing in {app}…")),
            format!("Editing in {app}…"),
        ))
}

/// The session bar in small text: activity, model, thinking, mode, branch and git counts on the left; the
/// context share and cost on the right.
pub fn session_bar(c: &ViewCtx, view: &ComposerView, agent: &AgentView) -> Div {
    let t = c.t;
    let f = bar_facts(agent, Instant::now());
    let mut left = div().flex().flex_wrap().items_center().gap_x(pt(metrics::GRID)).gap_y(pt(2.0)).min_w_0();
    if let Some(timer) = f.timer {
        left = left.child(
            tabular(div().flex().flex_none().whitespace_nowrap().items_center().gap(pt(metrics::GRID)))
                .text_color(t.accent)
                .child(icon(Icon::Loader, ty::SUBHEADLINE, t.accent))
                .child(timer),
        );
    }
    let show_mode =
        agent.status.permissions != mu_base::permissions::PermissionMode::default() || view.chip == Some(Chip::Mode);
    let thinking = if f.thinking == "persistent" { "∞".into() } else { f.thinking };
    left = left
        .child(chip(c, view, Chip::Model, f.model))
        .child(chip(c, view, Chip::Thinking, thinking))
        .when(show_mode, |d| d.child(chip(c, view, Chip::Mode, f.mode)))
        .child(
            div()
                .flex()
                .items_center()
                .gap(pt(metrics::GRID))
                .min_w_0()
                .child(icon(Icon::Branch, ty::SUBHEADLINE, t.secondary))
                .child(press::truncated("branch", div().child(f.branch.clone()), f.branch.clone())),
        );
    let mut measure = None;
    if let Some(m) = &view.pr {
        let weak = view.weak.clone();
        let open: pr::Open = Rc::new(move |_, cx| ux::gone::update(&weak, cx, |_, cx| cx.emit(ComposerEvent::PrBadge)));
        left = left.child(pr::bar_badge(t, m, view.pr_compact, Some(open)));
        measure = (m.stack.len() > 1).then(|| m.clone());
        left = left.on_children_prepainted({
            let (cut, branch, ink) = (view.branch_cut.clone(), f.branch.clone(), t.label);
            move |kids, window, _| {
                // The branch is the child before the badge.
                if let Some(b) = kids.len().checked_sub(2).and_then(|i| kids.get(i)) {
                    let natural = super::icon_size(ty::SUBHEADLINE) + metrics::GRID + text_width(window, &branch, ink);
                    cut.set((natural - f32::from(b.size.width) / zoom::factor(window)).max(0.0));
                }
            }
        });
    }
    let size_label = window_label(f.size);
    let right = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(metrics::STACK))
        // As the TUI's footer: the window alone before anything is used, and no cost before any is spent.
        .child(div().flex().flex_none().whitespace_nowrap().map(|d| {
            if f.used == 0 {
                d.child(size_label)
            } else {
                let share = f.used as f64 / f.size as f64 * 100.0;
                d.child(div().text_color(ctx_colour(t, f.used, f.size)).child(format!("{share:.1}%")))
                    .child(format!(" of {size_label}"))
            }
        }))
        .when(!f.cost.is_empty(), |d| d.child(div().flex_none().whitespace_nowrap().child(f.cost)))
        .when(agent.running && !view.observed && !agent.observing, |d| d.child(stop_button(c, view)));
    let mut bar = small(t)
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_x(pt(metrics::STACK))
        .gap_y(pt(2.0))
        .child(left)
        .child(right);
    // A stack is drawn whole while the bar has room for it, and collapsed (`#… › #214 › …`) when its width, measured
    // as the frame lays it out, does not: the room is what lies between the two halves on their line (none when the
    // right half has wrapped below) less what the branch did not give up.
    if let Some(m) = measure {
        let (weak, cut, compact, ink) = (view.weak.clone(), view.branch_cut.clone(), view.pr_compact, t.label);
        bar = bar.on_children_prepainted(move |kids, window, cx| {
            let (Some(l), Some(r)) = (kids.first(), kids.get(1)) else { return };
            let slack = if r.origin.y >= l.origin.y + l.size.height {
                -1.0
            } else {
                f32::from(r.origin.x - (l.origin.x + l.size.width)) / zoom::factor(window) - metrics::STACK - cut.get()
            };
            let saves = pr::collapse_saves(&m, |s| text_width(window, s, ink));
            let next = pr::compact_next(compact, slack, saves);
            if next != compact {
                let weak = weak.clone();
                window.defer(cx, move |_, cx| {
                    ux::gone::update(&weak, cx, |this, cx| {
                        this.pr_compact = next;
                        cx.notify();
                    });
                });
            }
        });
    }
    bar
}

fn send_button(c: &ViewCtx, view: &ComposerView) -> AnyElement {
    let t = c.t;
    let can = view.can_send();
    let circle = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(pt(metrics::CONTROL_H))
        .rounded(pt(metrics::capsule(metrics::CONTROL_H)))
        .bg(if can { t.accent } else { t.fill })
        .debug_selector(|| "composer-send".into())
        .child(icon(Icon::ArrowUp, ty::BODY, if can { t.on_selection } else { t.tertiary }));
    if can {
        let weak = view.weak.clone();
        let label = if view.running { "Steer (Enter)" } else { "Send (Enter)" };
        press::tip(
            press::pressable_fill(
                "composer-send",
                circle,
                None,
                press::KeyRoute::Nav("Return"),
                move |_, window, cx| {
                    ux::gone::update(&weak, cx, |this, cx| this.send_click(window, cx));
                },
            ),
            label,
        )
        .into_any_element()
    } else {
        let reason = if view.observed {
            "Restart the agent to send from here"
        } else if view.receded {
            "Answer the prompt above first"
        } else {
            "Type a message to send"
        };
        press::tip(press::disabled(t, "composer-send", circle), reason).into_any_element()
    }
}

fn stop_button(c: &ViewCtx, view: &ComposerView) -> AnyElement {
    let t = c.t;
    let weak = view.weak.clone();
    let circle = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(pt(metrics::CONTROL_H_SM))
        .rounded(pt(metrics::capsule(metrics::CONTROL_H_SM)))
        .debug_selector(|| "composer-stop".into())
        .child(icon(Icon::CircleStop, ty::BODY, t.err));
    press::tip(
        press::pressable_fill("composer-stop", circle, Some(t.fill), press::KeyRoute::Nav("Esc"), move |_, _, cx| {
            ux::gone::update(&weak, cx, |_, cx| cx.emit(ComposerEvent::Stop));
        }),
        "Stop turn (Esc)",
    )
    .into_any_element()
}

/// The width of `text` in the bar's small text, as the text system shapes it, in points at 100%.
pub(crate) fn text_width(window: &Window, text: &str, ink: Hsla) -> f32 {
    let run = gpui::TextRun {
        len: text.len(),
        font: gpui::font(crate::theme::sans()),
        color: ink,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let z = zoom::factor(window);
    let line = window.text_system().shape_line(
        text.to_string().into(),
        zoom::px_in(window, ty::SUBHEADLINE.size),
        &[run],
        None,
    );
    f32::from(line.width()) / z
}

fn chip(c: &ViewCtx, view: &ComposerView, which: Chip, value: String) -> Div {
    let t = c.t;
    let open = view.chip == Some(which);
    let weak = view.weak.clone();
    let toggle = weak.clone();
    let name = match which {
        Chip::Model => "chip-model",
        Chip::Thinking => "chip-thinking",
        Chip::Mode => "chip-mode",
    };
    let key = match which {
        Chip::Model => press::KeyRoute::Bind(&mu_front::keymap::MODEL_PICKER),
        Chip::Thinking => press::KeyRoute::Bind(&mu_front::keymap::CYCLE_THINKING),
        Chip::Mode => press::KeyRoute::Bind(&mu_front::keymap::MODE_PICKER),
    };
    let button = press::pressable_fill(
        name,
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(pt(if c.hints.is_some() { 4.0 } else { metrics::GRID }))
            .h(pt(metrics::CONTROL_H_SM))
            .px(pt(if c.hints.is_some() { 4.0 } else { metrics::GRID }))
            .rounded(pt(metrics::RADIUS))
            .when(open, |d| d.bg(t.fill))
            .debug_selector(move || name.to_string())
            .child(value)
            .children(c.hint(match which {
                Chip::Model => &mu_front::keymap::MODEL_PICKER,
                Chip::Thinking => &mu_front::keymap::CYCLE_THINKING,
                Chip::Mode => &mu_front::keymap::MODE_PICKER,
            }))
            .child(icon(Icon::ChevronDown, ty::SUBHEADLINE, t.tertiary)),
        Some(t.fill),
        key,
        move |_, window, cx| {
            ux::gone::update(&toggle, cx, |this, cx| this.toggle_chip(which, window, cx));
        },
    );
    // Deferred: it paints after everything else in the window, so no later sibling (a tile divider, the next
    // tile's border) draws over it.
    div().relative().flex_none().child(button).when(open, |d| {
        d.child(deferred(
            div().absolute().bottom_full().left_0().pb(pt(metrics::GRID)).child(picker(t, view, which, weak).occlude()),
        ))
    })
}

/// A chip's picker: a popover of rows, the checkmark on the current value and the highlight on the row the keys are
/// on. A click on a row chooses it, as Enter does. A long list scrolls to keep the highlight in view. The model
/// picker's last row opens its visibility list, where a row is a checkbox.
fn picker(t: &Theme, view: &ComposerView, which: Chip, weak: WeakEntity<ComposerView>) -> Div {
    let managing = which == Chip::Model && view.managing;
    let query = if which == Chip::Model { view.chip_query.as_str() } else { "" };
    let count = view.items(which, 0).len() + usize::from(view.has_footer(which));
    let at = view.chip_at.min(count.saturating_sub(1));
    let items = view.items(which, at);
    let footer = view.has_footer(which).then(|| footer_row(t, view, at == items.len(), weak.clone()));
    let close = weak.clone();
    let selected =
        items.iter().position(|m| m.selected).map(|i| i + items[..=i].iter().filter(|m| m.separator).count());
    let rows = items.iter().enumerate().flat_map(|(i, m)| {
        let sep = m.separator.then(|| div().py(pt(metrics::GRID)).child(separator(t)).into_any_element());
        let fg = |c| row_fg(t, m.selected, true, c);
        let (weak, label) = (weak.clone(), m.label.clone());
        let mark = if managing {
            checkbox(t, !view.is_hidden(&m.label), m.selected).into_any_element()
        } else {
            div()
                .flex_none()
                .size(pt(ty::BODY.line))
                .when(m.on, |d| d.child(icon(Icon::Check, ty::BODY, fg(t.label))))
                .into_any_element()
        };
        let r = press::pressable_fill(
            press::item_id("chip-choice", i),
            row(t, m.selected, true)
                .debug_selector(move || format!("chip-choice-{i}"))
                .child(mark)
                .child(press::truncated("chip-label", div().flex_1().child(m.label.clone()), m.label.clone())),
            None,
            press::KeyRoute::Nav("arrows + Enter + Esc"),
            move |_, window, cx| {
                ux::gone::update(&weak, cx, |this, cx| this.activate(which, label.clone(), window, cx));
            },
        );
        sep.into_iter().chain(std::iter::once(r.into_any_element()))
    });
    let note = |text: &'static str| {
        div().px(pt(metrics::GRID)).py(pt(metrics::GRID)).child(small(t).text_color(t.tertiary).child(text))
    };
    popover(t)
        .track_focus(&view.chip_focus)
        .min_w(pt(metrics::LEFT_BAR_W - 2.0 * metrics::PAD))
        .when(managing, |d| d.w(pt(metrics::LEFT_BAR_W)))
        .on_mouse_down_out(move |_, window, cx| {
            ux::gone::update(&close, cx, |this, cx| this.close_chip(window, cx));
        })
        .when(which == Chip::Model && (!managing || !query.is_empty()), |d| {
            let text = if query.is_empty() { "Type to filter…".to_string() } else { query.to_string() };
            let colour = if query.is_empty() { t.tertiary } else { t.label };
            d.child(
                div()
                    .px(pt(metrics::PAD))
                    .py(pt(metrics::GRID))
                    .border_b_1()
                    .border_color(t.separator)
                    .child(small(t).text_color(colour).child(text)),
            )
        })
        .when(managing, |d| d.child(note("Choose which models the picker lists")))
        .child(if items.is_empty() && which == Chip::Model {
            let why = if !query.is_empty() {
                "No matching models"
            } else if managing {
                "No models to hide"
            } else {
                "All models are hidden"
            };
            div()
                .px(pt(metrics::PAD))
                .py(pt(metrics::PAD))
                .child(small(t).text_color(t.tertiary).child(why))
                .into_any_element()
        } else {
            scroll_list(if managing { "chip-picker-manage" } else { "chip-picker" }, selected)
                .max_h(pt(metrics::ROW_H * PICKER_ROWS))
                .children(rows)
                .into_any_element()
        })
        .when_some(footer, |d, footer| d.child(div().py(pt(metrics::GRID)).child(separator(t))).child(footer))
        .when(managing, |d| d.child(note("Enter shows or hides · Roles are always listed")))
}

/// The row under the model picker's list: "Edit visible models…" with the hidden count, or "Done" with its key.
fn footer_row(
    t: &Theme,
    view: &ComposerView,
    selected: bool,
    weak: WeakEntity<ComposerView>,
) -> impl IntoElement + use<> {
    let managing = view.managing;
    let ink = row_fg(t, selected, true, t.secondary);
    let (name, label, trailing) = if managing {
        ("chip-models-done", "Done", crate::keys::primary(&view.km, &keymap::SELECT_CANCEL))
    } else {
        let hidden = view.choices.models.iter().skip(view.choices.roles).filter(|m| view.is_hidden(m)).count();
        let trailing = if hidden == 0 { String::new() } else { format!("{hidden} hidden") };
        ("chip-models-edit", "Edit visible models…", trailing)
    };
    let lead = div().flex_none().size(pt(ty::BODY.line)).when(managing, |d| d.child(icon(Icon::Check, ty::BODY, ink)));
    press::pressable_fill(
        name,
        row(t, selected, true)
            .debug_selector(move || name.to_string())
            .child(lead)
            .child(div().flex_1().child(label))
            .child(small(t).flex_none().text_color(ink).child(trailing)),
        None,
        press::KeyRoute::Nav("arrows + Enter + Esc"),
        move |_, window, cx| {
            ux::gone::update(&weak, cx, |this, cx| {
                this.set_managing(!managing, cx);
                window.focus(&this.chip_focus, cx);
            });
        },
    )
}

/// The `/` menu: a popover over the whole composer block, so it sits above the queue rows. Commands are `/name`;
/// an argument completes after its command.
fn slash_menu(c: &ViewCtx, m: &Menu) -> Div {
    let t = c.t;
    let rows = m.items.iter().enumerate().map(|(i, item)| {
        let on = i == m.sel;
        let label = match &m.arg {
            None => format!("/{item}"),
            Some(cmd) => format!("/{cmd} {item}"),
        };
        // gate: allow(swallowed-error) an item without a description shows none: an empty string
        let desc = m.descs.get(i).cloned().unwrap_or_default();
        row(t, on, c.focused).gap(pt(metrics::COLUMN)).child(div().flex_none().child(label)).child(press::truncated(
            "slash-desc",
            small(t).flex_1().text_color(row_fg(t, on, c.focused, t.secondary)).child(desc.clone()),
            desc,
        ))
    });
    div().absolute().bottom_full().left(pt(metrics::PAD)).right(pt(metrics::PAD)).pb(pt(metrics::GRID)).child(deferred(
        div()
            .flex()
            .flex_col()
            .p(pt(metrics::GRID))
            .rounded(pt(metrics::concentric(metrics::RADIUS, metrics::GRID)))
            .bg(t.raised)
            .shadow(t.overlay_shadow())
            .occlude()
            .child(scroll_list("slash-menu", Some(m.sel)).max_h(pt(metrics::ROW_H * PICKER_ROWS)).children(rows)),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_base::events::GitInfo;
    use mu_base::permissions::PermissionMode;
    use mu_front::keys::KeyCode;

    fn user(text: &str) -> UserInput {
        UserInput::from(text.to_string())
    }

    #[test]
    fn the_placeholder_says_what_the_composer_waits_for() {
        assert_eq!(placeholder(None, None, false, false), "Message mu — / for commands");
        assert_eq!(placeholder(None, None, true, false), "Message mu — the agent waits for your answer above");
        assert_eq!(placeholder(Some("laptop"), None, false, false), "Restart the agent to send from here");
        assert_eq!(placeholder(None, Some("devbox"), false, false), "Message mu — attaching to devbox…");
        assert_eq!(placeholder(None, None, false, true), "Paste the API key");
    }

    #[test]
    fn the_queue_lists_steers_then_follow_ups_and_marks_the_newest() {
        let q = QueueState { steer: vec![user("also check\nthe mac")], follow_up: vec![user("then open a PR")] };
        let rows = queue_rows(&q);
        assert_eq!(
            rows,
            vec![
                QueueRow { kind: "steer", text: "also check the mac".into(), newest: false },
                QueueRow { kind: "after turn", text: "then open a PR".into(), newest: true },
            ]
        );
        assert!(queue_rows(&QueueState::default()).is_empty());
        assert_eq!(capitalised("after turn"), "After turn");
    }

    #[test]
    fn a_key_the_engine_types_is_not_the_composers() {
        let typed = |c: char, mods| takes_key(&Key::new(KeyCode::Char(c), mods));
        assert!(!typed('a', Mods::NONE) && !typed('A', Mods::SHIFT));
        assert!(!typed('c', Mods::SUPER), "copy stays with the engine");
        assert!(typed('a', Mods::CTRL), "Ctrl-A is the editor's Home");
        assert!(typed('x', Mods::ALT));
        assert!(takes_key(&Key::plain(KeyCode::Enter)) && takes_key(&Key::plain(KeyCode::Tab)));
    }

    #[test]
    fn a_typed_character_is_one_char_appended_at_the_end() {
        assert_eq!(typed_char("ab", "abc"), Some('c'));
        assert_eq!(typed_char("ab", "abcd"), None);
        assert_eq!(typed_char("ab", "xab"), None);
        assert_eq!(typed_char("", "é"), Some('é'));
    }

    #[test]
    fn the_chip_pickers_list_the_choices_with_the_current_one_on() {
        let c = Choices {
            persistent: false,
            models: vec!["@smol".into(), "@fast".into(), "opus-5".into()],
            roles: 2,
            thinking: vec!["off".into(), "high".into()],
            modes: vec!["ask".into()],
        };
        let items = chip_items(&c, Chip::Model, "opus-5", 1);
        assert_eq!(items.iter().map(|i| i.on).collect::<Vec<_>>(), [false, false, true]);
        assert_eq!(items.iter().map(|i| i.selected).collect::<Vec<_>>(), [false, true, false], "the keys' row");
        assert_eq!(
            items.iter().map(|i| i.separator).collect::<Vec<_>>(),
            [false, false, true],
            "a rule above the first model"
        );
        assert!(chip_items(&c, Chip::Thinking, "high", 0)[1].on);
        assert!(!chip_items(&c, Chip::Mode, "ask", 0)[0].separator);
    }

    #[test]
    fn the_model_chip_picker_filters_case_insensitively_by_terms() {
        let c = Choices {
            models: vec![
                "@smol".into(),
                "@fast".into(),
                "antigravity/gemini-4-neon".into(),
                "anthropic/claude-opus-5-5".into(),
            ],
            roles: 2,
            thinking: vec!["low".into(), "high".into(), "persistent".into()],
            modes: vec!["ask".into()],
            persistent: false,
        };
        assert_eq!(chip_items(&c, Chip::Thinking, "high", 0).len(), 2, "persistent is not listed without support");
        let offered = Choices { persistent: true, ..c.clone() };
        assert_eq!(chip_items(&offered, Chip::Thinking, "persistent", 0)[2].label, "persistent");
        let all = |_: usize, _: &str| false;
        let items = chip_items_filtered(&c, Chip::Model, "antigravity/gemini-4-neon", "ANTI neon", 0, &all);
        assert_eq!(items.iter().map(|i| i.label.as_str()).collect::<Vec<_>>(), ["antigravity/gemini-4-neon"]);
        assert!(items[0].on && items[0].selected && !items[0].separator);

        let mixed = chip_items_filtered(&c, Chip::Model, "", "a", 1, &all);
        assert_eq!(
            mixed.iter().map(|i| i.label.as_str()).collect::<Vec<_>>(),
            ["@fast", "antigravity/gemini-4-neon", "anthropic/claude-opus-5-5"]
        );
        assert_eq!(mixed.iter().map(|i| i.separator).collect::<Vec<_>>(), [false, true, false]);
    }

    #[test]
    fn the_session_bar_lists_the_quota_windows_with_their_resets() {
        use mu_base::events::{ProviderUsage, QuotaWindow};
        let mut agent = AgentView::new(true, false);
        assert!(usage_facts(&agent, Duration::ZERO).is_empty(), "no quota, nothing to show");
        let w = |label: &str, used_percent: f64, mins: u64| QuotaWindow {
            label: label.into(),
            used_percent,
            resets_in: Duration::from_secs(mins * 60),
        };
        agent.status.usage = Some(ProviderUsage {
            provider: "anthropic".into(),
            windows: vec![w("5h", 33.6, 223), w("7d", 25.2, 4 * 24 * 60 - 240)],
        });
        let usage = usage_facts(&agent, Duration::ZERO);
        assert_eq!(
            usage.iter().map(|u| (u.label.as_str(), u.percent, u.resets.as_str())).collect::<Vec<_>>(),
            [("5h", 34, "3h43m"), ("7d", 25, "3d20h")]
        );
    }

    const NOW: i64 = 1_798_000_000_000;

    /// `(window id, tier, used fraction, minutes to the reset)`.
    type Reported<'a> = (&'a str, Option<&'a str>, Option<f64>, i64);

    fn account(provider: &str, source: LimitsSource, fetched_at: i64, windows: &[Reported]) -> AccountLimits {
        AccountLimits {
            identity: None,
            source,
            fetched_at,
            provider: provider.into(),
            account_label: None,
            plan: None,
            limits: windows
                .iter()
                .map(|&(window, tier, used_fraction, mins)| mu_front::host::usage::UsageLimit {
                    id: window.into(),
                    label: window.into(),
                    window_id: Some(window.into()),
                    window_label: None,
                    duration_ms: None,
                    resets_at: Some(NOW + mins * 60_000),
                    tier: tier.map(Into::into),
                    model_id: None,
                    shared: None,
                    shared_group: None,
                    used_fraction,
                    status: None,
                })
                .collect(),
        }
    }

    fn summary(quotas: &[ProviderQuota]) -> Vec<(&str, bool, Vec<String>)> {
        quotas
            .iter()
            .map(|q| {
                let facts = q.facts.iter().map(|f| format!("{} {} {}", f.label, f.percent, f.resets)).collect();
                (q.name.as_str(), q.focused, facts)
            })
            .collect()
    }

    #[test]
    fn every_reporting_provider_is_listed_once_with_its_time_windows() {
        use LimitsSource::{Antigravity, Cli, Gateway};
        let accounts = [
            account("openai-codex", Gateway, 1, &[("5h", None, Some(0.9), 60)]),
            account(
                "antigravity",
                Antigravity,
                1,
                &[
                    ("weekly", Some("gemini"), Some(0.25), 2 * 24 * 60),
                    ("5h", Some("gemini"), Some(0.5), 30),
                    ("5h", Some("3p"), Some(0.0), 300),
                ],
            ),
            account(
                "anthropic",
                Gateway,
                1,
                &[
                    ("7d", Some("sonnet"), Some(0.7), 60),
                    ("7d", None, Some(0.2), 24 * 60),
                    ("5h", None, Some(0.336), 223),
                    ("retry-after", None, Some(1.0), 1),
                    ("1d", None, None, 1),
                ],
            ),
            account("claude-code", Cli, 1, &[("weekly", None, Some(0.1), 60), ("weekly", Some("Opus"), Some(0.4), 60)]),
            account("codex", Cli, 2, &[("5h", None, Some(0.1), 60)]),
            account("google-gemini-cli", Gateway, 1, &[("1d", Some("Flash"), Some(0.3), 60)]),
            account("zai", Gateway, 1, &[("primary", None, Some(0.3), 60)]),
        ];
        let listed = |name, facts: &[&str]| (name, false, facts.iter().map(|f| f.to_string()).collect::<Vec<_>>());
        assert_eq!(
            summary(&provider_quotas(&accounts, [], None, NOW)),
            [
                listed("Antigravity Claude/GPT", &["5h 0 5h"]),
                listed("Antigravity Gemini", &["5h 50 30m", "7d 25 2d"]),
                listed("Claude", &["5h 34 3h43m", "7d 20 1d"]),
                listed("Claude Code", &["7d 10 1h", "7d Opus 40 1h"]),
                listed("Codex", &["5h 10 1h"]),
                listed("Codex (gateway)", &["5h 90 1h"]),
                listed("Gemini CLI", &["1d Flash 30 1h"]),
                listed("zai", &["primary 30 1h"]),
            ]
        );
    }

    #[test]
    fn the_focused_provider_is_marked_and_its_live_windows_fill_a_gap() {
        use mu_base::events::{ProviderUsage, QuotaWindow};
        let mut agent = AgentView::new(true, false);
        agent.status.model_id = "antigravity/claude-opus-5-5-high".into();
        let accounts = [account(
            "antigravity",
            LimitsSource::Antigravity,
            1,
            &[("5h", Some("gemini"), Some(0.5), 60), ("5h", Some("3p"), Some(0.1), 60)],
        )];
        let focused = |agent: &AgentView, accounts: &[AccountLimits]| {
            provider_quotas(accounts, [(agent, NOW)], Some(agent), NOW)
                .into_iter()
                .filter(|q| q.focused)
                .map(|q| (q.name, q.facts[0].percent))
                .collect::<Vec<_>>()
        };
        assert_eq!(focused(&agent, &accounts), [("Antigravity Claude/GPT".to_string(), 10)]);
        agent.status.usage = Some(ProviderUsage {
            provider: "antigravity/3p".into(),
            windows: vec![QuotaWindow { label: "5h".into(), used_percent: 30.0, resets_in: Duration::from_secs(60) }],
        });
        assert_eq!(focused(&agent, &accounts), [("Antigravity Claude/GPT".to_string(), 30)]);

        agent.status.model_id = "claude-code/opus".into();
        agent.status.usage = Some(ProviderUsage {
            provider: "claude-code/account".into(),
            windows: vec![QuotaWindow { label: "5h".into(), used_percent: 42.0, resets_in: Duration::from_secs(60) }],
        });
        assert_eq!(focused(&agent, &accounts), [("Claude Code".to_string(), 42)]);
        assert_eq!(provider_quotas(&accounts, [(&agent, NOW)], Some(&agent), NOW).len(), 3);
        let reported = [account("claude-code", LimitsSource::Cli, 1, &[("5h", None, Some(0.6), 60)])];
        assert_eq!(focused(&agent, &reported), [("Claude Code".to_string(), 42)]);
        let later = provider_quotas(&reported, [(&agent, NOW)], None, NOW + 60_000);
        assert_eq!(summary(&later), [("Claude Code", false, vec!["5h 42 0m".to_string()])]);

        agent.status.usage = None;
        agent.status.native = true;
        agent.status.model_id = "anthropic/claude-opus-5-5".into();
        let anthropic = [account("anthropic", LimitsSource::Gateway, 1, &[("5h", None, Some(0.6), 60)])];
        assert!(focused(&agent, &anthropic).is_empty(), "a native key draws on no subscription");
    }

    #[test]
    fn the_model_chip_lists_the_set_roles_then_the_models() {
        use mu_base::roles;
        use mu_front::host::models::{ModelKind, ModelRow};
        let mut set = roles::unsaved("fast");
        set.value = Some("a/b".into());
        let rows = ModelRows {
            excluded: None,
            persistent: Vec::new(),
            roles: vec![set, roles::unsaved("slow")],
            rows: vec![ModelRow { id: "a/b".into(), kind: ModelKind::Listed }],
            error: None,
        };
        let (models, roles) = Choices::models_of(&rows);
        assert_eq!((models, roles), (vec!["@fast".to_string(), "a/b".to_string()], 1), "unset roles are left out");
    }

    #[test]
    fn the_session_bar_reads_the_agent_and_formats_the_counts() {
        let mut agent = AgentView::new(true, false);
        agent.status.model_name = "Haiku 5.5".into();
        agent.status.context_window = 1_000_000;
        agent.status.context_tokens = Some(410_000);
        agent.status.cost = 3.1;
        agent.status.permissions = PermissionMode::Ask;
        agent.status.git =
            Some(GitInfo { branch: Some("gui-design".into()), dirty: 2, staged: 0, untracked: 1, ahead: 0, behind: 0 });
        let f = bar_facts(&agent, Instant::now());
        assert_eq!(f.model, "Haiku 5.5");
        assert_eq!(f.mode, "ask");
        assert_eq!(f.branch, "gui-design *2 ?1");
        assert_eq!((f.used, f.size, f.cost.as_str()), (410_000, 1_000_000, "$3.10"));
        assert_eq!(f.timer, None, "no timer while idle");
        assert_eq!(window_label(1_000_000), "1M");
        assert_eq!(window_label(200_000), "200k");

        agent.status.subscription = true;
        assert_eq!(bar_facts(&agent, Instant::now()).cost, "$3.10", "GUI keeps the dollar label for subscriptions");
        agent.subagent_cost = 0.25;
        assert_eq!(bar_facts(&agent, Instant::now()).cost, "$3.10 (+0.25)");
        agent.status.cost = 0.0;
        assert_eq!(bar_facts(&agent, Instant::now()).cost, "$0.00 (+0.25)");
        agent.subagent_cost = 0.0;
        assert!(bar_facts(&agent, Instant::now()).cost.is_empty());
    }

    #[test]
    fn the_context_level_turns_warn_and_err_as_the_status_defaults_say() {
        let t = Theme::build(0);
        assert_eq!(ctx_colour(&t, 100_000, 1_000_000), t.secondary);
        assert_eq!(ctx_colour(&t, 300_000, 1_000_000), t.warn, "270k tokens is the warn level");
        assert_eq!(ctx_colour(&t, 600_000, 1_000_000), t.err, "500k tokens is the err level");
    }
}

/// The keys and the engine together, in a window: typed text goes to the engine, the composer's keys go through
/// `Composer::on_key`, and Enter submits.
#[cfg(all(test, feature = "shots"))]
mod headless {
    use super::*;
    use gpui::{Entity, Render, TestAppContext};
    use std::cell::RefCell;

    struct Host {
        view: Entity<ComposerView>,
        agent: AgentView,
        t: Theme,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            render_composer(
                &ViewCtx { t: &self.t, focused: true, dimmed: false, hints: None },
                self.view.read(cx),
                &self.agent,
            )
        }
    }

    #[gpui::test]
    fn keys_and_text_reach_the_composer(cx: &mut TestAppContext) {
        let t = Theme::build(0);
        let host_theme = t.clone();
        let (host, cx) = cx.add_window_view(|window, cx| {
            let view =
                cx.new(|cx| ComposerView::new(Rc::new(Keymap::defaults()), &host_theme, Store::new(None), window, cx));
            let mut agent = AgentView::new(true, false);
            agent.status.model_id = "anthropic/haiku-5.5".into();
            Host { view, agent, t: host_theme }
        });
        let view = host.read_with(cx, |h, _| h.view.clone());
        let submitted = Rc::new(RefCell::new(Vec::new()));
        let sink = submitted.clone();
        let _sub = cx.update(|_, cx| {
            cx.subscribe(&view, move |_, ev: &ComposerEvent, _| {
                if let ComposerEvent::Submitted(Route::Send { input, .. }) = ev {
                    sink.borrow_mut().push(input.text.clone());
                }
            })
        });
        cx.update(|window, cx| {
            host.update(cx, |h, cx| h.view.update(cx, |v, cx| v.sync(&h.agent, false, None, None, window, cx)));
            let input = view.read(cx).input.state().clone();
            input.update(cx, |s, cx| s.focus(window, cx));
        });
        cx.run_until_parked();

        cx.simulate_input("bc");
        cx.run_until_parked();
        view.read_with(cx, |v, cx| assert_eq!(v.text(cx), "bc"));

        cx.simulate_keystrokes("ctrl-a");
        cx.simulate_input("a");
        cx.run_until_parked();
        // Ctrl-A is Home: the typed text goes before what is there.
        view.read_with(cx, |v, cx| assert_eq!(v.text(cx), "abc"));

        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        view.read_with(cx, |v, cx| assert_eq!(v.text(cx), ""));
        assert_eq!(*submitted.borrow(), ["abc".to_string()]);
    }

    #[gpui::test]
    fn send_and_stop_buttons_submit_steer_and_stop_in_layout(cx: &mut TestAppContext) {
        let t = Theme::build(0);
        let host_theme = t.clone();
        let (host, cx) = cx.add_window_view(|window, cx| {
            let view =
                cx.new(|cx| ComposerView::new(Rc::new(Keymap::defaults()), &host_theme, Store::new(None), window, cx));
            let mut agent = AgentView::new(true, false);
            agent.status.model_id = "anthropic/haiku-5.5".into();
            Host { view, agent, t: host_theme }
        });
        let view = host.read_with(cx, |h, _| h.view.clone());
        let submitted = Rc::new(RefCell::new(Vec::new()));
        let stopped = Rc::new(Cell::new(0usize));
        let (sub_sink, stop_sink) = (submitted.clone(), stopped.clone());
        let _sub = cx.update(|_, cx| {
            cx.subscribe(&view, move |_, ev: &ComposerEvent, _| match ev {
                ComposerEvent::Submitted(Route::Send { input, delivery, .. }) => {
                    sub_sink.borrow_mut().push((input.text.clone(), *delivery));
                }
                ComposerEvent::Stop => stop_sink.set(stop_sink.get() + 1),
                _ => {}
            })
        });
        cx.update(|window, cx| {
            host.update(cx, |h, cx| h.view.update(cx, |v, cx| v.sync(&h.agent, false, None, None, window, cx)));
            let input = view.read(cx).input.state().clone();
            input.update(cx, |s, cx| s.focus(window, cx));
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));

        // Empty idle composer: Send sits to the right of the field and is disabled; Stop is absent.
        let field = cx.debug_bounds("composer-field").expect("composer-field");
        let send = cx.debug_bounds("composer-send").expect("composer-send");
        assert!(send.origin.x >= field.right(), "send button sits to the right of the field");
        assert!(cx.debug_bounds("composer-stop").is_none(), "no stop button while idle");

        cx.simulate_mouse_down(send.center(), gpui::MouseButton::Left, gpui::Modifiers::none());
        cx.simulate_mouse_up(send.center(), gpui::MouseButton::Left, gpui::Modifiers::none());
        cx.run_until_parked();
        assert!(submitted.borrow().is_empty(), "disabled send button does not submit");

        // Typing enables Send; clicking submits and clears the field.
        cx.simulate_input("hello");
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let send = cx.debug_bounds("composer-send").expect("composer-send");
        cx.simulate_mouse_down(send.center(), gpui::MouseButton::Left, gpui::Modifiers::none());
        cx.simulate_mouse_up(send.center(), gpui::MouseButton::Left, gpui::Modifiers::none());
        cx.run_until_parked();
        view.read_with(cx, |v, cx| assert_eq!(v.text(cx), ""));
        assert_eq!(*submitted.borrow(), [("hello".to_string(), route::Delivery::Prompt)]);

        // While running: Stop appears below the field in the session bar, and Send steers when text is typed.
        cx.update(|window, cx| {
            host.update(cx, |h, cx| {
                h.agent.running = true;
                h.view.update(cx, |v, cx| v.sync(&h.agent, false, None, None, window, cx));
                cx.notify();
            });
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let field = cx.debug_bounds("composer-field").expect("composer-field");
        let stop = cx.debug_bounds("composer-stop").expect("composer-stop");
        assert!(stop.origin.y >= field.bottom(), "stop button sits below the field in the session bar");

        cx.simulate_mouse_down(stop.center(), gpui::MouseButton::Left, gpui::Modifiers::none());
        cx.simulate_mouse_up(stop.center(), gpui::MouseButton::Left, gpui::Modifiers::none());
        cx.run_until_parked();
        assert_eq!(stopped.get(), 1, "clicking stop emits ComposerEvent::Stop");

        cx.simulate_input("steer");
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let send = cx.debug_bounds("composer-send").expect("composer-send");
        cx.simulate_mouse_down(send.center(), gpui::MouseButton::Left, gpui::Modifiers::none());
        cx.simulate_mouse_up(send.center(), gpui::MouseButton::Left, gpui::Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            *submitted.borrow(),
            [("hello".to_string(), route::Delivery::Prompt), ("steer".to_string(), route::Delivery::Steer),]
        );

        // Watch-only observer (`agent.observing`): Stop is hidden and Send is disabled.
        cx.simulate_input("blocked");
        cx.update(|window, cx| {
            host.update(cx, |h, cx| {
                h.agent.observing = true;
                h.view.update(cx, |v, cx| v.sync(&h.agent, false, None, None, window, cx));
                cx.notify();
            });
        });
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(cx.debug_bounds("composer-stop").is_none(), "no stop button for an observer");
        let send = cx.debug_bounds("composer-send").expect("composer-send");
        cx.simulate_mouse_down(send.center(), gpui::MouseButton::Left, gpui::Modifiers::none());
        cx.simulate_mouse_up(send.center(), gpui::MouseButton::Left, gpui::Modifiers::none());
        cx.run_until_parked();
        assert_eq!(submitted.borrow().len(), 2, "observer send button does not submit");
    }
}
