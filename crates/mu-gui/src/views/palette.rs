//! The palette: the agent palette, the full palette, and the palettes narrowed to one list (`/resume`, `/plans`,
//! `/rewind`, `/copy`, `/open`, the view and layout pickers). The scrim and the placement are the shell's. The model
//! is `crate::palette`.
use super::line::Line;
use super::{
    Icon, ViewCtx, icon, meta, prose, row, row_fg, row_state_icon, scroll_list, separator, shortcut, small, ui,
};
use crate::palette::{Item, Kind, Mode, Palette, Row, Tag};
use crate::theme::{Theme, metrics, ty};
use crate::ux::press;
use gpui::prelude::*;
use gpui::{AnyElement, App, Div, Entity, Hsla, Stateful, Window, div, px};
use std::rc::Rc;

/// What a click on a palette row calls with the row's index in `Palette::rows()`.
pub type Pick = Rc<dyn Fn(usize, &mut Window, &mut App)>;

use metrics::PALETTE_W;

/// What the query field says while it is empty.
pub fn placeholder(p: &Palette) -> String {
    match p.mode {
        Mode::Agent => "Find agent…".into(),
        Mode::Full => String::new(),
        Mode::Narrow(kind) => narrowed_head(p, kind).0,
    }
}

/// The palette as its mode draws it; `line` is the live query field (a scene draws the query as text).
pub fn view(c: &ViewCtx, p: &Palette, line: Option<&Entity<Line>>, on_pick: Option<&Pick>) -> AnyElement {
    let t = c.t;
    match p.mode {
        Mode::Agent => {
            let rows =
                p.rows().iter().enumerate().map(|(i, r)| agent_row(t, p, r, i, i == p.selected, on_pick)).collect();
            shell(t)
                .child(query_row(t, &p.query, "Find agent…", line))
                .child(separator(t))
                .child(list("palette-list", rows, Some(p.selected)))
                .into_any_element()
        }
        Mode::Full => {
            let mut rows = Vec::new();
            let mut at = None;
            for (i, r) in p.rows().iter().enumerate() {
                if let Some(s) = r.section {
                    rows.push(section(t, s));
                }
                if i == p.selected {
                    at = Some(rows.len());
                }
                rows.push(full_row(t, p, r, i, i == p.selected, on_pick));
            }
            shell(t)
                .child(query_row(t, &p.query, "", line))
                .child(separator(t))
                .child(list("palette-list", rows, at))
                .child(separator(t))
                .child(footer(t))
                .into_any_element()
        }
        Mode::Narrow(kind) => narrowed(t, p, kind, line, on_pick),
    }
}

/// A row of a narrowed palette (`/resume`, `/open`, the view and layout pickers, …).
#[derive(Clone, Debug)]
pub struct PickerRow {
    /// A section title drawn above this row.
    pub section: Option<&'static str>,
    pub icon: Option<Icon>,
    pub label: String,
    pub detail: String,
    /// Emacs-style keys, `""` for none.
    pub key: String,
}

/// The palette narrowed to one list: the query field (with `placeholder` when empty), the rows, and the footer's
/// key hints (`("RET", "Open")`, …).
pub fn picker(
    t: &Theme,
    p: &Palette,
    placeholder: &str,
    rows: &[PickerRow],
    hints: &[(&'static str, &'static str)],
    line: Option<&Entity<Line>>,
    on_pick: Option<&Pick>,
) -> AnyElement {
    let mut list_rows = Vec::new();
    let mut at = None;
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
        let on = i == p.selected;
        if on {
            at = Some(list_rows.len());
        }
        let body = row(t, on, true)
            .when_some(r.icon, |d, i| d.child(icon(i, ty::BODY, row_fg(t, on, true, t.tertiary))))
            .child(div().flex_none().child(r.label.clone()))
            .child(press::truncated(
                press::item_id("picker-detail", i),
                meta(t).flex_1().text_color(row_fg(t, on, true, t.secondary)).child(r.detail.clone()),
                r.detail.clone(),
            ))
            .when(!r.key.is_empty(), |d| d.child(shortcut(t, &r.key).text_color(row_fg(t, on, true, t.secondary))));
        list_rows.push(clickable_row(t, "picker-row", i, on, body, on_pick));
    }
    let mut foot =
        div().flex_none().flex().items_center().gap(px(metrics::STACK)).px(px(metrics::PAD)).py(px(metrics::PAD));
    for (k, w) in hints {
        foot = foot.child(key_hint(t, k, w));
    }
    let empty = list_rows.is_empty();
    shell(t)
        .child(query_row(t, &p.query, placeholder, line))
        .child(separator(t))
        .when(!empty, |d| d.child(list("palette-list", list_rows, at)).child(separator(t)))
        .child(foot)
        .into_any_element()
}

/// A key and what it does, the keys drawn as macOS menus draw them.
pub fn key_hint(t: &Theme, keys: &str, what: &str) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(metrics::GRID))
        .child(shortcut(t, keys).text_color(t.secondary))
        .child(small(t).text_color(t.secondary).child(what.to_string()))
}

// ---------------------------------------------------------------- narrowed palettes

fn narrowed(t: &Theme, p: &Palette, kind: Kind, line: Option<&Entity<Line>>, on_pick: Option<&Pick>) -> AnyElement {
    let rows: Vec<PickerRow> = p
        .rows()
        .into_iter()
        .map(|r: Row| PickerRow {
            section: r.section,
            icon: picker_icon(&p.items[r.item]),
            label: r.label,
            detail: r.detail,
            key: String::new(),
        })
        .collect();
    let (placeholder, hints) = narrowed_head(p, kind);
    picker(t, p, &placeholder, &rows, hints, line, on_pick)
}

/// A narrowed palette's placeholder and its footer's key hints.
fn narrowed_head(p: &Palette, kind: Kind) -> (String, &'static [(&'static str, &'static str)]) {
    let total = p.items.len();
    match kind {
        Kind::Resume => ("Resume session".into(), &[("Up Down", "Move"), ("RET", "Resume"), ("Esc", "Close")]),
        Kind::Plans => ("Parked plans".into(), &[("Up Down", "Move"), ("RET", "Open"), ("Esc", "Close")]),
        Kind::Deliver => ("Deliver a parked plan".into(), &[("Up Down", "Move"), ("RET", "Deliver"), ("Esc", "Close")]),
        Kind::Rewind => (
            format!("Rewind to before a prompt (you) or after a reply (agent) ({total}); files stay as they are"),
            &[("Up Down", "Move"), ("RET", "Rewind"), ("Esc", "Close")],
        ),
        Kind::Copy => ("Copy".into(), &[("Up Down", "Move"), ("RET", "Copy"), ("Esc", "Close")]),
        Kind::Open => ("Open a file".into(), &[("Up Down", "Move"), ("RET", "Open"), ("Esc", "Close")]),
        Kind::Views => ("Open a view in the tile".into(), &[("RET", "Open"), ("Esc", "Close")]),
        Kind::SwitchLayout => ("Switch to a layout".into(), &[("RET", "Switch"), ("Esc", "Close")]),
        Kind::SaveLayout => ("Name the layout".into(), &[("RET", "Save"), ("Esc", "Cancel")]),
        Kind::Profile => {
            ("Switch or create profile".into(), &[("Up Down", "Move"), ("RET", "Switch"), ("Esc", "Close")])
        }
    }
}

/// The icon a narrowed row shows: the view it opens, what a copied text is, a file.
fn picker_icon(item: &Item) -> Option<Icon> {
    match item {
        Item::View { name } => Some(match *name {
            "session" => Icon::Terminal,
            "agents" => Icon::Bot,
            "jobs" => Icon::Hourglass,
            "review" => Icon::FileText,
            "plan" => Icon::Plan,
            _ => Icon::Folder,
        }),
        Item::Layout { .. } => Some(Icon::LayoutGrid),
        Item::Profile { .. } => Some(Icon::UserRound),
        Item::Pick { tag: Tag::Reply, .. } => Some(Icon::Bot),
        Item::Pick { tag: Tag::Code, .. } => Some(Icon::FileText),
        Item::Pick { tag: Tag::Command, .. } => Some(Icon::Terminal),
        _ => None,
    }
}

// ---------------------------------------------------------------- rows

fn agent_row(t: &Theme, p: &Palette, r: &Row, at: usize, selected: bool, on_pick: Option<&Pick>) -> AnyElement {
    let lead = match r.state {
        Some(s) => row_state_icon(t, s, ty::BODY, selected, true),
        None => icon(Icon::Clock, ty::BODY, row_fg(t, selected, true, t.tertiary)),
    };
    let body = row(t, selected, true)
        .child(lead)
        .child(div().flex_none().child(r.label.clone()))
        .child(detail(t, &r.detail, at, selected))
        .when(!r.keys.is_empty(), |d| d.child(keys(t, p.mac, &r.keys, selected)));
    clickable_row(t, "palette-row", at, selected, body, on_pick)
}

fn full_row(t: &Theme, p: &Palette, r: &Row, at: usize, selected: bool, on_pick: Option<&Pick>) -> AnyElement {
    let body = row(t, selected, true)
        .when_some(r.state, |d, s| d.child(row_state_icon(t, s, ty::BODY, selected, true)))
        .child(div().flex_none().child(r.label.clone()))
        .child(detail(t, &r.detail, at, selected))
        .when(!r.keys.is_empty(), |d| d.child(keys(t, p.mac, &r.keys, selected)));
    clickable_row(t, "palette-row", at, selected, body, on_pick)
}

fn clickable_row(
    t: &Theme,
    id_prefix: &'static str,
    at: usize,
    selected: bool,
    body: Div,
    on_pick: Option<&Pick>,
) -> AnyElement {
    match on_pick {
        Some(pick) => {
            let pick = pick.clone();
            let hover = (!selected).then_some(t.fill);
            press::pressable_fill(
                press::item_id(id_prefix, at),
                body,
                hover,
                press::KeyRoute::Nav("arrows + Enter + Esc"),
                move |_, window, cx| pick(at, window, cx),
            )
            .into_any_element()
        }
        None => body.into_any_element(),
    }
}

/// The row's detail in secondary, which the accent selection takes over.
fn detail(t: &Theme, text: &str, at: usize, selected: bool) -> Stateful<Div> {
    press::truncated(
        press::item_id("row-detail", at),
        meta(t).flex_1().text_color(row_fg(t, selected, true, t.secondary)).child(text.to_string()),
        text.to_string(),
    )
}

/// A row's binding: macOS glyphs on macOS, the words Linux menus use elsewhere (`ux::copy::keys` would respell
/// `Ctrl+X b` there).
fn keys(t: &Theme, mac: bool, keys: &str, selected: bool) -> Div {
    let color: Hsla = row_fg(t, selected, true, t.secondary);
    if mac {
        shortcut(t, keys).text_color(color)
    } else {
        small(t).flex_none().whitespace_nowrap().text_color(color).child(keys.to_string())
    }
}

// ---------------------------------------------------------------- shared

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

/// The list's rows, inset by `GRID` so their radius is concentric with the palette's. It scrolls, following the
/// selected child (`at`) as the keys move it.
fn list(id: &'static str, rows: Vec<AnyElement>, at: Option<usize>) -> AnyElement {
    scroll_list(id, at)
        .min_h_0()
        .max_h(px(metrics::ROW_H * LIST_ROWS))
        .p(px(metrics::GRID))
        .children(rows)
        .into_any_element()
}

/// The rows a palette's list shows before it scrolls.
const LIST_ROWS: f32 = 12.0;

fn query_row(t: &Theme, query: &str, placeholder: &str, line: Option<&Entity<Line>>) -> Div {
    let field = match line {
        Some(line) => div().flex_1().min_w_0().child(line.clone()).into_any_element(),
        None if query.is_empty() => div()
            .flex()
            .items_center()
            .child(caret(t))
            .child(ui(t).text_color(t.secondary).child(placeholder.to_string()))
            .into_any_element(),
        None => div().flex().items_center().child(prose(t).child(query.to_string())).child(caret(t)).into_any_element(),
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

fn section(t: &Theme, title: &str) -> AnyElement {
    small(t)
        .flex_none()
        .px(px(metrics::GRID))
        .pt(px(metrics::STACK))
        .pb(px(metrics::GRID))
        .child(title.to_string())
        .into_any_element()
}
