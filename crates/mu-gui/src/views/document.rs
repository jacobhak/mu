//! A document open in a tile of its own (gui-wireframes 3c): the review's document, read here as real markdown, with the
//! session it belongs to in its header, as the review view has. Deciding stays in the session's dock, which keeps the
//! actions.
use super::plan::{Scope, heading};
use super::{ViewCtx, dim, markdown, meta, separator};
use crate::theme::metrics;
use gpui::prelude::*;
use gpui::{AnyElement, Div, Stateful, div, px};
use mu_front::review::Review;
use mu_front::text::markdown::Markdown;

/// A document: its kind (the review's header, e.g. "Plan review"), its title and its markdown.
pub struct Doc {
    pub kind: String,
    pub title: String,
    pub body: Markdown,
}

impl Doc {
    /// The document of a pending review, as the dock shows it.
    pub fn of_review(r: &Review) -> Doc {
        Doc { kind: r.header.clone(), title: r.title.clone(), body: Markdown::new(r.content()) }
    }
}

pub fn view(c: &ViewCtx, scope: &Scope, doc: &Doc) -> AnyElement {
    let t = c.t;
    let header = div()
        .flex()
        .flex_col()
        .gap(px(metrics::GRID))
        .p(px(metrics::PAD))
        .child(heading(t, &doc.kind, scope))
        .child(meta(t).truncate().child(doc.title.clone()));
    let root: Div = div().flex().flex_col().size_full().child(header).child(separator(t)).child(body(
        c,
        "document-scroll",
        &doc.body,
    ));
    dim(c, root).into_any_element()
}

/// A document's text, scrolling in the space below the header.
pub fn body(c: &ViewCtx, id: &'static str, md: &Markdown) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .px(px(metrics::PAD))
        .pb(px(metrics::PAD))
        .child(markdown::view(c.t, md, markdown::Style { linked: true, muted: false }))
}
