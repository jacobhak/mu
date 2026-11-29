//! A diff card: rows with a line-number gutter, add and delete bands with the changed span marked, syntax hues.
//! Reads `mu_front::text::diffview` rows' source (`parse`), not its terminal layout.
use crate::theme::Theme;
use gpui::prelude::*;
use gpui::{AnyElement, div};

/// STUB (replaced by the markdown slice; the signature stays). `expanded`: every row, else the folded head.
pub fn view(t: &Theme, path: &str, lang: &str, diff: &str, expanded: bool) -> AnyElement {
    div()
        .text_color(t.text)
        .child(format!("{path} ({lang}): {} bytes of diff, expanded {expanded}", diff.len()))
        .into_any_element()
}
