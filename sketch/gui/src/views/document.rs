//! A document review open in a tile of its own (gui-wireframes 3c): the document, read here, with the session it
//! belongs to in its header, as the review view has. Deciding stays in the session's dock, which keeps the actions.
use super::{Icon, ViewCtx, dim, icon, markdown, meta, separator, ui};
use crate::data::Request;
use crate::theme::{metrics, ty};
use gpui::prelude::*;
use gpui::{AnyElement, div, px};

pub fn view(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    let Some(Request::Review(r)) = c.s().request.as_ref() else {
        return div().into_any_element();
    };
    let heading = div()
        .flex()
        .items_center()
        .gap(px(metrics::GRID))
        .min_w_0()
        .child(ui(t).flex_none().font_weight(ty::BODY.emphasized).child(r.kind))
        .child(ui(t).min_w_0().truncate().child(c.s().title))
        .child(icon(Icon::Pin, ty::BODY, t.secondary));
    let header =
        div().flex().flex_col().gap(px(metrics::GRID)).p(px(metrics::PAD)).child(heading).child(meta(t).child(r.title));
    let body = div()
        .id(("document-tile", c.session))
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .px(px(metrics::PAD))
        .pb(px(metrics::PAD))
        .child(markdown::render(t, &r.doc));
    let root = div().flex().flex_col().size_full().child(header).child(separator(t)).child(body);
    dim(c, root).into_any_element()
}
