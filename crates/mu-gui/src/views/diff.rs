//! A diff card: rows with a line-number gutter, whole-line add and delete bands and a stronger band on the changed
//! part of a line. The rows come from `mu_front::text::diffview`, so the counts and the cut-off are the terminal's.
use super::{card, memo, mono, separator, small, ui};
use super::{markdown, roles};
use crate::theme::{Theme, metrics, mono as mono_family};
use crate::ux::press;
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, Div, ElementId, Hsla, StyledText, TextRun, div, font};
use mu_front::layout::LayoutCx;
use mu_front::style::{Attrs, Role, Span};
use mu_front::text::diffview;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Context,
    Add,
    Del,
}

/// A row as the card draws it: a code row with its gutter, or a note (a file header, a hunk gap, the cut-off).
#[derive(Debug, PartialEq)]
enum Row {
    Code { kind: Kind, gutter: String, code: Vec<Piece> },
    Note(String),
}

/// A run of a code row: its syntax role, if any, and whether it is the changed part of its line.
#[derive(Debug, PartialEq)]
struct Piece {
    text: String,
    role: Option<Role>,
    changed: bool,
}

/// The lines of an edit's diff. `expanded`: every row, else the head the terminal shows, then "N more lines".
pub fn view(t: &Theme, key: ElementId, path: &str, lang: &str, diff: &str, expanded: bool) -> AnyElement {
    let parsed =
        DIFFS.with(|m| m.get(memo::key(&[&lang, &diff, &expanded]), diff.len(), || parse_rows(diff, lang, expanded)));
    let (rows, adds, dels) = (&parsed.0, parsed.1, parsed.2);
    let mut body = mono(t).flex().flex_col().w_full().min_w_0();
    for (i, r) in rows.iter().enumerate() {
        body = body.child(row_el(t, &key, r, i));
    }
    let header = ui(t)
        .flex()
        .items_center()
        .gap(pt(metrics::GRID))
        .px(pt(metrics::PAD))
        .py(pt(8.0))
        .child(press::truncated(
            press::child_id(key.clone(), "path"),
            mono(t).flex_1().child(path.to_string()),
            path.to_string(),
        ))
        .child(ui(t).flex_none().text_color(t.ok).child(format!("+{adds}")))
        .child(ui(t).flex_none().text_color(t.err).child(format!("−{dels}")));
    let mut out = card(t).w_full().min_w_0().overflow_hidden().child(header);
    if !rows.is_empty() {
        out = out.child(separator(t)).child(div().w_full().min_w_0().bg(t.well).py(pt(8.0)).child(body));
    }
    out.into_any_element()
}

thread_local! {
    static DIFFS: memo::Memo<(Vec<Row>, usize, usize)> = memo::Memo::default();
}

/// The rows of `diff` as the terminal lays them out (cut to its head unless `expanded`), and the added and removed
/// counts of the whole diff.
fn parse_rows(diff: &str, lang: &str, expanded: bool) -> (Vec<Row>, usize, usize) {
    // Rows do not wrap, so the width is not read.
    let cx = LayoutCx::new(0, markdown::syntax()).expanded(expanded);
    let (lines, adds, dels) = diffview::rows(diff, lang, &cx);
    // The card's header names the file, so the file headers are left out.
    let rows: Vec<Row> =
        lines.iter().map(|l| row(l)).filter(|r| !matches!(r, Row::Note(s) if is_file_header(s))).collect();
    (rows, adds, dels)
}

/// A row from the spans diffview lays out: `[gutter, "│", code…]` for a numbered row, `[number, code…]` for a
/// listing (a new file: numbers, no signs), and one faint span for a note.
fn row(spans: &[Span]) -> Row {
    match spans {
        [note] if note.fg == Some(Role::Faint) => Row::Note(note.text.clone()),
        [gutter, bar, code @ ..] if bar.fg == Some(Role::Line) && bar.text == "│" => {
            let kind = match gutter.fg {
                Some(Role::Added) => Kind::Add,
                Some(Role::Removed) => Kind::Del,
                _ => Kind::Context,
            };
            // The sign is one byte; the number is what follows it, padded as diffview pads it.
            let sign = match kind {
                Kind::Add => '+',
                Kind::Del => '−',
                Kind::Context => ' ',
            };
            // gate: allow(swallowed-error) a gutter of one character has no number to show: an empty string
            let number = gutter.text.get(1..).unwrap_or_default();
            Row::Code { kind, gutter: format!("{sign}{number}"), code: pieces(code) }
        }
        [gutter, code @ ..] if is_number(&gutter.text) => {
            Row::Code { kind: Kind::Add, gutter: gutter.text.clone(), code: pieces(code) }
        }
        _ => Row::Code { kind: Kind::Add, gutter: String::new(), code: pieces(spans) },
    }
}

fn is_file_header(s: &str) -> bool {
    s.starts_with("--- ") || s.starts_with("+++ ")
}

fn pieces(spans: &[Span]) -> Vec<Piece> {
    spans.iter().map(|s| Piece { text: s.text.clone(), role: s.fg, changed: s.attrs.has(Attrs::REVERSE) }).collect()
}

fn is_number(s: &str) -> bool {
    let t = s.trim();
    !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit())
}

pub(crate) struct ReviewRows {
    rows: Vec<(Row, diffview::Address)>,
    width: usize,
}

impl ReviewRows {
    pub(crate) fn new(patch: &str, path: &str) -> Self {
        let lang = path.rsplit_once('.').map_or("", |(_, ext)| ext);
        let cx = LayoutCx::new(0, markdown::syntax()).expanded(true);
        let rows: Vec<_> = diffview::review_rows(patch, lang, &cx)
            .into_iter()
            .map(|(line, at)| (row(&line), at))
            .filter(|(r, _)| !matches!(r, Row::Note(s) if is_file_header(s)))
            .collect();
        let width =
            rows.iter().flat_map(|(_, at)| [at.left, at.right]).flatten().max().map_or(1, |n| n.to_string().len());
        Self { rows, width }
    }

    pub(crate) fn addresses(&self) -> impl Iterator<Item = diffview::Address> + '_ {
        self.rows.iter().map(|(_, at)| *at)
    }

    pub(crate) fn len(&self) -> usize {
        self.rows.len()
    }

    pub(crate) fn address(&self, index: usize) -> Option<diffview::Address> {
        self.rows.get(index).map(|(_, address)| *address)
    }

    pub(crate) fn render(&self, t: &Theme, index: usize, selected: bool) -> AnyElement {
        let key = press::item_id("review-row", index);
        let (r, at) = &self.rows[index];
        let Row::Code { kind, code, .. } = r else { return row_el(t, &key, r, index) };
        let width = self.width;
        let number = |n: Option<usize>, fg| {
            let digits = n.map_or_else(String::new, |n| n.to_string());
            div()
                .flex_none()
                .w(pt(metrics::GRID * (width + 2) as f32))
                .px(pt(metrics::GRID))
                .text_right()
                .text_color(if selected { t.on_selection } else { fg })
                .child(digits)
        };
        let gutter = div()
            .flex()
            .flex_none()
            .child(number(at.left, if *kind == Kind::Del { t.err } else { t.tertiary }))
            .child(number(at.right, if *kind == Kind::Add { t.ok } else { t.tertiary }));
        code_row(t, &key, *kind, gutter, code, selected).into_any_element()
    }
}

fn row_el(t: &Theme, key: &ElementId, r: &Row, at: usize) -> AnyElement {
    match r {
        Row::Note(s) if s.starts_with('…') => {
            small(t).text_color(t.tertiary).px(pt(metrics::PAD)).child(s.clone()).into_any_element()
        }
        Row::Note(s) => {
            mono(t).flex_none().w_full().whitespace_nowrap().text_color(t.tertiary).child(s.clone()).into_any_element()
        }
        Row::Code { kind, gutter, code } => {
            let gutter_fg = match kind {
                Kind::Add if gutter.starts_with('+') => t.ok,
                Kind::Del => t.err,
                _ => t.tertiary,
            };
            let gutter = div().flex_none().px(pt(metrics::GRID)).text_color(gutter_fg).child(gutter.clone());
            code_row(t, &press::child_id(key.clone(), format!("code{at}")), *kind, gutter, code, false)
                .into_any_element()
        }
    }
}

fn code_row(t: &Theme, key: &ElementId, kind: Kind, gutter: Div, code: &[Piece], selected: bool) -> Div {
    let band = match kind {
        _ if selected => Some(t.selection),
        Kind::Add => Some(t.add_line),
        Kind::Del => Some(t.del_line),
        Kind::Context => None,
    };
    let span = if kind == Kind::Del { t.del_span } else { t.add_span };
    mono(t).flex().flex_none().w_full().whitespace_nowrap().when_some(band, |d, c| d.bg(c)).child(gutter).child(
        press::truncated(
            key.clone(),
            div().flex_1().child(code_text(t, code, span, selected)),
            code.iter().map(|p| p.text.as_str()).collect::<String>(),
        ),
    )
}

/// A code row's text: each piece in its syntax colour, the changed pieces on the stronger band.
fn code_text(t: &Theme, code: &[Piece], span: Hsla, selected: bool) -> StyledText {
    let s: String = code.iter().map(|p| p.text.as_str()).collect();
    if s.is_empty() {
        return StyledText::new(" ");
    }
    let runs = code
        .iter()
        .filter(|p| !p.text.is_empty())
        .map(|p| TextRun {
            len: p.text.len(),
            font: font(mono_family()),
            color: if selected {
                t.on_selection
            } else if p.changed {
                t.text
            } else {
                hue(t, p.role)
            },
            background_color: (p.changed && !selected).then_some(span),
            underline: None,
            strikethrough: None,
        })
        .collect();
    StyledText::new(s).with_runs(runs)
}

/// A piece's colour, as the terminal draws it: a context row's syntax hue, an added or removed row's green or red,
/// and the text colour for a piece with no role.
fn hue(t: &Theme, role: Option<Role>) -> Hsla {
    role.map_or(t.text, |r| roles::color(t, r))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folded_diff_keeps_the_head_and_counts_every_row() {
        let mut diff = String::from("@@ -1,50 +1,60 @@\n");
        for i in 0..60 {
            diff.push_str(&format!("+line {i}\n"));
        }
        let (folded, adds, _) = parse_rows(&diff, "", false);
        assert_eq!(adds, 60);
        assert_eq!(folded.len(), 41);
        assert_eq!(folded.last(), Some(&Row::Note("… 20 more lines".into())));
        let (all, _, _) = parse_rows(&diff, "", true);
        assert_eq!(all.len(), 60);
    }

    #[test]
    fn a_new_file_reads_as_a_listing_without_signs() {
        let (rows, adds, dels) = parse_rows("@@ -0,0 +1,2 @@\n+fn a() {}\n+fn b() {}\n", "", true);
        assert_eq!((adds, dels), (2, 0));
        assert!(matches!(&rows[0], Row::Code { kind: Kind::Add, gutter, .. } if gutter == "1 "), "{rows:?}");
    }

    #[test]
    fn an_edit_has_signed_gutters_and_a_changed_part() {
        let diff = "@@ -371,1 +371,1 @@\n-        if old.who == hello.client && !hello.client.is_empty() {\n+        if old.who == hello.client || hello.take {\n";
        let (rows, adds, dels) = parse_rows(diff, "rust", true);
        assert_eq!((adds, dels), (1, 1));
        assert!(matches!(&rows[0], Row::Code { kind: Kind::Del, gutter, .. } if gutter.starts_with('−')), "{rows:?}");
        assert!(matches!(&rows[1], Row::Code { kind: Kind::Add, gutter, .. } if gutter.starts_with('+')), "{rows:?}");
        let changed = |r: &Row| matches!(r, Row::Code { code, .. } if code.iter().any(|p| p.changed));
        assert!(rows.iter().all(changed), "{rows:?}");
    }
}
