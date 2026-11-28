//! Markdown to styled transcript lines in the active theme (mu-front lays them out).

pub use mu_front::text::markdown::{code_blocks, links, reference_defs, stable_prefix};

use crate::text::highlight::syntax;
use crate::text::line::{Line, to_lines};
use crate::theme::{self, Role};
use mu_front::layout::LayoutCx;
use mu_front::style::Attrs;

/// Renders `md` wrapped to `width` columns. Never ends with a blank line.
pub fn render(md: &str, width: usize) -> Vec<Line> {
    to_lines(&mu_front::text::markdown::render(md, &LayoutCx::new(width, syntax())), theme::get())
}

/// `render`, with markdown links and bare http(s) URLs outside code carrying hyperlinks: for the
/// assistant's text, not for tool output.
pub fn render_linked(md: &str, width: usize) -> Vec<Line> {
    to_lines(&mu_front::text::markdown::render_linked(md, &LayoutCx::new(width, syntax())), theme::get())
}

/// `text` word-wrapped to `width` columns in one style.
pub fn words(text: &str, fg: Option<Role>, attrs: Attrs, width: usize) -> Vec<Line> {
    to_lines(&mu_front::text::markdown::words(text, fg, attrs, width), theme::get())
}
