//! A session tile: header, transcript, the request dock, and the composer (queue, input, session bar).
//! Owned by the shell; the pieces are the other views' functions.
use super::{Icon, MenuItem, ViewCtx, composer, dim, icon, menu, separator, small, text};
use crate::data::{CopyLook, DraftLook, Request};
use crate::theme::{Theme, metrics, ty};
use gpui::prelude::*;
use gpui::{AnyElement, Div, div, px};

/// The widest a lone session tile grows, as a share of the window's width. Past it the shell centres the tile and
/// the chrome shows either side; the content inside always fills the tile.
const MAX_TILE_SHARE: f32 = 0.6;

pub fn max_width(window_w: f32) -> f32 {
    window_w * MAX_TILE_SHARE
}

pub fn view(c: &ViewCtx) -> AnyElement {
    view_with(c, None)
}

/// The tile with `actions` at the trailing end of its header (the floating panel's buttons), in place of the menu.
pub fn view_with(c: &ViewCtx, actions: Option<AnyElement>) -> AnyElement {
    let (t, s) = (c.t, c.s());
    // The transcript keeps a few lines above a document review, which grows to most of the tile (wireframe 3c).
    let doc_review = matches!(s.request, Some(Request::Review(_)));
    let in_header = s.draft.filter(|d| d.look == DraftLook::Header);
    let header = text(t, ty::BODY)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(metrics::GRID))
        .h(px(metrics::ROW_H))
        .px(px(metrics::PAD));
    let header = match in_header {
        // A draft's directory and host as pop-up buttons, where the title and the host sit once it has a session.
        Some(_) => header
            .child(place_button(t, Icon::Folder, s.title, true))
            .child(div().flex_1())
            .child(place_button(t, Icon::Server, s.host, false)),
        None => header
            .child(div().flex_1().min_w_0().truncate().font_weight(ty::BODY.emphasized).child(s.title))
            .when_some(s.controlled_by, |d, by| d.child(observer_mark(t, by)))
            .child(div().flex_none().text_color(t.secondary).child(s.host)),
    };
    let header = match actions {
        Some(a) => header.child(a),
        None => header.child(ellipsis(t, s.header_menu)),
    };

    let mut body =
        div().relative().flex().flex_col().flex_1().min_h_0().child(dim(
            c,
            div().flex_1().min_h_0().when(doc_review, |d| d.min_h(px(metrics::ROW_H * 3.0))).child(
                div().id(("transcript", c.session)).size_full().overflow_hidden().child(super::transcript::view(c)),
            ),
        ));
    // A waiting request keeps full strength in an unfocused tile. It never shrinks below its controls; a document
    // review's document scrolls inside it instead.
    if let Some(dock) = super::request::dock(c) {
        body = body.child(div().flex().flex_col().flex_shrink(1.0).child(dock));
    }
    // The composer floats over the bottom of the transcript. An invisible copy holds its height, which is the room
    // the transcript's end and the dock keep clear of it.
    body = body
        .child(div().flex_none().invisible().child(super::composer::view(c)))
        .child(div().absolute().bottom_0().left_0().right_0().child(dim(c, div().child(super::composer::view(c)))));
    let mut root = div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .min_h_0()
        .child(dim(c, div().flex_none().child(header)))
        .child(separator(t))
        .child(body);
    // A draft's directory or host picker hangs under its button.
    if let Some(d) = in_header {
        if d.folder_open {
            root = root.child(
                div()
                    .absolute()
                    .top(px(metrics::ROW_H + metrics::GRID))
                    .left(px(metrics::PAD))
                    .child(menu(t, &composer::folder_menu(s.title))),
            );
        }
        if d.host_open {
            root = root.child(
                div()
                    .absolute()
                    .top(px(metrics::ROW_H + metrics::GRID))
                    .right(px(metrics::PAD))
                    .child(menu(t, &composer::host_menu(s.host))),
            );
        }
    }
    // The context menu of a pointer selection, at the pointer (a secondary click on the selected text).
    if s.copy == CopyLook::Menu {
        root = root.child(
            div()
                .absolute()
                .bottom(px(metrics::ROW_H * 5.0))
                .left(px(metrics::PAD * 12.0))
                .child(menu(t, &selection_menu())),
        );
    }
    // The `⋯` menu hangs under its control, over the tile, and is not dimmed with it.
    if s.header_menu {
        root = root.child(
            div()
                .absolute()
                .top(px(metrics::ROW_H + metrics::GRID))
                .right(px(metrics::PAD))
                .child(menu(t, &header_menu())),
        );
    }
    root.into_any_element()
}

/// The observer mark: an eye and who controls the session (the owner's decision: in the header and in the composer's
/// placeholder).
fn observer_mark(t: &Theme, by: &str) -> Div {
    small(t)
        .flex_none()
        .flex()
        .items_center()
        .gap(px(metrics::GRID))
        .child(icon(Icon::Eye, ty::SUBHEADLINE, t.secondary))
        .child(format!("{by} controls"))
}

/// A draft's directory (emphasized, as the title it stands in for) or host as a pop-up button: icon, value, chevron.
fn place_button(t: &Theme, i: Icon, value: &'static str, title: bool) -> Div {
    div()
        .flex()
        .flex_none()
        .min_w_0()
        .items_center()
        .gap(px(metrics::GRID))
        .h(px(metrics::CONTROL_H_SM))
        .px(px(metrics::GRID))
        .rounded(px(metrics::RADIUS))
        .bg(t.fill)
        .child(icon(i, ty::BODY, t.secondary))
        .child(
            div()
                .min_w_0()
                .truncate()
                .when(title, |d| d.font_weight(ty::BODY.emphasized))
                .when(!title, |d| d.text_color(t.secondary))
                .child(value),
        )
        .child(icon(Icon::ChevronDown, ty::SUBHEADLINE, t.tertiary))
}

/// What a secondary click on selected transcript text offers.
fn selection_menu() -> Vec<MenuItem> {
    vec![
        MenuItem { selected: true, ..MenuItem::new("Copy", "s-c") },
        MenuItem::new("Copy Block", ""),
        MenuItem::new("Quote in Reply", ""),
        MenuItem { separator: true, ..MenuItem::new("Open Block in Tile", "") },
    ]
}

/// The `⋯` control: a control-height box that takes `fill` while its menu is open.
pub fn ellipsis(t: &Theme, open: bool) -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .size(px(metrics::CONTROL_H))
        .rounded(px(metrics::RADIUS))
        .when(open, |d| d.bg(t.fill))
        .child(icon(Icon::Ellipsis, ty::BODY, if open { t.label } else { t.tertiary }))
}

/// The `⋯` menu of a session tile (the owner's decision): Rename…, Fork, Detach and Close Tile, Stop Agent….
fn header_menu() -> Vec<MenuItem> {
    vec![
        MenuItem::new("Rename…", ""),
        MenuItem::new("Fork", ""),
        MenuItem { separator: true, ..MenuItem::new("Detach and Close Tile", "") },
        MenuItem { separator: true, ..MenuItem::new("Stop Agent…", "") },
    ]
}
