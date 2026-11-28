//! The transcript cursor (wireframes 2c). A unit is what the reply picker moves over: a sentence, a list item, a
//! heading, a table row or a code line. A block that is not text is one unit. Units are counted over the whole
//! transcript in order, so the cursor, a selection and the marks are plain indices (`TranscriptState`). A view takes
//! its units from a `Walk` as it draws, and `count` says how many each block takes, in the same order.
use super::{ViewCtx, composer, dim, markdown, shortcut, small, transcript, ui};
use crate::data::{Block, Body, Fold, TranscriptState};
use crate::theme::{Theme, metrics, ty};
use gpui::prelude::*;
use gpui::{AnyElement, Div, Hsla, div, px};
use std::ops::Range;

/// The TUI's cut for a read's or a search's output: this many lines, then "N more lines".
pub const TEXT_CUT: usize = 10;

/// How a unit shows: under the cursor or a selection (`selected`), marked (`marked`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mark {
    pub selected: bool,
    pub marked: bool,
}

/// Hands out unit indices as a view draws, and tells each unit how it shows. `off` marks nothing.
pub struct Walk<'a> {
    st: Option<&'a TranscriptState>,
    next: usize,
}

impl<'a> Walk<'a> {
    pub fn new(st: &'a TranscriptState) -> Self {
        Self { st: Some(st), next: 0 }
    }

    /// For a view with no cursor (a document in the request dock).
    pub fn off() -> Self {
        Self { st: None, next: 0 }
    }

    /// The first of `n` units an element holds; the walk moves past them.
    pub fn take(&mut self, n: usize) -> usize {
        let at = self.next;
        self.next += n;
        at
    }

    pub fn mark(&self, u: usize) -> Mark {
        let Some(st) = self.st else { return Mark::default() };
        let selected = match (st.cursor, st.anchor) {
            (Some(c), Some(a)) => (a.min(c)..=a.max(c)).contains(&u),
            (Some(c), None) => c == u,
            _ => false,
        };
        Mark { selected, marked: st.marks.contains(&u) }
    }
}

/// Sentence ranges of `s`: a `.`, `!` or `?` that ends the text or precedes whitespace ends one. The range leaves out
/// the whitespace between sentences.
pub fn sentences(s: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = None;
    let mut chars = s.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if start.is_none() && !c.is_whitespace() {
            start = Some(i);
        }
        let ends = matches!(c, '.' | '!' | '?') && chars.peek().is_none_or(|(_, n)| n.is_whitespace());
        if ends && let Some(a) = start.take() {
            out.push(a..i + c.len_utf8());
        }
    }
    if let Some(a) = start {
        out.push(a..s.trim_end().len());
    }
    out
}

/// How many units a block holds. The view of each kind takes exactly these, in order.
pub fn count(b: &Block) -> usize {
    match b {
        Block::User { text, .. } => sentences(text).len(),
        Block::Thinking { live: true, .. } | Block::Pty(_) => 0,
        Block::Thinking { text, fold, .. } => 1 + if *fold == Fold::Expanded { sentences(text).len() } else { 0 },
        Block::Tool(tl) if !matches!(tl.body, Body::None) => 1,
        Block::Tool(tl) => {
            1 + if tl.fold == Fold::Expanded { tl.output.len().min(TEXT_CUT) + tl.error.len() } else { 0 }
        }
        Block::Prose(md) => md.iter().map(markdown::units).sum(),
        Block::Diff(d) => 1 + if d.fold == Fold::Expanded { d.lines.len() } else { 0 },
        Block::Bash(b) | Block::Job { bash: b, .. } => 1 + if b.fold == Fold::Expanded { b.tail.len() } else { 0 },
        Block::Subagents(g) => 1 + if g.fold == Fold::Expanded { g.subs.len() } else { 0 },
        Block::Todo(items) => 1 + items.len(),
        _ => 1,
    }
}

/// The index of the block the cursor is on.
pub fn cursor_block(blocks: &[Block], st: &TranscriptState) -> Option<usize> {
    let c = st.cursor?;
    let mut at = 0;
    for (i, b) in blocks.iter().enumerate() {
        at += count(b);
        if c < at {
            return Some(i);
        }
    }
    None
}

/// The tint of a unit: the cursor's or a selection's, else a mark's quieter one.
pub fn tint(t: &Theme, m: Mark) -> Option<Hsla> {
    if m.selected {
        Some(t.text_selection)
    } else if m.marked {
        Some(t.text_selection_unfocused)
    } else {
        None
    }
}

/// Takes one unit per range and returns the tint of each marked or selected one, and whether any is marked.
pub fn take_sentences(t: &Theme, w: &mut Walk<'_>, ranges: &[Range<usize>]) -> (Vec<(Range<usize>, Hsla)>, bool) {
    let at = w.take(ranges.len());
    let mut any = false;
    let mut tints = Vec::new();
    for (k, r) in ranges.iter().enumerate() {
        let m = w.mark(at + k);
        any |= m.marked;
        if let Some(c) = tint(t, m) {
            tints.push((r.clone(), c));
        }
    }
    (tints, any)
}

/// A mark's bar: a thin accent line in the margin beside the element.
pub fn bar(t: &Theme, el: Div) -> Div {
    div()
        .relative()
        .w_full()
        .min_w_0()
        .child(el)
        .child(div().absolute().left(px(-metrics::GRID)).top_0().bottom_0().w(px(metrics::DIVIDER)).bg(t.accent))
}

pub fn barred(t: &Theme, any: bool, el: Div) -> Div {
    if any { bar(t, el) } else { el }
}

/// `el` as a unit: its tint, and for a mark the bar.
pub fn wrap(t: &Theme, m: Mark, el: Div) -> Div {
    let el = match tint(t, m) {
        Some(c) => el.rounded(px(metrics::RADIUS)).bg(c),
        None => el,
    };
    barred(t, m.marked, el)
}

/// Text whose sentences are units: each takes its tint, and a paragraph holding a mark takes the bar.
pub fn text_units(t: &Theme, text: &str, italic: bool, color: Hsla, w: &mut Walk<'_>) -> Div {
    let (tints, any) = take_sentences(t, w, &sentences(text));
    barred(t, any, div().min_w_0().child(markdown::plain_tinted(text, color, italic, &tints)))
}

/// The session tile while the transcript, or a terminal in it, takes the keys: the composer recedes (no ring, no
/// caret). With the transcript's cursor on, the reply picker's hints sit under the header.
pub fn tile(c: &ViewCtx) -> AnyElement {
    let (t, s) = (c.t, c.s());
    let header = ui(t)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(metrics::GRID))
        .h(px(metrics::ROW_H))
        .px(px(metrics::PAD))
        .child(div().flex_1().min_w_0().truncate().font_weight(ty::BODY.emphasized).child(s.title))
        .child(div().flex_none().text_color(t.secondary).child(s.host));
    let quiet = ViewCtx {
        t: c.t,
        data: c.data,
        session: c.session,
        focused: false,
        wide: c.wide,
        pinned: c.pinned,
        dimmed: c.dimmed,
    };
    let body = div()
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .child(dim(
            c,
            div()
                .flex_1()
                .min_h_0()
                .child(div().id(("transcript", c.session)).size_full().overflow_hidden().child(transcript::view(c))),
        ))
        .child(div().flex_none().invisible().child(composer::view(&quiet)))
        .child(div().absolute().bottom_0().left_0().right_0().child(dim(c, div().child(composer::view(&quiet)))));
    let mut col = div()
        .flex()
        .flex_col()
        .size_full()
        .min_h_0()
        .child(dim(c, div().flex_none().child(header)))
        .child(div().flex_none().w_full().h(px(metrics::DIVIDER)).bg(t.separator));
    if s.transcript.cursor.is_some() && c.focused {
        col = col.child(hints(t));
    }
    col.child(body).into_any_element()
}

/// The reply picker's keys as they show in the tile: each a shortcut and its word.
fn hints(t: &Theme) -> Div {
    let hint = |keys: &'static str, word: &'static str| {
        div().flex().items_center().gap(px(metrics::GRID)).child(shortcut(t, keys)).child(small(t).child(word))
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_end()
        .gap(px(metrics::STACK))
        .h(px(metrics::ROW_H))
        .px(px(metrics::PAD))
        .child(hint("Space", "Mark"))
        .child(hint("RET", "Quote"))
        .child(hint("s-c", "Copy"))
        .child(hint("Esc", "Close"))
}
