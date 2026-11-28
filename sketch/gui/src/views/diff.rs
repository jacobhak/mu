//! Diff lines with line numbers, whole-line added and removed bands, and a stronger band on the changed part of a
//! line. The review view draws the lines as they are; the transcript draws an edit as a foldable card whose lines
//! are units of the transcript cursor.
use super::reply::{self, Walk};
use super::{mono, small, ui};
use crate::data::{Diff, DiffKind, DiffLine, Fold};
use crate::theme::{MONO, Theme, metrics};
use gpui::prelude::*;
use gpui::{AnyElement, Div, Hsla, StyledText, TextRun, div, font, px};

/// The lines of one diff as a column (no header, no border: the caller frames it).
pub fn lines(t: &Theme, lines: &[DiffLine]) -> AnyElement {
    unit_lines(t, lines, &mut Walk::off()).into_any_element()
}

/// The lines as a column whose lines are units of the transcript cursor.
pub fn unit_lines(t: &Theme, lines: &[DiffLine], w: &mut Walk<'_>) -> Div {
    // All-added lines read as a listing: numbers only, no signs.
    let listing = !lines.is_empty() && lines.iter().all(|l| l.kind == DiffKind::Add);
    let width = lines.iter().filter_map(|l| l.no).map(|n| n.to_string().len()).max().unwrap_or(0);
    let at = w.take(lines.len());
    let mut col = mono(t).flex().flex_col().w_full().min_w_0();
    for (k, l) in lines.iter().enumerate() {
        col = col.child(reply::wrap(t, w.mark(at + k), row(t, l, listing, width)));
    }
    col
}

fn row(t: &Theme, l: &DiffLine, listing: bool, w: usize) -> Div {
    let (sign, band, span) = match l.kind {
        DiffKind::Context => (' ', None, t.add_span),
        DiffKind::Add => ('+', Some(t.add_line), t.add_span),
        DiffKind::Del => ('−', Some(t.del_line), t.del_span),
    };
    let n = l.no.map(|n| n.to_string()).unwrap_or_default();
    let changed = if l.kind == DiffKind::Context || listing { None } else { l.changed };
    let gutter = if listing { format!("{n:>w$} ") } else { format!("{sign}{n:>w$}") };
    mono(t)
        .flex()
        .flex_none()
        .w_full()
        .whitespace_nowrap()
        .when_some(band, |d, c| d.bg(c))
        .child(div().flex_none().px(px(metrics::GRID)).text_color(t.tertiary).child(gutter))
        .child(div().flex_1().min_w_0().truncate().child(text(t, l.text, changed, span)))
}

/// One edit as a card: a header (the lead slot, the file and its counts). Expanded, it shows its lines and a footer
/// for the lines not shown; folded, the header alone. `lead` is the header's leading slot (a chevron or the pencil).
pub fn block(t: &Theme, d: &Diff, lead: Div, w: &mut Walk<'_>) -> Div {
    let expanded = d.fold == Fold::Expanded;
    let at = w.take(1);
    let header = ui(t)
        .flex()
        .items_center()
        .gap(px(metrics::GRID))
        .px(px(metrics::PAD))
        .pt(px(metrics::PAD))
        .when(!expanded, |h| h.pb(px(metrics::PAD)))
        .child(lead)
        .child(mono(t).flex_1().min_w_0().truncate().child(d.file))
        .child(ui(t).flex_none().text_color(t.ok).child(format!("+{}", d.plus)))
        .child(ui(t).flex_none().text_color(t.err).child(format!("−{}", d.minus)));
    let mut out = super::card(t).w_full().min_w_0().overflow_hidden().child(reply::wrap(t, w.mark(at), header));
    if expanded {
        out = out.child(div().py(px(metrics::PAD)).child(unit_lines(t, &d.lines, w)));
        if d.more > 0 {
            out = out.child(
                small(t)
                    .text_color(t.tertiary)
                    .px(px(metrics::PAD))
                    .pb(px(metrics::PAD))
                    .child(format!("… {} more lines", d.more)),
            );
        }
    }
    out
}

/// The line's text, its changed char range on the stronger band.
fn text(t: &Theme, text: &'static str, changed: Option<(usize, usize)>, span: Hsla) -> StyledText {
    if text.is_empty() {
        return StyledText::new(" ");
    }
    let byte = |chars: usize| text.char_indices().nth(chars).map_or(text.len(), |(i, _)| i);
    let (a, b) = changed.map_or((0, 0), |(a, b)| (byte(a), byte(b.max(a))));
    let run = |len: usize, changed: bool| TextRun {
        len,
        font: font(MONO),
        color: t.text,
        background_color: changed.then_some(span),
        underline: None,
        strikethrough: None,
    };
    let mut runs = Vec::new();
    for (len, changed) in [(a, false), (b - a, true), (text.len() - b, false)] {
        if len > 0 {
            runs.push(run(len, changed));
        }
    }
    StyledText::new(text).with_runs(runs)
}
