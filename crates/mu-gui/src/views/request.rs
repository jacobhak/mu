//! The dock: the request on screen or the connection's state, raised above the composer.
//! A field typed in takes the keys with its own
//! ring, so the dock's ring waits while one does. The dock is never dimmed: a waiting request stays readable in an
//! unfocused tile.

use super::dock;
#[cfg(feature = "shots")]
use super::popover;
use super::{Icon, ViewCtx, card, checkbox, dock_frame, icon, markdown, meta, mono, row, row_fg, scroll_list};
use super::{caret_byte, prose, shortcut, small, text, text_area, text_field, ui};
use crate::keys;
use crate::theme::{Theme, metrics, ty};
use crate::ux::Sentence;
use crate::ux::buttons::{ButtonFocus, ButtonItem};
use crate::ux::press;
use crate::zoom::pt;
use dock::{ApproveStep, CommandSecretState, ConnState, Dock, ReviewDock, SecretState, SecretStatus};
use gpui::prelude::*;
use gpui::{AnyElement, App, Div, Window, div};
use mu_base::events::{AskOption, PreviewKind};
use mu_front::approve::{ApproveState, approval_literal};
use mu_front::ask::{AskState, StripFlow};
use mu_front::dialogs::Dialogs;
use mu_front::editor::Editor;
use mu_front::keymap::Keymap;
use mu_front::review::{Focus, Review};
use mu_front::select::{Mode, Row};
use std::rc::Rc;

/// The dock's top line: `k of n` for the queue, when several requests wait.
type Queue = Option<(usize, usize)>;

/// What a click in the dock stands for: the same as the key the control has (a row's number, Return, Esc).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Press {
    /// A row of the request's list: the index among its rows (the options, then a free-text row, then a skip row).
    Row(usize),
    /// The primary button: Return.
    Primary,
    /// The leading button: Esc.
    Cancel,
    /// Another button, by its label (`Back`, `Open in Tile`).
    Other(String),
}

/// What the dock calls when its controls are clicked. A dock drawn with none (a scene) is not clickable.
pub type Click = Rc<dyn Fn(Press, &mut Window, &mut App)>;

/// `el` as a control: the pointing hand over it, and a click is `press`.
fn pressable(el: Div, id: (&'static str, usize), press: Press, click: Option<&Click>) -> AnyElement {
    let Some(click) = click else { return el.into_any_element() };
    let click = click.clone();
    crate::ux::press::pressable_fill(
        id,
        el,
        None,
        crate::ux::press::KeyRoute::Nav("Enter / Esc / arrows / digits"),
        move |_, window, cx| click(press.clone(), window, cx),
    )
    .debug_selector(move || selector(id))
    .into_any_element()
}

/// The name a test finds a control of the dock by: `dock-row-2`, `dock-primary`, `dock-cancel`, `dock-button-0`.
fn selector((kind, n): (&'static str, usize)) -> String {
    match kind {
        "dock-primary" | "dock-cancel" => kind.to_string(),
        _ => format!("{kind}-{n}"),
    }
}

/// The dock above the composer for the session's dialogs; `None` when none is shown.
#[cfg(feature = "shots")]
pub fn dock(c: &ViewCtx, d: &Dialogs<Dock>, km: &Keymap, click: Option<&Click>) -> Option<AnyElement> {
    dock_with(c, d, km, click, None, None)
}

pub fn dock_with(
    c: &ViewCtx,
    d: &Dialogs<Dock>,
    km: &Keymap,
    click: Option<&Click>,
    scroll: Option<&gpui::ScrollHandle>,
    choices: Option<&gpui::ScrollHandle>,
) -> Option<AnyElement> {
    let shown = d.shown.as_ref()?;
    let queue = dock::place(d);
    let body = match shown {
        Dock::Ask(a) => ask(c, a, queue, click, scroll, choices),
        Dock::Approve(a) => approval(c, a, queue, click),
        Dock::Review(r) => review(c, r, queue, click, scroll),
        Dock::Secret(s) => secret(c, s, queue, click),
        Dock::CommandSecret(s) => command_secret(c, s, queue, click, scroll),
        // A wire mismatch is the tile's banner (`banner`), not the dock.
        Dock::Connection(ConnState::WireMismatch { .. }, _) => return None,
        Dock::Connection(s, focus) => connection(c, s, *focus, click),
    };
    // A request's keys, under its body; a connection's are its buttons.
    let keys = match shown {
        Dock::Connection(..) => None,
        _ => hint_line(c.t, &hints(d, km)).map(|h| h.flex_none()),
    };
    // The border is always drawn so focus never shifts the layout.
    Some(dock_frame(c.t, c.focused && !dock::typing(shown)).child(body).children(keys).into_any_element())
}

/// The banner of a wire mismatch, under the tile's header: what is behind, and `Update <host>` (when the remote can be
/// updated from here) and `Retry`. Keys and clicks are the connection's (`Enter`, `R`).
pub fn banner(c: &ViewCtx, d: &Dialogs<Dock>, click: Option<&Click>) -> Option<AnyElement> {
    let Some(Dock::Connection(ConnState::WireMismatch { host, mismatch, can_update }, focus)) = d.shown.as_ref() else {
        return None;
    };
    let t = c.t;
    let update = format!("Update {host}");
    let (leading, primary): (&[&str], &str) = if *can_update { (&["Retry"], &update) } else { (&[], "Retry") };
    Some(
        div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap(pt(metrics::STACK))
            .px(pt(metrics::PAD))
            .py(pt(metrics::STACK))
            .bg(t.surface)
            .border_b_1()
            .border_color(t.separator)
            .child(icon(Icon::TriangleAlert, ty::BODY, t.warn))
            .child(ui(t).flex_1().min_w(pt(metrics::BANNER_TEXT_MIN_W)).child(ConnState::mismatch_line(
                host,
                mismatch,
                *can_update,
            )))
            .child(button_row(c, leading, Some(primary), false, *focus, click))
            .into_any_element(),
    )
}

/// The keys a request takes, as one line of small print: `y yes · n no · Esc cancel`.
fn hint_line(t: &Theme, hints: &[(String, String)]) -> Option<Div> {
    let line = hints.iter().map(|(key, what)| format!("{key} {what}")).collect::<Vec<_>>().join("  ·  ");
    (!line.is_empty()).then(|| small(t).child(line))
}

/// The key hints of the shown request, for the key layer's footer: `(key glyph, what it does)`.
pub fn hints(d: &Dialogs<Dock>, km: &Keymap) -> Vec<(String, String)> {
    // gate: allow(swallowed-error) no request shown has no key hints: an empty list
    d.shown.as_ref().map(|s| dock::hints(s, km)).unwrap_or_default()
}

/// The dock in a floating panel: the session's transcript above it, the request docked at its bottom.
#[cfg(feature = "shots")]
pub fn in_panel(c: &ViewCtx, d: &Dialogs<Dock>, km: &Keymap, transcript: impl IntoElement) -> Option<AnyElement> {
    let dock = dock(c, d, km, None)?;
    Some(
        popover(c.t)
            .w(pt(metrics::PALETTE_W))
            .max_h(pt(metrics::FLOAT_H))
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
        .gap(pt(metrics::STACK))
        .child(div().flex_1().min_w_0().child(heading))
        .children(queue.map(|(k, n)| small(c.t).flex_none().child(format!("{k} of {n}"))))
}

/// Focusable buttons for a non-list dock (`Dock::Connection`, `Dock::Secret`, `banner`).
fn button_row(
    c: &ViewCtx,
    leading: &[&str],
    primary: Option<&str>,
    first_cancels: bool,
    focus: ButtonFocus,
    click: Option<&Click>,
) -> Div {
    let key = press::KeyRoute::Nav("Tab + arrows + Enter + Esc");
    let items = leading
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let action = if i == 0 && first_cancels { Press::Cancel } else { Press::Other((*l).to_string()) };
            let id = ("dock-button", i);
            ButtonItem { label: (*l).to_string().into(), action, id, selector: Some(selector(id)), key }
        })
        .chain(primary.map(|p| ButtonItem {
            label: p.to_string().into(),
            action: Press::Primary,
            id: ("dock-primary", 0),
            selector: Some(selector(("dock-primary", 0))),
            key,
        }))
        .collect();
    crate::ux::buttons::row(c.t, c.focused, focus, items, click)
}

/// List-picker buttons (Ask, Approve, Review): Tab opens the note/free-text field, so these stay fixed to Enter/Esc.
fn picker_buttons(
    c: &ViewCtx,
    leading: &[&str],
    primary: Option<&str>,
    first_cancels: bool,
    click: Option<&Click>,
) -> Div {
    let t = c.t;
    div()
        .flex()
        .flex_none()
        .justify_end()
        .gap(pt(metrics::STACK))
        .children(leading.iter().enumerate().map(|(i, l)| {
            let press = if i == 0 && first_cancels { Press::Cancel } else { Press::Other((*l).to_string()) };
            // gate: allow(raw-button) list picker footer; Tab opens the free-text or note field
            pressable(super::button(t, (*l).to_string(), false), ("dock-button", i), press, click)
        }))
        .children(primary.map(|p| {
            // gate: allow(raw-button) list picker footer; Tab opens the free-text or note field
            pressable(super::button(t, p.to_string(), c.focused), ("dock-primary", 0), Press::Primary, click)
        }))
}

/// A dialog's buttons: Cancel, then the primary. With a third button (Back, Open in Tile), Cancel moves to the
/// leading edge and the third sits beside the primary (the owner's decision).
fn footer(c: &ViewCtx, leading: &[&str], primary: Option<&str>, click: Option<&Click>) -> Div {
    if leading.is_empty() {
        return picker_buttons(c, &["Cancel"], primary, true, click);
    }
    div()
        .flex()
        .flex_none()
        .justify_between()
        // gate: allow(raw-button) list picker footer; Tab opens the free-text or note field
        .child(pressable(super::button(c.t, "Cancel", false), ("dock-cancel", 0), Press::Cancel, click))
        .child(picker_buttons(c, leading, primary, false, click))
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
        .p(pt(metrics::PAD))
        .gap(pt(metrics::GRID))
        .child(small(t).child("Preview"))
        .child(mono(t).flex().flex_col().children(lines))
}

/// A text field under the rows, for a note (Tab) or a note on an action, its caret at byte `caret`.
fn note_field(c: &ViewCtx, note: &str, caret: usize, editing: bool) -> Div {
    text_area(c.t, note, caret, "Note", c.focused && editing)
}

/// A row of a picker in the dock: its label, a detail (code or small), and its key glyph trailing.
fn choice_row(c: &ViewCtx, body: &str, selected: bool, label: &str, detail: &str, key: &str) -> Div {
    let t = c.t;
    let fg = |normal| row_fg(t, selected, c.focused, normal);
    let mut r = row(t, selected, c.focused).py(pt(metrics::GRID)).child(press::truncated(
        press::child_id("choice-label", key.to_string()),
        div().flex_1().child(label.to_string()),
        label.to_string(),
    ));
    // A choice that repeats the command says nothing new.
    if !detail.is_empty() && detail != body {
        let d =
            if is_code(detail) { mono(t).text_color(fg(t.secondary)) } else { small(t).text_color(fg(t.secondary)) };
        r = r.child(d.flex_none().child(detail.to_string()));
    }
    r.child(shortcut(t, key).text_color(fg(t.secondary)))
}

/// The free row: a text field while it is highlighted, with its caret once Return opens it for typing.
fn free_row(c: &ViewCtx, label: &str, ed: &Editor, selected: bool, editing: bool) -> Div {
    let t = c.t;
    let typed = ed.text();
    if selected {
        return div().py(pt(metrics::GRID)).child(text_area(t, &typed, caret_byte(ed), label, c.focused && editing));
    }
    let r = row(t, false, false).py(pt(metrics::GRID));
    if typed.is_empty() {
        r.child(ui(t).text_color(t.tertiary).child(label.to_string()))
    } else {
        r.child(ui(t).min_w_0().child(typed))
    }
}

/// The status line of a state: an icon in `color`, then one line.
fn status_line(t: &Theme, i: Icon, color: gpui::Hsla, line: Sentence) -> Div {
    div()
        .flex()
        .items_center()
        .gap(pt(metrics::GRID))
        .child(icon(i, ty::BODY, color))
        .child(ui(t).flex_1().min_w_0().child(line.to_string()))
}

// ---------------------------------------------------------------- questions

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Single,
    Multi,
    Confirm,
}

fn ask_head(c: &ViewCtx, a: &AskState, queue: Queue, scroll: Option<&gpui::ScrollHandle>) -> Div {
    let t = c.t;
    let q = a.question();
    let heading = match (dock::ask_place(a), q.header.as_deref()) {
        (Some((k, n)), Some(h)) => Some(format!("Question {k} of {n} · {h}")),
        (Some((k, n)), None) => Some(format!("Question {k} of {n}")),
        (None, h) => h.map(str::to_owned),
    };
    div()
        .flex()
        .flex_col()
        .gap(pt(metrics::STACK))
        .when(heading.is_some() || queue.is_some(), |d| d.child(top_line(c, queue, meta(t).children(heading))))
        .child(text(t, ty::TITLE2).font_weight(ty::TITLE3.emphasized).child(q.question.clone()))
        .when_some(q.context.as_deref().filter(|s| !s.trim().is_empty()), |d, ctx| {
            d.child(
                div()
                    .id("ask-context")
                    .max_h(pt(ty::PROSE.line * 4.0))
                    .overflow_y_scroll()
                    .when_some(scroll, |d, h| d.track_scroll(h))
                    .child(prose(t).child(ctx.to_string())),
            )
        })
}

fn ask(
    c: &ViewCtx,
    a: &AskState,
    queue: Queue,
    click: Option<&Click>,
    scroll: Option<&gpui::ScrollHandle>,
    choices: Option<&gpui::ScrollHandle>,
) -> Div {
    if a.on_review() {
        return ask_review(c, a, queue, click);
    }
    if let Some(flow) = a.strip() {
        return ask_strip(c, a, flow, queue, click, scroll, choices);
    }
    let t = c.t;
    let q = a.question();
    let sel = a.select();
    let pos = dock::ask_place(a);
    let cur = sel.rows().get(sel.sel).copied();
    let head = ask_head(c, a, queue, scroll).flex_none();

    let kind = if q.multi {
        Kind::Multi
    } else if q.confirm {
        Kind::Confirm
    } else {
        Kind::Single
    };
    let mut rows = scroll_list("ask-rows", sel.highlighted()).flex_shrink(1.0).min_w_0().min_h_0();
    for (i, o) in q.options.iter().enumerate() {
        let state = OptionState {
            selected: cur == Some(Row::Item(i)),
            checked: sel.checked.contains(&i),
            recommended: q.recommended == Some(i),
        };
        rows = rows.child(pressable(option_row(c, kind, i, o, state), ("dock-row", i), Press::Row(i), click));
    }
    let extra = |i, label: &str, selected| {
        // gate: allow(raw-button) picker rows navigated with the arrow keys
        pressable(super::button(t, label.to_owned(), selected), ("dock-row", i), Press::Row(i), click)
    };
    let at = q.options.len();
    let free = sel
        .free
        .as_deref()
        .filter(|_| cur == Some(Row::Free))
        .map(|label| free_row(c, label, &sel.text, true, sel.mode == Mode::Text));
    let actions = div()
        .flex()
        .flex_none()
        .flex_wrap()
        .justify_between()
        .gap(pt(metrics::STACK))
        .child(
            div()
                .flex()
                .gap(pt(metrics::STACK))
                .when(sel.free.is_some(), |d| d.child(extra(at, "Other…", cur == Some(Row::Free))))
                .when_some(sel.skip.as_deref(), |d, label| {
                    d.child(extra(at + usize::from(sel.free.is_some()), label, cur == Some(Row::Skip)))
                }),
        )
        .child(picker_buttons(
            c,
            if pos.is_some_and(|(k, _)| k > 1) { &["Cancel", "Back"] } else { &["Cancel"] },
            Some(if pos.is_some() { "Next" } else { "Submit" }),
            true,
            click,
        ));
    // The highlighted option's preview sits beside the list. Without one, `rows` sits directly in the vertical
    // column so flexbox shrinks its height along the main axis and scrolls it instead of overflowing.
    let preview = match cur {
        Some(Row::Item(i)) => q.options.get(i).and_then(|o| o.preview.as_deref().map(|p| (p, o.kind))),
        _ => None,
    };
    let body: AnyElement = match preview {
        Some((p, k)) => div()
            .id("ask-body")
            .flex()
            .flex_shrink(1.0)
            .min_h_0()
            .overflow_y_scroll()
            .items_start()
            .gap(pt(metrics::STACK))
            .child(rows.flex_1())
            .child(preview_card(c, p, k).flex_1().min_w_0())
            .into_any_element(),
        None => rows.into_any_element(),
    };

    let note = sel.note.text();
    let note_on = sel.mode == Mode::Note;
    let note = (note_on || !note.is_empty()).then(|| note_field(c, &note, caret_byte(&sel.note), note_on).flex_none());
    div()
        .flex()
        .flex_col()
        .flex_shrink(1.0)
        .min_h_0()
        .gap(pt(metrics::STACK))
        .child(head)
        .child(body)
        .children(free)
        .children(note)
        .child(actions)
}

/// A question whose options have artifacts, as the decision strip: the question and its buttons, then the options with
/// their keys, side by side or one under another. The artifact is not in it (`views::artifact`).
fn ask_strip(
    c: &ViewCtx,
    a: &AskState,
    flow: StripFlow,
    queue: Queue,
    click: Option<&Click>,
    scroll: Option<&gpui::ScrollHandle>,
    choices: Option<&gpui::ScrollHandle>,
) -> Div {
    let t = c.t;
    let q = a.question();
    let sel = a.select();
    let pos = dock::ask_place(a);
    let head = ask_head(c, a, queue, scroll);
    let leading: &[&str] = if pos.is_some_and(|(k, _)| k > 1) { &["Back"] } else { &[] };
    let top = div()
        .flex()
        .items_start()
        .gap(pt(metrics::STACK))
        .child(div().flex_1().min_w_0().child(head))
        .child(div().flex_none().child(footer(c, leading, Some("Next"), click)));
    let cell = |i: usize, o: &AskOption| {
        let state = OptionState {
            selected: sel.highlighted() == Some(i),
            checked: false,
            recommended: q.recommended == Some(i),
        };
        let r = option_row(c, Kind::Single, i, o, state)
            .when(flow == StripFlow::Row, |r| r.flex_1().min_w(pt(metrics::BANNER_TEXT_MIN_W)));
        pressable(r, ("dock-row", i), Press::Row(i), click)
    };
    let mut options = div()
        .id("ask-strip")
        .flex()
        .flex_col()
        .overflow_y_scroll()
        .when_some(choices, |d, h| d.track_scroll(h))
        .min_h_0()
        .max_h(pt(metrics::ROW_H * 6.0))
        .when(flow == StripFlow::Row, |d| d.flex_row().flex_wrap())
        .gap(pt(metrics::GRID))
        .children(q.options.iter().enumerate().map(|(i, o)| cell(i, o)));
    // Other and Skip follow the options, as in the dialog.
    let cur = sel.rows().get(sel.sel).copied();
    let mut at = q.options.len();
    if let Some(label) = sel.free.as_deref() {
        let free = free_row(c, label, &sel.text, cur == Some(Row::Free), sel.mode == Mode::Text)
            .when(flow == StripFlow::Row, |r| r.flex_1().min_w(pt(metrics::BANNER_TEXT_MIN_W)));
        options = options.child(pressable(free, ("dock-row", at), Press::Row(at), click));
        at += 1;
    }
    if let Some(label) = sel.skip.as_deref() {
        let on_skip = cur == Some(Row::Skip);
        let skip = row(t, on_skip, c.focused)
            .py(pt(metrics::GRID))
            .when(flow == StripFlow::Row, |r| r.flex_none())
            .child(ui(t).text_color(row_fg(t, on_skip, c.focused, t.label)).child(label.to_string()));
        options = options.child(pressable(skip, ("dock-row", at), Press::Row(at), click));
    }
    let note = sel.note.text();
    let note_on = sel.mode == Mode::Note;
    let note = (note_on || !note.is_empty()).then(|| note_field(c, &note, caret_byte(&sel.note), note_on));
    div().flex().flex_col().min_h_0().gap(pt(metrics::STACK)).child(top.flex_none()).child(options).children(note)
}

struct OptionState {
    selected: bool,
    checked: bool,
    recommended: bool,
}

fn option_row(c: &ViewCtx, kind: Kind, i: usize, o: &AskOption, state: OptionState) -> Div {
    let t = c.t;
    let name = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(pt(metrics::STACK))
        .child(text(t, ty::HEADLINE).min_w_0().child(o.label.clone()))
        .when(state.recommended, |d| d.child(small(t).child("Recommended")));
    let label = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .child(name)
        .when_some(o.description.as_ref().filter(|s| !s.is_empty()), |d, desc| d.child(prose(t).child(desc.clone())));
    let marker = ui(t)
        .flex_none()
        .flex()
        .justify_center()
        .items_center()
        .min_h(pt(ty::BODY.line))
        .min_w(pt(ty::BODY.line))
        .rounded(pt(metrics::RADIUS))
        .when(state.selected, |d| d.bg(t.label).text_color(t.window));
    let marker = match kind {
        Kind::Multi => marker.child(checkbox(t, state.checked, false).when(state.selected, |s| s.text_color(t.window))),
        Kind::Confirm => marker.child(keys::hint(&keys::answer(i == 0))),
        Kind::Single => marker.child(keys::pick_hint(i)),
    };
    div()
        .flex()
        .flex_none()
        .items_start()
        .gap(pt(metrics::STACK))
        .py(pt(metrics::GRID))
        .border_t_1()
        .border_color(t.separator)
        .child(marker)
        .child(label)
}

fn ask_review(c: &ViewCtx, a: &AskState, queue: Queue, click: Option<&Click>) -> Div {
    let t = c.t;
    let sel = a.select();
    // The last item is the Submit row; the answers are the rows before it.
    let answers = sel.items.len().saturating_sub(1);
    let mut list = scroll_list("ask-review-rows", (sel.sel < answers).then_some(sel.sel))
        .flex_shrink(1.0)
        .min_h_0()
        .gap(pt(metrics::GRID));
    for (i, it) in sel.items.iter().take(answers).enumerate() {
        let selected = sel.sel == i;
        let fg = |normal| row_fg(t, selected, c.focused, normal);
        let item_row = row(t, selected, c.focused)
            .flex_col()
            .items_start()
            .py(pt(metrics::GRID))
            .gap(pt(metrics::GRID / 2.0))
            .child(meta(t).text_color(fg(t.secondary)).child(it.label.clone()))
            .child(ui(t).text_color(fg(t.label)).child(it.detail.clone()));
        list = list.child(pressable(item_row, ("dock-row", i), Press::Row(i), click));
    }
    let submit_focused = sel.sel >= answers;
    div()
        .flex()
        .flex_col()
        .flex_shrink(1.0)
        .min_h_0()
        .gap(pt(metrics::STACK))
        .child(top_line(c, queue, text(t, ty::HEADLINE).child(sel.title.clone())).flex_none())
        .child(list)
        .child(footer(
            &ViewCtx { t, focused: c.focused && submit_focused, dimmed: c.dimmed, hints: c.hints },
            &["Back"],
            Some("Submit"),
            click,
        ))
}

// ---------------------------------------------------------------- approvals

fn approval(c: &ViewCtx, a: &ApproveState, queue: Queue, click: Option<&Click>) -> Div {
    let t = c.t;
    let sel = a.select();
    let step = dock::approve_step(a);
    if step == ApproveStep::Pattern {
        return div()
            .flex()
            .flex_col()
            .gap(pt(metrics::STACK))
            .child(top_line(c, queue, text(t, ty::HEADLINE).child(sel.title.clone())))
            .child(text_area(t, &sel.text.text(), caret_byte(&sel.text), "pattern", c.focused))
            .child(footer(c, &["Back"], Some("Next"), click));
    }
    let cur = sel.highlighted();
    let items = &sel.items;
    let mut head = div().flex().flex_col().flex_none();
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
            command = Some(
                card(t)
                    .id("approval-command")
                    .flex_shrink(1.0)
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(pt(metrics::PAD))
                    .child(code_lines(t, parts.body)),
            );
        }
    }
    let choices = div().flex().flex_col().flex_none().children(items.iter().enumerate().map(|(i, it)| {
        let row = choice_row(c, body, cur == Some(i), &it.label, &it.detail, &(i + 1).to_string());
        pressable(row, ("dock-row", i), Press::Row(i), click)
    }));
    let note = sel.note.text();
    let note_on = sel.mode == Mode::Note;
    let note = (note_on || !note.is_empty()).then(|| note_field(c, &note, caret_byte(&sel.note), note_on).flex_none());
    let primary = cur.and_then(|i| items.get(i)).map(|it| it.label.as_str());
    let leading: &[&str] = if step == ApproveStep::Scope { &["Back"] } else { &[] };
    div()
        .flex()
        .flex_col()
        .flex_shrink(1.0)
        .min_h_0()
        .gap(pt(metrics::STACK))
        .child(head)
        .children(command)
        .child(choices)
        .children(note)
        .child(footer(c, leading, primary, click))
}

// ---------------------------------------------------------------- plans and reports

fn review(
    c: &ViewCtx,
    r: &ReviewDock,
    queue: Queue,
    click: Option<&Click>,
    scroll: Option<&gpui::ScrollHandle>,
) -> Div {
    let t = c.t;
    let rv: &Review = &r.review;
    let mut body = div().flex_1().min_h_0().flex().flex_col().gap(pt(metrics::STACK)).child(top_line(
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
                .when_some(scroll, |d, h| d.track_scroll(h))
                .p(pt(metrics::PAD))
                .child(markdown::view(t, &r.doc, markdown::Style { linked: true, muted: false, refs: None })),
        );
    }
    let actions_focused = c.focused && rv.focus == Focus::Actions;
    let actions = div().flex().flex_col().children(rv.actions.iter().enumerate().map(|(i, a)| {
        let selected = i == rv.sel;
        let fg = |normal| row_fg(t, selected, actions_focused, normal);
        let action = row(t, selected, actions_focused)
            .py(pt(metrics::GRID))
            .child(press::truncated(
                press::item_id("action-label", i),
                div().flex_1().when(a.off, |d| d.text_color(t.tertiary)).child(a.label.clone()),
                a.label.clone(),
            ))
            .child(shortcut(t, &keys::pick_hint(i)).text_color(fg(t.secondary)));
        pressable(action, ("dock-row", i), Press::Row(i), click)
    }));
    let primary = rv.actions.get(rv.sel).map(|a| a.label.as_str());
    let leading: &[&str] = if r.in_tile { &[] } else { &["Open in Tile"] };
    body.child(actions)
        .children(rv.editing.then(|| note_field(c, &rv.text, rv.text.len(), true)))
        .children(rv.slider().then(|| model_control(t, rv)))
        .child(footer(c, leading, primary, click))
}

/// The model the actions continue with, as a pop-up button: a fill control at control height with the name and a
/// chevron.
fn model_control(t: &Theme, rv: &Review) -> Div {
    // gate: allow(swallowed-error) a review with no tiers names no model: an empty string
    let name = rv.tiers.get(rv.tier).map(|tier| tier.role.clone()).unwrap_or_default();
    div().flex().items_center().gap(pt(metrics::GRID)).child(small(t).child("Continue with")).child(
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(pt(metrics::GRID))
            .h(pt(metrics::CONTROL_H))
            .px(pt(metrics::PAD))
            .rounded(pt(metrics::RADIUS))
            .bg(t.fill)
            .child(ui(t).child(name))
            .child(icon(Icon::ChevronDown, ty::BODY, t.secondary)),
    )
}

// ---------------------------------------------------------------- passphrase and connection

fn command_secret(
    c: &ViewCtx,
    s: &CommandSecretState,
    queue: Queue,
    click: Option<&Click>,
    scroll: Option<&gpui::ScrollHandle>,
) -> Div {
    let t = c.t;
    let label = approval_literal(&s.secret.label, false);
    let command = approval_literal(&s.req.body, true);
    let cwd = approval_literal(&s.secret.cwd, false);
    let mut body = div().flex().flex_col().min_h_0().gap(pt(metrics::STACK)).child(top_line(
        c,
        queue,
        text(t, ty::HEADLINE).child("Run with a secret?"),
    ));
    if let Some(from) = &s.req.from {
        body = body.child(meta(t).flex_none().child(format!("from {}", approval_literal(from, false))));
    }
    if !s.secret.host.is_empty() {
        body = body.child(meta(t).flex_none().child(format!("Host: {}", approval_literal(&s.secret.host, false))));
    }
    body.child(
        card(t)
            .id("command-secret-details")
            .debug_selector(|| "command-secret-details".into())
            .min_w_0()
            .min_h_0()
            .max_h(pt(metrics::ROW_H * 6.0))
            .overflow_scroll()
            .when_some(scroll, |d, h| d.track_scroll(h))
            .p(pt(metrics::GRID))
            .child(
                mono(t)
                    .flex_none()
                    .flex()
                    .flex_col()
                    .whitespace_nowrap()
                    .child(div().child(format!("Working directory: {cwd}")))
                    .child(div().child("Command:"))
                    .children(
                        command
                            .split('\n')
                            .map(|line| div().child(if line.is_empty() { " " } else { line }.to_owned())),
                    ),
            ),
    )
    .child(super::separator(t))
    .child(
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(pt(metrics::GRID))
            .child(ui(t).child(label.clone()))
            .child(meta(t).child(s.secret.env.clone())),
    )
    .child(text_field(t, &s.text.bullets(), &label, c.focused).flex_none())
    .child(
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(pt(metrics::GRID))
            .child(meta(t).child("One run only. Not saved in chat."))
            .child(button_row(c, &["Cancel"], Some("Run Once"), true, s.buttons, click)),
    )
}

fn secret(c: &ViewCtx, s: &SecretState, queue: Queue, click: Option<&Click>) -> Div {
    let t = c.t;
    let mut body = div().flex().flex_col().gap(pt(metrics::STACK)).child(top_line(
        c,
        queue,
        text(t, ty::HEADLINE).child("The agent's state is locked"),
    ));
    match s.status {
        SecretStatus::First => {}
        SecretStatus::Refused => {
            body = body.child(status_line(
                t,
                Icon::CircleX,
                t.err,
                "The host refused: too many wrong keys. Wait a minute.".into(),
            ));
        }
    }
    // No echo and no mask: the field shows its caret alone.
    let focused = c.focused && s.status != SecretStatus::Refused;
    body.child(meta(t).child(s.ask.prompt.clone()))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(pt(metrics::GRID))
                .child(small(t).child("Passphrase"))
                .child(text_field(t, "", "", focused)),
        )
        .child(button_row(c, &["Leave Locked"], Some("Unlock"), true, s.buttons, click))
}

fn connection(c: &ViewCtx, s: &ConnState, focus: ButtonFocus, click: Option<&Click>) -> Div {
    let t = c.t;
    let (i, color) = match s {
        ConnState::Attaching { .. }
        | ConnState::Starting { .. }
        | ConnState::Restarting { .. }
        | ConnState::Moving { .. } => (Icon::Loader, t.accent),
        ConnState::Reconnecting { .. } => (Icon::WifiOff, t.warn),
        ConnState::Exited { .. } | ConnState::StartFailed { .. } => (Icon::CircleX, t.err),
        ConnState::Detached { .. } => (Icon::Unplug, t.secondary),
        ConnState::WireMismatch { .. } => (Icon::TriangleAlert, t.warn),
    };
    let (leading, primary) = s.buttons();
    let line = s.line().to_string();
    let lead = icon(i, ty::BODY, color);
    div()
        .flex()
        .flex_col()
        .gap(pt(metrics::STACK))
        .child(div().flex().items_center().gap(pt(metrics::GRID)).child(lead).child(press::truncated(
            "conn-line",
            ui(t).flex_1().child(line.clone()),
            line,
        )))
        .child(button_row(c, leading, primary, true, focus, click))
}
