use crate::theme::Theme;
use crossterm::style::{Attribute, Color, ContentStyle, StyledContent};
pub use mu_front::style::link_ok;
use mu_front::style::{Attrs, Piece};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Span {
    pub text: String,
    pub style: ContentStyle,
    /// Where the text links to (an OSC 8 hyperlink). Never inline escape bytes in `text`: only a
    /// `link_ok` URL goes here, and `to_ansi` writes the escapes.
    pub link: Option<Arc<str>>,
}

pub type Line = Vec<Span>;

pub fn span(text: impl Into<String>, style: ContentStyle) -> Span {
    Span { text: mu_front::style::clean(text.into()), style, link: None }
}

impl Piece for Span {
    fn text(&self) -> &str {
        &self.text
    }

    fn with_text(&self, text: String) -> Span {
        Span { link: self.link.clone(), ..span(text, self.style) }
    }
}

/// The one place a role becomes a crossterm colour: the role's foreground (and Dim where the
/// palette fell back to SGR dim), its background, and the attributes.
pub fn to_content(s: &mu_front::style::Span, theme: &Theme) -> Span {
    let mut style = ContentStyle::default();
    for (a, attr) in [
        (Attrs::BOLD, Attribute::Bold),
        (Attrs::DIM, Attribute::Dim),
        (Attrs::ITALIC, Attribute::Italic),
        (Attrs::UNDERLINE, Attribute::Underlined),
        (Attrs::REVERSE, Attribute::Reverse),
        (Attrs::STRIKE, Attribute::CrossedOut),
    ] {
        if s.attrs.has(a) {
            style.attributes.set(attr);
        }
    }
    if let Some(r) = s.fg {
        style = theme.apply(r, style);
    }
    style.background_color = s.bg.and_then(|r| theme.color(r));
    Span { link: s.link.clone(), ..span(s.text.clone(), style) }
}

pub fn to_lines(lines: &[mu_front::style::Line], theme: &Theme) -> Vec<Line> {
    lines.iter().map(|l| l.iter().map(|s| to_content(s, theme)).collect()).collect()
}

static HYPERLINKS: AtomicBool = AtomicBool::new(true);

/// `[display] hyperlinks`: whether `to_ansi` writes OSC 8 links.
pub fn set_hyperlinks(on: bool) {
    HYPERLINKS.store(on, Ordering::Relaxed);
}

pub fn plain(text: impl Into<String>) -> Line {
    vec![span(text, ContentStyle::default())]
}

pub fn styled(text: impl Into<String>, f: impl FnOnce(ContentStyle) -> ContentStyle) -> Line {
    vec![span(text, f(ContentStyle::default()))]
}

pub fn dim() -> ContentStyle {
    let mut s = ContentStyle::default();
    s.attributes.set(Attribute::Dim);
    s
}

pub fn bold() -> ContentStyle {
    let mut s = ContentStyle::default();
    s.attributes.set(Attribute::Bold);
    s
}

pub fn line_width(l: &Line) -> usize {
    mu_front::style::line_width(l)
}

pub fn line_text(l: &Line) -> String {
    mu_front::style::line_text(l)
}

pub type Layout = mu_front::style::Layout<Span>;

/// Hard-wraps `l` at `width` columns by grapheme cluster, preserving span styles. A cluster wider
/// than `width` sits alone on its row. An empty line yields one empty row.
pub fn layout(l: &Line, width: usize) -> Layout {
    mu_front::style::layout(l, width)
}

/// Hard-wraps at `width` columns, preserving span styles. An empty line yields one empty line.
pub fn wrap(l: &Line, width: usize) -> Vec<Line> {
    mu_front::style::wrap(l, width)
}

/// Cuts to `width` columns by grapheme cluster, ending with `…` when cut.
pub fn truncate(l: &Line, width: usize) -> Line {
    mu_front::style::truncate(l, width)
}

/// Background-only style; `None` is the terminal default.
pub fn bg(c: Option<Color>) -> ContentStyle {
    ContentStyle { background_color: c, ..Default::default() }
}

/// Pads `l` with spaces to `width` columns and gives every span without its own background `bg`.
/// Call after wrapping: a line wider than `width` is returned unpadded.
pub fn fill(l: &Line, width: usize, bg: Option<Color>) -> Line {
    let mut out: Line = l
        .iter()
        .map(|s| {
            let style = ContentStyle { background_color: s.style.background_color.or(bg), ..s.style };
            Span { link: s.link.clone(), ..span(s.text.clone(), style) }
        })
        .collect();
    let pad = width.saturating_sub(line_width(l));
    if pad > 0 {
        out.push(span(" ".repeat(pad), self::bg(bg)));
    }
    out
}

/// Renders a line as an ANSI string without a trailing newline.
pub fn to_ansi(l: &Line) -> String {
    to_ansi_with(l, HYPERLINKS.load(Ordering::Relaxed))
}

/// `to_ansi`, with OSC 8 hyperlinks written or left out. Every call closes its own links, so a row
/// that ends inside a link does not carry it to the next.
pub fn to_ansi_with(l: &Line, hyperlinks: bool) -> String {
    let mut out = String::new();
    let mut open: Option<&str> = None;
    for s in l {
        let want = s.link.as_deref().filter(|u| hyperlinks && link_ok(u));
        if want != open {
            if open.is_some() {
                out.push_str("\x1b]8;;\x1b\\");
            }
            if let Some(url) = want {
                out.push_str("\x1b]8;;");
                out.push_str(url);
                out.push_str("\x1b\\");
            }
            open = want;
        }
        if s.style == ContentStyle::default() {
            out.push_str(&s.text);
        } else {
            out.push_str(&StyledContent::new(s.style, &s.text).to_string());
        }
    }
    if open.is_some() {
        out.push_str("\x1b]8;;\x1b\\");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_base::text::sanitize;
    use mu_front::style::{LINK_MAX, Role, link};

    #[test]
    fn a_neutral_span_becomes_a_styled_one() {
        let t = crate::theme::get();
        let n =
            mu_front::style::Span::new("hi").fg(Role::Err).bg(Role::Surface).attrs(Attrs::BOLD).link("https://a.test");
        let s = to_content(&n, t);
        let mut want = t.apply(Role::Err, bold());
        want.background_color = t.color(Role::Surface);
        assert_eq!((s.text.as_str(), s.style, s.link.as_deref()), ("hi", want, Some("https://a.test")));
    }

    #[test]
    fn wrap_and_truncate_by_display_width() {
        let l = plain("ab日本cd");
        let w = wrap(&l, 4);
        assert_eq!(w.iter().map(line_text).collect::<Vec<_>>(), ["ab日", "本cd"]);
        assert_eq!(line_text(&truncate(&l, 5)), "ab日…");
        assert_eq!(wrap(&vec![], 4).len(), 1);
    }

    fn linked(text: &str, url: &str) -> Span {
        Span { link: link(url), ..span(text, ContentStyle::default()) }
    }

    #[test]
    fn a_linked_span_is_wrapped_in_osc_8() {
        let l = vec![
            span("see ", ContentStyle::default()),
            linked("here", "https://a.test/x"),
            span(" now", ContentStyle::default()),
        ];
        assert_eq!(to_ansi_with(&l, true), "see \x1b]8;;https://a.test/x\x1b\\here\x1b]8;;\x1b\\ now");
        assert_eq!(to_ansi_with(&l, false), "see here now");
    }

    #[test]
    fn a_link_that_wraps_closes_and_reopens_on_each_row() {
        let rows = wrap(&vec![linked("abcdef", "https://a.test/x")], 3);
        assert_eq!(rows.len(), 2);
        for (row, text) in rows.iter().zip(["abc", "def"]) {
            assert_eq!(to_ansi_with(row, true), format!("\x1b]8;;https://a.test/x\x1b\\{text}\x1b]8;;\x1b\\"));
        }
        let cut = truncate(&vec![linked("abcdef", "https://a.test/x")], 4);
        assert!(cut.iter().all(|s| s.link.is_some()), "{cut:?}");
        assert!(fill(&rows[0], 5, None).iter().filter(|s| s.link.is_some()).count() == 1);
    }

    #[test]
    fn adjacent_links_to_different_places_stay_apart() {
        let l = vec![linked("a", "https://a.test"), linked("b", "https://b.test")];
        assert_eq!(
            to_ansi_with(&l, true),
            "\x1b]8;;https://a.test\x1b\\a\x1b]8;;\x1b\\\x1b]8;;https://b.test\x1b\\b\x1b]8;;\x1b\\"
        );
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
        // A span that carries a bad URL anyway is written without a link.
        let l = vec![Span { link: Some(Arc::from("https://a.test/\x1b[2J")), ..span("x", ContentStyle::default()) }];
        assert_eq!(to_ansi_with(&l, true), "x");
    }

    /// A source that knows `#7` is an open PR of acme/mu.
    struct Known;

    impl mu_front::github::RefSource for Known {
        fn session_repo(&self) -> Option<mu_front::github::Repo> {
            Some(mu_front::github::Repo::github("acme", "mu"))
        }
        fn known_repos(&self) -> Vec<mu_front::github::Repo> {
            vec![]
        }
        fn dir(&self) -> Option<std::path::PathBuf> {
            None
        }
        fn lookup(&self, key: &mu_front::github::RefKey) -> mu_front::github::RefState {
            use mu_front::github::{PrState, RefInfo, RefKey, RefKind, RefState, Repo};
            if *key == RefKey::number(&Repo::github("acme", "mu"), 7) {
                RefState::Resolved(RefInfo {
                    kind: RefKind::Pr(PrState::Open),
                    title: String::new(),
                    url: "https://github.com/acme/mu/pull/7".into(),
                })
            } else {
                RefState::Missing
            }
        }
    }

    #[test]
    fn a_resolved_reference_is_written_as_an_osc_8_link_after_its_glyph() {
        let md = mu_front::text::markdown::Markdown::new("see #7 and #8");
        let cx = mu_front::layout::LayoutCx::new(40, crate::text::highlight::syntax()).refs(Some(&Known));
        let rows = to_lines(&md.render(&cx, true), crate::theme::get());
        assert_eq!(line_text(&rows[0]), "see ●\u{a0}#7 and #8");
        let on = to_ansi_with(&rows[0], true);
        let link = "https://github.com/acme/mu/pull/7";
        assert!(on.contains(&format!("\x1b]8;;{link}\x1b\\")), "{on:?}");
        assert_eq!(on.matches("\x1b]8;;\x1b\\").count(), 1, "one link, closed once: {on:?}");
        assert!(on.find("●").unwrap() > on.find("\x1b]8;;http").unwrap(), "the glyph is inside the link: {on:?}");
        assert!(!to_ansi_with(&rows[0], false).contains("\x1b]8"), "[display] hyperlinks = false writes no link");
    }

    #[test]
    fn controls_become_glyphs_and_tabs_have_width() {
        let l = plain("a\x1b]52;c;aGk=\x07b\x1b[2Jc\u{9b}d\te");
        let t = line_text(&l);
        assert!(!t.chars().any(|c| c.is_control()), "{t:?}");
        assert!(t.starts_with("a\u{241b}]52"));
        assert_eq!(line_width(&l), t.chars().count());
        assert_eq!(sanitize("ab\tc"), "ab  c");
        assert_eq!(sanitize("\tx"), "    x");
        assert_eq!(sanitize("l1\nl2"), "l1\nl2");
    }
}
