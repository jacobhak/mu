//! Syntax highlighting for the TUI: mu-front's highlighter with this process's cache, in the
//! active theme.

use crate::text::line::{Line, to_lines};
use crate::theme;
use mu_front::text::highlight::Syntax;
use std::sync::LazyLock;

static SYNTAX: LazyLock<Syntax> = LazyLock::new(Syntax::new);

pub fn syntax() -> &'static Syntax {
    &SYNTAX
}

pub fn highlight(code: &str, lang: &str) -> Option<Vec<Line>> {
    SYNTAX.highlight(code, lang).map(|l| to_lines(&l, theme::get()))
}
