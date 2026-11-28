//! Golden files for pinning tests: `check` compares text with a committed file, and
//! `MU_BLESS=1 cargo test` rewrites the file instead. Styled lines print as `«style|text»` runs.

use crate::text::line::Line;
use crossterm::style::{Attribute, Color, ContentStyle};
use std::path::PathBuf;

fn color(c: Color) -> String {
    match c {
        Color::Rgb { r, g, b } => format!("#{r:02x}{g:02x}{b:02x}"),
        Color::AnsiValue(n) => format!("ansi{n}"),
        other => format!("{other:?}").to_lowercase(),
    }
}

pub(crate) fn style_text(s: &ContentStyle) -> String {
    let mut parts = Vec::new();
    if let Some(c) = s.foreground_color {
        parts.push(format!("fg={}", color(c)));
    }
    if let Some(c) = s.background_color {
        parts.push(format!("bg={}", color(c)));
    }
    if let Some(c) = s.underline_color {
        parts.push(format!("ul={}", color(c)));
    }
    for (a, name) in [
        (Attribute::Bold, "bold"),
        (Attribute::Dim, "dim"),
        (Attribute::Italic, "italic"),
        (Attribute::Underlined, "underline"),
        (Attribute::Reverse, "reverse"),
        (Attribute::CrossedOut, "strike"),
    ] {
        if s.attributes.has(a) {
            parts.push(name.to_string());
        }
    }
    parts.join(" ")
}

/// One row per line, `NNN: ` then runs of equal style and link (`«style|text»`; a plain run has no
/// markers), then `¶` so trailing spaces show.
pub(crate) fn lines_text(lines: &[Line]) -> String {
    let mut out = String::new();
    for (i, l) in lines.iter().enumerate() {
        out.push_str(&format!("{i:03}: "));
        let mut runs: Vec<(String, Option<&str>, String)> = Vec::new();
        for s in l.iter().filter(|s| !s.text.is_empty()) {
            let (st, link) = (style_text(&s.style), s.link.as_deref());
            match runs.last_mut() {
                Some((rs, rl, text)) if *rs == st && *rl == link => text.push_str(&s.text),
                _ => runs.push((st, link, s.text.clone())),
            }
        }
        for (st, link, text) in runs {
            let mut tag = st;
            if let Some(url) = link {
                if !tag.is_empty() {
                    tag.push(' ');
                }
                tag.push_str(&format!("link={url}"));
            }
            if tag.is_empty() {
                out.push_str(&text);
            } else {
                out.push_str(&format!("«{tag}|{text}»"));
            }
        }
        out.push_str("¶\n");
    }
    out
}

fn path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("golden").join(name)
}

/// Asserts `actual` equals `golden/<name>`; with `MU_BLESS` set it writes the file instead.
pub(crate) fn check(name: &str, actual: &str) {
    let p = path(name);
    if std::env::var_os("MU_BLESS").is_some() {
        std::fs::create_dir_all(p.parent().expect("golden dir")).expect("create golden dir");
        std::fs::write(&p, actual).expect("write golden");
        return;
    }
    let want = std::fs::read_to_string(&p).unwrap_or_default();
    if want != actual {
        let first = want.lines().zip(actual.lines()).position(|(a, b)| a != b).unwrap_or(want.lines().count());
        panic!(
            "golden {name} differs (first at row {}); regenerate with MU_BLESS=1 and review the diff.\n--- actual ---\n{actual}",
            first + 1
        );
    }
}
