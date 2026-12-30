//! A markdown document as elements: the model's replies, thinking, a prompt, a document. Reads `Markdown.doc`'s
//! events (`mu_front::text::doc`) and lays them out natively, so text reflows with the tile's width.
use super::{Icon, card, icon, memo, meta, mono, pr, prose, roles, separator, small, text};
use crate::theme::{Theme, metrics, mono as mono_family, sans, ty};
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, ElementId, FontWeight, Hsla, MouseButton, Pixels, Point, StrikethroughStyle, StyledText,
    TextLayout, TextRun, UnderlineStyle, Window, div, font, px,
};
use mu_front::github::{RefInfo, RefKind, RefSource, RefState, link_references};
use mu_front::style::{self, Attrs, Span};
use mu_front::text::diffview;
use mu_front::text::doc::{Alert, Align, Close, Ev, Open};
use mu_front::text::highlight::Syntax;
use mu_front::text::location::file_references;
use mu_front::text::markdown::{Markdown, links};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};

pub struct Style {
    /// Links and bare URLs are clickable.
    pub linked: bool,
    /// Thinking: secondary text.
    pub muted: bool,
    /// What the references (`#214`, a PR's URL, a commit) are checked against: those that exist are drawn as chips.
    /// `None` leaves them as text.
    pub refs: Option<Rc<Refs>>,
}

/// The source the references of a document are linked against, and whether a lookup since the last `take_waiting`
/// found a reference whose answer has not come: the document is drawn again when it does.
pub struct Refs {
    src: Arc<dyn RefSource>,
    waiting: AtomicBool,
    on_pr: Option<OpenPr>,
}

type OpenPr = Rc<dyn Fn(mu_base::prlink::PrTarget, &mut Window, &mut App)>;

impl Refs {
    pub fn new(src: Arc<dyn RefSource>) -> Rc<Refs> {
        Rc::new(Refs { src, waiting: AtomicBool::new(false), on_pr: None })
    }

    pub fn with_prs(src: Arc<dyn RefSource>, on_pr: OpenPr) -> Rc<Self> {
        Rc::new(Refs { src, waiting: AtomicBool::new(false), on_pr: Some(on_pr) })
    }

    pub fn chips(self: &Rc<Self>, t: &Theme, md: &Markdown) -> Vec<RefInfo> {
        let mut cur = Cur {
            t,
            ev: &md.doc.0,
            pos: 0,
            linked: true,
            web_only: false,
            refs: Some(Self::new(self.src.clone())),
            look: Look::body(t, false),
            key: 0,
            para: 0,
            select: None,
            path: None,
            file: None,
        };
        let mut spans = Vec::new();
        while cur.pos < cur.ev.len() {
            cur.collect_spans(&mut spans);
            cur.pos += 1;
        }
        spans.into_iter().flat_map(|(_, p)| p.chips.into_iter().map(|c| c.info)).collect()
    }

    /// Whether a reference was waiting for an answer since this was last asked.
    pub fn take_waiting(&self) -> bool {
        self.waiting.swap(false, Ordering::Relaxed)
    }
}

/// `Refs` as the linker reads it, noting the lookups that have no answer yet.
struct Watching<'a> {
    src: &'a dyn RefSource,
    waiting: &'a AtomicBool,
}

impl RefSource for Watching<'_> {
    fn session_repo(&self) -> Option<mu_front::github::Repo> {
        self.src.session_repo()
    }

    fn known_repos(&self) -> Vec<mu_front::github::Repo> {
        self.src.known_repos()
    }

    fn dir(&self) -> Option<PathBuf> {
        self.src.dir()
    }

    fn lookup(&self, key: &mu_front::github::RefKey) -> RefState {
        let state = self.src.lookup(key);
        if matches!(state, RefState::Unknown | RefState::Pending) {
            self.waiting.store(true, Ordering::Relaxed);
        }
        state
    }
}

/// A position inside one block's rendered markdown text: 1-based span id and UTF-8 byte offset.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TextPos {
    pub span: u64,
    pub offset: usize,
}

/// A character/word selection inside one markdown block (`start <= end`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextRange {
    pub start: TextPos,
    pub end: TextPos,
}

impl TextRange {
    #[cfg(test)]
    pub fn ordered(a: TextPos, b: TextPos) -> Self {
        if a <= b { Self { start: a, end: b } } else { Self { start: b, end: a } }
    }

    pub fn is_empty(&self) -> bool {
        self.start == self.end
    }

    /// The byte range selected inside `span` of length `len`, if any.
    pub fn span_range(&self, span: u64, len: usize) -> Option<Range<usize>> {
        if self.is_empty() || span < self.start.span || span > self.end.span || len == 0 {
            return None;
        }
        let lo = if span == self.start.span { self.start.offset.min(len) } else { 0 };
        let hi = if span == self.end.span { self.end.offset.min(len) } else { len };
        (lo < hi).then_some(lo..hi)
    }
}

/// Pointer activity inside one rendered markdown text span.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextTouch {
    Down { span: u64, offset: usize, click_count: usize, word: Range<usize>, len: usize },
    Over { span: u64, offset: usize, word: Range<usize>, len: usize },
}

#[derive(Default)]
pub(crate) struct TextDrag {
    clicks: usize,
    anchor: Option<TextRange>,
    head: Option<TextRange>,
}

impl TextDrag {
    pub fn update(&mut self, touch: TextTouch) {
        let down = matches!(touch, TextTouch::Down { .. });
        let (span, offset, word, len) = match touch {
            TextTouch::Down { span, offset, click_count, word, len } => {
                self.clicks = click_count;
                (span, offset, word, len)
            }
            TextTouch::Over { span, offset, word, len } => (span, offset, word, len),
        };
        let unit = match self.clicks {
            0 | 1 => offset..offset,
            2 => word,
            _ => 0..len,
        };
        self.head =
            Some(TextRange { start: TextPos { span, offset: unit.start }, end: TextPos { span, offset: unit.end } });
        if down {
            self.anchor = self.head;
        }
    }

    pub fn range(&self) -> Option<TextRange> {
        let (a, h) = (self.anchor?, self.head?);
        let range = TextRange { start: a.start.min(h.start), end: a.end.max(h.end) };
        (!range.is_empty()).then_some(range)
    }
}

/// Pointer callback for one block's rendered markdown text spans.
pub type OnTextTouch = Rc<dyn Fn(TextTouch, &mut Window, &mut App)>;

/// Selection state and pointer callback for one block's markdown view.
#[derive(Clone)]
pub struct TextSelect {
    range: Option<TextRange>,
    original: Option<RenderedText>,
    pub on_touch: OnTextTouch,
    pub spans: RenderedText,
    base: u64,
    stride: u64,
}

/// The exact strings hit-tested in one block, shared by its mouse handlers. A live
/// terminal or rolling log may have changed by the time Copy is pressed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RenderedText {
    lines: Rc<std::cell::RefCell<std::collections::BTreeMap<u64, RenderedSpan>>>,
    stale: Rc<std::cell::Cell<bool>>,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct RenderedSpan {
    text: Rc<str>,
    wrapped: bool,
    chips: Vec<(Range<usize>, String)>,
}

impl RenderedSpan {
    fn append(&self, out: &mut String, range: Range<usize>) {
        let mut start = clamp_char_boundary(&self.text, range.start);
        let end = clamp_char_boundary(&self.text, range.end);
        for (chip, label) in &self.chips {
            if chip.end <= start || chip.start >= end {
                continue;
            }
            out.push_str(&self.text[start..chip.start.max(start)]);
            out.push_str(label);
            start = chip.end.min(end);
        }
        out.push_str(&self.text[start..end]);
    }
}

impl RenderedText {
    #[cfg(test)]
    pub fn line(text: &str) -> Self {
        let spans = Self::default();
        spans.lines.borrow_mut().insert(1, RenderedSpan { text: Rc::from(text), ..Default::default() });
        spans
    }

    pub fn extract(&self, range: TextRange) -> String {
        if self.stale.get() {
            return String::new();
        }
        let spans = self.lines.borrow();
        let mut out = String::new();
        for (&id, line) in spans.range(range.start.span..=range.end.span) {
            if let Some(r) = range.span_range(id, line.text.len()) {
                line.append(&mut out, r);
            }
            if id < range.end.span && !line.wrapped {
                out.push('\n');
            }
        }
        out
    }
}

impl TextSelect {
    pub fn new(selection: Option<(TextRange, RenderedText)>, on_touch: OnTextTouch, spans: RenderedText) -> Self {
        let (range, original) = selection.unzip();
        Self { range, original, on_touch, spans, base: 0, stride: 1 << 48 }
    }

    /// A stream can replace a row without changing its span number. Appending
    /// after the selection is harmless, but never highlight unrelated text.
    fn selected(&self, span: u64, text: &str) -> Option<Range<usize>> {
        let range = self.range?;
        let original = self.original.as_ref()?;
        if original.stale.get() || span < range.start.span || span > range.end.span {
            return None;
        }
        let lines = original.lines.borrow();
        let old = lines.get(&(self.base + span))?;
        let before = range.span_range(span, old.text.len());
        let now = range.span_range(span, text.len());
        if before != now || now.as_ref().is_some_and(|r| old.text.get(r.clone()) != text.get(r.clone())) {
            original.stale.set(true);
            return None;
        }
        now
    }

    /// Each child renderer numbers its own spans from one.
    pub fn part(&self, index: usize) -> Self {
        let offset = index as u64 * self.stride;
        let range = self.range.map(|mut r| {
            r.start.span = r.start.span.saturating_sub(offset);
            r.end.span = r.end.span.saturating_sub(offset);
            r
        });
        Self { range, base: self.base + offset, stride: self.stride >> 16, ..self.clone() }
    }

    pub fn soft_wrap(&self, span: u64) {
        if let Some(line) = self.spans.lines.borrow_mut().get_mut(&(self.base + span)) {
            line.wrapped = true;
        }
    }
}

pub type OpenPath = Rc<dyn Fn(PathBuf, &mut Window, &mut App)>;
pub type OpenFile = Rc<dyn Fn(&str, u32, &mut Window, &mut App)>;

/// The word (or punctuation/whitespace run) containing `offset` in `s`.
pub fn word_range(s: &str, offset: usize) -> Range<usize> {
    if s.is_empty() {
        return 0..0;
    }
    let at = clamp_char_boundary(s, offset);
    let idx = if at == s.len() { s.char_indices().next_back().map_or(0, |(i, _)| i) } else { at };
    let kind = |c: char| -> u8 {
        if c.is_alphanumeric() || c == '_' {
            0
        } else if c.is_whitespace() {
            1
        } else {
            2
        }
    };
    let target = match s[idx..].chars().next() {
        Some(c) => kind(c),
        None => return 0..0,
    };
    let mut start = idx;
    for (i, c) in s[..idx].char_indices().rev() {
        if kind(c) == target {
            start = i;
        } else {
            break;
        }
    }
    let mut end = idx;
    for (i, c) in s[idx..].char_indices() {
        if kind(c) == target {
            end = idx + i + c.len_utf8();
        } else {
            break;
        }
    }
    start..end
}

fn clamp_char_boundary(s: &str, ix: usize) -> usize {
    let mut i = ix.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// Splits `runs` at `range.start` and `range.end`, applying `bg` over the selected span.
fn apply_selection_bg(runs: Vec<TextRun>, range: Range<usize>, bg: Hsla) -> Vec<TextRun> {
    if range.start >= range.end {
        return runs;
    }
    let mut out = Vec::with_capacity(runs.len() + 2);
    let mut at = 0usize;
    for r in runs {
        let end = at + r.len;
        if end <= range.start || at >= range.end {
            out.push(r);
        } else {
            if at < range.start {
                out.push(TextRun { len: range.start - at, ..r.clone() });
            }
            let mid_start = at.max(range.start);
            let mid_end = end.min(range.end);
            if mid_start < mid_end {
                out.push(TextRun { len: mid_end - mid_start, background_color: Some(bg), ..r.clone() });
            }
            if range.end < end {
                out.push(TextRun { len: end - range.end, ..r });
            }
        }
        at = end;
    }
    out
}

/// Bare HTTP/HTTPS URLs found in plain text, in order of appearance.
pub fn bare_urls(text: &str) -> Vec<String> {
    links(text).into_iter().filter_map(|u| style::link(&u).map(|s| s.to_string())).collect()
}

/// Renders one line of plain UI text with clickable bare URLs and optional character-level selection.
pub fn selectable_plain_linked(
    t: &Theme,
    id_seed: u64,
    span: u64,
    text: &str,
    color: Hsla,
    select: Option<&TextSelect>,
) -> Div {
    let shown = if text.is_empty() { " " } else { text };
    let mut link_ranges: Vec<(Range<usize>, Arc<str>)> = Vec::new();
    let mut from = 0;
    for u in links(shown) {
        let Some(i) = shown[from..].find(&u) else { continue };
        let r = from + i..from + i + u.len();
        from = r.end;
        if let Some(url) = style::link(&u) {
            link_ranges.push((r, url));
        }
    }
    let mut runs = Vec::new();
    let mut at = 0;
    for (r, _) in &link_ranges {
        if r.start > at {
            runs.push(TextRun {
                len: r.start - at,
                font: font(sans()),
                color,
                background_color: None,
                underline: None,
                strikethrough: None,
            });
        }
        runs.push(TextRun {
            len: r.end - r.start,
            font: font(sans()),
            color: t.accent,
            background_color: None,
            underline: Some(UnderlineStyle { thickness: px(metrics::DIVIDER), color: Some(t.accent), wavy: false }),
            strikethrough: None,
        });
        at = r.end;
    }
    if at < shown.len() {
        runs.push(TextRun {
            len: shown.len() - at,
            font: font(sans()),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }
    if let Some(r) = select.and_then(|s| s.selected(span, shown)) {
        let lo = clamp_char_boundary(shown, r.start);
        let hi = clamp_char_boundary(shown, r.end);
        runs = apply_selection_bg(runs, lo..hi, t.text_selection);
    }
    let styled = StyledText::new(shown.to_string()).with_runs(runs);
    let layout = styled.layout().clone();
    let at_pos: OffsetAt = Rc::new(move |pos, _| index_in(&layout, pos));
    let wrap = if link_ranges.is_empty() {
        div().min_w_0().child(styled)
    } else {
        let (ranges, urls): (Vec<_>, Vec<_>) = link_ranges.into_iter().unzip();
        let id = crate::ux::press::item_id2("plain-link", id_seed as usize, span as usize);
        let clickable = crate::ux::press::link_text(id, styled, ranges, move |i, window, cx| {
            open_link(&urls[i], None, window, cx);
        });
        div().min_w_0().child(clickable).debug_selector(|| "plain-link-text".to_string())
    };
    attach_text_select(wrap, span, Rc::from(shown), at_pos, select)
}

/// Renders multiline plain UI text with clickable bare URLs and character-level selection (1-based line spans).
pub fn selectable_lines_linked(t: &Theme, id_seed: u64, text: &str, color: Hsla, select: Option<&TextSelect>) -> Div {
    div().flex().flex_col().min_w_0().children(
        text.lines()
            .enumerate()
            .map(|(i, line)| selectable_plain_linked(t, id_seed, (i + 1) as u64, line, color, select)),
    )
}

/// Renders a single line/block of monospace text with character-level selection support.
pub fn selectable_mono(t: &Theme, span: u64, text: &str, color: Hsla, select: Option<&TextSelect>) -> Div {
    let shown = if text.is_empty() { " " } else { text };
    let runs = vec![TextRun {
        len: shown.len(),
        font: font(mono_family()),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    }];
    selectable_styled(t, super::mono(t).min_w_0().text_color(color), span, text, runs, select)
}

pub fn selectable_text(t: &Theme, el: Div, span: u64, text: &str, color: Hsla, select: Option<&TextSelect>) -> Div {
    let runs = vec![TextRun {
        len: text.len().max(1),
        font: font(sans()),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    }];
    selectable_styled(t, el, span, text, runs, select)
}

pub fn selectable_styled(
    t: &Theme,
    el: Div,
    span: u64,
    text: &str,
    mut runs: Vec<TextRun>,
    select: Option<&TextSelect>,
) -> Div {
    let shown = if text.is_empty() { " " } else { text };
    if let Some(r) = select.and_then(|s| s.selected(span, text)) {
        let lo = clamp_char_boundary(shown, r.start);
        let hi = clamp_char_boundary(shown, r.end);
        runs = apply_selection_bg(runs, lo..hi, t.text_selection);
    }
    let st = StyledText::new(shown.to_string()).with_runs(runs);
    let layout = st.layout().clone();
    let at: OffsetAt = Rc::new(move |pos, _| index_in(&layout, pos));
    attach_text_select(el.child(st), span, Rc::from(text), at, select)
}

#[cfg(test)]
pub fn rendered_text(md: &Markdown, linked: bool, refs: Option<&Refs>) -> RenderedText {
    let spans = RenderedText::default();
    let select = TextSelect::new(None, Rc::new(|_, _, _| {}), spans.clone());
    let style = Style { linked, muted: false, refs: refs.map(|r| Refs::new(r.src.clone())) };
    let _ = view_selectable(&Theme::build(0), md, style, Some(select), None);
    spans
}

/// The syntax highlighter every view shares: its grammars load on first use.
pub fn syntax() -> &'static Syntax {
    static SYNTAX: LazyLock<Syntax> = LazyLock::new(Syntax::new);
    &SYNTAX
}

/// A bullet list's marker column and a numbered list's marker column, in multiples of prose size.
const BULLET_CH: f32 = 1.5;
const NUMBER_CH: f32 = 2.2;

pub fn view(t: &Theme, md: &Markdown, style: Style) -> AnyElement {
    view_selectable(t, md, style, None, None)
}

/// A document that is not the transcript's, such as an artifact the agent named: only web pages are clickable, since a
/// `file:` link would name a file of the agent's machine and open one here.
pub fn view_web_only(t: &Theme, md: &Markdown) -> AnyElement {
    build(t, md, Style { linked: true, muted: false, refs: None }, None, None, None, true)
}

pub fn view_selectable(
    t: &Theme,
    md: &Markdown,
    style: Style,
    select: Option<TextSelect>,
    path: Option<OpenPath>,
) -> AnyElement {
    build(t, md, style, select, path, None, false)
}

pub fn view_reply(
    t: &Theme,
    md: &Markdown,
    style: Style,
    select: Option<TextSelect>,
    path: Option<OpenPath>,
    file: Option<OpenFile>,
) -> AnyElement {
    build(t, md, style, select, path, file, false)
}

fn build(
    t: &Theme,
    md: &Markdown,
    style: Style,
    select: Option<TextSelect>,
    path: Option<OpenPath>,
    file: Option<OpenFile>,
    web_only: bool,
) -> AnyElement {
    let mut cur = Cur {
        t,
        ev: &md.doc.0,
        pos: 0,
        linked: style.linked,
        web_only,
        refs: style.refs,
        look: Look::body(t, style.muted),
        key: key(&md.src),
        para: 0,
        select,
        path,
        file,
    };
    let mut blocks = Vec::new();
    while cur.pos < cur.ev.len() {
        blocks.extend(cur.blocks());
        cur.pos += 1; // a stray End
    }
    let gap = if style.muted { metrics::STACK } else { metrics::PARA_GAP };
    let base = if style.muted { meta(t) } else { prose(t) };
    base.flex().flex_col().w_full().min_w_0().gap(pt(gap)).children(blocks).into_any_element()
}

/// Walks a document's events and builds its elements, each container consuming its own events.
struct Cur<'a> {
    t: &'a Theme,
    ev: &'a [(Ev, Range<usize>)],
    pos: usize,
    linked: bool,
    /// Only `http(s)` links are clickable (`view_web_only`).
    web_only: bool,
    refs: Option<Rc<Refs>>,
    /// How the text of the blocks being built looks.
    look: Look,
    /// Keys the ids of clickable texts, per document, so two texts never share a hit-test state.
    key: u64,
    /// Texts laid out so far: with `key`, each text's id is its own.
    para: u64,
    /// Optional character/word selection state and pointer hook for this block.
    select: Option<TextSelect>,
    path: Option<OpenPath>,
    file: Option<OpenFile>,
}

/// How a run of text looks in its block: its colour, its weight, the weight its bold runs take, and whether it is
/// italic (thinking is muted italic, as mu-front draws it).
#[derive(Clone, Copy)]
struct Look {
    color: Hsla,
    weight: FontWeight,
    bold: FontWeight,
    italic: bool,
}

impl Look {
    fn body(t: &Theme, muted: bool) -> Look {
        let color = if muted { t.secondary } else { t.text };
        Look { color, weight: ty::PROSE.weight, bold: ty::PROSE.emphasized, italic: false }
    }

    fn quote(t: &Theme) -> Look {
        Look { color: t.secondary, italic: false, ..Look::body(t, false) }
    }
}

/// The style of a run of text: its emphasis, whether it is code, and its link.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Sty {
    bold: bool,
    italic: bool,
    strike: bool,
    code: bool,
    /// Styled as a link (accent, underlined), clickable or not.
    link: bool,
    /// The URL a click opens: 1 + an index into `Inline::urls`, 0 for none.
    url: u32,
    /// A reference drawn as a chip: 1 + an index into `Inline::chips`, 0 for none.
    chip: u32,
    /// A file position: 1 + an index into `Inline::files`, 0 for none.
    file: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Seg {
    len: usize,
    sty: Sty,
}

/// A reference that exists, as the linker found it: what it is, where a click goes, and the text it shows instead
/// of the written one (`#12` for a PR's URL).
struct Chip {
    info: RefInfo,
    link: String,
    display: Option<String>,
}

struct FileLink {
    path: String,
    line: u32,
    label: String,
}

/// A paragraph's text as one string, its runs of one style each, the URLs its clickable runs open, and the
/// references drawn as chips.
#[derive(Default)]
struct Inline {
    text: String,
    segs: Vec<Seg>,
    urls: Vec<Arc<str>>,
    chips: Vec<Chip>,
    files: Vec<FileLink>,
}

impl Inline {
    fn push(&mut self, s: &str, sty: Sty) {
        if !s.is_empty() {
            self.text.push_str(s);
            push_seg(&mut self.segs, s.len(), sty);
        }
    }

    fn intern(&mut self, url: Arc<str>) -> u32 {
        let i = match self.urls.iter().position(|u| u == &url) {
            Some(i) => i,
            None => {
                self.urls.push(url);
                self.urls.len() - 1
            }
        };
        i as u32 + 1
    }

    /// Bare URLs become links, unless they are already in a link or in code.
    fn link_bare(&mut self) {
        let mut marks = Vec::new();
        let mut from = 0;
        for u in links(&self.text) {
            let Some(i) = self.text[from..].find(&u) else { continue };
            let r = from + i..from + i + u.len();
            from = r.end;
            if !covered(&self.segs, &r)
                && let Some(url) = style::link(&u)
            {
                marks.push((r, self.intern(url)));
            }
        }
        if !marks.is_empty() {
            self.segs = split(&self.segs, &marks, |sty, url| Sty { link: true, url, ..sty });
        }
    }

    /// The references that exist become chips, unless they are in code or in a link.
    fn link_refs(&mut self, refs: &Refs) {
        let mut marks = Vec::new();
        for l in link_references(&self.text, &Watching { src: refs.src.as_ref(), waiting: &refs.waiting }) {
            if covered(&self.segs, &l.range) {
                continue;
            }
            self.chips.push(Chip { info: l.info, link: l.link, display: l.display });
            marks.push((l.range, self.chips.len() as u32));
        }
        if !marks.is_empty() {
            self.segs = split(&self.segs, &marks, |sty, chip| Sty { chip, ..sty });
        }
    }

    fn link_files(&mut self) {
        let mut marks = Vec::new();
        for location in file_references(&self.text) {
            if !self.can_link_file(&location.range) {
                continue;
            }
            let leaf = location.path.rsplit('/').next().unwrap_or(location.path);
            let start = location.range.start + location.path.len() - leaf.len();
            let label = self.text[start..location.range.end].to_string();
            self.files.push(FileLink { path: location.path.to_string(), line: location.line, label });
            marks.push((location.range, self.files.len() as u32));
        }
        if !marks.is_empty() {
            self.segs = split(&self.segs, &marks, |_, file| Sty { file, ..Sty::default() });
        }
    }

    fn can_link_file(&self, range: &Range<usize>) -> bool {
        let mut at = 0;
        for s in &self.segs {
            let end = at + s.len;
            if at < range.end
                && range.start < end
                && (s.sty.link || s.sty.chip != 0 || (s.sty.code && (at != range.start || end != range.end)))
            {
                return false;
            }
            at = end;
        }
        true
    }

    /// The clickable runs and the URL each opens, in order.
    fn clicks(&self) -> Vec<(Range<usize>, Arc<str>)> {
        let mut out = Vec::new();
        let mut at = 0;
        for s in &self.segs {
            let r = at..at + s.len;
            at = r.end;
            if s.sty.url != 0 {
                out.push((r, self.urls[s.sty.url as usize - 1].clone()));
            }
        }
        out
    }
}

fn push_seg(segs: &mut Vec<Seg>, len: usize, sty: Sty) {
    match segs.last_mut() {
        Some(last) if last.sty == sty => last.len += len,
        _ => segs.push(Seg { len, sty }),
    }
}

/// Whether a code, link or chip run overlaps `r`.
fn covered(segs: &[Seg], r: &Range<usize>) -> bool {
    let mut at = 0;
    for s in segs {
        let end = at + s.len;
        if at < r.end && r.start < end && (s.sty.code || s.sty.link || s.sty.chip != 0) {
            return true;
        }
        at = end;
    }
    false
}

/// `segs` cut where the marked ranges start and end; the style of a marked range's text is `mark`'s of the style it
/// had and the number its range was marked with.
fn split(segs: &[Seg], marks: &[(Range<usize>, u32)], mark: impl Fn(Sty, u32) -> Sty) -> Vec<Seg> {
    let mut out = Vec::new();
    let mut at = 0;
    for s in segs {
        let end = at + s.len;
        let mut cuts = vec![at, end];
        for (r, _) in marks {
            cuts.extend([r.start, r.end].into_iter().filter(|&b| at < b && b < end));
        }
        cuts.sort_unstable();
        cuts.dedup();
        for w in cuts.windows(2) {
            let (a, b) = (w[0], w[1]);
            let mut sty = s.sty;
            if let Some((_, n)) = marks.iter().find(|(r, _)| r.start <= a && a < r.end) {
                sty = mark(sty, *n);
            }
            push_seg(&mut out, b - a, sty);
        }
        at = end;
    }
    out
}

#[derive(Clone, Copy)]
enum Marker {
    Bullet,
    Number(u64),
}

impl<'a> Cur<'a> {
    fn cur(&self) -> Option<&'a Ev> {
        self.peek(0)
    }

    fn peek(&self, n: usize) -> Option<&'a Ev> {
        let ev = self.ev;
        ev.get(self.pos + n).map(|(e, _)| e)
    }

    /// Consumes the End event closing the current container, if present.
    fn close(&mut self) {
        if matches!(self.cur(), Some(Ev::End(_))) {
            self.pos += 1;
        }
    }

    /// The blocks up to the End of their container, which the caller closes.
    fn blocks(&mut self) -> Vec<AnyElement> {
        let mut out = Vec::new();
        while let Some(e) = self.cur() {
            let start = self.pos;
            match e {
                Ev::End(_) => break,
                Ev::Start(Open::Paragraph) => {
                    self.pos += 1;
                    let p = self.inline();
                    self.close();
                    out.extend(self.para(p));
                }
                Ev::Start(Open::Heading(level)) => {
                    self.pos += 1;
                    let p = self.inline();
                    self.close();
                    out.extend(self.heading(*level, p));
                }
                Ev::Start(open @ (Open::BlockQuote | Open::Alert(_))) => {
                    self.pos += 1;
                    let saved = self.look;
                    let alert = if let Open::Alert(kind) = open { Some(*kind) } else { None };
                    if alert.is_none() {
                        self.look = Look::quote(self.t);
                    }
                    let inner = self.blocks();
                    self.look = saved;
                    self.close();
                    out.push(quote(self.t, alert, inner));
                }
                Ev::Start(Open::CodeBlock(lang)) => {
                    self.pos += 1;
                    let body = self.code_body();
                    self.para += 1;
                    let id = crate::ux::press::item_id2("md-code", self.key as usize, self.para as usize);
                    out.push(self.code_block(id, lang, &body));
                }
                Ev::Start(Open::List(start)) => {
                    self.pos += 1;
                    out.push(self.list(*start));
                }
                Ev::Start(Open::Table(aligns)) => {
                    self.pos += 1;
                    out.push(self.table(aligns));
                }
                Ev::Rule => {
                    self.pos += 1;
                    out.push(separator(self.t).into_any_element());
                }
                Ev::Start(Open::Container) => {
                    self.pos += 1;
                    let inner = self.blocks();
                    self.close();
                    out.extend(inner);
                }
                _ => {
                    let p = self.inline();
                    out.extend(self.para(p));
                }
            }
            if self.pos == start {
                self.pos += 1; // an event no block takes: skip it, so the walk always moves on
            }
        }
        out
    }

    /// The inline run up to the first event that is not inline (not consumed).
    fn inline(&mut self) -> Inline {
        let mut out = Inline::default();
        let mut sty = Sty::default();
        let mut stack = Vec::new();
        while let Some(e) = self.cur() {
            match e {
                Ev::Text(s) | Ev::Html(s) | Ev::InlineHtml(s) => out.push(s, sty),
                Ev::Code(s) => out.push(s, Sty { code: true, ..sty }),
                Ev::SoftBreak => out.push(" ", sty),
                Ev::HardBreak => out.push("\n", sty),
                Ev::TaskListMarker(_) => {}
                Ev::Start(Open::Emphasis) => {
                    stack.push(sty);
                    sty.italic = true;
                }
                Ev::Start(Open::Strong) => {
                    stack.push(sty);
                    sty.bold = true;
                }
                Ev::Start(Open::Strikethrough) => {
                    stack.push(sty);
                    sty.strike = true;
                }
                Ev::Start(Open::Link(url)) => {
                    stack.push(sty);
                    sty.link = true;
                    if self.linked
                        && let Some(u) =
                            if self.web_only { web_link(url) } else { markdown_link(url, self.path.is_some()) }
                    {
                        sty.url = out.intern(u);
                    }
                }
                Ev::Start(Open::Image) => stack.push(sty),
                Ev::End(Close::Emphasis | Close::Strong | Close::Strikethrough | Close::Link | Close::Image) => {
                    // gate: allow(swallowed-error) a close without its open leaves the plain style
                    sty = stack.pop().unwrap_or_default();
                }
                _ => break,
            }
            self.pos += 1;
        }
        if self.linked {
            if let Some(refs) = self.refs.clone() {
                out.link_refs(&refs);
            }
            out.link_bare();
            if self.file.is_some() {
                out.link_files();
            }
        }
        out
    }

    /// A paragraph, or nothing when it has no text.
    fn para(&mut self, p: Inline) -> Option<AnyElement> {
        if p.text.is_empty() {
            return None;
        }
        let look = self.look;
        Some(self.text_el(p, look, 0.0))
    }

    fn heading(&mut self, level: u8, p: Inline) -> Option<AnyElement> {
        if p.text.is_empty() {
            return None;
        }
        let s = match level {
            1 => ty::TITLE2,
            2 => ty::TITLE3,
            _ => ty::HEADLINE,
        };
        let weight = if level <= 2 { s.emphasized } else { s.weight };
        let look = Look { color: self.t.text, weight, bold: weight, italic: false };
        Some(
            text(self.t, s)
                .text_color(self.t.text)
                .font_weight(weight)
                .pt(pt(metrics::GRID))
                .min_w_0()
                .child(self.text_el(p, look, 0.0))
                .into_any_element(),
        )
    }

    /// A text as one element: its runs, its links clickable, and its characters selectable when `select` is set.
    /// `shift` is the part of a row's spare width its alignment puts before it.
    fn text_el(&mut self, p: Inline, look: Look, shift: f32) -> AnyElement {
        if p.text.is_empty() {
            return div().min_w_0().child(StyledText::new(" ")).into_any_element();
        }
        if !p.chips.is_empty() || !p.files.is_empty() {
            return self.chip_text(&p, look);
        }
        let t = self.t;
        self.para += 1;
        let span = self.para;
        let mut runs = p.segs.iter().map(|s| run(t, look, s.sty, s.len)).collect::<Vec<_>>();
        if let Some(r) = self.select.as_ref().and_then(|s| s.selected(span, &p.text)) {
            let lo = clamp_char_boundary(&p.text, r.start);
            let hi = clamp_char_boundary(&p.text, r.end);
            runs = apply_selection_bg(runs, lo..hi, t.text_selection);
        }
        let clicks = p.clicks();
        let raw_text: Rc<str> = Rc::from(p.text.as_str());
        let styled = StyledText::new(p.text).with_runs(runs);
        let layout = styled.layout().clone();
        let at: OffsetAt = Rc::new(move |pos, _| index_in_aligned(&layout, pos, shift));
        let wrap = if clicks.is_empty() {
            div().min_w_0().child(styled)
        } else {
            let (ranges, urls): (Vec<_>, Vec<_>) = clicks.into_iter().unzip();
            let id = crate::ux::press::item_id2("md-text", self.key as usize, span as usize);
            let open_path = self.path.clone();
            let clickable = crate::ux::press::link_text(id, styled, ranges, move |i, window, cx| {
                open_link(&urls[i], open_path.as_ref(), window, cx);
            });
            div().min_w_0().child(clickable).debug_selector(|| "markdown-link-text".to_string())
        };
        attach_text_select(wrap, span, raw_text, at, self.select.as_ref()).into_any_element()
    }

    /// A text with chips in it: its words and its chips as the items of a wrapping row, so a chip sits in the line
    /// as a word does. Selection offsets are bytes of the written text; a chip is selected whole.
    fn chip_text(&mut self, p: &Inline, look: Look) -> AnyElement {
        let t = self.t;
        self.para += 1;
        let span = self.para;
        let selected = self.select.as_ref().and_then(|s| s.selected(span, &p.text));
        let mut chips = Vec::new();
        let whole: Rc<str> = Rc::from(p.text.as_str());
        let base = crate::ux::press::item_id2("md-chip", self.key as usize, span as usize);
        let mut flow = div().min_w_0().flex().flex_wrap().items_center();
        let (mut at, mut n) = (0, 0usize);
        for seg in &p.segs {
            let text = &p.text[at..at + seg.len];
            let seg_at = at;
            at += seg.len;
            if seg.sty.chip != 0 || seg.sty.file != 0 {
                n += 1;
                let id = crate::ux::press::child_id(base.clone(), n.to_string());
                let lit = item_selection(selected.as_ref(), &(seg_at..at)).is_some();
                let chip = if let Some(open) = self.file.clone().filter(|_| seg.sty.file != 0) {
                    file_chip(t, id, &p.files[seg.sty.file as usize - 1], text, lit, open)
                } else {
                    let on_pr = self.refs.as_ref().and_then(|r| r.on_pr.clone());
                    let chip = &p.chips[seg.sty.chip as usize - 1];
                    if let Some(label) = &chip.display {
                        chips.push((seg_at..at, label.clone()));
                    }
                    chip_el(t, id, chip, text, lit, on_pr)
                };
                // A chip has no characters to point at: a press lands before it, a drag over it after it.
                let seg_end = at;
                let at_chip: OffsetAt = Rc::new(move |_, down| if down { seg_at } else { seg_end });
                flow = flow.child(attach_text_select(
                    div().flex_none().max_w_full().child(chip),
                    span,
                    whole.clone(),
                    at_chip,
                    self.select.as_ref(),
                ));
                continue;
            }
            let mut word_at = seg_at;
            for word in words(text) {
                n += 1;
                let word_start = word_at;
                word_at += word.len();
                if word == "\n" {
                    // A full-width row of no height: what follows starts a new line.
                    flow = flow.child(div().w_full().h(pt(0.0)));
                    continue;
                }
                let mut runs = vec![run(t, look, seg.sty, word.len())];
                if let Some(r) = item_selection(selected.as_ref(), &(word_start..word_at)) {
                    runs = apply_selection_bg(runs, r, t.text_selection);
                }
                let styled = StyledText::new(word.to_string()).with_runs(runs);
                let layout = styled.layout().clone();
                let el = match seg.sty.url {
                    0 => div().flex_none().max_w_full().child(styled),
                    u => {
                        let id = crate::ux::press::child_id(base.clone(), n.to_string());
                        let url = p.urls[u as usize - 1].clone();
                        let whole = std::iter::once(0..word.len()).collect();
                        let open_path = self.path.clone();
                        let link = crate::ux::press::link_text(id, styled, whole, move |_, window, cx| {
                            open_link(&url, open_path.as_ref(), window, cx);
                        });
                        div().flex_none().max_w_full().child(link).debug_selector(|| "markdown-chip-row-link".into())
                    }
                };
                let at_word: OffsetAt = Rc::new(move |pos, _| word_start + index_in(&layout, pos));
                flow = flow.child(attach_text_select(el, span, whole.clone(), at_word, self.select.as_ref()));
            }
        }
        if let Some(select) = &self.select
            && let Some(line) = select.spans.lines.borrow_mut().get_mut(&(select.base + span))
        {
            line.chips = chips;
        }
        flow.into_any_element()
    }

    fn collect_spans(&mut self, out: &mut Vec<(u64, Inline)>) {
        while let Some(e) = self.cur() {
            let start = self.pos;
            match e {
                Ev::End(_) => break,
                Ev::Start(Open::Paragraph) | Ev::Start(Open::Heading(_)) => {
                    self.pos += 1;
                    let p = self.inline();
                    self.close();
                    if !p.text.is_empty() {
                        self.para += 1;
                        out.push((self.para, p));
                    }
                }
                Ev::Start(Open::BlockQuote | Open::Alert(_) | Open::Container) => {
                    self.pos += 1;
                    self.collect_spans(out);
                    self.close();
                }
                Ev::Start(Open::CodeBlock(_)) => {
                    self.pos += 1;
                    self.code_body();
                }
                Ev::Start(Open::List(_)) => {
                    self.pos += 1;
                    while let Some(ev) = self.cur() {
                        self.pos += 1;
                        match ev {
                            Ev::Start(Open::Item) => {
                                match (self.cur(), self.peek(1)) {
                                    (Some(Ev::TaskListMarker(_)), _) => self.pos += 1,
                                    (Some(Ev::Start(Open::Paragraph)), Some(Ev::TaskListMarker(_))) => {
                                        self.pos += 2;
                                        let p = self.inline();
                                        self.close();
                                        if !p.text.is_empty() {
                                            self.para += 1;
                                            out.push((self.para, p));
                                        }
                                    }
                                    _ => {}
                                }
                                self.collect_spans(out);
                                self.close();
                            }
                            Ev::End(_) => break,
                            _ => {}
                        }
                    }
                }
                Ev::Start(Open::Table(_)) => {
                    self.pos += 1;
                    while let Some(ev) = self.cur() {
                        self.pos += 1;
                        match ev {
                            Ev::End(Close::Table) => break,
                            Ev::Start(Open::TableCell) => {
                                let p = self.inline();
                                self.close();
                                if !p.text.is_empty() {
                                    self.para += 1;
                                    out.push((self.para, p));
                                }
                            }
                            _ => {}
                        }
                    }
                }
                Ev::Rule => self.pos += 1,
                _ => {
                    let p = self.inline();
                    if !p.text.is_empty() {
                        self.para += 1;
                        out.push((self.para, p));
                    }
                }
            }
            if self.pos == start {
                self.pos += 1;
            }
        }
    }

    /// A code block: a bordered two-part card with a compact language header and a recessed code well, highlighted when
    /// the language is known. Long lines wrap; a copy holds the lines as written.
    fn code_block(&mut self, id: ElementId, lang: &str, body: &str) -> AnyElement {
        if mu_front::text::markdown::is_mermaid_language(lang)
            && let Some(rendered) = super::diagram::inline(self.t, body)
        {
            return div()
                .min_w_0()
                .w_full()
                .debug_selector(|| "markdown-diagram".into())
                .child(rendered)
                .into_any_element();
        }
        let sections = highlighted(lang, body);
        let cards = sections
            .iter()
            .enumerate()
            .map(|(i, section)| {
                let id = crate::ux::press::child_id(id.clone(), i.to_string());
                self.code_card(id, section)
            })
            .collect();
        stack(cards, metrics::STACK).into_any_element()
    }

    fn code_card(&mut self, id: ElementId, section: &CodeSection) -> AnyElement {
        let t = self.t;
        let mut code = mono(t).flex().flex_col();
        for (i, line) in section.lines.iter().enumerate() {
            let full: String = line.iter().map(|s| s.text.as_str()).collect();
            self.para += 1;
            let span = self.para;
            let sel_range = self.select.as_ref().and_then(|s| s.selected(span, &full));
            let styled = code_line(t, line, sel_range);
            let layout = styled.layout().clone();
            let raw_text: Rc<str> = Rc::from(full.as_str());
            let at: OffsetAt = Rc::new(move |pos, _| index_in(&layout, pos));
            let band = match line.first().and_then(|s| s.fg) {
                Some(style::Role::Added) => Some(t.add_line),
                Some(style::Role::Removed) => Some(t.del_line),
                _ => None,
            };
            let row = div()
                .flex_none()
                .w_full()
                .min_w_0()
                .when_some(band, |row, color| row.bg(color))
                .child(styled)
                .debug_selector(move || format!("markdown-code-line-{i}"));
            code = code.child(attach_text_select(row, span, raw_text, at, self.select.as_ref()));
        }
        let well = div().w_full().min_w_0().bg(t.well).px(pt(metrics::PAD)).py(pt(10.0)).child(code);
        let mut out = card(t).w_full().min_w_0().overflow_hidden();
        if !section.label.is_empty() {
            let label = &section.label;
            let header =
                small(t).text_color(t.tertiary).px(pt(metrics::PAD)).py(pt(metrics::GRID)).child(label.clone());
            out = out
                .child(crate::ux::press::truncated(crate::ux::press::child_id(id, "label"), header, label.to_owned()))
                .child(separator(t));
        }
        out.child(well).into_any_element()
    }

    /// The text of a code block, up to its end.
    fn code_body(&mut self) -> String {
        let mut body = String::new();
        while let Some(e) = self.cur() {
            self.pos += 1;
            match e {
                Ev::Text(s) => body.push_str(s),
                Ev::End(_) => break,
                _ => {}
            }
        }
        body
    }

    /// A list's items, up to its End. The Start of the list is consumed.
    fn list(&mut self, start: Option<u64>) -> AnyElement {
        let mut items = Vec::new();
        let mut n = start;
        while let Some(e) = self.cur() {
            self.pos += 1;
            match e {
                Ev::Start(Open::Item) => {
                    let marker = match n {
                        Some(k) => {
                            n = Some(k + 1);
                            Marker::Number(k)
                        }
                        None => Marker::Bullet,
                    };
                    items.push(self.item(marker));
                }
                Ev::End(_) => break,
                _ => {}
            }
        }
        stack(items, metrics::GRID).into_any_element()
    }

    /// One item beside its marker; a task item's marker is its box. The Start of the item is consumed.
    fn item(&mut self, marker: Marker) -> AnyElement {
        let mut task = None;
        let mut kids = Vec::new();
        match (self.cur(), self.peek(1)) {
            (Some(Ev::TaskListMarker(done)), _) => {
                task = Some(*done);
                self.pos += 1;
            }
            (Some(Ev::Start(Open::Paragraph)), Some(Ev::TaskListMarker(done))) => {
                task = Some(*done);
                self.pos += 2;
                let p = self.inline();
                self.close();
                kids.extend(self.para(p));
            }
            _ => {}
        }
        let nested = kids.is_empty() && matches!(self.cur(), Some(Ev::Start(Open::List(_))));
        kids.extend(self.blocks());
        self.close();

        let t = self.t;
        let width = pt(ty::PROSE.size
            * match (task, marker) {
                (None, Marker::Number(_)) => NUMBER_CH,
                _ => BULLET_CH,
            });
        let mark = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_end()
            .h(pt(ty::PROSE.line))
            .w(width)
            .pr(pt(metrics::STACK))
            .text_color(t.tertiary);
        let mark = match (task, marker) {
            (Some(done), _) => {
                let i = if done { Icon::SquareCheck } else { Icon::Square };
                let fg = if done { t.ok } else { t.tertiary };
                mark.child(icon(i, ty::PROSE, fg))
            }
            // gate: allow(secret-bullets) a list marker, no secret
            (None, Marker::Bullet) => mark.child("•"),
            (None, Marker::Number(k)) => mark.text_color(t.secondary).child(format!("{k}.")),
        };
        if kids.is_empty() {
            return mark.into_any_element();
        }
        if nested {
            // A nested list starts under its parent's marker, indented past it.
            let indented = div().pl(width).min_w_0().child(stack(kids, metrics::GRID));
            return stack(vec![mark.into_any_element(), indented.into_any_element()], 0.0).into_any_element();
        }
        div()
            .flex()
            .items_start()
            .child(mark)
            .child(div().flex_1().min_w_0().child(stack(kids, metrics::GRID)))
            .into_any_element()
    }

    /// A table: a header row, then each body row under a hairline. The Start of the table is consumed.
    fn table(&mut self, aligns: &[Align]) -> AnyElement {
        let mut rows: Vec<(bool, Vec<Inline>)> = Vec::new();
        while let Some(e) = self.cur() {
            self.pos += 1;
            match e {
                Ev::End(Close::Table) => break,
                Ev::Start(Open::TableHead) => rows.push((true, Vec::new())),
                Ev::Start(Open::TableRow) => rows.push((false, Vec::new())),
                Ev::Start(Open::TableCell) => {
                    let p = self.inline();
                    self.close();
                    if rows.is_empty() {
                        rows.push((false, Vec::new()));
                    }
                    if let Some((_, cells)) = rows.last_mut() {
                        cells.push(p);
                    }
                }
                _ => {}
            }
        }
        let t = self.t;
        let body = self.look;
        let head = Look { weight: ty::BODY.emphasized, ..body };
        let mut col = prose(t).flex().flex_col().w_full().min_w_0();
        for (i, (is_head, cells)) in rows.into_iter().enumerate() {
            if i > 0 {
                col = col.child(separator(t));
            }
            let look = if is_head { head } else { body };
            let mut r = div().flex().w_full().min_w_0().gap(pt(metrics::COLUMN)).py(pt(metrics::GRID));
            for (k, cell) in cells.into_iter().enumerate() {
                let c = div().flex_1().min_w_0().debug_selector(move || format!("markdown-cell-{i}-{k}"));
                let (c, shift) = match aligns.get(k) {
                    Some(Align::Center) => (c.text_center(), 0.5),
                    Some(Align::Right) => (c.text_right(), 1.0),
                    _ => (c, 0.0),
                };
                r = r.child(c.child(self.text_el(cell, look, shift)));
            }
            col = col.child(r);
        }
        col.into_any_element()
    }
}

/// `s` as the pieces a line may break between: each word with the spaces after it, and each newline on its own.
fn words(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut start, mut in_space) = (0, false);
    for (i, c) in s.char_indices() {
        if c == '\n' {
            if start < i {
                out.push(&s[start..i]);
            }
            out.push("\n");
            (start, in_space) = (i + 1, false);
        } else if c.is_whitespace() {
            in_space = true;
        } else if in_space {
            out.push(&s[start..i]);
            (start, in_space) = (i, false);
        }
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

/// Where a reference's page is, for its tooltip: `acme/mu #214`, or `acme/mu @ a1b2c3d` for a commit.
fn place_of(url: &str) -> Option<String> {
    let path = url.split_once("://")?.1.split(['?', '#']).next()?;
    let mut parts = path.split('/').skip(1);
    let (owner, name, kind, what) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    Some(match kind {
        "commit" => format!("{owner}/{name} @ {}", what.chars().take(7).collect::<String>()),
        _ => format!("{owner}/{name} #{what}"),
    })
}

/// What pointing at a chip says: the title, then where it is and what state it is in.
fn chip_tip(c: &Chip) -> String {
    let mut lines = Vec::new();
    if !c.info.title.is_empty() {
        lines.push(c.info.title.clone());
    }
    let place = place_of(&c.info.url).unwrap_or_else(|| c.info.url.clone());
    lines.push(match c.info.kind {
        RefKind::Commit => place,
        kind => format!("{place} · {}", pr::ref_word(kind)),
    });
    lines.join("\n")
}

/// A reference in prose: its glyph and its label in the state's colour, no pill, underlined under the pointer. A
/// click opens the reference; the tooltip says what it is.
fn chip_el(t: &Theme, id: ElementId, c: &Chip, written: &str, selected: bool, on_pr: Option<OpenPr>) -> AnyElement {
    let label = c.display.clone().unwrap_or_else(|| match c.info.kind {
        RefKind::Commit => written.chars().take(7).collect(),
        _ => written.to_string(),
    });
    let mut el = div()
        .when(selected, |d| d.bg(t.text_selection))
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(metrics::GRID))
        .whitespace_nowrap()
        .text_color(pr::ref_colour(t, c.info.kind))
        .child(pr::ref_glyph(t, c.info.kind, ty::PROSE));
    el = match c.info.kind {
        RefKind::Commit => el.font_family(mono_family()).child(label),
        _ => el.child(label),
    };
    let link = c.link.clone();
    let kind = c.info.kind;
    let chip = crate::ux::press::pressable_link(
        id,
        el,
        crate::ux::press::KeyRoute::Nav("Full palette: Open reference by number"),
        move |ev, window, cx| {
            if let Some(run) = &on_pr
                && let Some(target) = chip_target(kind, &link, &ev.modifiers(), crate::keys::mac())
            {
                run(target, window, cx);
            } else {
                open_link(&link, None, window, cx);
            }
        },
    );
    crate::ux::press::tip(chip, chip_tip(c)).into_any_element()
}

fn file_chip(t: &Theme, id: ElementId, link: &FileLink, written: &str, selected: bool, open: OpenFile) -> AnyElement {
    use crate::ux::press::{KeyRoute, child_id, pressable_link, truncated};
    let label = div().text_color(t.accent).font_family(mono_family()).child(link.label.clone());
    let el = div().when(selected, |d| d.bg(t.text_selection)).child(truncated(
        child_id(id.clone(), "location"),
        label,
        written.to_owned(),
    ));
    let (path, line) = (link.path.clone(), link.line);
    pressable_link(id, el, KeyRoute::Command("/open"), move |_, w, cx| open(&path, line, w, cx))
        .debug_selector(|| "markdown-file-reference".into())
        .into_any_element()
}

fn chip_target(kind: RefKind, url: &str, mods: &gpui::Modifiers, mac: bool) -> Option<mu_base::prlink::PrTarget> {
    if matches!(kind, RefKind::Pr(_)) && !(if mac { mods.platform } else { mods.control }) {
        mu_base::prlink::parse_pr_url(url)
    } else {
        None
    }
}

/// The run of text `sty` makes, `len` bytes long.
fn run(t: &Theme, look: Look, sty: Sty, len: usize) -> TextRun {
    let linked = sty.link || sty.url != 0;
    let color = if linked { t.accent } else { look.color };
    let mut f = font(if sty.code { mono_family() } else { sans() });
    f.weight = if sty.bold { look.bold } else { look.weight };
    if sty.italic || look.italic {
        f = f.italic();
    }
    TextRun {
        len,
        font: f,
        color,
        background_color: sty.code.then_some(t.code_bg),
        underline: linked.then_some(UnderlineStyle {
            thickness: px(metrics::DIVIDER),
            color: Some(t.accent),
            wavy: false,
        }),
        strikethrough: sty.strike.then_some(StrikethroughStyle { thickness: px(metrics::DIVIDER), color: Some(color) }),
    }
}

fn quote(t: &Theme, alert: Option<Alert>, mut inner: Vec<AnyElement>) -> AnyElement {
    let color = if let Some(kind) = alert {
        let (label, glyph, color) = match kind {
            Alert::Note => ("Note", Icon::Info, t.accent),
            Alert::Tip => ("Tip", Icon::Sparkles, t.ok),
            Alert::Important => ("Important", Icon::CircleAlert, t.merged),
            Alert::Warning => ("Warning", Icon::TriangleAlert, t.warn),
            Alert::Caution => ("Caution", Icon::CircleX, t.err),
        };
        let heading = text(t, ty::HEADLINE)
            .flex()
            .items_center()
            .gap(pt(metrics::GRID))
            .text_color(color)
            .child(icon(glyph, ty::HEADLINE, color))
            .child(label)
            .debug_selector(|| "markdown-callout".into());
        inner.insert(0, heading.into_any_element());
        color
    } else {
        t.border
    };
    div()
        .flex()
        .w_full()
        .min_w_0()
        .gap(pt(metrics::PAD))
        .child(div().flex_none().w(pt(2.0)).rounded(pt(1.0)).bg(color))
        .child(div().flex_1().min_w_0().child(stack(inner, metrics::STACK)))
        .into_any_element()
}

/// Where in a text a pointer position is, as a byte offset of the whole text; whether the button went down.
type OffsetAt = Rc<dyn Fn(Point<Pixels>, bool) -> usize>;

/// GPUI paints each row of a centred or right-aligned text `shift` of its spare width to the right but hit-tests it as
/// left-aligned, so that is taken off `pos` first.
fn index_in_aligned(layout: &TextLayout, mut pos: Point<Pixels>, shift: f32) -> usize {
    if shift > 0.0
        && let Some(line) = layout.line_layout_for_index(0)
    {
        let bounds = layout.bounds();
        let row = ((pos.y - bounds.top()) / layout.line_height()).max(0.0) as usize;
        let row = row.min(line.wrap_boundaries.len());
        let x = |wrap: &gpui::WrapBoundary| line.unwrapped_layout.runs[wrap.run_ix].glyphs[wrap.glyph_ix].position.x;
        let start = row.checked_sub(1).map_or(Pixels::default(), |i| x(&line.wrap_boundaries[i]));
        let end = line.wrap_boundaries.get(row).map_or(line.unwrapped_layout.width, x);
        pos.x -= (bounds.size.width - (end - start)) * shift;
    }
    index_in(layout, pos)
}

/// The byte of the text `layout` holds nearest `pos`.
fn index_in(layout: &TextLayout, pos: Point<Pixels>) -> usize {
    match layout.index_for_position(pos) {
        Ok(i) | Err(i) => i,
    }
}

/// The part of `selected` (bytes of a text) that falls in `item`, as bytes of the item.
fn item_selection(selected: Option<&Range<usize>>, item: &Range<usize>) -> Option<Range<usize>> {
    let s = selected?;
    let (lo, hi) = (s.start.max(item.start), s.end.min(item.end));
    (lo < hi).then(|| lo - item.start..hi - item.start)
}

/// `el`, a part of the text `text` of `span`, reports presses and drags over it through `select`.
fn attach_text_select(el: Div, span: u64, text: Rc<str>, at: OffsetAt, select: Option<&TextSelect>) -> Div {
    let Some(sel) = select else { return el };
    let span = sel.base + span;
    sel.spans.lines.borrow_mut().insert(span, RenderedSpan { text: text.clone(), ..Default::default() });
    let on_down = sel.on_touch.clone();
    let on_move = sel.on_touch.clone();
    let at_down = at.clone();
    let text_down = text.clone();
    crate::ux::press::surface_down(el, move |ev, window, cx| {
        let offset = clamp_char_boundary(&text_down, at_down(ev.position, true));
        let word = word_range(&text_down, offset);
        on_down(TextTouch::Down { span, offset, click_count: ev.click_count, word, len: text_down.len() }, window, cx);
        cx.stop_propagation();
    })
    .on_mouse_move(move |ev, window, cx| {
        if ev.pressed_button == Some(MouseButton::Left) {
            let offset = clamp_char_boundary(&text, at(ev.position, false));
            let word = word_range(&text, offset);
            on_move(TextTouch::Over { span, offset, word, len: text.len() }, window, cx);
            cx.stop_propagation();
        }
    })
}

struct CodeSection {
    label: String,
    lines: Vec<Vec<Span>>,
}

thread_local! {
    static HIGHLIGHTED: memo::Memo<Vec<CodeSection>> = memo::Memo::default();
}

fn highlighted(lang: &str, body: &str) -> Rc<Vec<CodeSection>> {
    HIGHLIGHTED.with(|m| {
        m.get(memo::key(&[&lang, &body]), body.len(), || {
            if diffview::is_diff_language(lang.split_whitespace().next().unwrap_or("")) {
                return diffview::fence_sections(lang, body)
                    .into_iter()
                    .map(|section| CodeSection {
                        label: section.path.unwrap_or("diff").to_owned(),
                        lines: section.lines,
                    })
                    .collect();
            }
            let found = if lang.is_empty() { None } else { syntax().highlight(body, lang) };
            let lines = found.unwrap_or_else(|| body.lines().map(|l| vec![Span::new(l)]).collect());
            vec![CodeSection { label: lang.to_owned(), lines }]
        })
    })
}

/// One line of code: its spans in their roles' colours, the text colour where a span has no role.
fn code_line(t: &Theme, spans: &[Span], sel: Option<Range<usize>>) -> StyledText {
    let s: String = spans.iter().map(|p| p.text.as_str()).collect();
    if s.is_empty() {
        return StyledText::new(" ");
    }
    let mut runs: Vec<TextRun> = spans
        .iter()
        .filter(|p| !p.text.is_empty())
        .map(|p| {
            let mut f = font(mono_family());
            if p.attrs.has(Attrs::BOLD) {
                f.weight = FontWeight::BOLD;
            }
            if p.attrs.has(Attrs::ITALIC) {
                f = f.italic();
            }
            let color = p.fg.map_or(t.text, |r| roles::color(t, r));
            TextRun { len: p.text.len(), font: f, color, background_color: None, underline: None, strikethrough: None }
        })
        .collect();
    if let Some(r) = sel {
        let lo = clamp_char_boundary(&s, r.start);
        let hi = clamp_char_boundary(&s, r.end);
        runs = apply_selection_bg(runs, lo..hi, t.text_selection);
    }
    StyledText::new(s).with_runs(runs)
}

/// Blocks in a column, `gap` apart.
fn stack(kids: Vec<AnyElement>, gap: f32) -> Div {
    div().flex().flex_col().gap(pt(gap)).w_full().min_w_0().children(kids)
}

fn key(src: &str) -> u64 {
    let mut h = DefaultHasher::new();
    src.hash(&mut h);
    h.finish()
}

fn markdown_link(url: &str, in_session: bool) -> Option<Arc<str>> {
    (style::link_ok(url) || file_url_path(url).is_some() || (in_session && session_file_path(url).is_some()))
        .then(|| Arc::from(url))
}

/// A markdown link URL that is a web page.
fn web_link(url: &str) -> Option<Arc<str>> {
    (mu_front::open::web_page(url) && style::link_ok(url)).then(|| Arc::from(url))
}

fn allow_file_path(path: PathBuf) -> Option<PathBuf> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    (!crate::session::open::NEVER_OPEN.contains(&ext.as_str())).then_some(path)
}

/// The local path of a `file:///` or `file://localhost/` URL, refusing executable extensions.
fn file_url_path(url: &str) -> Option<PathBuf> {
    style::file_url_path(url).and_then(allow_file_path)
}

/// A bare filesystem path (absolute, `~/…`, or relative) in a session reply, refusing executable extensions.
fn session_file_path(url: &str) -> Option<PathBuf> {
    style::local_link_path(url).and_then(allow_file_path)
}

fn open_link(url: &str, open_path: Option<&OpenPath>, window: &mut Window, cx: &mut App) {
    if let Some(path) = file_url_path(url) {
        if let Some(open) = open_path {
            open(path, window, cx);
        } else {
            cx.open_with_system(&path);
        }
    } else if let Some(open) = open_path
        && let Some(path) = session_file_path(url)
    {
        open(path, window, cx);
    } else {
        cx.open_url(url);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, Entity, IntoElement, Modifiers, Render, TestAppContext, VisualTestContext};

    struct Doc {
        md: Markdown,
        refs: Option<Rc<Refs>>,
        spans: RenderedText,
        anchor: Option<TextPos>,
        range: Option<TextRange>,
    }

    impl Render for Doc {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let this = cx.entity();
            let on_touch: OnTextTouch = Rc::new(move |touch, _, cx| {
                this.update(cx, |d, cx| {
                    match touch {
                        TextTouch::Down { span, offset, .. } => d.anchor = Some(TextPos { span, offset }),
                        TextTouch::Over { span, offset, .. } => {
                            d.range = d.anchor.map(|a| TextRange::ordered(a, TextPos { span, offset }));
                        }
                    }
                    cx.notify();
                });
            });
            let selection = self.range.map(|range| (range, self.spans.clone()));
            self.spans = RenderedText::default();
            let select = TextSelect::new(selection, on_touch, self.spans.clone());
            let style = Style { linked: true, muted: false, refs: self.refs.clone() };
            div().w(px(320.0)).child(view_selectable(&Theme::build(0), &self.md, style, Some(select), None))
        }
    }

    fn open(cx: &mut TestAppContext, src: String) -> (Entity<Doc>, &mut VisualTestContext) {
        let (doc, vcx) = cx.add_window_view(|_, _| Doc {
            md: Markdown::new(src),
            refs: None,
            spans: RenderedText::default(),
            anchor: None,
            range: None,
        });
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        (doc, vcx)
    }

    fn drag(vcx: &mut VisualTestContext, doc: &Entity<Doc>, from: Point<Pixels>, to: Point<Pixels>) -> String {
        let none = Modifiers::none();
        vcx.simulate_mouse_down(from, MouseButton::Left, none);
        vcx.simulate_mouse_move(to, MouseButton::Left, none);
        vcx.simulate_mouse_up(to, MouseButton::Left, none);
        doc.read_with(vcx, |d, _| d.spans.extract(d.range.expect("a drag selects")))
    }

    #[gpui::test]
    fn a_long_line_of_code_wraps_and_copies_unbroken(cx: &mut TestAppContext) {
        let line = format!("curl https://example.com/{}", "a".repeat(200));
        let (doc, vcx) = open(cx, format!("```sh\n{line}\n\ndone\n```"));
        let long = vcx.debug_bounds("markdown-code-line-0").expect("the long line");
        let last = vcx.debug_bounds("markdown-code-line-2").expect("the last line");
        assert!(long.size.height >= last.size.height * 3.0, "the long line wraps: {long:?} {last:?}");
        assert!(long.right() <= px(320.0), "inside the document: {long:?}");

        let start = gpui::point(long.left() + px(1.0), long.top() + px(1.0));
        let into = drag(vcx, &doc, start, gpui::point(long.left() + px(1.0), long.bottom() - px(1.0)));
        assert!(line.starts_with(&into) && into.len() > 100, "a drag reaches the last row: {into:?}");

        let all = drag(vcx, &doc, start, gpui::point(last.right() - px(1.0), last.center().y));
        assert_eq!(all, format!("{line}\n\ndone"));
    }

    #[gpui::test]
    fn a_long_url_next_to_a_reference_chip_wraps_inside_the_paragraph(cx: &mut TestAppContext) {
        let (_svc, refs) = refs();
        let url = format!("https://example.org/{}", "a".repeat(200));
        let (doc, vcx) = open(cx, format!("#214 {url}"));
        doc.update(vcx, |d, cx| {
            d.refs = Some(refs);
            cx.notify();
        });
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        let link = vcx.debug_bounds("markdown-chip-row-link").expect("link beside a chip");
        assert!(link.right() <= px(320.) && link.size.height > px(60.), "{link:?}");
        let inset = gpui::point(px(1.), px(1.));
        assert_eq!(drag(vcx, &doc, link.origin + inset, link.bottom_right() - inset), url);
    }

    #[gpui::test]
    fn a_selection_in_a_right_aligned_cell_starts_where_it_is_pressed(cx: &mut TestAppContext) {
        let (doc, vcx) = open(cx, "| n |\n|--:|\n| abc def |".into());
        let cell = vcx.debug_bounds("markdown-cell-1-0").expect("the body cell");
        let from = gpui::point(cell.right() - px(1.0), cell.center().y);
        let copied = drag(vcx, &doc, from, gpui::point(cell.left() + px(1.0), cell.center().y));
        assert_eq!(copied, "abc de");
    }

    #[test]
    fn pr_chip_clicks_distinguish_github_from_the_panel() {
        let pr = RefKind::Pr(mu_front::github::PrState::Open);
        let url = "https://github.com/acme/mu/pull/214";
        let plain = gpui::Modifiers::none();
        assert_eq!(chip_target(pr, url, &plain, true).unwrap().number, 214);
        assert_eq!(chip_target(pr, url, &plain, false).unwrap().number, 214);
        assert!(chip_target(pr, url, &gpui::Modifiers { platform: true, ..plain }, true).is_none());
        assert!(chip_target(pr, url, &gpui::Modifiers { control: true, ..plain }, false).is_none());
        assert!(chip_target(RefKind::Commit, url, &plain, true).is_none());
    }

    /// The inline run of the first paragraph of `src`.
    fn inline_of(src: &str, linked: bool) -> Inline {
        inline_with(src, linked, false, None)
    }

    fn inline_with(src: &str, linked: bool, web_only: bool, refs: Option<Rc<Refs>>) -> Inline {
        let md = Markdown::new(src);
        let t = Theme::build(0);
        let mut cur = Cur {
            t: &t,
            ev: &md.doc.0,
            pos: 1,
            linked,
            web_only,
            refs,
            look: Look::body(&t, false),
            key: 0,
            para: 0,
            select: None,
            path: None,
            file: None,
        };
        cur.inline()
    }

    /// The references of `acme/mu` as a session has them: #214 an open PR, #7 nothing, #9 not asked about yet.
    fn refs() -> (mu_front::github::PrService, Rc<Refs>) {
        use mu_front::github::{PrService, PrState, RefKey, Repo};
        let svc = PrService::fixed();
        let repo = Repo::github("acme", "mu");
        let pr = RefInfo {
            kind: RefKind::Pr(PrState::Open),
            title: "Draw chips".into(),
            url: "https://github.com/acme/mu/pull/214".into(),
        };
        svc.set_ref(RefKey::number(&repo, 214), RefState::Resolved(pr));
        svc.set_ref(RefKey::number(&repo, 7), RefState::Missing);
        let scope = svc.scope(Some(repo), None);
        (svc, Refs::new(scope))
    }

    #[test]
    fn a_reference_that_exists_is_a_chip_and_one_that_does_not_stays_text() {
        let (_svc, refs) = refs();
        let p = inline_with("see #214, #7 and #9", true, false, Some(refs.clone()));
        assert_eq!(p.chips.len(), 1);
        assert_eq!(p.chips[0].info.title, "Draw chips");
        let chipped: Vec<&str> = {
            let mut at = 0;
            let mut out = Vec::new();
            for s in &p.segs {
                if s.sty.chip != 0 {
                    out.push(&p.text[at..at + s.len]);
                }
                at += s.len;
            }
            out
        };
        assert_eq!(chipped, ["#214"]);
        assert!(refs.take_waiting(), "#9 has no answer yet, so the text is drawn again when it comes");
        assert!(!refs.take_waiting(), "asked once");
    }

    #[test]
    fn references_in_code_or_in_a_link_are_left_alone() {
        let (_svc, refs) = refs();
        assert!(inline_with("run `git show #214`", true, false, Some(refs.clone())).chips.is_empty());
        assert!(inline_with("[#214](https://example.com)", true, false, Some(refs.clone())).chips.is_empty());
        assert!(inline_with("see #214", false, false, Some(refs)).chips.is_empty(), "no chips where links are off");
    }

    #[test]
    fn a_pr_url_is_a_chip_and_not_also_a_link() {
        let (_svc, refs) = refs();
        let p = inline_with("fixed in https://github.com/acme/mu/pull/214 today", true, false, Some(refs));
        assert_eq!(p.chips.len(), 1);
        assert_eq!(p.chips[0].display.as_deref(), Some("#214"));
        assert_eq!(p.chips[0].link, "https://github.com/acme/mu/pull/214");
        assert!(urls(&p).is_empty());
    }

    fn selected_text(md: &Markdown, linked: bool, refs: Option<&Refs>, range: TextRange) -> String {
        rendered_text(md, linked, refs).extract(range)
    }

    #[test]
    fn copying_a_reply_with_references_preserves_blank_code_lines() {
        let (_svc, refs) = refs();
        let md = Markdown::new("```bash\none\n\ntwo\n```");
        let range = TextRange::ordered(TextPos { span: 2, offset: 0 }, TextPos { span: 4, offset: 3 });
        assert_eq!(selected_text(&md, true, Some(&refs), range), "one\n\ntwo");
    }

    #[test]
    fn a_selection_over_a_chip_copies_what_the_chip_says() {
        let (_svc, refs) = refs();
        let md = Markdown::new("fixed in https://github.com/acme/mu/pull/214 and #214 today");
        let all = TextRange::ordered(TextPos { span: 1, offset: 0 }, TextPos { span: 1, offset: md.src.len() });
        assert_eq!(selected_text(&md, true, Some(&*refs), all), "fixed in #214 and #214 today");
        assert_eq!(selected_text(&md, true, None, all), md.src, "without references the URL is the text");
        let inner = TextRange::ordered(TextPos { span: 1, offset: 9 }, TextPos { span: 1, offset: 44 });
        assert_eq!(selected_text(&md, true, Some(&*refs), inner), "#214");
        assert!(!refs.take_waiting(), "copying asks nothing of the document's own redraw");
    }

    #[test]
    fn a_selection_is_cut_to_each_item_of_a_line_it_covers() {
        assert_eq!(item_selection(Some(&(4..12)), &(0..6)), Some(4..6));
        assert_eq!(item_selection(Some(&(4..12)), &(6..10)), Some(0..4));
        assert_eq!(item_selection(Some(&(4..12)), &(12..14)), None);
        assert_eq!(item_selection(None, &(0..6)), None);
    }

    #[test]
    fn words_break_after_their_spaces_and_newlines_stand_alone() {
        assert_eq!(words("a bc  d"), ["a ", "bc  ", "d"]);
        assert_eq!(words(" x\ny "), [" ", "x", "\n", "y "]);
        assert!(words("").is_empty());
    }

    #[test]
    fn a_chip_tooltip_says_the_title_the_place_and_the_state() {
        let (_svc, refs) = refs();
        let p = inline_with("#214", true, false, Some(refs));
        assert_eq!(chip_tip(&p.chips[0]), "Draw chips\nacme/mu #214 · Open");
        assert_eq!(
            place_of("https://github.com/acme/mu/commit/a1b2c3d4e5f6#diff").as_deref(),
            Some("acme/mu @ a1b2c3d")
        );
    }

    #[test]
    fn word_range_selects_identifiers_and_punctuation() {
        let s = "hello world_42, next!";
        assert_eq!(&s[word_range(s, 1)], "hello");
        assert_eq!(&s[word_range(s, 8)], "world_42");
        assert_eq!(&s[word_range(s, 14)], ",");
        assert_eq!(&s[word_range(s, 5)], " ");
    }

    #[test]
    fn selecting_across_an_alert_and_a_diff_copies_the_body_and_the_raw_patch() {
        let patch = "--- a/src/file.rs\n+++ b/src/file.rs\n@@ -1 +1 @@\n-old()\n+new()";
        let md = Markdown::new(format!("> [!WARNING]\n> Keep the **backup**.\n\n```diff\n{patch}\n```\n\nAfter."));
        let range = TextRange::ordered(TextPos { span: 1, offset: 0 }, TextPos { span: 8, offset: 6 });
        assert_eq!(selected_text(&md, true, None, range), format!("Keep the backup.\n{patch}\nAfter."));
        let sections = highlighted("diff", patch);
        assert_eq!(sections[0].label, "src/file.rs");
        assert_eq!(sections[0].lines[3][0].fg, Some(style::Role::Removed));
        assert_eq!(sections[0].lines[4][0].fg, Some(style::Role::Added));
    }

    #[test]
    fn a_file_chip_displays_a_compact_label_but_keeps_its_full_text_and_target() {
        let mut p = inline_of(
            "See `src/file.rs:12:3` or docs/readme.md:4, not `cat src/file.rs:5` or [log.rs:6](https://example.com).",
            true,
        );
        p.link_files();
        let files = p.files.iter().map(|f| (f.label.as_str(), f.path.as_str(), f.line)).collect::<Vec<_>>();
        assert_eq!(files, [("file.rs:12:3", "src/file.rs", 12), ("readme.md:4", "docs/readme.md", 4)]);
        assert_eq!(&p.text[4..20], "src/file.rs:12:3");
    }

    #[test]
    fn selected_text_slices_single_and_multi_paragraph_ranges() {
        let md = Markdown::new("First paragraph here.\n\nSecond **bold** line.");
        let one = selected_text(
            &md,
            true,
            None,
            TextRange::ordered(TextPos { span: 1, offset: 6 }, TextPos { span: 1, offset: 15 }),
        );
        assert_eq!(one, "paragraph");
        let across = selected_text(
            &md,
            true,
            None,
            TextRange::ordered(TextPos { span: 1, offset: 16 }, TextPos { span: 2, offset: 11 }),
        );
        assert_eq!(across, "here.\nSecond bold");
    }

    fn urls(p: &Inline) -> Vec<String> {
        p.clicks().into_iter().map(|(_, u)| u.to_string()).collect()
    }

    #[test]
    fn links_and_bare_urls_are_clickable_when_linked() {
        let p = inline_of("a **b** [c](https://x.y/z) d https://e.f", true);
        assert_eq!(p.text, "a b c d https://e.f");
        assert_eq!(urls(&p), ["https://x.y/z", "https://e.f"]);
    }

    #[test]
    fn code_and_unlinked_text_hold_no_clicks() {
        assert!(urls(&inline_of("`https://a.b`", true)).is_empty());
        assert!(urls(&inline_of("https://c.d", false)).is_empty());
    }

    #[test]
    fn a_link_text_that_is_its_url_is_clicked_once() {
        let p = inline_of("[https://a.b](https://a.b)", true);
        assert_eq!(urls(&p), ["https://a.b"]);
    }

    #[test]
    fn an_artifact_document_clicks_only_web_pages() {
        let src = "[a](https://x.y/z) [b](file:///etc/hosts.txt) [c](http://h/p) [d](javascript:alert(1))";
        assert_eq!(urls(&inline_with(src, true, true, None)), ["https://x.y/z", "http://h/p"]);
        assert_eq!(urls(&inline_with(src, true, false, None)).len(), 3, "the transcript still opens a local file");
    }

    #[test]
    fn file_links_in_replies_but_not_web_only_documents() {
        let src = "[View screenshot](ios/build/screenshots/iphone.png) [Rack](</home/user/G3-v3.stl>) [iPad](file:///tmp/ipad.png)";
        assert_eq!(session_file_path("shots/my%20image.PNG?raw#x"), Some(PathBuf::from("shots/my image.PNG")));
        assert_eq!(
            session_file_path("/home/user/models/rack-v3.stl"),
            Some(PathBuf::from("/home/user/models/rack-v3.stl"))
        );
        assert_eq!(session_file_path("~/models/rack-v3.step"), Some(PathBuf::from("~/models/rack-v3.step")));
        assert_eq!(
            session_file_path("/tmp/2026-12-30T19:30:00.png"),
            Some(PathBuf::from("/tmp/2026-12-30T19:30:00.png"))
        );
        for bad in [
            "",
            "#overview",
            "?tab=1",
            "/",
            ".",
            "..",
            "javascript:x.png",
            "mailto:a@b.com",
            "//host/x.png",
            "%2Fetc/x.png",
            "a%00.png",
            "a%0ab.png",
            "x.sh",
            "/tmp/run.sh",
            "x.png.command",
            "/Applications/Evil.app",
        ] {
            assert!(session_file_path(bad).is_none(), "{bad:?}");
        }
        assert!(urls(&inline_with(src, true, true, None)).is_empty());
        let t = Theme::build(0);
        let md = Markdown::new(src);
        let mut cur = Cur {
            t: &t,
            ev: &md.doc.0,
            pos: 1,
            linked: true,
            web_only: false,
            refs: None,
            look: Look::body(&t, false),
            key: 0,
            para: 0,
            select: None,
            path: Some(Rc::new(|_, _, _| {})),
            file: None,
        };
        assert_eq!(
            urls(&cur.inline()),
            ["ios/build/screenshots/iphone.png", "/home/user/G3-v3.stl", "file:///tmp/ipad.png"]
        );
    }

    #[test]
    fn local_file_links_are_clickable_and_resolve_paths() {
        let p = inline_of("[sheet](file:///tmp/my%20dir/contact-sheet.png#L10-L20)", true);
        assert_eq!(urls(&p), ["file:///tmp/my%20dir/contact-sheet.png#L10-L20"]);
        assert_eq!(
            file_url_path("file:///tmp/my%20dir/contact-sheet.png#L10-L20"),
            Some(PathBuf::from("/tmp/my dir/contact-sheet.png"))
        );
        assert_eq!(file_url_path("file://localhost/tmp/a.rs?x=1#L2"), Some(PathBuf::from("/tmp/a.rs")));
        for bad in [
            "file://remote.host/share/a.png",
            "file:///Applications/Evil.app",
            "file:///tmp/run.command",
            "file:///tmp/a%00b.png",
            "file:///tmp/a\nb.png",
            "javascript:alert(1)",
        ] {
            assert!(markdown_link(bad, true).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn selection_after_rendered_mermaid_matches_prose_span_numbering() {
        let valid = Markdown::new("Intro\n\n```mermaid\nflowchart LR\n  A --> B\n```\n\nConclusion");
        // Span 1 = Intro, span 2 = code block id (no line spans when rendered), span 3 = Conclusion.
        let range = TextRange::ordered(TextPos { span: 3, offset: 0 }, TextPos { span: 3, offset: "Conclusion".len() });
        assert_eq!(selected_text(&valid, false, None, range), "Conclusion");

        let invalid = Markdown::new("Intro\n\n```mermaid\nnot a diagram\n```\n\nConclusion");
        // Span 1 = Intro, span 2 = code block id, span 3 = code line, span 4 = Conclusion.
        let range = TextRange::ordered(TextPos { span: 4, offset: 0 }, TextPos { span: 4, offset: "Conclusion".len() });
        assert_eq!(selected_text(&invalid, false, None, range), "Conclusion");
    }
}
