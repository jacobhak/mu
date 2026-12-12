//! Select pieces of an assistant reply and quote them as Markdown blockquotes.
//!
//! Marks and selections are half-open ranges in one word numbering per reply, so they can
//! start and end inside units and adjacent marks can be merged.

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use unicode_width::UnicodeWidthStr;

use crate::keymap::{self, Bind, Keymap};
use crate::keys::{Key, KeyCode, Mods};

const LONG_ITEM: usize = 120;
const ABBREVIATIONS: &[&str] =
    &["vs", "etc", "mr", "mrs", "ms", "dr", "prof", "sr", "jr", "st", "no", "cf", "al", "approx", "fig", "vol"];
pub const CELL_SEP: &str = "·";
const OPTS: Options = Options::ENABLE_TABLES.union(Options::ENABLE_STRIKETHROUGH).union(Options::ENABLE_TASKLISTS);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Para,
    Item,
    Heading,
    Row,
    Code,
}

/// One logical piece of a reply: a sentence, a list item, a heading, a table row or a code line.
#[derive(Debug, PartialEq, Eq)]
pub struct Unit {
    /// Plain projection: no markup, inline code keeps backticks, code lines keep indentation.
    pub text: String,
    pub kind: Kind,
    /// Prefix of the first display row and of continuation rows.
    pub lead: String,
    pub cont: String,
    /// Units with the same block join with a space when quoted, except code lines.
    pub block: usize,
    /// Byte ranges of the words in `text` (excluding table cell separators).
    pub words: Vec<(usize, usize)>,
}

/// Byte ranges of the whitespace-separated runs of `s`.
pub fn runs(s: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in s.char_indices() {
        match (c.is_whitespace(), start) {
            (true, Some(a)) => {
                out.push((a, i));
                start = None;
            }
            (false, None) => start = Some(i),
            _ => {}
        }
    }
    if let Some(a) = start {
        out.push((a, s.len()));
    }
    out
}

fn normalise(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Unit {
    fn new(text: String, kind: Kind, lead: String, cont: String, block: usize) -> Unit {
        let words = runs(&text).into_iter().filter(|&(a, b)| kind != Kind::Row || &text[a..b] != CELL_SEP).collect();
        Unit { text, kind, lead, cont, block, words }
    }
}

fn starts_sentence(c: char) -> bool {
    c.is_uppercase() || c.is_ascii_digit() || matches!(c, '"' | '\'' | '“' | '‘' | '`')
}

/// Dotted words, paths, URLs, lone initials and list numbers do not end a sentence.
fn may_end(word: &str, single_dot: bool) -> bool {
    if word.is_empty() || word.contains(['.', '/', '\\', '@']) {
        return false;
    }
    let lower = word.to_lowercase();
    if lower.starts_with("www") {
        return false;
    }
    if single_dot {
        if ABBREVIATIONS.contains(&lower.as_str()) {
            return false;
        }
        if word.chars().count() == 1 && word.chars().all(char::is_alphabetic) {
            return false;
        }
        if word.len() <= 2 && word.chars().all(|c| c.is_ascii_digit()) {
            return false;
        }
    }
    true
}

/// A terminator splits only outside code spans and before whitespace and a sentence start.
fn sentence_starts(s: &str) -> Vec<usize> {
    let cs: Vec<(usize, char)> = s.char_indices().collect();
    let mut starts = Vec::new();
    let mut code = false;
    let mut i = 0;
    while i < cs.len() {
        let c = cs[i].1;
        if c == '`' {
            code = !code;
            i += 1;
            continue;
        }
        if code || !matches!(c, '.' | '!' | '?') {
            i += 1;
            continue;
        }
        let first = i;
        let mut j = i;
        while j + 1 < cs.len() && matches!(cs[j + 1].1, '.' | '!' | '?') {
            j += 1;
        }
        i = j + 1;
        let mut k = i;
        while k < cs.len() && matches!(cs[k].1, ')' | ']' | '"' | '\'' | '”' | '’') {
            k += 1;
        }
        if k >= cs.len() || !cs[k].1.is_whitespace() {
            continue;
        }
        let mut m = k;
        while m < cs.len() && cs[m].1.is_whitespace() {
            m += 1;
        }
        if m >= cs.len() || !starts_sentence(cs[m].1) {
            continue;
        }
        let before = &s[..cs[first].0];
        let word = before.rsplit(char::is_whitespace).next().unwrap_or("");
        let word = word.trim_start_matches(|c: char| !c.is_alphanumeric());
        if may_end(word, c == '.' && j == first) {
            starts.push(cs[m].0);
            i = m;
        }
    }
    starts
}

/// The sentences of a whitespace-normalised paragraph.
pub fn split_sentences(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut prev = 0;
    for st in sentence_starts(s) {
        out.push(s[prev..st].trim().to_string());
        prev = st;
    }
    out.push(s[prev..].trim().to_string());
    out.retain(|x| !x.is_empty());
    out
}

/// Turns the raw markdown of one reply into its units, in document order.
pub fn parse(md: &str) -> Vec<Unit> {
    let mut b = Builder::default();
    for ev in Parser::new_ext(md, OPTS) {
        b.event(ev);
    }
    b.finish()
}

struct Pend {
    kind: Kind,
    lead: String,
    cont: String,
    text: String,
    cells: Vec<String>,
}

#[derive(Default)]
struct Builder {
    units: Vec<Unit>,
    cur: Option<Pend>,
    /// Continuation prefix of each open list item, innermost last.
    items: Vec<String>,
    /// One entry per open list: its next number, or `None` for a bullet list.
    lists: Vec<Option<u64>>,
    block: usize,
    code: Option<String>,
}

impl Builder {
    fn base(&self) -> String {
        self.items.last().cloned().unwrap_or_default()
    }

    fn open(&mut self, kind: Kind, lead: String, cont: String) {
        self.flush();
        self.cur = Some(Pend { kind, lead, cont, text: String::new(), cells: Vec::new() });
    }

    fn flush(&mut self) {
        let Some(p) = self.cur.take() else { return };
        let text = match p.kind {
            Kind::Row => {
                p.cells.iter().filter(|c| !c.is_empty()).cloned().collect::<Vec<_>>().join(&format!(" {CELL_SEP} "))
            }
            _ => normalise(&p.text),
        };
        if text.is_empty() {
            return;
        }
        self.block += 1;
        let pieces = match p.kind {
            Kind::Para => split_sentences(&text),
            Kind::Item if text.len() > LONG_ITEM => split_sentences(&text),
            _ => vec![text],
        };
        for (i, t) in pieces.into_iter().enumerate() {
            let lead = if i == 0 { p.lead.clone() } else { p.cont.clone() };
            self.units.push(Unit::new(t, p.kind, lead, p.cont.clone(), self.block));
        }
    }

    fn event(&mut self, ev: Event<'_>) {
        match ev {
            Event::Start(tag) => self.start(tag),
            Event::End(end) => self.end(end),
            Event::Text(t) | Event::Html(t) | Event::InlineHtml(t) | Event::FootnoteReference(t) => self.text(&t),
            Event::Code(t) => self.text(&format!("`{t}`")),
            Event::SoftBreak | Event::HardBreak => self.text(" "),
            Event::TaskListMarker(done) => {
                let parent = self.items.len().checked_sub(2).map(|i| self.items[i].clone()).unwrap_or_default();
                if let Some(p) = self.cur.as_mut()
                    && p.kind == Kind::Item
                {
                    p.lead = format!("{parent}{} ", if done { "☑" } else { "☐" });
                }
            }
            Event::Rule => self.flush(),
            _ => {}
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph => {
                // A loose item's first paragraph continues the item, so it keeps the bullet.
                let in_item = matches!(&self.cur, Some(p) if p.kind == Kind::Item && p.text.is_empty());
                if !in_item {
                    let b = self.base();
                    self.open(Kind::Para, b.clone(), b);
                }
            }
            Tag::Heading { .. } => self.open(Kind::Heading, String::new(), String::new()),
            Tag::CodeBlock(_) => {
                self.flush();
                self.code = Some(String::new());
            }
            Tag::List(start) => {
                self.flush();
                self.lists.push(start);
            }
            Tag::Item => {
                let parent = self.base();
                let marker = match self.lists.last_mut() {
                    Some(Some(n)) => {
                        let m = format!("{n}. ");
                        *n += 1;
                        m
                    }
                    _ => "• ".to_string(),
                };
                let cont = format!("{parent}{}", " ".repeat(UnicodeWidthStr::width(marker.as_str())));
                self.open(Kind::Item, format!("{parent}{marker}"), cont.clone());
                self.items.push(cont);
            }
            Tag::BlockQuote(_) | Tag::Table(_) => self.flush(),
            Tag::TableHead | Tag::TableRow => {
                let b = self.base();
                self.open(Kind::Row, b.clone(), b);
            }
            Tag::TableCell => {
                if let Some(p) = self.cur.as_mut() {
                    p.text.clear();
                }
            }
            _ => {}
        }
    }

    fn end(&mut self, end: TagEnd) {
        match end {
            TagEnd::Paragraph
            | TagEnd::Heading(_)
            | TagEnd::BlockQuote(_)
            | TagEnd::Table
            | TagEnd::TableHead
            | TagEnd::TableRow => self.flush(),
            TagEnd::Item => {
                self.flush();
                self.items.pop();
            }
            TagEnd::List(_) => {
                self.flush();
                self.lists.pop();
            }
            TagEnd::CodeBlock => {
                if let Some(body) = self.code.take() {
                    self.code_units(&body);
                }
            }
            TagEnd::TableCell => {
                if let Some(p) = self.cur.as_mut() {
                    let c = normalise(&p.text);
                    p.text.clear();
                    p.cells.push(c);
                }
            }
            _ => {}
        }
    }

    fn text(&mut self, t: &str) {
        if let Some(code) = self.code.as_mut() {
            code.push_str(t);
            return;
        }
        if self.cur.is_none() {
            let b = self.base();
            self.open(Kind::Para, b.clone(), b);
        }
        if let Some(p) = self.cur.as_mut() {
            p.text.push_str(t);
        }
    }

    fn code_units(&mut self, body: &str) {
        self.block += 1;
        let base = self.base();
        for line in body.lines() {
            let t = line.trim_end().replace('\t', "    ");
            if t.trim().is_empty() {
                continue;
            }
            self.units.push(Unit::new(t, Kind::Code, base.clone(), base.clone(), self.block));
        }
    }

    fn finish(mut self) -> Vec<Unit> {
        self.flush();
        self.units.retain(|u| !u.words.is_empty());
        self.units
    }
}

/// The units of one reply with the global word numbering the picker works in.
struct Doc {
    units: Vec<Unit>,
    word_unit: Vec<usize>,
    unit_span: Vec<(usize, usize)>,
}

impl Doc {
    fn new(units: Vec<Unit>) -> Doc {
        let mut word_unit = Vec::new();
        let mut unit_span = Vec::new();
        for (u, unit) in units.iter().enumerate() {
            let s = word_unit.len();
            word_unit.extend(std::iter::repeat_n(u, unit.words.len()));
            unit_span.push((s, word_unit.len()));
        }
        Doc { units, word_unit, unit_span }
    }

    /// The markdown of words `[lo, hi)`, retaining block breaks, list markers and code fences.
    fn quote_text(&self, lo: usize, hi: usize) -> String {
        let mut out = String::new();
        let mut prev: Option<&Unit> = None;
        for u in self.word_unit[lo]..=self.word_unit[hi - 1] {
            let unit = &self.units[u];
            let (ws, we) = self.unit_span[u];
            let (a, b) = (lo.max(ws), hi.min(we));
            let start = if a == ws { 0 } else { unit.words[a - ws].0 };
            let end = if b == we { unit.text.len() } else { unit.words[b - ws - 1].1 };
            let code = unit.kind == Kind::Code;
            match prev {
                None if code => out.push_str("```\n"),
                None => {}
                Some(p) => {
                    let pc = p.kind == Kind::Code;
                    out.push_str(match (pc, code) {
                        (true, true) => "\n",
                        (true, false) => "\n```\n\n",
                        (false, true) => "\n\n```\n",
                        (false, false) if p.block == unit.block => " ",
                        (false, false) if p.kind == Kind::Item && unit.kind == Kind::Item => "\n",
                        (false, false) => "\n\n",
                    });
                }
            }
            if unit.kind == Kind::Item && a == ws && !unit.lead.trim().is_empty() {
                out.push_str(&unit.lead.replace('•', "-").replace('☑', "- [x]").replace('☐', "- [ ]"));
            }
            out.push_str(&unit.text[start..end]);
            prev = Some(unit);
        }
        if prev.is_some_and(|p| p.kind == Kind::Code) {
            out.push_str("\n```");
        }
        out
    }

    fn block(&self, lo: usize, hi: usize) -> String {
        self.quote_text(lo, hi)
            .lines()
            .map(|l| if l.is_empty() { ">".to_string() } else { format!("> {l}") })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn add(v: &mut Vec<(usize, usize)>, lo: usize, hi: usize) {
    v.push((lo, hi));
    v.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (a, b) in v.drain(..) {
        match merged.last_mut() {
            Some(last) if a <= last.1 => last.1 = last.1.max(b),
            _ => merged.push((a, b)),
        }
    }
    *v = merged;
}

fn remove(v: &mut Vec<(usize, usize)>, lo: usize, hi: usize) {
    let mut out = Vec::new();
    for (a, b) in v.drain(..) {
        if b <= lo || a >= hi {
            out.push((a, b));
        } else {
            if a < lo {
                out.push((a, lo));
            }
            if b > hi {
                out.push((hi, b));
            }
        }
    }
    *v = out;
}

struct View {
    doc: Doc,
    /// Sorted, merged word ranges.
    marks: Vec<(usize, usize)>,
    cur: usize,
    anchor: Option<usize>,
    word_mode: bool,
    count: usize,
    pending_g: bool,
}

#[derive(Clone, Copy)]
enum Mv {
    Up(bool),
    Down(bool),
    Left(bool),
    Right(bool),
    Page(bool, bool),
    Half(bool),
    Top(bool),
    Bottom(bool),
    UnitStart,
    UnitEnd,
    Block(bool),
}

const MOTIONS: [(&Bind, Mv); 22] = [
    (&keymap::REPLY_UP, Mv::Up(false)),
    (&keymap::REPLY_DOWN, Mv::Down(false)),
    (&keymap::REPLY_LEFT, Mv::Left(false)),
    (&keymap::REPLY_RIGHT, Mv::Right(false)),
    (&keymap::REPLY_EXTEND_UP, Mv::Up(true)),
    (&keymap::REPLY_EXTEND_DOWN, Mv::Down(true)),
    (&keymap::REPLY_EXTEND_LEFT, Mv::Left(true)),
    (&keymap::REPLY_EXTEND_RIGHT, Mv::Right(true)),
    (&keymap::REPLY_PAGE_UP, Mv::Page(false, false)),
    (&keymap::REPLY_PAGE_DOWN, Mv::Page(true, false)),
    (&keymap::REPLY_EXTEND_PAGE_UP, Mv::Page(false, true)),
    (&keymap::REPLY_EXTEND_PAGE_DOWN, Mv::Page(true, true)),
    (&keymap::REPLY_HALF_UP, Mv::Half(false)),
    (&keymap::REPLY_HALF_DOWN, Mv::Half(true)),
    (&keymap::REPLY_TOP, Mv::Top(false)),
    (&keymap::REPLY_BOTTOM, Mv::Bottom(false)),
    (&keymap::REPLY_EXTEND_TOP, Mv::Top(true)),
    (&keymap::REPLY_EXTEND_BOTTOM, Mv::Bottom(true)),
    (&keymap::REPLY_UNIT_START, Mv::UnitStart),
    (&keymap::REPLY_UNIT_END, Mv::UnitEnd),
    (&keymap::REPLY_BLOCK_PREV, Mv::Block(false)),
    (&keymap::REPLY_BLOCK_NEXT, Mv::Block(true)),
];

const ACTIONS: [&Bind; 8] = [
    &keymap::REPLY_PREV_REPLY,
    &keymap::REPLY_NEXT_REPLY,
    &keymap::REPLY_CANCEL,
    &keymap::REPLY_QUOTE,
    &keymap::REPLY_GOTO_PREFIX,
    &keymap::REPLY_MARK,
    &keymap::REPLY_CLEAR,
    &keymap::REPLY_CLOSE,
];

#[derive(Debug, PartialEq, Eq)]
pub enum ReplyResult {
    Pending,
    Close,
    Quote(Vec<String>),
}

impl View {
    fn new(units: Vec<Unit>) -> View {
        View {
            doc: Doc::new(units),
            marks: Vec::new(),
            cur: 0,
            anchor: None,
            word_mode: false,
            count: 0,
            pending_g: false,
        }
    }

    fn unit(&self) -> usize {
        self.doc.word_unit[self.cur]
    }

    fn span(&self, u: usize) -> (usize, usize) {
        self.doc.unit_span[u]
    }

    fn global_word(&self, unit: usize, word: usize) -> Option<usize> {
        let &(lo, hi) = self.doc.unit_span.get(unit)?;
        (word < hi - lo).then(|| lo + word)
    }

    fn run(&mut self, name: &str, page: usize, rows: &[usize]) -> ReplyResult {
        let pending_g = std::mem::take(&mut self.pending_g);
        let count = std::mem::take(&mut self.count);
        match name {
            "cancel" => {
                return if self.anchor.take().is_none() && count == 0 {
                    ReplyResult::Close
                } else {
                    ReplyResult::Pending
                };
            }
            "quote" => {
                self.take_selection();
                return ReplyResult::Quote(self.quotes());
            }
            "goto_prefix" if !pending_g => {
                self.pending_g = true;
                return ReplyResult::Pending;
            }
            "mark" => {
                if !self.take_selection() {
                    self.toggle_unit();
                }
                return ReplyResult::Pending;
            }
            "clear" => {
                self.marks.clear();
                self.anchor = None;
                return ReplyResult::Pending;
            }
            "close" => return ReplyResult::Close,
            _ => {}
        }
        let mv = if name == "goto_prefix" {
            Mv::Top(false)
        } else if let Some((_, mv)) = MOTIONS.into_iter().find(|(b, _)| b.name == name) {
            mv
        } else {
            return ReplyResult::Pending;
        };
        if count > 1 && matches!(mv, Mv::Left(false) | Mv::Right(false)) {
            self.word_mode = true;
        }
        for _ in 0..count.max(1) {
            self.step(mv, page, rows);
        }
        ReplyResult::Pending
    }

    fn step(&mut self, mv: Mv, page: usize, rows: &[usize]) {
        match mv {
            Mv::Up(x) => self.up(x),
            Mv::Down(x) => self.down(x),
            Mv::Left(x) => self.left(x),
            Mv::Right(x) => self.right(x),
            Mv::Page(d, x) => self.page(d, page.max(1), x, rows),
            Mv::Half(d) => self.page(d, (page / 2).max(1), false, rows),
            Mv::Top(x) => self.go(0, x),
            Mv::Bottom(x) => self.go(self.doc.word_unit.len() - 1, x),
            Mv::UnitStart => {
                self.go(self.span(self.unit()).0, false);
                self.word_mode = true;
            }
            Mv::UnitEnd => {
                self.go(self.span(self.unit()).1 - 1, false);
                self.word_mode = true;
            }
            Mv::Block(d) => self.block(d),
        }
    }

    fn sel(&self) -> Option<(usize, usize)> {
        self.anchor.map(|a| (a.min(self.cur), a.max(self.cur) + 1))
    }

    fn go(&mut self, to: usize, extend: bool) {
        self.anchor = if extend { Some(self.anchor.unwrap_or(self.cur)) } else { None };
        self.cur = to;
        self.word_mode = false;
    }

    fn take_selection(&mut self) -> bool {
        let Some((s, e)) = self.sel() else { return false };
        self.anchor = None;
        add(&mut self.marks, s, e);
        true
    }

    /// Extending first goes to the edge of the current unit, then on by whole units.
    fn up(&mut self, extend: bool) {
        let u = self.unit();
        let (s, _) = self.span(u);
        if extend && self.cur != s {
            self.go(s, true);
        } else if u > 0 {
            self.go(self.span(u - 1).0, extend);
        } else {
            self.go(self.cur, extend);
        }
    }

    fn down(&mut self, extend: bool) {
        let u = self.unit();
        let (_, e) = self.span(u);
        if extend && self.cur != e - 1 {
            self.go(e - 1, true);
        } else if u + 1 < self.doc.units.len() {
            let (s, e) = self.span(u + 1);
            self.go(if extend { e - 1 } else { s }, extend);
        } else {
            self.go(self.cur, extend);
        }
    }

    /// The first plain Left/Right only reveals the cursor word; later ones move it.
    fn left(&mut self, extend: bool) {
        let reveal = !extend && !self.word_mode;
        self.go(if reveal { self.cur } else { self.cur.saturating_sub(1) }, extend);
        self.word_mode = true;
    }

    fn right(&mut self, extend: bool) {
        let reveal = !extend && !self.word_mode;
        self.go(if reveal { self.cur } else { (self.cur + 1).min(self.doc.word_unit.len() - 1) }, extend);
        self.word_mode = true;
    }

    fn page(&mut self, forward: bool, page: usize, extend: bool, rows: &[usize]) {
        let last = self.doc.units.len() - 1;
        let from = self.unit();
        let offset = |n: usize| if forward { n.saturating_add(page) } else { n.saturating_sub(page) };
        let mut to = if rows.len() == self.doc.units.len() {
            let row = offset(rows[from]);
            rows.partition_point(|&r| r <= row).saturating_sub(1)
        } else {
            offset(from).min(last)
        };
        if forward && to <= from {
            to = (from + 1).min(last);
        }
        if !forward && to >= from {
            to = from.saturating_sub(1);
        }
        let (s, e) = self.span(to);
        self.go(if extend && forward { e - 1 } else { s }, extend);
    }

    fn block_start(&self, u: usize) -> usize {
        let b = self.doc.units[u].block;
        (0..=u).find(|&i| self.doc.units[i].block == b).unwrap_or(u)
    }

    fn block(&mut self, forward: bool) {
        let u = self.unit();
        let first = self.block_start(u);
        let to = if forward {
            let b = self.doc.units[u].block;
            (u + 1..self.doc.units.len()).find(|&i| self.doc.units[i].block != b)
        } else if self.cur > self.span(first).0 {
            Some(first)
        } else {
            first.checked_sub(1).map(|p| self.block_start(p))
        };
        if let Some(t) = to {
            self.go(self.span(t).0, false);
        }
    }

    fn toggle_unit(&mut self) {
        let (s, e) = self.span(self.unit());
        if self.marks.iter().any(|&(a, b)| a <= s && e <= b) {
            remove(&mut self.marks, s, e);
        } else {
            add(&mut self.marks, s, e);
        }
    }

    fn quotes(&self) -> Vec<String> {
        if self.marks.is_empty() {
            let (s, e) = self.span(self.unit());
            vec![self.doc.block(s, e)]
        } else {
            self.marks.iter().map(|&(a, b)| self.doc.block(a, b)).collect()
        }
    }
}

/// Marks and cursor are kept separately for each quotable reply.
pub struct ReplyPicker {
    views: Vec<View>,
    at: usize,
}

impl ReplyPicker {
    /// Takes replies oldest first and opens on the newest one that has text.
    pub fn open(replies: &[String]) -> Option<Self> {
        Self::open_at(replies, None)
    }

    /// `target` indexes the input, before replies without selectable text are skipped.
    pub fn open_at(replies: &[String], target: Option<usize>) -> Option<Self> {
        let mut views = Vec::new();
        let mut at = None;
        for (i, md) in replies.iter().enumerate() {
            let units = parse(md);
            if !units.is_empty() {
                if target.is_none_or(|t| t == i) {
                    at = Some(views.len());
                }
                views.push(View::new(units));
            }
        }
        Some(Self { views, at: at? })
    }

    fn view(&self) -> &View {
        &self.views[self.at]
    }

    fn view_mut(&mut self) -> &mut View {
        &mut self.views[self.at]
    }

    /// Runs a `reply` keymap action by name. `page` is the number of visible units.
    pub fn run(&mut self, name: &str, page: usize) -> ReplyResult {
        self.run_with_rows(name, page, &[])
    }

    fn run_with_rows(&mut self, name: &str, page: usize, rows: &[usize]) -> ReplyResult {
        if matches!(name, "prev_reply" | "next_reply") {
            let v = self.view_mut();
            let n = std::mem::take(&mut v.count).max(1);
            v.anchor = None;
            v.pending_g = false;
            self.at = if name == "prev_reply" { self.at.saturating_sub(n) } else { (self.at + n).min(self.len() - 1) };
            ReplyResult::Pending
        } else {
            self.view_mut().run(name, page, rows)
        }
    }

    /// Resolves a keymap chord. Layouts that page by rows supply the starting row of each unit;
    /// with no row map the page size counts units instead.
    pub fn on_key(&mut self, key: &Key, km: &Keymap, page: usize, rows: &[usize]) -> ReplyResult {
        let hit = |b: &Bind| km.hit(b, key);
        if let Some(b) = ACTIONS[..2].iter().find(|b| hit(b)) {
            return self.run_with_rows(b.name, page, rows);
        }
        if !key.mods.intersects(Mods::CTRL | Mods::ALT)
            && let KeyCode::Char(d @ '0'..='9') = key.code
            && (d != '0' || self.view().count > 0)
        {
            self.digit(d as usize - '0' as usize);
            return ReplyResult::Pending;
        }
        let name = ACTIONS[2..]
            .iter()
            .copied()
            .chain(MOTIONS.into_iter().map(|(b, _)| b))
            .find(|b| hit(b))
            .map_or("", |b| b.name);
        self.run_with_rows(name, page, rows)
    }

    /// Accumulates a Vim count. A leading zero moves to the start of the unit.
    pub fn digit(&mut self, d: usize) {
        if d > 9 {
            return;
        }
        let v = self.view_mut();
        if d == 0 && v.count == 0 {
            v.run("unit_start", 1, &[]);
        } else {
            v.pending_g = false;
            v.count = (v.count * 10 + d).min(999);
        }
    }

    /// Zero-based index among quotable replies, oldest first.
    pub fn index(&self) -> usize {
        self.at
    }

    pub fn len(&self) -> usize {
        self.views.len()
    }

    pub fn is_empty(&self) -> bool {
        self.views.is_empty()
    }

    pub fn units(&self) -> &[Unit] {
        &self.view().doc.units
    }

    pub fn current_unit(&self) -> usize {
        self.view().unit()
    }

    /// Cursor word within the current unit, even when the whole unit is highlighted.
    pub fn current_word(&self) -> usize {
        let v = self.view();
        v.cur - v.span(v.unit()).0
    }

    pub fn word_mode(&self) -> bool {
        self.view().word_mode
    }

    pub fn mark_count(&self) -> usize {
        self.view().marks.len()
    }

    pub fn selecting(&self) -> bool {
        self.view().anchor.is_some()
    }

    pub fn marked(&self, unit: usize, word: usize) -> bool {
        let v = self.view();
        v.global_word(unit, word).is_some_and(|g| v.marks.iter().any(|&(a, b)| a <= g && g < b))
    }

    pub fn selected(&self, unit: usize, word: usize) -> bool {
        let v = self.view();
        v.global_word(unit, word).zip(v.sel()).is_some_and(|(g, (a, b))| a <= g && g < b)
    }

    /// Moves to the clicked unit, dropping the current selection, and toggles its mark.
    pub fn click(&mut self, unit: usize) {
        let v = self.view_mut();
        if let Some(&(start, _)) = v.doc.unit_span.get(unit) {
            v.count = 0;
            v.pending_g = false;
            v.go(start, false);
            v.toggle_unit();
        }
    }

    /// Replaces the active selection with an inclusive range of `(unit, word)` positions.
    pub fn drag(&mut self, from: (usize, usize), to: (usize, usize)) {
        let v = self.view_mut();
        if let (Some(a), Some(b)) = (v.global_word(from.0, from.1), v.global_word(to.0, to.1)) {
            v.count = 0;
            v.pending_g = false;
            v.anchor = Some(a);
            v.cur = b;
            v.word_mode = true;
        }
    }
}
