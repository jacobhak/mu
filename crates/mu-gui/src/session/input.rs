//! The keyboard and the clicks that stand for keys: the keys the composer did not take (the dock's, the transcript
//! cursor's, the terminal's), the bound actions, and a click in the dock, which presses the key the same control has.
use super::*;

impl SessionView {
    /// Keys the composer did not take: overlays, docks, external editors, cursor, and terminals, in priority order.
    pub(super) fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = keys::key_of(&ev.keystroke) else { return };
        let ks = &ev.keystroke;
        let is_paste = (ks.key == "v" && (ks.modifiers.platform || ks.modifiers.control))
            || (ks.key == "insert" && ks.modifiers.shift);
        let handled = if self.menu.open && key == Key::plain(KeyCode::Esc) {
            self.menu.open = false;
            true
        } else if (is_paste && self.paste_into_place(cx)) || self.place_key(key, window, cx) {
            true
        } else if self.pointer.is_active() {
            if key == Key::plain(KeyCode::Esc) {
                self.dismiss(cx);
                true
            } else {
                // While Quick Look is open, trap non-window keys so typing doesn't leak behind it.
                self.pointer.quick.is_some()
            }
        } else if self.request_docked() {
            if is_paste { self.paste_into_dock(cx) } else { self.dock_key(key, window, cx) }
        } else if matches!(self.dialogs.shown, Some(Dock::Connection(_))) {
            self.connection_key(key, window, cx)
        } else if let Some(c) = self.child.as_ref() {
            if let Some(t) = c.terminal.as_ref() {
                t.key(key, &self.km);
                true
            } else if key == Key::plain(KeyCode::Enter) {
                self.child_stop(false);
                true
            } else if key == Key::plain(KeyCode::Esc) {
                self.child_stop(true);
                true
            } else {
                false
            }
        } else if self.cursor.is_some() {
            self.cursor_key(key, window, cx)
        } else if let Some(p) = self.agent.pty.as_ref() {
            p.key(key, &self.km);
            true
        } else if key == Key::plain(KeyCode::Esc) && self.attaching_host().is_some() {
            // Gives up attaching: the bridge ends when its session is dropped, and the tile shows it detached.
            self.session = None;
            true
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
            _ => return false,
        }
        cx.notify();
        true
    }

    fn connection_key(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(Dock::Connection(state)) = &self.dialogs.shown else { return false };
        let state = state.clone();
        match key {
            k if k == Key::plain(KeyCode::Enter) => {
                self.connection_press(&state, Press::Primary, window, cx);
                true
            }
            k if k == Key::plain(KeyCode::Esc) => {
                self.connection_press(&state, Press::Cancel, window, cx);
                true
            }
            _ => false,
        }
    }

    fn scroll_dock(&self, delta_y: f32) {
        let cur = self.dock_scroll.offset();
        let max_y = f32::from(self.dock_scroll.max_offset().y).max(0.0);
        let clamped = (f32::from(cur.y) + delta_y).clamp(-max_y, 0.0);
        self.dock_scroll.set_offset(gpui::point(cur.x, gpui::px(clamped)));
    }

    /// The window's and the session's bound actions. The composer's own keys never reach here.
    pub(super) fn on_run(&mut self, run: &Run, window: &mut Window, cx: &mut Context<Self>) {
        // An action stops at its first listener unless it propagates: the window's actions reach the shell from here.
        cx.propagate();
        match (run.ctx, run.name) {
            ("chat", "abort") => {
                if !self.jump_to_end() && self.agent.running {
                    self.send(Command::Cancel);
                }
            }
            ("chat", "cycle_thinking") => {
                self.cycle_thinking(window, cx);
            }
            ("chat", "pop_queue") => {
                self.send(Command::PopQueue);
            }
            ("chat", "toggle_thinking") => self.toggle_thinking(),
            ("chat", "toggle_expanded") => self.toggle_expanded(),
            ("chat", "reply") => self.enter_cursor(),
            ("chat", "edit_external") => self.edit_composer(window, cx),
            ("reply", name) => self.cursor_run(name, window, cx),
            // Queue, history and completion are the composer's own keys (`on_composer`). The window's actions are the
            // shell's, which sees the same key (`shell.rs`).
            ("window", _) | ("menu", _) => {}
            _ => {}
        }
        self.settle(window, cx);
    }

    pub(super) fn dock_key(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(shown) = self.dialogs.shown.take() else { return false };
        match shown {
            Dock::Ask(a) => {
                if key == Key::plain(KeyCode::PageUp) {
                    self.scroll_dock(180.0);
                } else if key == Key::plain(KeyCode::PageDown) {
                    self.scroll_dock(-180.0);
                }
                let (rest, _said) = (*a).key(key, &self.km);
                self.dialogs.shown = rest.map(|r| Dock::Ask(Box::new(r)));
            }
            Dock::Approve(a) => {
                let (rest, _said) = (*a).key(key, &self.km);
                self.dialogs.shown = rest.map(|r| Dock::Approve(Box::new(r)));
            }
            Dock::Review(mut r) => {
                if !r.review.editing && key == Key::plain(KeyCode::Char('o')) {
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
                            None => self.notice("this document is not a file, so there is nothing to edit"),
                        }
                    }
                    ReviewResult::Cancelled => {
                        if r.review.cancel_turn {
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
                            let _ = tx.send(choice);
                        }
                    }
                }
            }
            Dock::Secret(mut s) => match key.code {
                KeyCode::Enter => {
                    let SecretState { ask, text, .. } = *s;
                    // The agent gave up waiting (its receiver is gone) when this fails.
                    let _ = ask.reply.send(Some(Zeroizing::new(text)));
                }
                KeyCode::Esc => {
                    let SecretState { ask, .. } = *s;
                    // The agent gave up waiting (its receiver is gone) when this fails.
                    let _ = ask.reply.send(None);
                }
                KeyCode::Backspace => {
                    s.text.pop();
                    self.dialogs.shown = Some(Dock::Secret(s));
                }
                KeyCode::Char('u') if key.mods == Mods::CTRL => {
                    s.text.clear();
                    self.dialogs.shown = Some(Dock::Secret(s));
                }
                KeyCode::Char(c) if !key.mods.intersects(Mods::CTRL | Mods::ALT | Mods::SUPER) => {
                    s.text.push(c);
                    self.dialogs.shown = Some(Dock::Secret(s));
                }
                _ => self.dialogs.shown = Some(Dock::Secret(s)),
            },
            Dock::Connection(c) => {
                self.dialogs.shown = Some(Dock::Connection(c));
                return false;
            }
        }
        true
    }

    /// What a click in the dock stands for: the key the same control has (a row's number, the choose key, the
    /// cancel key), pressed as a key would be, so a click and a key can never differ.
    pub(super) fn dock_press(&mut self, press: Press, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Dock::Connection(state)) = &self.dialogs.shown {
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
            Press::Primary => vec![Key::plain(KeyCode::Enter)],
            Press::Cancel if select => bind(&keymap::SELECT_CANCEL).into_iter().collect(),
            Press::Cancel if review => bind(&keymap::REVIEW_CANCEL).into_iter().collect(),
            Press::Cancel => vec![Key::plain(KeyCode::Esc)],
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
        let digit =
            |i: usize| char::from_digit(i as u32 + 1, 10).filter(|_| i < 9).map(|c| Key::plain(KeyCode::Char(c)));
        match self.dialogs.shown.as_mut() {
            Some(Dock::Ask(a)) => {
                let q = a.question();
                let (items, multi, confirm) = (q.options.len(), q.multi, q.confirm);
                if i >= items {
                    a.select_mut().sel = i;
                    return vec![Key::plain(KeyCode::Enter)];
                }
                if multi {
                    a.select_mut().select_row(i);
                    vec![Key::plain(KeyCode::Char(' '))]
                } else if confirm {
                    vec![Key::plain(KeyCode::Char(if i == 0 { 'y' } else { 'n' }))]
                } else {
                    match digit(i) {
                        Some(k) => vec![k],
                        None => {
                            a.select_mut().select_row(i);
                            vec![Key::plain(KeyCode::Enter)]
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
                // Gives up: the bridge ends when its session is dropped, and the tile shows it detached.
                self.session = None;
                self.conn = Some(ConnState::Detached { host: self.host_name.clone() });
                self.ended = true;
            }
            (_, Press::Cancel | Press::Other(_)) if state.buttons().0.contains(&"Close Tile") => {
                cx.emit(SessionEvent::CloseTile);
            }
            (
                ConnState::Detached { .. } | ConnState::Controlled { .. } | ConnState::Busy { .. } | ConnState::Locked,
                Press::Primary,
            ) => {
                cx.emit(SessionEvent::Reattach);
            }
            (ConnState::Controlled { .. }, Press::Cancel) => {
                self.conn = None;
            }
            (ConnState::Locked, Press::Cancel) => {
                cx.emit(SessionEvent::CloseTile);
            }
            (ConnState::StartFailed { .. }, Press::Primary) => self.start_again(window, cx),
            _ => {}
        }
        self.settle(window, cx);
    }

    fn cursor_key(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(c) = self.cursor.as_mut() else { return false };
        let out = c.key(&key, &self.agent, &self.km);
        self.cursor_out(out, window, cx);
        true
    }

    /// A `reply` bind the keymap ran while the transcript cursor is on.
    fn cursor_run(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.cursor.as_mut() else { return };
        let out = c.run(name, &self.agent);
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
                self.composer.update(cx, |c, cx| c.quote(&texts, window, cx));
            }
            CursorOut::Copy(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            CursorOut::Fold(id) => transcript::toggle(&mut self.agent, id),
            CursorOut::Open(id) => cx.emit(SessionEvent::OpenBlock(id)),
            CursorOut::QuickLook(id) => {
                self.pointer.quick = Some((id, 0));
            }
        }
        if let Some(c) = &self.cursor
            && c.at == self.agent.entries().last().map(|e| e.id)
        {
            self.list.set_follow_mode(FollowMode::Tail);
            self.transcript.new_output = false;
        }
        self.reveal_cursor();
    }

    pub(super) fn enter_cursor(&mut self) {
        if self.cursor.is_none() && !self.request_docked() {
            let mut c = Cursor::default();
            c.init_last(&self.agent);
            self.cursor = Some(c);
            self.reveal_cursor();
        }
    }
}
