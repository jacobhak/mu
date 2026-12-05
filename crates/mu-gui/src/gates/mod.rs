//! Source-scan gates: usability rules the types in `ux/` cannot express, checked over the crate's shipped source
//! (test modules, `tests*.rs`, `scenes/`, `e2e/`, `shots.rs` and `#[cfg(feature = "shots")]` items are left out; the
//! copy rules also scan `scenes/`, `shots.rs` and the `shots` items).
//!
//! Each rule in `rules.rs` is one `#[test]` that fails with every violation as `file:line: rule: text`, sorted, so an
//! area filters the list by its files. A violation is silenced one line at a time, by a comment on that line or on the
//! comment lines directly above it:
//!
//! ```text
//! // gate: allow(<rule>[, <rule>…]) <reason>
//! ```
//!
//! An allow with no reason, with an unknown rule, or that does not parse fails the `allow-syntax` rule.

mod rules;

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// A `//` comment: the 0-based line it is on and its text after the slashes.
pub struct Comment {
    pub line: usize,
    pub text: String,
}

/// A string literal: the byte offset of its opening quote, its 0-based line and its text, escapes unresolved.
pub struct Str {
    pub offset: usize,
    pub line: usize,
    pub text: String,
}

/// One source file, lexed: `code` is the text with comments and the insides of string and char literals blanked to
/// spaces (same byte offsets, same lines), so patterns match code only.
pub struct Source {
    pub path: String,
    pub raw: Vec<String>,
    pub code: String,
    pub comments: Vec<Comment>,
    pub strings: Vec<Str>,
    starts: Vec<usize>,
    skipped: Vec<bool>,
    shots: bool,
}

fn ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn blank(code: &mut String, c: char) {
    if c == '\n' {
        code.push('\n');
    } else {
        for _ in 0..c.len_utf8() {
            code.push(' ');
        }
    }
}

/// Splits `text` into blanked code, `//` comments and string literals.
fn lex(text: &str) -> (String, Vec<Comment>, Vec<Str>) {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let n = chars.len();
    let at = |i: usize| chars.get(i).map(|x| x.1);
    let mut code = String::with_capacity(text.len());
    let (mut comments, mut strings) = (Vec::new(), Vec::new());
    let mut line = 0usize;
    let mut i = 0;
    while i < n {
        let (off, c) = chars[i];
        match c {
            '\n' => {
                line += 1;
                code.push('\n');
                i += 1;
            }
            '/' if at(i + 1) == Some('/') => {
                let mut body = String::new();
                while i < n && chars[i].1 != '\n' {
                    blank(&mut code, chars[i].1);
                    body.push(chars[i].1);
                    i += 1;
                }
                comments.push(Comment { line, text: body.trim_start_matches('/').trim_start_matches('!').to_string() });
            }
            '/' if at(i + 1) == Some('*') => {
                let mut depth = 0;
                while i < n {
                    let (a, b) = (chars[i].1, at(i + 1));
                    if a == '/' && b == Some('*') {
                        depth += 1;
                        blank(&mut code, a);
                        blank(&mut code, '*');
                        i += 2;
                    } else if a == '*' && b == Some('/') {
                        depth -= 1;
                        blank(&mut code, a);
                        blank(&mut code, '/');
                        i += 2;
                        if depth == 0 {
                            break;
                        }
                    } else {
                        if a == '\n' {
                            line += 1;
                        }
                        blank(&mut code, a);
                        i += 1;
                    }
                }
            }
            '"' => {
                let (start_line, mut body) = (line, String::new());
                code.push('"');
                i += 1;
                while i < n && chars[i].1 != '"' {
                    let ch = chars[i].1;
                    if ch == '\\' && i + 1 < n {
                        body.push(ch);
                        blank(&mut code, ch);
                        i += 1;
                        let esc = chars[i].1;
                        if esc == '\n' {
                            line += 1;
                        }
                        body.push(esc);
                        blank(&mut code, esc);
                        i += 1;
                        continue;
                    }
                    if ch == '\n' {
                        line += 1;
                    }
                    body.push(ch);
                    blank(&mut code, ch);
                    i += 1;
                }
                code.push('"');
                i += 1;
                strings.push(Str { offset: off, line: start_line, text: body });
            }
            'r' if raw_string_at(&chars, i) => {
                let mut j = i + 1;
                let mut hashes = 0;
                while at(j) == Some('#') {
                    hashes += 1;
                    j += 1;
                }
                code.push('r');
                for _ in 0..hashes {
                    code.push('#');
                }
                code.push('"');
                i = j + 1;
                let (start_line, mut body) = (line, String::new());
                while i < n {
                    if chars[i].1 == '"' && (0..hashes).all(|k| at(i + 1 + k) == Some('#')) {
                        break;
                    }
                    if chars[i].1 == '\n' {
                        line += 1;
                    }
                    body.push(chars[i].1);
                    blank(&mut code, chars[i].1);
                    i += 1;
                }
                code.push('"');
                for _ in 0..hashes {
                    code.push('#');
                }
                i += 1 + hashes;
                strings.push(Str { offset: off, line: start_line, text: body });
            }
            '\'' => {
                let literal_end = if at(i + 1) == Some('\\') {
                    (i + 2..n).find(|&j| chars[j].1 == '\'')
                } else if at(i + 2) == Some('\'') && at(i + 1).is_some() {
                    Some(i + 2)
                } else {
                    None
                };
                match literal_end {
                    Some(end) => {
                        code.push('\'');
                        for ch in chars.iter().take(end).skip(i + 1) {
                            blank(&mut code, ch.1);
                        }
                        code.push('\'');
                        i = end + 1;
                    }
                    None => {
                        code.push('\'');
                        i += 1;
                    }
                }
            }
            _ => {
                code.push(c);
                i += 1;
            }
        }
    }
    (code, comments, strings)
}

/// `r"`, `r#"`, `br"`…: a raw string opens at `chars[i]`.
fn raw_string_at(chars: &[(usize, char)], i: usize) -> bool {
    let prev = i.checked_sub(1).map(|p| chars[p].1);
    let before_prev = i.checked_sub(2).map(|p| chars[p].1);
    let boundary = match prev {
        None => true,
        Some('b') => !before_prev.is_some_and(ident_char),
        Some(p) => !ident_char(p),
    };
    if !boundary {
        return false;
    }
    let mut j = i + 1;
    while chars.get(j).map(|x| x.1) == Some('#') {
        j += 1;
    }
    chars.get(j).map(|x| x.1) == Some('"')
}

/// Attribute lines whose item the scan leaves out.
const SKIPPED_ATTRS: &[&str] = &["#[cfg(test)]", "#[cfg(all(test", "#[cfg(feature = \"shots\")]"];

impl Source {
    pub fn parse(path: &str, text: &str) -> Self {
        Self::parse_scoped(path, text, false)
    }

    /// `parse`, with the `shots` items (sample builders) kept in the scan when `shots` is set.
    pub fn parse_scoped(path: &str, text: &str, shots: bool) -> Self {
        let (code, comments, strings) = lex(text);
        let raw: Vec<String> = text.lines().map(str::to_string).collect();
        let mut starts = vec![0];
        starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
        let mut me = Self { path: path.to_string(), raw, code, comments, strings, starts, skipped: Vec::new(), shots };
        me.skipped = me.skip_map();
        me
    }

    /// 1-based line of a byte offset.
    pub fn line_of(&self, off: usize) -> usize {
        self.starts.partition_point(|&s| s <= off)
    }

    pub fn line_start(&self, off: usize) -> usize {
        self.starts[self.line_of(off) - 1]
    }

    /// Whether 1-based `line` is test or scene code.
    pub fn skipped(&self, line: usize) -> bool {
        self.skipped.get(line - 1).copied().unwrap_or(false)
    }

    /// The offset of the delimiter closing the one at `open`.
    pub fn balanced(&self, open: usize) -> Option<usize> {
        let bytes = self.code.as_bytes();
        let (o, c) = match bytes[open] {
            b'(' => (b'(', b')'),
            b'{' => (b'{', b'}'),
            b'[' => (b'[', b']'),
            _ => return None,
        };
        let mut depth = 0usize;
        for (i, &b) in bytes.iter().enumerate().skip(open) {
            if b == o {
                depth += 1;
            } else if b == c {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
        }
        None
    }

    /// Offsets of `pat` in the code; with `word`, only where the character before is not part of an identifier.
    pub fn find_all(&self, pat: &str, word: bool) -> Vec<usize> {
        self.code
            .match_indices(pat)
            .map(|(i, _)| i)
            .filter(|&i| !word || !self.code[..i].chars().next_back().is_some_and(ident_char))
            .collect()
    }

    fn skip_map(&self) -> Vec<bool> {
        let n = self.raw.len();
        let mut skipped = vec![false; n];
        for (i, l) in self.raw.iter().enumerate() {
            let t = l.trim();
            if t == "#![cfg(test)]" {
                return vec![true; n];
            }
            let attr = SKIPPED_ATTRS.iter().any(|a| t.starts_with(a) && !(self.shots && a.contains("shots")));
            if !attr || i + 1 >= n {
                continue;
            }
            let from = self.starts[i + 1];
            let mut depth = 0usize;
            let mut end = self.code.len();
            for (k, b) in self.code.bytes().enumerate().skip(from) {
                match b {
                    b'(' | b'[' => depth += 1,
                    b')' | b']' => depth = depth.saturating_sub(1),
                    b';' if depth == 0 => {
                        end = k;
                        break;
                    }
                    b'{' if depth == 0 => {
                        end = self.balanced(k).unwrap_or(self.code.len() - 1);
                        break;
                    }
                    _ => {}
                }
            }
            let last = self.line_of(end.min(self.code.len().saturating_sub(1)));
            for flag in skipped.iter_mut().take(last).skip(i) {
                *flag = true;
            }
        }
        skipped
    }

    /// The functions with a body: `(name, offset of the `{`, offset of the `}`)`.
    pub fn fns(&self) -> Vec<(String, usize, usize)> {
        let mut out = Vec::new();
        for at in self.find_all("fn ", true) {
            let name: String = self.code[at + 3..].chars().take_while(|&c| ident_char(c)).collect();
            if name.is_empty() {
                continue;
            }
            let mut depth = 0usize;
            for (k, b) in self.code.bytes().enumerate().skip(at + 3 + name.len()) {
                match b {
                    b'(' | b'[' => depth += 1,
                    b')' | b']' => depth = depth.saturating_sub(1),
                    b';' if depth == 0 => break,
                    b'{' if depth == 0 => {
                        if let Some(end) = self.balanced(k) {
                            out.push((name.clone(), k, end));
                        }
                        break;
                    }
                    _ => {}
                }
            }
        }
        out
    }

    /// The `gate: allow(…)` comments, parsed.
    pub fn allows(&self) -> Vec<Allow> {
        self.comments
            .iter()
            .filter_map(|c| {
                let body = c.text.trim();
                let rest = body.strip_prefix("gate:")?.trim();
                Some(Allow::parse(c.line, rest))
            })
            .collect()
    }

    /// The allow, if any, that covers 1-based `line` for `rule`: on the line, or on the comment lines directly above.
    fn allow_for(&self, line: usize, rule: &str) -> Option<Allow> {
        let allows = self.allows();
        let mut idx = line - 1;
        loop {
            if let Some(a) = allows.iter().find(|a| a.line == idx && a.rules.iter().any(|r| r == rule)) {
                return Some(a.clone());
            }
            if idx == 0 {
                return None;
            }
            idx -= 1;
            if !self.raw[idx].trim_start().starts_with("//") {
                return None;
            }
        }
    }
}

/// A parsed `gate: allow(rules) reason` comment.
#[derive(Clone, Debug)]
pub struct Allow {
    pub line: usize,
    pub rules: Vec<String>,
    pub reason: String,
    pub well_formed: bool,
}

impl Allow {
    fn parse(line: usize, rest: &str) -> Self {
        let bad = |rest: &str| Self { line, rules: Vec::new(), reason: rest.to_string(), well_formed: false };
        let Some(inner) = rest.strip_prefix("allow(") else { return bad(rest) };
        let Some((list, reason)) = inner.split_once(')') else { return bad(rest) };
        let rules = list.split(',').map(|r| r.trim().to_string()).filter(|r| !r.is_empty()).collect();
        Self { line, rules, reason: reason.trim().to_string(), well_formed: true }
    }
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>, shots: bool) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = entries.filter_map(Result::ok).map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if p.is_dir() {
            if !matches!(name, "e2e" | "gates") && (shots || name != "scenes") {
                walk(&p, out, shots);
            }
        } else if name.ends_with(".rs")
            && name != "tests.rs"
            && !name.starts_with("tests_")
            && (shots || name != "shots.rs")
        {
            out.push(p);
        }
    }
}

fn load(shots: bool) -> Vec<Source> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    walk(&root.join("src"), &mut files, shots);
    files
        .iter()
        .map(|p| {
            let text = std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
            let rel = p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/");
            Source::parse_scoped(&rel, &text, shots)
        })
        .collect()
}

/// The crate's shipped source, lexed once.
pub fn sources() -> &'static [Source] {
    static ALL: OnceLock<Vec<Source>> = OnceLock::new();
    ALL.get_or_init(|| load(false))
}

/// `sources` plus `scenes/`, `shots.rs` and the `shots` items: what the copy rules scan, since a sample's wording
/// must match the app's.
pub fn copy_sources() -> &'static [Source] {
    static ALL: OnceLock<Vec<Source>> = OnceLock::new();
    ALL.get_or_init(|| load(true))
}

/// One place a rule matched: a 1-based line.
pub struct Hit {
    pub line: usize,
}

pub struct Rule {
    pub name: &'static str,
    /// What the rule keeps out, in one line (the failure message leads with it).
    pub intent: &'static str,
    /// Words an allow's reason must contain one of (the rule wants the way around it named), or empty.
    pub reason_names: &'static [&'static str],
    pub scan: fn(&Source) -> Vec<Hit>,
}

/// Every violation of `rule` in `set`, as `file:line: rule: text`, sorted.
pub fn violations_in(rule: &Rule, set: &[Source]) -> Vec<String> {
    let mut out = Vec::new();
    for src in set {
        let mut lines: Vec<usize> = (rule.scan)(src).into_iter().map(|h| h.line).collect();
        lines.sort_unstable();
        lines.dedup();
        for line in lines {
            if src.skipped(line) {
                continue;
            }
            let text = src.raw[line - 1].trim();
            match src.allow_for(line, rule.name) {
                Some(a) if a.well_formed && !a.reason.is_empty() => {
                    let lower = a.reason.to_lowercase();
                    if !rule.reason_names.is_empty() && !rule.reason_names.iter().any(|w| lower.contains(w)) {
                        out.push(format!(
                            "{}:{line}: {}: the allow must name the way the full text is reached ({}): {text}",
                            src.path,
                            rule.name,
                            rule.reason_names.join(", ")
                        ));
                    }
                }
                _ => out.push(format!("{}:{line}: {}: {text}", src.path, rule.name)),
            }
        }
    }
    out.sort_by_cached_key(|v| {
        let mut it = v.splitn(3, ':');
        (it.next().unwrap_or("").to_string(), it.next().and_then(|n| n.parse::<usize>().ok()).unwrap_or(0))
    });
    out
}

/// Runs `rule` and fails with its violations.
pub fn check(rule: &Rule) {
    check_in(rule, sources());
}

/// `check` over `set` (`copy_sources` for the copy rules).
pub fn check_in(rule: &Rule, set: &[Source]) {
    let v = violations_in(rule, set);
    assert!(
        v.is_empty(),
        "{}: {}\n{} violation(s); silence one with `// gate: allow({}) <reason>`:\n{}",
        rule.name,
        rule.intent,
        v.len(),
        rule.name,
        v.join("\n")
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lexer_blanks_comments_and_literals_but_keeps_offsets() {
        let src = Source::parse(
            "x.rs",
            "let a = \"x.ok()\"; // y.ok()\nlet b = r#\"z \"q\" \"#; let c = '\\''; let d: &'a str;\n",
        );
        assert!(!src.code.contains("ok"), "{:?}", src.code);
        assert_eq!(
            src.code.len(),
            "let a = \"x.ok()\"; // y.ok()\nlet b = r#\"z \"q\" \"#; let c = '\\''; let d: &'a str;\n".len()
        );
        assert_eq!(src.strings[0].text, "x.ok()");
        assert_eq!(src.strings[1].text, "z \"q\" ");
        assert!(src.code.contains("&'a str"));
        assert_eq!(src.comments[0].text.trim(), "y.ok()");
    }

    #[test]
    fn test_modules_and_cfg_test_items_are_skipped() {
        let text = "fn a() {}\n#[cfg(test)]\nmod tests {\n    fn b() { x.ok(); }\n}\nfn c() { y.ok(); }\n#[cfg(test)]\nuse z;\n";
        let src = Source::parse("x.rs", text);
        let skipped: Vec<bool> = (1..=8).map(|l| src.skipped(l)).collect();
        assert_eq!(skipped, [false, true, true, true, true, false, true, true]);
    }

    #[test]
    fn an_allow_covers_its_line_and_the_comment_lines_above_only() {
        let text = "// gate: allow(a) because it is fine\nlet x = 1;\nlet y = 2;\n\
                    // gate: allow(b) one\n// more words\nlet z = 3;\nlet w = 4; // gate: allow(a) trailing reason\n";
        let src = Source::parse("x.rs", text);
        assert!(src.allow_for(2, "a").is_some());
        assert!(src.allow_for(3, "a").is_none());
        assert!(src.allow_for(6, "b").is_some());
        assert!(src.allow_for(6, "a").is_none());
        assert!(src.allow_for(7, "a").is_some());
    }

    #[test]
    fn an_allow_parses_rules_and_reason() {
        let a = Allow::parse(0, "allow(a, b) why so");
        assert!(a.well_formed && a.rules == ["a", "b"] && a.reason == "why so");
        assert!(!Allow::parse(0, "allow a").well_formed);
    }

    #[test]
    fn functions_are_found_with_their_bodies() {
        let src = Source::parse("x.rs", "trait T { fn decl(&self); }\nfn a<T: Fn(u8) -> u8>(f: T) -> u8 { f(1) }\n");
        let fns = src.fns();
        assert_eq!(fns.len(), 1);
        assert_eq!(fns[0].0, "a");
    }
}
