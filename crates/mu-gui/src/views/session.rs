//! A session tile's own pieces: the header (title, host) as the sketch's `session.rs` draws it. The `⋯` control is
//! not drawn until its menu is built (Phase 6). The tile's body is assembled in `session.rs`, where the entities are.

use super::{ViewCtx, text};
use crate::theme::{metrics, ty};
use gpui::prelude::*;
use gpui::{Div, div, px};

/// The header row: the title (truncated) and the host in secondary text.
pub fn header(c: &ViewCtx, title: &str, host: &str) -> Div {
    let t = c.t;
    text(t, ty::BODY)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(metrics::GRID))
        .h(px(metrics::ROW_H))
        .px(px(metrics::PAD))
        .child(div().flex_1().min_w_0().truncate().font_weight(ty::BODY.emphasized).child(title.to_string()))
        .child(div().flex_none().text_color(t.secondary).child(host.to_string()))
}
