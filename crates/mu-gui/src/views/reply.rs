//! The reply picker: a modal slice of the transcript, with word-range selection shared with the TUI.
use super::{Icon, icon, meta, mono, popover, prose, separator, small, text};
use crate::session::SessionView;
use crate::theme::{Theme, metrics, mono as mono_family, sans, ty};
use crate::ux::{buttons, gone, press};
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{
    App, Context, Div, MouseButton, Pixels, Point, ScrollHandle, StyledText, TextLayout, TextRun, WeakEntity, Window,
    canvas, div, font, point, px, relative,
};
use mu_front::keymap;
use mu_front::reply::{Kind, ReplyPicker, Unit};
use std::cell::Cell;
use std::rc::Rc;

// Together these address a word in document order, independent of wrapping.
type Word = (usize, usize);

#[derive(Clone, Copy)]
struct Gesture {
    unit: usize,
    down_at: Point<Pixels>,
    from: Option<Word>,
    last: Option<Word>,
}

impl Gesture {
    fn drag_target(self, at: Point<Pixels>, to: Word) -> Option<Word> {
        let from = self.from?;
        let dx = f32::from(at.x - self.down_at.x);
        let dy = f32::from(at.y - self.down_at.y);
        // A drag can start and end in the same word; only pointer travel distinguishes it from a click.
        match self.last {
            None if dx.hypot(dy) >= 3.0 => Some(from),
            Some(last) if last != to => Some(from),
            _ => None,
        }
    }
}

pub struct State {
    pub picker: ReplyPicker,
    scroll: ScrollHandle,
    reveal_pending: Rc<Cell<bool>>,
    gesture: Rc<Cell<Option<Gesture>>>,
}

impl State {
    pub fn new(picker: ReplyPicker) -> Self {
        let mut state =
            Self { picker, scroll: ScrollHandle::new(), reveal_pending: Rc::default(), gesture: Rc::default() };
        state.reveal();
        state
    }

    /// The number of units even partly visible in the last laid-out page.
    pub fn page(&self) -> usize {
        let view = self.scroll.bounds();
        (0..self.picker.units().len())
            .filter(|&i| {
                self.scroll.bounds_for_item(i).is_some_and(|b| b.bottom() > view.top() && b.top() < view.bottom())
            })
            .count()
            .max(1)
    }

    /// Bring the keyboard cursor into view on the next layout.
    pub fn reveal(&mut self) {
        self.reveal_pending.set(true);
    }
}

pub fn render(state: &State, t: &Theme, cx: &mut Context<SessionView>) -> impl IntoElement + use<> {
    let weak = cx.weak_entity();
    let picker = &state.picker;
    let out = state.gesture.clone();
    let up = state.gesture.clone();
    let body = press::surface_up(
        div()
            .id("reply-scroll")
            .debug_selector(|| "reply-scroll".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&state.scroll)
            .on_mouse_up_out(MouseButton::Left, move |_, _, _| out.set(None))
            .p(pt(metrics::GRID))
            .children(picker.units().iter().enumerate().map(|(i, u)| unit(state, t, i, u, &weak))),
        move |_, _, _| up.set(None),
    );
    let title = text(t, ty::HEADLINE)
        .flex()
        .items_center()
        .justify_between()
        .gap(pt(metrics::GRID))
        .child("Quote in Reply")
        .child(meta(t).child(format!("Reply {} of {}", picker.index() + 1, picker.len())));
    let items = [
        ("Older", "reply-older", &keymap::REPLY_PREV_REPLY),
        ("Newer", "reply-newer", &keymap::REPLY_NEXT_REPLY),
        ("Cancel", "reply-cancel", &keymap::REPLY_CLOSE),
        ("Quote", "reply-quote", &keymap::REPLY_QUOTE),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (label, selector, bind))| buttons::ButtonItem {
        label: label.into(),
        action: bind.name,
        id: ("reply-button", i),
        selector: Some(selector.into()),
        key: press::KeyRoute::Bind(bind),
    })
    .collect();
    let press: buttons::OnPress<&'static str> = Rc::new(move |name, window: &mut Window, cx: &mut App| {
        gone::update(&weak, cx, |session, cx| session.reply_action(name, window, cx));
    });
    div().absolute().inset_0().occlude().bg(t.scrim).flex().items_center().justify_center().p(pt(metrics::GRID)).child(
        popover(t)
            .id("reply-picker")
            .debug_selector(|| "reply-picker".into())
            .p_0()
            .overflow_hidden()
            .w_full()
            .max_w(pt(metrics::PROSE_MAX_W))
            .h(relative(0.8))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap(pt(metrics::GRID))
                    .p(pt(metrics::PAD))
                    .child(title)
                    .child(small(t).child("Click to mark a sentence. Drag to select words.")),
            )
            .child(separator(t))
            .child(body)
            .child(separator(t))
            .child(div().p(pt(metrics::PAD)).child(buttons::row(
                t,
                true,
                buttons::ButtonFocus::default(),
                items,
                Some(&press),
            ))),
    )
}

fn unit(state: &State, t: &Theme, i: usize, u: &Unit, weak: &WeakEntity<SessionView>) -> Div {
    let picker = &state.picker;
    let code = u.kind == Kind::Code;
    let mut font = font(if code { mono_family() } else { sans() });
    font.weight = match u.kind {
        Kind::Code => ty::CODE.weight,
        Kind::Heading => ty::PROSE.emphasized,
        _ => ty::PROSE.weight,
    };
    let mut marked = false;
    let mut runs = Vec::new();
    let mut add = |len, background_color| {
        if len > 0 {
            runs.push(TextRun {
                len,
                font: font.clone(),
                color: t.text,
                background_color,
                underline: None,
                strikethrough: None,
            });
        }
    };
    add(u.lead.len(), None);
    let mut end = 0;
    let mut before = None;
    for (word, &(a, b)) in u.words.iter().enumerate() {
        let mark = picker.marked(i, word);
        marked |= mark;
        let cursor = picker.word_mode() && picker.current_unit() == i && picker.current_word() == word;
        let fill = if picker.selected(i, word) || cursor && !picker.selecting() {
            Some(t.text_selection)
        } else if mark {
            Some(t.text_selection_unfocused)
        } else {
            None
        };
        add(a - end, if before == fill { fill } else { None });
        add(b - a, fill);
        end = b;
        before = fill;
    }
    add(u.text.len() - end, None);
    let styled = StyledText::new(format!("{}{}", u.lead, u.text)).with_runs(runs);
    let hit = WordHit { layout: styled.layout().clone(), lead: u.lead.len(), words: Rc::from(u.words.as_slice()) };
    let body = if code { mono(t) } else { prose(t) }.flex_1().min_w_0().child(styled);
    let cursor = picker.current_unit() == i;
    let row = div()
        .debug_selector(move || format!("reply-unit-{i}"))
        .relative()
        .flex()
        .flex_none()
        .items_start()
        .gap(pt(metrics::GRID))
        .px(pt(metrics::GRID))
        .rounded(pt(metrics::RADIUS))
        .border_1()
        .border_color(if cursor { t.accent } else { gpui::transparent_black() })
        .when(code, |d| d.bg(t.code_bg))
        .child(icon(
            if marked { Icon::SquareCheck } else { Icon::Square },
            ty::BODY,
            if marked { t.accent } else { t.tertiary },
        ))
        .child(body)
        .when(cursor && state.reveal_pending.get(), |row| {
            let byte = u.words.get(picker.current_word()).map(|&(start, _)| u.lead.len() + start);
            row.child(reveal_cursor(state, hit.layout.clone(), byte, weak))
        });
    touch(row, i, hit, &state.gesture, weak)
}

/// Lay out the text first so the requested byte can be located on its actual wrapped line.
fn reveal_cursor(
    state: &State,
    layout: TextLayout,
    byte: Option<usize>,
    weak: &WeakEntity<SessionView>,
) -> impl IntoElement + use<> {
    let pending = state.reveal_pending.clone();
    let scroll = state.scroll.clone();
    let weak = weak.clone();
    canvas(
        move |row, window, cx| {
            let view = scroll.bounds();
            if view.size.height <= px(0.0) || !pending.replace(false) {
                return;
            }
            let (top, bottom) = if row.size.height > view.size.height {
                let top = byte.and_then(|i| layout.position_for_index(i)).map_or(row.top(), |p| p.y);
                (top, top + layout.line_height())
            } else {
                (row.top(), row.bottom())
            };
            let delta = if top < view.top() {
                view.top() - top
            } else if bottom > view.bottom() {
                view.bottom() - bottom
            } else {
                return;
            };
            let offset = scroll.offset();
            let max_y = f32::from(scroll.max_offset().y).max(0.0);
            let y = px(f32::from(offset.y + delta).clamp(-max_y, 0.0));
            if y != offset.y {
                window.defer(cx, move |_, cx| {
                    scroll.set_offset(point(offset.x, y));
                    gone::update(&weak, cx, |_, cx| cx.notify());
                });
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .inset_0()
}

#[derive(Clone)]
struct WordHit {
    layout: TextLayout,
    lead: usize,
    words: Rc<[(usize, usize)]>,
}

impl WordHit {
    fn at(&self, unit: usize, at: Point<Pixels>) -> Option<Word> {
        if self.words.is_empty() {
            return None;
        }
        let (Ok(byte) | Err(byte)) = self.layout.index_for_position(at);
        let byte = byte.saturating_sub(self.lead);
        let word = self.words.partition_point(|&(_, end)| end <= byte).min(self.words.len() - 1);
        Some((unit, word))
    }
}

fn touch(
    row: Div,
    unit: usize,
    hit: WordHit,
    gesture: &Rc<Cell<Option<Gesture>>>,
    weak: &WeakEntity<SessionView>,
) -> Div {
    let (down, over, up) = (gesture.clone(), gesture.clone(), gesture.clone());
    let (move_session, up_session) = (weak.clone(), weak.clone());
    let (start_hit, move_hit) = (hit.clone(), hit.clone());
    let row = press::surface_down(row, move |ev, _, cx| {
        down.set(Some(Gesture { unit, down_at: ev.position, from: start_hit.at(unit, ev.position), last: None }));
        cx.stop_propagation();
    })
    .on_mouse_move(move |ev, _, cx| {
        let Some(mut drag) = over.get().filter(|_| ev.pressed_button == Some(MouseButton::Left)) else { return };
        if let Some(to) = move_hit.at(unit, ev.position)
            && let Some(from) = drag.drag_target(ev.position, to)
        {
            drag.last = Some(to);
            over.set(Some(drag));
            gone::update(&move_session, cx, |session, cx| session.reply_drag(from, to, cx));
        }
        cx.stop_propagation();
    });
    press::surface_up(row, move |ev, _, cx| {
        let Some(drag) = up.take() else { return };
        if let Some(to) = hit.at(unit, ev.position)
            && let Some(from) = drag.drag_target(ev.position, to)
        {
            gone::update(&up_session, cx, |session, cx| session.reply_drag(from, to, cx));
        } else if drag.last.is_none() && drag.unit == unit {
            gone::update(&up_session, cx, |session, cx| session.reply_click(unit, cx));
        }
        cx.stop_propagation();
    })
}
