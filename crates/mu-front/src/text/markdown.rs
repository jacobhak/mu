//! Markdown to styled transcript lines. Tolerates incomplete input (streaming).

use std::ops::Range;
#[cfg(feature = "local-host")]
use std::path::Path;
use std::sync::Arc;

use pulldown_cmark::{Alignment, BlockQuoteKind, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use unicode_width::UnicodeWidthChar;

use crate::github::{RefKind, RefSource, link_references};
use crate::layout::{DiagramFn, LayoutCx};
use crate::style::{self, Attrs, Line, Role, Span, wrap};
use crate::text::diffview;
use crate::text::doc::{Alert, Doc, Ev};
use crate::text::highlight::Syntax;
use crate::text::location::file_references;
use mu_base::text::sanitize;
use serde::{Deserialize, Serialize};

/// A character's style: a foreground role and attributes.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Sty {
    pub fg: Option<Role>,
    pub attrs: Attrs,
}

impl Sty {
    fn with(self, a: Attrs) -> Sty {
        Sty { attrs: self.attrs.with(a), ..self }
    }
}

/// Role `r` as a foreground style.
fn key(r: Role) -> Sty {
    Sty { fg: Some(r), attrs: Attrs::default() }
}

fn heading_style() -> Sty {
    key(Role::Heading).with(Attrs::BOLD)
}

/// A styled character; the working unit before lines are formed. The third part says where it links
/// to: 0 for nowhere, else 1 + the index into the renderer's link list.
type Ch = (char, Sty, Link);
type Link = u32;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Para,
    /// Bare inline run inside a tight list item.
    Tight,
    List,
    Other,
}

const OPTS: Options = Options::ENABLE_TABLES
    .union(Options::ENABLE_STRIKETHROUGH)
    .union(Options::ENABLE_TASKLISTS)
    .union(Options::ENABLE_GFM);

/// The label and theme role for a GitHub alert, shared by Markdown views.
pub fn alert_style(kind: BlockQuoteKind) -> (&'static str, Role) {
    match Alert::from(kind) {
        Alert::Note => ("Note", Role::Accent),
        Alert::Tip => ("Tip", Role::Ok),
        Alert::Important => ("Important", Role::Merged),
        Alert::Warning => ("Warning", Role::Warn),
        Alert::Caution => ("Caution", Role::Err),
    }
}

/// Renders `md` wrapped to the context's width. Never ends with a blank line.
pub fn render(md: &str, cx: &LayoutCx) -> Vec<Line> {
    render_with(md, cx, false)
}

/// `render` with hyperlinks and reference chips: for the assistant's text, not for tool output.
pub fn render_linked(md: &str, cx: &LayoutCx) -> Vec<Line> {
    render_with(md, cx, true)
}

/// Markdown source and its parsed document. Laying it out again never parses, and `stable_prefix`
/// and `reference_defs` keep the source to work on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Markdown {
    /// What was written, with control characters made harmless.
    pub src: String,
    /// Reference definitions (`[x]: url`) of the text before this chunk, which its links resolve
    /// against. They are not part of what was written.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub refs: String,
    /// Parsed from `refs` followed by `src`.
    pub doc: Doc,
}

impl Markdown {
    pub fn new(src: impl Into<String>) -> Markdown {
        Self::with_refs(src, "")
    }

    /// `src` as a later chunk of a text whose earlier chunks defined `refs`.
    pub fn with_refs(src: impl Into<String>, refs: &str) -> Markdown {
        let src: String = src.into();
        let src = match sanitize(&src) {
            std::borrow::Cow::Borrowed(_) => src,
            std::borrow::Cow::Owned(clean) => clean,
        };
        let doc = Doc::parse(&format!("{refs}{src}"), OPTS);
        Markdown { src, refs: refs.to_string(), doc }
    }

    /// Wrapped to the context's width; links and bare URLs carry hyperlinks when `linked`.
    pub fn render(&self, cx: &LayoutCx, linked: bool) -> Vec<Line> {
        if self.refs.is_empty() {
            return layout(&self.src, &self.doc, cx, linked);
        }
        layout(&format!("{}{}", self.refs, self.src), &self.doc, cx, linked)
    }
}

fn render_with(md: &str, cx: &LayoutCx, linked: bool) -> Vec<Line> {
    layout(md, &Doc::parse(md, OPTS), cx, linked)
}

fn layout(md: &str, doc: &Doc, cx: &LayoutCx, linked: bool) -> Vec<Line> {
    let mut r = R {
        ev: &doc.0,
        pos: 0,
        src: md,
        linked,
        links: Vec::new(),
        syntax: cx.syntax,
        diagram: cx.diagram,
        refs: cx.refs,
        #[cfg(feature = "local-host")]
        home: cx.home.map(Path::new),
    };
    let w = cx.width.max(1);
    let mut out: Vec<Vec<Ch>> = Vec::new();
    while r.pos < r.ev.len() {
        let ls = r.blocks(w);
        if !ls.is_empty() {
            if !out.is_empty() {
                out.push(Vec::new());
            }
            out.extend(ls);
        }
        r.pos += 1; // stray End event
    }
    out.iter().map(|c| chars_to_line_with(c, &r.links)).collect()
}

/// `text` word-wrapped to `width` columns in one style.
pub fn words(text: &str, fg: Option<Role>, attrs: Attrs, width: usize) -> Vec<Line> {
    wrap_chs(&chs(text, Sty { fg, attrs }), width).iter().map(|r| chars_to_line(r)).collect()
}

/// Treats any path after the language in a diff fence as metadata, not part of the language.
pub fn fence_language(info: &str) -> &str {
    info.split_whitespace().next().unwrap_or("")
}

/// True when a fenced code block language selects Mermaid diagram rendering.
pub fn is_mermaid_language(lang: &str) -> bool {
    lang.eq_ignore_ascii_case("mermaid")
}

/// `(lang, body)` of each fenced or indented code block, in order; `lang` is the first info-string word.
pub fn code_blocks(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut cur: Option<(String, String)> = None;
    for ev in Parser::new_ext(text, OPTS) {
        match ev {
            Event::Start(Tag::CodeBlock(kind)) => {
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => fence_language(&info).to_string(),
                    CodeBlockKind::Indented => String::new(),
                };
                cur = Some((lang, String::new()));
            }
            Event::Text(t) => {
                if let Some((_, body)) = cur.as_mut() {
                    body.push_str(&t);
                }
            }
            Event::End(TagEnd::CodeBlock) => out.extend(cur.take()),
            _ => {}
        }
    }
    out
}

/// `http(s)://` URLs in `text`, minus trailing punctuation. A URL ends at whitespace or a quote or
/// bracket; parentheses belong to it only when balanced (`…/Rust_(language)`, not `(see …)`). A URL
/// with no host is not a link.
pub fn links(text: &str) -> Vec<String> {
    url_ranges(text).into_iter().map(|r| text[r].to_string()).collect()
}

/// Byte ranges of the URLs `links` finds.
fn url_ranges(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = ["http://", "https://"].iter().filter_map(|p| text[from..].find(p).map(|i| from + i)).min() {
        let mut depth = 0usize;
        let mut end = text.len();
        for (i, c) in text[at..].char_indices() {
            let stop = match c {
                '(' => {
                    depth += 1;
                    false
                }
                ')' => match depth {
                    0 => true,
                    _ => {
                        depth -= 1;
                        false
                    }
                },
                c => c.is_whitespace() || "<>[]\"'`".contains(c),
            };
            if stop {
                end = at + i;
                break;
            }
        }
        let url = text[at..end].trim_end_matches(['.', ',', ';', ':', '!', '?']);
        from = end.max(at + 1);
        let rest = &url[url.find("://").map_or(0, |i| i + 3)..];
        let host = rest.split(['/', '?', '#', ':']).next().unwrap_or("");
        if !host.is_empty() {
            out.push(at..at + url.len());
        }
    }
    out
}

/// Byte offset up to which `buf` is complete and can be committed; 0 if none.
///
/// Parses `buf` and returns the start of the last top-level block: everything before it is made of
/// blocks that already have a successor, so later text cannot change them. A list or quote that is
/// still open is the last block, so it is never cut in the middle, and an open code fence is too.
/// A table is only final once a blank line follows it: a partial row (`|`) right after it parses
/// as a paragraph, and would otherwise cut the table short.
pub fn stable_prefix(buf: &str) -> usize {
    let mut depth = 0usize;
    let mut starts: Vec<(usize, bool)> = Vec::new();
    for (ev, range) in Parser::new_ext(buf, OPTS).into_offset_iter() {
        match ev {
            Event::Start(tag) => {
                if depth == 0 {
                    starts.push((range.start, matches!(tag, Tag::Table(_))));
                }
                depth += 1;
            }
            Event::End(_) => depth = depth.saturating_sub(1),
            _ if depth == 0 => starts.push((range.start, false)),
            _ => {}
        }
    }
    match starts.as_slice() {
        [.., (table, true), (last, _)] if !buf[..*last].trim_end_matches([' ', '\t']).ends_with("\n\n") => *table,
        [.., (last, _)] if starts.len() >= 2 => *last,
        _ => 0,
    }
}

/// The reference definitions (`[label]: url`) in `text`, as source lines to prepend when rendering
/// later text that is committed separately.
pub fn reference_defs(text: &str) -> String {
    let p = Parser::new_ext(text, OPTS);
    let mut spans: Vec<Range<usize>> = p.reference_definitions().iter().map(|(_, d)| d.span.clone()).collect();
    spans.sort_by_key(|r| r.start);
    let mut out = String::new();
    for r in spans {
        if let Some(t) = text.get(r) {
            out.push_str(t.trim_end());
            out.push('\n');
        }
    }
    out
}

fn is_inline(tag: &Tag) -> bool {
    matches!(tag, Tag::Emphasis | Tag::Strong | Tag::Strikethrough | Tag::Link { .. } | Tag::Image { .. })
}

struct R<'a> {
    ev: &'a [(Ev, Range<usize>)],
    pos: usize,
    src: &'a str,
    /// Whether links and bare URLs are collected (`render_linked`).
    linked: bool,
    /// The URLs the `Link` ids of the characters point into.
    links: Vec<Arc<str>>,
    syntax: &'a Syntax,
    diagram: Option<DiagramFn<'a>>,
    /// What references are resolved against (`LayoutCx::refs`); only used when `linked`.
    refs: Option<&'a dyn RefSource>,
    #[cfg(feature = "local-host")]
    home: Option<&'a Path>,
}

impl<'a> R<'a> {
    fn intern(&mut self, url: Arc<str>) -> Link {
        let i = self.links.iter().position(|l| *l == url).unwrap_or_else(|| {
            self.links.push(url);
            self.links.len() - 1
        });
        i as Link + 1
    }

    /// Links the bare URLs in `out` that are not already links or inline code (`skip`, char ranges).
    fn link_bare(&mut self, out: &mut [Ch], skip: &[Range<usize>]) {
        let text: String = out.iter().map(|c| c.0).collect();
        for r in url_ranges(&text) {
            let (a, b) = (text[..r.start].chars().count(), text[..r.end].chars().count());
            if out[a..b].iter().any(|c| c.2 != 0) || skip.iter().any(|s| s.start < b && a < s.end) {
                continue;
            }
            if let Some(url) = style::link(&text[r]) {
                let id = self.intern(url);
                out[a..b].iter_mut().for_each(|c| c.2 = id);
            }
        }
    }

    /// Recognises references in prose, or when the whole code span is a file location or commit.
    fn link_refs(
        &mut self,
        out: &mut Vec<Ch>,
        code: &[Range<usize>],
        explicit: &[Range<usize>],
        dests: &[Range<usize>],
    ) {
        let text: String = out.iter().map(|c| c.0).collect();
        let chars = |r: &Range<usize>| text[..r.start].chars().count()..text[..r.end].chars().count();
        let allowed = |r: &Range<usize>, exact_code: bool| {
            !explicit.iter().any(|e| overlaps(e, r)) && !code.iter().any(|c| overlaps(c, r) && !(exact_code && c == r))
        };
        let mut edits = Vec::new();
        if let Some(src) = self.refs {
            for l in link_references(&text, src) {
                let r = chars(&l.range);
                let commit = l.info.kind == RefKind::Commit;
                let written = &text[l.range];
                let sha = commit && written.bytes().all(|b| b.is_ascii_hexdigit());
                if !allowed(&r, sha) {
                    continue;
                }
                let body = &out[r.clone()];
                let id = body[0].2;
                let bare = id != 0 && body.iter().all(|c| c.2 == id) && self.links[id as usize - 1].as_ref() == written;
                if body.iter().any(|c| c.2 != 0) && !bare {
                    continue;
                }
                let Some(url) = style::link(&l.link) else { continue };
                let id = self.intern(url);
                let role = l.info.kind.role();
                let body = if sha { &body[..body.len().min(7)] } else { body };
                edits.push((r, reference_chip(l.info.kind.glyph(), role, body, l.display.as_deref(), id)));
            }
        }
        let files = file_references(&text);
        if !files.is_empty() {
            #[cfg(feature = "local-host")]
            let cwd = self.refs.and_then(RefSource::dir);
            for f in files {
                let r = chars(&f.range);
                if !allowed(&r, true)
                    || out[r.clone()].iter().any(|c| c.2 != 0)
                    || dests.iter().any(|d| overlaps(d, &r))
                    || edits.iter().any(|(e, _)| overlaps(e, &r))
                {
                    continue;
                }
                #[cfg(feature = "local-host")]
                let id = cwd.as_deref().and_then(|cwd| f.local_link(cwd, self.home)).map_or(0, |url| self.intern(url));
                #[cfg(not(feature = "local-host"))]
                let id = 0;
                let role = if id == 0 { Role::Code } else { Role::Link };
                edits.push((r.clone(), reference_chip('▤', role, &out[r], None, id)));
            }
        }
        edits.sort_unstable_by_key(|(r, _)| r.start);
        for (r, chip) in edits.into_iter().rev() {
            out.splice(r, chip);
        }
    }

    fn cur(&self) -> Option<Event<'a>> {
        self.ev.get(self.pos).map(|(e, _)| e.event())
    }

    /// Consumes the End event closing the current container, if present.
    fn close(&mut self) {
        if matches!(self.ev.get(self.pos), Some((Ev::End(_), _))) {
            self.pos += 1;
        }
    }

    /// Block sequence up to a container End (not consumed) or end of input.
    fn blocks(&mut self, w: usize) -> Vec<Vec<Ch>> {
        let mut out = Vec::new();
        let mut prev: Option<Kind> = None;
        while let Some(ev) = self.cur() {
            if matches!(ev, Event::End(_)) {
                break;
            }
            let (lines, kind) = self.block(ev, w);
            if lines.is_empty() {
                continue;
            }
            if let Some(p) = prev {
                // Tight list items and nested lists stay adjacent.
                let no_sep = kind == Kind::List && matches!(p, Kind::Tight | Kind::List);
                if !no_sep {
                    out.push(Vec::new());
                }
            }
            out.extend(lines);
            prev = Some(kind);
        }
        out
    }

    fn block(&mut self, ev: Event<'a>, w: usize) -> (Vec<Vec<Ch>>, Kind) {
        let start = self.pos;
        match ev {
            Event::Start(Tag::Paragraph) => {
                self.pos += 1;
                let segs = self.inline(Sty::default());
                self.close();
                (wrap_chs(&segs, w), Kind::Para)
            }
            Event::Start(Tag::Heading { level, .. }) => {
                self.pos += 1;
                let hs = heading_style();
                let prefix = key(Role::Faint).with(Attrs::BOLD);
                let mut segs = chs(&format!("{} ", "#".repeat(level as usize)), prefix);
                segs.extend(self.inline(hs));
                self.close();
                (wrap_chs(&segs, w), Kind::Para)
            }
            Event::Start(Tag::BlockQuote(kind)) => {
                self.pos += 1;
                let (indent, width) = if w > 2 { ("▏ ", w - 2) } else { ("", w) };
                let mut lines = self.blocks(width);
                self.close();
                let role = if let Some(kind) = kind {
                    let (label, role) = alert_style(kind);
                    lines.splice(..0, wrap_chs(&chs(label, key(role).with(Attrs::BOLD)), width));
                    role
                } else {
                    for (_, st, _) in lines.iter_mut().flatten() {
                        st.fg = st.fg.or(Some(Role::Muted));
                        *st = st.with(Attrs::ITALIC);
                    }
                    Role::Line
                };
                for line in &mut lines {
                    line.splice(..0, chs(indent, key(role)));
                }
                (lines, Kind::Other)
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                self.pos += 1;
                let info = match kind {
                    CodeBlockKind::Fenced(info) => info,
                    CodeBlockKind::Indented => "".into(),
                };
                let mut body = String::new();
                loop {
                    match self.cur() {
                        Some(Event::Text(s)) => {
                            body.push_str(&s);
                            self.pos += 1;
                        }
                        Some(Event::End(_)) => {
                            self.pos += 1;
                            break;
                        }
                        Some(_) => self.pos += 1,
                        None => break,
                    }
                }
                (code_lines(&info, &body, w, self.syntax, self.diagram), Kind::Other)
            }
            Event::Start(Tag::List(start)) => {
                self.pos += 1;
                self.list(start, w)
            }
            Event::Start(Tag::Table(aligns)) => {
                let range = self.ev[self.pos].1.clone();
                self.pos += 1;
                (self.table(aligns, range, w), Kind::Other)
            }
            Event::Rule => {
                self.pos += 1;
                (vec![chs(&"─".repeat(w.min(80)), key(Role::Line))], Kind::Other)
            }
            Event::Start(tag) if !is_inline(&tag) => {
                // Unknown container (html block, footnote, ...): render its children.
                self.pos += 1;
                let inner = self.blocks(w);
                self.close();
                (inner, Kind::Other)
            }
            Event::End(_) => {
                self.pos += 1;
                (Vec::new(), Kind::Other)
            }
            _ => {
                let segs = self.inline(Sty::default());
                if self.pos == start {
                    self.pos += 1; // unknown inline event: skip to guarantee progress
                }
                (wrap_chs(&segs, w), Kind::Tight)
            }
        }
    }

    /// Inline run until the first non-inline event (not consumed).
    fn inline(&mut self, base: Sty) -> Vec<Ch> {
        let mut out = Vec::new();
        let mut st = base;
        let mut stack: Vec<Sty> = Vec::new();
        let mut links: Vec<(usize, String)> = Vec::new();
        // The link the text being pushed belongs to, and where inline code sits (no bare URL is linked there).
        let mut cur_link: Link = 0;
        let mut code: Vec<Range<usize>> = Vec::new();
        let mut explicit = Vec::new();
        let mut dests = Vec::new();
        while let Some(ev) = self.cur() {
            match ev {
                Event::Text(s) | Event::Html(s) | Event::InlineHtml(s) => push_str(&mut out, &s, st, cur_link),
                Event::Code(s) => {
                    let from = out.len();
                    push_str(&mut out, &s, Sty { fg: Some(Role::Code), ..st }, cur_link);
                    code.push(from..out.len());
                }
                Event::SoftBreak => out.push((' ', st, 0)),
                Event::HardBreak => out.push(('\n', st, 0)),
                Event::TaskListMarker(done) => push_str(&mut out, if done { "☑ " } else { "☐ " }, st, 0),
                Event::Start(Tag::Emphasis) => {
                    stack.push(st);
                    st = st.with(Attrs::ITALIC);
                }
                Event::Start(Tag::Strong) => {
                    stack.push(st);
                    st = st.with(Attrs::BOLD);
                }
                Event::Start(Tag::Strikethrough) => {
                    stack.push(st);
                    st = st.with(Attrs::STRIKE);
                }
                Event::Start(Tag::Link { dest_url, .. }) => {
                    stack.push(st);
                    st = Sty { fg: Some(Role::Link), ..st.with(Attrs::UNDERLINE) };
                    links.push((out.len(), dest_url.to_string()));
                    if self.linked {
                        cur_link = style::link(&dest_url).map_or(0, |u| self.intern(u));
                    }
                }
                Event::Start(Tag::Image { .. }) => stack.push(st),
                Event::End(TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough | TagEnd::Image) => {
                    st = stack.pop().unwrap_or(base);
                }
                Event::End(TagEnd::Link) => {
                    st = stack.pop().unwrap_or(base);
                    cur_link = 0;
                    if let Some((start, url)) = links.pop() {
                        explicit.push(start..out.len());
                        let text: String = out[start..].iter().map(|c| c.0).collect();
                        if !url.is_empty() && text != url {
                            let from = out.len();
                            push_str(&mut out, &format!(" ({url})"), key(Role::Faint), 0);
                            dests.push(from..out.len());
                        }
                    }
                }
                _ => break,
            }
            self.pos += 1;
        }
        if self.linked {
            let skip: Vec<_> = code.iter().chain(&explicit).cloned().collect();
            self.link_bare(&mut out, &skip);
            self.link_refs(&mut out, &code, &explicit, &dests);
        }
        out
    }

    fn list(&mut self, start: Option<u64>, w: usize) -> (Vec<Vec<Ch>>, Kind) {
        let mut out: Vec<Vec<Ch>> = Vec::new();
        let mut n = start;
        while let Some(ev) = self.cur() {
            match ev {
                Event::Start(Tag::Item) => {
                    self.pos += 1;
                    let marker = match n {
                        Some(k) => {
                            n = Some(k + 1);
                            format!("{k}. ")
                        }
                        None => "• ".to_string(),
                    };
                    let mw = marker.chars().count();
                    let first_is_list = matches!(self.cur(), Some(Event::Start(Tag::List(_))));
                    let child = self.blocks(w.saturating_sub(mw).max(1));
                    self.close();
                    let pad = " ".repeat(mw);
                    if child.is_empty() {
                        out.push(chs(marker.trim_end(), key(Role::Marker)));
                    } else if first_is_list {
                        out.push(chs(marker.trim_end(), key(Role::Marker)));
                        for l in child {
                            let mut v = chs(&pad, Sty::default());
                            v.extend(l);
                            out.push(v);
                        }
                    } else {
                        for (i, l) in child.into_iter().enumerate() {
                            let mut v =
                                if i == 0 { chs(&marker, key(Role::Marker)) } else { chs(&pad, Sty::default()) };
                            v.extend(l);
                            out.push(v);
                        }
                    }
                }
                Event::End(TagEnd::List(_)) => {
                    self.pos += 1;
                    break;
                }
                _ => self.pos += 1,
            }
        }
        (out, Kind::List)
    }

    fn table(&mut self, aligns: Vec<Alignment>, range: Range<usize>, w: usize) -> Vec<Vec<Ch>> {
        let mut rows: Vec<(bool, Vec<Vec<Ch>>)> = Vec::new();
        let mut in_head = false;
        while let Some(ev) = self.cur() {
            match ev {
                Event::End(TagEnd::Table) => {
                    self.pos += 1;
                    break;
                }
                Event::Start(Tag::TableHead) => {
                    self.pos += 1;
                    in_head = true;
                    rows.push((true, Vec::new()));
                }
                Event::End(TagEnd::TableHead) => {
                    self.pos += 1;
                    in_head = false;
                }
                Event::Start(Tag::TableRow) => {
                    self.pos += 1;
                    rows.push((false, Vec::new()));
                }
                Event::Start(Tag::TableCell) => {
                    self.pos += 1;
                    let base = if in_head { Sty::default().with(Attrs::BOLD) } else { Sty::default() };
                    let mut c = self.inline(base);
                    for ch in &mut c {
                        if ch.0 == '\n' {
                            ch.0 = ' ';
                        }
                    }
                    self.close();
                    if rows.is_empty() {
                        rows.push((false, Vec::new()));
                    }
                    rows.last_mut().expect("a row was pushed above").1.push(c);
                }
                _ => self.pos += 1,
            }
        }
        let ncols = rows.iter().map(|r| r.1.len()).max().unwrap_or(0).max(aligns.len());
        if ncols == 0 {
            return Vec::new();
        }
        let mut colw = vec![1usize; ncols];
        for (_, cells) in &rows {
            for (i, c) in cells.iter().enumerate() {
                colw[i] = colw[i].max(text_width(c));
            }
        }
        let avail = w.saturating_sub(ncols * 3 + 1);
        if colw.iter().sum::<usize>() > avail && !shrink(&mut colw, &rows, avail) {
            // Cannot fit even at minimum widths: show the source markdown instead.
            return self.src[range].trim_end().lines().flat_map(|l| wrap_chs(&chs(l, Sty::default()), w)).collect();
        }

        let bdr = key(Role::Line);
        let border = |l: char, m: char, r: char| -> Vec<Ch> {
            let mut v = vec![(l, bdr, 0)];
            for (i, cw) in colw.iter().enumerate() {
                v.extend(std::iter::repeat_n(('─', bdr, 0), cw + 2));
                v.push((if i + 1 < ncols { m } else { r }, bdr, 0));
            }
            v
        };
        let mut out = vec![border('┌', '┬', '┐')];
        let n_rows = rows.len();
        for (ri, (_, cells)) in rows.iter().enumerate() {
            let wrapped: Vec<Vec<Vec<Ch>>> = colw
                .iter()
                .enumerate()
                .map(|(i, &cw)| cells.get(i).map(|c| wrap_chs(c, cw)).unwrap_or_default())
                .collect();
            let height = wrapped.iter().map(Vec::len).max().unwrap_or(1).max(1);
            for li in 0..height {
                let mut v = vec![('│', bdr, 0)];
                for (i, &cw) in colw.iter().enumerate() {
                    let cell: &[Ch] = wrapped[i].get(li).map(Vec::as_slice).unwrap_or(&[]);
                    let pad = cw.saturating_sub(text_width(cell));
                    let (l, r) = match aligns.get(i).copied().unwrap_or(Alignment::None) {
                        Alignment::Right => (pad, 0),
                        Alignment::Center => (pad / 2, pad - pad / 2),
                        _ => (0, pad),
                    };
                    v.push((' ', Sty::default(), 0));
                    v.extend(std::iter::repeat_n((' ', Sty::default(), 0), l));
                    v.extend_from_slice(cell);
                    v.extend(std::iter::repeat_n((' ', Sty::default(), 0), r));
                    v.push((' ', Sty::default(), 0));
                    v.push(('│', bdr, 0));
                }
                out.push(v);
            }
            if ri + 1 < n_rows {
                out.push(border('├', '┼', '┤'));
            }
        }
        out.push(border('└', '┴', '┘'));
        out
    }
}

fn overlaps(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.start < b.end && b.start < a.end
}

fn reference_chip(glyph: char, role: Role, text: &[Ch], display: Option<&str>, id: Link) -> Vec<Ch> {
    let accent = key(role);
    let mut out = vec![(glyph, accent, id), ('\u{a0}', accent, id)];
    let styled = |st: Sty| {
        let attrs = if id == 0 { st.attrs } else { st.attrs.with(Attrs::UNDERLINE) };
        Sty { fg: Some(role), attrs }
    };
    if let Some(display) = display {
        push_str(&mut out, display, styled(text[0].1), id);
    } else {
        out.extend(text.iter().map(|&(c, st, _)| (c, styled(st), id)));
    }
    out
}

/// Narrows `colw` to sum to at most `avail`, taking from the widest column first. A column keeps at
/// least its longest word (3 to 10 columns), else 3. False if even those minimums do not fit.
fn shrink(colw: &mut [usize], rows: &[(bool, Vec<Vec<Ch>>)], avail: usize) -> bool {
    let by_word: Vec<usize> = (0..colw.len())
        .map(|i| {
            let longest = rows
                .iter()
                .filter_map(|r| r.1.get(i))
                .flat_map(|c| c.split(|x| x.0 == ' ').map(text_width))
                .max()
                .unwrap_or(0);
            longest.clamp(3, 10).min(colw[i])
        })
        .collect();
    let floor = if by_word.iter().sum::<usize>() <= avail { by_word } else { colw.iter().map(|&c| c.min(3)).collect() };
    if floor.iter().sum::<usize>() > avail {
        return false;
    }
    while colw.iter().sum::<usize>() > avail {
        let Some(i) = (0..colw.len()).filter(|&i| colw[i] > floor[i]).max_by_key(|&i| colw[i]) else { return false };
        colw[i] -= 1;
    }
    true
}

fn code_lines(info: &str, body: &str, w: usize, syntax: &Syntax, diagram: Option<DiagramFn<'_>>) -> Vec<Vec<Ch>> {
    let lang = fence_language(info);
    if is_mermaid_language(lang)
        && let Some(draw) = diagram
        && let Some(rows) = draw(body, w.saturating_sub(2))
    {
        let mut out = Vec::with_capacity(rows.len());
        push_indented_lines(&mut out, &rows, w);
        return out;
    }
    if diffview::is_diff_language(lang) {
        let mut out = Vec::new();
        for section in diffview::fence_sections(info, body) {
            if !out.is_empty() {
                out.push(Vec::new());
            }
            out.extend(code_frame(lang, section.path, &section.lines, w));
        }
        return out;
    }
    let body = sanitize(body);
    let src = syntax.highlight(&body, lang).unwrap_or_else(|| body.lines().map(|l| vec![Span::new(l)]).collect());
    code_frame(lang, None, &src, w)
}

fn push_indented_lines(out: &mut Vec<Vec<Ch>>, rows: &[Line], w: usize) {
    let (indent, width) = if w > 2 { ("  ", w - 2) } else { ("", w) };
    for line in rows {
        if line.iter().all(|s| s.text.is_empty()) {
            out.push(Vec::new());
            continue;
        }
        for part in wrap(line, width) {
            let mut p = chs(indent, Sty::default());
            p.extend(part.iter().flat_map(|s| s.text.chars().map(move |c| (c, Sty { fg: s.fg, attrs: s.attrs }, 0))));
            out.push(p);
        }
    }
}

fn code_frame(lang: &str, path: Option<&str>, src: &[Line], w: usize) -> Vec<Vec<Ch>> {
    let mut open = chs("```", key(Role::Line));
    open.extend(chs(lang, key(Role::Faint)));
    if let Some(path) = path {
        open.extend(chs(" ", Sty::default()));
        open.extend(chs(path, key(Role::Heading)));
    }
    let mut out = wrap_chs(&open, w);
    push_indented_lines(&mut out, src, w);
    out.extend(wrap_chs(&chs("```", key(Role::Line)), w));
    out
}

/// Word-wraps at spaces, hard-splitting words wider than `width`. `\n` forces a break.
fn wrap_chs(chs: &[Ch], width: usize) -> Vec<Vec<Ch>> {
    let width = width.max(1);
    let mut out: Vec<Vec<Ch>> = Vec::new();
    let mut cur: Vec<Ch> = Vec::new();
    let mut col = 0;
    let mut pending: Vec<Ch> = Vec::new();
    let mut i = 0;
    while i < chs.len() {
        let c = chs[i].0;
        if c == '\n' {
            out.push(std::mem::take(&mut cur));
            col = 0;
            pending.clear();
            i += 1;
            continue;
        }
        if c == ' ' {
            if col > 0 {
                pending.push(chs[i]);
            }
            i += 1;
            continue;
        }
        let start = i;
        while i < chs.len() && chs[i].0 != ' ' && chs[i].0 != '\n' {
            i += 1;
        }
        let word = &chs[start..i];
        let ww = text_width(word);
        let pw = pending.len();
        if col + pw + ww <= width {
            cur.append(&mut pending);
            cur.extend_from_slice(word);
            col += pw + ww;
        } else {
            pending.clear();
            if col > 0 {
                out.push(std::mem::take(&mut cur));
                col = 0;
            }
            if ww <= width {
                cur.extend_from_slice(word);
                col = ww;
            } else {
                for &ch in word {
                    let cw = char_w(ch.0);
                    if col + cw > width && col > 0 {
                        out.push(std::mem::take(&mut cur));
                        col = 0;
                    }
                    cur.push(ch);
                    col += cw;
                }
            }
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn char_w(c: char) -> usize {
    UnicodeWidthChar::width(c).unwrap_or(0)
}

fn text_width(chs: &[Ch]) -> usize {
    chs.iter().map(|c| char_w(c.0)).sum()
}

fn chs(s: &str, st: Sty) -> Vec<Ch> {
    sanitize(s).chars().map(|c| (c, st, 0)).collect()
}

fn push_str(out: &mut Vec<Ch>, s: &str, st: Sty, link: Link) {
    out.extend(sanitize(s).chars().map(|c| (c, st, link)));
}

fn chars_to_line(cs: &[Ch]) -> Line {
    chars_to_line_with(cs, &[])
}

/// Spans from characters; `links` is what the characters' `Link` ids index.
fn chars_to_line_with(cs: &[Ch], links: &[Arc<str>]) -> Line {
    let mut out: Line = Vec::new();
    for &(c, st, id) in cs {
        let link = id.checked_sub(1).and_then(|i| links.get(i as usize)).cloned();
        match out.last_mut() {
            Some(s) if (s.fg, s.attrs) == (st.fg, st.attrs) && s.link == link => s.text.push(c),
            _ => out.push(Span { fg: st.fg, attrs: st.attrs, link, ..Span::new(c.to_string()) }),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::line_width;
    use std::sync::LazyLock;

    fn line_text(l: &Line) -> String {
        style::line_text(l)
    }

    static SYNTAX: LazyLock<Syntax> = LazyLock::new(Syntax::new);

    fn render(md: &str, w: usize) -> Vec<Line> {
        super::render(md, &LayoutCx::new(w, &SYNTAX))
    }

    fn render_linked(md: &str, w: usize) -> Vec<Line> {
        super::render_linked(md, &LayoutCx::new(w, &SYNTAX))
    }

    fn texts(md: &str, w: usize) -> Vec<String> {
        render(md, w).iter().map(line_text).collect()
    }

    /// The linked text of each span that has a link, with its URL.
    fn linked(md: &str, w: usize) -> Vec<(String, String)> {
        render_linked(md, w)
            .iter()
            .flatten()
            .filter_map(|s| s.link.as_ref().map(|u| (s.text.clone(), u.to_string())))
            .collect()
    }

    #[test]
    fn markdown_links_and_bare_urls_carry_hyperlinks() {
        let got = linked("see [the docs](https://a.test/d) and https://b.test/x_y_z?q=1&r=2, ok", 80);
        assert_eq!(
            got,
            [
                ("the docs".to_string(), "https://a.test/d".to_string()),
                // The address shown after the text is a link too.
                ("https://a.test/d".to_string(), "https://a.test/d".to_string()),
                ("https://b.test/x_y_z?q=1&r=2".to_string(), "https://b.test/x_y_z?q=1&r=2".to_string()),
            ]
        );
        // The same text rendered without links has none.
        assert!(render("https://b.test", 80).iter().flatten().all(|s| s.link.is_none()));
    }

    #[test]
    fn code_and_unsafe_links_are_not_linked() {
        assert!(linked("run `curl https://a.test/x`", 80).is_empty());
        assert!(linked("```\nhttps://a.test/x\n```", 80).is_empty());
        assert!(linked("[x](javascript:alert(1)) [y](ftp://a.test)", 80).is_empty());
    }

    #[test]
    fn a_wrapped_url_keeps_its_link_on_every_row() {
        let rows = render_linked("https://example.test/a/long/path/to/a/page", 12);
        assert!(rows.len() > 1);
        for row in &rows {
            assert!(row.iter().all(|s| s.link.as_deref() == Some("https://example.test/a/long/path/to/a/page")));
        }
    }

    #[test]
    fn heading_is_bold_with_hashes() {
        let ls = render("## Title", 40);
        assert_eq!(line_text(&ls[0]), "## Title");
        assert!(ls[0].iter().all(|s| s.attrs.has(Attrs::BOLD)));
        assert_eq!(ls[0][0].fg, Some(Role::Faint));
        assert_eq!(ls[0][1].fg, Some(Role::Heading));
    }

    #[test]
    fn paragraphs_are_separated_by_one_blank_line() {
        assert_eq!(texts("a\n\nb\n\n", 40), vec!["a", "", "b"]);
    }

    #[test]
    fn soft_and_hard_breaks() {
        assert_eq!(texts("a\nb", 40), vec!["a b"]);
        assert_eq!(texts("a  \nb", 40), vec!["a", "b"]);
    }

    #[test]
    fn word_wrap_at_spaces_and_hard_split() {
        assert_eq!(texts("aaa bbb ccc", 7), vec!["aaa bbb", "ccc"]);
        assert_eq!(texts("abcdefgh", 3), vec!["abc", "def", "gh"]);
    }

    #[test]
    fn lists_nest_with_hanging_indent() {
        assert_eq!(texts("- a\n- b\n  - c", 40), vec!["• a", "• b", "  • c"]);
        assert_eq!(texts("1. x\n2. y", 40), vec!["1. x", "2. y"]);
        assert_eq!(texts("- aaa bbb ccc", 7), vec!["• aaa", "  bbb", "  ccc"]);
    }

    #[test]
    fn github_alerts_round_trip_and_keep_body_styles_and_links() {
        let old: Ev = serde_json::from_str(r#"{"Start":"BlockQuote"}"#).unwrap();
        assert_eq!(old.event(), Event::Start(Tag::BlockQuote(None)));
        assert_eq!(texts("> ordinary quote", 50), ["▏ ordinary quote"]);
        for (marker, kind, title, role) in [
            ("NOTE", BlockQuoteKind::Note, "Note", Role::Accent),
            ("TIP", BlockQuoteKind::Tip, "Tip", Role::Ok),
            ("IMPORTANT", BlockQuoteKind::Important, "Important", Role::Merged),
            ("WARNING", BlockQuoteKind::Warning, "Warning", Role::Warn),
            ("CAUTION", BlockQuoteKind::Caution, "Caution", Role::Err),
        ] {
            let src = format!("> [!{marker}]\n> **Body** at https://example.test\n\nAfter");
            let md: Markdown = serde_json::from_str(&serde_json::to_string(&Markdown::new(&src)).unwrap()).unwrap();
            assert_eq!(md.doc.0[0].0.event(), Event::Start(Tag::BlockQuote(Some(kind))));
            assert!(md.doc.0.iter().any(|(ev, _)| ev.event() == Event::End(TagEnd::BlockQuote(Some(kind)))));
            let rows = md.render(&LayoutCx::new(50, &SYNTAX), true);
            assert_eq!(
                rows.iter().map(line_text).collect::<Vec<_>>(),
                [format!("▏ {title}"), "▏ Body at https://example.test".into(), String::new(), "After".into(),]
            );
            assert!(rows[0].iter().all(|s| s.fg == Some(role)));
            assert!(
                rows[1].iter().any(|s| s.text == "Body" && s.attrs.has(Attrs::BOLD) && !s.attrs.has(Attrs::ITALIC))
            );
            assert!(rows[1].iter().any(|s| s.link.as_deref() == Some("https://example.test")));
            assert!(render(&src, 7).iter().all(|r| line_width(r) <= 7));
            assert_eq!(&src[stable_prefix(&src)..], "After");
        }
    }

    #[test]
    fn diff_fences_show_paths_and_tones_without_changing_copied_patch() {
        let body = concat!(
            "diff --git a/src/other.rs b/src/other.rs\n--- a/src/old.rs\n+++ b/src/new.rs\n@@ -1 +1 @@\n",
            "--- an actual removal\n+++ an actual addition\n",
            "--- a/lib/gone.rs\n+++ /dev/null\n@@ -1 +0,0 @@\n-gone\n",
        );
        let src = format!("```patch src/explicit.rs\n{body}```");
        let md = Markdown::new(&src);
        let rows = md.render(&LayoutCx::new(60, &SYNTAX), true);
        let visible = rows.iter().map(line_text).collect::<Vec<_>>();
        assert_eq!(visible[0], "```patch src/explicit.rs");
        assert!(visible.iter().any(|s| s == "```patch lib/gone.rs"), "{visible:?}");
        assert!(rows.iter().flatten().any(|s| s.text == "--- an actual removal" && s.fg == Some(Role::Removed)));
        assert!(rows.iter().flatten().any(|s| s.text == "+++ an actual addition" && s.fg == Some(Role::Added)));
        assert!(rows.iter().flatten().all(|s| s.link.is_none()));
        assert_eq!(code_blocks(&src), [("patch".to_string(), body.to_string())]);
        assert!(render(&src, 9).iter().all(|r| line_width(r) <= 9));
        assert_eq!(texts(&src.replace("patch src/explicit.rs", "diff"), 60)[0], "```diff src/new.rs");
        assert_eq!(texts("```diff\ndiff --git a/a.rs b/b.rs\n```", 60)[0], "```diff b.rs");
    }

    #[test]
    fn code_fence_is_raw_and_indented() {
        assert_eq!(texts("```rust\nfn main() {}\n```", 40), vec!["```rust", "  fn main() {}", "```"]);
        assert_eq!(texts("```\n*x*\n", 40), vec!["```", "  *x*", "```"]);
    }

    #[test]
    fn code_lines_hard_wrap() {
        assert_eq!(texts("```\nabcdef\n```", 5), vec!["```", "  abc", "  def", "```"]);
    }

    #[test]
    fn table_aligned() {
        assert_eq!(
            texts("| a | b |\n|---|---|\n| 1 | 2 |", 40),
            vec!["┌───┬───┐", "│ a │ b │", "├───┼───┤", "│ 1 │ 2 │", "└───┴───┘"]
        );
    }

    #[test]
    fn unfittable_table_falls_back_to_source() {
        let ls = texts("| a | b |\n|---|---|\n| 1 | 2 |", 5);
        assert!(ls.iter().all(|l| l.chars().count() <= 5));
        let joined: String = ls.concat().chars().filter(|c| *c != ' ').collect();
        assert!(joined.contains("|a|b|"), "{joined}");
        assert!(!ls.iter().any(|l| l.contains('┌')));
    }

    #[test]
    fn wide_table_wraps_cells() {
        let md =
            "| name | description |\n|---|---|\n| alpha | a fairly long description that must wrap |\n| b | short |";
        let ls = texts(md, 30);
        assert!(ls.iter().all(|l| l.chars().count() <= 30), "{ls:#?}");
        assert!(ls[0].starts_with('┌') && ls.last().unwrap().starts_with('└'), "{ls:#?}");
        let words: Vec<&str> = ["fairly", "long", "description", "that", "must", "wrap", "alpha"].into();
        let body = ls.concat();
        assert!(words.iter().all(|w| body.contains(w)), "{ls:#?}");
        assert!(ls.iter().filter(|l| l.starts_with('│')).count() > 4, "cells should wrap over several lines");
    }

    #[test]
    fn rule_and_links() {
        assert_eq!(texts("---", 20), vec!["─".repeat(20)]);
        assert_eq!(texts("[x](http://u)", 40), vec!["x (http://u)"]);
        assert_eq!(texts("[http://u](http://u)", 40), vec!["http://u"]);
    }

    #[test]
    fn inline_code_has_its_own_role() {
        let ls = render("use `x`", 40);
        assert_eq!(ls[0].last().unwrap().fg, Some(Role::Code));
    }

    #[test]
    fn highlighted_fence_wraps_within_width() {
        let md = "```rust\nlet s = \"a very long string literal that runs past the block width\";\n```";
        for w in [10, 20, 40] {
            for l in render(md, w) {
                assert!(line_width(&l) <= w, "w={w} line={:?}", line_text(&l));
            }
        }
    }

    #[cfg(feature = "syntax")]
    #[test]
    fn fence_body_uses_syntax_colours() {
        let ls = render("```rust\nfn f() {}\n```", 40);
        assert_eq!(line_text(&ls[1]), "  fn f() {}");
        assert!(ls[1].iter().any(|s| s.fg == Some(Role::SynKeyword)));
    }

    #[test]
    fn unclosed_fence_renders_as_code_so_far() {
        assert_eq!(texts("```\nab", 40), vec!["```", "  ab", "```"]);
    }

    #[test]
    fn widths_never_exceed_width() {
        let md = "# 标题很长的中文标题用于测试换行和宽度计算是否正确\n\n\
            这是一个很长的段落 with some english words 中英混合 文字 wrapping test.\n\n\
            - 列表项一个很长很长的中文内容需要换行处理\n  - 嵌套 nested item with words\n\n\
            > 引用块里的中文内容也要正确换行 quote text\n\n\
            ```\n代码行很长很长很长很长很长很长很长很长很长很长\n```\n\n\
            | 列 | b |\n|---|---|\n| 中文单元格 | x |\n\n\
            | a long header | another long header | third column header |\n|---|---|---|\n| cell | cell | cell |\n\n\
            ---\n\n1. ordered 中文 item\n2. second\n";
        for w in [8, 10, 20, 40] {
            for l in render(md, w) {
                assert!(line_width(&l) <= w, "w={w} line={:?}", line_text(&l));
            }
        }
    }

    #[test]
    fn stable_prefix_open_fence() {
        let b = "p1\n\n```rust\nlet x;\n\nmore";
        assert_eq!(stable_prefix(b), "p1\n\n".len());
    }

    #[test]
    fn stable_prefix_two_paragraphs() {
        let b = "a\n\nb\n\nc";
        assert_eq!(stable_prefix(b), "a\n\nb\n\n".len());
    }

    #[test]
    fn a_table_is_not_cut_by_a_partial_row() {
        let full = "| A | B |\n|---|---|\n| 1 | 2 |\n| 3 | 4 |\n\nafter";
        let cut = full.find("after").unwrap();
        for i in (1..=full.len()).filter(|&i| full.is_char_boundary(i)) {
            let n = stable_prefix(&full[..i]);
            assert!(n == 0 || n == cut, "cut at {n} for {:?}", &full[..i]);
        }
        assert_eq!(stable_prefix(full), cut);
    }

    #[test]
    fn a_list_is_never_cut_in_the_middle() {
        let b = "intro\n\n- a\n  - nested\n\n  more of a\n- b\n\n";
        let n = stable_prefix(b);
        assert_eq!(&b[..n], "intro\n\n", "the open list is the last block");
        let b = "- a\n- b\n\nafter";
        assert_eq!(&b[..stable_prefix(b)], "- a\n- b\n\n");
        let q = "> quote\n> more\n\ntail";
        assert_eq!(&q[..stable_prefix(q)], "> quote\n> more\n\n");
    }

    #[test]
    fn reference_definitions_survive_commits() {
        let first = "see [docs] here\n\n[docs]: https://example.com/d\n\nnext";
        let cut = stable_prefix(first);
        let refs = reference_defs(&first[..cut]);
        assert!(refs.contains("[docs]: https://example.com/d"));
        // A later chunk that uses the label still resolves it.
        let later = render(&format!("{refs}\nuse [docs] again"), 80);
        let text: String = later.iter().map(line_text).collect::<Vec<_>>().join("\n");
        assert!(text.contains("https://example.com/d"), "{text}");
        // As a chunk of its own, the definitions stay out of what was written but still resolve.
        let md = Markdown::with_refs("use [docs] again", &refs);
        assert_eq!(md.src, "use [docs] again");
        let text: String =
            md.render(&LayoutCx::new(80, &SYNTAX), true).iter().map(line_text).collect::<Vec<_>>().join("\n");
        assert!(text.contains("https://example.com/d"), "{text}");
        let back: Markdown = serde_json::from_str(&serde_json::to_string(&md).unwrap()).unwrap();
        assert_eq!(back, md);
    }

    #[test]
    fn written_text_is_made_harmless_once_when_it_is_taken() {
        let md = Markdown::new("a\u{1b}[31mb\tc");
        assert_eq!(md.src, "a\u{241b}[31mb c", "the escape is a glyph and the tab reaches the next stop");
    }

    #[test]
    fn a_stored_document_lays_out_like_the_source() {
        let md = "## T\n\n- a\n- [x](http://u) and https://b.test/x\n  - n\n\n| a | b |\n|:-:|--:|\n| 1 | 2 |\n\n\
            > q\n\n```rust\nfn f() {}\n```\n\n1. x\n\n---\n\n- [x] done\n\nsoft\nbreak  \nhard `c` <b>h</b>";
        let m = Markdown::new(md);
        let back: Markdown = serde_json::from_str(&serde_json::to_string(&m).unwrap()).unwrap();
        assert_eq!(back, m);
        for w in [8, 20, 40] {
            let cx = LayoutCx::new(w, &SYNTAX);
            assert_eq!(back.render(&cx, false), render(md, w));
            assert_eq!(back.render(&cx, true), render_linked(md, w));
        }
    }

    #[test]
    fn task_lists_render_boxes() {
        let text: String = render("- [x] done\n- [ ] todo", 40).iter().map(line_text).collect::<Vec<_>>().join("\n");
        assert!(text.contains("☑ done") && text.contains("☐ todo"), "{text}");
    }

    #[test]
    fn stable_prefix_none() {
        assert_eq!(stable_prefix("abc"), 0);
        assert_eq!(stable_prefix("abc\n"), 0);
        assert_eq!(stable_prefix("```\nx\n\n"), 0);
    }

    #[test]
    fn stable_prefix_after_closed_fence() {
        let b = "```\nx\n```\n\nafter";
        assert_eq!(stable_prefix(b), "```\nx\n```\n\n".len());
    }

    #[test]
    fn code_blocks_and_links_are_extracted() {
        let md = "text\n\n```rust\nfn a() {}\n```\n\n    indented\n\nsee (https://x.io/a?b=1). and <http://y.z>, `https://q.r;`";
        assert_eq!(
            code_blocks(md),
            [("rust".to_string(), "fn a() {}\n".to_string()), (String::new(), "indented\n".to_string())]
        );
        assert_eq!(links(md), ["https://x.io/a?b=1", "http://y.z", "https://q.r"]);
    }

    #[test]
    fn links_keep_balanced_parentheses_and_need_a_host() {
        assert_eq!(
            links("see https://en.wikipedia.org/wiki/Rust_(programming_language)."),
            ["https://en.wikipedia.org/wiki/Rust_(programming_language)"]
        );
        assert_eq!(links("(see https://x.io/a)"), ["https://x.io/a"]);
        assert!(links("http:// and https:///path and https://").is_empty());
        assert_eq!(
            links("a https://a.b/c, b http://d.e:8080/f?x=1&y=2;"),
            ["https://a.b/c", "http://d.e:8080/f?x=1&y=2"]
        );
    }

    #[test]
    fn list_markers_have_their_own_role() {
        assert_eq!(render("- a\n- b", 20)[0][0].fg, Some(Role::Marker));
    }

    mod references {
        use super::*;
        use crate::github::linker::tests::{Table, pr};
        use crate::github::{PrState, RefKey, Repo};

        fn table() -> Table {
            let repo = Repo::github("acme", "mu");
            let mut t = Table { session: Some(repo.clone()), ..Table::default() };
            t.states.insert(RefKey::number(&repo, 7), pr(PrState::Open, "https://github.com/acme/mu/pull/7"));
            t.states.insert(RefKey::number(&repo, 8), pr(PrState::Merged, "https://github.com/acme/mu/pull/8"));
            t
        }

        fn lines(md: &str, t: &Table) -> Vec<Line> {
            let cx = LayoutCx::new(60, &SYNTAX).refs(Some(t));
            super::super::render_linked(md, &cx)
        }

        /// `(text, role, link)` of the spans that link.
        fn chips(md: &str, t: &Table) -> Vec<(String, Option<Role>, String)> {
            lines(md, t)
                .iter()
                .flatten()
                .filter_map(|s| s.link.as_ref().map(|u| (s.text.clone(), s.fg, u.to_string())))
                .collect()
        }

        #[test]
        fn a_resolved_reference_is_a_link_led_by_its_state_glyph() {
            let t = table();
            let rows = lines("fixes #7 and #8.", &t);
            assert_eq!(line_text(&rows[0]), "fixes ●\u{a0}#7 and ◆\u{a0}#8.");
            let got = chips("fixes #7 and #8.", &t);
            let (u7, u8) = ("https://github.com/acme/mu/pull/7", "https://github.com/acme/mu/pull/8");
            let want = [
                ("●\u{a0}", Role::Ok, u7),
                ("#7", Role::Ok, u7),
                ("◆\u{a0}", Role::Merged, u8),
                ("#8", Role::Merged, u8),
            ];
            assert_eq!(got, want.map(|(t, r, u)| (t.to_string(), Some(r), u.to_string())));
        }

        #[test]
        fn unresolved_references_stay_plain_and_are_asked_for() {
            let t = table();
            let rows = lines("see #9", &t);
            assert_eq!(line_text(&rows[0]), "see #9");
            assert!(rows[0].iter().all(|s| s.link.is_none()));
            assert!(t.asked.lock().unwrap().contains(&RefKey::number(&Repo::github("acme", "mu"), 9)));
        }

        #[test]
        fn code_and_existing_links_are_left_alone() {
            let t = table();
            for md in ["`#7`", "```\n#7\n```", "[#7](https://x.test/a)"] {
                let shown = line_text(&lines(md, &t)[0]);
                assert!(!shown.contains('●'), "{md}: {shown}");
            }
            assert_eq!(
                chips("[#7](https://x.test/a)", &t).iter().map(|c| c.2.as_str()).collect::<Vec<_>>(),
                ["https://x.test/a", "https://x.test/a"]
            );
        }

        #[test]
        fn a_pr_url_becomes_the_short_form_with_the_url_kept() {
            let t = table();
            let md = "https://github.com/acme/mu/pull/7#issuecomment-1";
            assert_eq!(line_text(&lines(md, &t)[0]), "●\u{a0}#7");
            assert_eq!(chips(md, &t).last().unwrap().2, md);
        }

        #[test]
        fn resolved_commits_are_short_chips_with_full_targets() {
            use crate::github::{RefInfo, RefState};
            let mut t = table();
            t.dir = Some("/w".into());
            let sha = "abcdef1234567890abcdef1234567890abcdef12";
            let url = format!("https://github.com/acme/mu/commit/{sha}");
            t.states.insert(
                RefKey::sha(t.dir.clone().unwrap(), &Repo::github("acme", "mu"), sha),
                RefState::Resolved(RefInfo { kind: RefKind::Commit, title: "Fix retry".into(), url: url.clone() }),
            );
            let md = format!("**`{sha}`**, {sha} and deadbee");
            let rows = lines(&md, &t);
            assert_eq!(line_text(&rows[0]), "◇\u{a0}abcdef1, ◇\u{a0}abcdef1 and deadbee");
            let labels: Vec<_> = rows[0].iter().filter(|s| s.text == "abcdef1").collect();
            assert_eq!(labels.len(), 2);
            assert!(labels[0].attrs.has(Attrs::BOLD));
            assert!(!labels[1].attrs.has(Attrs::BOLD));
            assert!(labels.iter().all(|s| s.link.as_deref() == Some(url.as_str())));
            for md in [format!("`git show {sha}`"), format!("[{sha}](https://example.test)")] {
                assert!(!line_text(&lines(&md, &t)[0]).contains('◇'), "{md}");
            }
        }

        #[cfg(feature = "local-host")]
        #[test]
        fn file_location_chips_preserve_style_and_only_link_existing_safe_files() {
            use std::fs;
            use std::os::unix::fs::symlink;
            let dir = mu_testutil::tmp();
            fs::create_dir(dir.path().join("with spaces")).unwrap();
            fs::write(dir.path().join("with spaces/report.rs"), "sample").unwrap();
            symlink("with spaces/report.rs", dir.path().join("café.rs")).unwrap();
            fs::write(dir.path().join("run.command"), "sample").unwrap();
            symlink("run.command", dir.path().join("notes.rs")).unwrap();
            let t = Table { dir: Some(dir.path().into()), ..Table::default() };
            let rows = lines("See **café.rs:12** and `café.rs:9:3`, then missing.rs:7.", &t);
            assert_eq!(line_text(&rows[0]), "See ▤\u{a0}café.rs:12 and ▤\u{a0}café.rs:9:3, then ▤\u{a0}missing.rs:7.");
            let url = format!("file://{}/with%20spaces/report.rs", dir.path().display());
            let first = rows[0].iter().find(|s| s.text == "café.rs:12").unwrap();
            assert_eq!(first.link.as_deref(), Some(url.as_str()));
            assert!(first.attrs.has(Attrs::BOLD) && first.attrs.has(Attrs::UNDERLINE));
            assert!(rows[0].iter().any(|s| s.text == "café.rs:9:3" && s.link.as_deref() == Some(url.as_str())));
            for md in [
                "run.command:1",
                "notes.rs:1",
                "[café.rs:1](file:///tmp/file.rs)",
                "[see here](café.rs:1)",
                "`cat café.rs:1`",
                "missing.rs:7",
            ] {
                assert!(chips(md, &t).is_empty(), "{md}");
            }
            for md in ["[café.rs:1](https://example.test)", "https://example.test/café.rs:1", "````\ncafé.rs:1\n````"]
            {
                assert!(lines(md, &t).iter().all(|row| !line_text(row).contains('▤')), "{md}");
            }
        }

        #[test]
        fn without_a_source_nothing_is_linked() {
            let rows = render_linked("fix #7", 40);
            assert_eq!(line_text(&rows[0]), "fix #7");
        }

        #[test]
        fn a_chip_does_not_break_across_lines() {
            let t = table();
            let rows = lines("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa #7", &t);
            assert_eq!(rows.len(), 2);
            assert_eq!(line_text(&rows[1]), "●\u{a0}#7");
        }
    }
}
