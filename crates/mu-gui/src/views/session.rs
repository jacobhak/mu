//! A session tile's own pieces: the header (title, host, the `⋯` control) as the sketch's `session.rs` draws it. The
//! `⋯` menu is a Phase 4 item, so its control draws closed and does nothing yet. The tile's body is assembled in
//! `session.rs`, where the entities are.

use super::{ViewCtx, text};
use crate::theme::{Theme, metrics, ty};
use gpui::prelude::*;
use gpui::{Div, div, px};

/// The header row: the title (truncated), the host in secondary text, the `⋯` control.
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
        .child(ellipsis(t))
}

/// The `⋯` control: a control-height box, drawn closed.
pub fn ellipsis(t: &Theme) -> Div {
    use super::{Icon, icon};
    div()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .size(px(metrics::CONTROL_H))
        .rounded(px(metrics::RADIUS))
        .child(icon(Icon::Ellipsis, ty::BODY, t.tertiary))
}
