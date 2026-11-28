//! The review view: the branch's diff by file. It follows `c.session`, or is locked to it when `c.pinned`
//! (the header then names the session and shows a pin).
use super::{Icon, ViewCtx, diff, dim, icon, meta, mono, row, separator, small, ui};
use crate::data::ReviewFile;
use crate::theme::{metrics, ty};
use gpui::prelude::*;
use gpui::{AnyElement, Div, div, px};

pub fn view(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    let r = &c.data.review;

    let heading = div()
        .flex()
        .items_center()
        .gap(px(metrics::GRID))
        .min_w_0()
        .child(ui(t).flex_none().font_weight(ty::BODY.emphasized).child("Review"));
    let heading = if c.pinned {
        heading.child(ui(t).min_w_0().truncate().child(c.s().title.to_string())).child(icon(
            Icon::Pin,
            ty::BODY,
            t.tertiary,
        ))
    } else {
        heading.child(small(t).child("following"))
    };

    let scope = meta(t)
        .flex()
        .items_center()
        .gap(px(metrics::GRID))
        .child(div().min_w_0().truncate().child(r.scope))
        .child(div().flex_none().text_color(t.ok).child(format!("+{}", r.plus)))
        .child(div().flex_none().text_color(t.err).child(format!("−{}", r.minus)));

    let header = div().flex().flex_col().gap(px(metrics::GRID)).p(px(metrics::PAD)).child(heading).child(scope);

    let mut body = div()
        .id(("review-scroll", c.session))
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .px(px(metrics::PAD))
        .pb(px(metrics::PAD));
    for f in &r.files {
        body = body.child(file(c, f).flex_none());
    }

    let root = div().flex().flex_col().size_full().child(header).child(separator(t)).child(body);
    dim(c, root).into_any_element()
}

/// A file row: a disclosure chevron, the path in mono and the counts trailing; its diff below when expanded.
fn file(c: &ViewCtx, f: &ReviewFile) -> Div {
    let t = c.t;
    let chevron = if f.expanded { Icon::ChevronDown } else { Icon::ChevronRight };
    let head = row(t, false, false)
        .child(icon(chevron, ty::BODY, t.tertiary))
        .child(mono(t).flex_1().min_w_0().truncate().child(f.path))
        .child(
            small(t)
                .flex()
                .items_center()
                .gap(px(metrics::GRID))
                .flex_none()
                .child(div().text_color(t.ok).child(format!("+{}", f.plus)))
                .child(div().text_color(t.err).child(format!("−{}", f.minus))),
        );
    let d = div().flex().flex_col().child(head);
    if f.expanded { d.child(div().min_w_0().overflow_hidden().child(diff::lines(t, &f.lines))) } else { d }
}
