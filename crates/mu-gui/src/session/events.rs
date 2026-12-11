//! What the agent and the bridge send, applied to the session: the bridge's messages, the agent's events through the
//! reducer, and what the reducer leaves for the window (requests, images, the working directory, lists).
use super::*;
use crate::ux::secret::Secret;

impl SessionView {
    #[cfg(any(test, feature = "shots"))]
    pub fn on_out(&mut self, out: SessionOut, window: &mut Window, cx: &mut Context<Self>) {
        self.take_out(out, window, cx);
        self.settle(window, cx);
    }

    /// One message from the bridge, without the settling that follows a change: a replay's messages come in
    /// batches and settle once.
    pub(super) fn take_out(&mut self, out: SessionOut, window: &mut Window, cx: &mut Context<Self>) {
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
        self.composer.update(cx, |c, _| c.set_cwd(&info.cwd));
        self.cwd = info.cwd;
        self.conn = Some(ConnState::Attaching { host: self.host_name.clone(), messages: None });
        self.refresh_commands(window, cx);
        self.refresh_model_sources(window, cx);
        cx.emit(SessionEvent::Connected);
    }

    /// The `/` menu's entries, from the host: again when the directory changes (its paths complete from it).
    pub fn refresh_commands(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(host) = self.host.clone() else { return };
        self.load_models(false, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let reply = host.call(COMPLETIONS, serde_json::Value::Null).await;
            ux::gone::update_in(&this, cx, |this, window, cx| {
                match reply.and_then(|v| serde_json::from_value::<Completions>(v).map_err(|e| e.to_string())) {
                    Ok(c) => {
                        if let Some(e) = c.error {
                            this.error(&e);
                        }
                        let choices = Choices::of(&c.entries);
                        let entries = palette::offered(c.entries);
                        this.composer.update(cx, |composer, cx| {
                            composer.set_choices(choices);
                            composer.set_commands(entries, window, cx);
                        });
                    }
                    Err(e) => this.error(&format!("Cannot read the completion list: {e}")),
                }
            });
        })
        .detach();
    }

    /// Reads the model chip's list from the host. A read that fails leaves the chip with nothing to open, so
    /// `open` (the chip was asked for) says why, and opens the picker once the list is there.
    pub fn load_models(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(host) = self.host.clone() else { return };
        cx.spawn_in(window, async move |this, cx| {
            let rows = host
                .call(MODEL_ROWS, serde_json::Value::Null)
                .await
                .and_then(|v| serde_json::from_value::<ModelRows>(v).map_err(|e| e.to_string()));
            ux::gone::update_in(&this, cx, |this, window, cx| match rows {
                Ok(rows) => {
                    let listed = this.composer.update(cx, |c, cx| {
                        c.set_models(&rows);
                        let listed = !c.choices.models.is_empty();
                        if open && listed {
                            c.toggle_chip(Chip::Model, window, cx);
                        }
                        cx.notify();
                        listed
                    });
                    if open && !listed {
                        this.notice("No models available; use /login to configure a provider");
                    }
                }
                Err(e) if open => this.error(&format!("Cannot list models: {e}")),
                // gate: allow(swallowed-error) the list is read in the background: only a user's open of the chip reports it
                Err(_) => {}
            });
        })
        .detach();
    }

    /// Refreshes remote and local runtime model sources (gateway, Claude Code, Antigravity, custom endpoints) on the
    /// host, rebuilding the model chip's list as each source finishes.
    pub fn refresh_model_sources(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(host) = self.host.clone() else { return };
        cx.spawn_in(window, async move |this, cx| {
            let sources = host.call(REFRESH_SOURCES, serde_json::Value::Null).await;
            let sources = sources.and_then(|v| serde_json::from_value::<Vec<String>>(v).map_err(|e| e.to_string()));
            let sources = match sources {
                Ok(sources) => sources,
                Err(e) => {
                    ux::gone::update(&this, cx, |this, cx| {
                        this.error(&format!("Cannot refresh the model sources: {e}"));
                        cx.notify();
                    });
                    return;
                }
            };
            for source in sources {
                let host = host.clone();
                let this = this.clone();
                cx.spawn(async move |cx| {
                    let refreshed = host.call(REFRESH_SOURCE, serde_json::json!(source)).await;
                    let rows = host.call(MODEL_ROWS, serde_json::Value::Null).await;
                    ux::gone::update(&this, cx, |this, cx| {
                        if let Err(e) = refreshed {
                            this.error(&format!("Cannot refresh the model source {source}: {e}"));
                        }
                        match rows.and_then(|v| serde_json::from_value::<ModelRows>(v).map_err(|e| e.to_string())) {
                            Ok(rows) => this.composer.update(cx, |c, cx| {
                                c.set_models(&rows);
                                cx.notify();
                            }),
                            Err(e) => this.error(&format!("Cannot list models: {e}")),
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
        })
        .detach();
    }

    fn ended_by(&mut self, end: Ended) {
        let host = self.host_name.clone();
        match end {
            Ended::Over => {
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
        let streams = !matches!(e, AgentEvent::Status(_));
        let call_delta = matches!(e, AgentEvent::ToolCallDelta { .. });
        let caught_up = matches!(e, AgentEvent::Replay(false));
        if matches!(e, AgentEvent::UserPrompt { .. }) {
            self.first_echoed();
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
                        self.agent.running = false;
                        self.agent.catching_up = false;
                        self.conn = Some(ConnState::Exited { host, can_restart: self.can_restart() });
                    } else {
                        self.conn =
                            Some(ConnState::Reconnecting { host, secs: info.secs, can_restart: self.can_restart() });
                    }
                }
            }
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
        if caught_up {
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
            Effect::Notify(_) | Effect::JobsChanged | Effect::JobOutput(_) => {}
            Effect::Restarted => self.cursor = None,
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
            Effect::SubagentCost(row) => {
                let name = row.name.clone();
                match (row.session.clone(), self.host.clone()) {
                    (Some(path), Some(host)) => {
                        let args = json!(path);
                        cx.spawn_in(window, async move |this, cx| {
                            let cost =
                                // gate: allow(swallowed-error) a cost that cannot be read shows as none, as for a subagent without one
                                host.call(SESSION_COST, args).await.ok().and_then(|v| serde_json::from_value(v).ok());
                            ux::gone::update(&this, cx, |this, cx| {
                                this.agent.subagent_cost(&name, cost);
                                cx.notify();
                            });
                        })
                        .detach();
                    }
                    _ => self.agent.subagent_cost(&name, None),
                }
            }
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

    pub(super) fn restore(&mut self, items: Vec<UserInput>, window: &mut Window, cx: &mut Context<Self>) {
        if items.is_empty() {
            return;
        }
        if let Err(back) = self.composer.update(cx, |c, cx| c.restore(items, window, cx)) {
            self.held_back.extend(back);
        }
    }
}
