//! Drawing for mu-front's `Editor`: the text wrapped to a width, and the cursor within it.

use std::borrow::Cow;

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::keymap::Keymap;
use crate::term::input::key_of;
use crate::text::line::{self, Line, plain};
use crossterm::event::KeyEvent;
use mu_base::text::grapheme_width;
pub use mu_front::editor::{Edit, Editor, normalize_paste};

/// Applies a terminal key to `e`; a key with no neutral form is not an editing key.
pub fn edit_key(e: &mut Editor, key: &KeyEvent, multiline: bool, km: &Keymap) -> Edit {
    key_of(key).map_or(Edit::Unhandled, |k| e.key(&k, multiline, km))
}

/// The text as drawn: a masked buffer shows one `•` per char, so columns stay char indices.
fn drawn(e: &Editor) -> Cow<'_, [String]> {
    if !e.masked {
        return Cow::Borrowed(&e.lines);
    }
    Cow::Owned(e.lines.iter().map(|l| "•".repeat(l.chars().count())).collect())
}

/// The text wrapped to `avail` columns, and the cursor (row, col) among the rows. A cursor past
/// a full row takes a row of its own, so it always has a cell.
pub fn wrap(e: &Editor, avail: usize) -> (Vec<String>, (usize, usize)) {
    let avail = avail.max(1);
    let mut rows: Vec<String> = Vec::new();
    let mut cursor = (0, 0);
    let lines = drawn(e);
    for (r, text) in lines.iter().enumerate() {
        let start = rows.len();
        let lay = line::layout(&plain(text.as_str()), avail);
        let mut wrapped: Vec<String> = lay.rows.iter().map(line::line_text).collect();
        if r == e.row {
            cursor = lay.locate_char(e.col);
            if e.col >= lay.chars && cursor.1 >= avail {
                wrapped.push(String::new());
                cursor = (cursor.0 + 1, 0);
            }
            cursor.0 += start;
        }
        rows.extend(wrapped);
    }
    (rows, cursor)
}

/// The text as rows: `first` on the first row, the same width indented under it on the rest.
/// Wrapped to `width`, and scrolled so the cursor sits in the `max_rows` shown (at least one).
/// Returns the rows and the cursor within them.
pub fn view(e: &Editor, first: &str, width: usize, max_rows: usize) -> (Vec<Line>, (usize, usize)) {
    let pw = UnicodeWidthStr::width(first).min(width.saturating_sub(1));
    let (rows, cur) = wrap(e, width.saturating_sub(pw).max(1));
    let max = max_rows.max(1);
    let start = cur.0.saturating_sub(max - 1).min(rows.len().saturating_sub(max));
    let end = (start + max).min(rows.len());
    let indent = " ".repeat(pw);
    let out = rows[start..end]
        .iter()
        .enumerate()
        .map(|(i, t)| plain(format!("{}{t}", if start + i == 0 { first } else { indent.as_str() })))
        .collect();
    (out, (cur.0 - start, (pw + cur.1).min(width.saturating_sub(1))))
}

/// The first line as one row after `first`, scrolled sideways so the cursor stays in view.
/// For single-line fields: only the first line is shown.
pub fn view_line(e: &Editor, first: &str, width: usize) -> (Line, usize) {
    let pw = UnicodeWidthStr::width(first).min(width.saturating_sub(1));
    let avail = width.saturating_sub(pw).max(1);
    let lines = drawn(e);
    let text = lines[0].as_str();
    let cur = line::layout(&plain(text), usize::MAX).locate_char(e.col).1;
    let scroll_from = (cur + 1).saturating_sub(avail);
    let mut disp = 0;
    let mut base = None;
    let mut shown = String::new();
    let mut used = 0;
    for g in text.graphemes(true) {
        let w = grapheme_width(g);
        if disp < scroll_from {
            disp += w;
            continue;
        }
        if used + w > avail {
            break;
        }
        base.get_or_insert(disp);
        shown.push_str(g);
        used += w;
        disp += w;
    }
    let base = base.unwrap_or(scroll_from);
    (plain(format!("{first}{shown}")), pw + (cur - base).min(avail - 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_front::keys::{Key, KeyCode, Mods};

    fn at(text: &str) -> Editor {
        Editor::from_text(text)
    }

    fn left(e: &mut Editor) {
        e.key(&Key::new(KeyCode::Left, Mods::NONE), true, &Keymap::defaults());
    }

    #[test]
    fn wrap_places_the_cursor_after_wide_characters() {
        let e = at("ab字字");
        let (rows, cur) = wrap(&e, 3);
        assert_eq!(rows, ["ab", "字", "字"]);
        assert_eq!(cur, (2, 2), "the cursor is after the last wide char");
        let (rows, cur) = wrap(&e, 1);
        assert_eq!(rows, ["a", "b", "字", "字", ""]);
        assert_eq!(cur, (4, 0), "a cursor past a full row takes a row; a wide char alone at width 1");
    }

    #[test]
    fn wrap_gives_a_cursor_past_a_full_row_its_own_row() {
        let e = at("abcd");
        assert_eq!(wrap(&e, 4), (vec!["abcd".to_string(), String::new()], (1, 0)));
        let mut e = at("abcd");
        left(&mut e);
        assert_eq!(wrap(&e, 4).1, (0, 3));
    }

    #[test]
    fn wrap_at_one_and_two_columns_never_loses_the_cursor() {
        for width in [1, 2] {
            for text in ["", "a", "ab", "字", "a字b字", "e\u{301}e\u{301}"] {
                let mut e = at(text);
                for _ in 0..=text.chars().count() {
                    let (rows, cur) = wrap(&e, width);
                    assert!(cur.0 < rows.len(), "width {width} text {text:?} cursor {cur:?} rows {rows:?}");
                    left(&mut e);
                }
            }
        }
    }

    #[test]
    fn view_wraps_under_the_prompt_and_scrolls_to_the_cursor() {
        let mut e = at("abcdefghijklmnop");
        let (lines, cur) = view(&e, "› ", 8, 10);
        let t: Vec<String> = lines.iter().map(line::line_text).collect();
        assert_eq!(t, ["› abcdef", "  ghijkl", "  mnop"]);
        assert_eq!(cur, (2, 6));
        let (lines, cur) = view(&e, "› ", 8, 2);
        let t: Vec<String> = lines.iter().map(line::line_text).collect();
        assert_eq!(t, ["  ghijkl", "  mnop"], "the cursor's row stays in the window");
        assert_eq!(cur, (1, 6));
        e.key(&Key::new(KeyCode::Home, Mods::NONE), true, &Keymap::defaults());
        let (lines, cur) = view(&e, "› ", 8, 2);
        assert_eq!(line::line_text(&lines[0]), "› abcdef", "scrolling back up shows the top");
        assert_eq!(cur, (0, 2));
    }

    #[test]
    fn view_line_scrolls_sideways_to_keep_the_cursor() {
        let mut e = at("0123456789");
        let (line, col) = view_line(&e, "› ", 6);
        assert_eq!(line::line_text(&line), "› 789", "the cursor at the end sits on the last column");
        assert_eq!(col, 5);
        e.key(&Key::new(KeyCode::Home, Mods::NONE), true, &Keymap::defaults());
        let (line, col) = view_line(&e, "› ", 6);
        assert_eq!(line::line_text(&line), "› 0123");
        assert_eq!(col, 2);
        let e = at("字字字字");
        let (line, col) = view_line(&e, "› ", 6);
        assert!(col < 6 && line::line_width(&line) <= 6, "{col} {:?}", line::line_text(&line));
    }

    #[test]
    fn masked_buffer_draws_bullets_and_keeps_the_text() {
        let mut e = at("sk-ant-123");
        e.masked = true;
        let (rows, cur) = wrap(&e, 40);
        assert_eq!(rows, ["•".repeat(10)], "one bullet per char");
        assert_eq!(cur, (0, 10));
        let (line, col) = view_line(&e, "› ", 40);
        assert_eq!(line::line_text(&line), format!("› {}", "•".repeat(10)));
        assert_eq!(col, 12);
        assert_eq!(e.text(), "sk-ant-123", "the buffer keeps the text");
    }
}
