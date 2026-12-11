//! The Settings window: one per profile, opened by Cmd+, (Ctrl+Shift+, on Linux) or the App menu's Settings item from
//! a window on that profile, for settings that belong to no session. It reads the profile's `config.toml` and the
//! selected host's data, and writes the config one key group at a time. The panes are drawn by `views/settings`.
pub mod config;
pub mod keys;
pub mod model;
#[cfg(test)]
mod profiles;
#[cfg(test)]
mod tests;

use crate::bridge::HostProxy;
use crate::guard;
use crate::keys::{self as kb, Move, Prim, Run};
use crate::theme::{self, Theme};
use crate::ux;
use crate::ux::Note as UxNote;
use crate::ux::Sentence;
use crate::views::ViewCtx;
use crate::views::memory;
use crate::views::plan::call;
use crate::views::settings::{self as view, Ask, Model, Pane};
use crate::windows;
use crate::zoom;
use gpui::prelude::*;
use gpui::{
    App, Bounds, Context, FocusHandle, Focusable, Global, KeyDownEvent, Render, Task, TitlebarOptions, Window,
    WindowBounds, WindowHandle, WindowOptions, div, size,
};
use keys::Table as Keys;
use model::{Apply, At, Editing, Facts, Launch, Loaded, Msg, Note, Prefs};
use mu_base::config::Configs;
use mu_common::paths::Home;
use mu_front::host::keys::{KEY_ROWS, KeyFacts};
use mu_front::host::mcp::{MCP_SERVERS, McpServers};
use mu_front::host::models::{ROLE_TABLE, RoleTable, SET_TABLE, SetTable};
use mu_front::host::startup::{self, Startup};
use mu_front::host::web::{WEB_STATE, WebState};
use mu_front::keys::Mods;
use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// The pane the window last showed: it opens on it again.
struct LastPane(Pane);

impl Global for LastPane {}

/// Counts the setup flows' changes to a host (a key, a server, a role, memory): the open window reads its facts again.
struct HostChanged(u64);

impl Global for HostChanged {}

/// A setup flow in the main window changed what a host holds.
pub fn host_changed(cx: &mut App) {
    let n = cx.try_global::<HostChanged>().map_or(0, |c| c.0);
    cx.set_global(HostChanged(n + 1));
}

/// The open windows, by profile folder, so that Cmd+, brings a profile's window forward instead of opening a second
/// one for it.
#[derive(Default)]
struct Open(HashMap<PathBuf, WindowHandle<Settings>>);

impl Global for Open {}

const NO_HOST: &str = "No agent is connected, so this host's data cannot be read.";

pub struct Settings {
    theme: Theme,
    pane: Pane,
    /// The open sessions' hosts, with the working directory of the session on each.
    hosts: Vec<(String, HostProxy, PathBuf)>,
    host: usize,
    prefs: Prefs,
    facts: Facts,
    keys: Keys,
    editing: Option<Editing>,
    searching: bool,
    note: Option<Note>,
    launch: Launch,
    apply: Apply,
    /// Counts the host's reads: an answer that comes after the host changed is dropped.
    generation: u64,
    tasks: Vec<Task<()>>,
    focus: FocusHandle,
    /// Keyboard-highlighted control index on non-Keys panes.
    pane_at: usize,
    /// Scroll handle for the active pane.
    pane_scroll: gpui::ScrollHandle,
    /// The profile whose config the window edits.
    home: Home,
    /// The profile's zoom, in percent.
    zoom: u16,
}

impl Focusable for Settings {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Settings {
    fn new(
        pane: Pane,
        hosts: Vec<(String, HostProxy, PathBuf)>,
        launch: Launch,
        apply: Apply,
        cfg: Configs,
        home: Home,
        cx: &mut Context<Self>,
    ) -> Self {
        let local = mu_common::host::name();
        let host = hosts.iter().position(|(name, _, _)| *name == local).unwrap_or(0);
        let mut s = Self {
            theme: Theme::build(palette_index(cfg.gui_theme_source())),
            pane,
            hosts,
            host,
            prefs: Prefs::of(&cfg),
            facts: Facts::default(),
            keys: Keys::new(&cfg.mu.keys),
            editing: None,
            searching: false,
            note: None,
            launch,
            apply,
            generation: 0,
            tasks: Vec::new(),
            focus: cx.focus_handle(),
            pane_at: 0,
            pane_scroll: gpui::ScrollHandle::new(),
            home,
            zoom: cfg.mu.gui.zoom,
        };
        s.read_host(cx);
        cx.observe_global::<HostChanged>(|s, cx| s.read_host(cx)).detach();
        s
    }

    /// Cmd+, on the open window: the hosts and the closures are the app's current ones, and the config and each
    /// host's data are read again, so the panes show what is there now.
    fn reopen(
        &mut self,
        hosts: Vec<(String, HostProxy, PathBuf)>,
        launch: Launch,
        apply: Apply,
        home: Home,
        cx: &mut Context<Self>,
    ) {
        let name = self.hosts.get(self.host).map(|(n, _, _)| n.clone());
        self.host = name.and_then(|n| hosts.iter().position(|(h, _, _)| *h == n)).unwrap_or(0);
        self.hosts = hosts;
        self.launch = launch;
        self.apply = apply;
        self.editing = None;
        self.note = None;
        self.home = home.clone();
        let path_read = guard::spawn(cx.background_executor(), move || Configs::load_in(&home));
        cx.spawn(async move |this, cx| {
            let cfg = path_read.await;
            ux::gone::update(&this, cx, |s, cx| {
                s.prefs = Prefs::of(&cfg);
                s.zoom = cfg.mu.gui.zoom;
                s.keys.apply(&cfg.mu.keys);
                s.read_host(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Reads the selected host's data for the host-data panes, each read as its own call.
    fn read_host(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        self.tasks.clear();
        self.facts = Facts::default();
        let Some((_, host, cwd)) = self.hosts.get(self.host).cloned() else {
            self.facts = Facts {
                keys: none(),
                roles: none(),
                sets: none(),
                web: none(),
                mcp: none(),
                memory: none(),
                startup: none(),
            };
            return cx.notify();
        };
        let h = host.clone();
        self.fetch(cx, async move { call::<(), KeyFacts>(&h, KEY_ROWS, &()).await }, |f, r| f.keys = r);
        let h = host.clone();
        self.fetch(cx, async move { call::<(), RoleTable>(&h, ROLE_TABLE, &()).await }, |f, r| f.roles = r);
        let h = host.clone();
        self.fetch(cx, async move { call::<(), SetTable>(&h, SET_TABLE, &()).await }, |f, r| f.sets = r);
        let h = host.clone();
        self.fetch(cx, async move { call::<(), WebState>(&h, WEB_STATE, &()).await }, |f, r| f.web = r);
        let h = host.clone();
        self.fetch(cx, async move { call::<bool, McpServers>(&h, MCP_SERVERS, &true).await }, |f, r| f.mcp = r);
        let h = host.clone();
        self.fetch(cx, async move { call::<(), Startup>(&h, startup::STARTUP, &()).await }, |f, r| f.startup = r);
        self.fetch(cx, async move { memory::files(&host, &cwd).await }, |f, r| f.memory = r);
    }

    fn fetch<T: 'static>(
        &mut self,
        cx: &mut Context<Self>,
        read: impl Future<Output = Result<T, String>> + 'static,
        put: fn(&mut Facts, Loaded<T>),
    ) {
        let generation = self.generation;
        let task = cx.spawn(async move |this, cx| {
            let answer = read.await;
            ux::gone::update(&this, cx, |s, cx| {
                if s.generation == generation {
                    put(&mut s.facts, Some(answer));
                    s.clamp_pane_at();
                    cx.notify();
                }
            });
        });
        self.tasks.push(task);
    }

    fn path(&self) -> PathBuf {
        self.home.config_path()
    }

    /// The window's title follows the pane, and the key focus stays on the window.
    fn sync_window(&self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            window.focus(&self.focus, cx);
        }
        window.set_window_title(&windows::settings_title(&self.home));
    }

    /// A number is being typed and differs from what is saved.
    fn dirty_edit(&self) -> bool {
        self.editing.as_ref().is_some_and(|e| e.draft != e.field.draft(&self.prefs))
    }

    /// The keyboard highlight stays on a row the pane has: the rows change with the host's facts.
    fn clamp_pane_at(&mut self) {
        if self.pane != Pane::Keys {
            let rows = self.pane_actions().len();
            self.pane_at = self.pane_at.min(rows.saturating_sub(1));
        }
    }

    fn on_msg(&mut self, msg: Msg, window: &mut Window, cx: &mut Context<Self>) {
        // A click elsewhere does not drop a typed number: it is saved with Enter or given up with Esc.
        if self.dirty_edit() && !matches!(&msg, Msg::Begin(f) if self.editing.as_ref().is_some_and(|e| e.field == *f)) {
            self.note = Some(Note {
                at: None,
                note: UxNote::info("Press Enter to save the number you typed, or Esc to discard it."),
            });
            return cx.notify();
        }
        match msg {
            Msg::Pane(p) => {
                self.pane = p;
                self.pane_at = 0;
                self.pane_scroll.set_offset(gpui::point(gpui::px(0.0), gpui::px(0.0)));
                self.editing = None;
                self.note = None;
                self.searching = false;
                cx.set_global(LastPane(p));
            }
            Msg::NextHost => {
                if !self.hosts.is_empty() {
                    self.host = (self.host + 1) % self.hosts.len();
                    self.pane_at = 0;
                    self.read_host(cx);
                }
            }
            Msg::Toggle(sw) => {
                let on = !self.prefs.on(sw);
                self.persist(cx, false, Some(At::Switch(sw)), move |path| config::write_switch(path, sw, on));
            }
            Msg::Begin(field) => {
                if self.editing.as_ref().is_none_or(|e| e.field != field) {
                    self.editing = Some(Editing { field, draft: field.draft(&self.prefs), error: None });
                }
            }
            Msg::Cycle(c) => {
                let word = c.next(self.prefs.word(c));
                self.persist(cx, false, None, move |path| config::write_choice(path, c, word));
            }
            Msg::Theme(name) => self.persist(cx, false, None, move |path| config::write_theme(path, name)),
            Msg::Search => self.searching = true,
            Msg::Open(row) => self.open_row(row, None, cx),
            Msg::OpenAt(row, item) => self.open_row(row, Some(item), cx),
            Msg::Record(row) => {
                if self.keys.selected() == Some(row) {
                    self.keys.start_recording();
                } else {
                    self.keys.select(row);
                }
            }
            Msg::Reset => match self.keys.resettable() {
                Ok(row) => {
                    let (ctx, name) = (row.ctx, row.name);
                    let alert = crate::ux::Alert::new(
                        format!("Reset {} to its default?", name.replace('_', " ")),
                        format!("Removes its binding from config.toml; {} applies again.", row.default),
                        "Reset Binding",
                    );
                    crate::ux::confirm(window, cx, alert, move |this, yes, _, cx| {
                        if let Some(c) = this.keys.reset(ctx, name, yes) {
                            this.persist(cx, false, None, move |path| config::write_keys(path, &c));
                            cx.notify();
                        }
                    });
                }
                Err(why) => self.note = Some(Note { at: None, note: why.into() }),
            },
        }
        cx.notify();
    }

    fn open_row(&mut self, row: model::Row, item: Option<String>, cx: &mut Context<Self>) {
        let host = self.hosts.get(self.host).map(|(name, _, _)| name.clone());
        let launch = self.launch.clone();
        let at = At::Open(row, item.clone());
        let refused = model::open_row(|h, s, item| launch(h, s, item, cx), host.as_deref(), row, item).err();
        self.note = refused.map(|text| Note { at: Some(at), note: UxNote::error(Sentence::new(&text)) });
    }

    /// Writes the config in the background, and reads it again, so the panes show what was written. A refusal is the
    /// note, or the editor's message when `field` (a number being typed) is what was refused.
    fn persist(
        &mut self,
        cx: &mut Context<Self>,
        field: bool,
        at: Option<At>,
        write: impl FnOnce(&Path) -> Result<(), String> + Send + 'static,
    ) {
        let path = self.path();
        let home = self.home.clone();
        cx.spawn(async move |this, cx| {
            let done =
                guard::spawn(cx.background_executor(), move || write(&path).map(|()| Configs::load_in(&home))).await;
            ux::gone::update(&this, cx, |this, cx| {
                match done {
                    Ok(cfg) => {
                        (this.apply)(&cfg, cx);
                        this.prefs = Prefs::of(&cfg);
                        this.zoom = cfg.mu.gui.zoom;
                        this.keys.apply(&cfg.mu.keys);
                        this.editing = None;
                        this.note = Some(Note { at, note: UxNote::info("Saved to config.toml.") });
                    }
                    Err(why) => match this.editing.as_mut().filter(|_| field) {
                        Some(e) => e.error = Some(why),
                        None => this.note = Some(Note { at, note: UxNote::error(Sentence::new(&why)) }),
                    },
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Enter in a number's editor: writes it when the validator takes it, else keeps the editor open with the message.
    fn commit(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.editing.clone() else { return };
        self.persist(cx, true, None, move |path| config::write_field(path, ed.field, &ed.draft));
    }

    fn pane_actions(&self) -> Vec<Msg> {
        let model = Model {
            pane: self.pane,
            hosts: self.hosts.iter().map(|(name, _, _)| name.clone()).collect(),
            host: self.host,
            prefs: &self.prefs,
            facts: &self.facts,
            keys: &self.keys,
            editing: self.editing.as_ref(),
            searching: self.searching,
            note: self.note.as_ref(),
            themes: theme::palette_names(),
            selected: Some(self.pane_at),
            scroll: None,
        };
        view::panes::actions(&model)
    }

    fn scroll_pane(&self, delta_y: f32) {
        let cur = self.pane_scroll.offset();
        let max_y = f32::from(self.pane_scroll.max_offset().y).max(0.0);
        let clamped = (f32::from(cur.y) + delta_y).clamp(-max_y, 0.0);
        self.pane_scroll.set_offset(gpui::point(cur.x, gpui::px(clamped)));
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &ev.keystroke;
        let m = &ks.modifiers;
        let typed = ks.key_char.clone().filter(|_| !m.control && !m.platform);
        if self.pane == Pane::Keys && self.keys.recording() {
            if kb::stroke_is(ks, Prim::Cancel) {
                self.keys.cancel_recording();
            } else {
                match self.keys.record(ks) {
                    Ok(c) => self.persist(cx, false, None, move |path| config::write_keys(path, &c)),
                    Err(why) => self.note = Some(Note { at: None, note: UxNote::error(why) }),
                }
            }
            return cx.notify();
        }
        if self.editing.is_some() {
            return self.edit_key(ks, typed.as_deref(), cx);
        }
        let Some(key) = kb::key_of(ks) else { return };
        // Pane switching: Ctrl+Tab / Ctrl+Shift+Tab, or Cmd/Alt + 1..0.
        let tab = |mods| kb::is_with(&key, Prim::Tab, mods);
        if tab(Mods::CTRL) || tab(Mods::CTRL | Mods::SHIFT) {
            let pos = Pane::ALL.iter().position(|&p| p == self.pane).unwrap_or(0);
            let next = if key.mods.contains(Mods::SHIFT) {
                (pos + Pane::ALL.len() - 1) % Pane::ALL.len()
            } else {
                (pos + 1) % Pane::ALL.len()
            };
            return self.on_msg(Msg::Pane(Pane::ALL[next]), window, cx);
        }
        if key.mods.intersects(Mods::SUPER | Mods::ALT)
            && !key.mods.intersects(Mods::CTRL | Mods::SHIFT)
            && let Some(d) = kb::digit_any(&key)
            && let Some(pane) = Pane::ALL.get((d as usize + 9) % 10)
        {
            return self.on_msg(Msg::Pane(*pane), window, cx);
        }
        let motion = kb::motion(&key, self.pane != Pane::Keys && !self.searching);
        if self.pane != Pane::Keys {
            let actions = self.pane_actions();
            let len = actions.len();
            let step = |pos: usize, by: isize| (pos + Pane::ALL.len()).wrapping_add_signed(by) % Pane::ALL.len();
            let pos = Pane::ALL.iter().position(|&p| p == self.pane).unwrap_or(0);
            if kb::is(&key, Prim::Cancel) {
                window.remove_window();
                return;
            }
            if kb::is(&key, Prim::Tab) {
                if len > 0 {
                    self.pane_at = (self.pane_at + 1) % len;
                    self.scroll_pane(-40.0);
                }
                return cx.notify();
            }
            if kb::is_back_tab(&key) {
                if len > 0 {
                    self.pane_at = (self.pane_at + len - 1) % len;
                    self.scroll_pane(40.0);
                }
                return cx.notify();
            }
            match motion {
                Some(Move::Left) => return self.on_msg(Msg::Pane(Pane::ALL[step(pos, -1)]), window, cx),
                Some(Move::Right) => return self.on_msg(Msg::Pane(Pane::ALL[step(pos, 1)]), window, cx),
                Some(Move::Up) => {
                    self.pane_at = self.pane_at.saturating_sub(1);
                    self.scroll_pane(40.0);
                }
                Some(Move::Down) => {
                    if len > 0 {
                        self.pane_at = (self.pane_at + 1).min(len - 1);
                    }
                    self.scroll_pane(-40.0);
                }
                Some(Move::PageUp | Move::HalfUp) => self.scroll_pane(200.0),
                Some(Move::PageDown | Move::HalfDown) => self.scroll_pane(-200.0),
                Some(Move::Top) => {
                    self.pane_at = 0;
                    self.scroll_pane(1e6);
                }
                Some(Move::Bottom) => {
                    self.pane_at = len.saturating_sub(1);
                    self.scroll_pane(-1e6);
                }
                None if kb::is(&key, Prim::Submit) || kb::is(&key, Prim::Space) => {
                    if let Some(msg) = actions.get(self.pane_at).cloned() {
                        return self.on_msg(msg, window, cx);
                    }
                }
                None => return,
            }
            return cx.notify();
        }
        let jump = |mv: Option<Move>| match mv {
            Some(Move::Up) => Some(-1),
            Some(Move::Down) => Some(1),
            Some(Move::PageUp) => Some(-10),
            Some(Move::PageDown) => Some(10),
            Some(Move::Top) => Some(-1000),
            Some(Move::Bottom) => Some(1000),
            _ => None,
        };
        if self.searching {
            if kb::is(&key, Prim::Cancel) {
                self.searching = false;
                self.keys.set_query("");
            } else if kb::is(&key, Prim::Backspace) {
                self.keys.backspace();
            } else if let Some(by) = jump(motion) {
                self.keys.move_by(by);
            } else if kb::is(&key, Prim::Submit) {
                self.keys.start_recording();
            } else if motion.is_none()
                && let Some(t) = &typed
            {
                self.keys.type_text(t);
            }
        } else if kb::is(&key, Prim::Cancel) {
            window.remove_window();
            return;
        } else if let Some(by) = jump(motion) {
            self.keys.move_by(by);
        } else if kb::is(&key, Prim::Submit) {
            self.keys.start_recording();
        } else if kb::is(&key, Prim::Backspace) || kb::is(&key, Prim::Delete) {
            return self.on_msg(Msg::Reset, window, cx);
        } else if let Some(t) = &typed {
            self.searching = true;
            self.keys.type_text(t);
        }
        cx.notify();
    }

    fn edit_key(&mut self, ks: &gpui::Keystroke, typed: Option<&str>, cx: &mut Context<Self>) {
        let Some(key) = kb::key_of(ks) else { return };
        match kb::text_edit(&key) {
            Some(kb::Text::Paste) => {
                if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text())
                    && let Some(e) = self.editing.as_mut()
                {
                    let clean: String = text.chars().filter(|c| !c.is_control()).collect();
                    e.draft.push_str(&clean);
                }
                return cx.notify();
            }
            Some(kb::Text::KillLine) => {
                if let Some(e) = self.editing.as_mut() {
                    e.draft.clear();
                }
                return cx.notify();
            }
            Some(kb::Text::KillWord) => {
                if let Some(e) = self.editing.as_mut() {
                    let kept = e.draft.trim_end().trim_end_matches(|c: char| !c.is_whitespace()).len();
                    e.draft.truncate(kept);
                }
                return cx.notify();
            }
            None => {}
        }
        if kb::is(&key, Prim::Submit) {
            return self.commit(cx);
        } else if kb::is(&key, Prim::Cancel) {
            self.editing = None;
        } else if kb::is(&key, Prim::Backspace) {
            if let Some(e) = self.editing.as_mut() {
                e.draft.pop();
            }
        } else if let (Some(e), Some(t)) = (self.editing.as_mut(), typed) {
            e.draft.push_str(t);
        }
        cx.notify();
    }
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        zoom::apply(window, self.zoom);
        let t = self.theme.clone();
        let weak = cx.entity().downgrade();
        let ask: Ask = Rc::new(move |msg, window, cx| {
            ux::gone::update(&weak, cx, |s, cx| {
                s.on_msg(msg, window, cx);
                s.sync_window(window, cx);
            });
        });
        let model = Model {
            pane: self.pane,
            hosts: self.hosts.iter().map(|(name, _, _)| name.clone()).collect(),
            host: self.host,
            prefs: &self.prefs,
            facts: &self.facts,
            keys: &self.keys,
            editing: self.editing.as_ref(),
            searching: self.searching,
            note: self.note.as_ref(),
            themes: theme::palette_names(),
            selected: (self.pane != Pane::Keys).then_some(self.pane_at),
            scroll: Some(&self.pane_scroll),
        };
        let c = ViewCtx { t: &t, focused: true, dimmed: false, hints: None };
        let body = view::window(&c, &model, &ask);
        div()
            .key_context("window settings")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|s, ev: &KeyDownEvent, window, cx| {
                s.on_key(ev, window, cx);
                s.sync_window(window, cx);
            }))
            // Close (Cmd+W) closes this window; the app's own Quit goes on to the app.
            .on_action(cx.listener(|_, run: &Run, window, cx| {
                if run.ctx == "window" && run.name == "close_tile" {
                    window.remove_window();
                } else {
                    cx.propagate();
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(t.window)
            .text_color(t.text)
            .child(body)
    }
}

/// Closes `home`'s Settings window when no main window is left on that profile (the last one switched away).
pub fn close_unused(cx: &mut App, home: &Home) {
    if !windows::on_profile(cx, home).is_empty() {
        return;
    }
    let key = home.profile_home();
    if let Some(handle) = cx.default_global::<Open>().0.remove(&key) {
        ux::gone::window(&handle, cx, |_, window, _| window.remove_window());
    }
}

/// Opens `home`'s window on the pane it last showed, or brings the open one forward. `hosts` are the open sessions'
/// hosts.
pub fn open(cx: &mut App, home: Home, hosts: Vec<(String, HostProxy, PathBuf)>, launch: Launch, apply: Apply) {
    // An open window is brought forward and reads the config and the hosts' data again.
    if let Some(handle) = cx.default_global::<Open>().0.get(&home.profile_home()).copied()
        && handle
            .update(cx, |s, window, cx| {
                window.activate_window();
                s.reopen(hosts.clone(), launch.clone(), apply.clone(), home.clone(), cx);
            })
            .is_ok()
    {
        return;
    }
    // The config is read in the background, and the window opens on it.
    let read = guard::spawn(cx.background_executor(), {
        let home = home.clone();
        move || Configs::load_in(&home)
    });
    cx.spawn(async move |cx| {
        let cfg = read.await;
        cx.update(|cx| open_with(cx, home, hosts, launch, apply, cfg));
    })
    .detach();
}

/// A pane's form is `PALETTE_W` wide; the height keeps fifteen rows.
fn min_size(percent: u16) -> gpui::Size<gpui::Pixels> {
    let z = |n| zoom::px_at(percent, n);
    size(z(crate::theme::metrics::PALETTE_W), z(crate::theme::metrics::ROW_H * 15.0))
}

/// The window, opened on `cfg`.
fn open_with(
    cx: &mut App,
    home: Home,
    hosts: Vec<(String, HostProxy, PathBuf)>,
    launch: Launch,
    apply: Apply,
    cfg: Configs,
) {
    let pane = cx.try_global::<LastPane>().map_or(Pane::Accounts, |p| p.0);
    let percent = cfg.mu.gui.zoom;
    let (w, h) = (zoom::px_at(percent, view::WIDTH), zoom::px_at(percent, view::HEIGHT));
    let bounds = Bounds::centered(None, size(w, h), cx);
    let min = min_size(percent);
    let key = home.profile_home();
    let title = windows::settings_title(&home);
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions { title: Some(title.into()), ..Default::default() }),
            window_min_size: Some(min),
            ..Default::default()
        },
        move |window, cx| {
            let view = cx.new(|cx| Settings::new(pane, hosts, launch, apply, cfg, home, cx));
            let focus = view.read(cx).focus.clone();
            window.focus(&focus, cx);
            view
        },
    );
    // gate: allow(swallowed-error) the window system refused any window; the main window, opened the same way, quits on that
    if let Ok(handle) = opened {
        cx.default_global::<Open>().0.insert(key, handle);
    }
}

fn none<T>() -> Loaded<T> {
    Some(Err(NO_HOST.into()))
}

/// The palette named by `[theme] source`, or the first one (as the app's window does).
fn palette_index(source: &str) -> usize {
    theme::palette_names().iter().position(|n| *n == source).unwrap_or(0)
}
