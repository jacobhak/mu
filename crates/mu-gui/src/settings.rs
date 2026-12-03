//! The Settings window (gui-wireframes 7f): a second window, opened by Cmd+, (Ctrl+Shift+, on Linux) or the App
//! menu's Settings item, for settings that belong to no session. It reads the client's `config.toml` and the
//! selected host's data, and writes the config one key group at a time. The panes are drawn by `views/settings`.
pub mod config;
pub mod keys;
pub mod model;
#[cfg(test)]
mod tests;

use crate::bridge::HostProxy;
use crate::guard;
use crate::keys::Run;
use crate::theme::{self, Theme};
use crate::views::ViewCtx;
use crate::views::memory;
use crate::views::plan::call;
use crate::views::settings::{self as view, Ask, Model, Pane};
use gpui::prelude::*;
use gpui::{
    App, Bounds, Context, FocusHandle, Focusable, Global, KeyDownEvent, Render, Task, TitlebarOptions, Window,
    WindowBounds, WindowHandle, WindowOptions, div, px, size,
};
use keys::Table as Keys;
use model::{Apply, At, Editing, Facts, Launch, Loaded, Msg, Note, Prefs};
use mu_base::config::Configs;
use mu_common::paths;
use mu_front::host::keys::{KEY_ROWS, KeyFacts};
use mu_front::host::mcp::{MCP_SERVERS, McpServers};
use mu_front::host::models::{ROLE_TABLE, RoleTable, SET_TABLE, SetTable};
use mu_front::host::startup::{self, Startup};
use mu_front::host::web::{WEB_STATE, WebState};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// The pane the window last showed: it opens on it again.
struct LastPane(Pane);

impl Global for LastPane {}

/// The open window, so that Cmd+, brings it forward instead of opening a second one.
struct Open(WindowHandle<Settings>);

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
        };
        s.read_host(cx);
        s
    }

    /// Cmd+, on the open window: the hosts and the closures are the app's current ones, and the config and each
    /// host's data are read again, so the panes show what is there now.
    fn reopen(
        &mut self,
        hosts: Vec<(String, HostProxy, PathBuf)>,
        launch: Launch,
        apply: Apply,
        cx: &mut Context<Self>,
    ) {
        let name = self.hosts.get(self.host).map(|(n, _, _)| n.clone());
        self.host = name.and_then(|n| hosts.iter().position(|(h, _, _)| *h == n)).unwrap_or(0);
        self.hosts = hosts;
        self.launch = launch;
        self.apply = apply;
        self.editing = None;
        self.note = None;
        let path_read = guard::spawn(cx.background_executor(), Configs::load);
        cx.spawn(async move |this, cx| {
            let cfg = path_read.await;
            let _ = this.update(cx, |s, cx| {
                s.prefs = Prefs::of(&cfg);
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
            let _ = this.update(cx, |s, cx| {
                if s.generation == generation {
                    put(&mut s.facts, Some(answer));
                    cx.notify();
                }
            });
        });
        self.tasks.push(task);
    }

    fn path(&self) -> PathBuf {
        paths::config_path()
    }

    fn on_msg(&mut self, msg: Msg, cx: &mut Context<Self>) {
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
                    self.read_host(cx);
                }
            }
            Msg::Toggle(sw) => {
                let on = !self.prefs.on(sw);
                self.persist(cx, false, Some(At::Switch(sw)), move |path| config::write_switch(path, sw, on));
            }
            Msg::Begin(field) => {
                self.editing = Some(Editing { field, draft: field.draft(&self.prefs), error: None });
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
                self.keys.select(row);
                self.keys.start_recording();
            }
            Msg::Reset => {
                if let Some(c) = self.keys.reset() {
                    self.persist(cx, false, None, move |path| config::write_keys(path, &c));
                }
            }
        }
        cx.notify();
    }

    fn open_row(&mut self, row: model::Row, item: Option<String>, cx: &mut Context<Self>) {
        let host = self.hosts.get(self.host).map(|(name, _, _)| name.clone());
        let launch = self.launch.clone();
        let at = At::Open(row, item.clone());
        let refused = model::open_row(|h, s, item| launch(h, s, item, cx), host.as_deref(), row, item).err();
        self.note = refused.map(|text| Note { at: Some(at), text });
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
        cx.spawn(async move |this, cx| {
            let done = guard::spawn(cx.background_executor(), move || write(&path).map(|()| Configs::load())).await;
            let _ = this.update(cx, |this, cx| {
                match done {
                    Ok(cfg) => {
                        (this.apply)(&cfg, cx);
                        this.prefs = Prefs::of(&cfg);
                        this.keys.apply(&cfg.mu.keys);
                        this.editing = None;
                        this.note = Some(Note { at, text: "Saved to config.toml.".into() });
                    }
                    Err(why) => match this.editing.as_mut().filter(|_| field) {
                        Some(e) => e.error = Some(why),
                        None => this.note = Some(Note { at, text: why }),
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
            if ks.key == "escape" {
                self.keys.cancel_recording();
            } else {
                match self.keys.record(ks) {
                    Ok(c) => self.persist(cx, false, None, move |path| config::write_keys(path, &c)),
                    Err(why) => self.note = Some(Note { at: None, text: why }),
                }
            }
            return cx.notify();
        }
        if self.editing.is_some() {
            return self.edit_key(ks, typed.as_deref(), cx);
        }
        // Pane switching: Ctrl+Tab / Ctrl+Shift+Tab, or Cmd/Alt + 1..0.
        if ks.key == "tab" && m.control && !m.alt && !m.platform {
            let pos = Pane::ALL.iter().position(|&p| p == self.pane).unwrap_or(0);
            let next =
                if m.shift { (pos + Pane::ALL.len() - 1) % Pane::ALL.len() } else { (pos + 1) % Pane::ALL.len() };
            return self.on_msg(Msg::Pane(Pane::ALL[next]), cx);
        }
        if (m.platform || m.alt) && !m.control && !m.shift {
            let idx = match ks.key.as_str() {
                "1" => Some(0),
                "2" => Some(1),
                "3" => Some(2),
                "4" => Some(3),
                "5" => Some(4),
                "6" => Some(5),
                "7" => Some(6),
                "8" => Some(7),
                "9" => Some(8),
                "0" => Some(9),
                _ => None,
            };
            if let Some(i) = idx {
                return self.on_msg(Msg::Pane(Pane::ALL[i]), cx);
            }
        }
        if self.pane != Pane::Keys {
            let plain = !m.control && !m.alt && !m.platform && !m.shift;
            let ctrl = m.control && !m.alt && !m.platform && !m.shift;
            let actions = self.pane_actions();
            let len = actions.len();
            match ks.key.as_str() {
                "escape" if plain => {
                    window.remove_window();
                    return;
                }
                "left" | "h" if plain => {
                    let pos = Pane::ALL.iter().position(|&p| p == self.pane).unwrap_or(0);
                    let prev = (pos + Pane::ALL.len() - 1) % Pane::ALL.len();
                    return self.on_msg(Msg::Pane(Pane::ALL[prev]), cx);
                }
                "right" | "l" if plain => {
                    let pos = Pane::ALL.iter().position(|&p| p == self.pane).unwrap_or(0);
                    let next = (pos + 1) % Pane::ALL.len();
                    return self.on_msg(Msg::Pane(Pane::ALL[next]), cx);
                }
                "up" | "k" if plain => {
                    self.pane_at = self.pane_at.saturating_sub(1);
                    self.scroll_pane(40.0);
                }
                "p" if ctrl => {
                    self.pane_at = self.pane_at.saturating_sub(1);
                    self.scroll_pane(40.0);
                }
                "down" | "j" if plain => {
                    if len > 0 {
                        self.pane_at = (self.pane_at + 1).min(len - 1);
                    }
                    self.scroll_pane(-40.0);
                }
                "n" if ctrl => {
                    if len > 0 {
                        self.pane_at = (self.pane_at + 1).min(len - 1);
                    }
                    self.scroll_pane(-40.0);
                }
                "pageup" if plain => self.scroll_pane(200.0),
                "pagedown" if plain => self.scroll_pane(-200.0),
                "u" if ctrl => self.scroll_pane(200.0),
                "d" if ctrl => self.scroll_pane(-200.0),
                "home" if plain => {
                    self.pane_at = 0;
                    self.scroll_pane(1e6);
                }
                "end" if plain => {
                    self.pane_at = len.saturating_sub(1);
                    self.scroll_pane(-1e6);
                }
                "enter" | "space" if plain => {
                    if let Some(msg) = actions.get(self.pane_at).cloned() {
                        return self.on_msg(msg, cx);
                    }
                }
                _ => return,
            }
            return cx.notify();
        }
        if self.searching {
            match ks.key.as_str() {
                "escape" => {
                    self.searching = false;
                    self.keys.set_query("");
                }
                "backspace" => self.keys.backspace(),
                "up" => self.keys.move_by(-1),
                "down" => self.keys.move_by(1),
                "pageup" => self.keys.move_by(-10),
                "pagedown" => self.keys.move_by(10),
                "home" => self.keys.move_by(-1000),
                "end" => self.keys.move_by(1000),
                "enter" => self.keys.start_recording(),
                _ => {
                    if let Some(t) = &typed {
                        self.keys.type_text(t);
                    }
                }
            }
        } else {
            match ks.key.as_str() {
                "escape" => {
                    window.remove_window();
                    return;
                }
                "up" => self.keys.move_by(-1),
                "down" => self.keys.move_by(1),
                "pageup" => self.keys.move_by(-10),
                "pagedown" => self.keys.move_by(10),
                "home" => self.keys.move_by(-1000),
                "end" => self.keys.move_by(1000),
                "enter" => self.keys.start_recording(),
                "backspace" | "delete" => return self.on_msg(Msg::Reset, cx),
                _ => {
                    if let Some(t) = &typed {
                        self.searching = true;
                        self.keys.type_text(t);
                    }
                }
            }
        }
        cx.notify();
    }

    fn edit_key(&mut self, ks: &gpui::Keystroke, typed: Option<&str>, cx: &mut Context<Self>) {
        let m = &ks.modifiers;
        let paste = (ks.key == "v" && (m.platform || m.control)) || (ks.key == "insert" && m.shift);
        if paste {
            if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text())
                && let Some(e) = self.editing.as_mut()
            {
                let clean: String = text.chars().filter(|c| !c.is_control()).collect();
                e.draft.push_str(&clean);
            }
            return cx.notify();
        }
        if ks.key == "u" && m.control && !m.alt && !m.platform {
            if let Some(e) = self.editing.as_mut() {
                e.draft.clear();
            }
            return cx.notify();
        }
        match ks.key.as_str() {
            "enter" => return self.commit(cx),
            "escape" => self.editing = None,
            "backspace" => {
                if let Some(e) = self.editing.as_mut() {
                    e.draft.pop();
                }
            }
            _ => {
                if let (Some(e), Some(t)) = (self.editing.as_mut(), typed) {
                    e.draft.push_str(t);
                }
            }
        }
        cx.notify();
    }
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focus.is_focused(window) {
            window.focus(&self.focus, cx);
        }
        window.set_window_title(self.pane.title());
        let t = self.theme.clone();
        let weak = cx.entity().downgrade();
        let ask: Ask = Rc::new(move |msg, _window, cx| {
            let _ = weak.update(cx, |s, cx| s.on_msg(msg, cx));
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
        let c = ViewCtx { t: &t, focused: true, dimmed: false };
        let body = view::window(&c, &model, &ask);
        div()
            .key_context("window settings")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|s, ev: &KeyDownEvent, window, cx| s.on_key(ev, window, cx)))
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

/// Closes the Settings window if it is open (e.g. when switching profiles).
pub fn close(cx: &mut App) {
    if let Some(handle) = cx.try_global::<Open>().map(|o| o.0) {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    }
}

/// Opens the window on the pane it last showed, or brings the open one forward. `hosts` are the open sessions' hosts.
pub fn open(cx: &mut App, hosts: Vec<(String, HostProxy, PathBuf)>, launch: Launch, apply: Apply) {
    // An open window is brought forward and reads the config and the hosts' data again.
    if let Some(handle) = cx.try_global::<Open>().map(|o| o.0)
        && handle
            .update(cx, |s, window, cx| {
                window.activate_window();
                s.reopen(hosts.clone(), launch.clone(), apply.clone(), cx);
            })
            .is_ok()
    {
        return;
    }
    // The config is read in the background, and the window opens on it.
    let read = guard::spawn(cx.background_executor(), Configs::load);
    cx.spawn(async move |cx| {
        let cfg = read.await;
        cx.update(|cx| open_with(cx, hosts, launch, apply, cfg));
    })
    .detach();
}

/// The window, opened on `cfg`.
fn open_with(cx: &mut App, hosts: Vec<(String, HostProxy, PathBuf)>, launch: Launch, apply: Apply, cfg: Configs) {
    let pane = cx.try_global::<LastPane>().map_or(Pane::Accounts, |p| p.0);
    let bounds = Bounds::centered(None, size(px(view::WIDTH), px(view::HEIGHT)), cx);
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions { title: Some(pane.title().into()), ..Default::default() }),
            ..Default::default()
        },
        move |window, cx| {
            let view = cx.new(|cx| Settings::new(pane, hosts, launch, apply, cfg, cx));
            let focus = view.read(cx).focus.clone();
            window.focus(&focus, cx);
            view
        },
    );
    match opened {
        Ok(handle) => cx.set_global(Open(handle)),
        Err(why) => eprintln!("mu: cannot open the settings window: {why}"),
    }
}

fn none<T>() -> Loaded<T> {
    Some(Err(NO_HOST.into()))
}

/// The palette named by `[theme] source`, or the first one (as the app's window does).
fn palette_index(source: &str) -> usize {
    theme::palette_names().iter().position(|n| *n == source).unwrap_or(0)
}
