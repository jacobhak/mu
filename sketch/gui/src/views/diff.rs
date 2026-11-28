//! Diff lines with line numbers, whole-line added and removed bands, and a stronger band on the changed part of a
//! line; the review view and the transcript both call `lines`.
use super::{Icon, icon, mono, small, ui};
use crate::data::{Diff, DiffKind, DiffLine};
use crate::theme::{MONO, Theme, metrics, ty};
use gpui::prelude::*;
use gpui::{AnyElement, Hsla, StyledText, TextRun, div, font, px};

/// The lines of one diff as a column (no header, no border: the caller frames it).
pub fn lines(t: &Theme, lines: &[DiffLine]) -> AnyElement {
    // All-added lines read as a listing: numbers only, no signs.
    let listing = !lines.is_empty() && lines.iter().all(|l| l.kind == DiffKind::Add);
    let w = lines.iter().filter_map(|l| l.no).map(|n| n.to_string().len()).max().unwrap_or(0);
    let mut col = mono(t).flex().flex_col().w_full().min_w_0();
    for l in lines {
        col = col.child(row(t, l, listing, w));
    }
    col.into_any_element()
}

fn row(t: &Theme, l: &DiffLine, listing: bool, w: usize) -> impl IntoElement {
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

/// One edit as a card: a header (the file and its counts), the lines, and a footer for the lines not shown.
pub fn card(t: &Theme, d: &Diff) -> gpui::Div {
    let header = ui(t)
        .flex()
        .items_center()
        .gap(px(metrics::GRID))
        .px(px(metrics::PAD))
        .pt(px(metrics::PAD))
        .child(icon(Icon::Pencil, ty::BODY, t.secondary))
        .child(mono(t).flex_1().min_w_0().truncate().child(d.file))
        .child(ui(t).flex_none().text_color(t.ok).child(format!("+{}", d.plus)))
        .child(ui(t).flex_none().text_color(t.err).child(format!("−{}", d.minus)));
    let mut out = super::card(t)
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .child(header)
        .child(div().py(px(metrics::PAD)).child(lines(t, &d.lines)));
    if d.more > 0 {
        out = out.child(
            small(t)
                .text_color(t.tertiary)
                .px(px(metrics::PAD))
                .pb(px(metrics::PAD))
                .child(format!("… {} more lines", d.more)),
        );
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
