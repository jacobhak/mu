//! Parsed markdown in the HIG text styles: headings, paragraphs with inline styles, lists, code blocks, quotes,
//! rules and tables. The request dock's plan review calls `render` too, so nothing here assumes the transcript's
//! width.
use super::{card, mono, prose, separator, small, text};
use crate::data::{Align, Md, Span, SpanStyle, Table};
use crate::theme::{MONO, SANS, Theme, metrics, ty};
use gpui::prelude::*;
use gpui::{AnyElement, Hsla, StrikethroughStyle, StyledText, TextRun, UnderlineStyle, div, font, px};

/// The width of a list's marker column: three characters of body text, enough for `10.`.
const MARKER_CH: f32 = 3.0;

pub fn render(t: &Theme, blocks: &[Md]) -> AnyElement {
    let mut col = prose(t).flex().flex_col().w_full().min_w_0();
    for (i, b) in blocks.iter().enumerate() {
        let el = match b {
            Md::Heading(level, s) => heading(t, *level, *s).into_any_element(),
            Md::Para(spans) => para(t, spans).into_any_element(),
            Md::List { ordered, items } => list(t, *ordered, items).into_any_element(),
            Md::Code { lang, lines } => code(t, *lang, lines).into_any_element(),
            Md::Quote(spans) => quote(t, spans).into_any_element(),
            Md::Rule => separator(t).into_any_element(),
            Md::Table(table) => table_block(t, table).into_any_element(),
        };
        let top = if i == 0 { 0.0 } else { metrics::STACK };
        col = col.child(div().flex_none().mt(px(top)).child(el));
    }
    col.into_any_element()
}

fn heading(t: &Theme, level: u8, s: &'static str) -> impl IntoElement {
    // Level 1 and 2 are emphasized; deeper levels keep the Headline's own bold.
    let (style, weight) = match level {
        1 => (ty::TITLE2, ty::TITLE2.emphasized),
        2 => (ty::TITLE3, ty::TITLE3.emphasized),
        _ => (ty::HEADLINE, ty::HEADLINE.weight),
    };
    text(t, style).text_color(t.text).font_weight(weight).child(s)
}

fn para(t: &Theme, spans: &[Span]) -> impl IntoElement {
    div().child(inline(t, spans, Tone::Body))
}

/// How a run of text sits in its block: a quote's text is secondary, a table header's is emphasized, and the
/// rest is the body's.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    Body,
    Quote,
    Head,
}

/// One wrapping paragraph: the spans are runs of a single `StyledText`.
fn inline(t: &Theme, spans: &[Span], tone: Tone) -> StyledText {
    let mut plain = String::new();
    let mut runs = Vec::new();
    let base = if tone == Tone::Quote { t.secondary } else { t.text };
    for s in spans {
        if s.text.is_empty() {
            continue;
        }
        plain.push_str(s.text);
        let mut f = font(SANS);
        let mut color = base;
        let mut weight = if tone == Tone::Head { ty::BODY.emphasized } else { ty::BODY.weight };
        let mut underline = None;
        let mut strikethrough = None;
        match s.style {
            SpanStyle::Plain => {}
            SpanStyle::Code => f = font(MONO),
            SpanStyle::Bold => weight = ty::BODY.emphasized,
            SpanStyle::Italic => f = f.italic(),
            SpanStyle::Strike => {
                strikethrough = Some(StrikethroughStyle { thickness: px(metrics::DIVIDER), color: Some(color) });
            }
            SpanStyle::Link => {
                color = t.accent;
                underline =
                    Some(UnderlineStyle { thickness: px(metrics::DIVIDER), color: Some(t.accent), wavy: false });
            }
        }
        f.weight = weight;
        runs.push(TextRun { len: s.text.len(), font: f, color, background_color: None, underline, strikethrough });
    }
    if plain.is_empty() {
        return StyledText::new(" ");
    }
    StyledText::new(plain).with_runs(runs)
}

/// A quote: a hairline down its left edge, the text in the secondary tone.
fn quote(t: &Theme, spans: &[Span]) -> impl IntoElement {
    div()
        .flex()
        .w_full()
        .min_w_0()
        .gap(px(metrics::GRID))
        .child(div().flex_none().w(px(metrics::DIVIDER)).bg(t.separator))
        .child(div().flex_1().min_w_0().child(inline(t, spans, Tone::Quote)))
}

/// A table: a hairline under the header and between rows, each cell aligned as its column says.
fn table_block(t: &Theme, tb: &Table) -> impl IntoElement {
    let row = |cells: &[Vec<Span>], tone: Tone| {
        let mut r = div().flex().w_full().min_w_0().gap(px(metrics::COLUMN)).py(px(metrics::GRID));
        for (i, cell) in cells.iter().enumerate() {
            let mut c = div().flex_1().min_w_0();
            c = match tb.aligns.get(i).copied().unwrap_or(Align::Left) {
                Align::Left => c,
                Align::Center => c.text_center(),
                Align::Right => c.text_right(),
            };
            r = r.child(c.child(inline(t, cell, tone)));
        }
        r
    };
    let mut col = prose(t).flex().flex_col().w_full().min_w_0().child(row(tb.head.as_slice(), Tone::Head));
    for r in &tb.rows {
        col = col.child(separator(t)).child(row(r.as_slice(), Tone::Body));
    }
    col
}

fn list(t: &Theme, ordered: bool, items: &[Vec<Span>]) -> impl IntoElement {
    let mut col = div().flex().flex_col().gap(px(metrics::GRID)).w_full().min_w_0();
    for (i, item) in items.iter().enumerate() {
        let marker = if ordered { format!("{}.", i + 1) } else { "•".to_string() };
        col = col.child(
            div()
                .flex()
                .items_start()
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .justify_end()
                        .w(px(ty::BODY.size * MARKER_CH))
                        .pr(px(metrics::GRID))
                        .text_color(t.secondary)
                        .child(marker),
                )
                .child(div().flex_1().min_w_0().child(inline(t, item, Tone::Body))),
        );
    }
    col
}

/// A code block: a card with the language in tertiary small text above the code.
fn code(t: &Theme, lang: &'static str, lines: &[&'static str]) -> impl IntoElement {
    let mut body = mono(t).flex().flex_col();
    for l in lines {
        body = body.child(div().flex_none().truncate().child(highlight(t, l)));
    }
    let mut out = card(t).w_full().min_w_0().overflow_hidden().gap(px(metrics::GRID)).p(px(metrics::PAD));
    if !lang.is_empty() {
        out = out.child(small(t).text_color(t.tertiary).child(lang));
    }
    out.child(body)
}

const KEYWORDS: &[&str] = &[
    "fn", "let", "mut", "if", "else", "match", "for", "while", "loop", "return", "use", "pub", "struct", "enum",
    "impl", "trait", "mod", "const", "static", "async", "await", "self", "Self", "true", "false", "None", "Some",
    "def", "class", "import", "from", "function", "var", "in", "as", "where", "type",
];

/// A cheap line tokenizer: comments, strings, numbers and keywords; everything else is plain.
fn highlight(t: &Theme, line: &str) -> StyledText {
    if line.is_empty() {
        return StyledText::new(" ");
    }
    let colour_of = |c: Hsla, len: usize| TextRun {
        len,
        font: font(MONO),
        color: c,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let trimmed = line.trim_start();
    if trimmed.starts_with("//") || trimmed.starts_with('#') {
        // Comments are italic in the TUI's highlighter.
        let mut run = colour_of(t.syn_comment, line.len());
        run.font = font(MONO).italic();
        return StyledText::new(line.to_string()).with_runs(vec![run]);
    }
    let mut runs: Vec<TextRun> = Vec::new();
    let mut push = |c: Hsla, len: usize| match runs.last_mut() {
        Some(r) if r.color == c => r.len += len,
        _ => runs.push(colour_of(c, len)),
    };
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let ch = line[i..].chars().next().unwrap_or(' ');
        let start = i;
        if ch == '"' {
            i += 1;
            while i < bytes.len() && bytes[i] != b'"' {
                i += 1;
            }
            i = (i + 1).min(bytes.len());
            push(t.syn_string, i - start);
        } else if ch.is_ascii_alphanumeric() || ch == '_' {
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &line[start..i];
            let c = if KEYWORDS.contains(&word) {
                t.syn_keyword
            } else if word.bytes().next().is_some_and(|b| b.is_ascii_digit()) {
                t.syn_number
            } else {
                t.text
            };
            push(c, i - start);
        } else {
            i += ch.len_utf8();
            push(t.text, i - start);
        }
    }
    StyledText::new(line.to_string()).with_runs(runs)
}
