//! The dock: the session's request, or the connection's state, raised above the composer. Its top line leads (with
//! `1 of 3` trailing when several requests wait), its context and reasons are meta lines, its choices are rows and
//! its actions are buttons (Cancel leading, one primary trailing). A field typed in takes the keys with its own
//! ring, so the dock's ring waits while one does.
use super::{
    Icon, ViewCtx, button, card, checkbox, icon, markdown, meta, mono, row, row_fg, separator, shortcut, small, text,
    text_field, ui,
};
use crate::data::{
    Approval, Attach, AttachState, Choice, DocReview, QKind, QOption, Question, QuestionsReview, Request, ReviewAction,
};
use crate::theme::{Theme, metrics, ty};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Div, InteractiveElement as _, IntoElement as _, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, Svg, div, px,
};

/// The session's request docked above the composer; `None` when nothing waits.
pub fn dock(c: &ViewCtx) -> Option<AnyElement> {
    let t = c.t;
    let req = c.s().request.as_ref()?;
    let body = match req {
        Request::Approval(a) => approval(c, a),
        Request::Question(q) => question(c, q),
        Request::QuestionsReview(r) => questions_review(c, r),
        Request::Review(r) => review(c, r),
        Request::Attach(a) => attach(c, a),
        Request::TakeControl => take_control(c),
    };
    // A waiting request takes the keys of a focused tile, so the dock carries the focus ring there. The border is
    // always drawn so focus never shifts the layout.
    Some(super::dock_frame(t, c.focused && !typing(req)).child(body).into_any_element())
}

/// A field is typed in: it takes the keys, and the dock's ring steps aside for its own.
fn typing(req: &Request) -> bool {
    match req {
        Request::Approval(a) => a.pattern.is_some() || a.note.is_some(),
        Request::Question(q) => q.note.is_some() || (q.free.is_some() && q.selected == q.options.len()),
        Request::Review(r) => r.note.is_some(),
        _ => false,
    }
}

/// The dock's top line: its heading leading, `1 of 3` trailing when several requests wait in the session.
fn top_line(c: &ViewCtx, heading: Div) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(metrics::STACK))
        .child(div().flex_1().min_w_0().child(heading))
        .children(c.s().request_place.map(|(k, n)| small(c.t).flex_none().child(format!("{k} of {n}"))))
}

/// The buttons, trailing: the leading ones, then the primary for the selected choice. In an unfocused tile the primary
/// is drawn as a plain button, as macOS draws the default button of an inactive window.
fn buttons(c: &ViewCtx, leading: &[&'static str], primary: Option<&'static str>) -> Div {
    let t = c.t;
    div()
        .flex()
        .flex_none()
        .justify_end()
        .gap(px(metrics::STACK))
        .children(leading.iter().map(|l| button(t, l, false)))
        .children(primary.map(|p| button(t, p, c.focused)))
}

/// A dialog's buttons: Cancel, then the primary. With a third button (Back, Open in Tile), Cancel moves to the
/// leading edge and the third sits beside the primary (the owner's decision).
fn footer(c: &ViewCtx, leading: &[&'static str], primary: Option<&'static str>) -> Div {
    if leading.is_empty() {
        return buttons(c, &["Cancel"], primary);
    }
    div().flex().flex_none().justify_between().child(button(c.t, "Cancel", false)).child(buttons(c, leading, primary))
}

/// A pattern or a path reads as code (`git push *`, `~/code/mu`); prose ("until it ends") does not.
fn is_code(s: &str) -> bool {
    s.chars().any(|c| matches!(c, '*' | '/' | '~'))
}

/// Code, one row per line, so a multi-line body keeps its lines.
fn code_lines(t: &Theme, src: &'static str) -> Div {
    mono(t).flex().flex_col().children(src.lines().map(|l| div().child(l)))
}

/// A text field under the rows, for a note (Tab) or a note on an action (`n`).
fn note_field(c: &ViewCtx, note: &'static str) -> Div {
    text_field(c.t, note, "Note", c.focused, false)
}

fn choice_row(c: &ViewCtx, body: &str, selected: bool, ch: &Choice) -> Div {
    let t = c.t;
    let fg = |normal| row_fg(t, selected, c.focused, normal);
    let mut r =
        row(t, selected, c.focused).py(px(metrics::GRID)).child(div().flex_1().min_w_0().truncate().child(ch.label));
    // A choice that repeats the command says nothing new.
    if !ch.detail.is_empty() && ch.detail != body {
        let detail =
            if is_code(ch.detail) { mono(t).text_color(fg(t.secondary)) } else { small(t).text_color(fg(t.secondary)) };
        r = r.child(detail.flex_none().child(ch.detail));
    }
    r.child(shortcut(t, ch.key).text_color(fg(t.secondary)))
}

fn approval(c: &ViewCtx, a: &Approval) -> Div {
    let t = c.t;
    if let Some(pattern) = a.pattern {
        return pattern_step(c, pattern);
    }
    // The title is `tool: summary`; the summary is the command, which the card below shows once.
    let verb = a.title.split_once(':').map_or(a.title, |(verb, _)| verb);
    let mut head = div().flex().flex_col().child(top_line(c, text(t, ty::HEADLINE).child(verb)));
    if let Some(from) = a.from {
        head = head.child(meta(t).child(format!("from {from}")));
    }
    head = head.child(meta(t).child(a.why));
    let command = card(t).p(px(metrics::PAD)).child(code_lines(t, a.body));
    let choices = div()
        .flex()
        .flex_col()
        .children(a.choices.iter().enumerate().map(|(i, ch)| choice_row(c, a.body, i == a.selected, ch)));
    let leading: &[&'static str] = if a.back { &["Back"] } else { &[] };
    let primary = a.choices.get(a.selected).map(|ch| ch.label);
    div()
        .flex()
        .flex_col()
        .gap(px(metrics::STACK))
        .child(head)
        .child(command)
        .child(choices)
        .children(a.note.map(|n| note_field(c, n)))
        .child(footer(c, leading, primary))
}

/// `e`: the pattern to remember, typed in a text field in place of the choices.
fn pattern_step(c: &ViewCtx, pattern: &'static str) -> Div {
    let t = c.t;
    div()
        .flex()
        .flex_col()
        .gap(px(metrics::STACK))
        .child(top_line(c, text(t, ty::HEADLINE).child("Pattern to remember")))
        .child(text_field(t, pattern, "pattern", c.focused, false))
        .child(footer(c, &["Back"], Some("Next")))
}

fn option_row(c: &ViewCtx, kind: QKind, i: usize, selected: bool, o: &QOption) -> Div {
    let t = c.t;
    let fg = |normal| row_fg(t, selected, c.focused, normal);
    let mut name = div().flex().items_center().gap(px(metrics::GRID)).child(div().child(o.label));
    if o.recommended {
        name = name.child(small(t).text_color(fg(t.secondary)).child("Recommended"));
    }
    let mut label = div().flex_1().min_w_0().flex().flex_col().child(name);
    if !o.desc.is_empty() {
        label = label.child(small(t).text_color(fg(t.secondary)).child(o.desc));
    }
    let mut r = row(t, selected, c.focused).py(px(metrics::GRID));
    if kind == QKind::Multi {
        r = r.child(checkbox(t, o.checked, selected && c.focused));
    }
    r = r.child(label);
    match kind {
        QKind::Single => r.child(shortcut(t, &(i + 1).to_string()).text_color(fg(t.secondary))),
        QKind::Confirm => r.child(shortcut(t, if i == 0 { "y" } else { "n" }).text_color(fg(t.secondary))),
        QKind::Multi => r,
    }
}

/// The free row: a text field while it is highlighted, else its typed text or its label.
fn free_row(c: &ViewCtx, typed: &'static str, selected: bool) -> Div {
    let t = c.t;
    const LABEL: &str = "Other (type your own)";
    if selected {
        return div().py(px(metrics::GRID)).child(text_field(t, typed, LABEL, c.focused, false));
    }
    let r = row(t, false, false).py(px(metrics::GRID));
    if typed.is_empty() { r.child(ui(t).text_color(t.tertiary).child(LABEL)) } else { r.child(ui(t).child(typed)) }
}

fn skip_row(c: &ViewCtx, selected: bool) -> Div {
    row(c.t, selected, c.focused).py(px(metrics::GRID)).child(ui(c.t).child("Skip"))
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
fn preview_card(c: &ViewCtx, p: &'static str) -> Div {
    let t = c.t;
    let diff = is_diff(p);
    let lines = p.trim_end_matches('\n').lines().map(|l| {
        let band = match (diff, l.chars().next()) {
            (true, Some('+')) => Some(t.add_line),
            (true, Some('-')) => Some(t.del_line),
            _ => None,
        };
        div().w_full().when_some(band, |d, col| d.bg(col)).child(l)
    });
    card(t)
        .p(px(metrics::PAD))
        .gap(px(metrics::GRID))
        .child(small(t).child("Preview"))
        .child(mono(t).flex().flex_col().children(lines))
}

fn question(c: &ViewCtx, q: &Question) -> Div {
    let t = c.t;
    let mut head = div()
        .flex()
        .flex_col()
        .gap(px(metrics::GRID))
        .child(top_line(c, small(t).child(format!("Question {} of {} · {}", q.index, q.total, q.header))));
    if !q.context.is_empty() {
        head = head.child(meta(t).child(q.context));
    }
    head = head.child(text(t, ty::HEADLINE).child(q.question));
    let n = q.options.len();
    let mut rows = div().flex().flex_col().flex_1().min_w_0();
    for (i, o) in q.options.iter().enumerate() {
        rows = rows.child(option_row(c, q.kind, i, i == q.selected, o));
    }
    if let Some(typed) = q.free {
        rows = rows.child(free_row(c, typed, q.selected == n));
    }
    if q.skippable {
        rows = rows.child(skip_row(c, q.selected == n + q.free.is_some() as usize));
    }
    // The highlighted option's preview sits beside the list (wireframe 3b).
    let preview = q.options.get(q.selected).and_then(|o| o.preview).map(|p| preview_card(c, p).flex_1().min_w_0());
    let body = div().flex().items_start().gap(px(metrics::STACK)).child(rows).children(preview);
    let leading: &[&'static str] = if q.index > 1 { &["Back"] } else { &[] };
    div()
        .flex()
        .flex_col()
        .gap(px(metrics::STACK))
        .child(head)
        .child(body)
        .children(q.note.map(|note| note_field(c, note)))
        .child(footer(c, leading, Some("Next")))
}

fn questions_review(c: &ViewCtx, r: &QuestionsReview) -> Div {
    let t = c.t;
    let mut list = div().flex().flex_col().gap(px(metrics::STACK));
    for (i, (question, answer)) in r.answers.iter().enumerate() {
        if i > 0 {
            list = list.child(separator(t));
        }
        list = list.child(
            div().flex().flex_col().gap(px(metrics::GRID)).child(meta(t).child(*question)).child(ui(t).child(*answer)),
        );
    }
    div()
        .flex()
        .flex_col()
        .gap(px(metrics::STACK))
        .child(top_line(c, text(t, ty::HEADLINE).child(r.header)))
        .child(list)
        .child(footer(c, &["Back"], Some("Submit")))
}

/// The model as a pop-up button: a fill control at control height with the name and a chevron.
fn model_control(t: &Theme, r: &DocReview) -> Div {
    let name = r.models.get(r.model).copied().unwrap_or_default();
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

fn review(c: &ViewCtx, r: &DocReview) -> Div {
    let t = c.t;
    let mut body = div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .gap(px(metrics::STACK))
        .child(top_line(c, text(t, ty::HEADLINE).child(format!("{} · {}", r.kind, r.title))));
    if r.in_tile {
        body = body.child(meta(t).child("The document is in its own tile."));
    } else {
        // The document scrolls inside its card; the dock gives it what the tile leaves.
        body = body.child(
            card(t)
                .id(("review-doc-scroll", c.session))
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p(px(metrics::PAD))
                .child(markdown::render(t, &r.doc)),
        );
    }
    let actions =
        div().flex().flex_col().children(r.actions.iter().enumerate().map(|(i, a)| action_row(c, i == r.selected, a)));
    let primary = r.actions.get(r.selected).map(|a| a.label);
    let leading: &[&'static str] = if r.in_tile { &[] } else { &["Open in Tile"] };
    body.child(actions)
        .children(r.note.map(|note| note_field(c, note)))
        .children((r.models.len() > 1).then(|| model_control(t, r)))
        .child(footer(c, leading, primary))
}

fn action_row(c: &ViewCtx, selected: bool, a: &ReviewAction) -> Div {
    let t = c.t;
    let fg = |normal| row_fg(t, selected, c.focused, normal);
    row(t, selected, c.focused)
        .py(px(metrics::GRID))
        .child(div().flex_1().min_w_0().truncate().child(a.label))
        .child(small(t).flex_none().text_color(fg(t.secondary)).child(a.detail))
        .child(shortcut(t, a.key).text_color(fg(t.secondary)))
}

/// A state in the dock's place: an icon and one line, then its buttons.
fn line_and_buttons(
    c: &ViewCtx,
    lead: Svg,
    line: String,
    leading: &[&'static str],
    primary: Option<&'static str>,
) -> Div {
    let t = c.t;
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
                .child(ui(t).flex_1().min_w_0().truncate().child(line)),
        )
        .child(buttons(c, leading, primary))
}

fn attach(c: &ViewCtx, a: &Attach) -> Div {
    let t = c.t;
    let (i, color, leading, primary): (Icon, _, &[&'static str], Option<&'static str>) = match a.state {
        AttachState::Attaching => (Icon::Loader, t.accent, &["Cancel"], None),
        AttachState::Reconnecting => (Icon::WifiOff, t.warn, &["Cancel"], Some("Reconnect Now")),
        AttachState::Exited => (Icon::CircleX, t.err, &["Close Tile"], Some("Resume")),
        AttachState::Detached => (Icon::Unplug, t.secondary, &["Close Tile"], Some("Attach")),
        AttachState::Busy => (Icon::UserRound, t.warn, &["Close Tile"], Some("Take Control")),
        AttachState::Locked => (Icon::Lock, t.warn, &["Leave Locked"], Some("Unlock…")),
        AttachState::Starting => (Icon::Loader, t.accent, &["Cancel"], None),
        AttachState::StartFailed => (Icon::CircleX, t.err, &["Close"], Some("Try Again")),
        AttachState::Unreachable => (Icon::WifiOff, t.warn, &["Cancel"], Some("Retry Now")),
    };
    line_and_buttons(c, icon(i, ty::BODY, color), a.line.to_string(), leading, primary)
}

/// Another connection controls the session: the typed prompt waits in the composer until this one takes control.
fn take_control(c: &ViewCtx) -> Div {
    let t = c.t;
    let host = c.s().controlled_by.unwrap_or("another connection");
    line_and_buttons(
        c,
        icon(Icon::UserRound, ty::BODY, t.accent),
        format!("{host} controls this session"),
        &["Cancel"],
        Some("Take Control"),
    )
}
