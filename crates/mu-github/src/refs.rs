//! Finds references to PRs, issues and commits in transcript text.
//!
//! A reference never starts inside a word or path (right after a word character, `/`, `\`, `.`, `-`,
//! `;`, `&` or `@`); code spans, fenced code and existing markdown links are skipped.
use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefSpan {
    pub range: Range<usize>,
    pub kind: RefKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RefKind {
    /// `#n`, `repo#n` or `owner/repo#n`.
    Number { repo: Option<RefRepo>, n: u64 },
    /// A github.com pull, issue or commit URL.
    Url { owner: String, name: String, target: UrlTarget },
    /// 7 to 40 hex digits, lowercased, not all digits. Only a candidate until git has the commit.
    Sha(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefRepo {
    pub owner: Option<String>,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UrlTarget {
    Pull(u64),
    Issue(u64),
    Commit(String),
}

const MAX_NUMBER_DIGITS: usize = 7;

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

fn bad_before(b: u8) -> bool {
    is_word(b) || matches!(b, b'/' | b'\\' | b'.' | b'-' | b';' | b'&' | b'@')
}

/// All references in `text`, in order and without overlap.
pub fn parse_references(text: &str) -> Vec<RefSpan> {
    let b = text.as_bytes();
    let mut masks = mask_ranges(text);
    let mut found = Vec::new();
    scan_urls(text, &mut masks, &mut found);
    scan_numbers(b, &mut found);
    scan_shas(b, &mut found);
    found.retain(|s| !masks.iter().any(|m| s.range.start < m.end && m.start < s.range.end));
    found.sort_by_key(|s| (s.range.start, std::cmp::Reverse(s.range.end)));
    let mut out: Vec<RefSpan> = Vec::new();
    for s in found {
        if out.last().is_none_or(|l| l.range.end <= s.range.start) {
            out.push(s);
        }
    }
    out
}

/// Code spans, fenced code, markdown links and autolinks.
fn mask_ranges(text: &str) -> Vec<Range<usize>> {
    let b = text.as_bytes();
    let mut masks = Vec::new();
    let mut i = 0;
    let mut line_start = true;
    while i < b.len() {
        if line_start {
            let rest = &text[i..];
            let trimmed = rest.trim_start_matches([' ', '\t']);
            if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
                let fence = &trimmed[..3];
                let mut end = text.len();
                let mut pos = i + rest.find('\n').map_or(rest.len(), |n| n + 1);
                while pos < text.len() {
                    let line = &text[pos..];
                    let next = pos + line.find('\n').map_or(line.len(), |n| n + 1);
                    if line.trim_start_matches([' ', '\t']).starts_with(fence) {
                        end = next;
                        break;
                    }
                    pos = next;
                }
                masks.push(i..end);
                i = end;
                line_start = true;
                continue;
            }
        }
        line_start = b[i] == b'\n';
        match b[i] {
            b'`' => {
                let run = b[i..].iter().take_while(|c| **c == b'`').count();
                match find_run(b, i + run, run) {
                    Some(close) => {
                        masks.push(i..close + run);
                        i = close + run;
                    }
                    None => i += run,
                }
                continue;
            }
            b'[' => {
                if let Some(end) = link_end(b, i) {
                    masks.push(i..end);
                    i = end;
                    continue;
                }
            }
            b'<' => {
                let rest = &text[i + 1..];
                if let Some(close) = rest.find(['>', ' ', '\n'])
                    && rest.as_bytes()[close] == b'>'
                    && (rest.starts_with("http://") || rest.starts_with("https://"))
                {
                    masks.push(i..i + close + 2);
                    i += close + 2;
                    continue;
                }
            }
            _ => {}
        }
        i += 1;
    }
    masks
}

/// Start of the next backtick run of exactly `n` at or after `from`.
fn find_run(b: &[u8], from: usize, n: usize) -> Option<usize> {
    let mut i = from;
    while i < b.len() {
        if b[i] == b'`' {
            let run = b[i..].iter().take_while(|c| **c == b'`').count();
            if run == n {
                return Some(i);
            }
            i += run;
        } else {
            i += 1;
        }
    }
    None
}

/// End of `[text](dest)` starting at `open`, on one line.
fn link_end(b: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = open;
    while i < b.len() && b[i] != b'\n' {
        match b[i] {
            b'\\' => i += 1,
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
        i += 1;
    }
    if i >= b.len() || b[i] != b']' || b.get(i + 1) != Some(&b'(') {
        return None;
    }
    let mut depth = 0usize;
    let mut j = i + 1;
    while j < b.len() && b[j] != b'\n' {
        match b[j] {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(j + 1);
                }
            }
            _ => {}
        }
        j += 1;
    }
    None
}

/// Every http(s) URL is masked so its path and fragment never match as numbers or SHAs; github.com
/// pull, issue and commit URLs also become references.
fn scan_urls(text: &str, masks: &mut Vec<Range<usize>>, out: &mut Vec<RefSpan>) {
    let b = text.as_bytes();
    let mut from = 0;
    while let Some(off) = text[from..].find("http") {
        let start = from + off;
        from = start + 4;
        let rest = &text[start..];
        let scheme = if rest.starts_with("https://") {
            8
        } else if rest.starts_with("http://") {
            7
        } else {
            continue;
        };
        if start > 0 && is_word(b[start - 1]) {
            continue;
        }
        let len = rest.find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '`')).unwrap_or(rest.len());
        let end = start + trim_url_end(&rest[..len]).len();
        from = end.max(from);
        if end <= start + scheme {
            continue;
        }
        let url = &text[start + scheme..end];
        match parse_url(url) {
            Some(kind) => out.push(RefSpan { range: start..end, kind }),
            None => masks.push(start..end),
        }
    }
}

fn trim_url_end(url: &str) -> &str {
    let mut u = url;
    while let Some(c) = u.chars().next_back() {
        let strip = match c {
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*' | ']' | '}' => true,
            ')' => u.matches(')').count() > u.matches('(').count(),
            _ => false,
        };
        if !strip {
            break;
        }
        u = &u[..u.len() - c.len_utf8()];
    }
    u
}

fn parse_url(rest: &str) -> Option<RefKind> {
    let path_start = rest.find('/')?;
    let host = &rest[..path_start];
    if !host.eq_ignore_ascii_case("github.com") && !host.eq_ignore_ascii_case("www.github.com") {
        return None;
    }
    let path = rest[path_start + 1..].split(['?', '#']).next()?;
    let mut seg = path.split('/');
    let (owner, name, kind, id) = (seg.next()?, seg.next()?, seg.next()?, seg.next()?);
    let target = match kind {
        "pull" => UrlTarget::Pull(parse_number(id)?),
        "issues" => UrlTarget::Issue(parse_number(id)?),
        "commit" if is_sha(id) => UrlTarget::Commit(id.to_ascii_lowercase()),
        _ => return None,
    };
    Some(RefKind::Url { owner: owner.into(), name: name.into(), target })
}

fn parse_number(s: &str) -> Option<u64> {
    (!s.is_empty() && s.len() <= MAX_NUMBER_DIGITS && s.bytes().all(|c| c.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
        .filter(|n| *n > 0)
}

fn is_sha(s: &str) -> bool {
    (7..=40).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_hexdigit()) && !s.bytes().all(|c| c.is_ascii_digit())
}

fn is_repo_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-')
}

fn valid_repo_part(s: &[u8]) -> bool {
    !s.is_empty()
        && s.iter().all(|c| is_repo_byte(*c))
        && !matches!(s[0], b'.' | b'-')
        && !matches!(s[s.len() - 1], b'.' | b'-')
}

fn scan_numbers(b: &[u8], out: &mut Vec<RefSpan>) {
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'#' {
            i += 1;
            continue;
        }
        let digits = b[i + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
        let after = i + 1 + digits;
        if digits == 0 || digits > MAX_NUMBER_DIGITS || b.get(after).is_some_and(|c| is_word(*c)) {
            i += 1;
            continue;
        }
        let Some(n) = std::str::from_utf8(&b[i + 1..after]).ok().and_then(parse_number) else {
            i = after;
            continue;
        };
        // The token before `#`: `repo` or `owner/repo`.
        let mut start = i;
        while start > 0 && (is_repo_byte(b[start - 1]) || b[start - 1] == b'/') {
            start -= 1;
        }
        let token = &b[start..i];
        let repo = if token.is_empty() {
            Some(None)
        } else {
            let (owner, name) = match token.iter().position(|c| *c == b'/') {
                Some(p) => (Some(&token[..p]), &token[p + 1..]),
                None => (None, token),
            };
            let ok = valid_repo_part(name) && owner.is_none_or(valid_repo_part);
            ok.then(|| {
                Some(RefRepo {
                    owner: owner.map(|o| String::from_utf8_lossy(o).into_owned()),
                    name: String::from_utf8_lossy(name).into_owned(),
                })
            })
        };
        let guard_ok = start == 0 || !bad_before(b[start - 1]);
        if let (Some(repo), true) = (repo, guard_ok) {
            out.push(RefSpan { range: start..after, kind: RefKind::Number { repo, n } });
        }
        i = after;
    }
}

fn scan_shas(b: &[u8], out: &mut Vec<RefSpan>) {
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_hexdigit() || (i > 0 && is_word(b[i - 1])) {
            i += 1;
            continue;
        }
        let len = b[i..].iter().take_while(|c| c.is_ascii_hexdigit()).count();
        let end = i + len;
        let tail_ok = b.get(end).is_none_or(|c| !is_word(*c) && !matches!(c, b'/' | b'\\' | b'-'));
        let head_ok = i == 0 || !bad_before(b[i - 1]);
        if head_ok && tail_ok && (7..=40).contains(&len) && !b[i..end].iter().all(|c| c.is_ascii_digit()) {
            let sha = String::from_utf8_lossy(&b[i..end]).to_ascii_lowercase();
            out.push(RefSpan { range: i..end, kind: RefKind::Sha(sha) });
        }
        i = end.max(i + 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn num(repo: Option<(Option<&str>, &str)>, n: u64) -> RefKind {
        RefKind::Number { repo: repo.map(|(o, name)| RefRepo { owner: o.map(String::from), name: name.into() }), n }
    }

    fn kinds(text: &str) -> Vec<(String, RefKind)> {
        parse_references(text).into_iter().map(|s| (text[s.range].to_string(), s.kind)).collect()
    }

    fn texts(text: &str) -> Vec<String> {
        kinds(text).into_iter().map(|(t, _)| t).collect()
    }

    #[test]
    fn bare_number() {
        assert_eq!(kinds("see #12 now"), [("#12".into(), num(None, 12))]);
        assert_eq!(kinds("#7"), [("#7".into(), num(None, 7))]);
        assert_eq!(kinds("(#7)"), [("#7".into(), num(None, 7))]);
        assert_eq!(kinds("fixes #7."), [("#7".into(), num(None, 7))]);
        assert_eq!(kinds("#1, #2"), [("#1".into(), num(None, 1)), ("#2".into(), num(None, 2))]);
    }

    #[test]
    fn repo_and_owner_qualified() {
        assert_eq!(kinds("see widget#3"), [("widget#3".into(), num(Some((None, "widget")), 3))]);
        assert_eq!(kinds("acme/widget#3!"), [("acme/widget#3".into(), num(Some((Some("acme"), "widget")), 3))]);
        assert_eq!(kinds("my.repo-x#10"), [("my.repo-x#10".into(), num(Some((None, "my.repo-x")), 10))]);
    }

    #[test]
    fn guards_against_words_and_paths() {
        for t in [
            "a/b/c#3",
            "/#3",
            "x.#3",
            "-#3",
            "\\#3",
            "&#39;",
            "a;#3",
            "@u#3",
            "#12abc",
            "#0",
            "#12345678",
            "#",
            "# 3",
            "é#3",
        ] {
            assert_eq!(texts(t), Vec::<String>::new(), "{t}");
        }
        assert_eq!(texts("path/to/file.rs#12"), Vec::<String>::new());
        assert_eq!(texts("https://example.com/page#12 end"), Vec::<String>::new());
    }

    #[test]
    fn url_references() {
        let u = |o: &str, n: &str, t: UrlTarget| RefKind::Url { owner: o.into(), name: n.into(), target: t };
        assert_eq!(
            kinds("go https://github.com/acme/widget/pull/42."),
            [("https://github.com/acme/widget/pull/42".into(), u("acme", "widget", UrlTarget::Pull(42)))]
        );
        assert_eq!(
            kinds("(https://github.com/acme/widget/issues/5)"),
            [("https://github.com/acme/widget/issues/5".into(), u("acme", "widget", UrlTarget::Issue(5)))]
        );
        assert_eq!(
            kinds("https://github.com/acme/widget/pull/42/files#diff-abc?x=1"),
            [(
                "https://github.com/acme/widget/pull/42/files#diff-abc?x=1".into(),
                u("acme", "widget", UrlTarget::Pull(42))
            )]
        );
        assert_eq!(
            kinds("https://github.com/acme/widget/commit/ABCDEF1234"),
            [(
                "https://github.com/acme/widget/commit/ABCDEF1234".into(),
                u("acme", "widget", UrlTarget::Commit("abcdef1234".into()))
            )]
        );
        assert_eq!(
            texts("https://github.com/acme/widget/pull/42#issuecomment-9"),
            ["https://github.com/acme/widget/pull/42#issuecomment-9"]
        );
    }

    #[test]
    fn other_urls_are_not_references_and_hide_their_contents() {
        assert_eq!(texts("https://gitlab.com/a/b/pull/3"), Vec::<String>::new());
        assert_eq!(texts("https://github.com/acme/widget/tree/main#12"), Vec::<String>::new());
        assert_eq!(texts("https://github.com/acme/widget/blob/deadbeef1/x.rs"), Vec::<String>::new());
        assert_eq!(texts("https://github.com/acme/widget/pull/abc"), Vec::<String>::new());
    }

    #[test]
    fn shas() {
        assert_eq!(kinds("commit abc1234 fixed"), [("abc1234".into(), RefKind::Sha("abc1234".into()))]);
        assert_eq!(kinds("at DEADBEEF."), [("DEADBEEF".into(), RefKind::Sha("deadbeef".into()))]);
        let full = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(kinds(full), [(full.into(), RefKind::Sha(full.into()))]);
    }

    #[test]
    fn sha_guards() {
        for t in [
            "1234567",
            "abc123",
            "abc12345678901234567890123456789012345678901",
            "xabc1234",
            "abc1234x",
            "src/abc1234",
            "abc1234/x",
            "file.abc1234",
            "pre-abc1234",
            "abc1234-post",
            "a\\abc1234",
            "v_abc1234",
        ] {
            assert_eq!(texts(t), Vec::<String>::new(), "{t}");
        }
    }

    #[test]
    fn skips_code_and_links() {
        assert_eq!(texts("`#12` and #13"), ["#13"]);
        assert_eq!(texts("``a `#1` b`` #2"), ["#2"]);
        assert_eq!(texts("```\n#12\nabc1234\n```\n#13"), ["#13"]);
        assert_eq!(texts("~~~sh\n#12\n~~~\n#13"), ["#13"]);
        assert_eq!(texts("[#12](https://github.com/a/b/pull/12) #13"), ["#13"]);
        assert_eq!(texts("[see abc1234 here](https://x.y/z) #13"), ["#13"]);
        assert_eq!(texts("<https://github.com/a/b/pull/12> #13"), ["#13"]);
        assert_eq!(texts("[note] #13"), ["#13"]);
        assert_eq!(texts("`unclosed #13"), ["#13"]);
        assert_eq!(texts("unclosed fence\n```\n#13"), Vec::<String>::new());
    }

    #[test]
    fn mixed_text_keeps_order_and_ranges() {
        let text = "merged acme/widget#3 via abc1234, see https://github.com/acme/widget/issues/9 and #4";
        let got = kinds(text);
        assert_eq!(
            got.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(),
            ["acme/widget#3", "abc1234", "https://github.com/acme/widget/issues/9", "#4"]
        );
        let spans = parse_references(text);
        assert!(spans.windows(2).all(|w| w[0].range.end <= w[1].range.start));
    }

    #[test]
    fn non_ascii_text_does_not_panic() {
        assert_eq!(texts("日本語 #5 ünï [é](x) `ö` abc1234"), ["#5", "abc1234"]);
        assert_eq!(texts("[日本"), Vec::<String>::new());
    }
}
