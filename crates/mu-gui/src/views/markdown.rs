//! A markdown document as elements: the model's replies, thinking, a prompt, a document. Reads `Markdown.doc`'s
//! events (`mu_front::text::doc`) and lays them out natively, so text reflows with the tile's width.
use super::{Icon, card, icon, memo, meta, mono, prose, roles, separator, small, text};
use crate::theme::{Theme, metrics, mono as mono_family, sans, ty};
use gpui::prelude::*;
use gpui::{
    AnyElement, Div, ElementId, FontWeight, Hsla, StrikethroughStyle, StyledText, TextRun, UnderlineStyle, div, font,
    px,
};
use mu_front::style::{self, Attrs, Span};
use mu_front::text::doc::{Align, Close, Ev, Open};
use mu_front::text::highlight::Syntax;
use mu_front::text::markdown::{Markdown, links};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;
use std::sync::{Arc, LazyLock};

pub struct Style {
    /// Links and bare URLs are clickable.
    pub linked: bool,
    /// Thinking: secondary text.
    pub muted: bool,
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
    let mut cur = Cur {
        t,
        ev: &md.doc.0,
        pos: 0,
        linked: style.linked,
        look: Look::body(t, style.muted),
        key: key(&md.src),
        para: 0,
    };
    let mut blocks = Vec::new();
    while cur.pos < cur.ev.len() {
        blocks.extend(cur.blocks());
        cur.pos += 1; // a stray End
    }
    let gap = if style.muted { metrics::STACK } else { metrics::PARA_GAP };
    let base = if style.muted { meta(t) } else { prose(t) };
    base.flex().flex_col().w_full().min_w_0().gap(px(gap)).children(blocks).into_any_element()
}

/// Walks a document's events and builds its elements, each container consuming its own events.
struct Cur<'a> {
    t: &'a Theme,
    ev: &'a [(Ev, Range<usize>)],
    pos: usize,
    linked: bool,
    /// How the text of the blocks being built looks.
    look: Look,
    /// Keys the ids of clickable texts, per document, so two texts never share a hit-test state.
    key: u64,
    /// Texts laid out so far: with `key`, each text's id is its own.
    para: u64,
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
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Seg {
    len: usize,
    sty: Sty,
}

/// A paragraph's text as one string, its runs of one style each, and the URLs its clickable runs open.
#[derive(Default)]
struct Inline {
    text: String,
    segs: Vec<Seg>,
    urls: Vec<Arc<str>>,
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
            self.segs = split(&self.segs, &marks);
        }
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

/// Whether a code or link run overlaps `r`.
fn covered(segs: &[Seg], r: &Range<usize>) -> bool {
    let mut at = 0;
    for s in segs {
        let end = at + s.len;
        if at < r.end && r.start < end && (s.sty.code || s.sty.link) {
            return true;
        }
        at = end;
    }
    false
}

/// `segs` cut where the marked ranges start and end; the text of a marked range takes its URL.
fn split(segs: &[Seg], marks: &[(Range<usize>, u32)]) -> Vec<Seg> {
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
            if let Some((_, url)) = marks.iter().find(|(r, _)| r.start <= a && a < r.end) {
                sty = Sty { link: true, url: *url, ..sty };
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
                Ev::Start(Open::BlockQuote) => {
                    self.pos += 1;
                    let saved = self.look;
                    self.look = Look::quote(self.t);
                    let inner = self.blocks();
                    self.look = saved;
                    self.close();
                    out.push(quote(self.t, inner));
                }
                Ev::Start(Open::CodeBlock(lang)) => {
                    self.pos += 1;
                    let body = self.code_body();
                    self.para += 1;
                    let id = crate::ux::press::item_id2("md-code", self.key as usize, self.para as usize);
                    out.push(code_block(self.t, id, lang, &body));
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
                        && let Some(u) = style::link(url)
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
            out.link_bare();
        }
        out
    }

    /// A paragraph, or nothing when it has no text.
    fn para(&mut self, p: Inline) -> Option<AnyElement> {
        if p.text.is_empty() {
            return None;
        }
        let look = self.look;
        Some(self.text_el(p, look))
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
                .pt(px(metrics::GRID))
                .min_w_0()
                .child(self.text_el(p, look))
                .into_any_element(),
        )
    }

    /// A text as one element: its runs, and its links clickable.
    fn text_el(&mut self, p: Inline, look: Look) -> AnyElement {
        if p.text.is_empty() {
            return div().min_w_0().child(StyledText::new(" ")).into_any_element();
        }
        let t = self.t;
        let runs = p.segs.iter().map(|s| run(t, look, s.sty, s.len)).collect::<Vec<_>>();
        let clicks = p.clicks();
        let styled = StyledText::new(p.text).with_runs(runs);
        self.para += 1;
        if clicks.is_empty() {
            return div().min_w_0().child(styled).into_any_element();
        }
        let (ranges, urls): (Vec<_>, Vec<_>) = clicks.into_iter().unzip();
        let id = crate::ux::press::item_id2("md-text", self.key as usize, self.para as usize);
        let clickable = crate::ux::press::link_text(id, styled, ranges, move |i, _, cx| cx.open_url(&urls[i]));
        div().min_w_0().child(clickable).into_any_element()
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
        let width = px(ty::PROSE.size
            * match (task, marker) {
                (None, Marker::Number(_)) => NUMBER_CH,
                _ => BULLET_CH,
            });
        let mark = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_end()
            .h(px(ty::PROSE.line))
            .w(width)
            .pr(px(metrics::STACK))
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
            let mut r = div().flex().w_full().min_w_0().gap(px(metrics::COLUMN)).py(px(metrics::GRID));
            for (k, cell) in cells.into_iter().enumerate() {
                let c = div().flex_1().min_w_0();
                let c = match aligns.get(k) {
                    Some(Align::Center) => c.text_center(),
                    Some(Align::Right) => c.text_right(),
                    _ => c,
                };
                r = r.child(c.child(self.text_el(cell, look)));
            }
            col = col.child(r);
        }
        col.into_any_element()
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

/// A quote: a subtle vertical rail down its left edge, its blocks in the secondary tone.
fn quote(t: &Theme, inner: Vec<AnyElement>) -> AnyElement {
    div()
        .flex()
        .w_full()
        .min_w_0()
        .gap(px(metrics::PAD))
        .child(div().flex_none().w(px(2.0)).rounded(px(1.0)).bg(t.border))
        .child(div().flex_1().min_w_0().child(stack(inner, metrics::STACK)))
        .into_any_element()
}

/// A code block: a bordered two-part card with a compact language header and a recessed code well, highlighted when
/// the language is known.
fn code_block(t: &Theme, id: ElementId, lang: &str, body: &str) -> AnyElement {
    let lines = highlighted(lang, body);
    let mut code = mono(t).flex().flex_col();
    for (i, line) in lines.iter().enumerate() {
        let full: String = line.iter().map(|s| s.text.as_str()).collect();
        code = code.child(crate::ux::press::truncated(
            crate::ux::press::child_id(id.clone(), i.to_string()),
            div().flex_none().child(code_line(t, line)),
            full,
        ));
    }
    let well = div().w_full().min_w_0().bg(t.well).px(px(metrics::PAD)).py(px(10.0)).child(code);
    let mut out = card(t).w_full().min_w_0().overflow_hidden();
    if !lang.is_empty() {
        out = out
            .child(small(t).text_color(t.tertiary).px(px(metrics::PAD)).py(px(metrics::GRID)).child(lang.to_string()))
            .child(separator(t));
    }
    out.child(well).into_any_element()
}

thread_local! {
    static HIGHLIGHTED: memo::Memo<Vec<Vec<Span>>> = memo::Memo::default();
}

/// The lines of `body` as spans, highlighted when `lang` is known. Highlighting is the costly part of a code block,
/// and a frame draws the same blocks again, so the lines are kept (`memo`).
fn highlighted(lang: &str, body: &str) -> Rc<Vec<Vec<Span>>> {
    HIGHLIGHTED.with(|m| {
        m.get(memo::key(&[&lang, &body]), body.len(), || {
            let found = if lang.is_empty() { None } else { syntax().highlight(body, lang) };
            found.unwrap_or_else(|| body.lines().map(|l| vec![Span::new(l)]).collect())
        })
    })
}

/// One line of code: its spans in their roles' colours, the text colour where a span has no role.
fn code_line(t: &Theme, spans: &[Span]) -> StyledText {
    let s: String = spans.iter().map(|p| p.text.as_str()).collect();
    if s.is_empty() {
        return StyledText::new(" ");
    }
    let runs = spans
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
    StyledText::new(s).with_runs(runs)
}

/// Blocks in a column, `gap` apart.
fn stack(kids: Vec<AnyElement>, gap: f32) -> Div {
    div().flex().flex_col().gap(px(gap)).w_full().min_w_0().children(kids)
}

fn key(src: &str) -> u64 {
    let mut h = DefaultHasher::new();
    src.hash(&mut h);
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The inline run of the first paragraph of `src`.
    fn inline_of(src: &str, linked: bool) -> Inline {
        let md = Markdown::new(src);
        let t = Theme::build(0);
        let mut cur = Cur { t: &t, ev: &md.doc.0, pos: 1, linked, look: Look::body(&t, false), key: 0, para: 0 };
        cur.inline()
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
}
