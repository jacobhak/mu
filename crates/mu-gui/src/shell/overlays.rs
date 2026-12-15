//! The layers over the window that the shell opens: the palette (agents, actions, layouts, views, a session's
//! commands) and the floating panel a waiting request goes to. They are drawn in `render.rs`.
use super::*;

impl Shell {
    /// Ctrl+X b and Cmd+P: the agent palette. The agents load in the background and the list fills when they come.
    pub(super) fn agent_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.focused_session().or(self.tab().last_session);
        let generation = self.open_palette(Mode::Agent, Vec::new(), target, window, cx);
        self.load_agents(generation, cx);
    }

    /// The full palette: every action with its binding, the layouts, the views, and then the agents and the focused
    /// session's slash commands as they load.
    pub(super) fn full_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.focused_session().or(self.tab().last_session);
        let pr_diff_focused = matches!(self.tab().focused_view(), Some(ViewKind::PrDiff { .. }));
        let mut items = palette::actions_for(&self.km, crate::keys::mac(), pr_diff_focused);
        if let Some(view) = target.and_then(|key| self.sessions.get(&key)) {
            items.extend(view.read(cx).reference_actions());
        }
        items.extend(palette::layouts(&layout_list(&self.layouts)));
        items.extend(palette::views());
        let generation = self.open_palette(Mode::Full, items, target, window, cx);
        self.load_agents(generation, cx);
        let host = target.and_then(|k| self.sessions.get(&k)).and_then(|v| v.read(cx).host());
        if let Some(host) = host {
            cx.spawn(async move |this, cx| {
                let commands = palette::load_commands(&host).await;
                ux::gone::update(&this, cx, |this, cx| {
                    match commands {
                        Ok(items) => this.extend_palette(generation, items),
                        Err(e) => this.note = Some(format!("cannot list the session's commands: {e}").into()),
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// `C-x v`: the views, narrowed, for the focused tile.
    pub(super) fn open_view_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.focused_session().or(self.tab().last_session);
        self.open_palette(Mode::Narrow(Kind::Views), palette::views(), target, window, cx);
    }

    /// `C-x r w`: the layouts, narrowed; a typed name saves the arrangement under it.
    pub(super) fn save_layout_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_palette(
            Mode::Narrow(Kind::SaveLayout),
            palette::layouts(&layout_list(&self.layouts)),
            None,
            window,
            cx,
        );
    }

    /// `C-x r j`: the layouts, narrowed, to switch to one.
    pub(super) fn switch_layout_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_palette(
            Mode::Narrow(Kind::SwitchLayout),
            palette::layouts(&layout_list(&self.layouts)),
            None,
            window,
            cx,
        );
    }

    /// `C-x P` or clicking the status bar's profile: the profiles, narrowed, to switch to one (or type a new name).
    pub(super) fn switch_profile_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.profile_picker(Kind::Profile, window, cx);
    }

    /// The profiles, narrowed: `Kind::Profile` switches this window to the one chosen, `Kind::WindowProfile` opens a
    /// window on it.
    pub(crate) fn profile_picker(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        let initial = palette::profiles(&[], self.home.profile());
        let generation = self.open_palette(Mode::Narrow(kind), initial, None, window, cx);
        let home = self.home.clone();
        cx.spawn(async move |this, cx| {
            let names = guard::spawn(cx.background_executor(), move || home.list_profiles()).await;
            ux::gone::update(&this, cx, |this, cx| {
                if let Some(p) = this.palette.as_mut().filter(|p| p.generation == generation) {
                    p.model.items = palette::profiles(&names, this.home.profile());
                    let count = p.model.rows().len();
                    if count == 0 {
                        p.model.selected = 0;
                    } else if p.model.selected >= count {
                        p.model.selected = count - 1;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens the palette over the window with `items`, its picks acting on `target`. Returns the opening's generation.
    pub(super) fn open_palette(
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
        let model = Palette::new(mode, items);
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

    pub(super) fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        self.note = None;
        self.after_change(window, cx);
    }

    /// The agents `mu agent list` shows, into the open palette of `generation`.
    fn load_agents(&mut self, generation: u64, cx: &mut Context<Self>) {
        let mu = self.mu();
        cx.spawn(async move |this, cx| {
            let rows = guard::spawn(cx.background_executor(), move || launch::list_agents(&mu)).await;
            let items = rows.map(|rows| palette::agents(&rows));
            ux::gone::update(&this, cx, |this, cx| {
                match items {
                    Ok(items) => this.extend_palette(generation, items),
                    Err(e) => this.note = Some(e.into()),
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
    pub(super) fn palette_action(&mut self, run: &Run, window: &mut Window, cx: &mut Context<Self>) {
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

    /// A click on row `index` of the open palette: selects and runs it.
    pub(super) fn palette_pick(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(outcome) = self.palette.as_mut().and_then(|p| p.model.pick(index)) {
            self.run_outcome(outcome, window, cx);
        }
    }

    /// What choosing a palette row asks: the palette closes, then the shell carries it out.
    fn run_outcome(&mut self, outcome: Outcome, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.palette.as_ref().and_then(|p| p.target);
        self.close_palette(window, cx);
        match outcome {
            Outcome::Close => {}
            Outcome::RunAction { ctx: "pr" | "pr_write", name } => {
                self.run_pr_action(name, window, cx);
            }
            Outcome::RunAction { ctx: "pr_diff" | "pr_diff_write", name } => {
                self.run_pr_diff_action(name, window, cx);
            }
            Outcome::RunAction { ctx, name } => {
                window.dispatch_action(Box::new(Run { ctx, name }), cx);
            }
            Outcome::SendSlash(text) => {
                if let Some(view) = target.and_then(|k| self.sessions.get(&k)).cloned() {
                    view.update(cx, |v, cx| v.send_slash(&text, window, cx));
                }
            }
            Outcome::OpenReference(info) => {
                if let Some(session) = target
                    && matches!(info.kind, mu_front::github::RefKind::Pr(_))
                    && let Some(pr) = mu_base::prlink::parse_pr_url(&info.url)
                {
                    self.open_pinned_pr(session, pr, window, cx);
                } else if info.url.starts_with("https://") {
                    cx.open_url(&info.url);
                }
            }
            Outcome::AttachAgent(id) => self.show_agent(id, window, cx),
            Outcome::SwitchLayout(name) => {
                if let Err(why) = self.apply_layout(&name, window, cx) {
                    self.note = Some(why.into());
                }
            }
            Outcome::SaveLayout(name) => {
                if let Err(why) = self.save_layout(&name, cx) {
                    self.note = Some(why.into());
                }
            }
            Outcome::SwitchProfile(target) => self.switch_profile(target, window, cx),
            Outcome::OpenWindow(target) => {
                let home = self.home.clone().with_profile(target);
                crate::app::new_window(cx, home);
            }
            Outcome::OpenView(name) => {
                self.open_view(name, target, cx);
                self.after_change(window, cx);
            }
            Outcome::Picked(kind, value) => {
                if let Some(view) = target.and_then(|k| self.sessions.get(&k)).cloned() {
                    view.update(cx, |v, cx| v.pick(kind, &value, window, cx));
                }
            }
        }
    }

    /// The jump to the request that has waited longest, in the floating panel. Pressed again, it goes to the next one
    /// (another session, when one waits).
    pub(super) fn next_request(&mut self, window: &mut Window, cx: &mut Context<Self>) -> ux::Outcome {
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
            return Err(Refusal::new("No request is waiting on you."));
        };
        self.float = Some(pick[i].session);
        self.float_saw_request = true;
        self.after_change(window, cx);
        Ok(())
    }

    /// The floating panel's Open in Tile: its session opens as `[gui] open_session` says.
    pub(super) fn open_float_in_tile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.float.take() else { return };
        self.float_saw_request = false;
        self.open_session(key, None, window, cx);
        self.after_change(window, cx);
    }

    pub(super) fn close_float(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.float = None;
        self.float_saw_request = false;
        self.after_change(window, cx);
    }
}
