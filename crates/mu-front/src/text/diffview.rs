//! Diff rows for edit and write cards: a `│` line-number gutter, coloured added/removed rows with
//! the changed part of a modified line reversed, and syntax-highlighted context. Reads both
//! omp-edit's numbered rows (`-8|code`, `+8|code`, ` 9|code`, an empty row for a gap) and plain unified diffs.
use crate::layout::LayoutCx;
use crate::style::{Attrs, Line, Role, Span};
use crate::text::highlight::Syntax;
use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Context,
    Added,
    Removed,
}

#[derive(Debug)]
enum Row<'a> {
    Code {
        kind: Kind,
        num: Option<usize>,
        address: Address,
        code: &'a str,
    },
    /// A hunk boundary: `@@ … @@` or omp-edit's empty gap row.
    Gap,
    /// File headers, `\ No newline at end of file` and anything else that is not code.
    Note(&'a str),
}

/// The exact left and right line numbers in a unified patch. Notes have neither.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Address {
    pub left: Option<usize>,
    pub right: Option<usize>,
}

/// Splits omp-edit's `12|code` into the number and the code.
fn numbered(rest: &str) -> Option<(usize, &str)> {
    let bar = rest.find('|')?;
    let n = rest[..bar].parse().ok()?;
    Some((n, &rest[bar + 1..]))
}

/// A patch row as hiding whitespace sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Removed,
    Added,
    Other,
}

/// A row once whitespace-only edits are hidden, as indices into the rows given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unspaced {
    Row(usize),
    /// A removed and an added line that differ only in whitespace: one unchanged line.
    Same {
        removed: usize,
        added: usize,
    },
}

/// Pairs the k-th removed line of a run with the k-th added line after it, and merges the pairs that differ only
/// in whitespace. Rows that are not changes end a run.
pub fn hide_whitespace<T: AsRef<str>>(rows: &[(Change, T)]) -> Vec<Unspaced> {
    let run_end = |mut i: usize, kind: Change| {
        while i < rows.len() && rows[i].0 == kind {
            i += 1;
        }
        i
    };
    let words = |i: usize| rows[i].1.as_ref().split_whitespace();
    let mut out = Vec::with_capacity(rows.len());
    let mut i = 0;
    while i < rows.len() {
        let added = run_end(i, Change::Removed);
        let end = run_end(added, Change::Added);
        if end == i {
            out.push(Unspaced::Row(i));
            i += 1;
            continue;
        }
        let pairs = (added - i).min(end - added);
        let same: Vec<bool> = (0..pairs).map(|k| words(i + k).eq(words(added + k))).collect();
        let matched = |k: usize| same.get(k).copied().unwrap_or(false);
        out.extend((i..added).filter(|&at| !matched(at - i)).map(Unspaced::Row));
        out.extend((added..end).map(|at| {
            let k = at - added;
            if matched(k) { Unspaced::Same { removed: i + k, added: at } } else { Unspaced::Row(at) }
        }));
        i = end;
    }
    out
}

/// `@@ -a,b +c,d @@` → `(a, c)`.
fn hunk_start(l: &str) -> Option<(usize, usize)> {
    let mut parts = l.split_whitespace().skip(1);
    let num = |s: Option<&str>, sign: char| -> Option<usize> { s?.strip_prefix(sign)?.split(',').next()?.parse().ok() };
    Some((num(parts.next(), '-')?, num(parts.next(), '+')?))
}

fn parse(diff: &str, numbered_rows: bool) -> Vec<Row<'_>> {
    let mut rows = Vec::new();
    // Unified-diff line counters; `None` until a hunk header gives them.
    let mut at: Option<(usize, usize)> = None;
    let mut in_hunk = false;
    let mut saw_code = false;
    for l in diff.lines() {
        if l.starts_with("@@") {
            in_hunk = true;
            at = hunk_start(l);
            if !numbered_rows {
                rows.push(Row::Note(l));
                continue;
            }
            if saw_code {
                rows.push(Row::Gap);
            }
            continue;
        }
        if l.is_empty() {
            rows.push(Row::Gap);
            continue;
        }
        if !in_hunk && (l.starts_with("+++") || l.starts_with("---")) {
            rows.push(Row::Note(l));
            continue;
        }
        let (sign, rest) = l.split_at(l.chars().next().map_or(0, char::len_utf8));
        let kind = match sign {
            " " => Kind::Context,
            "+" => Kind::Added,
            "-" => Kind::Removed,
            _ => {
                rows.push(Row::Note(l));
                continue;
            }
        };
        let address = match at {
            Some((old, new)) => {
                Address { left: (kind != Kind::Added).then_some(old), right: (kind != Kind::Removed).then_some(new) }
            }
            None => Address::default(),
        };
        let explicit = numbered_rows && !in_hunk;
        let (num, code) = match explicit.then(|| numbered(rest)).flatten() {
            Some((n, code)) => (Some(n), code),
            None => {
                if let Some((old, new)) = at.as_mut() {
                    *old = old.saturating_add(usize::from(kind != Kind::Added));
                    *new = new.saturating_add(usize::from(kind != Kind::Removed));
                }
                (address.right.or(address.left), rest)
            }
        };
        saw_code = true;
        rows.push(Row::Code { kind, num, address, code });
    }
    while matches!(rows.last(), Some(Row::Gap)) {
        rows.pop();
    }
    rows
}

/// Highlights the new side of the diff (context and added rows) as a whole file, so multi-line
/// constructs (strings, comments) colour correctly, and returns each such row's highlighted line.
fn highlighted(rows: &[Row], lang: &str, syntax: &Syntax) -> Vec<Option<Line>> {
    let (mut text, mut idx) = (String::new(), Vec::new());
    for (i, r) in rows.iter().enumerate() {
        if let Row::Code { kind, code, .. } = r
            && *kind != Kind::Removed
        {
            text.push_str(code);
            text.push('\n');
            idx.push(i);
        }
    }
    let mut out = vec![None; rows.len()];
    if lang.is_empty() {
        return out;
    }
    let Some(lines) = syntax.highlight(&text, lang) else { return out };
    if lines.len() != idx.len() {
        return out;
    }
    for (l, i) in lines.into_iter().zip(idx) {
        out[i] = Some(l);
    }
    out
}

/// Char ranges that differ between a removed line and the added line replacing it: the common
/// prefix and suffix are trimmed back to word boundaries. `None` when the lines share too little
/// for a highlight to help.
fn changed(old: &str, new: &str) -> Option<(Range<usize>, Range<usize>)> {
    let (a, b): (Vec<char>, Vec<char>) = (old.chars().collect(), new.chars().collect());
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut p = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    while p > 0 && p < a.len().min(b.len()) && word(a[p]) && word(a[p - 1]) {
        p -= 1;
    }
    let max_s = a.len().min(b.len()) - p;
    let mut s = a.iter().rev().zip(b.iter().rev()).take(max_s).take_while(|(x, y)| x == y).count();
    while s > 0 && s < max_s && word(a[a.len() - s]) && word(a[a.len() - s - 1]) {
        s -= 1;
    }
    let (ra, rb) = (p..a.len() - s, p..b.len() - s);
    let kept = p + s;
    let longest = a.len().max(b.len());
    // Mostly rewritten (or identical): tint the whole row instead.
    if (ra.is_empty() && rb.is_empty()) || kept * 2 < longest {
        return None;
    }
    Some((ra, rb))
}

/// Pairs each run of `k` removed rows directly followed by `k` added rows.
fn emphasis(rows: &[Row]) -> Vec<Option<Range<usize>>> {
    let mut out = vec![None; rows.len()];
    let kind_at = |i: usize| match rows.get(i) {
        Some(Row::Code { kind, .. }) => Some(*kind),
        _ => None,
    };
    let code_at = |i: usize| match &rows[i] {
        Row::Code { code, .. } => *code,
        _ => "",
    };
    let mut i = 0;
    while i < rows.len() {
        if kind_at(i) != Some(Kind::Removed) {
            i += 1;
            continue;
        }
        let dels = (i..).take_while(|&j| kind_at(j) == Some(Kind::Removed)).count();
        let adds = (i + dels..).take_while(|&j| kind_at(j) == Some(Kind::Added)).count();
        if dels == adds {
            for k in 0..dels {
                if let Some((ra, rb)) = changed(code_at(i + k), code_at(i + dels + k)) {
                    out[i + k] = Some(ra);
                    out[i + dels + k] = Some(rb);
                }
            }
        }
        i += dels + adds;
    }
    out
}

/// `code` in `style`, with the chars in `range` reversed (the card fill later turns that into the
/// hue as background and the surface as text).
fn emphasize(code: &str, role: Role, range: Option<&Range<usize>>) -> Line {
    let Some(r) = range else { return vec![Span::new(code).fg(role)] };
    let chars: Vec<char> = code.chars().collect();
    let (a, b) = (r.start.min(chars.len()), r.end.min(chars.len()));
    let mut out = Line::new();
    for (text, attrs) in
        [(&chars[..a], Attrs::default()), (&chars[a..b], Attrs::REVERSE), (&chars[b..], Attrs::default())]
    {
        if !text.is_empty() {
            out.push(Span::new(text.iter().collect::<String>()).fg(role).attrs(attrs));
        }
    }
    out
}

/// A file in a Markdown diff fence. The rows retain the patch's signs, headers and spacing.
pub struct FenceSection<'a> {
    pub path: Option<&'a str>,
    pub lines: Vec<Line>,
}

pub fn is_diff_language(lang: &str) -> bool {
    lang.eq_ignore_ascii_case("diff") || lang.eq_ignore_ascii_case("patch")
}

/// Splits a diff fence by file. An explicit path in the fence label overrides the first patch header.
pub fn fence_sections<'a>(info: &'a str, body: &'a str) -> Vec<FenceSection<'a>> {
    #[derive(Default)]
    struct File<'a> {
        old: Option<&'a str>,
        new: Option<&'a str>,
        git: Option<&'a str>,
        saw_hunk: bool,
        lines: Vec<Line>,
    }
    let mut files = Vec::new();
    let mut file = File::default();
    let mut hunk = None;
    let mut lines = body.lines().peekable();
    while let Some(l) = lines.next() {
        let in_hunk = hunk.is_some_and(|(old, new)| old != 0 || new != 0);
        let git = l.strip_prefix("diff --git ");
        let pair = l.starts_with("--- ") && lines.peek().is_some_and(|n| n.starts_with("+++ "));
        if !file.lines.is_empty() && (git.is_some() || (pair && !in_hunk && file.saw_hunk)) {
            files.push(std::mem::take(&mut file));
            hunk = None;
        }
        let role = if let Some(git) = git {
            file.git = git.rsplit_once(" b/").map(|(_, path)| path);
            Some(Role::Heading)
        } else if l.starts_with("@@") {
            file.saw_hunk = true;
            hunk = fence_hunk_counts(l);
            Some(Role::AccentSoft)
        } else if !in_hunk && let Some(path) = l.strip_prefix("--- ") {
            file.old = fence_header_path(path, "a/");
            Some(Role::Heading)
        } else if !in_hunk && let Some(path) = l.strip_prefix("+++ ") {
            file.new = fence_header_path(path, "b/");
            Some(Role::Heading)
        } else {
            if let Some((old, new)) = hunk.as_mut() {
                match l.as_bytes().first() {
                    Some(b'-') => *old = old.saturating_sub(1),
                    Some(b'+') => *new = new.saturating_sub(1),
                    Some(b' ') => {
                        *old = old.saturating_sub(1);
                        *new = new.saturating_sub(1);
                    }
                    _ => {}
                }
            }
            match l.as_bytes().first() {
                Some(b'+') => Some(Role::Added),
                Some(b'-') => Some(Role::Removed),
                Some(b'\\') => Some(Role::Faint),
                _ if l.starts_with("index ")
                    || l.starts_with("new file ")
                    || l.starts_with("deleted file ")
                    || l.starts_with("rename ")
                    || l.starts_with("similarity ") =>
                {
                    Some(Role::Faint)
                }
                _ => None,
            }
        };
        file.lines.push(vec![Span { fg: role, ..Span::new(l) }]);
    }
    files.push(file);
    let named = info.split_whitespace().nth(1);
    files
        .into_iter()
        .enumerate()
        .map(|(i, file)| FenceSection {
            path: (if i == 0 { named } else { None }).or(file.new).or(file.old).or(file.git),
            lines: file.lines,
        })
        .collect()
}

fn fence_header_path<'a>(raw: &'a str, prefix: &str) -> Option<&'a str> {
    let path = raw.split('\t').next()?.trim();
    let path = path.strip_prefix(prefix).unwrap_or(path);
    (!path.is_empty() && path != "/dev/null").then_some(path)
}

fn fence_hunk_counts(line: &str) -> Option<(usize, usize)> {
    let mut parts = line.strip_prefix("@@ ")?.split_whitespace();
    let count = |part: &str, sign: char| {
        let coord = part.strip_prefix(sign)?;
        coord.split_once(',').map_or(Some(1), |(_, n)| n.parse().ok())
    };
    let old = count(parts.next()?, '-')?;
    let new = count(parts.next()?, '+')?;
    (parts.next() == Some("@@")).then_some((old, new))
}

/// The added and removed line counts of `diff`.
pub fn counts(diff: &str) -> (usize, usize) {
    let parsed = parse(diff, true);
    let count = |k: Kind| parsed.iter().filter(|r| matches!(r, Row::Code { kind, .. } if *kind == k)).count();
    (count(Kind::Added), count(Kind::Removed))
}

/// Card rows for `diff`, highlighted as `lang` (a name or file extension; empty for none), with the
/// added and removed line counts.
pub fn rows(diff: &str, lang: &str, cx: &LayoutCx) -> (Vec<Line>, usize, usize) {
    let (rows, adds, dels) = styled_rows(diff, lang, cx, false);
    (rows.into_iter().map(|(line, _)| line).collect(), adds, dels)
}

/// Review rows keep hunk headers and the exact coordinates from the unified patch.
pub fn review_rows(diff: &str, lang: &str, cx: &LayoutCx) -> Vec<(Line, Address)> {
    styled_rows(diff, lang, cx, true).0
}

fn styled_rows(diff: &str, lang: &str, cx: &LayoutCx, review: bool) -> (Vec<(Line, Address)>, usize, usize) {
    let parsed = parse(diff, !review);
    let count = |k: Kind| parsed.iter().filter(|r| matches!(r, Row::Code { kind, .. } if *kind == k)).count();
    let (adds, dels) = (count(Kind::Added), count(Kind::Removed));
    // A new file (only added rows) reads as a listing: numbers and code, no signs.
    let listing = !review && adds > 0 && adds == parsed.iter().filter(|r| matches!(r, Row::Code { .. })).count();
    let hl = highlighted(&parsed, lang, cx.syntax);
    let emph = emphasis(&parsed);
    let width = parsed
        .iter()
        .filter_map(|r| match r {
            Row::Code { num: Some(n), .. } => Some(n.to_string().len()),
            _ => None,
        })
        .max();
    let w = width.unwrap_or(0);
    let faint = |text: String| Span::new(text).fg(Role::Faint);
    let mut out = Vec::new();
    for (i, r) in parsed.iter().enumerate() {
        let (kind, num, address, code) = match r {
            Row::Gap => {
                out.push((vec![faint(format!("{}⋯", " ".repeat(w + 1)))], Address::default()));
                continue;
            }
            Row::Note(n) => {
                out.push((vec![faint(n.to_string())], Address::default()));
                continue;
            }
            Row::Code { kind, num, address, code } => (*kind, *num, *address, *code),
        };
        let (sign, role) = match kind {
            Kind::Context => (' ', Role::Faint),
            Kind::Added => ('+', Role::Added),
            Kind::Removed => ('-', Role::Removed),
        };
        let n = num.map(|n| n.to_string()).unwrap_or_default();
        let mut row = Line::new();
        if listing {
            if width.is_some() {
                row.push(faint(format!("{n:>w$} ")));
            }
        } else {
            row.push(Span::new(format!("{sign}{n:>w$}")).fg(role));
            row.push(Span::new("│").fg(Role::Line));
        }
        if !listing && kind != Kind::Context {
            row.extend(emphasize(code, role, emph[i].as_ref()));
        } else {
            let code_line = hl[i].clone().unwrap_or_else(|| {
                let span = Span::new(code);
                vec![if kind == Kind::Context && !listing { span.fg(Role::Muted) } else { span }]
            });
            row.extend(code_line);
        }
        out.push((row, address));
    }
    let cut = cx.limits.diff_cut;
    if !cx.expanded && out.len() > cut {
        let more = out.len() - cut;
        out.truncate(cut);
        out.push((vec![faint(format!("… {more} more lines"))], Address::default()));
    }
    (out, adds, dels)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn line_text(l: &Line) -> String {
        crate::style::line_text(l)
    }

    fn rows(diff: &str, lang: &str, expanded: bool) -> (Vec<Line>, usize, usize) {
        static SYNTAX: std::sync::LazyLock<Syntax> = std::sync::LazyLock::new(Syntax::new);
        super::rows(diff, lang, &LayoutCx::new(80, &SYNTAX).expanded(expanded))
    }

    fn texts(ls: &[Line]) -> Vec<String> {
        ls.iter().map(line_text).collect()
    }

    #[test]
    fn numbered_rows_get_a_gutter() {
        let (ls, adds, dels) = rows(" 9|a\n-10|b\n+10|c\n 11|d\n\n 40|e", "", true);
        assert_eq!((adds, dels), (1, 1));
        assert_eq!(texts(&ls), ["  9│a", "-10│b", "+10│c", " 11│d", "   ⋯", " 40│e"]);
    }

    #[test]
    fn review_keeps_both_coordinates_and_does_not_consume_numbered_code() {
        let syntax = Syntax::new();
        let cx = LayoutCx::new(80, &syntax).expanded(true);
        let patch = "@@ -9,2 +11,2 @@\n 7|context\n-old\n+123|new\n@@ -30 +90 @@\n same";
        let rows = review_rows(patch, "", &cx);
        assert_eq!(rows[1].1, Address { left: Some(9), right: Some(11) });
        assert!(line_text(&rows[1].0).ends_with("7|context"));
        assert_eq!(rows[2].1, Address { left: Some(10), right: None });
        assert_eq!(rows[3].1, Address { left: None, right: Some(12) });
        assert!(line_text(&rows[3].0).ends_with("123|new"));
        assert_eq!(rows[5].1, Address { left: Some(30), right: Some(90) });
    }

    #[test]
    fn unified_rows_are_numbered_from_the_hunk() {
        let d = "--- a/f\n+++ b/f\n@@ -3,2 +3,2 @@\n x\n-y\n+z\n@@ -20 +20 @@\n w\n";
        let (ls, adds, dels) = rows(d, "", true);
        assert_eq!((adds, dels), (1, 1));
        assert_eq!(texts(&ls), ["--- a/f", "+++ b/f", "  3│x", "- 4│y", "+ 4│z", "   ⋯", " 20│w"]);
    }

    #[test]
    fn content_that_looks_like_a_header_counts_inside_a_hunk() {
        let (_, adds, dels) = rows("--- a/f\n+++ b/f\n@@ -1,2 +1,2 @@\n--- removed\n+++ added\n", "", true);
        assert_eq!((adds, dels), (1, 1));
        let (_, adds, dels) = rows("+a\n+b\n-c\n", "", true);
        assert_eq!((adds, dels), (2, 1), "a headerless diff counts every line");
    }

    #[test]
    fn a_new_file_is_a_listing() {
        let (ls, adds, _) = rows("@@ -1,0 +1,2 @@\n+a\n+b\n", "", true);
        assert_eq!(adds, 2);
        assert_eq!(texts(&ls), ["1 a", "2 b"]);
        assert!(ls.iter().flatten().all(|s| s.bg.is_none()), "no tint");
    }

    #[test]
    fn modified_lines_mark_the_changed_words() {
        assert_eq!(changed("    total += x", "    acc += x"), Some((4..9, 4..7)));
        assert_eq!(changed("return total / len(x)", "return acc / len(xs)"), None, "too much changed");
        assert_eq!(changed("foo(bar)", "foo(baz)"), Some((4..7, 4..7)), "whole words, not shared letters");
        assert_eq!(changed("same", "same"), None);
    }

    #[test]
    fn emphasis_paints_only_the_change() {
        let (ls, ..) = rows("-1|    total += x\n+1|    acc += x", "", true);
        let added = &ls[1];
        let emph: String = added.iter().filter(|s| s.attrs.has(Attrs::REVERSE)).map(|s| s.text.as_str()).collect();
        assert_eq!(emph, "acc");
        assert!(added.iter().all(|s| s.bg.is_none()), "no row tint");
    }

    #[cfg(feature = "syntax")]
    #[test]
    fn code_is_highlighted_by_extension() {
        let (ls, ..) = rows(" 1|def f():\n-2|    return 1\n+2|    return 2", "py", true);
        let kw = ls[0].iter().find(|s| s.text == "def").expect("keyword span");
        assert_eq!(kw.fg, Some(Role::SynKeyword));
        let ret = ls[2].iter().find(|s| s.text == "    return ").expect("plain code span");
        assert_eq!(ret.fg, Some(Role::Added));
        assert!(ret.bg.is_none());
    }
}
