//! The agent list: the poll of `mu agent list` and the session sources, the rows it shows, the observers behind them,
//! and what its rows ask of the window (open, take over, message, stop). Opening a row makes or finds a session.
use super::*;
use crate::views::agents::{Head, Row as ListRow};

impl Shell {
    /// The session sources `[sessions] sources` names: each poll reads their rows. Call it before `start_polling`.
    pub fn set_sources(&mut self, sources: Vec<Vec<String>>) {
        self.sources = sources;
    }

    /// Shows the agent list in the active tab's left bar, beside its session (the first window's layout).
    pub fn show_agent_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tab_mut().toggle_bar(Side::Left, ViewKind::Agents);
        self.after_change(window, cx);
    }

    /// Starts the list's polls: `mu agent list` and the session sources, every `POLL` and on each activation of the
    /// window. A poll runs off the UI thread, and none starts while another runs.
    pub fn start_polling(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.activation = Some(cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.poll(window, cx);
                this.focus_default(window, cx);
            }
        }));
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                if this.update_in(cx, |this, window, cx| this.poll(window, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        self.poll(window, cx);
    }

    /// Starts a poll, unless one runs. Its result comes back to `polled`.
    pub(super) fn poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.polling {
            return;
        }
        self.polling = true;
        let generation = self.profile_generation;
        let mu = launch::mu_binary();
        let sources = self.sources.clone();
        let scan = self.recent_at.is_none_or(|t| t.elapsed() >= RECENT_EVERY);
        if scan {
            self.recent_at = Some(Instant::now());
        }
        cx.spawn_in(window, async move |this, cx| {
            let polled = guard::spawn(cx.background_executor(), move || fetch(&mu, &sources, scan)).await;
            let _ = this.update_in(cx, |this, window, cx| this.polled(generation, polled, window, cx));
        })
        .detach();
    }

    /// A poll's result: the rows are replaced (a failed `mu agent list` keeps the last ones), and the observers
    /// follow the listed agents that no tile shows.
    fn polled(
        &mut self,
        generation: u64,
        (local, remote, recent): Polled,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if generation != self.profile_generation {
            return;
        }
        self.polling = false;
        if let Some(recent) = recent {
            self.roster.recent = recent;
        }
        match local {
            Ok(rows) => {
                self.roster.local = rows;
                self.roster.note = None;
            }
            Err(why) => self.roster.note = Some(why),
        }
        self.roster.remote = remote.rows;
        self.roster.actions = remote.actions;
        let tiled = self.tiled_agents(cx);
        let listed: Vec<(String, bool)> = self
            .roster
            .local
            .iter()
            .filter(|r| !tiled.contains(&r.id))
            .map(|r| (r.id.clone(), r.running || r.waiting))
            .collect();
        let mu = launch::mu_binary();
        self.watch.update(cx, |w, cx| w.sync(&listed, &mu, Instant::now(), cx));
        self.after_change(window, cx);
    }

    /// The agents the session tiles show, by id.
    fn tiled_agents(&self, cx: &App) -> Vec<String> {
        self.sessions.values().filter_map(|v| v.read(cx).agent_id().map(str::to_string)).collect()
    }

    /// The rows the list shows now: the last poll's, with what each tile (else each observer) says of its agent.
    pub(super) fn listing(&self, cx: &App) -> Listing {
        if let Some(rows) = &self.fixed_rows {
            return rows.clone();
        }
        let mut shown = HashMap::new();
        for (key, view) in &self.sessions {
            let s = view.read(cx);
            if let Some(id) = s.agent_id() {
                let tile = watch::Shown {
                    running: s.running(),
                    waiting: s.needs_you(),
                    waiting_since: self.waiting.get(key).copied(),
                    cost: s.agent().status.cost,
                };
                shown.insert(id.to_string(), tile);
            }
        }
        let observers = self.watch.read(cx);
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        let home = paths::home().display().to_string();
        let facts = |id: &str| observers.status(id).unwrap_or_default();
        let rows = self.in_scope(watch::rows(&self.roster, facts, &shown, &home, now), &home, cx);
        let mut listing = Listing::of(rows);
        listing.shape = AgentShape {
            group: self.opts.gui.agent_group == AgentGroup::Project,
            project_rows: self.opts.gui.project_rows,
            ..self.agent_shape.clone()
        };
        listing
    }

    /// The rows `[gui] agent_list` keeps: every one, the live ones, those the active tab's tiles show, or those of
    /// the focused session's project (every one while no session has been focused).
    pub(super) fn in_scope(&self, rows: Vec<ListRow>, home: &str, cx: &App) -> Vec<ListRow> {
        match self.opts.gui.agent_list {
            AgentScope::All => rows,
            AgentScope::Live => rows.into_iter().filter(|r| !r.recent).collect(),
            AgentScope::Tab => {
                let keys: Vec<String> = self
                    .tab()
                    .sessions()
                    .into_iter()
                    .filter_map(|k| {
                        let opened = self.opened.get(&k).cloned();
                        opened.or_else(|| self.sessions.get(&k)?.read(cx).agent_id().map(str::to_string))
                    })
                    .collect();
                rows.into_iter().filter(|r| keys.contains(&r.key)).collect()
            }
            AgentScope::Project => {
                let cwd = self.tab().last_session.and_then(|k| self.sessions.get(&k)).map(|v| v.read(cx).cwd());
                let Some(cwd) = cwd else { return rows };
                let project = watch::project(&cwd.display().to_string(), home);
                rows.into_iter().filter(|r| r.project == project).collect()
            }
        }
    }

    /// The rows the agent number keys reach, in their order: as the agent list counts them, or, with no list made
    /// yet, every row it would draw.
    pub(super) fn jump_rows(&self, cx: &App) -> Vec<String> {
        match self.views.iter().find(|h| h.kind == ViewKind::Agents) {
            Some(h) => h.view.read(cx).jump_rows(self.opts.gui.jump_counts),
            None => self.listing(cx).shown("").into_iter().map(|r| r.key.clone()).collect(),
        }
    }

    /// `agent_N`: the agent list's `n`th row (from 0) opens, where a tile shows it or in the focused tile.
    pub(super) fn jump_to_agent(&mut self, n: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(key) = self.jump_rows(cx).get(n).cloned() {
            self.open_agent(&key, false, None, window, cx);
        }
    }

    /// The agent number keys' modifier went down or up: the list numbers its rows while it is held.
    pub(super) fn number_hints(&mut self, held: bool, cx: &mut Context<Self>) {
        let numbers = if held && self.opts.gui.number_hints {
            self.jump_rows(cx).into_iter().take(9).collect()
        } else {
            Vec::new()
        };
        for h in self.views.iter().filter(|h| h.kind == ViewKind::Agents) {
            h.view.update(cx, |v, cx| v.set_numbers(numbers.clone(), cx));
        }
    }

    /// The agent list shows `rows`, whatever the roster says (the scenes).
    #[cfg(feature = "shots")]
    pub(crate) fn scene_rows(&mut self, rows: Listing, cx: &mut Context<Self>) {
        self.fixed_rows = Some(rows);
        self.push_listing(cx);
    }

    /// Gives the agent list views the rows as they are now.
    pub(super) fn push_listing(&self, cx: &mut Context<Self>) {
        let listing = self.listing(cx);
        for h in self.views.iter().filter(|h| h.kind == ViewKind::Agents) {
            h.view.update(cx, |v, cx| v.set_listing(listing.clone(), cx));
        }
    }

    /// An observer's facts changed: the list reads them again. A notification of a watched agent goes to the
    /// notifier, as a session's would, under the agent's own key.
    pub(super) fn on_watch(&mut self, ev: &WatchEvent, cx: &mut Context<Self>) {
        match ev {
            WatchEvent::Changed => {
                self.push_listing(cx);
                cx.notify();
            }
            WatchEvent::Notify { agent, kind } => {
                let key = match self.watch_keys.get(agent) {
                    Some(k) => *k,
                    None => {
                        let k = SessionKey(self.next_key);
                        self.next_key += 1;
                        self.watch_keys.insert(agent.clone(), k);
                        k
                    }
                };
                let title = self
                    .roster
                    .local
                    .iter()
                    .find(|r| &r.id == agent)
                    .and_then(|r| crate::watch::session_title(r.title.as_deref(), ""));
                let event = Event {
                    kind: *kind,
                    title: title.unwrap_or_else(|| crate::watch::NEW_SESSION.into()),
                    host: "here".into(),
                    detail: String::new(),
                };
                // No tile shows a watched agent: the notification is the only sign of it.
                let seen = Seen { focused: false, visible: false, catching_up: false };
                self.notifier.handle(key, &event, seen);
            }
        }
    }

    /// The list's row `key` opens in a session: the one that shows it, else a new one in the focused tile (or the
    /// tab's first tile when a bar has the focus). `take` takes control, asked first when another connection has it;
    /// `draft` puts text in the session's composer, unsent.
    pub(super) fn open_agent(
        &mut self,
        key: &str,
        take: bool,
        draft: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let session = match self.session_of_row(key, cx) {
            Some(s) => s,
            None => match self.attach_row(key, take, window, cx) {
                Some(s) => s,
                None => return,
            },
        };
        if let Some(text) = draft
            && let Some(view) = self.sessions.get(&session).cloned()
        {
            view.update(cx, |v, cx| v.draft(&text, window, cx));
        }
        self.show_session(session);
        self.after_change(window, cx);
    }

    /// The session that shows the row `key`: one the list opened, or one attached to that agent.
    pub(super) fn session_of_row(&self, key: &str, cx: &App) -> Option<SessionKey> {
        self.sessions
            .iter()
            .find(|(k, v)| self.opened.get(k).map(String::as_str) == Some(key) || v.read(cx).agent_id() == Some(key))
            .map(|(k, _)| *k)
    }

    /// Starts a session on the row `key`: a local agent by its id, a remote row by its attach command.
    pub(super) fn attach_row(
        &mut self,
        key: &str,
        take: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<SessionKey> {
        if let Some(path) = key.strip_prefix(watch::RECENT_KEY) {
            return Some(self.resume_session(PathBuf::from(path), key, window, cx));
        }
        let role = if take { Role::Control } else { Role::Observe };
        let local = self.roster.local.iter().find(|r| r.id == key).map(|r| r.id.clone());
        let remote = self.roster.remote.iter().find(|r| watch::row_key(r) == key);
        let (link, id) = if let Some(id) = local {
            (launch::link_to(&launch::mu_binary(), &id), Some(id))
        } else if let Some(row) = remote {
            match remote_link(row) {
                Ok(link) => (link, None),
                Err(why) => {
                    self.note = Some(why);
                    return None;
                }
            }
        } else {
            self.note = Some(format!("{key} is not listed any more"));
            return None;
        };
        let session = self.new_session(window, cx);
        self.opened.insert(session, key.to_string());
        self.attach_link(session, id, link, role, window, cx);
        Some(session)
    }

    /// Resumes the ended session `path` (the list's `row`) in a new agent, where the session worked. The tile starts
    /// empty and attaches once the agent listens; a start that fails says why in it.
    fn resume_session(&mut self, path: PathBuf, row: &str, window: &mut Window, cx: &mut Context<Self>) -> SessionKey {
        let cwd = self.roster.recent.iter().find(|s| s.path == path).and_then(|s| s.cwd.clone());
        let session = self.resume_in_new_session(path, cwd, window, cx);
        self.opened.insert(session, row.to_string());
        session
    }

    /// A new session tile, and an agent started on the session file `path` in `cwd` (the home directory when that is
    /// gone) for it to attach to.
    pub(super) fn resume_in_new_session(
        &mut self,
        path: PathBuf,
        cwd: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SessionKey {
        let cwd = cwd.filter(|c| c.is_dir()).unwrap_or_else(paths::home);
        let session = self.new_session(window, cx);
        self.starting.insert(session, Instant::now());
        let mu = launch::mu_binary();
        cx.spawn_in(window, async move |this, cx| {
            let started = guard::spawn(cx.background_executor(), move || {
                start_recorded(mu, |mu| launch::resume_agent(mu, &cwd, &path))
            })
            .await;
            let _ = this.update_in(cx, |this, window, cx| match started {
                Ok((id, mu)) => this.attach(session, id, true, &mu, window, cx),
                Err(why) => this.failed(session, why, window, cx),
            });
        })
        .detach();
        session
    }

    /// Shows the session `key`: the tile that holds it, in whichever tab, takes the focus and its tab comes forward;
    /// a bar of the active tab that holds it takes the focus; otherwise it goes in a tile.
    pub(super) fn show_session(&mut self, key: SessionKey) {
        let kind = ViewKind::Session(key);
        let found = self
            .tabs
            .iter()
            .enumerate()
            .find_map(|(i, t)| t.tiles.iter().find(|(_, k)| **k == kind).map(|(id, _)| (i, *id)));
        if let Some((i, id)) = found {
            self.active = i;
            self.tabs[i].set_focus(Focus::Tile(id));
            return;
        }
        let tab = self.tab_mut();
        if tab.left.as_ref().is_some_and(|b| b.views.contains(&kind)) {
            tab.set_focus(Focus::Bar(Side::Left));
        } else if tab.right.as_ref().is_some_and(|b| b.views.contains(&kind)) {
            tab.set_focus(Focus::Bar(Side::Right));
        } else {
            self.put_in_tile(kind);
        }
    }

    /// Puts `kind` in the focused tile, or in the tab's first tile when a bar has the focus. `false` when the tab
    /// has no tile.
    pub(super) fn put_in_tile(&mut self, kind: ViewKind) -> bool {
        let tab = self.tab_mut();
        let id = match tab.focus {
            Focus::Tile(i) if tab.tiles.contains_key(&i) => i,
            _ => match tab.tiles.keys().next() {
                Some(i) => *i,
                None => return false,
            },
        };
        tab.tiles.insert(id, kind);
        tab.set_focus(Focus::Tile(id));
        true
    }

    /// What the list asks of the window: a row opens, is taken over or gets a message, or its turn stops or it ends.
    pub(super) fn agents_action(&mut self, outcome: AgentOutcome, window: &mut Window, cx: &mut Context<Self>) {
        match outcome {
            AgentOutcome::Close => self.close_focused(),
            AgentOutcome::Head(head) => {
                let (set, project) = match head {
                    Head::Fold(p) => (&mut self.agent_shape.folded, p),
                    Head::More(p) => (&mut self.agent_shape.more, p),
                };
                if !set.remove(&project) {
                    set.insert(project);
                }
            }
            AgentOutcome::Open(key) => self.open_agent(&key, false, None, window, cx),
            AgentOutcome::Take(key) => {
                // Taking an agent another connection controls ends that connection's control: asked first.
                let controller = self.roster.local.iter().find(|r| r.id == key).and_then(|r| r.client.clone());
                match controller {
                    Some(c) => {
                        let detail = format!("{} controls this agent now. Taking it over ends their control.", c.host);
                        self.confirm(
                            window,
                            cx,
                            "Take over this agent?",
                            &detail,
                            "Take Over",
                            move |this, window, cx| {
                                this.open_agent(&key, true, None, window, cx);
                                this.after_change(window, cx);
                            },
                        );
                    }
                    None => self.open_agent(&key, true, None, window, cx),
                }
            }
            AgentOutcome::Message { key, text } => self.open_agent(&key, false, Some(text), window, cx),
            AgentOutcome::Cancel(key) => {
                // A turn that is stopped is lost work: asked first when one runs.
                let running = self.roster.local.iter().find(|r| r.id == key).is_some_and(|r| r.running);
                if running {
                    let detail = "The agent's turn stops where it is. The agent stays.";
                    self.confirm(window, cx, "Stop this turn?", detail, "Stop Turn", move |this, _, cx| {
                        this.agent_command(&key, true, cx)
                    });
                } else {
                    self.agent_command(&key, true, cx);
                }
            }
            AgentOutcome::Terminate(key) => self.agent_command(&key, false, cx),
        }
        self.after_change(window, cx);
    }

    /// A native alert with `ok` as its default button and Cancel; `then` runs when `ok` is chosen.
    pub(super) fn confirm(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        title: &str,
        detail: &str,
        ok: &str,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let answers = [PromptButton::ok(ok), PromptButton::cancel("Cancel")];
        let answer = window.prompt(PromptLevel::Warning, title, Some(detail), &answers, cx);
        cx.spawn_in(window, async move |this, cx| {
            if matches!(answer.await, Ok(0)) {
                let _ = this.update_in(cx, |this, window, cx| then(this, window, cx));
            }
        })
        .detach();
    }

    /// The tile menu's `Stop Agent…`: the agent of the session `key` exits once the alert says so.
    pub(super) fn stop_session_agent(&mut self, key: SessionKey, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, title)) = self.sessions.get(&key).and_then(|v| {
            let v = v.read(cx);
            v.agent_id().map(|id| (id.to_string(), v.title()))
        }) else {
            return;
        };
        let detail = format!("{title} exits, and its work stops. Its conversation stays on disk.");
        self.confirm(window, cx, "Stop this agent?", &detail, "Stop Agent", move |this, _, cx| {
            this.agent_command(&id, false, cx)
        });
    }

    /// `s` (`cancel`: the turn stops) or `S` (the agent exits), for a local agent, or the row's own action on another
    /// machine. A failure is shown in the status bar.
    fn agent_command(&mut self, key: &str, cancel: bool, cx: &mut Context<Self>) {
        let remote = self.roster.remote.iter().find(|r| watch::row_key(r) == key).map(watch::remote_key);
        // An agent no row lists yet (one a tile just started) is still this machine's, by its id.
        let local = self
            .roster
            .local
            .iter()
            .find(|r| r.id == key)
            .map(|r| r.id.clone())
            .or_else(|| remote.is_none().then(|| key.to_string()));
        let job = if let Some(id) = local {
            let mu = launch::mu_binary();
            guard::spawn(cx.background_executor(), move || {
                if cancel { launch::cancel_agent(&mu, &id) } else { launch::stop_agent(&mu, &id) }
            })
        } else if let Some(name) = remote {
            let action = if cancel { "cancel" } else { "stop" };
            let Some(argv) = self.roster.actions.get(&name).and_then(|a| a.argv(action).cloned()) else {
                self.note = Some(format!("this row offers no {action}; the list may be out of date"));
                return;
            };
            guard::spawn(cx.background_executor(), move || run_blocking(&argv).map(drop))
        } else {
            return;
        };
        cx.spawn(async move |this, cx| {
            if let Err(why) = job.await {
                let _ = this.update(cx, |this, cx| {
                    this.note = Some(why);
                    cx.notify();
                });
            }
        })
        .detach();
    }
}
