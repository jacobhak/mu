//! The files `/open` offers: the ones the agent touched or mentioned, newest first. Nothing here
//! consults a filesystem, since the agent's may be remote.

use std::collections::VecDeque;

/// Files the agent touched or mentioned that `/open` offers, newest first.
pub const RECENT_MAX: usize = 50;

/// `path:12` and `path:12-30` name a line range; the file is what comes before.
pub fn strip_line_suffix(arg: &str) -> &str {
    let Some((file, tail)) = arg.rsplit_once(':') else { return arg };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let range = match tail.split_once('-') {
        Some((a, b)) => digits(a) && digits(b),
        None => digits(tail),
    };
    if range && !file.is_empty() { file } else { arg }
}

/// Remembers `path` as the newest file touched.
pub fn note_recent(recent: &mut VecDeque<String>, path: &str) {
    recent.retain(|p| p != path);
    recent.push_front(path.to_string());
    recent.truncate(RECENT_MAX);
}

/// Records path-like tokens without consulting the client's filesystem (which may be remote).
pub fn note_mentioned(recent: &mut VecDeque<String>, text: &str) {
    let mut remaining = text;
    while !remaining.is_empty() {
        remaining = remaining.trim_start_matches(char::is_whitespace);
        if remaining.is_empty() {
            break;
        }
        let word_end = remaining.find(char::is_whitespace).unwrap_or(remaining.len());
        let prefix = remaining.trim_start_matches(|c: char| "()[]{}<>,;!?*".contains(c));
        let quote = prefix.chars().next().filter(|c| "`'\"".contains(*c));
        let end = quote
            .and_then(|q| {
                let start = remaining.len() - prefix.len() + q.len_utf8();
                remaining[start..].find(q).map(|end| start + end + q.len_utf8())
            })
            .map(|end| end + remaining[end..].find(char::is_whitespace).unwrap_or(remaining.len() - end))
            .unwrap_or(word_end);
        let (token, rest) = remaining.split_at(end);
        remaining = rest;
        let token = token.trim_start_matches(|c: char| "`'\"()[]{}<>,;!?*".contains(c));
        let token = token.trim_end_matches(|c: char| "`'\"()[]{}<>,;!?*.".contains(c));
        if token.contains("://") && !token.starts_with("local://") {
            continue;
        }
        let token = token.trim_end_matches(':');
        let path = strip_line_suffix(token);
        let explicit = path.starts_with('/')
            || path.starts_with("./")
            || path.starts_with("../")
            || path.starts_with("~/")
            || path.starts_with("local://");
        let relative_file = path.contains('/')
            && path.rsplit('/').next().is_some_and(|name| {
                name.rsplit_once('.').is_some_and(|(stem, ext)| !stem.is_empty() && !ext.is_empty())
            });
        if (explicit || relative_file) && path.chars().any(char::is_alphanumeric) {
            note_recent(recent, path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_range_is_not_part_of_the_file() {
        assert_eq!(strip_line_suffix("src/main.rs:12"), "src/main.rs");
        assert_eq!(strip_line_suffix("src/main.rs:12-30"), "src/main.rs");
        assert_eq!(strip_line_suffix("src/main.rs"), "src/main.rs");
        assert_eq!(strip_line_suffix("a:b"), "a:b");
        assert_eq!(strip_line_suffix(":12"), ":12");
    }

    #[test]
    fn mentioned_paths_ignore_urls_and_prose() {
        let mut recent = VecDeque::new();
        note_mentioned(
            &mut recent,
            "See `/usr/share/cmake-4.2/Templates/Windows/SplashScreen.png`, (src/app/main.rs:42), \
             `./config/settings.toml` and ~/notes.txt. Not https://example.com/a.png or and/or.",
        );
        assert_eq!(
            recent,
            [
                "~/notes.txt",
                "./config/settings.toml",
                "src/app/main.rs",
                "/usr/share/cmake-4.2/Templates/Windows/SplashScreen.png"
            ]
        );
    }

    #[test]
    fn mentioned_paths_keep_quoted_spaces_without_fragments() {
        let mut recent = VecDeque::new();
        note_mentioned(
            &mut recent,
            "See `/tmp/my notes/file.txt`, (\"src/my files/main.rs:42\") and \
             'local://uploads/my file.txt'. Not `https://example.com/my file.txt`.",
        );
        assert_eq!(recent, ["local://uploads/my file.txt", "src/my files/main.rs", "/tmp/my notes/file.txt"]);
    }

    #[test]
    fn mentioned_paths_keep_unmatched_quotes_as_separate_words() {
        let mut recent = VecDeque::new();
        note_mentioned(&mut recent, "See `/tmp/a.txt and ./other.txt");
        assert_eq!(recent, ["./other.txt", "/tmp/a.txt"]);
    }

    #[test]
    fn recent_files_are_newest_first_without_repeats() {
        let mut r = VecDeque::new();
        for p in ["a", "b", "a", "c"] {
            note_recent(&mut r, p);
        }
        assert_eq!(r, ["c", "a", "b"]);
        for i in 0..100 {
            note_recent(&mut r, &i.to_string());
        }
        assert_eq!(r.len(), RECENT_MAX);
        assert_eq!(r[0], "99");
    }
}
