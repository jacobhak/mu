//! The Settings window (gui-wireframes 7f): a second window, opened by Cmd+, (Ctrl+Shift+, on Linux) or the App
//! menu's Settings item, for settings that belong to no session. It reads the client's `config.toml` and the
//! selected host's data, and writes the config one key group at a time. The panes are drawn by `views/settings`.
pub mod config;
pub mod keys;
pub mod model;
#[cfg(test)]
mod tests;

use crate::bridge::HostProxy;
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
use model::{Editing, Facts, Launch, Loaded, Msg, Prefs};
use mu_base::config::Configs;
use mu_common::paths;
use mu_front::host::keys::{KEY_ROWS, KeyFacts};
use mu_front::host::mcp::{MCP_SERVERS, McpServers};
use mu_front::host::models::{ROLE_TABLE, RoleTable, SET_TABLE, SetTable};
use mu_front::host::web::{WEB_STATE, WebState};
use std::future::Future;
use std::path::PathBuf;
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
    note: Option<String>,
    launch: Launch,
    /// Counts the host's reads: an answer that comes after the host changed is dropped.
    generation: u64,
    tasks: Vec<Task<()>>,
    focus: FocusHandle,
}

impl Focusable for Settings {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Settings {
    fn new(pane: Pane, hosts: Vec<(String, HostProxy, PathBuf)>, launch: Launch, cx: &mut Context<Self>) -> Self {
        let cfg = Configs::load();
        let local = mu_common::host::name();
        let host = hosts.iter().position(|(name, _, _)| *name == local).unwrap_or(0);
        let mut s = Self {
            theme: Theme::build(palette_index(&cfg.mu.theme.source)),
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
            generation: 0,
            tasks: Vec::new(),
            focus: cx.focus_handle(),
        };
        s.read_host(cx);
        s
    }

    /// Reads the selected host's data for the host-data panes, each read as its own call.
    fn read_host(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        self.tasks.clear();
        self.facts = Facts::default();
        let Some((_, host, cwd)) = self.hosts.get(self.host).cloned() else {
            self.facts = Facts { keys: none(), roles: none(), sets: none(), web: none(), mcp: none(), memory: none() };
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
                self.editing = None;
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
                let written = config::write_switch(&self.path(), sw, on, &self.prefs);
                self.saved(written, cx);
            }
            Msg::Begin(field) => {
                self.editing = Some(Editing { field, draft: field.draft(&self.prefs), error: None });
            }
            Msg::Theme(name) => {
                let written = config::write_theme(&self.path(), name);
                self.saved(written, cx);
            }
            Msg::Search => self.searching = true,
            Msg::Open(row) => {
                let host = self.hosts.get(self.host).map(|(name, _, _)| name.clone());
                let launch = self.launch.clone();
                self.note = model::open_row(|h, s| launch(h, s, cx), host.as_deref(), row).err();
            }
            Msg::Record(row) => {
                self.keys.select(row);
                self.keys.start_recording();
            }
            Msg::Reset => {
                if let Some(c) = self.keys.reset() {
                    let written = config::write_keys(&self.path(), &c);
                    self.saved(written, cx);
                }
            }
        }
        cx.notify();
    }

    /// After a write the config is read again, so the panes show what was written. A refusal is the note.
    fn saved(&mut self, written: Result<(), String>, cx: &mut Context<Self>) {
        match written {
            Ok(()) => {
                let cfg = Configs::load();
                self.prefs = Prefs::of(&cfg);
                self.keys.apply(&cfg.mu.keys);
                self.editing = None;
                self.note = Some("Saved to config.toml. The app reads it at its next start.".into());
            }
            Err(why) => self.note = Some(why),
        }
        cx.notify();
    }

    /// Enter in a number's editor: writes it when the validator takes it, else keeps the editor open with the message.
    fn commit(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.editing.clone() else { return };
        match config::write_field(&self.path(), ed.field, &ed.draft) {
            Ok(()) => self.saved(Ok(()), cx),
            Err(why) => {
                if let Some(e) = self.editing.as_mut() {
                    e.error = Some(why);
                }
                cx.notify();
            }
        }
    }

    fn on_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        let ks = &ev.keystroke;
        let typed = ks.key_char.clone().filter(|_| !ks.modifiers.control && !ks.modifiers.platform);
        if self.pane == Pane::Keys && self.keys.recording() {
            if ks.key == "escape" {
                self.keys.cancel_recording();
            } else {
                match self.keys.record(ks) {
                    Ok(c) => {
                        let written = config::write_keys(&self.path(), &c);
                        self.saved(written, cx);
                    }
                    Err(why) => self.note = Some(why),
                }
            }
            return cx.notify();
        }
        if self.editing.is_some() {
            return self.edit_key(ks.key.as_str(), typed.as_deref(), cx);
        }
        if self.pane != Pane::Keys {
            return;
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
                "enter" => self.keys.start_recording(),
                _ => {
                    if let Some(t) = &typed {
                        self.keys.type_text(t);
                    }
                }
            }
        } else {
            match ks.key.as_str() {
                "up" => self.keys.move_by(-1),
                "down" => self.keys.move_by(1),
                "enter" => self.keys.start_recording(),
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

    fn edit_key(&mut self, key: &str, typed: Option<&str>, cx: &mut Context<Self>) {
        match key {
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
            note: self.note.as_deref(),
            themes: theme::palette_names(),
        };
        let c = ViewCtx { t: &t, focused: true, dimmed: false };
        let body = view::window(&c, &model, &ask);
        div()
            .key_context("settings")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|s, ev: &KeyDownEvent, _, cx| s.on_key(ev, cx)))
            .size_full()
            .flex()
            .flex_col()
            .bg(t.window)
            .text_color(t.text)
            .child(body)
    }
}

/// Opens the window on the pane it last showed, or brings the open one forward. `hosts` are the open sessions' hosts.
pub fn open(cx: &mut App, hosts: Vec<(String, HostProxy, PathBuf)>, launch: Launch) {
    if let Some(handle) = cx.try_global::<Open>().map(|o| o.0)
        && handle.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        return;
    }
    let pane = cx.try_global::<LastPane>().map_or(Pane::Accounts, |p| p.0);
    let bounds = Bounds::centered(None, size(px(view::WIDTH), px(view::HEIGHT)), cx);
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions { title: Some(pane.title().into()), ..Default::default() }),
            ..Default::default()
        },
        move |window, cx| {
            let view = cx.new(|cx| Settings::new(pane, hosts, launch, cx));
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
