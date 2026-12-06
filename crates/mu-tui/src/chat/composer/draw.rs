//! Drawing the composer: the rule, the soft-wrapped input behind the prompt, the ghost text and the menu.

use crossterm::style::ContentStyle;
use unicode_width::UnicodeWidthChar;

use super::Composer;
use crate::text::line::{self, Line, plain, span};
use crate::theme::{self, Role};
use crate::widgets::editor;

const PROMPT: &str = "μ ❯ ";
const INDENT: &str = "    ";
/// Display width of `PROMPT` and `INDENT`.
pub(super) const PREFIX_W: usize = 4;
const MENU_ROWS: usize = 8;
/// Blank cells left of the prompt.
pub(super) const PAD: usize = 1;

/// The `mu` composer: a blank line, then the soft-wrapped input behind a `μ ❯` prompt; cursor `(row, col)` inside it.
/// An empty buffer shows a placeholder.
pub fn render(c: &Composer, width: usize) -> (Vec<Line>, (usize, usize)) {
    render_hinted(c, width, "type here…")
}

/// `render` with the placeholder an empty buffer shows.
pub fn render_hinted(c: &Composer, width: usize, hint: &str) -> (Vec<Line>, (usize, usize)) {
    let avail = width.saturating_sub(PAD + PREFIX_W).max(1);
    let (rows, cursor) = editor::wrap(&c.shown(), avail);
    let pad = " ".repeat(PAD);
    let accent = theme::get().fg(Role::Accent);
    let mut body: Vec<Line> = rows
        .iter()
        .enumerate()
        .map(|(i, t)| {
            if i == 0 {
                vec![
                    span(format!("{pad}{}", PROMPT.trim_end()), accent),
                    span(format!(" {t}"), ContentStyle::default()),
                ]
            } else {
                plain(format!("{pad}{INDENT}{t}"))
            }
        })
        .collect();
    let faint = theme::get().fg(Role::Faint);
    if let Some(g) = c.ghost.as_deref().filter(|_| !c.is_empty()) {
        let mut left = avail.saturating_sub(cursor.1);
        let mut shown = String::new();
        for ch in g.chars() {
            let w = ch.width().unwrap_or(0);
            if w > left {
                break;
            }
            left -= w;
            shown.push(ch);
        }
        if let Some(row) = body.get_mut(cursor.0).filter(|_| !shown.is_empty()) {
            row.push(span(shown, faint));
        }
    }
    if c.is_empty() {
        body[0] = vec![
            span(format!("{pad}{}", PROMPT.trim_end()), accent),
            span(" ", ContentStyle::default()),
            span(hint, theme::get().fg(Role::Faint)),
        ];
    }
    if let Some(m) = &c.menu {
        let n = m.items.len();
        let start = m.sel.saturating_sub(MENU_ROWS - 1).min(n.saturating_sub(MENU_ROWS));
        for i in start..n.min(start + MENU_ROWS) {
            let (head, desc) = match &m.arg {
                Some(_) => (format!("{pad}  {}", m.items[i]), &m.descs[i]),
                None => (format!("{pad}  /{}", m.items[i]), &m.descs[i]),
            };
            let mut row: Line = vec![span(head, ContentStyle::default())];
            if !desc.is_empty() {
                row.push(span(format!("  {desc}"), theme::get().fg(Role::Faint)));
            }
            row = line::truncate(&row, width);
            if i == m.sel {
                row = line::fill(&row, width, theme::get().color(Role::Selected));
            }
            body.push(row);
        }
    }
    let mut out = Vec::with_capacity(body.len() + 1);
    out.push(vec![span("─".repeat(width), theme::get().fg(Role::LineFaint))]);
    out.extend(body);
    (out, (cursor.0 + 1, cursor.1 + PAD + PREFIX_W))
}
