//! The composer: queue rows above one card that holds the typed text, the image chip and the session bar. The `/`
//! menu opens above the whole block, so it covers the transcript and never the queue. Its states: a masked field
//! (bullets), "Editing in <app>…" while an external editor has the prompt, a grown composer that fills its tile, and
//! the session bar's chips, each opening its picker above itself.
use super::{Icon, MenuItem, ViewCtx, button, icon, menu, prose, row, row_fg, separator, shortcut, small, text, ui};
use crate::data::{Chip, ContextWindow, DraftLook, QueueRow, Session, SlashMenu};
use crate::theme::{Theme, metrics, ty};
use gpui::prelude::*;
use gpui::{AnyElement, Div, Hsla, div, px};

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
    block = block.child(input(c, false));
    if let Some(m) = &s.composer.slash {
        block = block.child(slash_menu(c, m));
    }
    block.into_any_element()
}

/// The grown composer (Ctrl+G): the tile's header, then the queue and a card that fills the rest of the tile.
pub fn grown(c: &ViewCtx) -> AnyElement {
    let (t, s) = (c.t, c.s());
    let header = text(t, ty::BODY)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(metrics::GRID))
        .h(px(metrics::ROW_H))
        .px(px(metrics::PAD))
        .child(div().flex_1().min_w_0().truncate().font_weight(ty::BODY.emphasized).child(s.title))
        .child(div().flex_none().text_color(t.secondary).child(s.host))
        .child(super::session::ellipsis(t, false));
    let mut block = div().flex_1().min_h_0().flex().flex_col().gap(px(metrics::STACK)).p(px(metrics::PAD));
    if !s.queue.is_empty() {
        block = block.child(queue(t, &s.queue));
    }
    div()
        .flex()
        .flex_col()
        .size_full()
        .min_h_0()
        .child(header)
        .child(separator(t))
        .child(block.child(input(c, true)))
        .into_any_element()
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

/// The input card: the typed text (or its state), the image chip and the session bar. It floats over the transcript
/// (the owner's decision): its own layer, a border, the overlay shadow. The border is the focus ring while it has the
/// keys; while a request waits it recedes, with its text in `tertiary`. `grown` fills the tile.
fn input(c: &ViewCtx, grown: bool) -> Div {
    let (t, s) = (c.t, c.s());
    let cm = &s.composer;
    let editing = cm.editing;
    let keys = c.composer_has_keys() && editing.is_none();
    let waiting = s.request.is_some();
    let content: AnyElement = match editing {
        Some(app) => editing_row(c, app).into_any_element(),
        None if grown => div()
            .id(("composer-field", c.session))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(field(c, keys, waiting))
            .into_any_element(),
        None => field(c, keys, waiting).into_any_element(),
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
        .when(grown, |d| d.flex_1().min_h_0())
        .child(content);
    if let Some((name, size)) = cm.image {
        body = body.child(image_chip(t, name, size));
    }
    body.child(session_bar(c))
}

/// The typed text: what is before the cursor, the caret, what follows it and the prediction. A masked field shows
/// bullets only.
fn field(c: &ViewCtx, keys: bool, waiting: bool) -> Div {
    let (t, cm) = (c.t, &c.s().composer);
    let caret = || div().flex_none().w(px(metrics::DIVIDER)).h(px(ty::BODY.line)).bg(t.accent);
    if cm.before.is_empty() && cm.after.is_empty() && cm.ghost.is_empty() {
        let hint = if waiting { t.tertiary } else { t.secondary };
        return prose(t)
            .flex()
            .flex_wrap()
            .items_center()
            .when(waiting, |d| d.text_color(t.tertiary))
            .children(keys.then(caret))
            .child(div().text_color(hint).child(cm.placeholder));
    }
    let shown = |x: &str| if cm.masked { "•".repeat(x.chars().count()) } else { x.to_string() };
    let lines: Vec<&str> = cm.before.split('\n').collect();
    let last = lines.last().copied().unwrap_or("");
    let mut col = prose(t).flex().flex_col().min_w_0().when(waiting, |d| d.text_color(t.tertiary));
    for l in &lines[..lines.len() - 1] {
        col = col.child(line(t, l, shown(l)));
    }
    col.child(
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .child(div().child(shown(last)))
            .children(keys.then(caret))
            .child(div().child(shown(cm.after)))
            .child(div().text_color(t.tertiary).child(cm.ghost)),
    )
}

/// A line of the typed text. A quoted line (`> `, the reply picker's quote) is muted, as a markdown quote is; a blank
/// one keeps its height.
fn line(t: &Theme, raw: &str, shown: String) -> Div {
    let quoted = raw.starts_with("> ");
    div().min_h(px(ty::BODY.line)).when(quoted, |d| d.text_color(t.secondary)).child(if shown.is_empty() {
        " ".to_string()
    } else {
        shown
    })
}

/// "Editing in TextEdit…" with a spinner and Cancel, in place of the field while an external editor has the prompt.
fn editing_row(c: &ViewCtx, app: &'static str) -> Div {
    let t = c.t;
    div()
        .flex()
        .items_center()
        .gap(px(metrics::GRID))
        .min_h(px(metrics::CONTROL_H))
        .child(icon(Icon::Loader, ty::BODY, t.accent))
        .child(ui(t).flex_1().min_w_0().truncate().text_color(t.secondary).child(format!("Editing in {app}…")))
        .child(button(t, "Cancel", false))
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

/// The session bar in small text: the turn timer, then the model, thinking and mode chips and the branch with its
/// git counts on the left; the context share, cost and the stop control on the right. Hue marks only the state.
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
    left = left.child(chip(c, Chip::Model, s.model)).child(chip(c, Chip::Thinking, s.thinking)).child(chip(
        c,
        Chip::Mode,
        s.mode,
    ));
    // A draft with its directory and host in the bar: two more pop-up chips, the branch after them.
    if let Some(d) = s.draft.filter(|d| d.look == DraftLook::Bar) {
        left = left
            .child(place_chip(t, Icon::Folder, s.title, d.folder_open, &folder_menu(s.title)))
            .child(place_chip(t, Icon::Server, s.host, d.host_open, &host_menu(s.host)));
    }
    left = left.child(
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
        // As the TUI's footer: the window alone before anything is used, and no cost before any is spent.
        .child(div().flex().flex_none().whitespace_nowrap().map(|d| {
            if s.context.used == 0 {
                d.child(s.context.size_label)
            } else {
                d.child(div().text_color(ctx_colour(t, &s.context)).child(format!("{:.1}%", s.context.share())))
                    .child(format!(" of {}", s.context.size_label))
            }
        }))
        .when(!s.cost.is_empty(), |d| d.child(div().flex_none().whitespace_nowrap().child(s.cost)));
    if s.turn_timer.is_some() {
        bar = bar.child(stop_button(t));
    }
    bar
}

/// A session bar chip, as a macOS pop-up button: its value and a chevron on `fill`. Its picker opens above it while
/// the composer says it is open.
fn chip(c: &ViewCtx, which: Chip, value: &'static str) -> Div {
    let t = c.t;
    let open = c.s().composer.chip == Some(which);
    div()
        .relative()
        .flex_none()
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(metrics::GRID))
                .h(px(metrics::CONTROL_H_SM))
                .px(px(metrics::GRID))
                .rounded(px(metrics::RADIUS))
                .bg(t.fill)
                .child(value)
                .child(icon(Icon::ChevronDown, ty::SUBHEADLINE, t.tertiary)),
        )
        .when(open, |d| d.child(chip_menu(c, which)))
}

/// A draft's directory or host as a pop-up chip, its icon leading; its picker opens above it, as the other chips' do.
fn place_chip(t: &Theme, i: Icon, value: &'static str, open: bool, items: &[MenuItem]) -> Div {
    div()
        .relative()
        .flex_none()
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(metrics::GRID))
                .h(px(metrics::CONTROL_H_SM))
                .px(px(metrics::GRID))
                .rounded(px(metrics::RADIUS))
                .bg(t.fill)
                .child(icon(i, ty::SUBHEADLINE, t.secondary))
                .child(value)
                .child(icon(Icon::ChevronDown, ty::SUBHEADLINE, t.tertiary)),
        )
        .when(open, |d| d.child(div().absolute().bottom_full().left_0().pb(px(metrics::GRID)).child(menu(t, items))))
}

/// A draft's directory picker: the recent directories, the current one checked, then the file chooser.
pub fn folder_menu(current: &'static str) -> Vec<MenuItem> {
    let recent = ["mu-gui-design", "mu", "brewery", "data-pipelines"];
    let mut items: Vec<MenuItem> = recent
        .iter()
        .map(|n| {
            let on = *n == current;
            MenuItem { checked: on, selected: on, ..MenuItem::new(n, "") }
        })
        .collect();
    items.push(MenuItem { separator: true, ..MenuItem::new("Choose Folder…", "") });
    items
}

/// A draft's host picker: this Mac, then the hosts of `[sessions] sources`.
pub fn host_menu(current: &'static str) -> Vec<MenuItem> {
    ["Mac.home", "devbox", "build-pod-3"]
        .iter()
        .map(|n| {
            let on = *n == current;
            MenuItem { checked: on, selected: on, ..MenuItem::new(n, "") }
        })
        .collect()
}

/// The chip's picker, the `/` menu's popover above the chip: the checkmark and highlight on the current value. The
/// model list is `/switch`'s: roles first, then the models; thinking and modes are `/thinking` and `/permissions`.
fn chip_menu(c: &ViewCtx, which: Chip) -> Div {
    let (t, s, ch) = (c.t, c.s(), &c.data.choices);
    let items: Vec<MenuItem> = match which {
        Chip::Model => ch
            .models
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let on = *m == s.model;
                MenuItem {
                    label: *m,
                    checked: on,
                    selected: on,
                    separator: i > 0 && i == ch.roles,
                    ..MenuItem::default()
                }
            })
            .collect(),
        Chip::Thinking => ch
            .thinking
            .iter()
            .map(|m| {
                let on = *m == s.thinking;
                MenuItem { label: *m, checked: on, selected: on, ..MenuItem::default() }
            })
            .collect(),
        Chip::Mode => ch
            .modes
            .iter()
            .map(|m| {
                let on = *m == s.mode;
                MenuItem { label: *m, checked: on, selected: on, ..MenuItem::default() }
            })
            .collect(),
    };
    div().absolute().bottom_full().left_0().pb(px(metrics::GRID)).child(menu(t, &items))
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
