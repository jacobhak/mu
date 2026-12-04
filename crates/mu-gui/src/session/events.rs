//! What the agent and the bridge send, applied to the session: the bridge's messages, the agent's events through the
//! reducer, and what the reducer leaves for the window (requests, images, the working directory, lists).
use super::*;

impl SessionView {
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
                let state = SecretState { ask, text: String::new(), status: SecretStatus::First };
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
            let _ = this.update_in(cx, |this, window, cx| {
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
                    Err(e) => this.error(&format!("cannot read the completion list: {e}")),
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
            let _ = this.update_in(cx, |this, window, cx| match rows {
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
                        this.notice("no models available; use /login to configure a provider");
                    }
                }
                Err(e) if open => this.error(&format!("cannot list models: {e}")),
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
            let Ok(sources) = sources.and_then(|v| serde_json::from_value::<Vec<String>>(v).map_err(|e| e.to_string()))
            else {
                return;
            };
            for source in sources {
                let host = host.clone();
                let this = this.clone();
                cx.spawn(async move |cx| {
                    let _ = host.call(REFRESH_SOURCE, serde_json::json!(source)).await;
                    let rows = host.call(MODEL_ROWS, serde_json::Value::Null).await;
                    let _ = this.update(cx, |this, cx| {
                        if let Ok(rows) =
                            rows.and_then(|v| serde_json::from_value::<ModelRows>(v).map_err(|e| e.to_string()))
                        {
                            this.composer.update(cx, |c, cx| {
                                c.set_models(&rows);
                                cx.notify();
                            });
                        }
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
                self.conn = Some(ConnState::Exited { host });
            }
        }
        self.ended = true;
    }

    fn on_event(&mut self, e: AgentEvent, window: &mut Window, cx: &mut Context<Self>) {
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
            self.conn = Some(ConnState::Exited { host: host.clone() });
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
                if let Some(secs) = retry_secs(text) {
                    self.conn = Some(ConnState::Reconnecting { host, secs });
                }
            }
            None if !matches!(self.conn, Some(ConnState::Exited { .. } | ConnState::Detached { .. })) => {
                self.conn = self.agent.catching_up.then_some(ConnState::Attaching { host, messages: None });
            }
            None => {}
        }
        for f in fx {
            self.apply(f, window, cx);
        }
        if caught_up {
            self.send_first();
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
                NotifyKind::Request => fx.iter().find_map(request_text).unwrap_or_default(),
                NotifyKind::TurnEnd => started.map(|t| notify::elapsed(t.elapsed())).unwrap_or_default(),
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
                let args = serde_json::to_value(ImageBytes { blob }).unwrap_or_default();
                cx.spawn_in(window, async move |this, cx| {
                    let image = match host.call(IMAGE_BYTES, args).await {
                        Ok(v) => serde_json::from_value::<ImageReply>(v)
                            .ok()
                            .map(|r| Image { data: r.data_b64, ..Default::default() }),
                        Err(_) => None,
                    };
                    let _ = this.update(cx, |this, cx| {
                        this.agent.local_image(block, index, image);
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
                    let _ = reply.send(Some(vec![]));
                    return;
                }
                self.dialogs.set_aside_approval();
                self.dialogs.open(Dock::Ask(Box::new(AskState::new(questions, reply))));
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
                    let _ = this.update(cx, |this, cx| {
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
                let items = palette::plans(&list);
                self.list(Kind::Plans, items, "no parked plans for this repository", cx);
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
                                host.call(SESSION_COST, args).await.ok().and_then(|v| serde_json::from_value(v).ok());
                            let _ = this.update(cx, |this, cx| {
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
                    self.notice("queued messages were not sent; they are back in the composer");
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
