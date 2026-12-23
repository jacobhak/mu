//! Syntax colouring for code the phone shows: ranges and roles only, the app picks the colours.

use std::sync::LazyLock;

use mu_front::style::Role;
use mu_front::text::highlight::Syntax;

/// Larger text stays plain; the highlighter itself also caps lines.
const MAX_BYTES: usize = 64 << 10;

static SYNTAX: LazyLock<Syntax> = LazyLock::new(Syntax::new);

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum SyntaxRole {
    Comment,
    Keyword,
    StringLiteral,
    Number,
    Added,
    Removed,
}

/// `start` and `length` count UTF-16 units, as `NSString` does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct SyntaxSpan {
    pub start: u32,
    pub length: u32,
    pub role: SyntaxRole,
}

/// The coloured ranges of a fenced block in `language`; empty when it stays plain.
#[uniffi::export]
pub fn highlight_code(code: String, language: String) -> Vec<SyntaxSpan> {
    spans(&code, &language, false)
}

/// The same for a file's text as a tool shows it, its language from `path`'s extension. Lines may carry
/// the `12:` number prefix of a file read.
#[uniffi::export]
pub fn highlight_file(text: String, path: String) -> Vec<SyntaxSpan> {
    let extension = std::path::Path::new(&path).extension().and_then(|e| e.to_str()).unwrap_or_default();
    spans(&text, extension, true)
}

/// The bytes of a `12:` line number.
fn number_prefix(line: &str) -> usize {
    let rest = line.trim_start_matches(' ');
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 || rest.as_bytes().get(digits) != Some(&b':') {
        return 0;
    }
    line.len() - rest.len() + digits + 1
}

fn utf16(s: &str) -> u32 {
    s.encode_utf16().count() as u32
}

fn spans(text: &str, language: &str, numbered: bool) -> Vec<SyntaxSpan> {
    if text.len() > MAX_BYTES {
        return Vec::new();
    }
    let numbered = numbered && text.lines().find(|l| !l.is_empty()).is_some_and(|l| number_prefix(l) > 0);
    let mut code = String::with_capacity(text.len());
    // Where each line's code starts in `text`.
    let mut starts = Vec::new();
    let mut at = 0;
    for line in text.split('\n') {
        let skip = if numbered { number_prefix(line) } else { 0 };
        starts.push(at + utf16(&line[..skip]));
        at += utf16(line) + 1;
        // The highlighter's spans expand tabs and drop carriage returns, which would move every range.
        let shown = line.strip_suffix('\r').unwrap_or(line);
        code.extend(shown[skip..].chars().map(|c| if c == '\t' || c == '\r' { ' ' } else { c }));
        code.push('\n');
    }
    code.pop();
    let Some(lines) = SYNTAX.highlight(&code, language) else { return Vec::new() };
    let mut out = Vec::new();
    for (line, mut start) in lines.iter().zip(starts) {
        for span in line {
            let length = utf16(&span.text);
            let role = match span.fg {
                Some(Role::SynComment) => Some(SyntaxRole::Comment),
                Some(Role::SynKeyword) => Some(SyntaxRole::Keyword),
                Some(Role::SynString) => Some(SyntaxRole::StringLiteral),
                Some(Role::SynNumber) => Some(SyntaxRole::Number),
                Some(Role::Ok) => Some(SyntaxRole::Added),
                Some(Role::Err) => Some(SyntaxRole::Removed),
                _ => None,
            };
            if let Some(role) = role {
                out.push(SyntaxSpan { start, length, role });
            }
            start += length;
        }
    }
    out
}

/// Where a tool card's file is on the host, for the download call. `None` for what it cannot fetch:
/// internal URLs and `~`, whose home the phone does not know.
#[uniffi::export]
pub fn preview_path(file: String, cwd: String) -> Option<String> {
    if file.is_empty() || file.contains("://") || file.starts_with('~') {
        return None;
    }
    if file.starts_with('/') {
        return Some(file);
    }
    cwd.starts_with('/').then(|| format!("{}/{file}", cwd.trim_end_matches('/')))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text each span of `role` covers, read back through UTF-16 as Swift does.
    fn covered(text: &str, spans: &[SyntaxSpan], role: SyntaxRole) -> Vec<String> {
        let units: Vec<u16> = text.encode_utf16().collect();
        spans
            .iter()
            .filter(|s| s.role == role)
            .map(|s| String::from_utf16(&units[s.start as usize..(s.start + s.length) as usize]).unwrap())
            .collect()
    }

    #[test]
    fn ranges_count_utf16_units_past_emoji_accents_and_tabs() {
        let code = "// 👩‍💻 héllo 日本\n\tlet s = \"🎉 naïve\"; // ✅\n\tlet n = 42;";
        let spans = highlight_code(code.into(), "rust".into());
        assert_eq!(covered(code, &spans, SyntaxRole::Comment), ["// 👩‍💻 héllo 日本", "// ✅"]);
        assert_eq!(covered(code, &spans, SyntaxRole::Keyword), ["let", "let"]);
        assert_eq!(covered(code, &spans, SyntaxRole::StringLiteral), ["\"🎉 naïve\""]);
        assert_eq!(covered(code, &spans, SyntaxRole::Number), ["42"]);
    }

    #[test]
    fn a_file_read_is_coloured_by_extension_around_its_line_numbers() {
        let text = "9:// é 🎉\r\n10:fn main() {}";
        let spans = highlight_file(text.into(), "src/main.rs".into());
        assert_eq!(covered(text, &spans, SyntaxRole::Comment), ["// é 🎉"]);
        assert_eq!(covered(text, &spans, SyntaxRole::Keyword), ["fn"]);
        assert!(covered(text, &spans, SyntaxRole::Number).is_empty(), "line numbers are not code");
        let plain = "#!/bin/sh\necho \"hi\"";
        let spans = highlight_file(plain.into(), "a/release.sh".into());
        assert_eq!(covered(plain, &spans, SyntaxRole::StringLiteral), ["\"hi\""]);
    }

    #[test]
    fn unknown_languages_and_oversized_text_stay_plain() {
        assert!(highlight_code("let x = 1".into(), "nosuchlang".into()).is_empty());
        assert!(highlight_code("let x = 1".into(), String::new()).is_empty());
        assert!(highlight_file("let x = 1".into(), "Makefile".into()).is_empty());
        let fits = "let x = 1;\n".repeat(MAX_BYTES / 100);
        assert!(!highlight_code(fits, "rust".into()).is_empty());
        let big = "let x = 1; // padding padding padding\n".repeat(1800);
        assert!(big.len() > MAX_BYTES && big.lines().count() < 2000);
        assert!(highlight_code(big, "rust".into()).is_empty());
    }

    #[test]
    fn a_tool_file_resolves_against_the_session_directory() {
        let at = |file: &str| preview_path(file.into(), "/work/app/".into());
        assert_eq!(at("src/a.rs").as_deref(), Some("/work/app/src/a.rs"));
        assert_eq!(at("/etc/hosts").as_deref(), Some("/etc/hosts"));
        assert_eq!(at("~/a"), None);
        assert_eq!(at("local://x-plan.md"), None);
        assert_eq!(preview_path("a".into(), String::new()), None);
    }
}
