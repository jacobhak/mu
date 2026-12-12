//! A document open in a tile of its own: the review's document, read here as real markdown, with the
//! session it belongs to in its header, as the review view has. Deciding stays in the session's dock, which keeps the
//! actions.
use super::{ViewCtx, markdown};
use crate::theme::metrics;
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{Div, ScrollHandle, Stateful, div};
use mu_front::text::markdown::Markdown;

/// A document: its title and its markdown.
pub struct Doc {
    pub title: String,
    pub body: Markdown,
}

/// A document's text, scrolling in the space below the header.
pub fn body_with(c: &ViewCtx, id: &'static str, md: &Markdown, scroll: Option<&ScrollHandle>) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .when_some(scroll, |d, h| d.track_scroll(h))
        .px(pt(metrics::PAD))
        .pb(pt(metrics::PAD))
        .child(markdown::view(c.t, md, markdown::Style { linked: true, muted: false, refs: None }))
}
