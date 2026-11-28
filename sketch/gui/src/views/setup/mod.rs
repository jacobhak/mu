//! The setup flows (gui-wireframes section 7). Every flow draws in the floating setup panel (7a), whose header names
//! the host the flow acts on; the flows share its rows, fields, notes and buttons from here. Each module is one
//! area of 7c, drawn from fixed states; the scenes in `scenes/setup.rs` pick the states.
use super::{
    Icon, ViewCtx, button, form_group, form_row, icon, meta, popup_button, separator, shortcut, small, text, ui,
};
use crate::theme::{Theme, metrics, ty};
use gpui::prelude::*;
use gpui::{AnyElement, App, Div, Hsla, KeyBinding, PromptButton, PromptLevel, actions, div, px};

pub mod custom;
pub mod login;
pub mod mcp;
pub mod memory;
pub mod models;
pub mod offers;
pub mod signin;
pub mod state;
pub mod themes;
pub mod web;

actions!(setup, [RemoveServer]);

/// The keys this module adds: `C-x m` opens the native removal prompt of the MCP server's actions (the owner's
/// decision: alerts are the platform's; the sketch wires the prompt to a key).
pub fn bind(cx: &mut App) {
    super::settings::bind(cx);
    cx.bind_keys([KeyBinding::new("ctrl-x m", RemoveServer, None)]);
    cx.on_action(|_: &RemoveServer, cx| {
        let Some(window) = cx.active_window() else { return };
        let _ = window.update(cx, |_, window, cx| {
            let _ = window.prompt(
                PromptLevel::Warning,
                "Remove mcp:github?",
                Some("Deletes the definition and its on/off switches."),
                &[PromptButton::cancel("Cancel"), PromptButton::ok("Remove")],
                cx,
            );
        });
    });
}

/// The floating setup panel: as wide as the palette, as tall as its content up to the jump panel's height. Its
/// header names the host the flow acts on (the focused session's, or the local host when none has focus).
pub fn panel(c: &ViewCtx, title: &'static str, body: Div) -> AnyElement {
    panel_on(c, title, body, Some(c.s().host))
}

/// The panel of a flow that stores nothing on a host (the theme): no host in its header.
pub fn client_panel(c: &ViewCtx, title: &'static str, body: Div) -> AnyElement {
    panel_on(c, title, body, None)
}

fn panel_on(c: &ViewCtx, title: &'static str, body: Div, host: Option<&'static str>) -> AnyElement {
    let t = c.t;
    let head = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(metrics::GRID))
        .px(px(metrics::PAD))
        .py(px(metrics::GRID))
        .child(text(t, ty::HEADLINE).flex_1().min_w_0().truncate().child(title))
        .children(host.map(|h| {
            small(t)
                .flex_none()
                .flex()
                .items_center()
                .gap(px(metrics::GRID))
                .child(icon(Icon::Server, ty::SUBHEADLINE, t.tertiary))
                .child(h)
        }));
    div()
        .w(px(metrics::PALETTE_W))
        .max_h(px(metrics::FLOAT_H))
        .flex()
        .flex_col()
        .overflow_hidden()
        .bg(t.raised)
        .rounded(px(metrics::concentric(metrics::RADIUS, metrics::GRID)))
        .shadow(t.overlay_shadow())
        .child(head)
        .child(separator(t))
        .child(
            div().flex().flex_col().gap(px(metrics::STACK)).p(px(metrics::PAD)).min_h_0().overflow_hidden().child(body),
        )
        .into_any_element()
}

/// The panel's body column.
pub fn body() -> Div {
    div().flex().flex_col().gap(px(metrics::STACK))
}

/// The dialog's buttons, trailing: the leading ones (Cancel), then the primary one (accent, Return).
pub fn buttons(t: &Theme, leading: &[&'static str], primary: Option<&'static str>) -> Div {
    div()
        .flex()
        .flex_none()
        .justify_end()
        .gap(px(metrics::STACK))
        .children(leading.iter().map(|l| button(t, l, false)))
        .children(primary.map(|p| button(t, p, true)))
}

/// Key hints under a list, as the palette's footer draws them: a key glyph, then what it does.
pub fn hints(t: &Theme, keys: &[(&'static str, &'static str)]) -> Div {
    div().flex().flex_none().items_center().gap(px(metrics::STACK)).children(keys.iter().map(|(k, what)| {
        div()
            .flex()
            .items_center()
            .gap(px(metrics::GRID))
            .child(shortcut(t, k).text_color(t.secondary))
            .child(small(t).text_color(t.secondary).child(*what))
    }))
}

/// A picker row: a checkmark column (when `check`), the label, the detail in secondary. The highlighted row takes
/// the accent (the panel takes the keys).
pub fn choice(t: &Theme, selected: bool, check: bool, label: &'static str, detail: &'static str) -> Div {
    let fg = |c: Hsla| crate::views::row_fg(t, selected, true, c);
    super::row(t, selected, true)
        .py(px(metrics::GRID))
        .child(
            div()
                .flex_none()
                .size(px(ty::BODY.line))
                .when(check, |d| d.child(icon(Icon::Check, ty::BODY, fg(t.label)))),
        )
        .child(div().flex_none().child(label))
        .child(
            meta(t)
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(fg(t.secondary))
                .when(!detail.is_empty(), |d| d.child(detail)),
        )
}

/// A list of rows.
pub fn list(rows: Vec<Div>) -> Div {
    div().flex().flex_col().children(rows)
}

/// A grouped form's group (see `views::form_group`), from rows of `form_row`.
pub fn group(t: &Theme, rows: Vec<Div>) -> Div {
    form_group(t, rows.into_iter().map(|r| r.into_any_element()).collect())
}

/// A labelled text field: the label in small type above the field.
pub fn field(
    t: &Theme,
    label: &'static str,
    value: &str,
    placeholder: &'static str,
    focused: bool,
    masked: bool,
) -> Div {
    div().flex().flex_col().gap(px(metrics::GRID)).child(small(t).child(label)).child(super::text_field(
        t,
        value,
        placeholder,
        focused,
        masked,
    ))
}

/// A form row's trailing value: text in `secondary`, then the chevron of a row that opens something.
pub fn value(t: &Theme, v: &str, chevron: bool) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(metrics::GRID))
        .child(ui(t).text_color(t.secondary).child(v.to_string()))
        .when(chevron, |d| d.child(icon(Icon::ChevronRight, ty::SUBHEADLINE, t.tertiary)))
}

/// A form row whose control is a pop-up button showing `v`.
pub fn popup(t: &Theme, label: &'static str, v: &str) -> Div {
    form_row(t, label, popup_button(t, v))
}

/// A status line: an icon in `color`, then one line of interface text.
pub fn status(t: &Theme, i: Icon, color: Hsla, line: &str) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(metrics::GRID))
        .child(icon(i, ty::BODY, color))
        .child(ui(t).flex_1().min_w_0().child(line.to_string()))
}

/// A note under a title: meta type in secondary.
pub fn note(t: &Theme, line: &str) -> Div {
    meta(t).child(line.to_string())
}

/// A URL the user can open: a link icon and the address in mono, in the accent (it is an interaction).
pub fn link(t: &Theme, url: &str) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(metrics::GRID))
        .child(icon(Icon::Link, ty::BODY, t.accent))
        .child(super::mono(t).flex_1().min_w_0().truncate().text_color(t.accent).child(url.to_string()))
}

/// A mono block in a card: a path, a command, a public key.
pub fn code(t: &Theme, lines: &[&str]) -> Div {
    super::card(t)
        .p(px(metrics::PAD))
        .gap(px(metrics::GRID))
        .children(lines.iter().map(|l| super::mono(t).min_w_0().truncate().child(l.to_string())))
}

/// A group under the panel's section title (small, emphasized).
pub fn section(t: &Theme, title: &'static str, group: Div) -> Div {
    super::titled_group(t, title, group)
}
