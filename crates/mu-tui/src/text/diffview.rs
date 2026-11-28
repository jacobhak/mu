//! Diff rows for edit and write cards, in the active theme (mu-front lays them out).

use crate::text::highlight::syntax;
use crate::text::line::{Line, to_lines};
use crate::theme;
use mu_front::layout::LayoutCx;

/// Card rows for `diff`, highlighted as `lang` (a name or file extension; empty for none), with the
/// added and removed line counts.
pub fn rows(diff: &str, lang: &str, expanded: bool) -> (Vec<Line>, usize, usize) {
    let cx = LayoutCx::new(0, syntax()).expanded(expanded);
    let (rows, adds, dels) = mu_front::text::diffview::rows(diff, lang, &cx);
    (to_lines(&rows, theme::get()), adds, dels)
}
