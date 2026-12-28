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
#[derive(Clone, Debug, PartialEq)]
enum Row {
    Code { kind: Kind, gutter: String, code: Vec<Piece> },
    Note(String),
}

/// A run of a code row: its syntax role, if any, and whether it is the changed part of its line.
#[derive(Clone, Debug, PartialEq)]
struct Piece {
    text: String,
    role: Option<Role>,
    changed: bool,
}

/// The lines of an edit's diff. `expanded`: every row, else the head the terminal shows, then "N more lines".
pub fn view(t: &Theme, key: ElementId, path: &str, lang: &str, diff: &str, expanded: bool) -> AnyElement {
    selectable(t, key, path, lang, diff, expanded, None)
}

/// Span zero is the path; code rows exclude the line-number gutter.
pub fn selectable(
    t: &Theme,
    key: ElementId,
    path: &str,
    lang: &str,
    diff: &str,
    expanded: bool,
    select: Option<&markdown::TextSelect>,
) -> AnyElement {
    let parsed =
        DIFFS.with(|m| m.get(memo::key(&[&lang, &diff, &expanded]), diff.len(), || parse_rows(diff, lang, expanded)));
    let (rows, adds, dels) = (&parsed.0, parsed.1, parsed.2);
    let mut body = mono(t).flex().flex_col().w_full().min_w_0();
    let mut span = 0;
    for r in rows {
        span += u64::from(matches!(r, Row::Code { .. }));
        body = body.child(row_el(t, r, span, select));
    }
    let header = ui(t)
        .flex()
        .items_center()
        .gap(pt(metrics::GRID))
        .px(pt(metrics::PAD))
        .py(pt(8.0))
        .child(press::truncated(
            press::child_id(key.clone(), "path"),
            markdown::selectable_mono(t, 0, path, t.text, select).flex_1(),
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

fn collapse_whitespace_hunk(rows: Vec<(Row, diffview::Address)>) -> Vec<(Row, diffview::Address)> {
    let lines: Vec<(diffview::Change, String)> = rows
        .iter()
        .map(|(r, _)| match r {
            Row::Code { kind, code, .. } => {
                let change = match kind {
                    Kind::Del => diffview::Change::Removed,
                    Kind::Add => diffview::Change::Added,
                    Kind::Context => diffview::Change::Other,
                };
                (change, code.iter().map(|p| p.text.as_str()).collect())
            }
            Row::Note(_) => (diffview::Change::Other, String::new()),
        })
        .collect();
    diffview::hide_whitespace(&lines)
        .into_iter()
        .map(|u| match u {
            diffview::Unspaced::Row(i) => rows[i].clone(),
            diffview::Unspaced::Same { removed, added } => {
                let (mut row, at) = rows[added].clone();
                if let Row::Code { kind, code, .. } = &mut row {
                    *kind = Kind::Context;
                    code.iter_mut().for_each(|p| p.changed = false);
                }
                (row, diffview::Address { left: rows[removed].1.left, right: at.right })
            }
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SplitRow {
    Context(usize),
    Pair { left: Option<usize>, right: Option<usize> },
    Note(usize),
    Gap(usize),
}

impl SplitRow {
    pub(crate) fn primary_row(&self) -> usize {
        match *self {
            Self::Context(i) | Self::Note(i) | Self::Gap(i) => i,
            Self::Pair { right: Some(i), .. } | Self::Pair { left: Some(i), right: None } => i,
            Self::Pair { left: None, right: None } => 0,
        }
    }

    pub(crate) fn contains(&self, row: usize) -> bool {
        match *self {
            Self::Context(i) | Self::Note(i) | Self::Gap(i) => i == row,
            Self::Pair { left, right } => left == Some(row) || right == Some(row),
        }
    }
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
    pub(crate) fn from_file(path: &str, file_lines: &[String]) -> Self {
        let lang = path.rsplit_once('.').map_or("", |(_, ext)| ext);
        let highlighted = highlight_file_lines(file_lines, lang);
        let items: Vec<ReviewItem> = highlighted
            .into_iter()
            .enumerate()
            .map(|(i, code)| {
                let line = i + 1;
                ReviewItem::Row {
                    row: Row::Code { kind: Kind::Context, gutter: String::new(), code },
                    address: diffview::Address { left: Some(line), right: Some(line) },
                    commentable: false,
                }
            })
            .collect();
        let width = items.len().max(1).to_string().len();
        Self { items, width }
    }

    pub(crate) fn build(
        patch: &str,
        path: &str,
        file_lines: Option<&[String]>,
        expansions: &HashMap<usize, GapExpansion>,
        allow_trailing: bool,
        ignore_whitespace: bool,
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

        if ignore_whitespace {
            for hunk in &mut hunks {
                hunk.rows = collapse_whitespace_hunk(std::mem::take(&mut hunk.rows));
            }
        }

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

    pub(crate) fn code_text(&self, index: usize) -> Option<String> {
        let ReviewItem::Row { row: Row::Code { code, .. }, .. } = self.items.get(index)? else {
            return None;
        };
        let mut out = String::new();
        for p in code {
            out.push_str(&p.text);
        }
        Some(out)
    }

    pub(crate) fn split_rows(&self) -> Vec<SplitRow> {
        let mut out = Vec::with_capacity(self.items.len());
        let mut i = 0;
        while i < self.items.len() {
            match &self.items[i] {
                ReviewItem::Gap(_) => {
                    out.push(SplitRow::Gap(i));
                    i += 1;
                }
                ReviewItem::Row { row: Row::Note(_), .. } => {
                    out.push(SplitRow::Note(i));
                    i += 1;
                }
                ReviewItem::Row { row: Row::Code { kind: Kind::Context, .. }, .. } => {
                    out.push(SplitRow::Context(i));
                    i += 1;
                }
                ReviewItem::Row { row: Row::Code { kind: Kind::Del | Kind::Add, .. }, .. } => {
                    let del_start = i;
                    while i < self.items.len()
                        && matches!(self.items[i], ReviewItem::Row { row: Row::Code { kind: Kind::Del, .. }, .. })
                    {
                        i += 1;
                    }
                    let add_start = i;
                    while i < self.items.len()
                        && matches!(self.items[i], ReviewItem::Row { row: Row::Code { kind: Kind::Add, .. }, .. })
                    {
                        i += 1;
                    }
                    let dels = del_start..add_start;
                    let adds = add_start..i;
                    let count = dels.len().max(adds.len());
                    for k in 0..count {
                        let left = (k < dels.len()).then_some(del_start + k);
                        let right = (k < adds.len()).then_some(add_start + k);
                        out.push(SplitRow::Pair { left, right });
                    }
                }
            }
        }
        out
    }

    pub(crate) fn render(
        &self,
        t: &Theme,
        index: usize,
        selected: bool,
        matched: bool,
        action: Option<AnyElement>,
    ) -> AnyElement {
        let ReviewItem::Row { row: r, address: at, .. } = &self.items[index] else {
            return div().into_any_element();
        };
        let Row::Code { kind, code, .. } = r else { return row_el(t, r, 0, None) };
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
        let mut row = code_row(t, *kind, gutter, code, selected);
        if matched && !selected {
            row = row.bg(t.warn.opacity(0.14));
        }
        row.into_any_element()
    }

    pub(crate) fn render_split(
        &self,
        t: &Theme,
        split: &SplitRow,
        selected: impl Fn(usize) -> bool,
        matched: impl Fn(usize) -> bool,
        action: Option<AnyElement>,
    ) -> AnyElement {
        let width = self.width;
        let half = |idx: Option<usize>, is_left: bool, act: Option<AnyElement>| -> Div {
            let Some(i) = idx else {
                return div().flex().flex_1().min_w_0().bg(t.fill_faint);
            };
            let ReviewItem::Row { row: Row::Code { kind, code, .. }, address: at, .. } = &self.items[i] else {
                return div().flex().flex_1().min_w_0();
            };
            let sel = selected(i);
            let hit = matched(i);
            let num = if is_left { at.left } else { at.right };
            let fg = if *kind == Kind::Del {
                t.err
            } else if *kind == Kind::Add {
                t.ok
            } else {
                t.tertiary
            };
            let digits = num.map_or_else(String::new, |n| n.to_string());
            let gutter = div()
                .flex()
                .flex_none()
                .items_start()
                .child(div().flex().flex_none().items_center().justify_center().w(pt(20.0)).children(act))
                .child(
                    div()
                        .flex_none()
                        .w(pt(metrics::GRID * (width + 1) as f32))
                        .px(pt(metrics::GRID / 2.))
                        .text_right()
                        .text_color(if sel { t.on_selection } else { fg })
                        .child(digits),
                );
            let mut el = code_row(t, *kind, gutter, code, sel).flex_1().min_w_0();
            if hit && !sel {
                el = el.bg(t.warn.opacity(0.14));
            }
            el
        };
        match *split {
            SplitRow::Note(i) => {
                if let ReviewItem::Row { row: r, .. } = &self.items[i] {
                    row_el(t, r, 0, None)
                } else {
                    div().into_any_element()
                }
            }
            SplitRow::Gap(_) => div().into_any_element(),
            SplitRow::Context(i) => div()
                .flex()
                .w_full()
                .min_w_0()
                .child(half(Some(i), true, None))
                .child(div().flex_none().w(pt(metrics::DIVIDER)).bg(t.separator))
                .child(half(Some(i), false, action))
                .into_any_element(),
            SplitRow::Pair { left, right } => {
                let (left_act, right_act) = if right.is_some() { (None, action) } else { (action, None) };
                div()
                    .flex()
                    .w_full()
                    .min_w_0()
                    .child(half(left, true, left_act))
                    .child(div().flex_none().w(pt(metrics::DIVIDER)).bg(t.separator))
                    .child(half(right, false, right_act))
                    .into_any_element()
            }
        }
    }
}

/// Renders a review comment body, formatting any ` ```suggestion ` block as a mini diff preview.
pub(crate) fn render_comment_body(t: &Theme, body: &str) -> AnyElement {
    if !body.contains("```suggestion") {
        return small(t).text_color(t.label).child(body.to_string()).into_any_element();
    }
    let mut parts: Vec<AnyElement> = Vec::new();
    let mut rest = body;
    while let Some(start) = rest.find("```suggestion") {
        let before = rest[..start].trim();
        if !before.is_empty() {
            parts.push(small(t).text_color(t.label).child(before.to_string()).into_any_element());
        }
        let after_fence = &rest[start + "```suggestion".len()..];
        let after_nl =
            after_fence.strip_prefix('\n').or_else(|| after_fence.strip_prefix("\r\n")).unwrap_or(after_fence);
        if let Some(end) = after_nl.find("```") {
            let code = after_nl[..end].trim_end_matches('\n');
            let lines: Vec<AnyElement> = code
                .lines()
                .map(|line| {
                    mono(t)
                        .w_full()
                        .px(pt(metrics::GRID))
                        .bg(t.ok.opacity(0.12))
                        .text_color(t.label)
                        .child(format!("+ {line}"))
                        .into_any_element()
                })
                .collect();
            parts.push(
                div()
                    .flex()
                    .flex_col()
                    .rounded(pt(metrics::RADIUS))
                    .border_1()
                    .border_color(t.separator)
                    .overflow_hidden()
                    .child(
                        div()
                            .px(pt(metrics::GRID))
                            .py(pt(metrics::GRID / 2.))
                            .bg(t.fill_faint)
                            .child(small(t).text_color(t.secondary).child("Suggested change")),
                    )
                    .children(lines)
                    .into_any_element(),
            );
            rest = &after_nl[end + 3..];
        } else {
            parts.push(small(t).text_color(t.label).child(rest[start..].to_string()).into_any_element());
            rest = "";
            break;
        }
    }
    let tail = rest.trim();
    if !tail.is_empty() {
        parts.push(small(t).text_color(t.label).child(tail.to_string()).into_any_element());
    }
    div().flex().flex_col().gap(pt(metrics::GRID)).children(parts).into_any_element()
}

fn row_el(t: &Theme, r: &Row, span: u64, select: Option<&markdown::TextSelect>) -> AnyElement {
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
            let (text, runs) = code_runs(t, *kind, code, false);
            let cell = markdown::selectable_styled(t, code_cell(), span, &text, runs, select);
            banded_row(t, *kind, gutter, cell, false).into_any_element()
        }
    }
}

fn code_row(t: &Theme, kind: Kind, gutter: Div, code: &[Piece], selected: bool) -> Div {
    let (text, runs) = code_runs(t, kind, code, selected);
    banded_row(t, kind, gutter, code_cell().child(StyledText::new(text).with_runs(runs)), selected)
}

fn code_cell() -> Div {
    div().flex_1().min_w_0().pr(pt(metrics::GRID))
}

fn banded_row(t: &Theme, kind: Kind, gutter: Div, cell: Div, selected: bool) -> Div {
    let band = match kind {
        _ if selected => Some(t.selection),
        Kind::Add => Some(t.add_line),
        Kind::Del => Some(t.del_line),
        Kind::Context => None,
    };
    mono(t)
        .flex()
        .items_start()
        .flex_none()
        .w_full()
        .min_w_0()
        .when_some(band, |d, c| d.bg(c))
        .child(gutter)
        .child(cell)
}

/// A code row's text: each piece in its syntax colour, the changed pieces on the stronger band.
fn code_runs(t: &Theme, kind: Kind, code: &[Piece], selected: bool) -> (String, Vec<TextRun>) {
    let s: String = code.iter().map(|p| p.text.as_str()).collect();
    if s.is_empty() {
        let blank = TextRun {
            len: 1,
            font: font(mono_family()),
            color: if selected { t.on_selection } else { t.text },
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        return (" ".into(), vec![blank]);
    }
    let span = if kind == Kind::Del { t.del_span } else { t.add_span };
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
    (s, runs)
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
    fn a_code_rows_runs_cover_its_text_and_band_the_changed_part() {
        let t = Theme::build(0);
        let (rows, _, _) = parse_rows("@@ -1,2 +1,2 @@\n \n-let a = 1;\n+let a = 2;\n", "rust", true);
        let texts: Vec<String> = rows
            .iter()
            .filter_map(|r| match r {
                Row::Code { kind, code, .. } => {
                    let (text, runs) = code_runs(&t, *kind, code, false);
                    assert_eq!(runs.iter().map(|r| r.len).sum::<usize>(), text.len());
                    let banded = runs.iter().any(|r| r.background_color.is_some());
                    assert_eq!(banded, *kind != Kind::Context, "{text}");
                    Some(text)
                }
                Row::Note(_) => None,
            })
            .collect();
        assert_eq!(texts, [" ", "let a = 1;", "let a = 2;"]);
    }

    #[test]
    fn review_rows_exposes_hunk_gaps_and_expands_up_down_all_and_trailing() {
        let patch =
            "@@ -5,2 +5,3 @@ fn a()\n line 5\n+added\n line 6\n@@ -12,2 +13,2 @@ fn b()\n line 12\n-old 13\n+new 13\n";
        let file: Vec<String> = (1..=18).map(|n| format!("file line {n}")).collect();

        let base = ReviewRows::build(patch, "a.rs", None, &HashMap::new(), true, false);
        let gaps: Vec<(usize, &GapInfo)> = (0..base.len()).filter_map(|i| base.gap(i).map(|g| (i, g))).collect();
        assert_eq!(gaps.len(), 3);
        assert_eq!((gaps[0].1.id, gaps[0].1.hidden, gaps[0].1.can_up, gaps[0].1.can_down), (0, Some(4), true, false));
        assert_eq!((gaps[1].1.id, gaps[1].1.hidden, gaps[1].1.can_up, gaps[1].1.can_down), (1, Some(5), true, true));
        assert_eq!((gaps[2].1.id, gaps[2].1.hidden, gaps[2].1.can_up, gaps[2].1.can_down), (2, None, false, true));

        let mut exp = HashMap::new();
        exp.insert(0, GapExpansion { from_top: 0, from_bottom: 2 });
        exp.insert(1, GapExpansion { from_top: 100, from_bottom: 0 });
        exp.insert(2, GapExpansion { from_top: 2, from_bottom: 0 });
        let expanded = ReviewRows::build(patch, "a.rs", Some(&file), &exp, true, false);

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

    #[test]
    fn split_rows_ignore_whitespace_and_full_file_work() {
        let patch = "@@ -1,3 +1,3 @@\n keep\n-  let x = 1;\n+let x = 1;\n-old\n+new\n";
        let normal = ReviewRows::build(patch, "a.rs", None, &HashMap::new(), false, false);
        let split = normal.split_rows();
        assert!(split.iter().any(|r| matches!(r, SplitRow::Pair { left: Some(_), right: Some(_) })));
        let ws = ReviewRows::build(patch, "a.rs", None, &HashMap::new(), false, true);
        let ws_split = ws.split_rows();
        // Whitespace-only edit became context; only the real old->new edit remains paired.
        let pairs: Vec<_> = ws_split.iter().filter(|r| matches!(r, SplitRow::Pair { .. })).collect();
        assert_eq!(pairs.len(), 1);
        let full = ReviewRows::from_file("a.rs", &["fn main() {}".into(), "let a = 1;".into()]);
        assert_eq!(full.len(), 2);
        assert_eq!(full.code_text(0).as_deref(), Some("fn main() {}"));
        assert!(!full.is_commentable(0));
    }
}
