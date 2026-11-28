//! The plan view: the plan document of the session it follows, or of the session it is pinned to. Its header is the
//! review view's. A session with no plan shows nothing below the header.
use super::{Icon, ViewCtx, dim, icon, markdown, meta, separator, small, ui};
use crate::data::Request;
use crate::theme::{metrics, ty};
use gpui::prelude::*;
use gpui::{AnyElement, Div, div, px};

pub fn view(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    let doc = match &c.s().request {
        Some(Request::Review(d)) if d.title.starts_with("Plan") => Some(d),
        _ => None,
    };
    let header = div()
        .flex()
        .flex_col()
        .gap(px(metrics::GRID))
        .p(px(metrics::PAD))
        .child(heading(c, "Plan"))
        .when_some(doc, |d, doc| d.child(meta(t).truncate().child(doc.title)));
    let body = match doc {
        Some(d) => div()
            .id(("plan-scroll", c.session))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(metrics::PAD))
            .pb(px(metrics::PAD))
            .child(markdown::render(t, &d.doc))
            .into_any_element(),
        None => div().flex_1().into_any_element(),
    };
    dim(c, div().flex().flex_col().size_full().child(header).child(separator(t)).child(body)).into_any_element()
}

/// A document view's heading: its name, then the session it names with a pin when pinned, else "following".
pub fn heading(c: &ViewCtx, name: &'static str) -> Div {
    let t = c.t;
    let heading = div()
        .flex()
        .items_center()
        .gap(px(metrics::GRID))
        .min_w_0()
        .child(ui(t).flex_none().font_weight(ty::BODY.emphasized).child(name));
    if c.pinned {
        heading.child(ui(t).min_w_0().truncate().child(c.s().title)).child(icon(Icon::Pin, ty::BODY, t.tertiary))
    } else {
        heading.child(small(t).child("following"))
    }
}
