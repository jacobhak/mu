//! The composer: queue rows above one card that holds the typed text, the image chip and the session bar. The `/`
//! menu opens above the whole block, so it covers the transcript and never the queue.
use super::{Icon, ViewCtx, icon, prose, row, row_fg, shortcut, small, ui};
use crate::data::{ContextWindow, QueueRow, Session, SlashMenu};
use crate::theme::{Theme, metrics, ty};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Div, Hsla, InteractiveElement as _, IntoElement as _, ParentElement as _, Styled as _, div, px,
};

/// The `[status]` defaults (`MuStatus`). A level is reached at its percent or its token count, whichever is
/// lower, as the TUI's `context_color` does.
const WARN_PERCENT: f64 = 50.0;
const WARN_TOKENS: u64 = 270_000;
const ERR_PERCENT: f64 = 70.0;
const ERR_TOKENS: u64 = 500_000;

pub fn view(c: &ViewCtx) -> AnyElement {
    let (t, s) = (c.t, c.s());
    let mut block = div().relative().flex().flex_col().gap(px(metrics::STACK)).p(px(metrics::PAD));
    if !s.queue.is_empty() {
        block = block.child(queue(t, &s.queue));
    }
    block = block.child(input(c));
    if let Some(menu) = &s.composer.slash {
        block = block.child(slash_menu(c, menu));
    }
    block.into_any_element()
}

/// One row per queued message. Indented by the card's padding, so the queued text lines up with the typed text.
fn queue(t: &Theme, rows: &[QueueRow]) -> Div {
    div().flex().flex_col().gap(px(metrics::GRID)).px(px(metrics::PAD)).children(rows.iter().map(|q| queue_row(t, q)))
}

fn queue_row(t: &Theme, q: &QueueRow) -> Div {
    let mut r = div()
        .flex()
        .items_center()
        .gap(px(metrics::GRID))
        .child(small(t).flex_none().font_weight(ty::SUBHEADLINE.emphasized).child(capitalised(q.kind)))
        .child(ui(t).flex_1().min_w_0().truncate().child(q.text));
    if q.newest {
        r = r.child(small(t).flex_none().child("Edit")).child(shortcut(t, "S-Up"));
    }
    r
}

fn capitalised(s: &str) -> String {
    let mut it = s.chars();
    it.next().map(|f| f.to_uppercase().chain(it).collect()).unwrap_or_default()
}

/// The input card: the typed text, the image chip and the session bar. It floats over the transcript (the owner's
/// decision): its own layer, a border, the overlay shadow. The border is the focus ring while it has the keys; while
/// a request waits it recedes, with its text in `tertiary`.
fn input(c: &ViewCtx) -> Div {
    let (t, s) = (c.t, c.s());
    let cm = &s.composer;
    let keys = c.composer_has_keys();
    let waiting = s.request.is_some();
    let empty = cm.before.is_empty() && cm.after.is_empty();
    let caret = || div().flex_none().w(px(metrics::DIVIDER)).h(px(ty::BODY.line)).bg(t.accent);
    let field = prose(t).flex().flex_wrap().items_center().when(waiting, |d| d.text_color(t.tertiary));
    let field = if empty && cm.ghost.is_empty() {
        let hint = if waiting { t.tertiary } else { t.secondary };
        field.children(keys.then(caret)).child(div().text_color(hint).child(cm.placeholder))
    } else {
        field
            .child(div().child(cm.before))
            .children(keys.then(caret))
            .child(div().child(cm.after))
            .child(div().text_color(t.tertiary).child(cm.ghost))
    };
    let mut body = div()
        .flex()
        .flex_col()
        .rounded(px(metrics::RADIUS))
        .bg(t.raised)
        .border_1()
        .border_color(if keys { t.focus_ring } else { t.separator })
        .shadow(t.overlay_shadow())
        .p(px(metrics::PAD))
        .gap(px(metrics::STACK))
        .child(field);
    if let Some((name, size)) = cm.image {
        body = body.child(image_chip(t, name, size));
    }
    body.child(session_bar(c))
}

fn image_chip(t: &Theme, name: &'static str, size: &'static str) -> Div {
    div()
        .flex()
        .flex_none()
        .self_start()
        .items_center()
        .gap(px(metrics::GRID))
        .h(px(metrics::CONTROL_H_SM))
        .px(px(metrics::GRID))
        .rounded(px(metrics::capsule(metrics::CONTROL_H_SM)))
        .bg(t.fill)
        .child(icon(Icon::Image, ty::SUBHEADLINE, t.secondary))
        .child(small(t).text_color(t.label).child(name))
        .child(small(t).child(size))
}

/// Context share in warn or err once it reaches that level; secondary otherwise.
fn ctx_colour(t: &Theme, c: &ContextWindow) -> Hsla {
    let share = c.share();
    let reaches = |percent: f64, tokens: u64| share >= percent.min(tokens as f64 / c.size as f64 * 100.0);
    if reaches(ERR_PERCENT, ERR_TOKENS) {
        t.err
    } else if reaches(WARN_PERCENT, WARN_TOKENS) {
        t.warn
    } else {
        t.secondary
    }
}

/// The session bar in small text: the turn timer, model and thinking, mode, branch with its git counts on the
/// left; the context share, cost and the stop control on the right. Hue marks only the state.
fn session_bar(c: &ViewCtx) -> Div {
    let (t, s): (&Theme, &Session) = (c.t, c.s());
    let g = s.git;
    let counts: String = [(g.dirty, '*'), (g.staged, '+'), (g.untracked, '?')]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, mark)| format!(" {mark}{n}"))
        .collect();
    let mut left = div().flex().items_center().gap(px(metrics::STACK)).min_w_0();
    if let Some(timer) = s.turn_timer {
        left = left.child(
            div()
                .flex()
                .items_center()
                .gap(px(metrics::GRID))
                .text_color(t.accent)
                .child(icon(Icon::Loader, ty::SUBHEADLINE, t.accent))
                .child(timer),
        );
    }
    left = left
        .child(div().flex_none().whitespace_nowrap().child(format!("{} ({})", s.model, s.thinking)))
        .child(div().flex_none().child(s.mode))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(metrics::GRID))
                .min_w_0()
                .child(icon(Icon::Branch, ty::SUBHEADLINE, t.secondary))
                .child(div().min_w_0().truncate().child(format!("{}{counts}", s.branch))),
        );
    let mut bar = small(t)
        .flex()
        .items_center()
        .gap(px(metrics::STACK))
        .child(left)
        .child(div().flex_1())
        .child(
            div()
                .flex()
                .flex_none()
                .whitespace_nowrap()
                .child(div().text_color(ctx_colour(t, &s.context)).child(format!("{:.1}%", s.context.share())))
                .child(format!(" of {}", s.context.size_label)),
        )
        .child(div().flex_none().whitespace_nowrap().child(s.cost));
    if s.turn_timer.is_some() {
        bar = bar.child(stop_button(t));
    }
    bar
}

/// The stop control while a turn runs: a control-height hit area around a small filled square.
fn stop_button(t: &Theme) -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .w(px(metrics::CONTROL_H_SM))
        .h(px(metrics::CONTROL_H_SM))
        .rounded(px(metrics::RADIUS))
        .hover(|d| d.bg(t.fill_faint))
        .child(div().w(px(ty::SUBHEADLINE.size)).h(px(ty::SUBHEADLINE.size)).bg(t.label))
}

/// The `/` menu: a popover over the whole composer block, so it sits above the queue rows.
fn slash_menu(c: &ViewCtx, m: &SlashMenu) -> Div {
    let t = c.t;
    let rows = m.entries.iter().enumerate().map(|(i, (cmd, desc))| {
        let on = i == m.selected;
        row(t, on, c.focused).gap(px(metrics::COLUMN)).child(div().flex_none().child(*cmd)).child(
            small(t).flex_1().min_w_0().truncate().text_color(row_fg(t, on, c.focused, t.secondary)).child(*desc),
        )
    });
    div().absolute().bottom_full().left(px(metrics::PAD)).right(px(metrics::PAD)).pb(px(metrics::GRID)).child(
        div()
            .flex()
            .flex_col()
            .p(px(metrics::GRID))
            .rounded(px(metrics::concentric(metrics::RADIUS, metrics::GRID)))
            .bg(t.raised)
            .shadow(t.overlay_shadow())
            .children(rows),
    )
}
