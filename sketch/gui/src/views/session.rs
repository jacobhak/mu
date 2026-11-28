//! A session tile: header, transcript, the request dock, and the composer (queue, input, session bar).
//! Owned by the shell; the pieces are the other views' functions.
use super::{Icon, ViewCtx, dim, icon, separator, text};
use crate::data::Request;
use crate::theme::{metrics, ty};
use gpui::prelude::*;
use gpui::{AnyElement, div, px};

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
    let header = text(t, ty::BODY)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(metrics::GRID))
        .h(px(metrics::ROW_H))
        .px(px(metrics::PAD))
        .child(div().flex_1().min_w_0().truncate().font_weight(ty::BODY.emphasized).child(s.title))
        .child(div().flex_none().text_color(t.secondary).child(s.host));
    let header = match actions {
        Some(a) => header.child(a),
        None => header.child(icon(Icon::Ellipsis, ty::BODY, t.tertiary)),
    };

    let mut col = div()
        .flex()
        .flex_col()
        .size_full()
        .min_h_0()
        .child(dim(c, div().flex_none().child(header)))
        .child(separator(t))
        .child(dim(
            c,
            div().flex_1().min_h_0().when(doc_review, |d| d.min_h(px(metrics::ROW_H * 3.0))).child(
                div().id(("transcript", c.session)).size_full().overflow_hidden().child(super::transcript::view(c)),
            ),
        ));
    // A waiting request keeps full strength in an unfocused tile. It never shrinks below its controls; a document
    // review's document scrolls inside it instead.
    if let Some(dock) = super::request::dock(c) {
        col = col.child(div().flex().flex_col().flex_shrink(1.0).child(dock));
    }
    col.child(dim(c, div().flex_none().child(super::composer::view(c)))).into_any_element()
}
