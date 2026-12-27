//! The keyboard and the clicks that stand for keys: the keys the composer did not take (the dock's, the transcript
//! cursor's, the terminal's), the bound actions, and a click in the dock, which presses the key the same control has.
use super::history::Later;
use super::*;
use crate::keys::Prim;
use crate::ux::buttons::ButtonKey;
use mu_front::keys::Mods;

impl SessionView {
    /// Keys the composer did not take: overlays, docks, external editors, cursor, and terminals, in priority order.
    pub(super) fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = keys::key_of(&ev.keystroke) else { return };
        let is_paste = keys::text_edit(&key) == Some(keys::Text::Paste);
        let handled = if self.menu.open && keys::is(&key, Prim::Cancel) {
            self.menu.open = false;
            true
        } else if (is_paste && self.paste_into_place(cx)) || self.place_key(key, window, cx) {
            true
        } else if self.pointer.takes_keys()
            || (self.cursor.is_none()
                && (!self.transcript.selected.is_empty() || self.transcript.text_selection.is_some())
                && keys::is(&key, Prim::Cancel))
        {
            let cancel = keys::is(&key, Prim::Cancel);
            if cancel {
                self.clear_pointer(cx);
            }
            cancel
        } else if self.request_docked() {
            if is_paste { self.paste_into_dock(cx) } else { self.dock_key(key, window, cx) }
        } else if matches!(&self.dialogs.shown, Some(Dock::Connection(c, _)) if !matches!(c, ConnState::Attaching { .. }))
        {
            self.connection_key(key, window, cx)
        } else if let Some(c) = self.child.as_ref() {
            if let Some(t) = c.terminal.as_ref() {
                t.key(key, &self.km);
                true
            } else if keys::is(&key, Prim::Submit) {
                self.child_stop(false);
                true
            } else if keys::is(&key, Prim::Cancel) {
                self.child_stop(true);
                true
            } else {
                false
            }
        } else if self.reply.is_some() {
            self.reply_key(key, window, cx);
            true
        } else if self.cursor.is_some() {
            self.cursor_key(key, window, cx)
        } else if let Some(p) = self.agent.pty.as_ref() {
            p.key(key, &self.km);
            true
        } else if matches!(self.dialogs.shown, Some(Dock::Connection(..))) {
            self.connection_key(key, window, cx)
        } else {
            false
        };
        if handled {
            cx.stop_propagation();
        }
        self.settle(window, cx);
    }

    /// Pastes clipboard text into the active request dock's text field, if any.
    pub(super) fn paste_into_dock(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.request_docked() {
            return false;
        }
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else { return true };
        match self.dialogs.shown.as_mut() {
            Some(Dock::Ask(a)) => a.select_mut().on_paste(&text),
            Some(Dock::Approve(a)) => a.select_mut().on_paste(&text),
            Some(Dock::Review(r)) => r.review.on_paste(&text),
            Some(Dock::Secret(s)) => {
                let clean: String = text.chars().filter(|c| !c.is_control()).collect();
                s.text.push_str(&clean);
            }
            Some(Dock::CommandSecret(s)) => {
                let clean: String = text.chars().filter(|c| !c.is_control()).collect();
                s.text.push_str(&clean);
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    fn connection_key(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let typing = self.wants_composer();
        if typing && self.editing_reconnect && !keys::is(&key, Prim::Cancel) {
            return false;
        }
        let Some(Dock::Connection(state, focus)) = &mut self.dialogs.shown else { return false };
        let (leading, primary) = state.buttons();
        let count = leading.len() + usize::from(primary.is_some());
        if let Some(action) = focus.key(&key, count, typing) {
            let state = state.clone();
            match action {
                ButtonKey::Moved => {}
                ButtonKey::Activate(i) => {
                    let press = if i < leading.len() {
                        if i == 0 && !matches!(state, ConnState::WireMismatch { .. }) {
                            Press::Cancel
                        } else {
                            Press::Other(leading[i].to_string())
                        }
                    } else {
                        Press::Primary
                    };
                    self.connection_press(&state, press, window, cx);
                }
                ButtonKey::Cancel => self.connection_press(&state, Press::Cancel, window, cx),
            }
            return true;
        }
        if matches!(state, ConnState::WireMismatch { .. }) && keys::typed(&key) == Some('r') {
            let state = state.clone();
            self.connection_press(&state, Press::Other("Retry".into()), window, cx);
            true
        } else if matches!(state, ConnState::Exited { can_restart: true, .. }) && keys::typed(&key) == Some('n') {
            let state = state.clone();
            self.connection_press(&state, Press::Other("New Agent".into()), window, cx);
            true
        } else {
            false
        }
    }

    fn scroll_dock(&self, delta_y: f32) {
        Self::scroll_by(&self.dock_scroll, delta_y);
    }

    fn scroll_by(scroll: &gpui::ScrollHandle, delta_y: f32) -> bool {
        let cur = scroll.offset();
        let max_y = f32::from(scroll.max_offset().y).max(0.0);
        let clamped = (f32::from(cur.y) + delta_y).clamp(-max_y, 0.0);
        scroll.set_offset(gpui::point(cur.x, gpui::px(clamped)));
        gpui::px(clamped) != cur.y
    }

    /// The window's and the session's bound actions. The composer's own keys never reach here.
    pub(crate) fn on_run(&mut self, run: &Run, window: &mut Window, cx: &mut Context<Self>) {
        match (run.ctx, run.name) {
            ("chat", "abort") if self.wants_composer() => self.abort(window, cx),
            ("chat", "restart_request") => self.restart_request(),
            ("chat", "cycle_thinking") => {
                self.cycle_thinking(window, cx);
            }
            ("chat", "pop_queue") => {
                self.send(Command::PopQueue);
            }
            ("chat", "toggle_thinking") => self.toggle_thinking(),
            ("chat", "toggle_expanded") => self.toggle_expanded(),
            ("chat", "model_picker") => {
                self.composer.update(cx, |c, cx| c.toggle_chip(crate::views::composer::Chip::Model, window, cx));
            }
            ("chat", "mode_picker") => {
                self.composer.update(cx, |c, cx| c.toggle_chip(crate::views::composer::Chip::Mode, window, cx));
            }
            ("chat", "folder_picker") => self.toggle_place(tile::Open::Folder, window, cx),
            ("chat", "host_picker") => self.toggle_place(tile::Open::Host, window, cx),
            ("chat", "toggle_todo") => {
                if !self.agent.todo.is_empty() {
                    self.todo_open = !self.todo_open;
                }
            }
            ("chat", "preview_attachment") => {
                if let Some(last) = self.composer.read(cx).images().len().checked_sub(1) {
                    self.preview_attachment(last, cx);
                }
            }
            ("chat", "toggle_grow") => {
                self.composer.update(cx, |c, cx| c.toggle_grow(cx));
            }
            ("chat", "reply") => self.open_reply(None, window, cx),
            ("chat", "browse_transcript") => self.enter_cursor(),
            ("chat", "edit_external") => self.edit_composer(window, cx),
            ("reply", name) if self.reply.is_some() => return self.reply_action(name, window, cx),
            ("reply", name) => self.cursor_run(name, window, cx),
            // Queue, history and completion are the composer's own keys (`on_composer`). The window's actions are the
            // shell's, which sees the same key (`shell.rs`).
            _ => {
                cx.propagate();
                return;
            }
        }
        self.settle(window, cx);
    }

    pub(super) fn dock_key(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if keys::is(&key, Prim::Space)
            && matches!(&self.dialogs.shown, Some(Dock::Ask(a)) if !a.select().is_typing())
            && self.preview_artifact(cx)
        {
            return true;
        }
        let Some(shown) = self.dialogs.shown.take() else { return false };
        match shown {
            Dock::Ask(a) => {
                if keys::is(&key, Prim::PageUp) || keys::is(&key, Prim::PageDown) {
                    let direction = if keys::is(&key, Prim::PageUp) { 1.0 } else { -1.0 };
                    let has_context = a.question().context.as_ref().is_some_and(|s| !s.trim().is_empty());
                    if !(has_context && Self::scroll_by(&self.dock_scroll, direction * 180.0)) && a.strip().is_some() {
                        let height = f32::from(self.choice_scroll.bounds().size.height);
                        Self::scroll_by(&self.choice_scroll, direction * height * 0.9);
                    }
                }
                // Space pages a document through: a screenful, then the next part; with Shift, back.
                let paging = a.strip().is_some()
                    && !a.select().is_typing()
                    && (keys::is(&key, Prim::Space) || keys::is_with(&key, Prim::Space, Mods::SHIFT));
                if paging && self.page_document(keys::is(&key, Prim::Space), cx) {
                    self.dialogs.shown = Some(Dock::Ask(a));
                    return true;
                }
                let before = a.select().sel;
                let (mut rest, _said) = (*a).key(key, &self.km);
                if let Some(next) = &rest
                    && next.strip().is_some()
                    && next.select().sel != before
                {
                    self.choice_scroll.scroll_to_item(next.select().sel);
                }
                if let Some(artifact) = rest.as_mut().and_then(AskState::take_open) {
                    self.open_artifact(artifact, cx);
                }
                self.dialogs.shown = rest.map(|r| Dock::Ask(Box::new(r)));
            }
            Dock::Approve(a) => {
                let (rest, _said) = (*a).key(key, &self.km);
                self.dialogs.shown = rest.map(|r| Dock::Approve(Box::new(r)));
            }
            Dock::Review(mut r) => {
                if !r.review.editing && self.km.hit(&keymap::REVIEW_OPEN_IN_TILE, &key) {
                    r.in_tile = true;
                    self.dialogs.shown = Some(Dock::Review(r));
                    cx.emit(SessionEvent::OpenView("plan"));
                    return true;
                }
                if !r.review.editing {
                    // The review's own scroll model counts rows, which this view does not have: it learns only
                    // whether the document is at its end, which is when Down hands the keys to the actions.
                    let at_end =
                        f32::from(self.dock_scroll.offset().y) <= 0.5 - f32::from(self.dock_scroll.max_offset().y);
                    r.review.body_h = 1;
                    r.review.body_len = if at_end { 1 } else { 2 };
                    r.review.scroll = 0;
                    if self.km.hit(&keymap::REVIEW_PAGE_UP, &key) {
                        self.scroll_dock(220.0);
                    } else if self.km.hit(&keymap::REVIEW_PAGE_DOWN, &key) {
                        self.scroll_dock(-220.0);
                    } else if self.km.hit(&keymap::REVIEW_TOP, &key)
                        || (r.review.focus == mu_front::review::Focus::Body
                            && self.km.hit(&keymap::REVIEW_DOC_TOP, &key))
                    {
                        self.scroll_dock(1e6);
                    } else if self.km.hit(&keymap::REVIEW_BOTTOM, &key)
                        || (r.review.focus == mu_front::review::Focus::Body
                            && self.km.hit(&keymap::REVIEW_DOC_BOTTOM, &key))
                    {
                        self.scroll_dock(-1e6);
                    } else if r.review.focus == mu_front::review::Focus::Body {
                        if self.km.hit(&keymap::REVIEW_SCROLL_UP, &key) {
                            self.scroll_dock(48.0);
                        } else if self.km.hit(&keymap::REVIEW_SCROLL_DOWN, &key) {
                            self.scroll_dock(-48.0);
                        }
                    }
                }
                match r.review.on_key(key, &self.km) {
                    ReviewResult::Pending => self.dialogs.shown = Some(Dock::Review(r)),
                    ReviewResult::Copy => {
                        cx.write_to_clipboard(ClipboardItem::new_string(r.review.content().to_string()));
                        self.dialogs.shown = Some(Dock::Review(r));
                    }
                    ReviewResult::Edit => {
                        let file = r.review.file.clone();
                        self.dialogs.shown = Some(Dock::Review(r));
                        match file {
                            Some(file) => self.edit_host_file(file, false, "plan", ChildThen::DocEdit, window, cx),
                            None => self.notice("This document is not a file, so there is nothing to edit"),
                        }
                    }
                    ReviewResult::Cancelled => {
                        if r.review.cancel_turn {
                            // gate: allow(destructive-without-confirmed) the user cancelled the plan review that holds this turn
                            self.send(Command::Cancel);
                        }
                        let notice = std::mem::take(&mut r.review.cancel_notice);
                        if !notice.is_empty() {
                            self.notice(&notice);
                        }
                    }
                    ReviewResult::Decided(choice) => {
                        if let Some(tx) = r.reply.take() {
                            // The agent gave up waiting (its receiver is gone) when this fails.
                            ux::gone::reply(tx.send(choice));
                        }
                    }
                }
            }
            Dock::Secret(mut s) => match s.buttons.key(&key, 2, true) {
                Some(ButtonKey::Moved) => {
                    self.dialogs.shown = Some(Dock::Secret(s));
                }
                Some(ButtonKey::Activate(1)) => {
                    let SecretState { ask, text, .. } = *s;
                    // The agent gave up waiting (its receiver is gone) when this fails.
                    ux::gone::reply(ask.reply.send(Some(Zeroizing::new(text.expose_for_send().to_string()))));
                }
                Some(ButtonKey::Activate(0) | ButtonKey::Cancel) => {
                    let SecretState { ask, .. } = *s;
                    // The agent gave up waiting (its receiver is gone) when this fails.
                    ux::gone::reply(ask.reply.send(None));
                }
                Some(ButtonKey::Activate(_)) | None => {
                    if keys::is(&key, Prim::Backspace) {
                        s.text.pop();
                    } else if keys::text_edit(&key) == Some(keys::Text::KillLine) {
                        s.text.clear();
                    } else if let Some(c) = keys::typed(&key) {
                        s.text.push_str(c.encode_utf8(&mut [0; 4]));
                    }
                    self.dialogs.shown = Some(Dock::Secret(s));
                }
            },
            Dock::CommandSecret(s) if keys::is(&key, Prim::PageUp) || keys::is(&key, Prim::PageDown) => {
                let height = f32::from(self.dock_scroll.bounds().size.height);
                self.scroll_dock(if keys::is(&key, Prim::PageUp) { height * 0.9 } else { -height * 0.9 });
                self.dialogs.shown = Some(Dock::CommandSecret(s));
            }
            Dock::CommandSecret(mut s) => match s.buttons.key(&key, 2, true) {
                Some(ButtonKey::Moved) => {
                    self.dialogs.shown = Some(Dock::CommandSecret(s));
                }
                Some(ButtonKey::Activate(1)) => {
                    if s.text.is_empty() {
                        self.dialogs.shown = Some(Dock::CommandSecret(s));
                    } else {
                        let crate::views::dock::CommandSecretState { text, mut reply, .. } = *s;
                        let decision = mu_base::permissions::ApprovalDecision::Allow {
                            scope: mu_base::permissions::ApprovalScope::Once,
                            note: None,
                            patterns: None,
                            model: None,
                            secret: Some(mu_common::secret::Secret::new(text.expose_for_send().to_string())),
                        };
                        if let Some(tx) = reply.take() {
                            // The agent gave up waiting (its receiver is gone) when this fails.
                            ux::gone::reply(tx.send(decision));
                        }
                    }
                }
                Some(ButtonKey::Activate(0) | ButtonKey::Cancel) => {
                    let crate::views::dock::CommandSecretState { mut reply, .. } = *s;
                    if let Some(tx) = reply.take() {
                        // The agent gave up waiting (its receiver is gone) when this fails.
                        ux::gone::reply(tx.send(mu_base::permissions::ApprovalDecision::Deny { note: None }));
                    }
                }
                Some(ButtonKey::Activate(_)) | None => {
                    if keys::is(&key, Prim::Backspace) {
                        s.text.pop();
                    } else if keys::text_edit(&key) == Some(keys::Text::KillWord) {
                        s.text.delete_word();
                    } else if keys::text_edit(&key) == Some(keys::Text::KillLine) {
                        s.text.clear();
                    } else if let Some(c) = keys::typed(&key) {
                        s.text.push_str(c.encode_utf8(&mut [0; 4]));
                    }
                    self.dialogs.shown = Some(Dock::CommandSecret(s));
                }
            },
            Dock::Connection(c, focus) => {
                self.dialogs.shown = Some(Dock::Connection(c, focus));
                return false;
            }
        }
        true
    }

    /// What a click in the dock stands for: the key the same control has (a row's number, the choose key, the
    /// cancel key), pressed as a key would be, so a click and a key can never differ.
    pub(super) fn dock_press(&mut self, press: Press, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Dock::Connection(state, _)) = &self.dialogs.shown {
            let state = state.clone();
            return self.connection_press(&state, press, window, cx);
        }
        let km = self.km.clone();
        let bind = |b: &'static keymap::Bind| km.seqs(b).first().and_then(|s| s.single()).map(|c| c.key());
        let (select, review) = match &self.dialogs.shown {
            Some(Dock::Ask(_) | Dock::Approve(_)) => (true, false),
            Some(Dock::Review(_)) => (false, true),
            _ => (false, false),
        };
        let keys: Vec<Key> = match press {
            Press::Primary if select => bind(&keymap::SELECT_CHOOSE).into_iter().collect(),
            Press::Primary if review => bind(&keymap::REVIEW_CONFIRM).into_iter().collect(),
            Press::Primary => vec![Prim::Submit.key()],
            Press::Cancel if select => bind(&keymap::SELECT_CANCEL).into_iter().collect(),
            Press::Cancel if review => bind(&keymap::REVIEW_CANCEL).into_iter().collect(),
            Press::Cancel => vec![Prim::Cancel.key()],
            Press::Other(label) if label == "Back" => bind(&keymap::SELECT_BACK).into_iter().collect(),
            Press::Other(label) if label == "Open in Tile" => {
                if let Some(Dock::Review(r)) = self.dialogs.shown.as_mut() {
                    r.in_tile = true;
                }
                cx.emit(SessionEvent::OpenView("plan"));
                Vec::new()
            }
            Press::Other(_) => Vec::new(),
            Press::Row(i) => self.row_keys(i),
        };
        for key in keys {
            self.dock_key(key, window, cx);
        }
        self.settle(window, cx);
    }

    /// The keys a click on row `i` of the docked request presses: its number (a confirm's `y` or `n`, a multiple
    /// choice's Space after moving to it), or a move to the row and Return for the free-text and skip rows.
    fn row_keys(&mut self, i: usize) -> Vec<Key> {
        let digit = keys::pick;
        match self.dialogs.shown.as_mut() {
            Some(Dock::Ask(a)) => {
                let q = a.question();
                let (items, multi, confirm) = (q.options.len(), q.multi, q.confirm);
                if i >= items {
                    a.select_mut().sel = i;
                    return vec![Prim::Submit.key()];
                }
                if multi {
                    a.select_mut().select_row(i);
                    vec![Prim::Space.key()]
                } else if confirm {
                    vec![keys::answer(i == 0)]
                } else {
                    match digit(i) {
                        Some(k) => vec![k],
                        None => {
                            a.select_mut().select_row(i);
                            vec![Prim::Submit.key()]
                        }
                    }
                }
            }
            Some(Dock::Approve(a)) => match digit(i) {
                Some(k) => vec![k],
                None => {
                    a.select_mut().select_row(i);
                    Vec::new()
                }
            },
            Some(Dock::Review(_)) => digit(i).into_iter().collect(),
            _ => Vec::new(),
        }
    }

    /// A button of the connection's state.
    fn connection_press(&mut self, state: &ConnState, press: Press, window: &mut Window, cx: &mut Context<Self>) {
        match (state, press) {
            (ConnState::Attaching { .. } | ConnState::Reconnecting { .. }, Press::Cancel) => {
                // Drop all three handles so the bridge can end without stopping the agent.
                self.session = None;
                self.host = None;
                self.drain_task = None;
                self.agent.running = false;
                self.conn = Some(ConnState::Detached { host: self.host_name.clone() });
                self.ended = true;
                self.agent.catching_up = false;
            }
            (ConnState::Reconnecting { can_restart: true, .. }, Press::Primary) => {
                self.request_restart(window, cx);
            }
            (ConnState::Starting { .. }, Press::Cancel) => self.cancel_start(window, cx),
            (ConnState::Restarting { .. }, Press::Cancel) => self.cancel_restart(window, cx),
            (_, Press::Cancel) if state.buttons().0.contains(&"Close Tile") => {
                cx.emit(SessionEvent::CloseTile);
            }
            (_, Press::Other(label)) if label == "Close Tile" => {
                cx.emit(SessionEvent::CloseTile);
            }
            (_, Press::Other(label)) if label == "New Agent" => {
                cx.emit(SessionEvent::NewAgent);
            }
            (ConnState::Exited { can_restart: true, .. }, Press::Primary) => {
                self.request_restart(window, cx);
            }
            (ConnState::Exited { can_restart: false, .. }, Press::Primary) => {
                cx.emit(SessionEvent::NewAgent);
            }
            (ConnState::Detached { .. }, Press::Primary) => {
                cx.emit(SessionEvent::Reattach);
            }
            (ConnState::StartFailed { .. }, Press::Primary) => self.start_again(window, cx),
            (ConnState::WireMismatch { host, can_update: true, .. }, Press::Primary) => {
                cx.emit(SessionEvent::UpdateHost(host.clone()));
            }
            (ConnState::WireMismatch { .. }, Press::Primary) => cx.emit(SessionEvent::Reattach),
            (ConnState::WireMismatch { .. }, Press::Other(label)) if label == "Retry" => {
                cx.emit(SessionEvent::Reattach);
            }
            _ => {}
        }
        self.settle(window, cx);
    }

    fn cursor_key(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(c) = self.cursor.as_mut() else { return false };
        // A key after an action that waits for outputs is the reader's newer intent.
        self.reading = None;
        let out = c.key(&key, &self.agent, &self.transcript, &self.unit_keys, &self.km);
        self.cursor_out(out, window, cx);
        true
    }

    /// A `reply` bind the keymap ran while the transcript cursor is on.
    pub(super) fn cursor_run(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.cursor.as_mut() else { return };
        self.reading = None;
        let out = c.run(name, &self.agent, &self.transcript, &self.unit_keys);
        self.cursor_out(out, window, cx);
    }

    /// What the cursor answers: it leaves, quotes, copies or folds, and the view follows it.
    fn cursor_out(&mut self, out: CursorOut, window: &mut Window, cx: &mut Context<Self>) {
        match out {
            CursorOut::Nothing => {}
            CursorOut::Leave => {
                self.cursor = None;
                self.list.set_follow_mode(FollowMode::Tail);
                self.transcript.new_output = false;
            }
            CursorOut::Quote(texts) => {
                self.cursor = None;
                self.quote_transcript(&texts, window, cx);
            }
            CursorOut::Copy(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            CursorOut::Fold(row, open) => self.fold_row(row, open, window, cx),
            CursorOut::Read(ids, name) => {
                self.after_bodies(ids, Later::Cursor(name), window, cx);
            }
            CursorOut::Open(id) => {
                if let Some(entry) = self.agent.entry(id) {
                    if crate::views::output::Output::of(entry, self.agent.home()).is_some() {
                        cx.emit(SessionEvent::OpenBlock(id));
                    } else if let Some(url) = crate::cursor::text_of(&entry.block)
                        .and_then(|t| crate::views::markdown::bare_urls(&t).into_iter().next())
                    {
                        cx.open_url(&url);
                    }
                }
            }
            CursorOut::QuickLook(id) => self.preview_transcript_image(id, 0, window, cx),
        }
        self.sync_cursor_style();
        self.reveal_cursor();
    }

    /// The composer expects formatted quotes; transcript selections contain plain text or raw Markdown.
    pub(super) fn quote_transcript(&mut self, texts: &[String], window: &mut Window, cx: &mut Context<Self>) {
        let quotes: Vec<_> = texts
            .iter()
            .map(|text| {
                text.lines()
                    .map(|line| if line.is_empty() { ">".to_string() } else { format!("> {line}") })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .collect();
        self.composer.update(cx, |c, cx| c.quote(&quotes, window, cx));
    }

    pub(super) fn enter_cursor(&mut self) {
        if self.cursor.is_none() && !self.request_docked() && self.agent.pty.is_none() && !self.agent.catching_up {
            self.sync_units();
            let mut c = Cursor::default();
            c.init_last(&self.unit_keys);
            self.cursor = Some(c);
            self.sync_cursor_style();
            self.reveal_cursor();
        }
    }
}
