//! The setup panel and what it carries out: a flow started in a session (`/login`, `/web`, `/mcp add`, Settings'
//! rows), the driver's acts (host calls, lines in the transcript, the browser, the theme), the startup offers, and
//! the config Settings wrote. The panel is drawn in `render.rs`.
use super::*;
use mu_front::keys::Mods;

impl Shell {
    /// `/login`, `/web` or `/mcp add` typed or picked in a session: its flow opens in the floating panel, and the
    /// session's host is the one it calls.
    /// `item` is the label of the row the flow opens on (Settings' per-item rows).
    pub(super) fn start_setup(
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

    pub(super) fn start_setup_command(
        &mut self,
        key: SessionKey,
        name: &str,
        arg: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((host, cwd, mode)) = self.sessions.get(&key).map(|v| {
            let v = v.read(cx);
            (v.effective_host_name().to_string(), v.cwd().to_path_buf(), v.agent().status.mode.clone())
        }) else {
            self.note = Some("the session this was asked in is closed, so nothing was started".into());
            cx.notify();
            return;
        };
        if host == mu_common::host::name() {
            self.local_host(window, cx);
        }
        self.setup_key = Some(key);
        self.setup.theme_is(self.theme.name);
        self.setup.mode_is(mode);
        let acts = self.setup.start_command(name, arg, Some(host), &cwd);
        self.run_setup(acts, window, cx);
    }

    /// Settings wrote the config of this window's profile: the window takes its theme, zoom and keys now, as `/theme`
    /// does, not at the next start. The app's keys and menus change with it only when this is the window the user is
    /// in; another window takes them when it comes forward.
    pub fn apply_config(&mut self, cfg: &Configs, window: &mut Window, cx: &mut Context<Self>) {
        let mut changed = false;
        let theme_source = cfg.gui_theme_source();
        if theme_source != self.last_theme_source {
            self.last_theme_source = theme_source.to_string();
            self.apply_theme(theme_source, window, cx);
            changed = true;
        }
        let zoomed = crate::zoom::clamp(cfg.mu.gui.zoom) != crate::zoom::clamp(self.opts.gui.zoom);
        let keys_changed = cfg.mu.keys != self.last_keys;
        if keys_changed {
            // The warnings (an unknown action, a clash) are Settings' own to show: its Keys pane lists them.
            let km = Rc::new(crate::keys::build(&cfg.mu.keys).0);
            self.km = km.clone();
            self.setup.keys_are(km.clone());
            for s in self.sessions.values() {
                s.update(cx, |s, cx| s.set_keymap(km.clone(), cx));
            }
            for h in &self.views {
                h.view.update(cx, |v, _| v.set_keymap(km.clone()));
            }
            self.last_keys = cfg.mu.keys.clone();
            changed = true;
        }
        if self.opts.gui != cfg.mu.gui {
            self.opts.gui = cfg.mu.gui;
            let hints = self.opts.gui.shortcut_hints;
            for s in self.sessions.values() {
                s.update(cx, |s, cx| s.set_hints(hints, cx));
                s.update(cx, |s, cx| s.set_ask_layout(cfg.mu.gui.ask_layout, cx));
            }
            let counts = self.opts.gui.jump_counts;
            for h in &self.views {
                h.view.update(cx, |v, cx| v.set_hints(hints, counts, cx));
            }
            changed = true;
        }
        let notify = cfg.mu.notify;
        if self.opts.notify != notify {
            self.opts.notify = notify;
            self.notifier.set_switches(notify);
            changed = true;
        }
        let show_thinking = !cfg.gui_hides_thinking();
        if self.opts.show_thinking != show_thinking {
            self.opts.show_thinking = show_thinking;
            for s in self.sessions.values() {
                s.update(cx, |s, cx| s.set_show_thinking(show_thinking, cx));
            }
            changed = true;
        }
        let smooth = cfg.smooth_streaming();
        if self.opts.smooth != smooth {
            self.opts.smooth = smooth;
            for s in self.sessions.values() {
                s.update(cx, |s, _| s.set_smooth_streaming(smooth));
            }
        }
        let fold = match cfg.mu.display.fold {
            Some(mu_base::config::DisplayFold::Expanded) => mu_front::block::Fold::Expanded,
            _ => mu_front::block::Fold::Folded,
        };
        if self.opts.fold != fold {
            self.opts.fold = fold;
            for s in self.sessions.values() {
                s.update(cx, |s, _| s.set_default_fold(fold));
            }
        }
        self.opts.draft = crate::session::DraftSettings::from_config(cfg);
        let sources = cfg.mu.session_sources();
        self.hub.update(cx, |h, cx| h.configure(sources, notify, cx));
        self.enable_updates(cfg.mu.update.check, cx);
        self.start_prs(cfg.mu.github.enabled, window, cx);
        if zoomed {
            crate::zoom::refresh(cx);
        }
        if (keys_changed || zoomed) && crate::windows::is_front(cx, window) {
            self.take_app(cx);
        }
        if changed || zoomed {
            self.after_change(window, cx);
        }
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
        let added = self.add_remote.iter().flat_map(|f| [f.name.clone(), f.host.clone()]);
        let lines = self.palette.iter().map(|p| p.line.clone()).chain(self.setup_line.clone()).chain(added);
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
    pub(super) fn run_setup(&mut self, acts: Vec<Act>, window: &mut Window, cx: &mut Context<Self>) {
        self.run_setup_acts(acts, window, cx);
        self.sync_setup_line(window, cx);
        self.after_sign_in(window, cx);
    }

    fn run_setup_acts(&mut self, acts: Vec<Act>, window: &mut Window, cx: &mut Context<Self>) {
        let changed = acts.iter().any(|a| {
            matches!(a, Act::Say(_) | Act::RefreshModel | Act::RefreshTools | Act::RefreshCommands | Act::SetModel(_))
        });
        if changed {
            crate::settings::host_changed(cx);
        }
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
                        v.update(cx, |s, _| s.error(&refused));
                    }
                }
                Act::Mask(on) => {
                    if let Some(v) = view {
                        v.update(cx, |s, cx| s.set_masked(on, window, cx));
                    }
                }
                Act::RefreshModel => {
                    if let Some(v) = view {
                        v.update(cx, |s, cx| {
                            if !s.is_draft() {
                                s.command(Command::RefreshModel);
                            }
                            s.load_models(false, window, cx);
                            s.refresh_model_sources(window, cx);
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
                Act::ReloadContext => {
                    if let Some(v) = view.filter(|v| !v.read(cx).is_draft()) {
                        v.update(cx, |s, _| {
                            s.command(Command::ReloadContext);
                        });
                    }
                }
                Act::SetContextLimit(max) => {
                    if let Some(v) = view {
                        v.update(cx, |s, _| {
                            s.command(Command::SetContextLimit(max));
                        });
                    }
                }
                Act::RefreshCommands => {
                    if let Some(v) = view {
                        v.update(cx, |s, cx| {
                            s.refresh_commands(window, cx);
                            s.refresh_model_sources(window, cx);
                        });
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
                        let saved = mu_base::config::save_theme_source_in(&self.home, name);
                        v.update(cx, |s, _| match saved {
                            Ok(()) => s.say(&format!("Theme {name}, saved to config.toml")),
                            Err(e) => s.error(&format!("Theme {name} is on for this session, but not saved: {e}")),
                        });
                    }
                }
                Act::Confirm { title, detail, ok } => {
                    let answer = crate::ux::ask(window, cx, crate::ux::Alert::new(title, detail, ok));
                    cx.spawn_in(window, async move |this, cx| {
                        let yes = answer.await;
                        ux::gone::update_in(&this, cx, |s, window, cx| {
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
    pub(super) fn web_done(&mut self, ready: bool) {
        if let Some(reply) = self.web_reply.take() {
            ux::gone::reply(reply.send(ready));
        }
    }

    /// A session's host answered its first connection: its startup offers are asked for, once per host and start.
    pub(super) fn connected_session(&mut self, key: SessionKey, window: &mut Window, cx: &mut Context<Self>) {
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
            ux::gone::update_in(&this, cx, |s, window, cx| match decode::<Startup>(reply) {
                Ok(start) => s.queue_offers(key, name, start, window, cx),
                Err(e) => {
                    if let Some(v) = s.sessions.get(&key) {
                        v.update(cx, |v, _| v.error(&format!("Could not read the startup offers: {e}")));
                    }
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
            self.offers.push_back((key, host.clone(), setup::Offer::Trust(start.untrusted_mcp)));
        }
        if !start.refused_imports.is_empty() {
            self.offers.push_back((key, host, setup::Offer::ContextTrust(start.refused_imports)));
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
            ux::gone::update_in(&this, cx, |s, window, cx| {
                let acts = s.setup.reply(tag, reply);
                s.run_setup(acts, window, cx);
            });
        })
        .detach();
    }

    pub(super) fn setup_view(&self) -> Option<Entity<SessionView>> {
        self.setup_key.and_then(|k| self.sessions.get(&k).cloned())
    }

    /// The panel's keys: its context's actions (`select`, `wizard`, `editor`), and typed text for its field.
    pub(super) fn setup_action(&mut self, run: &Run, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(run.ctx, "select" | "wizard" | "editor") {
            cx.propagate();
            return;
        }
        let acts = match run.name {
            "cancel" => self.setup.cancel(),
            "choose" | "submit" => self.setup.choose(None),
            "move_up" | "prev" | "back" => self.setup.step(-1),
            "move_down" | "next" | "note" => self.setup.step(1),
            "toggle" if self.setup.filtering() => self.setup.type_text(Some(" ")),
            "toggle" if !self.setup.has_field() => self.setup.choose(None),
            "context_up" => self.setup.step(-5),
            "context_down" => self.setup.step(5),
            _ => {
                cx.propagate();
                return;
            }
        };
        cx.stop_propagation();
        self.run_setup(acts, window, cx);
    }

    /// Typed text and Backspace go to the panel's field; the panel keeps the keys while it is open.
    pub(super) fn setup_typed(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &ev.keystroke;
        let Some(key) = keys::key_of(ks) else { return };
        // A screen with a live field edits its own text, but Tab / Shift+Tab still moves the button row.
        if self.setup_line.is_some() {
            if (keys::is(&key, Prim::Tab) || keys::is_back_tab(&key))
                && let Some(acts) = self.setup.button_key(&key)
            {
                cx.stop_propagation();
                self.run_setup(acts, window, cx);
            }
            return;
        }
        if let Some(acts) = self.setup.button_key(&key) {
            cx.stop_propagation();
            self.run_setup(acts, window, cx);
            return;
        }
        let edit = keys::text_edit(&key);
        let paste = edit == Some(keys::Text::Paste);
        let acts = if !self.setup.has_field() {
            // Typed text narrows a list, as the TUI's picker does; the arrows move.
            if keys::is(&key, Prim::Home) {
                self.setup.step(-10_000)
            } else if keys::is(&key, Prim::End) {
                self.setup.step(10_000)
            } else if keys::is(&key, Prim::Backspace) {
                self.setup.type_text(None)
            } else if paste || keys::is_any(&key, Prim::Backspace) || key.mods.contains(Mods::CTRL) {
                return;
            } else if let Some(text) = typed(ks) {
                self.setup.type_text(Some(text))
            } else {
                return;
            }
        } else if paste {
            // A secret is one line: what a paste brings of line breaks and control characters is dropped.
            // gate: allow(swallowed-error) an empty or non-text clipboard pastes nothing
            let text = cx.read_from_clipboard().and_then(|c| c.text()).unwrap_or_default();
            let text: String = text.chars().filter(|c| !c.is_control()).collect();
            self.setup.type_text(Some(&text))
        } else if edit == Some(keys::Text::KillLine) {
            self.setup.delete(Delete::Line)
        } else if edit == Some(keys::Text::KillWord) {
            self.setup.delete(Delete::Word)
        } else if keys::is_any(&key, Prim::Backspace) {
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
}
