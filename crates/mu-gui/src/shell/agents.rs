//! The agent list: the poll of `mu agent list` and the session sources, the rows it shows, the observers behind them,
//! and what its rows ask of the window (open, take over, message, stop). Opening a row makes or finds a session.
use super::*;
use crate::settings::config;
use crate::settings::model::Choice;
use crate::ux::Confirmed;
use crate::views::agents::{Head, Row as ListRow, Update};
use gpui::Task;
use mu_base::config::Word;

/// What a row key names.
enum AgentTarget {
    Local(String),
    Remote((String, String)),
}

/// Whether a tab of `columns` columns can take one more while each stays `min` points wide, in a window of `width`
/// points less the bars that are open (each with its divider).
pub(super) fn fits(width: f32, bars: (bool, bool), columns: usize, min: usize) -> bool {
    let mut room = width;
    if bars.0 {
        room -= metrics::LEFT_BAR_W + metrics::DIVIDER;
    }
    if bars.1 {
        room -= metrics::RIGHT_BAR_W + metrics::DIVIDER;
    }
    room / (columns + 1) as f32 >= min as f32
}

impl Shell {
    /// The session sources `[sessions] sources` names: each poll reads their rows. Call it before `start_polling`.
    pub fn set_sources(&mut self, sources: Vec<Vec<String>>) {
        self.sources = sources;
    }

    /// Shows the agent list in the left bar, beside the session (the first window's layout).
    pub fn show_agent_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tab_mut().toggle_bar(Side::Left, ViewKind::Agents);
        self.after_change(window, cx);
    }

    /// Opens the left sidebar if hidden (with the agent list when empty) and moves keyboard focus directly to it.
    pub(super) fn focus_left_bar(&mut self) -> ux::Outcome {
        let tab = self.tab_mut();
        if tab.left_on && tab.focus == Focus::Bar(Side::Left) {
            return Err(Refusal::new("The left sidebar has the focus already."));
        }
        if !tab.left_on {
            tab.toggle_bar(Side::Left, ViewKind::Agents);
        }
        tab.set_focus(Focus::Bar(Side::Left));
        Ok(())
    }

    /// Sets the sidebar's scope filter (`All` / `Live` / `Tab` / `Project`).
    pub(crate) fn set_agent_scope(&mut self, scope: AgentScope, cx: &mut Context<Self>) {
        self.opts.gui.agent_list = scope;
        self.save_choice(Choice::AgentList, scope.word(), cx);
    }

    /// Cycles the sidebar's scope filter (`Tab` → `Live` → `Project` → `All` → `Tab`).
    pub(super) fn cycle_agent_scope(&mut self, cx: &mut Context<Self>) {
        let next = match self.opts.gui.agent_list {
            AgentScope::Tab => AgentScope::Live,
            AgentScope::Live => AgentScope::Project,
            AgentScope::Project => AgentScope::All,
            AgentScope::All => AgentScope::Tab,
        };
        self.set_agent_scope(next, cx);
    }

    /// Cycles the sidebar's grouping (`State` → `Project` → `None` → `State`).
    pub(super) fn cycle_agent_group(&mut self, cx: &mut Context<Self>) {
        let next = match self.opts.gui.agent_group {
            AgentGroup::State => AgentGroup::Project,
            AgentGroup::Project => AgentGroup::None,
            AgentGroup::None => AgentGroup::State,
        };
        self.opts.gui.agent_group = next;
        self.save_choice(Choice::AgentGroup, next.word(), cx);
    }

    /// Writes the list's scope or grouping to `[gui]`, so it is the same at the next start. A write that fails says so.
    fn save_choice(&mut self, c: Choice, word: &'static str, cx: &mut Context<Self>) {
        if !self.persist {
            return;
        }
        let path = paths::config_path();
        let saved = guard::spawn(cx.background_executor(), move || config::write_choice(&path, c, word));
        cx.spawn(async move |this, cx| {
            if let Err(why) = saved.await {
                ux::gone::update(&this, cx, |this, cx| {
                    this.note = Some(format!("The agent list setting was not saved: {why}").into());
                    cx.notify();
                });
            }
        })
        .detach();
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
            ux::gone::update_in(&this, cx, |this, window, cx| this.polled(generation, polled, window, cx));
        })
        .detach();
    }

    /// A poll's result: the rows are replaced (a failed `mu agent list` keeps the last ones), and the observers
    /// follow the listed agents that no tile shows.
    pub(super) fn polled(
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
        let (before, note) = (self.listing(cx), self.roster.note.clone());
        let had_recent = recent.is_some();
        if let Some(recent) = recent {
            self.roster.recent = recent;
        }
        match local {
            Ok(rows) => {
                // If a previously live local agent disappeared, refresh Recent on the next poll so it shows up
                // promptly as resumable instead of waiting up to RECENT_EVERY (30 s).
                let disappeared = self.roster.local.iter().any(|old| !rows.iter().any(|cur| cur.id == old.id));
                if disappeared && !had_recent {
                    self.recent_at = None;
                }
                self.roster.local = rows;
                self.roster.note = None;
            }
            Err(why) => self.roster.note = Some(why),
        }
        self.roster.remote = remote.rows;
        self.roster.actions = remote.actions;
        self.roster.targets = remote.targets;
        self.roster.maintain = remote.maintain;
        self.feed_places(cx);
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
        // A poll that finds what it found before leaves the window as it is: it comes every 2 s, and a redraw of a
        // long transcript each time is most of an idle window's CPU.
        if self.listing(cx) != before || self.roster.note != note {
            self.after_change(window, cx);
        }
    }

    /// The drafts' host and folder pop-ups offer what the last poll lists.
    pub(super) fn feed_places(&self, cx: &mut Context<Self>) {
        let places = crate::places::Places::of(&self.roster);
        for (key, view) in &self.sessions {
            let updatable = self.offers_update(view.read(cx).host_name());
            let restartable = self.is_restartable_remote(*key);
            view.update(cx, |v, cx| {
                v.set_places(places.clone(), cx);
                v.set_updatable(updatable, cx);
                v.set_restartable(restartable, cx);
            });
        }
    }

    /// The agents the session tiles show, by id.
    fn tiled_agents(&self, cx: &App) -> Vec<String> {
        self.sessions.values().filter_map(|v| v.read(cx).agent_id().map(str::to_string)).collect()
    }

    /// The row key of the session shown in the active tab's focused tile (or the last focused tile while a bar has
    /// the focus), if `rows` lists it.
    pub(super) fn focused_row_key(&self, rows: &[ListRow], cx: &App) -> Option<String> {
        let key = self.tab().last_session.filter(|k| self.tab().tiles.values().any(|v| v.session() == Some(*k)))?;
        let view = self.sessions.get(&key)?;
        let s = view.read(cx);
        let draft = s.is_draft().then(|| format!("{}{}", watch::DRAFT_KEY, key.0));
        let mut candidates =
            self.opened.get(&key).cloned().into_iter().chain(s.agent_id().map(str::to_string)).chain(draft);
        candidates.find_map(|c| rows.iter().find(|r| r.key == c).map(|r| r.key.clone()))
    }

    /// The rows the list shows now: the last poll's, with what each tile (else each observer) says of its agent.
    pub(super) fn listing(&self, cx: &App) -> Listing {
        if let Some(rows) = &self.fixed_rows {
            return rows.clone();
        }
        let mut shown = HashMap::new();
        for (key, view) in &self.sessions {
            let s = view.read(cx);
            let tile = watch::Shown {
                running: s.running() || s.jobs_active(),
                waiting: s.needs_you(),
                waiting_since: self.waiting.get(key).copied(),
                cost: s.agent().status.cost,
                title: s.named_title(),
                fresh: s.awaiting_first_message(),
            };
            // A remote agent's tile has no agent id of its own: it is known by the row that opened it.
            if let Some(row) = self.opened.get(key) {
                shown.insert(row.clone(), tile.clone());
            }
            if let Some(id) = s.agent_id() {
                shown.insert(id.to_string(), tile);
            }
        }
        let observers = self.watch.read(cx);
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        let home = paths::home().display().to_string();
        // gate: allow(swallowed-error) an agent not observed yet has the blank status
        let facts = |id: &str| observers.status(id).unwrap_or_default();
        let mut all_rows = watch::rows(&self.roster, facts, &shown, &home, now);
        // Include parked draft sessions (displaced when switching sessions) so switching away from a draft never loses it.
        for &key in &self.parked_drafts {
            let Some(view) = self.sessions.get(&key) else { continue };
            let s = view.read(cx);
            if !s.has_draft_content(cx) {
                continue;
            }
            let text = s.composer_text(cx);
            let title = watch::session_title(None, &text).unwrap_or_else(|| watch::NEW_SESSION.into());
            let project = watch::project(&s.cwd().display().to_string(), &home);
            all_rows.push(ListRow {
                key: format!("{}{}", watch::DRAFT_KEY, key.0),
                title,
                host: "here".into(),
                attached: "here".into(),
                ran: "draft".into(),
                cost: String::new(),
                state: crate::views::AgentState::Idle,
                project,
                started: now,
                waiting_since: None,
                recent: false,
                fresh: false,
            });
        }
        let rows = self.in_scope(all_rows, &home, cx);
        let focused = self.focused_row_key(&rows, cx);
        let mut listing = Listing::of(rows);
        listing.focused = focused;
        listing.updates = self.update_rows();
        listing.shape = AgentShape {
            scope: self.opts.gui.agent_list,
            group: self.opts.gui.agent_group,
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
                let mut keys: Vec<String> = self
                    .tab()
                    .sessions()
                    .into_iter()
                    .filter_map(|k| {
                        let opened = self.opened.get(&k).cloned();
                        opened.or_else(|| {
                            let s = self.sessions.get(&k)?.read(cx);
                            if s.is_draft() {
                                Some(format!("{}{}", watch::DRAFT_KEY, k.0))
                            } else {
                                s.agent_id().map(str::to_string)
                            }
                        })
                    })
                    .collect();
                for &k in &self.parked_drafts {
                    keys.push(format!("{}{}", watch::DRAFT_KEY, k.0));
                }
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
    pub(super) fn jump_to_agent(&mut self, n: usize, window: &mut Window, cx: &mut Context<Self>) -> ux::Outcome {
        let Some(key) = self.jump_rows(cx).get(n).cloned() else {
            return Err(Refusal::new(format!("The agent list has no agent {}.", n + 1)));
        };
        self.open_agent(&key, false, None, window, cx);
        Ok(())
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
        self.open_agent_as(key, take, draft, None, window, cx);
    }

    /// `open_agent` with a one-off placement: `how` instead of `[gui] open_session`.
    pub(super) fn open_agent_as(
        &mut self,
        key: &str,
        take: bool,
        draft: Option<String>,
        how: Option<OpenSession>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let session = match self.session_of_row(key, cx) {
            Some(s) => {
                if take && self.sessions.get(&s).is_some_and(|v| v.read(cx).is_observing()) {
                    self.take_over_session(s, key, window, cx);
                }
                s
            }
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
        self.open_session(session, how, window, cx);
        self.after_change(window, cx);
    }

    /// Reattaches an already-open observer session as controller, taking control immediately.
    fn take_over_session(&mut self, session: SessionKey, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let local_id = self
            .roster
            .local
            .iter()
            .find(|r| r.id == key)
            .map(|r| r.id.clone())
            .or_else(|| self.sessions.get(&session).and_then(|v| v.read(cx).agent_id().map(str::to_string)));
        let (link, id) = if let Some(id) = local_id {
            (launch::link_to(&launch::mu_binary(), &id), Some(id))
        } else if let Some(row) = self.roster.remote.iter().find(|r| watch::row_key(r) == key) {
            match remote_link(row) {
                Ok(link) => (link, None),
                Err(why) => {
                    self.note = Some(why.into());
                    return;
                }
            }
        } else if let Some(a) = self.remote_tiles.get(&session).and_then(|s| s.attach.as_ref()) {
            (attach_link_of(&a.command, a.helper.as_deref(), a.state_key.as_deref()), None)
        } else {
            self.note = Some(format!("{key} is not listed any more").into());
            return;
        };
        self.attach_link_taking(session, id, link, window, cx);
    }

    /// The session that shows the row `key`: a draft by its key, one the list opened, or one attached to that agent.
    pub(super) fn session_of_row(&self, key: &str, cx: &App) -> Option<SessionKey> {
        // gate: allow(swallowed-error) a key that is not a draft's number is another row's: it is looked up below
        if let Some(id) = key.strip_prefix(watch::DRAFT_KEY).and_then(|s| s.parse::<u64>().ok()) {
            let k = SessionKey(id);
            return self.sessions.contains_key(&k).then_some(k);
        }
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
        let local = self.roster.local.iter().find(|r| r.id == key).map(|r| r.id.clone());
        let remote = self.roster.remote.iter().find(|r| watch::row_key(r) == key);
        let mut machine = None;
        let mut saved = None;
        let (link, id) = if let Some(id) = local {
            (launch::link_to(&launch::mu_binary(), &id), Some(id))
        } else if let Some(row) = remote {
            machine = Some(row.host_label().to_string());
            saved = saved_remote(row);
            match remote_link(row) {
                Ok(link) => (link, None),
                Err(why) => {
                    self.note = Some(why.into());
                    return None;
                }
            }
        } else {
            self.note = Some(format!("{key} is not listed any more").into());
            return None;
        };
        let session = self.new_session(window, cx);
        if let (Some(name), Some(view)) = (machine, self.sessions.get(&session)) {
            view.update(cx, |v, _| v.set_host_name(name));
        }
        self.opened.insert(session, key.to_string());
        if let Some(saved) = saved {
            self.remote_tiles.insert(session, saved);
        }
        if take {
            self.attach_link_taking(session, id, link, window, cx);
        } else {
            self.attach_link(session, id, link, Role::Observe, window, cx);
        }
        self.restore_composer_draft(session, key, window, cx);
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
        let session = self.new_session(window, cx);
        if let Some(view) = self.sessions.get(&session) {
            view.update(cx, |v, _| v.set_resume_target(path.clone(), cwd.clone()));
        }
        self.starting.insert(session, Instant::now());
        let mu = launch::mu_binary();
        cx.spawn_in(window, async move |this, cx| {
            let started = guard::spawn(cx.background_executor(), move || {
                let cwd = cwd.filter(|c| guard::is_dir(c)).unwrap_or_else(paths::home);
                // An agent that already holds the file (one an earlier app run left, or one the roster had not
                // listed yet) is attached to, not recorded: it is not this start's to stop on quit.
                match launch::session_holder(&mu, &path) {
                    Some(id) => Ok((id, mu)),
                    None => start_recorded(mu, |mu| launch::resume_agent(mu, &cwd, &path)),
                }
            })
            .await;
            ux::gone::update_in(&this, cx, |this, window, cx| match started {
                Ok((id, mu)) => this.attach(session, id, true, &mu, window, cx),
                Err(why) => this.failed(session, why, window, cx),
            });
        })
        .detach();
        session
    }

    /// Opens the session `key`, the one way every entry point does (the list, the number keys, the palette, the
    /// floating panel). A tile that shows it, in whichever tab, takes the focus and its tab comes forward. Else it
    /// goes where `how`, or `[gui] open_session`, says; an untouched empty draft is filled in place rather than
    /// left beside it.
    pub(super) fn open_session(
        &mut self,
        key: SessionKey,
        how: Option<OpenSession>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
            return tab.set_focus(Focus::Bar(Side::Left));
        }
        if tab.right.as_ref().is_some_and(|b| b.views.contains(&kind)) {
            return tab.set_focus(Focus::Bar(Side::Right));
        }
        let target = self.open_target();
        let blank = self.is_blank_draft(self.tab().tiles.get(&target), cx);
        match how.unwrap_or(self.opts.gui.open_session) {
            OpenSession::Fit if blank => self.replace_tile(target, kind, cx),
            OpenSession::Fit => {
                let tab = self.tab();
                let (left, right) = (tab.left_on && tab.left.is_some(), tab.right_on && tab.right.is_some());
                let width = f32::from(window.viewport_size().width) / crate::zoom::factor(window);
                if fits(width, (left, right), tab.columns(), self.opts.gui.min_tile_width) {
                    self.tab_mut().fit(kind);
                } else {
                    self.push_tab(kind);
                }
            }
            OpenSession::Split if blank => self.replace_tile(target, kind, cx),
            OpenSession::Split => {
                let tab = self.tab_mut();
                tab.set_focus(Focus::Tile(target));
                tab.split(None, kind);
            }
            OpenSession::Tab if blank && self.tab().tiles.len() == 1 => self.replace_tile(target, kind, cx),
            OpenSession::Tab => self.push_tab(kind),
            OpenSession::Replace => {
                let id = self.replace_target();
                self.replace_tile(id, kind, cx);
            }
        }
    }

    /// The tile an opened session goes by: the focused one, else the one focused last (while a bar has the focus).
    fn open_target(&self) -> TileId {
        let tab = self.tab();
        tab.focused_tile()
            .or(tab.last_focused_tile)
            .filter(|i| tab.tiles.contains_key(i))
            .unwrap_or_else(|| tab.root.first_leaf())
    }

    /// The tile a replacing open takes. A follow-focus view (an unpinned review, plan or files, or jobs) stays open and
    /// follows the new session, so the session it shows is replaced instead.
    fn replace_target(&self) -> TileId {
        let tab = self.tab();
        let target = self.open_target();
        let follows = matches!(
            tab.tiles.get(&target),
            Some(
                ViewKind::Review { pinned: false, .. }
                    | ViewKind::Plan { pinned: false, .. }
                    | ViewKind::Files { pinned: false, .. }
                    | ViewKind::Jobs { .. }
            )
        );
        let shown = tab.last_session.map(ViewKind::Session).and_then(|k| tab.tiles.iter().find(|(_, v)| **v == k));
        match shown {
            Some((id, _)) if follows => *id,
            _ => target,
        }
    }

    /// A draft tile that holds nothing yet: opening a session in it loses nothing.
    fn is_blank_draft(&self, kind: Option<&ViewKind>, cx: &App) -> bool {
        let Some(ViewKind::Session(k)) = kind else { return false };
        self.sessions.get(k).is_some_and(|v| {
            let v = v.read(cx);
            v.is_draft() && !v.has_draft_content(cx)
        })
    }

    /// `kind` takes the tile `id` and the focus; a displaced draft with text is parked.
    fn replace_tile(&mut self, id: TileId, kind: ViewKind, cx: &App) {
        let tab = self.tab_mut();
        let prev = tab.tiles.insert(id, kind.clone());
        tab.set_focus(Focus::Tile(id));
        self.park_displaced_draft(prev, &kind, cx);
    }

    /// Puts `kind` in the tile an open goes by. `false` when the tab has no tile.
    #[cfg(test)]
    pub(super) fn put_in_tile(&mut self, kind: ViewKind, cx: &App) -> bool {
        if self.tab().tiles.is_empty() {
            return false;
        }
        let id = self.open_target();
        self.replace_tile(id, kind, cx);
        true
    }

    /// What the list asks of the window: a row opens, is taken over or gets a message, or its turn stops or it ends.
    pub(super) fn agents_action(&mut self, outcome: AgentOutcome, window: &mut Window, cx: &mut Context<Self>) {
        match outcome {
            AgentOutcome::Close => {
                let done = self.close_focused();
                self.refused(done);
            }
            AgentOutcome::Head(head) => match head {
                Head::Fold(group) => {
                    if !self.agent_shape.folded.remove(&group) {
                        self.agent_shape.folded.insert(group);
                    }
                }
                Head::More(group) => {
                    if !self.agent_shape.more.remove(&group) {
                        self.agent_shape.more.insert(group);
                    }
                }
                Head::Scope(scope) => self.set_agent_scope(scope, cx),
                Head::CycleGroup => self.cycle_agent_group(cx),
                Head::Update(remote) => {
                    let names = match remote {
                        Some(name) => vec![name],
                        None => self.update_rows().into_iter().map(|u| u.remote).collect(),
                    };
                    self.update_remotes(names, None, window, cx);
                }
            },
            AgentOutcome::CycleScope => self.cycle_agent_scope(cx),
            AgentOutcome::CycleGroup => self.cycle_agent_group(cx),
            AgentOutcome::Open(key) => self.open_agent(&key, false, None, window, cx),
            AgentOutcome::OpenAs(key, how) => self.open_agent_as(&key, false, None, Some(how), window, cx),
            AgentOutcome::Take(key) => {
                // Taking an agent another connection controls ends that connection's control: asked first.
                let controller =
                    self.roster.local.iter().find(|r| r.id == key).and_then(|r| r.client.clone()).or_else(|| {
                        self.roster.remote.iter().find(|r| watch::row_key(r) == key).and_then(|r| r.live.client.clone())
                    });
                match controller {
                    Some(c) => {
                        let detail = format!("{} controls this agent now. Taking it over ends their control.", c.host);
                        self.confirm(
                            window,
                            cx,
                            "Take over this agent?",
                            &detail,
                            "Take Over",
                            move |this, _, window, cx| {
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
                    self.confirm(window, cx, "Stop this turn?", detail, "Stop Turn", move |this, _, _, cx| {
                        let done = this.cancel_turn_of(&key, cx);
                        this.refused(done);
                        cx.notify();
                    });
                } else {
                    let done = self.cancel_turn_of(&key, cx);
                    self.refused(done);
                }
            }
            AgentOutcome::Terminate(key) => {
                // gate: allow(swallowed-error) a key that is not a draft's number is an agent's: it is stopped below
                if let Some(id) = key.strip_prefix(watch::DRAFT_KEY).and_then(|s| s.parse::<u64>().ok()) {
                    self.confirm(
                        window,
                        cx,
                        "Discard this draft?",
                        "The unsent text is lost.",
                        "Discard Draft",
                        move |this, _, _, cx| {
                            this.parked_drafts.remove(&SessionKey(id));
                            cx.notify();
                        },
                    );
                } else {
                    let done = self.stop_agent_of(&key, cx);
                    self.refused(done);
                }
            }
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
        then: impl FnOnce(&mut Self, Confirmed, &mut Window, &mut Context<Self>) + 'static,
    ) {
        crate::ux::confirm(window, cx, crate::ux::Alert::new(title, detail, ok), then);
    }

    /// The tile menu's `Stop Agent`: the agent of the session `key` exits.
    pub(super) fn stop_session_agent(&mut self, key: SessionKey, cx: &mut Context<Self>) -> ux::Outcome {
        let Some(id) = self.sessions.get(&key).and_then(|v| v.read(cx).agent_id().map(str::to_string)) else {
            return Err(Refusal::new("This session has no agent to stop."));
        };
        self.stop_agent_of(&id, cx)
    }

    /// The agent `key` names: this machine's, by id (an agent no row lists yet, one a tile just started, is still
    /// this machine's), or a row of another machine, by its remote name.
    fn agent_target(&self, key: &str) -> ux::Outcome<AgentTarget> {
        let remote = self.roster.remote.iter().find(|r| watch::row_key(r) == key).map(watch::remote_key);
        let local = self
            .roster
            .local
            .iter()
            .find(|r| r.id == key)
            .map(|r| r.id.clone())
            .or_else(|| remote.is_none().then(|| key.to_string()));
        match (local, remote) {
            (Some(id), _) => Ok(AgentTarget::Local(id)),
            (None, Some(name)) => Ok(AgentTarget::Remote(name)),
            (None, None) => Err(Refusal::new("That agent is not listed any more.")),
        }
    }

    /// The command a remote row offers for `action`.
    fn remote_action(&self, name: &(String, String), action: &str) -> ux::Outcome<Vec<String>> {
        self.roster
            .actions
            .get(name)
            .and_then(|a| a.argv(action).cloned())
            .ok_or_else(|| Refusal::failed(format!("This row offers no {action}; the list may be out of date.")))
    }

    /// Runs `job` in the background and shows its failure in the status bar.
    fn report_job(&mut self, job: Task<Result<(), String>>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            if let Err(why) = job.await {
                ux::gone::update(&this, cx, |this, cx| {
                    this.note = Some(why.into());
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// `/remote [new <remote> [folder] | stop | cancel | attach <id> | notify <id> <text>]`, typed in the tile `key`:
    /// the agents of the remotes, listed, started, opened and acted on by id. What it has to say goes to that tile.
    pub(super) fn remote_command(&mut self, key: SessionKey, arg: &str, window: &mut Window, cx: &mut Context<Self>) {
        const USAGE: &str = "Usage: /remote [new <remote> [folder] | update [<remote>] | stop <id> | cancel <id> | attach <id> | notify <id> <text>]";
        let arg = arg.trim();
        let (verb, rest) = arg.split_once(char::is_whitespace).map_or((arg, ""), |(v, r)| (v, r.trim()));
        match verb {
            "" | "list" => {
                let done = self.focus_left_bar();
                self.refused(done);
                self.after_change(window, cx);
            }
            "new" => self.remote_new(key, rest, window, cx),
            "update" => self.remote_update(key, rest, window, cx),
            "stop" | "cancel" => match self.remote_row(rest) {
                Ok(row) if verb == "cancel" => {
                    let detail = "The agent's turn stops where it is. The agent stays.";
                    self.confirm(window, cx, "Stop this turn?", detail, "Stop Turn", move |this, _, _, cx| {
                        let done = this.cancel_turn_of(&row, cx);
                        this.refused(done);
                        cx.notify();
                    });
                }
                Ok(row) => {
                    let done = self.stop_agent_of(&row, cx);
                    self.refused(done);
                }
                Err(e) => self.tell(key, &e, cx),
            },
            "attach" => match self.remote_row(rest) {
                Ok(row) => self.open_agent(&row, false, None, window, cx),
                Err(e) => self.tell(key, &e, cx),
            },
            "notify" => {
                let (id, text) = rest.split_once(char::is_whitespace).map_or((rest, ""), |(i, t)| (i, t.trim()));
                if text.is_empty() {
                    return self.tell(key, "Usage: /remote notify <id> <text>", cx);
                }
                match self.remote_row(id) {
                    Ok(row) => self.notify_remote(key, &row, text.to_string(), cx),
                    Err(e) => self.tell(key, &e, cx),
                }
            }
            _ => self.tell(key, USAGE, cx),
        }
    }

    /// The remote `host` offers an `update` command.
    pub(super) fn offers_update(&self, host: &str) -> bool {
        self.roster.maintain.get(host).is_some_and(|m| m.update.is_some())
    }

    /// The Updates card's rows: the remotes that offer an update and have agents on an older build, by name.
    pub(super) fn update_rows(&self) -> Vec<Update> {
        let mut rows: Vec<Update> = self
            .roster
            .maintain
            .iter()
            .filter(|(_, m)| m.update.is_some() && m.stale_agents > 0)
            .map(|(name, m)| Update {
                remote: name.clone(),
                what: format!("{} on an older build", ux::copy::count(m.stale_agents, "agent", "agents")),
                running: self.updating.contains(name),
            })
            .collect();
        rows.sort_by(|a, b| a.remote.cmp(&b.remote));
        rows
    }

    /// `/remote update [<remote>]`: the update of `name`, or of every remote that offers one.
    fn remote_update(&mut self, key: SessionKey, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let mut offering: Vec<String> =
            self.roster.maintain.iter().filter(|(_, m)| m.update.is_some()).map(|(n, _)| n.clone()).collect();
        offering.sort();
        let names = match name {
            "" | "--all" => offering,
            one if offering.iter().any(|n| n == one) => vec![one.to_string()],
            one => {
                return self.tell(
                    key,
                    &format!("{one} offers no update. Remotes that do: {}.", offering.join(", ")),
                    cx,
                );
            }
        };
        if names.is_empty() {
            return self.tell(key, "No remote offers an update.", cx);
        }
        self.update_remotes(names, None, window, cx);
    }

    /// Runs the update of each of `remotes` off the UI thread, one command each, at once. A remote whose update runs
    /// already is left alone. Each says how it ended in the status bar and the agent list polls again; the tile
    /// `tile` (a wire mismatch's `Update`) attaches again when its remote updated, else says why not.
    pub(super) fn update_remotes(
        &mut self,
        remotes: Vec<String>,
        tile: Option<SessionKey>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let remotes: Vec<String> = remotes.into_iter().filter(|r| self.updating.insert(r.clone())).collect();
        if remotes.is_empty() {
            self.note = Some("An update is running already.".into());
            return;
        }
        self.note = Some(format!("Updating {}…", remotes.join(", ")).into());
        self.push_listing(cx);
        for name in remotes {
            let known = self.roster.maintain.clone();
            let args = MaintainArgs { verb: "update".into(), remote: Some(name.clone()), args: Vec::new() };
            let generation = self.profile_generation;
            cx.spawn_in(window, async move |this, cx| {
                let done = guard::spawn(cx.background_executor(), move || maintain_blocking(known, args)).await;
                ux::gone::update_in(&this, cx, |this, window, cx| {
                    if this.profile_generation != generation {
                        return;
                    }
                    this.updated(&name, tile, done, window, cx);
                });
            })
            .detach();
        }
    }

    /// The update of `name` ended: the status bar says how, and the lists read the remote again.
    fn updated(
        &mut self,
        name: &str,
        tile: Option<SessionKey>,
        done: Result<Vec<MaintainResult>, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.updating.remove(name);
        let (ok, text) = match done.map(|mut r| r.pop()) {
            Ok(Some(r)) => (r.ok, r.text),
            Ok(None) => (false, format!("{name} printed no result")),
            Err(why) => (false, why),
        };
        self.note = Some(if ok { text.clone() } else { format!("Update of {name} failed: {text}") }.into());
        if let Some(key) = tile {
            if ok {
                self.reattach(key, window, cx);
            } else {
                self.tell(key, &format!("Update of {name} failed: {text}"), cx);
            }
        }
        self.push_listing(cx);
        self.poll(window, cx);
        self.after_change(window, cx);
    }

    /// Says `text` in the tile `key`, as a notice.
    fn tell(&self, key: SessionKey, text: &str, cx: &mut Context<Self>) {
        if let Some(view) = self.sessions.get(&key) {
            view.update(cx, |v, cx| {
                v.say(text);
                cx.notify();
            });
        }
    }

    /// The list key of the remote agent `id` names: its id as the source gave it, that with its remote in front
    /// (`dev-vm/abc`), or the start of either when only one agent has it.
    fn remote_row(&self, typed: &str) -> Result<String, String> {
        if typed.is_empty() {
            return Err("Name an agent: its id, or `remote/id`".into());
        }
        let keys = |matches: &dyn Fn(&str) -> bool| -> Vec<String> {
            self.roster
                .remote
                .iter()
                .filter(|r| matches(&r.agent_id()) || matches(&watch::row_key(r)))
                .map(watch::row_key)
                .collect()
        };
        let mut hits = keys(&|s| s == typed);
        if hits.is_empty() {
            hits = keys(&|s| s.starts_with(typed));
        }
        match hits.as_slice() {
            [one] => Ok(one.clone()),
            [] => Err(format!("No agent on a remote matches {typed}.")),
            _ => Err(format!("More than one agent matches {typed}: write its remote and id, `remote/id`.")),
        }
    }

    /// `/remote new <remote> [folder]`: a tab with a draft that starts on `remote`, in `folder` or where an agent
    /// last ran there. The first message starts it.
    fn remote_new(&mut self, key: SessionKey, rest: &str, window: &mut Window, cx: &mut Context<Self>) {
        let mut words = rest.split_whitespace();
        let (Some(name), folder, None) = (words.next(), words.next(), words.next()) else {
            return self.tell(key, "Usage: /remote new <remote> [folder]", cx);
        };
        if !self.roster.targets.contains_key(name) {
            let mut known: Vec<&str> = self.roster.targets.keys().map(String::as_str).collect();
            known.sort_unstable();
            let known = if known.is_empty() { "none can start agents".to_string() } else { known.join(", ") };
            return self.tell(key, &format!("No remote named {name} can start an agent here ({known})."), cx);
        }
        let draft = self.new_draft_tab(window, cx);
        if let Some(view) = self.sessions.get(&draft) {
            let host = DraftHost::Remote(name.to_string());
            view.update(cx, |v, cx| v.set_draft_host(host, folder.map(PathBuf::from), cx));
        }
    }

    /// `/remote notify`: the source's `notify` command, with the text on its stdin. What it prints is the answer.
    fn notify_remote(&mut self, key: SessionKey, row: &str, text: String, cx: &mut Context<Self>) {
        let Some(name) = self.roster.remote.iter().find(|r| watch::row_key(r) == row).map(watch::remote_key) else {
            return;
        };
        let Some(argv) = self.roster.actions.get(&name).and_then(|a| a.argv("notify").cloned()) else {
            return self.tell(key, &format!("{} offers no notify for its agents.", name.0), cx);
        };
        let job = guard::spawn(cx.background_executor(), move || run_blocking_with(&argv, Some(text)));
        cx.spawn(async move |this, cx| {
            let said = match job.await {
                Ok(line) => line,
                Err(why) => why,
            };
            ux::gone::update(&this, cx, |this, cx| this.tell(key, &said, cx));
        })
        .detach();
    }

    /// `S`: the agent exits, for a local agent, or the row's own stop on another machine.
    fn stop_agent_of(&mut self, key: &str, cx: &mut Context<Self>) -> ux::Outcome {
        let job = match self.agent_target(key)? {
            AgentTarget::Local(id) => {
                let mu = launch::mu_binary();
                // gate: allow(destructive-without-confirmed) stopping an agent is routine and its conversation stays on disk
                guard::spawn(cx.background_executor(), move || launch::stop_agent(&mu, &id))
            }
            AgentTarget::Remote(name) => {
                let argv = self.remote_action(&name, "stop")?;
                // gate: allow(destructive-without-confirmed) stopping an agent is routine and its conversation stays on disk
                guard::spawn(cx.background_executor(), move || run_blocking(&argv).map(drop))
            }
        };
        self.report_job(job, cx);
        Ok(())
    }

    /// `s`: the turn stops, for a local agent, or the row's own cancel on another machine. Asked first only when a
    /// turn runs (`AgentOutcome::Cancel`).
    fn cancel_turn_of(&mut self, key: &str, cx: &mut Context<Self>) -> ux::Outcome {
        let job = match self.agent_target(key)? {
            AgentTarget::Local(id) => {
                let mu = launch::mu_binary();
                // gate: allow(destructive-without-confirmed) the callers ask when a turn runs; an idle agent has no turn to lose
                guard::spawn(cx.background_executor(), move || launch::cancel_agent(&mu, &id))
            }
            AgentTarget::Remote(name) => {
                let argv = self.remote_action(&name, "cancel")?;
                // gate: allow(destructive-without-confirmed) the callers ask when a turn runs; an idle agent has no turn to lose
                guard::spawn(cx.background_executor(), move || run_blocking(&argv).map(drop))
            }
        };
        self.report_job(job, cx);
        Ok(())
    }
}
