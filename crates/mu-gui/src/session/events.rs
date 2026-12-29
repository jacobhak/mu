//! What the agent and the bridge send, applied to the session: the bridge's messages, the agent's events through the
//! reducer, and what the reducer leaves for the window (requests, images, the working directory, lists).
use super::*;
use crate::ux::secret::Secret;
use mu_base::events::{JobKind, SubagentState, SubagentStatus};
use mu_base::lifecycle::{SESSION_CHANGED, SessionRow};
use mu_front::host::sessions::{SESSION_COST, Spend, SubagentRef, TAIL_READ, TREE_COST, TailArgs, TailDelta, TreeArgs};
use mu_front::limits::{CHILD_USAGE_FINAL_READS, CHILD_USAGE_POLL};

#[derive(Clone, Copy, Default)]
struct UsageTail {
    offset: u64,
    caught_up: bool,
    usage: ChildUsage,
}

#[derive(Clone, Copy, Default, PartialEq)]
struct ChildUsage {
    cost: Option<f64>,
    tokens: Option<u64>,
    context: Option<u64>,
}

impl ChildUsage {
    fn apply(self, agent: &mut AgentView, name: &str) {
        agent.subagent_usage(name, self.cost, self.tokens, self.context);
    }
}

async fn usage_read<T: serde::de::DeserializeOwned>(
    host: &HostProxy,
    name: &str,
    args: serde_json::Value,
) -> Option<T> {
    // gate: allow(swallowed-error) a busy reader or missing session leaves the last known estimate in place
    host.call(name, args).await.ok().and_then(|v| serde_json::from_value(v).ok())
}

impl UsageTail {
    fn append(&mut self, delta: TailDelta) {
        if delta.reset {
            self.usage = ChildUsage::default();
        }
        self.offset = delta.offset;
        self.caught_up = delta.caught_up;
        self.usage.context = delta.context.or(self.usage.context);
        if self.usage.context.is_some() || delta.tokens != 0 || delta.cost != 0.0 {
            self.usage.cost = Some(self.usage.cost.unwrap_or(0.0) + delta.cost);
            self.usage.tokens = Some(self.usage.tokens.unwrap_or(0).saturating_add(delta.tokens));
        }
    }

    /// Whether the offset advanced or reset, or `None` when the host call fails.
    async fn read(&mut self, host: &HostProxy, path: &Path) -> Option<bool> {
        let args =
            json!(TailArgs { path: path.to_owned(), offset: self.offset, caught_up: self.caught_up, messages: false });
        let delta: TailDelta = usage_read(host, TAIL_READ, args).await?;
        let progressed = delta.reset || self.offset != delta.offset;
        self.append(delta);
        Some(progressed)
    }

    async fn finish(&mut self, host: &HostProxy, path: &Path) -> ChildUsage {
        // An unreadable file echoes the requested caught_up flag. Require a fresh EOF.
        self.caught_up = false;
        for _ in 0..CHILD_USAGE_FINAL_READS {
            match self.read(host, path).await {
                Some(_) if self.caught_up => return self.usage,
                Some(true) => continue,
                _ => break,
            }
        }
        let cost = usage_read(host, SESSION_COST, json!(path)).await;
        ChildUsage { cost, ..ChildUsage::default() }
    }
}

/// Whether a list read from the host can be used as it is.
#[derive(Clone, Copy, Default, PartialEq)]
enum Load {
    /// Never read, or it may have changed since.
    #[default]
    Stale,
    Reading,
    Fresh,
}

/// The composer's lists are read from the host when first used. A reply from before an epoch changed is dropped.
#[derive(Default)]
pub(super) struct Lists {
    commands: Load,
    commands_epoch: u64,
    models: Load,
    models_epoch: u64,
    /// Counts the hosts the tile has had: a visibility change answered by one it left is dropped.
    hosts: u64,
    /// Visibility changes sent. A list read before the latest one does not say what is hidden.
    writes: u64,
    /// The model sources are being refreshed.
    sources: bool,
    /// A draft's typed `/model @role` waiting for the host's configured value.
    pub(super) role: Option<String>,
    /// Thinking levels to cycle once listed.
    cycles: u32,
    /// The model picker is opening on the list just read; `true` if the sources were refreshed for it.
    opened_by_read: Option<bool>,
}

impl Lists {
    pub(super) fn reset(&mut self) {
        *self = Lists {
            commands_epoch: self.commands_epoch + 1,
            models_epoch: self.models_epoch + 1,
            hosts: self.hosts + 1,
            ..Lists::default()
        };
    }
}

pub(super) struct UsageRead {
    path: PathBuf,
    tail: UsageTail,
    final_read: bool,
    _task: Task<()>,
}

impl SessionView {
    #[cfg(any(test, feature = "shots"))]
    pub fn on_out(&mut self, out: SessionOut, window: &mut Window, cx: &mut Context<Self>) {
        self.on_batch([out], window, cx);
    }

    pub(super) fn on_batch(
        &mut self,
        batch: impl IntoIterator<Item = SessionOut>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut queued = self.animating
            && self.pace() == Pace::Reveal
            && self.conn.is_none()
            && self.agent.retry_wait.is_none()
            && self.list.is_following_tail();
        let visible = self.agent.stream.live_gen();
        for out in batch {
            queued &= matches!(out, SessionOut::Event(AgentEvent::Text(_)));
            self.take_out(out, window, cx);
        }
        // The reveal timer owns the next draw unless text became visible or the last tick committed blocks.
        if queued && self.agent.stream.live_gen() == visible && !self.sync_history() {
            return;
        }
        self.settle(window, cx);
    }

    fn take_out(&mut self, out: SessionOut, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.conn, Some(ConnState::Moving { .. })) {
            return;
        }
        match out {
            SessionOut::Connected(info) => self.connected(info, window, cx),
            SessionOut::Event(e) => self.on_event(e, window, cx),
            SessionOut::Secret(ask) => {
                let state = SecretState {
                    ask,
                    text: Secret::default(),
                    status: SecretStatus::First,
                    buttons: crate::ux::buttons::ButtonFocus::default(),
                };
                self.dialogs.open(Dock::Secret(Box::new(state)));
            }
            SessionOut::Notice(text) => self.notice(&text),
            SessionOut::Pushed(p) if p.name == SESSION_CHANGED => match serde_json::from_value::<SessionRow>(p.data) {
                Ok(row) => {
                    self.membership = Some(row.clone());
                    cx.emit(SessionEvent::Membership(row));
                    cx.notify();
                }
                Err(e) => self.error(&format!("Cannot read the session's state: {e}")),
            },
            SessionOut::Pushed(p) => cx.emit(SessionEvent::Pushed(p)),
            SessionOut::Ended(end) => self.ended_by(end),
        }
    }

    /// Docks a plan or report review with the roles it may continue with.
    pub(super) fn open_review(
        &mut self,
        request: mu_base::events::ReviewRequest,
        reply: tokio::sync::oneshot::Sender<mu_base::events::ActionChoice>,
        context: Option<(u64, u64)>,
        tiers: Vec<Tier>,
        cx: &mut Context<Self>,
    ) {
        let review = Review::new(request, context, tiers);
        self.dialogs.open(Dock::Review(Box::new(ReviewDock::new(review, reply, false))));
        cx.notify();
    }

    fn connected(&mut self, info: HostInfo, window: &mut Window, cx: &mut Context<Self>) {
        self.agent.set_home(Some(info.home.display().to_string()));
        self.agent.set_source_cwd(&info.cwd);
        self.composer.update(cx, |c, _| c.set_cwd(&info.cwd));
        self.cwd = info.cwd;
        self.conn = Some(ConnState::Attaching { host: self.host_name.clone(), messages: None });
        // This may not be the agent the lists were read from. A read in flight is left to finish.
        if self.lists.commands == Load::Fresh {
            self.lists.commands = Load::Stale;
        }
        if self.lists.models == Load::Fresh {
            self.lists.models = Load::Stale;
        }
        self.reread_shown(window, cx);
        cx.emit(SessionEvent::Connected);
    }

    /// Drops the lists of the host the tile has left.
    pub(super) fn forget_lists(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.lists.reset();
        self.composer.update(cx, |c, cx| c.forget_lists(window, cx));
        self.reread_shown(window, cx);
    }

    /// Reads again what is on screen or waited for; the rest is read when next used.
    fn reread_shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let composer = self.composer.read(cx);
        let (command, picker) = (composer.text(cx).starts_with('/'), composer.pending_chip.or(composer.picker()));
        if command || matches!(picker, Some(Chip::Thinking | Chip::Mode)) || self.lists.cycles > 0 {
            self.want_commands(window, cx);
        }
        if picker == Some(Chip::Model) || self.lists.role.is_some() {
            self.read_models(window, cx);
        }
    }

    pub(super) fn chip_wanted(&mut self, chip: Chip, window: &mut Window, cx: &mut Context<Self>) {
        if chip == Chip::Model {
            self.load_models(true, window, cx);
        } else if self.lists.commands != Load::Fresh {
            self.want_commands(window, cx);
        }
    }

    pub(super) fn chip_opened(&mut self, chip: Chip, window: &mut Window, cx: &mut Context<Self>) {
        if chip == Chip::Model {
            match self.lists.opened_by_read.take() {
                None => {
                    // Another client can edit visibility even when no source needs discovery.
                    self.read_models(window, cx);
                    self.fetch_model_sources(window, cx);
                }
                Some(false) => self.fetch_model_sources(window, cx),
                Some(true) => {}
            }
        } else {
            self.want_commands(window, cx);
        }
    }

    /// A draft's thinking level is cycled through the host's list, which is read first.
    pub(super) fn cycle_once_listed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.lists.commands != Load::Fresh {
            self.lists.cycles += 1;
            self.want_commands(window, cx);
        }
    }

    /// The `/` menu's entries and the thinking and mode pickers' lists, unless they are read or being read.
    pub(super) fn want_commands(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.lists.commands != Load::Stale {
            return;
        }
        let Some(host) = self.host.clone() else { return };
        self.lists.commands = Load::Reading;
        let epoch = self.lists.commands_epoch;
        cx.spawn_in(window, async move |this, cx| {
            let reply = host.call(COMPLETIONS, serde_json::Value::Null).await;
            ux::gone::update_in(&this, cx, |this, window, cx| {
                if this.lists.commands_epoch != epoch {
                    return;
                }
                match reply.and_then(|v| serde_json::from_value::<Completions>(v).map_err(|e| e.to_string())) {
                    Ok(c) => {
                        this.lists.commands = Load::Fresh;
                        if let Some(e) = c.error {
                            this.error(&e);
                        }
                        let mut entries = c.entries;
                        palette::normalize_model_commands(&mut entries);
                        let choices = Choices::of(&entries);
                        let entries = palette::offered(entries);
                        this.composer.update(cx, |composer, cx| {
                            composer.set_choices(choices);
                            composer.set_commands(entries, window, cx);
                        });
                        for _ in 0..std::mem::take(&mut this.lists.cycles) {
                            this.cycle_thinking(window, cx);
                        }
                        this.composer.update(cx, |c, cx| {
                            if let Some(chip @ (Chip::Thinking | Chip::Mode)) = c.pending_chip {
                                c.pending_chip = None;
                                if c.has_choices(chip) {
                                    c.toggle_chip(chip, window, cx);
                                }
                            }
                        });
                        this.settle(window, cx);
                    }
                    Err(e) => {
                        this.lists.commands = Load::Stale;
                        this.composer.update(cx, |c, _| {
                            if c.pending_chip != Some(Chip::Model) {
                                c.pending_chip = None;
                            }
                        });
                        this.lists.cycles = 0;
                        this.error(&format!("Cannot read the completion list: {e}"));
                    }
                }
            });
        })
        .detach();
    }

    /// With `open` (the chip was asked for) the model list is read, a failure is reported, and the picker opens once
    /// the list is there. Without it the list may have changed: it is read again only if its picker is on screen.
    pub fn load_models(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if open {
            if self.host.is_none() {
                self.notice("Cannot list models for this host");
                return;
            }
        } else {
            self.lists.models = Load::Stale;
            self.lists.models_epoch += 1;
            self.lists.sources = false;
            let composer = self.composer.read(cx);
            if self.lists.role.is_none() && composer.pending_chip.or(composer.picker()) != Some(Chip::Model) {
                return;
            }
        }
        self.read_models(window, cx);
    }

    pub(super) fn choose_model(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.draft.is_some() && self.host.is_some() && value.starts_with('@') && self.lists.models != Load::Fresh {
            self.lists.role = Some(value.to_string());
            self.read_models(window, cx);
        } else {
            self.chose(Chip::Model, value, window, cx);
        }
    }

    fn read_models(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.lists.models == Load::Reading {
            return;
        }
        let Some(host) = self.host.clone() else { return };
        self.lists.models = Load::Reading;
        let epoch = self.lists.models_epoch;
        let mut writes = self.lists.writes;
        cx.spawn_in(window, async move |this, cx| {
            let mut rows = host
                .call(MODEL_ROWS, serde_json::Value::Null)
                .await
                .and_then(|v| serde_json::from_value::<ModelRows>(v).map_err(|e| e.to_string()));
            // When opening an empty picker, refresh model sources before giving up so newly logged-in providers appear.
            let mut refreshed = false;
            if this
                .read_with(cx, |this, cx| {
                    this.lists.models_epoch == epoch && this.composer.read(cx).pending_chip == Some(Chip::Model)
                })
                .is_ok_and(|open| open)
                && rows.as_ref().is_ok_and(|r| Choices::models_of(r).0.is_empty())
            {
                refreshed = true;
                let sources = host
                    .call(REFRESH_SOURCES, serde_json::Value::Null)
                    .await
                    .and_then(|v| serde_json::from_value::<Vec<String>>(v).map_err(|e| e.to_string()));
                match sources {
                    Ok(sources) if !sources.is_empty() => {
                        let mut tasks = Vec::with_capacity(sources.len());
                        for source in sources {
                            let host = host.clone();
                            tasks.push(cx.spawn(async move |_| {
                                let res = host.call(REFRESH_SOURCE, serde_json::json!(source)).await;
                                (source, res)
                            }));
                        }
                        let mut refresh_errors = Vec::new();
                        for task in tasks {
                            let (source, res) = task.await;
                            if let Err(e) = res {
                                refresh_errors.push(format!("Cannot refresh the model source {source}: {e}"));
                            }
                        }
                        if !refresh_errors.is_empty() {
                            ux::gone::update(&this, cx, |this, cx| {
                                if this.lists.models_epoch != epoch {
                                    return;
                                }
                                for err in refresh_errors {
                                    this.error(&err);
                                }
                                cx.notify();
                            });
                        }
                        writes = this.read_with(cx, |this, _| this.lists.writes).unwrap_or(writes);
                        rows = host
                            .call(MODEL_ROWS, serde_json::Value::Null)
                            .await
                            .and_then(|v| serde_json::from_value::<ModelRows>(v).map_err(|e| e.to_string()));
                    }
                    Ok(_) => {}
                    Err(e) => {
                        ux::gone::update(&this, cx, |this, cx| {
                            if this.lists.models_epoch != epoch {
                                return;
                            }
                            this.error(&format!("Cannot refresh the model sources: {e}"));
                            cx.notify();
                        });
                    }
                }
            }
            ux::gone::update_in(&this, cx, |this, window, cx| {
                if this.lists.models_epoch != epoch {
                    return;
                }
                this.lists.models = if rows.is_ok() { Load::Fresh } else { Load::Stale };
                let role = this.lists.role.take();
                let open = this.composer.update(cx, |c, _| {
                    if c.pending_chip != Some(Chip::Model) {
                        return false;
                    }
                    c.pending_chip = None;
                    true
                });
                let rows = rows.map(|mut rows| {
                    this.keep_newer_exclusions(&mut rows, writes, cx);
                    rows
                });
                match rows {
                    Ok(rows) => {
                        if this.draft.is_some() {
                            let id = &this.agent.status.model_id;
                            this.agent.status.persistent = rows.persistent.contains(id);
                            this.settle(window, cx);
                        }
                        let (listed, opened) = this.composer.update(cx, |c, cx| {
                            c.set_models(&rows);
                            let listed = !c.choices.models.is_empty();
                            if open && listed {
                                c.toggle_chip(Chip::Model, window, cx);
                            }
                            cx.notify();
                            (listed, open && c.picker() == Some(Chip::Model))
                        });
                        this.lists.opened_by_read = opened.then_some(refreshed);
                        if let Some(role) = role {
                            this.chose(Chip::Model, &role, window, cx);
                            this.settle(window, cx);
                        }
                        if open && !listed {
                            this.notice("No models available; use /login to configure a provider");
                        }
                    }
                    Err(e) if open || role.is_some() => this.error(&format!("Cannot list models: {e}")),
                    // gate: allow(swallowed-error) the list is read in the background: only a user's open of the chip reports it
                    Err(_) => {}
                }
            });
        })
        .detach();
    }

    /// The model sources may have changed: they are refreshed now if the model picker is on screen, else when it
    /// next opens.
    pub fn refresh_model_sources(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.composer.read(cx).picker() == Some(Chip::Model) {
            self.fetch_model_sources(window, cx);
        }
    }

    /// Refreshes remote and local runtime model sources (gateway, Claude Code, Antigravity, custom endpoints) on the
    /// host, rebuilding the model chip's list as each source finishes.
    fn fetch_model_sources(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.lists.sources {
            return;
        }
        let Some(host) = self.host.clone() else { return };
        self.lists.sources = true;
        let epoch = self.lists.models_epoch;
        cx.spawn_in(window, async move |this, cx| {
            let sources = host.call(REFRESH_SOURCES, serde_json::Value::Null).await;
            let sources = sources.and_then(|v| serde_json::from_value::<Vec<String>>(v).map_err(|e| e.to_string()));
            let sources = match sources {
                Ok(sources) => sources,
                Err(e) => {
                    ux::gone::update(&this, cx, |this, cx| {
                        if this.lists.models_epoch != epoch {
                            return;
                        }
                        this.lists.sources = false;
                        this.error(&format!("Cannot refresh the model sources: {e}"));
                        cx.notify();
                    });
                    return;
                }
            };
            let mut tasks = Vec::with_capacity(sources.len());
            for source in sources {
                let host = host.clone();
                let this = this.clone();
                tasks.push(cx.spawn(async move |cx| {
                    let refreshed = host.call(REFRESH_SOURCE, serde_json::json!(source)).await;
                    // A tile that is gone takes no rows.
                    let writes = this.read_with(cx, |this, _| this.lists.writes).unwrap_or(0);
                    let rows = host.call(MODEL_ROWS, serde_json::Value::Null).await;
                    ux::gone::update(&this, cx, |this, cx| {
                        if this.lists.models_epoch != epoch {
                            return;
                        }
                        if let Err(e) = refreshed {
                            this.error(&format!("Cannot refresh the model source {source}: {e}"));
                        }
                        match rows.and_then(|v| serde_json::from_value::<ModelRows>(v).map_err(|e| e.to_string())) {
                            Ok(mut rows) => {
                                this.keep_newer_exclusions(&mut rows, writes, cx);
                                this.composer.update(cx, |c, cx| {
                                    c.set_models(&rows);
                                    cx.notify();
                                });
                            }
                            Err(e) => this.error(&format!("Cannot list models: {e}")),
                        }
                        cx.notify();
                    });
                }));
            }
            for task in tasks {
                task.await;
            }
            ux::gone::update(&this, cx, |this, _| {
                if this.lists.models_epoch == epoch {
                    this.lists.sources = false;
                }
            });
        })
        .detach();
    }

    /// `rows` was asked for when `writes` visibility changes had been sent: after a later one, what the picker hides
    /// is newer than what `rows` says.
    fn keep_newer_exclusions(&self, rows: &mut ModelRows, writes: u64, cx: &App) {
        if writes != self.lists.writes {
            rows.excluded = self.composer.read(cx).excluded_models().cloned();
        }
    }

    /// Hides `id` from the model picker or shows it again; the host's answer is the new list.
    pub(super) fn set_model_excluded(
        &mut self,
        model: String,
        excluded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(host) = self.host.clone() else { return self.notice("Cannot list models for this host") };
        self.lists.writes += 1;
        let hosts = self.lists.hosts;
        cx.spawn_in(window, async move |this, cx| {
            let args = serde_json::json!(SetModelExcluded { id: model.clone(), excluded });
            let rows = host
                .call(SET_MODEL_EXCLUDED, args)
                .await
                .and_then(|v| serde_json::from_value::<ModelRows>(v).map_err(|e| e.to_string()));
            ux::gone::update(&this, cx, |this, cx| {
                if this.lists.hosts != hosts {
                    return;
                }
                match rows {
                    Ok(rows) => this.composer.update(cx, |c, cx| {
                        c.set_models(&rows);
                        cx.notify();
                    }),
                    Err(e) => {
                        let verb = if excluded { "hide" } else { "show" };
                        this.error(&format!("Cannot {verb} {model}: {e}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The `/` menu's entries may have changed (the directory, which paths complete from, or the context).
    pub fn refresh_commands(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.lists.commands = Load::Stale;
        self.lists.commands_epoch += 1;
        self.load_models(false, window, cx);
        self.reread_shown(window, cx);
    }

    fn ended_by(&mut self, end: Ended) {
        let host = self.host_name.clone();
        match end {
            Ended::Over => {
                // A detached tile cannot receive the event that would clear its turn state.
                self.agent.running = false;
                self.agent.catching_up = false;
                if !matches!(self.conn, Some(ConnState::Exited { .. })) {
                    self.conn = Some(ConnState::Detached { host });
                }
            }
            Ended::Failed(why) => {
                self.agent.local(Block::Error { text: why });
                self.agent.running = false;
                self.agent.catching_up = false;
                self.conn = Some(ConnState::Exited { host, can_restart: self.can_restart() });
            }
            Ended::Wire(mismatch) => {
                let can_update = self.updatable && mismatch.agent_behind();
                self.conn = Some(ConnState::WireMismatch { host, mismatch, can_update });
            }
        }
        self.ended = true;
        self.tree_spend = None;
        self.child_usage.retain(|_, read| read.final_read);
    }

    fn on_event(&mut self, e: AgentEvent, window: &mut Window, cx: &mut Context<Self>) {
        /// Failed reconnect attempts with a "gone" error before giving up and offering Restart directly.
        const GONE_ATTEMPTS: u32 = 3;
        let host = self.host_name.clone();
        let notice = match &e {
            AgentEvent::Notice(t) => Some(t.clone()),
            _ => None,
        };
        if matches!(e, AgentEvent::PtyOpen { .. }) {
            self.fit_pty_to_window(window);
        }
        let streams =
            !matches!(e, AgentEvent::Status(_) | AgentEvent::HistoryCheckpoint | AgentEvent::ConnectionWire(_));
        let call_delta = matches!(e, AgentEvent::ToolCallDelta { .. });
        let caught_up = matches!(e, AgentEvent::Replay(false));
        let replay = matches!(e, AgentEvent::Replay(_) | AgentEvent::ReplayRetained);
        if matches!(&e, AgentEvent::Status(s) if s.usage != self.agent.status.usage) {
            self.quota_received_at = mu_base::message::now_ms();
        }
        let new_root = matches!(&e, AgentEvent::Status(s) if s.session_path != self.agent.status.session_path);
        let cleared = new_root && matches!(&e, AgentEvent::Status(s) if s.session_path.is_none());
        if cleared || matches!(e, AgentEvent::Replay(true) | AgentEvent::ReplayRetained) {
            self.paging = false;
            self.reading = None;
            self.history_generation += 1;
        }
        if matches!(e, AgentEvent::ReplayRetained) {
            *self.transcript.live.borrow_mut() = None;
            self.reply = None;
        }
        if cleared {
            self.agent.clear_conversation();
            self.apply(Effect::Restarted, window, cx);
            self.membership = None;
            self.resume_session = None;
        }
        if new_root
            && !self.agent.catching_up
            && let AgentEvent::Status(s) = &e
            && let Some(path) = s.session_path.as_deref()
            && let Some(old) = self.agent_id()
            && self.agent.status.session_path.as_deref().is_none_or(|p| mu_base::live::id_of(Path::new(p)) == old)
        {
            let id = mu_base::live::id_of(Path::new(path));
            if old != id {
                let from = old.to_string();
                self.set_agent_id(id.clone());
                cx.emit(SessionEvent::LocalSessionMoved { from, to: id });
            }
        }
        if matches!(e, AgentEvent::UserPrompt { .. }) {
            self.first_echoed();
            self.held = None;
        }
        if matches!(e, AgentEvent::Exit) {
            self.agent.running = false;
            self.agent.catching_up = false;
            self.conn = Some(ConnState::Exited { host: host.clone(), can_restart: self.can_restart() });
        }
        // The turn's start is cleared by its end, so a finished turn's run time is read before the event.
        let started = self.agent.turn_started;
        let fx = self.agent.on_event(e);
        if call_delta {
            self.agent.refresh_call_args();
        }
        self.emit_notices(&fx, started, cx);
        match notice.as_deref() {
            Some(text) => {
                if let Some(info) = reconnect_info(text) {
                    if info.gone && info.attempts >= GONE_ATTEMPTS && self.can_restart() {
                        self.session = None;
                        self.drain_task = None;
                        self.ended = true;
                        self.tree_spend = None;
                        self.child_usage.retain(|_, read| read.final_read);
                        self.agent.running = false;
                        self.agent.catching_up = false;
                        self.conn = Some(ConnState::Exited { host, can_restart: self.can_restart() });
                    } else {
                        // A killed agent can release its lock without writing a directory entry.
                        if self.phase() != Phase::Reconnecting
                            && let Some(target) = self.target()
                            && let Some(hub) = crate::hub::Hub::of(cx, &self.home)
                        {
                            hub.update(cx, |h, cx| h.confirm(target, cx));
                        }
                        self.reconnect_at = Instant::now().checked_add(Duration::from_secs(info.secs));
                        self.conn =
                            Some(ConnState::Reconnecting { host, secs: info.secs, can_restart: self.can_restart() });
                    }
                }
            }
            None if matches!(self.conn, Some(ConnState::Reconnecting { .. })) && !replay => {}
            None if !matches!(
                self.conn,
                Some(
                    ConnState::Exited { .. }
                        | ConnState::Detached { .. }
                        | ConnState::Starting { .. }
                        | ConnState::Restarting { .. }
                        | ConnState::StartFailed { .. }
                )
            ) =>
            {
                self.conn = self.agent.catching_up.then_some(ConnState::Attaching { host, messages: None });
            }
            None => {}
        }
        for f in fx {
            self.apply(f, window, cx);
        }
        if new_root {
            self.agent.subagent_cost = 0.0;
            self.agent.child_costs.clear();
            self.follow_spend(window, cx);
        }
        if caught_up {
            self.follow_child_usage(window, cx);
            self.send_first(window, cx);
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
                // gate: allow(swallowed-error) a notification without a detail line shows none: an empty string
                NotifyKind::Request => fx.iter().find_map(request_text).unwrap_or_default(),
                // gate: allow(swallowed-error) a notification without a detail line shows none: an empty string
                NotifyKind::TurnEnd => started.map(|t| crate::ux::copy::duration(t.elapsed())).unwrap_or_default(),
                // gate: allow(swallowed-error) a notification without a detail line shows none: an empty string
                NotifyKind::TurnFailed => self.last_error().unwrap_or_default(),
                NotifyKind::JobDone | NotifyKind::Locked => String::new(),
                NotifyKind::PrChecksFailed | NotifyKind::PrReview | NotifyKind::PrMerged => String::new(),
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
    pub(super) fn apply(&mut self, effect: Effect, window: &mut Window, cx: &mut Context<Self>) {
        match effect {
            // The notices went out as `SessionEvent::Notify` (`emit_notices`).
            Effect::Notify(_) | Effect::JobOutput(_) => {}
            Effect::JobsChanged => self.follow_child_usage(window, cx),
            Effect::Restarted => {
                self.replay_epoch += 1;
                self.shown_outputs.clear();
                self.tree_spend = None;
                self.reset_outline();
                self.reply = None;
                self.child_usage.clear();
            }
            Effect::ImageBytes { block, index, blob } => {
                let Some(host) = self.host.clone() else { return };
                let args = match serde_json::to_value(ImageBytes { blob }) {
                    Ok(args) => args,
                    Err(e) => return self.error(&format!("Cannot ask for the image: {e}")),
                };
                cx.spawn_in(window, async move |this, cx| {
                    let image = match host.call(IMAGE_BYTES, args).await {
                        Ok(v) => serde_json::from_value::<ImageReply>(v)
                            .map(|r| Image { data: r.data_b64, ..Default::default() })
                            .map_err(|e| e.to_string()),
                        Err(e) => Err(e),
                    };
                    ux::gone::update(&this, cx, |this, cx| {
                        match image {
                            Ok(image) => this.agent.local_image(block, index, Some(image)),
                            Err(e) => {
                                this.error(&format!("Cannot load the image: {e}"));
                                this.agent.local_image(block, index, None);
                            }
                        }
                        this.sync_units();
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
                    ux::gone::reply(reply.send(Some(vec![])));
                    return;
                }
                self.dialogs.set_aside_approval();
                let ask = AskState::new(questions, reply).with_strip(artifacts::flow(self.ask_layout));
                self.dialogs.open(Dock::Ask(Box::new(ask)));
            }
            Effect::Approve { request, reply } => self.dialogs.start_approve(request, reply),
            Effect::Review { request, reply } => {
                self.dialogs.set_aside_approval();
                let context = self.agent.review_context();
                // The roles an approval can continue with come from the host, as in the terminal.
                let Some(host) = self.host.clone() else {
                    return self.open_review(request, reply, context, Vec::new(), cx);
                };
                cx.spawn_in(window, async move |this, cx| {
                    let answer = crate::views::plan::call::<_, Vec<Tier>>(&host, PLAN_TIERS, &()).await;
                    ux::gone::update(&this, cx, |this, cx| {
                        let (tiers, why) = plan_tiers(answer);
                        if let Some(why) = why {
                            this.error(&why);
                        }
                        this.open_review(request, reply, context, tiers, cx);
                    });
                })
                .detach();
            }
            Effect::WebSetup { reply } => cx.emit(SessionEvent::WebSetup(Rc::new(RefCell::new(Some(reply))))),
            Effect::PlanList(list) => {
                let kind = if std::mem::take(&mut self.pick_deliver) { Kind::Deliver } else { Kind::Plans };
                let items = palette::plans(&list, kind);
                self.list(kind, items, "no parked plans for this repository", cx);
            }
            Effect::RewindPoints(points) => {
                let items = palette::rewind(&points);
                self.list(Kind::Rewind, items, "no prompt or reply to go back to", cx);
            }
            Effect::SubagentCost(row) => self.finish_child_usage(row, window, cx),
            Effect::TurnEnded { aborted } => self.agent.turn_aborted = aborted,
            Effect::Restore { queued } => {
                if !self.agent.turn_aborted {
                    self.notice("Queued messages were not sent; they are back in the composer");
                }
                self.restore(queued, window, cx);
            }
            Effect::Popped(input) => self.restore(vec![input], window, cx),
        }
    }

    /// The host also finds descendants absent from the job list, including those from an earlier run.
    pub(super) fn follow_spend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tree_spend = None;
        if !self.visible || self.ended || self.agent.catching_up {
            return;
        }
        let Some(host) = self.host.clone() else { return };
        let root = self.agent.status.session_path.as_deref().map(PathBuf::from);
        let children: Vec<_> = self
            .agent
            .jobs
            .iter()
            .filter(|j| j.kind == JobKind::Subagent)
            .filter_map(|j| Some(SubagentRef { path: j.session.clone()?, running: j.state == SubagentState::Running }))
            .collect();
        if root.is_none() && children.is_empty() {
            return;
        }
        let keep_polling = self.window_active && children.iter().any(|c| c.running);
        let args = json!(TreeArgs { root, children });
        self.tree_spend = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                if let Some(spend) = usage_read::<Spend>(&host, TREE_COST, args.clone()).await {
                    let costs = spend.costs.into_iter().collect();
                    if this
                        .update_in(cx, |this, _, cx| {
                            if this.agent.subagent_cost != spend.total || this.agent.child_costs != costs {
                                this.agent.subagent_cost = spend.total;
                                this.agent.child_costs = costs;
                                cx.notify();
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
                if !keep_polling {
                    break;
                }
                cx.background_executor().timer(CHILD_USAGE_POLL).await;
            }
        }));
    }

    fn follow_child_usage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.follow_spend(window, cx);
        let running: Vec<_> = self
            .agent
            .jobs
            .iter()
            .filter(|row| row.kind == JobKind::Subagent && row.state == SubagentState::Running)
            .filter_map(|row| Some((row.name.clone(), row.session.clone()?)))
            .collect();
        self.child_usage
            .retain(|name, read| read.final_read || running.iter().any(|(n, path)| n == name && path == &read.path));
        let Some(host) = self.host.clone().filter(|_| !self.ended && !self.agent.catching_up) else { return };
        for (name, path) in running {
            if let Some(read) = self.child_usage.get(&name).filter(|r| !r.final_read) {
                // A retained replay rebuilds the job row, but the next tail read may have nothing new.
                read.tail.usage.apply(&mut self.agent, &name);
                continue;
            }
            let (job, session, host) = (name.clone(), path.clone(), host.clone());
            let task = cx.spawn_in(window, async move |this, cx| {
                let mut tail = UsageTail::default();
                loop {
                    let before = tail.usage;
                    if tail.read(&host, &session).await.is_some() {
                        let alive = this.update_in(cx, |this, _, cx| {
                            let Some(read) = this.child_usage.get_mut(&job) else { return false };
                            read.tail = tail;
                            if before != tail.usage {
                                tail.usage.apply(&mut this.agent, &job);
                                this.sync_units();
                                cx.notify();
                            }
                            true
                        });
                        if !matches!(alive, Ok(true)) {
                            break;
                        }
                    }
                    cx.background_executor().timer(CHILD_USAGE_POLL).await;
                }
            });
            self.child_usage
                .insert(name, UsageRead { path, tail: UsageTail::default(), final_read: false, _task: task });
        }
    }

    fn finish_child_usage(&mut self, row: SubagentStatus, window: &mut Window, cx: &mut Context<Self>) {
        let name = row.name;
        let running = self.child_usage.remove(&name);
        let (Some(path), Some(host)) = (row.session, self.host.clone()) else {
            ChildUsage::default().apply(&mut self.agent, &name);
            return;
        };
        // Drop the running task before the final read, so its reply cannot race the finished row.
        let mut tail = running.filter(|read| read.path == path).map_or_else(UsageTail::default, |read| read.tail);
        let (job, session) = (name.clone(), path.clone());
        let task = cx.spawn_in(window, async move |this, cx| {
            let usage = tail.finish(&host, &session).await;
            ux::gone::update(&this, cx, |this, cx| {
                this.child_usage.remove(&job);
                usage.apply(&mut this.agent, &job);
                this.sync_units();
                cx.notify();
            });
        });
        self.child_usage.insert(name, UsageRead { path, tail, final_read: true, _task: task });
    }

    pub(super) fn restore(&mut self, items: Vec<UserInput>, window: &mut Window, cx: &mut Context<Self>) {
        if items.is_empty() {
            return;
        }
        if let Err(back) = self.composer.update(cx, |c, cx| c.restore(items, window, cx)) {
            self.held_back.extend(back);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::SessionIn;

    #[test]
    fn tail_reset_clears_usage_until_the_new_file_reports_it() {
        let mut tail = UsageTail::default();
        tail.append(TailDelta { cost: 0.25, tokens: 100, context: Some(90), ..TailDelta::default() });
        tail.append(TailDelta { tokens: 20, ..TailDelta::default() });
        assert_eq!(tail.usage.tokens, Some(120));
        assert_eq!(tail.usage.context, Some(90));
        tail.append(TailDelta { reset: true, ..TailDelta::default() });
        assert_eq!((tail.usage.cost, tail.usage.tokens, tail.usage.context), (None, None, None));
    }

    #[test]
    fn capped_or_failed_final_reads_use_only_the_fallback_cost() {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        runtime.block_on(async {
            for reads in [1, CHILD_USAGE_FINAL_READS] {
                tokio::time::timeout(Duration::from_secs(2), async {
                    let (tx, mut calls) = unbounded_channel();
                    let path = PathBuf::from("/remote/child.jsonl");
                    let session = path.clone();
                    let final_read = tokio::spawn(async move {
                        let mut tail = UsageTail {
                            offset: 100,
                            caught_up: true,
                            usage: ChildUsage { cost: Some(0.25), tokens: Some(100), context: Some(90) },
                        };
                        tail.finish(&HostProxy::new(tx), &session).await
                    });
                    for i in 0..reads {
                        let SessionIn::HostCall { name, args, reply } = calls.recv().await.unwrap() else { panic!() };
                        assert_eq!(name, TAIL_READ);
                        let offset = 100 + i as u64;
                        assert_eq!(
                            serde_json::from_value::<TailArgs>(args).unwrap(),
                            TailArgs { path: path.clone(), offset, caught_up: false, messages: false }
                        );
                        let result = if reads == 1 {
                            Err("tail unavailable".into())
                        } else {
                            Ok(json!(TailDelta {
                                from: offset,
                                offset: offset + 1,
                                tokens: 20,
                                ..TailDelta::default()
                            }))
                        };
                        reply.send(result).unwrap();
                    }
                    let SessionIn::HostCall { name, args, reply } = calls.recv().await.unwrap() else { panic!() };
                    assert_eq!(name, SESSION_COST);
                    assert_eq!(args, json!(path));
                    reply.send(Ok(json!(0.5))).unwrap();
                    let usage = final_read.await.unwrap();
                    assert_eq!((usage.cost, usage.tokens, usage.context), (Some(0.5), None, None));
                })
                .await
                .expect("finished usage read");
            }
        });
    }
}
