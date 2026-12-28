//! How a session draws: the transcript as a virtual list of units, the dock and the composer over it, the program's
//! screen, and the layers of the pointer (the context menu, Quick Look).
use super::*;
use crate::zoom::pt;
use mu_base::config::AskLayout;

#[cfg(test)]
impl SessionView {
    pub(crate) fn history_scroll_target(&self) -> Option<(gpui::Point<gpui::Pixels>, gpui::Pixels)> {
        if self.paging || self.agent.catching_up {
            return None;
        }
        Some((self.list.viewport_bounds().center(), self.list.max_offset_for_scrollbar().y))
    }
}

impl SessionView {
    pub(super) fn sync_units(&mut self) -> bool {
        let top = (!self.list.is_following_tail()).then(|| self.list.logical_scroll_top());
        let top_row = top.and_then(|top| self.unit_keys.get(top.item_ix)).and_then(UnitKey::row);
        self.transcript.scroll_anchor = top_row;
        let keys = if self.agent.catching_up && !self.agent.replaying_retained {
            Vec::new()
        } else {
            transcript::keys(&self.agent, &self.transcript)
        };
        if keys == self.unit_keys {
            return false;
        }
        let old = &self.unit_keys;
        let most = old.len().min(keys.len());
        let head = old.iter().zip(&keys).take_while(|(a, b)| a == b).count();
        let tail = old.iter().rev().zip(keys.iter().rev()).take(most - head).take_while(|(a, b)| a == b).count();
        let (gone, came) = (head..old.len() - tail, head..keys.len() - tail);
        if gone.len() == came.len() {
            self.list.remeasure_items(gone);
        } else {
            self.list.splice(gone, came.len());
        }
        if let Some((mut top, row)) = top.zip(top_row)
            && let Some(next) = crate::cursor::visible_row(row, old, &keys)
            && let Some(index) = crate::cursor::index(&keys, next)
        {
            top.item_ix = index;
            if row != next {
                top.offset_in_item = gpui::px(0.);
            }
            if self.list.logical_scroll_top() != top {
                self.list.scroll_to(top);
            }
        }
        if let Some(cursor) = &mut self.cursor {
            cursor.reconcile(&self.agent, &self.transcript, old, &keys);
        }
        self.transcript.folds.retain(|row, _| self.agent.entry(row.anchor).is_some());
        self.transcript.presented.retain(|id| self.agent.entry(id).is_some());
        let live_inputs = self.live_job_inputs();
        mu_front::live_jobs::retain_folds(&mut self.transcript.job_folds, &live_inputs);
        self.unit_keys = keys;
        self.sync_cursor_style();
        true
    }

    pub(super) fn reset_outline(&mut self) {
        self.cursor = None;
        self.pointer = Default::default();
        self.transcript.folds.clear();
        self.transcript.job_folds.clear();
        self.transcript.hover = None;
        self.transcript.scroll_anchor = None;
        self.transcript.turn_overflows = None;
        *self.transcript.live.borrow_mut() = None;
        self.transcript.wanted.borrow_mut().clear();
        self.transcript.presented.reset();
        self.unit_keys.clear();
        self.list.reset(0);
        self.sync_cursor_style();
    }

    pub(super) fn fold_row(&mut self, row: RowId, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        transcript::set_open(&mut self.agent, &mut self.transcript, row, open);
        self.transcript.turn_overflows = None;
        self.sync_units();
        self.sync_bodies(window, cx);
    }

    pub(super) fn reveal_cursor(&mut self) {
        let Some(row) = self.cursor.as_ref().and_then(|c| c.at) else { return };
        let Some(i) = crate::cursor::index(&self.unit_keys, row) else { return };
        self.list.pause_following_tail();
        self.list.scroll_to_reveal_item(i);
    }

    fn live_job_inputs(&self) -> Vec<mu_front::live_jobs::LiveJobInput> {
        self.agent
            .jobs
            .iter()
            .filter(|j| j.state.is_active())
            .map(|j| mu_front::live_jobs::LiveJobInput {
                name: j.name.clone(),
                kind: j.kind,
                running: j.state == mu_base::events::SubagentState::Running,
            })
            .collect()
    }

    fn active_jobs(&self) -> usize {
        self.agent.jobs.iter().filter(|j| j.state.is_active()).count()
    }

    fn visible_live_job_rows(&self) -> usize {
        let inputs = self.live_job_inputs();
        mu_front::live_jobs::plan(&inputs, self.transcript.depth, &self.transcript.job_folds).len()
    }

    /// The transcript's region: the units are a virtual list, which builds those in view, anchored at the bottom, and
    /// keeps following the end until the reader scrolls. The padding is the column's; under the last unit it leaves
    /// room for the pill. Drawn by the transcript's pane, when this view notifies.
    pub(super) fn draw_transcript(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let below = metrics::PAD + if self.transcript.new_output { metrics::CONTROL_H_SM + metrics::PAD } else { 0.0 };
        // A bottom-following ListState anchors past the last item, so bounds_for_item cannot measure this turn.
        let jobs = self.visible_live_job_rows();
        let turn = (jobs > 0)
            .then(|| {
                let start = self.unit_keys.iter().rposition(UnitKey::is_turn_start)?;
                let end = self.unit_keys.iter().rposition(|k| !k.is_live_job())?;
                Some((start, end, self.unit_keys[start].row()))
            })
            .flatten();
        let edges = Rc::new(std::cell::Cell::new((None, None)));
        let measured = edges.clone();
        let units = list(
            self.list.clone(),
            cx.processor(move |this, ix: usize, window, cx| {
                let unit = this.render_unit(ix, window, cx);
                let Some((start, end, _)) = turn.filter(|(start, end, _)| ix == *start || ix == *end) else {
                    return unit;
                };
                let measured = measured.clone();
                let probe = gpui::canvas(
                    move |bounds, _, _| {
                        let (mut top, mut bottom) = measured.get();
                        if ix == start {
                            top = Some(bounds.top());
                        }
                        if ix == end {
                            bottom = Some(bounds.bottom());
                        }
                        measured.set((top, bottom));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0();
                div().relative().w_full().child(unit).child(probe).into_any_element()
            }),
        )
        .size_full()
        .px(pt(metrics::PAD))
        .pt(pt(metrics::PAD))
        .pb(pt(below))
        .into_any_element();
        // The list takes up the end again only in its layout, after the scroll that got there, and a scroll notifies
        // the pane, not this view: once laid out, a reader who left or reached the end changes what the window holds.
        let (state, browsing, weak) = (self.list.clone(), self.agent.browsing(), cx.weak_entity());
        let current = self.transcript.job_layout;
        let overflows = self.transcript.turn_overflows;
        let depth = self.transcript.depth;
        let settle = gpui::canvas(
            move |_, window, cx| {
                let (top, bottom) = edges.take();
                if jobs > 0 && state.is_following_tail() {
                    let zoom = crate::zoom::factor(window);
                    let size = state.viewport_bounds().size;
                    let width = f32::from(size.width) / zoom;
                    let height = f32::from(size.height) / zoom;
                    let usable = (height - 2.0 * metrics::PAD).max(0.0);
                    let (layout, next_overflows) = match (turn, top, bottom) {
                        (None, _, _) => (transcript::JobLayout::fit(width, height, 0., jobs), None),
                        (Some((_, _, start)), Some(a), Some(b)) => {
                            let used = f32::from(b - a) / zoom;
                            if used >= usable {
                                (
                                    transcript::JobLayout::fit_overflow(width, height, jobs),
                                    Some(transcript::TurnOverflow { start, width, height, depth }),
                                )
                            } else {
                                (transcript::JobLayout::fit(width, height, used, jobs), None)
                            }
                        }
                        (Some((_, _, start)), _, _) => {
                            let cached = overflows.filter(|o| {
                                o.start == start
                                    && o.depth == depth
                                    && width <= o.width + 1.0
                                    && height <= o.height + 1.0
                            });
                            if let Some(kept) = cached {
                                (transcript::JobLayout::fit_overflow(width, height, jobs), Some(kept))
                            } else if current == transcript::JobLayout::Count {
                                (
                                    transcript::JobLayout::fit_overflow(width, height, jobs),
                                    Some(transcript::TurnOverflow { start, width, height, depth }),
                                )
                            } else {
                                (transcript::JobLayout::fit(width, height, height, jobs), None)
                            }
                        }
                    };
                    if layout != current || next_overflows != overflows {
                        let weak = weak.clone();
                        window.defer(cx, move |_, cx| {
                            ux::gone::update(&weak, cx, |this, cx| {
                                let changed = this.transcript.job_layout != layout;
                                this.transcript.job_layout = layout;
                                this.transcript.turn_overflows = next_overflows;
                                if changed {
                                    this.sync_units();
                                    cx.notify();
                                }
                            });
                        });
                    }
                }
                if state.is_following_tail() == browsing {
                    window.defer(cx, move |_, cx| {
                        ux::gone::update(&weak, cx, |this, cx| {
                            if this.list.is_following_tail() == this.agent.browsing() {
                                this.sync_history();
                                this.sync_units();
                                cx.notify();
                            }
                        });
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_0();
        div().relative().size_full().child(units).child(settle).into_any_element()
    }

    /// The unit `ix` of the list, for the list to measure and paint.
    fn render_unit(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let _frame = crate::guard::Render::begin();
        let toggle = Self::toggle_fn(cx);
        let c =
            ViewCtx { t: &self.t, focused: self.focused, dimmed: self.dimmed, hints: self.hints.then_some(&*self.km) };
        let unit = transcript::render_unit(&c, &self.agent, &self.transcript, &toggle, &self.unit_keys, ix);
        // The pictures the unit drew an icon for are asked for once the frame is done: images that are never shown
        // are never fetched.
        let wanted = std::mem::take(&mut *self.transcript.wanted.borrow_mut());
        if !wanted.is_empty() {
            cx.defer_in(window, move |this, window, cx| {
                for (id, index) in wanted {
                    if let Some(f) = this.agent.want_image(id, index) {
                        this.apply(f, window, cx);
                    }
                }
            });
        }
        let presented = self.transcript.presented.wanted.take();
        if !presented.is_empty() {
            cx.defer_in(window, move |this, _, cx| {
                for request in presented {
                    this.load_presentation(request, cx);
                }
            });
        }
        unit
    }

    /// A terminal that opens before its card is laid out is sized to the window; the card's own width takes over
    /// from its first frame (`fit_pty`).
    pub(super) fn fit_pty_to_window(&mut self, window: &Window) {
        let s = window.viewport_size();
        self.fit_pty(s.width, s.height, crate::zoom::factor(window));
    }

    /// The terminal's size follows its card: its columns from the card's width, its rows from how much of the list
    /// the card can have, in the cells the terminal uses (its own text metrics). The terminal hears of a change only.
    fn fit_pty(&mut self, width: gpui::Pixels, height: gpui::Pixels, zoom: f32) {
        let cell_w = ty::CODE.size * 0.6 * zoom;
        let cols = (f32::from(width) / cell_w).max(0.0) as usize;
        let rows = (f32::from(height) / (ty::CODE.line * zoom)).max(0.0) as usize;
        self.agent.set_size(cols, rows);
    }

    /// What the live terminal card tells of its width as it is laid out: the terminal is sized by it, after the frame.
    pub(super) fn pty_fit(cx: &mut Context<Self>) -> crate::views::pty::Fit {
        let weak: WeakEntity<Self> = cx.weak_entity();
        Rc::new(move |width, window, cx: &mut App| {
            let weak = weak.clone();
            let zoom = crate::zoom::factor(window);
            window.defer(cx, move |_, cx| {
                ux::gone::update(&weak, cx, |this, _| {
                    let height = this.list.viewport_bounds().size.height;
                    this.fit_pty(width, height, zoom);
                });
            });
        })
    }

    fn toggle_fn(cx: &mut Context<Self>) -> Toggle {
        let weak: WeakEntity<Self> = cx.weak_entity();
        Rc::new(move |row, window, cx: &mut App| {
            ux::gone::update(&weak, cx, |s, cx| {
                let Some(i) = crate::cursor::index(&s.unit_keys, row) else { return };
                if let Some(open) = s.unit_keys[i].expanded() {
                    s.fold_row(row, !open, window, cx);
                    cx.notify();
                }
            });
        })
    }
}

impl Render for SessionView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _frame = crate::guard::Render::begin();
        self.focused = self.focus.contains_focused(window, cx) || self.composer.read(cx).has_focus(window, cx);
        let focused = self.focused;
        let mode = self.key_mode();
        let title = self.title();
        let c = ViewCtx { t: &self.t, focused, dimmed: self.dimmed, hints: self.hints.then_some(&*self.km) };

        let weak: WeakEntity<Self> = cx.weak_entity();
        let menu_pick: tile::Pick = Rc::new(move |press, window, cx: &mut App| {
            ux::gone::update(&weak, cx, |s, cx| s.menu_press(press, window, cx));
        });
        self.menu.cold = self.read_session().is_some();
        self.menu.lifecycle = self.membership().and_then(crate::lifecycle::shown_action);
        self.menu.exited = matches!(self.conn, Some(ConnState::Exited { .. }));
        self.menu.can_restart = self.can_restart();
        self.menu.has_agent = self.draft.is_none() && self.binding.is_some() && !matches!(self.phase(), Phase::Exited);
        // An ask whose options have artifacts: in layout A the artifact is the tile's body and the header names it;
        // in layout B it is a pane beside the tile.
        let in_tile = self.ask_with_artifacts() && self.ask_layout == AskLayout::Tile;
        let beside = self.artifact_pane_open();
        let artifact_head = if in_tile { self.artifact_header(cx) } else { None };
        let header = (!self.floating).then(|| match (self.place(), artifact_head) {
            (_, Some((name, trailing))) => {
                dim(&c, tile::artifact_header(&c, &name, trailing, &self.menu, Some(&menu_pick)))
            }
            // A draft's folder and host are its pop-up buttons, where the title and the host sit once it has a session.
            (Some(place), None) => dim(&c, tile::draft_header(&c, &place, &self.menu, Some(&menu_pick))),
            (None, None) => dim(&c, tile::header(&c, &title, &self.host_name, &self.menu, Some(&menu_pick))),
        });
        // The history is drawn once it is all read, not as each message arrives. The transcript is its own cached
        // region (`draw_transcript`): a frame the window draws for something else (a caret blink, another tile)
        // replays it.
        let units = Pane::element(&self.transcript_pane, StyleRefinement::default().flex_1().min_h_0().w_full());
        // A draft that needs setting up shows its checklist where the transcript will be.
        let body_content = match &self.setup_card {
            Some(card) if (self.draft.is_some() || self.held.is_some()) && self.first.is_none() => {
                let weak: WeakEntity<Self> = cx.weak_entity();
                let press: onboarding::Press = Rc::new(move |step, _, cx: &mut App| {
                    ux::gone::update(&weak, cx, |_, cx| cx.emit(SessionEvent::SetupStep(step)));
                });
                onboarding::card(&c, card, press)
            }
            _ => units.into_any_element(),
        };
        let mut transcript_area = div().relative().flex().flex_col().flex_1().min_h_0().child(body_content);
        if self.transcript.new_output {
            let weak: WeakEntity<Self> = cx.weak_entity();
            let jump: transcript::PillClick = Rc::new(move |_, cx| {
                ux::gone::update(&weak, cx, |s, cx| {
                    s.jump_to_end();
                    cx.notify();
                });
            });
            transcript_area = transcript_area.child(transcript::pill_click(&c, jump));
        }
        let weak: WeakEntity<Self> = cx.weak_entity();
        let fold_todo: transcript::TodoFold = Rc::new(move |_, cx: &mut App| {
            ux::gone::update(&weak, cx, |s, cx| {
                s.todo_open = !s.todo_open;
                cx.notify();
            });
        });
        transcript_area = transcript_area.children(transcript::todo_overlay(
            &c,
            &self.agent.todo,
            self.todo_open,
            &self.todo_scroll,
            fold_todo,
            transcript::selection_for(&self.transcript, transcript::TextTarget::Todo).as_ref(),
        ));
        // The composer floats over the bottom of the body. An invisible copy holds its height in the flow (a hidden
        // element is laid out but not painted, so the field's input is registered once, by the visible copy): the
        // transcript and the dock keep clear of it, in the same frame. The dock is never dimmed.
        let weak: WeakEntity<Self> = cx.weak_entity();
        let act: floating::Act = Rc::new(move |cancel, _window, cx: &mut App| {
            ux::gone::update(&weak, cx, |s, cx| {
                s.child_stop(cancel);
                cx.notify();
            });
        });
        let weak: WeakEntity<Self> = cx.weak_entity();
        let press: Click = Rc::new(move |press, window, cx: &mut App| {
            ux::gone::update(&weak, cx, |s, cx| s.dock_press(press, window, cx));
        });
        let dock: Option<AnyElement> = request::dock_with(
            &c,
            &self.dialogs,
            &self.km,
            Some(&press),
            Some(&self.dock_scroll),
            Some(&self.choice_scroll),
        )
        .or_else(|| self.child_line().map(|(line, mode)| floating::editing(&c, &line, mode, Some(act))));
        // A wire mismatch: its banner under the header, and the transcript dimmed beneath it.
        let banner = request::banner(&c, &self.dialogs, Some(&press));
        // GPUI applies opacity per primitive, which would let text show through the todo panel.
        if self.dimmed || banner.is_some() {
            let backdrop = if self.dimmed { c.t.sunk } else { c.t.window };
            transcript_area =
                transcript_area.child(div().absolute().inset_0().bg(backdrop.opacity(1.0 - crate::views::DIM_OPACITY)));
        }
        let count = self.active_jobs();
        let badge = (count > 0 && self.transcript.job_layout == transcript::JobLayout::Count).then(|| {
            ux::press::pressable_fill(
                "active-jobs",
                transcript::job_count(c.t, count),
                Some(c.t.fill),
                ux::press::KeyRoute::Bind(&keymap::JOBS),
                cx.listener(|_, _, _, cx| cx.emit(SessionEvent::OpenView("jobs"))),
            )
        });
        let floating = dim(
            &c,
            div()
                .flex()
                .items_center()
                .child(div().flex_1().min_w_0().child(render_composer(&c, self.composer.read(cx), &self.agent)))
                .children(badge),
        );
        let strip = self.membership_strip(&c, cx);
        let body = div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(match self.child_screen() {
                Some((rows, _)) => program_screen(
                    &c,
                    &rows,
                    transcript::selection_for(&self.transcript, transcript::TextTarget::Program).as_ref(),
                ),
                None if in_tile => div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .child(self.artifact_element())
                    .into_any_element(),
                None => transcript_area.into_any_element(),
            })
            .children(dock.map(|d| {
                div()
                    .flex()
                    .flex_col()
                    .flex_shrink(1.0)
                    .min_h_0()
                    .w_full()
                    // A strip takes the tile's width; any other request sits in the prose column.
                    .when(!in_tile && !beside, |d| d.max_w(pt(metrics::PROSE_MAX_W + 2.0 * metrics::PAD)).mx_auto())
                    .child(d)
            }))
            .children(strip)
            .child(div().flex_none().child(floating));

        let weak: WeakEntity<Self> = cx.weak_entity();
        let pick: context::Pick = Rc::new(move |press, window, cx: &mut App| {
            ux::gone::update(&weak, cx, |s, cx| s.context_press(press, window, cx));
        });
        let context_menu = self.pointer.menu.as_ref().map(|m| context::view(&c, &self.menu_items(), m.at, &pick));
        let column = div()
            .key_context(mode)
            .flex()
            .flex_col()
            .min_h_0()
            .min_w_0()
            .when_some(header, |d, h| d.child(h).child(separator(c.t)))
            .children(banner)
            .child(body);
        let content = if beside {
            div()
                .size_full()
                .flex()
                .child(column.flex_1())
                .child(div().flex_none().w(pt(metrics::DIVIDER)).h_full().bg(c.t.separator))
                .child(div().flex_1().min_w_0().h_full().child(self.artifact_element()))
        } else {
            column.size_full()
        };
        div()
            .track_focus(&self.focus)
            .key_context("window")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .min_h_0()
            // Before the children: a press in the transcript starts its selection afresh, and one elsewhere (the
            // composer) lets go of it. An open menu stays for its own click.
            .capture_any_mouse_down(cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                if ev.button == MouseButton::Left && this.pointer.menu.is_none() {
                    this.clear_pointer(cx);
                }
                // The press focuses this view's own handle; a selection does not hold the keys, so they go back to
                // the composer once the press is through.
                cx.defer_in(window, |this, window, cx| this.sync_focus(window, cx));
            }))
            // Cmd+C copies the pointer's selection; with none, the key is the composer's.
            .capture_action(cx.listener(|this, _: &gpui_component::input::Copy, window, cx| {
                if this.copy_selected(window, cx) {
                    cx.stop_propagation();
                }
            }))
            // Cmd+V: paste into an active request dock first; else attach a clipboard image; else the composer's paste.
            .capture_action(cx.listener(|this, _: &gpui_component::input::Paste, window, cx| {
                if this.paste_into_dock(cx) || this.paste_image(window, cx) {
                    cx.stop_propagation();
                }
            }))
            // Files dropped on the tile are attached.
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, window, cx| {
                this.attach_files(paths.paths().to_vec(), window, cx)
            }))
            .capture_key_down(cx.listener(|this, _: &KeyDownEvent, window, cx| this.cancel_reading(window, cx)))
            .on_action(cx.listener(|this, run: &Run, window, cx| this.on_run(run, window, cx)))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| this.on_key(ev, window, cx)))
            .child(content)
            .children(context_menu)
            .children(
                self.reply
                    .as_ref()
                    .filter(|_| !self.request_docked())
                    .map(|s| crate::views::reply::render(s, &self.t, cx)),
            )
    }
}

/// A program's screen in the tile: its text rows as the program printed them.
fn program_screen(c: &ViewCtx, rows: &[String], select: Option<&crate::views::markdown::TextSelect>) -> AnyElement {
    let mut screen = mono(c.t)
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .px(pt(metrics::PAD))
        .py(pt(metrics::PAD))
        .text_color(c.t.secondary);
    for (i, row) in rows.iter().enumerate() {
        screen = screen.child(
            crate::views::markdown::selectable_mono(c.t, i as u64 + 1, row, c.t.secondary, select)
                .flex_none()
                .whitespace_nowrap(),
        );
    }
    dim(c, div().flex().flex_col().flex_1().min_h_0().child(screen)).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn a_short_model_retry_counts_down_in_the_cached_transcript(cx: &mut TestAppContext) {
        cx.update(gpui_component::init);
        mu_testutil::home();
        let (view, vcx) = cx.add_window_view(|window, cx| {
            let agent = AgentView::new(true, false);
            SessionView::new(agent, Rc::new(Keymap::defaults()), Theme::build(0), Home::from_env(), window, cx)
        });
        let now = Instant::now();
        view.update(vcx, |v, cx| {
            v.agent.on_event_at(
                AgentEvent::Retry { attempt: 2, max_attempts: 3, delay: Duration::from_secs(4), reason: "429".into() },
                now,
            );
            v.sync_units();
            assert_eq!(v.pace(), Pace::Clock);
            cx.notify();
        });
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        assert!(vcx.debug_bounds("retry-countdown-4").is_some());
        let built = crate::pane::draws("transcript");

        // The animation loop does these three operations on each tick. Feed it explicit times.
        for (elapsed, selector) in [(1, "retry-countdown-3"), (4, "retry-history")] {
            view.update(vcx, |v, cx| {
                v.agent.tick(now + Duration::from_secs(elapsed));
                assert!(v.sync_units(), "a changed retry row must be remeasured");
                cx.notify();
            });
            vcx.update(|window, cx| window.draw(cx).clear(cx));
            assert!(vcx.debug_bounds(selector).is_some(), "{selector} was not drawn");
        }
        assert!(vcx.debug_bounds("retry-countdown-3").is_none());
        view.read_with(vcx, |v, _| assert_eq!(v.pace(), Pace::Still));
        assert!(crate::pane::draws("transcript") > built);
    }
}
