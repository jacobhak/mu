//! The dock: the request on screen or the connection's state, raised above the composer. Its top line leads (with
//! `1 of 3` trailing when several requests wait), its context and reasons are meta lines, its choices are rows and
//! its actions are buttons (Cancel leading, one primary trailing). A field typed in takes the keys with its own
//! ring, so the dock's ring waits while one does. The dock is never dimmed: a waiting request stays readable in an
//! unfocused tile.

use super::dock;
use super::{Icon, ViewCtx, card, checkbox, dock_frame, icon, markdown, meta, mono, popover, row, row_fg, separator};
use super::{shortcut, small, text, text_field, ui};
use crate::theme::{Theme, metrics, ty};
use dock::{ApproveStep, ConnState, Dock, ReviewDock, SecretState, SecretStatus};
use gpui::prelude::*;
use gpui::{AnyElement, Div, Svg, div, px};
use mu_base::events::{AskOption, PreviewKind};
use mu_front::approve::ApproveState;
use mu_front::ask::AskState;
use mu_front::dialogs::Dialogs;
use mu_front::keymap::Keymap;
use mu_front::review::{Focus, Review};
use mu_front::select::{Mode, Row};

/// The dock's top line: `k of n` for the queue, when several requests wait.
type Queue = Option<(usize, usize)>;

/// The dock above the composer for the session's dialogs; `None` when none is shown.
pub fn dock(c: &ViewCtx, d: &Dialogs<Dock>, km: &Keymap) -> Option<AnyElement> {
    let shown = d.shown.as_ref()?;
    let queue = dock::place(d);
    let body = match shown {
        Dock::Ask(a) => ask(c, a, queue),
        Dock::Approve(a) => approval(c, a, queue),
        Dock::Review(r) => review(c, r, queue),
        Dock::Secret(s) => secret(c, s, queue),
        Dock::Connection(s) => connection(c, s),
    };
    // A request's keys, under its body (gui-wireframes 3a); a connection's are its buttons.
    let keys = match shown {
        Dock::Connection(_) => None,
        _ => hint_line(c.t, &hints(d, km)),
    };
    // The border is always drawn so focus never shifts the layout.
    Some(dock_frame(c.t, c.focused && !dock::typing(shown)).child(body).children(keys).into_any_element())
}

/// The keys a request takes, as one line of small print: `y yes · n no · Esc cancel`.
fn hint_line(t: &Theme, hints: &[(String, String)]) -> Option<Div> {
    let line = hints.iter().map(|(key, what)| format!("{key} {what}")).collect::<Vec<_>>().join("  ·  ");
    (!line.is_empty()).then(|| small(t).child(line))
}

/// The key hints of the shown request, for the key layer's footer: `(key glyph, what it does)`.
pub fn hints(d: &Dialogs<Dock>, km: &Keymap) -> Vec<(String, String)> {
    d.shown.as_ref().map(|s| dock::hints(s, km)).unwrap_or_default()
}

/// The composer takes the keys when its tile has focus and no request is docked: it recedes while one waits.
pub fn composer_has_keys(c: &ViewCtx, d: &Dialogs<Dock>) -> bool {
    c.focused && d.shown.is_none()
}

/// The dock in a floating panel (wireframe 3d): the session's transcript above it, the request docked at its bottom.
pub fn in_panel(c: &ViewCtx, d: &Dialogs<Dock>, km: &Keymap, transcript: impl IntoElement) -> Option<AnyElement> {
    let dock = dock(c, d, km)?;
    Some(
        popover(c.t)
            .w(px(metrics::PALETTE_W))
            .max_h(px(metrics::FLOAT_H))
            .overflow_hidden()
            .child(div().flex_1().min_h_0().overflow_hidden().child(transcript))
            .child(dock)
            .into_any_element(),
    )
}

// ---------------------------------------------------------------- shared pieces

fn top_line(c: &ViewCtx, queue: Queue, heading: Div) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(metrics::STACK))
        .child(div().flex_1().min_w_0().child(heading))
        .children(queue.map(|(k, n)| small(c.t).flex_none().child(format!("{k} of {n}"))))
}

/// A push button as `views::button` draws it, for a label a request brings (the labels of a review, of an
/// approval's choice) rather than a `'static` one. Its look is `button`'s.
fn button_of(t: &Theme, label: &str, primary: bool) -> Div {
    ui(t)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(metrics::CONTROL_H))
        .px(px(metrics::PAD))
        .rounded(px(metrics::RADIUS))
        .when(primary, |d| d.bg(t.selection).text_color(t.on_selection))
        .when(!primary, |d| d.bg(t.fill))
        .child(label.to_string())
}

/// The buttons, trailing: the leading ones, then the primary. In an unfocused tile the primary is drawn as a plain
/// button, as macOS draws the default button of an inactive window.
fn buttons(c: &ViewCtx, leading: &[&str], primary: Option<&str>) -> Div {
    let t = c.t;
    div()
        .flex()
        .flex_none()
        .justify_end()
        .gap(px(metrics::STACK))
        .children(leading.iter().map(|l| button_of(t, l, false)))
        .children(primary.map(|p| button_of(t, p, c.focused)))
}

/// A dialog's buttons: Cancel, then the primary. With a third button (Back, Open in Tile), Cancel moves to the
/// leading edge and the third sits beside the primary (the owner's decision).
fn footer(c: &ViewCtx, leading: &[&str], primary: Option<&str>) -> Div {
    if leading.is_empty() {
        return buttons(c, &["Cancel"], primary);
    }
    div()
        .flex()
        .flex_none()
        .justify_between()
        .child(button_of(c.t, "Cancel", false))
        .child(buttons(c, leading, primary))
}

/// A pattern or a path reads as code (`git push *`, `~/code/mu`); prose ("until it ends") does not.
fn is_code(s: &str) -> bool {
    s.chars().any(|c| matches!(c, '*' | '/' | '~'))
}

/// Code, one row per line, so a multi-line body keeps its lines.
fn code_lines(t: &Theme, src: &str) -> Div {
    mono(t).flex().flex_col().children(src.lines().map(|l| div().child(l.to_string())))
}

/// A diff is a hunk or file header, or mostly `+` and `-` lines; its rows take the diff bands.
fn is_diff(src: &str) -> bool {
    let lines: Vec<&str> = src.lines().filter(|l| !l.trim().is_empty()).collect();
    let add = lines.iter().filter(|l| l.starts_with('+')).count();
    let del = lines.iter().filter(|l| l.starts_with('-')).count();
    lines.iter().any(|l| l.starts_with("@@") || l.starts_with("diff --git"))
        || (add > 0 && del > 0 && (add + del) * 2 >= lines.len())
}

/// The preview in a nested card, in mono.
fn preview_card(c: &ViewCtx, p: &str, kind: Option<PreviewKind>) -> Div {
    let t = c.t;
    let diff = kind.map_or_else(|| is_diff(p), |k| k == PreviewKind::Diff);
    let lines = p.trim_end_matches('\n').lines().map(|l| {
        let band = match (diff, l.chars().next()) {
            (true, Some('+')) => Some(t.add_line),
            (true, Some('-')) => Some(t.del_line),
            _ => None,
        };
        div().w_full().when_some(band, |d, col| d.bg(col)).child(l.to_string())
    });
    card(t)
        .p(px(metrics::PAD))
        .gap(px(metrics::GRID))
        .child(small(t).child("Preview"))
        .child(mono(t).flex().flex_col().children(lines))
}

/// A text field under the rows, for a note (Tab) or a note on an action.
fn note_field(c: &ViewCtx, note: &str, editing: bool) -> Div {
    text_field(c.t, note, "Note", c.focused && editing, false)
}

/// A row of a picker in the dock: its label, a detail (code or small), and its key glyph trailing.
fn choice_row(c: &ViewCtx, body: &str, selected: bool, label: &str, detail: &str, key: &str) -> Div {
    let t = c.t;
    let fg = |normal| row_fg(t, selected, c.focused, normal);
    let mut r = row(t, selected, c.focused)
        .py(px(metrics::GRID))
        .child(div().flex_1().min_w_0().truncate().child(label.to_string()));
    // A choice that repeats the command says nothing new.
    if !detail.is_empty() && detail != body {
        let d =
            if is_code(detail) { mono(t).text_color(fg(t.secondary)) } else { small(t).text_color(fg(t.secondary)) };
        r = r.child(d.flex_none().child(detail.to_string()));
    }
    r.child(shortcut(t, key).text_color(fg(t.secondary)))
}

/// The free row: a text field while it is highlighted, with its caret once Return opens it for typing.
fn free_row(c: &ViewCtx, label: &str, typed: &str, selected: bool, editing: bool) -> Div {
    let t = c.t;
    if selected {
        return div().py(px(metrics::GRID)).child(text_field(t, typed, label, c.focused && editing, false));
    }
    let r = row(t, false, false).py(px(metrics::GRID));
    if typed.is_empty() {
        r.child(ui(t).text_color(t.tertiary).child(label.to_string()))
    } else {
        r.child(ui(t).child(typed.to_string()))
    }
}

/// The status line of a state: an icon in `color`, then one line.
fn status_line(t: &Theme, i: Icon, color: gpui::Hsla, line: String) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(metrics::GRID))
        .child(icon(i, ty::BODY, color))
        .child(ui(t).flex_1().min_w_0().child(line))
}

// ---------------------------------------------------------------- questions

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Single,
    Multi,
    Confirm,
}

fn ask(c: &ViewCtx, a: &AskState, queue: Queue) -> Div {
    if a.on_review() {
        return ask_review(c, a, queue);
    }
    let t = c.t;
    let q = a.question();
    let sel = a.select();
    let pos = dock::ask_place(a);
    let cur = sel.rows().get(sel.sel).copied();
    let heading = match (pos, q.header.as_deref()) {
        (Some((k, n)), Some(h)) => format!("Question {k} of {n} · {h}"),
        (Some((k, n)), None) => format!("Question {k} of {n}"),
        (None, Some(h)) => h.to_string(),
        (None, None) => String::new(),
    };
    let mut head = div().flex().flex_col().gap(px(metrics::GRID)).child(top_line(c, queue, small(t).child(heading)));
    if let Some(ctx) = q.context.as_deref().filter(|s| !s.trim().is_empty()) {
        head = head.child(meta(t).child(ctx.to_string()));
    }
    head = head.child(text(t, ty::HEADLINE).child(q.question.clone()));

    let kind = if q.multi {
        Kind::Multi
    } else if q.confirm {
        Kind::Confirm
    } else {
        Kind::Single
    };
    let mut rows = div().flex().flex_col().flex_1().min_w_0();
    for (i, o) in q.options.iter().enumerate() {
        let state = OptionState {
            selected: cur == Some(Row::Item(i)),
            checked: sel.checked.contains(&i),
            recommended: q.recommended == Some(i),
        };
        rows = rows.child(option_row(c, kind, i, o, state));
    }
    if let Some(label) = sel.free.as_deref() {
        rows = rows.child(free_row(c, label, &sel.text.text(), cur == Some(Row::Free), sel.mode == Mode::Text));
    }
    if let Some(label) = sel.skip.as_deref() {
        rows = rows.child(
            row(t, cur == Some(Row::Skip), c.focused).py(px(metrics::GRID)).child(ui(t).child(label.to_string())),
        );
    }
    // The highlighted option's preview sits beside the list (wireframe 3b).
    let preview = match cur {
        Some(Row::Item(i)) => q.options.get(i).and_then(|o| o.preview.as_deref().map(|p| (p, o.kind))),
        _ => None,
    };
    let preview = preview.map(|(p, k)| preview_card(c, p, k).flex_1().min_w_0());
    let body = div().flex().items_start().gap(px(metrics::STACK)).child(rows).children(preview);

    let note = sel.note.text();
    let note_on = sel.mode == Mode::Note;
    let note = (note_on || !note.is_empty()).then(|| note_field(c, &note, note_on));
    let leading: &[&str] = if pos.is_some_and(|(k, _)| k > 1) { &["Back"] } else { &[] };
    div().flex().flex_col().gap(px(metrics::STACK)).child(head).child(body).children(note).child(footer(
        c,
        leading,
        Some("Next"),
    ))
}

struct OptionState {
    selected: bool,
    checked: bool,
    recommended: bool,
}

fn option_row(c: &ViewCtx, kind: Kind, i: usize, o: &AskOption, state: OptionState) -> Div {
    let t = c.t;
    let selected = state.selected;
    let fg = |normal| row_fg(t, selected, c.focused, normal);
    let mut name = div().flex().items_center().gap(px(metrics::GRID)).child(div().child(o.label.clone()));
    if state.recommended {
        name = name.child(small(t).text_color(fg(t.secondary)).child("Recommended"));
    }
    let mut label = div().flex_1().min_w_0().flex().flex_col().child(name);
    if let Some(d) = o.description.as_deref().filter(|d| !d.is_empty()) {
        label = label.child(small(t).text_color(fg(t.secondary)).child(d.to_string()));
    }
    let mut r = row(t, selected, c.focused).py(px(metrics::GRID));
    if kind == Kind::Multi {
        r = r.child(checkbox(t, state.checked, selected && c.focused));
    }
    r = r.child(label);
    match kind {
        Kind::Single => r.child(shortcut(t, &(i + 1).to_string()).text_color(fg(t.secondary))),
        Kind::Confirm => r.child(shortcut(t, if i == 0 { "y" } else { "n" }).text_color(fg(t.secondary))),
        Kind::Multi => r,
    }
}

fn ask_review(c: &ViewCtx, a: &AskState, queue: Queue) -> Div {
    let t = c.t;
    let sel = a.select();
    // The last item is the Submit row; the answers are the rows before it.
    let answers = sel.items.len().saturating_sub(1);
    let mut list = div().flex().flex_col().gap(px(metrics::STACK));
    for (i, it) in sel.items.iter().take(answers).enumerate() {
        if i > 0 {
            list = list.child(separator(t));
        }
        list = list.child(
            div()
                .flex()
                .flex_col()
                .gap(px(metrics::GRID))
                .child(meta(t).child(it.label.clone()))
                .child(ui(t).child(it.detail.clone())),
        );
    }
    div()
        .flex()
        .flex_col()
        .gap(px(metrics::STACK))
        .child(top_line(c, queue, text(t, ty::HEADLINE).child(sel.title.clone())))
        .child(list)
        .child(footer(c, &["Back"], Some("Submit")))
}

// ---------------------------------------------------------------- approvals

fn approval(c: &ViewCtx, a: &ApproveState, queue: Queue) -> Div {
    let t = c.t;
    let sel = a.select();
    let step = dock::approve_step(a);
    if step == ApproveStep::Pattern {
        return div()
            .flex()
            .flex_col()
            .gap(px(metrics::STACK))
            .child(top_line(c, queue, text(t, ty::HEADLINE).child(sel.title.clone())))
            .child(text_field(t, &sel.text.text(), "pattern", c.focused, false))
            .child(footer(c, &["Back"], Some("Next")));
    }
    let cur = sel.highlighted();
    let items = &sel.items;
    let mut head = div().flex().flex_col();
    let mut command = None;
    let mut body = "";
    match step {
        ApproveStep::Scope => {
            head = head.child(top_line(c, queue, text(t, ty::HEADLINE).child(sel.title.clone())));
        }
        _ => {
            // The title is `tool: summary`; the summary is the command, which the card below shows once.
            let parts = dock::approval_parts(&sel.context);
            body = parts.body;
            head = head.child(top_line(c, queue, text(t, ty::HEADLINE).child(dock::verb(&sel.title).to_string())));
            if let Some(from) = parts.from {
                head = head.child(meta(t).child(format!("from {from}")));
            }
            head = head.child(meta(t).child(parts.why.to_string()));
            command = Some(card(t).p(px(metrics::PAD)).child(code_lines(t, parts.body)));
        }
    }
    let choices = div().flex().flex_col().children(
        items
            .iter()
            .enumerate()
            .map(|(i, it)| choice_row(c, body, cur == Some(i), &it.label, &it.detail, &(i + 1).to_string())),
    );
    let note = sel.note.text();
    let note_on = sel.mode == Mode::Note;
    let note = (note_on || !note.is_empty()).then(|| note_field(c, &note, note_on));
    let primary = cur.and_then(|i| items.get(i)).map(|it| it.label.as_str());
    let leading: &[&str] = if step == ApproveStep::Scope { &["Back"] } else { &[] };
    div()
        .flex()
        .flex_col()
        .gap(px(metrics::STACK))
        .child(head)
        .children(command)
        .child(choices)
        .children(note)
        .child(footer(c, leading, primary))
}

// ---------------------------------------------------------------- plans and reports

fn review(c: &ViewCtx, r: &ReviewDock, queue: Queue) -> Div {
    let t = c.t;
    let rv: &Review = &r.review;
    let mut body = div().flex_1().min_h_0().flex().flex_col().gap(px(metrics::STACK)).child(top_line(
        c,
        queue,
        text(t, ty::HEADLINE).child(format!("{} · {}", rv.header, rv.title)),
    ));
    if let Some(note) = rv.note.as_deref() {
        body = body.child(meta(t).child(note.to_string()));
    }
    if r.in_tile {
        body = body.child(meta(t).child("The document is in its own tile."));
    } else {
        // The document scrolls inside its card; the dock gives it what the tile leaves.
        body = body.child(
            card(t)
                .id(format!("dock-document:{}", rv.title))
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p(px(metrics::PAD))
                .child(markdown::view(t, &r.doc, markdown::Style { linked: true, muted: false })),
        );
    }
    let actions_focused = c.focused && rv.focus == Focus::Actions;
    let actions = div().flex().flex_col().children(rv.actions.iter().enumerate().map(|(i, a)| {
        let selected = i == rv.sel;
        let fg = |normal| row_fg(t, selected, actions_focused, normal);
        row(t, selected, actions_focused)
            .py(px(metrics::GRID))
            .child(div().flex_1().min_w_0().truncate().when(a.off, |d| d.text_color(t.tertiary)).child(a.label.clone()))
            .child(shortcut(t, &(i + 1).to_string()).text_color(fg(t.secondary)))
    }));
    let primary = rv.actions.get(rv.sel).map(|a| a.label.as_str());
    let leading: &[&str] = if r.in_tile { &[] } else { &["Open in Tile"] };
    body.child(actions)
        .children(rv.editing.then(|| note_field(c, &rv.text, true)))
        .children(rv.slider().then(|| model_control(t, rv)))
        .child(footer(c, leading, primary))
}

/// The model the actions continue with, as a pop-up button: a fill control at control height with the name and a
/// chevron.
fn model_control(t: &Theme, rv: &Review) -> Div {
    let name = rv.tiers.get(rv.tier).map(|tier| tier.role.clone()).unwrap_or_default();
    div().flex().items_center().gap(px(metrics::GRID)).child(small(t).child("Continue with")).child(
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(metrics::GRID))
            .h(px(metrics::CONTROL_H))
            .px(px(metrics::PAD))
            .rounded(px(metrics::RADIUS))
            .bg(t.fill)
            .child(ui(t).child(name))
            .child(icon(Icon::ChevronDown, ty::BODY, t.secondary)),
    )
}

// ---------------------------------------------------------------- passphrase and connection

fn secret(c: &ViewCtx, s: &SecretState, queue: Queue) -> Div {
    let t = c.t;
    let mut body = div().flex().flex_col().gap(px(metrics::STACK)).child(top_line(
        c,
        queue,
        text(t, ty::HEADLINE).child("The agent's state is locked"),
    ));
    match s.status {
        SecretStatus::First => {}
        SecretStatus::Wrong { tries_left } => {
            body = body.child(status_line(
                t,
                Icon::TriangleAlert,
                t.warn,
                format!("wrong passphrase · {tries_left} tries left"),
            ));
        }
        SecretStatus::Refused => {
            body = body.child(status_line(
                t,
                Icon::CircleX,
                t.err,
                "The host refused: too many wrong keys. Wait a minute.".into(),
            ));
        }
    }
    // No echo and no mask: the field shows its caret alone (wireframes 7c).
    let focused = c.focused && s.status != SecretStatus::Refused;
    body.child(meta(t).child(s.ask.prompt.clone()))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(metrics::GRID))
                .child(small(t).child("Passphrase"))
                .child(text_field(t, "", "", focused, false)),
        )
        .child(buttons(c, &["Leave Locked"], Some("Unlock")))
}

fn connection(c: &ViewCtx, s: &ConnState) -> Div {
    let t = c.t;
    let (i, color) = match s {
        ConnState::Attaching { .. } => (Icon::Loader, t.accent),
        ConnState::Reconnecting { .. } => (Icon::WifiOff, t.warn),
        ConnState::Exited { .. } => (Icon::CircleX, t.err),
        ConnState::Detached { .. } => (Icon::Unplug, t.secondary),
        ConnState::Busy { .. } => (Icon::UserRound, t.warn),
        ConnState::Locked => (Icon::Lock, t.warn),
        ConnState::Controlled { .. } => (Icon::UserRound, t.accent),
    };
    let (leading, primary) = s.buttons();
    let lead: Svg = icon(i, ty::BODY, color);
    div()
        .flex()
        .flex_col()
        .gap(px(metrics::STACK))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(metrics::GRID))
                .child(lead)
                .child(ui(t).flex_1().min_w_0().truncate().child(s.line())),
        )
        .child(buttons(c, leading, primary))
}
