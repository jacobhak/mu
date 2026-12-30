//! Neutral styled text: spans carry colour roles and attributes, never a terminal's colours.
use mu_base::text::{grapheme_width, sanitize};
use std::borrow::Cow;
use std::sync::Arc;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    Strong,
    Muted,
    Faint,
    Thinking,
    Line,
    LineFaint,
    /// Recessed panel behind cards and the user prompt: the palette's `dark_background`.
    Surface,
    Selected,
    Accent,
    AccentSoft,
    Ok,
    Warn,
    Err,
    ErrSoft,
    Literal,
    Tool,
    SynKeyword,
    SynFunction,
    SynString,
    SynNumber,
    SynType,
    SynComment,
    SynPunct,
    // Roles that name what the content is. A palette may colour them apart; the defaults are the
    // colours these things have always had, so a terminal looks the same.
    /// A command to run: a bash card's `$ command`.
    Command,
    /// Inline code.
    Code,
    /// Link text.
    Link,
    /// A markdown heading.
    Heading,
    /// A list marker.
    Marker,
    /// What a subagent's session cost.
    Cost,
    /// A diff's added row, and the part of a changed row that was added.
    Added,
    Removed,
    AddedSpan,
    RemovedSpan,
    /// A card's border when nothing is pending or wrong.
    Border,
    /// A merged pull request, or an issue closed as done.
    Merged,
}

impl Role {
    pub const COUNT: usize = Role::Merged as usize + 1;
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Attrs(u8);

impl Attrs {
    pub const BOLD: Attrs = Attrs(1);
    pub const DIM: Attrs = Attrs(2);
    pub const ITALIC: Attrs = Attrs(4);
    pub const UNDERLINE: Attrs = Attrs(8);
    pub const REVERSE: Attrs = Attrs(16);
    pub const STRIKE: Attrs = Attrs(32);

    pub fn has(self, a: Attrs) -> bool {
        self.0 & a.0 == a.0
    }

    pub fn with(self, a: Attrs) -> Attrs {
        Attrs(self.0 | a.0)
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Span {
    pub text: String,
    pub fg: Option<Role>,
    pub bg: Option<Role>,
    pub attrs: Attrs,
    /// Where the text links to. Only a `link_ok` URL goes here.
    pub link: Option<Arc<str>>,
}

pub type Line = Vec<Span>;

/// The text, and a copy with other text, that `layout`, `wrap` and `truncate` need of a span type.
pub trait Piece: Clone {
    fn text(&self) -> &str;
    /// A span with this one's style and link and other text.
    fn with_text(&self, text: String) -> Self;
}

pub fn clean(text: String) -> String {
    match sanitize(&text) {
        Cow::Borrowed(_) => text,
        Cow::Owned(clean) => clean,
    }
}

impl Span {
    /// Control characters are replaced by glyphs.
    pub fn new(text: impl Into<String>) -> Span {
        Span { text: clean(text.into()), ..Span::default() }
    }

    pub fn fg(mut self, r: Role) -> Span {
        self.fg = Some(r);
        self
    }

    pub fn bg(mut self, r: Role) -> Span {
        self.bg = Some(r);
        self
    }

    pub fn attrs(mut self, a: Attrs) -> Span {
        self.attrs = self.attrs.with(a);
        self
    }

    pub fn link(mut self, url: &str) -> Span {
        self.link = link(url);
        self
    }
}

impl Piece for Span {
    fn text(&self) -> &str {
        &self.text
    }

    fn with_text(&self, text: String) -> Span {
        Span { text: clean(text), ..self.clone() }
    }
}

/// Longest URL written as a hyperlink.
pub const LINK_MAX: usize = 2048;

/// Whether `url` is safe to put in an OSC 8 escape: an http(s) URL with no control character and no space.
pub fn link_ok(url: &str) -> bool {
    (url.starts_with("http://") || url.starts_with("https://"))
        && url.len() <= LINK_MAX
        && !url.chars().any(|c| c.is_control() || c == ' ')
}

/// A span's link, when it is one that can be written.
pub fn link(url: &str) -> Option<Arc<str>> {
    link_ok(url).then(|| Arc::from(url))
}

/// The local path of a `file:///` or `file://localhost/` URL, stripping any `?query` or `#fragment`.
pub fn file_url_path(url: &str) -> Option<std::path::PathBuf> {
    if url.len() > LINK_MAX || url.chars().any(char::is_control) {
        return None;
    }
    let rest = url.strip_prefix("file://localhost").or_else(|| url.strip_prefix("file://"))?;
    if !rest.starts_with('/') {
        return None;
    }
    decode_path(rest)
}

/// A filesystem path written as a Markdown destination (absolute, `~/…`, or relative), not a URL with a scheme or
/// authority.
pub fn local_link_path(url: &str) -> Option<std::path::PathBuf> {
    if url.len() > LINK_MAX || url.starts_with("//") || url.chars().any(char::is_control) {
        return None;
    }
    let path = decode_path(url)?;
    let text = path.to_str()?;
    if text.is_empty() || text.contains('\\') || text.chars().any(char::is_control) || path.file_name().is_none() {
        return None;
    }
    let ok = if url.starts_with('/') { path.is_absolute() } else { path.is_relative() && !text.contains(':') };
    ok.then_some(path)
}

fn decode_path(rest: &str) -> Option<std::path::PathBuf> {
    let raw = rest.split(['#', '?']).next()?;
    let mut out = Vec::with_capacity(raw.len());
    let b = raw.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hi = (b[i + 1] as char).to_digit(16)?;
            let lo = (b[i + 2] as char).to_digit(16)?;
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    let decoded = String::from_utf8(out).ok()?;
    (!decoded.contains('\0')).then(|| std::path::PathBuf::from(decoded))
}

pub fn plain(text: impl Into<String>) -> Line {
    vec![Span::new(text)]
}

/// Pads `l` with spaces to `width` columns and gives every span without its own background `bg`.
/// Call after wrapping: a line wider than `width` is returned unpadded.
pub fn fill(l: &[Span], width: usize, bg: Option<Role>) -> Line {
    let mut out: Line = l.iter().map(|s| Span { bg: s.bg.or(bg), ..s.clone() }).collect();
    let pad = width.saturating_sub(line_width(l));
    if pad > 0 {
        out.push(Span { text: " ".repeat(pad), bg, ..Span::default() });
    }
    out
}

pub fn line_width<P: Piece>(l: &[P]) -> usize {
    l.iter().map(|s| s.text().graphemes(true).map(grapheme_width).sum::<usize>()).sum()
}

pub fn line_text<P: Piece>(l: &[P]) -> String {
    l.iter().map(|s| s.text()).collect()
}

/// One grapheme cluster of the source line, placed by `layout`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    /// Wrapped row and the column where the cluster starts.
    pub row: usize,
    pub col: usize,
    pub width: usize,
    /// Char offset of the cluster's first char in the source text.
    pub src: usize,
    /// Display column of the cluster's start in the *unwrapped* line.
    pub disp: usize,
}

/// A line hard-wrapped at a width, with where every cluster landed. The single source of wrap
/// geometry: drawing, cursor placement and the composer all read it.
#[derive(Clone, Debug)]
pub struct Layout<P> {
    pub rows: Vec<Vec<P>>,
    pub cells: Vec<Cell>,
    /// Row and column just after the last cluster.
    pub end: (usize, usize),
    /// Number of chars in the source text.
    pub chars: usize,
}

impl<P> Layout<P> {
    /// Row and column of the cluster containing char offset `idx`; the end position for `idx` past the text.
    pub fn locate_char(&self, idx: usize) -> (usize, usize) {
        match self.cells.iter().rev().find(|c| c.src <= idx) {
            Some(c) if idx < self.chars => (c.row, c.col),
            _ => self.end,
        }
    }

    /// Where the cursor sits after the clusters that start before display column `target` of the
    /// unwrapped line.
    pub fn locate_col(&self, target: usize) -> (usize, usize) {
        match self.cells.iter().take_while(|c| c.disp < target).last() {
            Some(c) => (c.row, c.col + c.width),
            None => (0, 0),
        }
    }
}

/// Hard-wraps `l` at `width` columns by grapheme cluster, preserving span styles. A cluster wider
/// than `width` sits alone on its row. An empty line yields one empty row.
pub fn layout<P: Piece>(l: &[P], width: usize) -> Layout<P> {
    let width = width.max(1);
    let mut rows: Vec<Vec<P>> = vec![vec![]];
    let mut cells = Vec::new();
    let (mut row, mut col, mut disp, mut src) = (0, 0, 0, 0);
    for s in l {
        let mut cur = String::new();
        for g in s.text().graphemes(true) {
            let w = grapheme_width(g);
            if col > 0 && col + w > width {
                if !cur.is_empty() {
                    rows[row].push(s.with_text(std::mem::take(&mut cur)));
                }
                rows.push(vec![]);
                row += 1;
                col = 0;
            }
            cells.push(Cell { row, col, width: w, src, disp });
            cur.push_str(g);
            col += w;
            disp += w;
            src += g.chars().count();
        }
        if !cur.is_empty() {
            rows[row].push(s.with_text(cur));
        }
    }
    Layout { rows, cells, end: (row, col), chars: src }
}

/// Hard-wraps at `width` columns, preserving span styles. An empty line yields one empty line.
pub fn wrap<P: Piece>(l: &[P], width: usize) -> Vec<Vec<P>> {
    layout(l, width).rows
}

/// Cuts to `width` columns by grapheme cluster, ending with `…` when cut.
pub fn truncate<P: Piece>(l: &[P], width: usize) -> Vec<P> {
    if line_width(l) <= width {
        return l.to_vec();
    }
    let mut out: Vec<P> = vec![];
    let mut col = 0;
    'outer: for s in l {
        let mut cur = String::new();
        for g in s.text().graphemes(true) {
            let w = grapheme_width(g);
            if col + w + 1 > width {
                if !cur.is_empty() {
                    out.push(s.with_text(cur));
                }
                out.push(s.with_text("…".into()));
                break 'outer;
            }
            cur.push_str(g);
            col += w;
        }
        out.push(s.with_text(cur));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_and_truncate_by_display_width() {
        let l = plain("ab日本cd");
        let w = wrap(&l, 4);
        assert_eq!(w.iter().map(|r| line_text(r)).collect::<Vec<_>>(), ["ab日", "本cd"]);
        assert_eq!(line_text(&truncate(&l, 5)), "ab日…");
        assert_eq!(wrap::<Span>(&[], 4).len(), 1);
    }

    #[test]
    fn a_link_that_wraps_keeps_its_style_on_each_row() {
        let l = vec![Span::new("abcdef").link("https://a.test/x").fg(Role::Accent).attrs(Attrs::BOLD)];
        let rows = wrap(&l, 3);
        assert_eq!(rows.len(), 2);
        for (row, text) in rows.iter().zip(["abc", "def"]) {
            assert_eq!(row, &[Span { text: text.into(), ..l[0].clone() }]);
        }
        let cut = truncate(&l, 4);
        assert!(cut.iter().all(|s| s.link.is_some() && s.fg == Some(Role::Accent)), "{cut:?}");
    }

    #[test]
    fn only_plain_http_urls_become_links() {
        assert!(link_ok("https://a.test/x?y=1#z"));
        assert!(link_ok("http://a.test"));
        for bad in [
            "ftp://a.test",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "https://a.test/\x1b]8;;x",
            "https://a b",
            "https://a.test/\x07",
            "https://a.test/\u{9c}",
            "https://a.test/\u{7f}",
        ] {
            assert!(!link_ok(bad), "{bad:?}");
        }
        assert!(!link_ok(&format!("https://a.test/{}", "a".repeat(LINK_MAX))));
        assert!(link("https://a b").is_none());
    }

    #[test]
    fn controls_become_glyphs_and_tabs_have_width() {
        let l = plain("a\x1b]52;c;aGk=\x07b\x1b[2Jc\u{9b}d\te");
        let t = line_text(&l);
        assert!(!t.chars().any(|c| c.is_control()), "{t:?}");
        assert!(t.starts_with("a\u{241b}]52"));
        assert_eq!(line_width(&l), t.chars().count());
    }

    #[test]
    fn attrs_combine() {
        let a = Attrs::default().with(Attrs::BOLD).with(Attrs::STRIKE);
        assert!(a.has(Attrs::BOLD) && a.has(Attrs::STRIKE) && !a.has(Attrs::DIM));
        assert!(Attrs::default().is_empty());
    }
}
