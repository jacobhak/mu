//! A markdown document as elements: the model's replies, thinking, a prompt, a document. Reads `Markdown.doc`'s
//! events (`mu_front::text::doc`) and lays them out natively, so text reflows with the tile's width.
use crate::theme::Theme;
use gpui::prelude::*;
use gpui::{AnyElement, div};
use mu_front::text::markdown::Markdown;

pub struct Style {
    /// Links and bare URLs are clickable.
    pub linked: bool,
    /// Thinking: secondary text.
    pub muted: bool,
}

/// STUB (replaced by the markdown slice; the signature stays).
pub fn view(t: &Theme, md: &Markdown, _style: Style) -> AnyElement {
    div().text_color(t.text).child(md.src.clone()).into_any_element()
}
