//! The agent palette, the full palette, the palette narrowed to one list (the view and layout pickers), the menu
//! bar's popovers and the floating panel's frame.
//!
//! The shell draws the scrim and centres what these return; the palettes place themselves near the top of the window.
use super::{
    Icon, MenuItem, ViewCtx, button, icon, menu, meta, prose, row, row_fg, row_state_icon, separator, shortcut, small,
    ui,
};
use crate::data::{Data, EntryKind, PaletteEntry};
use crate::menus::MENUS;
use crate::theme::{Theme, metrics, ty};
use gpui::prelude::*;
use gpui::{AnyElement, Div, div, px};

use metrics::{FLOAT_H, FLOAT_W, PALETTE_W};

/// Agents and sessions, most recent first. `selected` indexes `data.palette.agents`.
pub fn agent(t: &Theme, data: &Data, selected: usize) -> AnyElement {
    let rows: Vec<AnyElement> =
        data.palette.agents.iter().enumerate().map(|(i, e)| agent_row(t, e, i == selected)).collect();
    shell(t).child(query_row(t, "", "Find agent…")).child(separator(t)).child(list(rows)).into_any_element()
}

/// Everything: actions with their keys, slash commands, agents, layouts, views. `selected` indexes
/// `full_matches(data)`.
pub fn full(t: &Theme, data: &Data, selected: usize) -> AnyElement {
    let mut rows = Vec::new();
    let mut last = None;
    for (i, &e) in full_matches(data).iter().enumerate() {
        if last != Some(e.kind) {
            rows.push(section(t, e.kind));
            last = Some(e.kind);
        }
        rows.push(full_row(t, e, i == selected));
    }
    shell(t)
        .child(query_row(t, data.palette.query, ""))
        .child(separator(t))
        .child(list(rows))
        .child(separator(t))
        .child(footer(t))
        .into_any_element()
}

/// A row of a narrowed palette (`/resume`, `/open`, the view and layout pickers, …).
#[derive(Clone, Copy, Debug)]
pub struct PickerRow {
    /// A section title drawn above this row.
    pub section: Option<&'static str>,
    pub icon: Option<Icon>,
    pub label: &'static str,
    pub detail: &'static str,
    /// Emacs-style keys, `""` for none.
    pub key: &'static str,
}

impl PickerRow {
    pub const fn new(icon: Option<Icon>, label: &'static str, detail: &'static str) -> Self {
        Self { section: None, icon, label, detail, key: "" }
    }
}

/// The palette narrowed to one list: the query field (with `placeholder` when empty), the rows, and the footer's
/// key hints (`("RET", "Open")`, …).
pub fn picker(
    t: &Theme,
    query: &str,
    placeholder: &'static str,
    rows: &[PickerRow],
    selected: usize,
    hints: &[(&'static str, &'static str)],
) -> AnyElement {
    let mut list_rows = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        if let Some(s) = r.section {
            list_rows.push(
                small(t)
                    .flex_none()
                    .px(px(metrics::GRID))
                    .pt(px(metrics::STACK))
                    .pb(px(metrics::GRID))
                    .child(s)
                    .into_any_element(),
            );
        }
        let on = i == selected;
        list_rows.push(
            row(t, on, true)
                .when_some(r.icon, |d, i| d.child(icon(i, ty::BODY, row_fg(t, on, true, t.tertiary))))
                .child(div().flex_none().child(r.label))
                .child(
                    meta(t).flex_1().min_w_0().truncate().text_color(row_fg(t, on, true, t.secondary)).child(r.detail),
                )
                .when(!r.key.is_empty(), |d| d.child(shortcut(t, r.key).text_color(row_fg(t, on, true, t.secondary))))
                .into_any_element(),
        );
    }
    let mut foot =
        div().flex_none().flex().items_center().gap(px(metrics::STACK)).px(px(metrics::PAD)).py(px(metrics::PAD));
    for (k, w) in hints {
        foot = foot.child(key_hint(t, k, w));
    }
    let empty = list_rows.is_empty();
    shell(t)
        .child(query_row(t, query, placeholder))
        .child(separator(t))
        .when(!empty, |d| d.child(list(list_rows)).child(separator(t)))
        .child(foot)
        .into_any_element()
}

/// The views the view picker offers, in the order `shell` opens them (session, agent list, jobs, review, plan, files).
pub fn views_picker(t: &Theme, selected: usize) -> AnyElement {
    let rows = [
        PickerRow::new(Some(Icon::Terminal), "Session", "the last session focused"),
        PickerRow::new(Some(Icon::Bot), "Agent list", "every session, grouped by project"),
        PickerRow::new(Some(Icon::Hourglass), "Jobs", "background jobs and their results"),
        PickerRow::new(Some(Icon::FileText), "Review", "the branch's diff"),
        PickerRow::new(Some(Icon::Plan), "Plan", "the plan document"),
        PickerRow::new(Some(Icon::Folder), "Files", "touched and mentioned files, and the outline"),
    ];
    picker(t, "", "Open a view in the tile", &rows, selected, &[("RET", "Open"), ("Esc", "Close")])
}

/// The named layouts, to save over (`save`, with the name typed in `query`) or to switch to. The typed text filters
/// the list, so a new name leaves no row selected and Enter saves under it.
pub fn layouts_picker(t: &Theme, data: &Data, selected: usize, query: &str, save: bool) -> AnyElement {
    let mut rows: Vec<PickerRow> = data
        .palette
        .layouts
        .iter()
        .filter(|(n, _)| subsequence(query, n))
        .map(|(n, d)| PickerRow::new(Some(Icon::LayoutGrid), n, d))
        .collect();
    if let Some(first) = rows.first_mut() {
        first.section = Some("Layouts");
    }
    // Esc drops a typed name (Cancel) or only leaves the list (Close): the owner's rule for naming Esc.
    let (placeholder, ok, esc) =
        if save { ("Name the layout", "Save", "Cancel") } else { ("Switch to a layout", "Switch", "Close") };
    picker(t, query, placeholder, &rows, selected, &[("RET", ok), ("Esc", esc)])
}

/// The menu bar's menus as the tab bar's menu button opens them: the titles, each a submenu, with `top`'s items
/// beside them when it is open (`sub` highlights one of them). `top` is `None` right after the button opens.
/// Positioned at the window's top right, under the tab bar.
pub fn menu_popovers(t: &Theme, top: Option<usize>, sub: Option<usize>) -> AnyElement {
    let titles: Vec<MenuItem> = MENUS
        .iter()
        .enumerate()
        .map(|(i, m)| MenuItem { label: m.title, selected: Some(i) == top, submenu: true, ..MenuItem::default() })
        .collect();
    let mut popovers = div()
        .absolute()
        .top(px(metrics::TITLE_BAR_H + metrics::GRID))
        .right(px(metrics::PAD))
        .flex()
        .items_start()
        .gap(px(metrics::GRID));
    if let Some(top) = top {
        let items: Vec<MenuItem> = MENUS[top]
            .items
            .iter()
            .enumerate()
            .map(|(j, it)| MenuItem {
                label: it.label,
                key: it.key,
                separator: it.separator,
                selected: Some(j) == sub,
                ..MenuItem::default()
            })
            .collect();
        popovers = popovers.child(menu(t, &items));
    }
    popovers.child(menu(t, &titles)).into_any_element()
}

/// The entries whose label holds the query as a case-insensitive subsequence (spaces ignored), in data order.
pub fn full_matches(data: &Data) -> Vec<&PaletteEntry> {
    let q = data.palette.query;
    data.palette.entries.iter().filter(|e| subsequence(q, e.label)).collect()
}

/// The floating panel: the session tile with the request's actions in its header.
pub fn floating(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    let actions = div()
        .flex()
        .items_center()
        .gap(px(metrics::STACK))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(metrics::GRID))
                .child(icon(Icon::Flag, ty::SUBHEADLINE, t.warn))
                .child(small(t).text_color(t.warn).child("Needs You")),
        )
        .child(action(t, "Open in Tile", "o"))
        .child(action(t, "Close", "Esc"));
    let body = super::session::view_with(c, Some(actions.into_any_element()));
    div()
        .w(px(FLOAT_W))
        .h(px(FLOAT_H))
        .bg(t.window)
        .rounded(px(metrics::concentric(metrics::RADIUS, metrics::PAD)))
        .shadow(t.overlay_shadow())
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(div().flex_1().min_h_0().overflow_hidden().child(body))
        .into_any_element()
}

// ---------------------------------------------------------------- shared

fn subsequence(query: &str, hay: &str) -> bool {
    let mut hay = hay.chars().flat_map(char::to_lowercase);
    query.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase).all(|q| hay.any(|h| h == q))
}

fn shell(t: &Theme) -> Div {
    ui(t)
        .w(px(PALETTE_W))
        .bg(t.raised)
        .rounded(px(metrics::concentric(metrics::RADIUS, metrics::GRID)))
        .shadow(t.overlay_shadow())
        .overflow_hidden()
        .flex()
        .flex_col()
}

/// The list's rows, inset by `GRID` so their radius is concentric with the palette's.
fn list(rows: Vec<AnyElement>) -> Div {
    div().flex().flex_col().p(px(metrics::GRID)).children(rows)
}

fn query_row(t: &Theme, query: &str, placeholder: &'static str) -> Div {
    let field = if query.is_empty() {
        div().flex().items_center().child(caret(t)).child(ui(t).text_color(t.secondary).child(placeholder))
    } else {
        div().flex().items_center().child(prose(t).child(query.to_string())).child(caret(t))
    };
    ui(t)
        .flex_none()
        .flex()
        .items_center()
        .gap(px(metrics::GRID))
        .px(px(metrics::PAD))
        .py(px(metrics::PAD))
        .child(icon(Icon::Search, ty::BODY, t.tertiary))
        .child(field)
}

fn caret(t: &Theme) -> Div {
    div().flex_none().w(px(1.)).h(px(ty::BODY.line)).bg(t.accent)
}

fn footer(t: &Theme) -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(metrics::STACK))
        .px(px(metrics::PAD))
        .py(px(metrics::PAD))
        .child(key_hint(t, "RET", "Run"))
        .child(key_hint(t, "Esc", "Close"))
}

/// A key and what it does, the keys drawn as macOS menus draw them.
pub fn key_hint(t: &Theme, keys: &str, what: &'static str) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(metrics::GRID))
        .child(shortcut(t, keys).text_color(t.secondary))
        .child(small(t).text_color(t.secondary).child(what))
}

/// A dialog-style action in the floating header: a button, then its key.
fn action(t: &Theme, label: &'static str, keys: &str) -> Div {
    div().flex().items_center().gap(px(metrics::GRID)).child(button(t, label, false)).child(shortcut(t, keys))
}

fn section(t: &Theme, kind: EntryKind) -> AnyElement {
    let title = match kind {
        EntryKind::Action => "Actions",
        EntryKind::Command => "Commands",
        EntryKind::Agent => "Agents",
        EntryKind::Layout => "Layouts",
        EntryKind::View => "Views",
    };
    small(t)
        .flex_none()
        .px(px(metrics::GRID))
        .pt(px(metrics::STACK))
        .pb(px(metrics::GRID))
        .child(title)
        .into_any_element()
}

/// The row's detail in secondary, which the accent selection takes over.
fn detail(t: &Theme, e: &PaletteEntry, selected: bool) -> Div {
    meta(t).flex_1().min_w_0().truncate().text_color(row_fg(t, selected, true, t.secondary)).child(e.detail)
}

fn agent_row(t: &Theme, e: &PaletteEntry, selected: bool) -> AnyElement {
    let lead = match e.state {
        Some(s) => row_state_icon(t, s, ty::BODY, selected, true),
        None => icon(Icon::Clock, ty::BODY, row_fg(t, selected, true, t.tertiary)),
    };
    row(t, selected, true)
        .child(lead)
        .child(div().flex_none().child(e.label))
        .child(detail(t, e, selected))
        .into_any_element()
}

fn full_row(t: &Theme, e: &PaletteEntry, selected: bool) -> AnyElement {
    row(t, selected, true)
        .when_some(e.state, |d, s| d.child(row_state_icon(t, s, ty::BODY, selected, true)))
        .child(div().flex_none().child(e.label))
        .child(detail(t, e, selected))
        .when(!e.key.is_empty(), |d| d.child(shortcut(t, e.key).text_color(row_fg(t, selected, true, t.secondary))))
        .into_any_element()
}
