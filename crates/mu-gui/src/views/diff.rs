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
use std::collections::HashMap;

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

/// Lines revealed by a single expand-up or expand-down click in the PR diff reviewer.
pub(crate) const EXPAND_STEP: usize = 20;

/// Direction to expand hidden context lines around a hunk gap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExpandDir {
    Up,
    Down,
    All,
}

/// How many context lines have been revealed from each side of one hunk gap.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct GapExpansion {
    pub(crate) from_top: usize,
    pub(crate) from_bottom: usize,
}

impl GapExpansion {
    pub(crate) const ZERO: Self = Self { from_top: 0, from_bottom: 0 };
}

fn parse_decimal(s: &str) -> Option<usize> {
    if s.is_empty() {
        return None;
    }
    let mut n = 0usize;
    for b in s.bytes() {
        if !b.is_ascii_digit() {
            return None;
        }
        n = n.checked_mul(10)?.checked_add(usize::from(b - b'0'))?;
    }
    Some(n)
}

/// An expandable gap between, before, or after diff hunks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GapInfo {
    pub(crate) id: usize,
    pub(crate) header: Option<String>,
    /// Exact hidden line count when known, or `None` for the trailing gap before the file is fetched.
    pub(crate) hidden: Option<usize>,
    pub(crate) can_up: bool,
    pub(crate) can_down: bool,
}

#[derive(Debug)]
enum ReviewItem {
    Row { row: Row, address: diffview::Address, commentable: bool },
    Gap(GapInfo),
}

struct ParsedHunk {
    header: String,
    old_start: usize,
    old_count: usize,
    new_start: usize,
    new_count: usize,
    rows: Vec<(Row, diffview::Address)>,
}

impl ParsedHunk {
    fn old_end(&self) -> usize {
        if self.old_count > 0 { self.old_start + self.old_count - 1 } else { self.old_start }
    }

    fn new_end(&self) -> usize {
        if self.new_count > 0 { self.new_start + self.new_count - 1 } else { self.new_start }
    }
}

/// Parses `@@ -old_start[,old_count] +new_start[,new_count] @@ ...`.
fn parse_hunk_header(line: &str) -> Option<(usize, usize, usize, usize)> {
    let mut parts = line.split_whitespace().skip(1);
    let range = |s: Option<&str>, sign: char| -> Option<(usize, usize)> {
        let rest = s?.strip_prefix(sign)?;
        match rest.split_once(',') {
            Some((start, count)) => Some((parse_decimal(start)?, parse_decimal(count)?)),
            None => Some((parse_decimal(rest)?, 1)),
        }
    };
    let (old_start, old_count) = range(parts.next(), '-')?;
    let (new_start, new_count) = range(parts.next(), '+')?;
    Some((old_start, old_count, new_start, new_count))
}

fn highlight_file_lines(file_lines: &[String], lang: &str) -> Vec<Vec<Piece>> {
    if !lang.is_empty() && !file_lines.is_empty() {
        let mut joined = String::new();
        for l in file_lines {
            joined.push_str(l);
            joined.push('\n');
        }
        if let Some(lines) = markdown::syntax().highlight(&joined, lang)
            && lines.len() == file_lines.len()
        {
            return lines.iter().map(|l| pieces(l)).collect();
        }
    }
    file_lines.iter().map(|l| vec![Piece { text: l.clone(), role: None, changed: false }]).collect()
}

fn context_item(highlighted: &[Vec<Piece>], new_line: usize, old_offset: isize) -> Option<ReviewItem> {
    let code = highlighted.get(new_line.checked_sub(1)?)?;
    let old_line = new_line.checked_add_signed(old_offset)?;
    let address = diffview::Address { left: Some(old_line), right: Some(new_line) };
    let code = code.iter().map(|p| Piece { text: p.text.clone(), role: p.role, changed: p.changed }).collect();
    Some(ReviewItem::Row {
        row: Row::Code { kind: Kind::Context, gutter: String::new(), code },
        address,
        commentable: false,
    })
}

pub(crate) struct ReviewRows {
    items: Vec<ReviewItem>,
    width: usize,
}

impl ReviewRows {
    pub(crate) fn build(
        patch: &str,
        path: &str,
        file_lines: Option<&[String]>,
        expansions: &HashMap<usize, GapExpansion>,
        allow_trailing: bool,
    ) -> Self {
        let lang = path.rsplit_once('.').map_or("", |(_, ext)| ext);
        let cx = LayoutCx::new(0, markdown::syntax()).expanded(true);
        let raw: Vec<_> = diffview::review_rows(patch, lang, &cx)
            .into_iter()
            .map(|(line, at)| (row(&line), at))
            .filter(|(r, _)| !matches!(r, Row::Note(s) if is_file_header(s)))
            .collect();

        let mut prefix: Vec<(Row, diffview::Address)> = Vec::new();
        let mut hunks: Vec<ParsedHunk> = Vec::new();
        for (r, at) in raw {
            if let Row::Note(ref s) = r
                && s.starts_with("@@")
                && let Some((old_start, old_count, new_start, new_count)) = parse_hunk_header(s)
            {
                hunks.push(ParsedHunk {
                    header: s.clone(),
                    old_start,
                    old_count,
                    new_start,
                    new_count,
                    rows: Vec::new(),
                });
                continue;
            }
            if let Some(hunk) = hunks.last_mut() {
                hunk.rows.push((r, at));
            } else {
                prefix.push((r, at));
            }
        }

        let mut items: Vec<ReviewItem> = prefix
            .into_iter()
            .map(|(r, at)| ReviewItem::Row {
                commentable: at.left.is_some() || at.right.is_some(),
                row: r,
                address: at,
            })
            .collect();

        if !hunks.is_empty() {
            let highlighted = file_lines.map(|lines| highlight_file_lines(lines, lang));
            for (idx, hunk) in hunks.iter().enumerate() {
                if idx == 0 {
                    if hunk.new_start > 1 && hunk.old_start > 1 {
                        let hidden_total = hunk.new_start - 1;
                        let exp = expansions.get(&0).copied().unwrap_or(GapExpansion::ZERO);
                        let revealed = if highlighted.is_some() { exp.from_bottom.min(hidden_total) } else { 0 };
                        let remaining = hidden_total - revealed;
                        if remaining > 0 {
                            items.push(ReviewItem::Gap(GapInfo {
                                id: 0,
                                header: Some(hunk.header.clone()),
                                hidden: Some(remaining),
                                can_up: true,
                                can_down: false,
                            }));
                        }
                        if let Some(hl) = &highlighted {
                            let start = hunk.new_start - revealed;
                            for new_line in start..hunk.new_start {
                                if let Some(item) = context_item(hl, new_line, 0) {
                                    items.push(item);
                                }
                            }
                        }
                    } else {
                        items.push(ReviewItem::Row {
                            row: Row::Note(hunk.header.clone()),
                            address: diffview::Address::default(),
                            commentable: false,
                        });
                    }
                } else {
                    let prev = &hunks[idx - 1];
                    let prev_new_end = prev.new_end();
                    let hidden_total = hunk.new_start.saturating_sub(prev_new_end + 1);
                    let old_offset = hunk.old_start as isize - hunk.new_start as isize;
                    let exp = expansions.get(&idx).copied().unwrap_or(GapExpansion::ZERO);
                    if hidden_total == 0 {
                        items.push(ReviewItem::Row {
                            row: Row::Note(hunk.header.clone()),
                            address: diffview::Address::default(),
                            commentable: false,
                        });
                    } else if let Some(hl) = &highlighted
                        && exp.from_top.saturating_add(exp.from_bottom) >= hidden_total
                    {
                        for new_line in (prev_new_end + 1)..hunk.new_start {
                            if let Some(item) = context_item(hl, new_line, old_offset) {
                                items.push(item);
                            }
                        }
                    } else {
                        let top = if highlighted.is_some() { exp.from_top.min(hidden_total) } else { 0 };
                        let bottom = if highlighted.is_some() { exp.from_bottom.min(hidden_total - top) } else { 0 };
                        let remaining = hidden_total - top - bottom;
                        if let Some(hl) = &highlighted {
                            for new_line in (prev_new_end + 1)..=(prev_new_end + top) {
                                if let Some(item) = context_item(hl, new_line, old_offset) {
                                    items.push(item);
                                }
                            }
                        }
                        items.push(ReviewItem::Gap(GapInfo {
                            id: idx,
                            header: Some(hunk.header.clone()),
                            hidden: Some(remaining),
                            can_up: true,
                            can_down: true,
                        }));
                        if let Some(hl) = &highlighted {
                            for new_line in (hunk.new_start - bottom)..hunk.new_start {
                                if let Some(item) = context_item(hl, new_line, old_offset) {
                                    items.push(item);
                                }
                            }
                        }
                    }
                }
                for (r, at) in &hunk.rows {
                    let commentable = at.left.is_some() || at.right.is_some();
                    let cloned = match r {
                        Row::Note(s) => Row::Note(s.clone()),
                        Row::Code { kind, gutter, code } => Row::Code {
                            kind: *kind,
                            gutter: gutter.clone(),
                            code: code
                                .iter()
                                .map(|p| Piece { text: p.text.clone(), role: p.role, changed: p.changed })
                                .collect(),
                        },
                    };
                    items.push(ReviewItem::Row { row: cloned, address: *at, commentable });
                }
            }

            if allow_trailing
                && let Some(last) = hunks.last()
                && last.new_count > 0
            {
                let gap_id = hunks.len();
                let last_new_end = last.new_end();
                let last_old_end = last.old_end();
                let old_offset = last_old_end as isize - last_new_end as isize;
                let exp = expansions.get(&gap_id).copied().unwrap_or(GapExpansion::ZERO);
                match &highlighted {
                    None => {
                        items.push(ReviewItem::Gap(GapInfo {
                            id: gap_id,
                            header: None,
                            hidden: None,
                            can_up: false,
                            can_down: true,
                        }));
                    }
                    Some(hl) => {
                        let hidden_total = hl.len().saturating_sub(last_new_end);
                        let top = exp.from_top.min(hidden_total);
                        let remaining = hidden_total - top;
                        for new_line in (last_new_end + 1)..=(last_new_end + top) {
                            if let Some(item) = context_item(hl, new_line, old_offset) {
                                items.push(item);
                            }
                        }
                        if remaining > 0 {
                            items.push(ReviewItem::Gap(GapInfo {
                                id: gap_id,
                                header: None,
                                hidden: Some(remaining),
                                can_up: false,
                                can_down: true,
                            }));
                        }
                    }
                }
            }
        }

        let width = items
            .iter()
            .filter_map(|item| match item {
                ReviewItem::Row { address, .. } => Some([address.left, address.right]),
                ReviewItem::Gap(_) => None,
            })
            .flatten()
            .flatten()
            .max()
            .map_or(1, |n| n.to_string().len());
        Self { items, width }
    }

    pub(crate) fn addresses(&self) -> impl Iterator<Item = diffview::Address> + '_ {
        self.items.iter().map(|item| match item {
            ReviewItem::Row { address, .. } => *address,
            ReviewItem::Gap(_) => diffview::Address::default(),
        })
    }

    pub(crate) fn len(&self) -> usize {
        self.items.len()
    }

    pub(crate) fn address(&self, index: usize) -> Option<diffview::Address> {
        match self.items.get(index)? {
            ReviewItem::Row { address, .. } => Some(*address),
            ReviewItem::Gap(_) => Some(diffview::Address::default()),
        }
    }

    pub(crate) fn is_commentable(&self, index: usize) -> bool {
        matches!(self.items.get(index), Some(ReviewItem::Row { commentable: true, .. }))
    }

    pub(crate) fn gap(&self, index: usize) -> Option<&GapInfo> {
        match self.items.get(index)? {
            ReviewItem::Gap(info) => Some(info),
            ReviewItem::Row { .. } => None,
        }
    }

    pub(crate) fn render(&self, t: &Theme, index: usize, selected: bool, action: Option<AnyElement>) -> AnyElement {
        let key = press::item_id("review-row", index);
        let ReviewItem::Row { row: r, address: at, .. } = &self.items[index] else {
            return div().into_any_element();
        };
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
        let action_slot = div().flex().flex_none().items_center().justify_center().w(pt(22.0)).children(action);
        let gutter = div()
            .flex()
            .flex_none()
            .items_start()
            .child(action_slot)
            .child(number(at.left, if *kind == Kind::Del { t.err } else { t.tertiary }))
            .child(number(at.right, if *kind == Kind::Add { t.ok } else { t.tertiary }));
        code_row(t, *kind, gutter, code, selected).into_any_element()
    }
}

fn row_el(t: &Theme, _key: &ElementId, r: &Row, _at: usize) -> AnyElement {
    match r {
        Row::Note(s) if s.starts_with('…') => {
            small(t).text_color(t.tertiary).px(pt(metrics::PAD)).child(s.clone()).into_any_element()
        }
        Row::Note(s) => mono(t)
            .flex_none()
            .w_full()
            .min_w_0()
            .px(pt(metrics::GRID))
            .text_color(t.tertiary)
            .child(s.clone())
            .into_any_element(),
        Row::Code { kind, gutter, code } => {
            let gutter_fg = match kind {
                Kind::Add if gutter.starts_with('+') => t.ok,
                Kind::Del => t.err,
                _ => t.tertiary,
            };
            let gutter = div().flex_none().px(pt(metrics::GRID)).text_color(gutter_fg).child(gutter.clone());
            code_row(t, *kind, gutter, code, false).into_any_element()
        }
    }
}

fn code_row(t: &Theme, kind: Kind, gutter: Div, code: &[Piece], selected: bool) -> Div {
    let band = match kind {
        _ if selected => Some(t.selection),
        Kind::Add => Some(t.add_line),
        Kind::Del => Some(t.del_line),
        Kind::Context => None,
    };
    let span = if kind == Kind::Del { t.del_span } else { t.add_span };
    mono(t)
        .flex()
        .items_start()
        .flex_none()
        .w_full()
        .min_w_0()
        .when_some(band, |d, c| d.bg(c))
        .child(gutter)
        .child(div().flex_1().min_w_0().pr(pt(metrics::GRID)).child(code_text(t, code, span, selected)))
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

    #[test]
    fn review_rows_exposes_hunk_gaps_and_expands_up_down_all_and_trailing() {
        let patch =
            "@@ -5,2 +5,3 @@ fn a()\n line 5\n+added\n line 6\n@@ -12,2 +13,2 @@ fn b()\n line 12\n-old 13\n+new 13\n";
        let file: Vec<String> = (1..=18).map(|n| format!("file line {n}")).collect();

        let base = ReviewRows::build(patch, "a.rs", None, &HashMap::new(), true);
        let gaps: Vec<(usize, &GapInfo)> = (0..base.len()).filter_map(|i| base.gap(i).map(|g| (i, g))).collect();
        assert_eq!(gaps.len(), 3);
        assert_eq!((gaps[0].1.id, gaps[0].1.hidden, gaps[0].1.can_up, gaps[0].1.can_down), (0, Some(4), true, false));
        assert_eq!((gaps[1].1.id, gaps[1].1.hidden, gaps[1].1.can_up, gaps[1].1.can_down), (1, Some(5), true, true));
        assert_eq!((gaps[2].1.id, gaps[2].1.hidden, gaps[2].1.can_up, gaps[2].1.can_down), (2, None, false, true));

        let mut exp = HashMap::new();
        exp.insert(0, GapExpansion { from_top: 0, from_bottom: 2 });
        exp.insert(1, GapExpansion { from_top: 100, from_bottom: 0 });
        exp.insert(2, GapExpansion { from_top: 2, from_bottom: 0 });
        let expanded = ReviewRows::build(patch, "a.rs", Some(&file), &exp, true);

        let gaps: Vec<&GapInfo> = (0..expanded.len()).filter_map(|i| expanded.gap(i)).collect();
        assert_eq!(gaps.len(), 2);
        assert_eq!((gaps[0].id, gaps[0].hidden), (0, Some(2)));
        assert_eq!((gaps[1].id, gaps[1].hidden), (2, Some(2)));

        let top_ctx = (0..expanded.len())
            .find(|&i| expanded.address(i) == Some(diffview::Address { left: Some(3), right: Some(3) }))
            .expect("expanded top context line 3");
        assert!(!expanded.is_commentable(top_ctx));
        let mid_ctx = (0..expanded.len())
            .find(|&i| expanded.address(i) == Some(diffview::Address { left: Some(7), right: Some(8) }))
            .expect("expanded middle context line old=7 new=8");
        assert!(!expanded.is_commentable(mid_ctx));
        let hunk_added = (0..expanded.len())
            .find(|&i| expanded.address(i) == Some(diffview::Address { left: None, right: Some(6) }))
            .expect("hunk added line 6");
        assert!(expanded.is_commentable(hunk_added));
    }
}
