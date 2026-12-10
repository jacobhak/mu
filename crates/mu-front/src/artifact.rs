//! The text of an ask artifact's document, read a page at a time from its blob on disk, so a front end never holds
//! more than `limits::ARTIFACT_PAGE_BYTES` of it however large the file is.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// One page of a document: `text` is the bytes `start..end` of a file of `size` bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    pub start: u64,
    pub end: u64,
    pub size: u64,
    pub text: String,
}

impl Page {
    pub fn is_first(&self) -> bool {
        self.start == 0
    }

    pub fn is_last(&self) -> bool {
        self.end >= self.size
    }
}

/// The page of `path` that starts at byte `start` (the end of the page before it, or 0) and is at most `max` bytes: it
/// ends after the last line break it holds, so no line is cut, unless one line is longer than the page, which is cut
/// at a character. Bytes that are not UTF-8 read as U+FFFD.
pub fn read_page(path: &Path, start: u64, max: usize) -> Result<Page, String> {
    let shown = path.display();
    let mut file = std::fs::File::open(path).map_err(|e| format!("{shown}: {e}"))?;
    let size = file.metadata().map_err(|e| format!("{shown}: {e}"))?.len();
    file.seek(SeekFrom::Start(start)).map_err(|e| format!("{shown}: {e}"))?;
    let mut buf = Vec::with_capacity(max.min(size.saturating_sub(start) as usize));
    file.take(max as u64).read_to_end(&mut buf).map_err(|e| format!("{shown}: {e}"))?;
    let more = start + (buf.len() as u64) < size;
    if more {
        let cut = match buf.iter().rposition(|b| *b == b'\n') {
            Some(i) => i + 1,
            None => char_boundary(&buf),
        };
        buf.truncate(cut);
    }
    Ok(Page { start, end: start + buf.len() as u64, size, text: String::from_utf8_lossy(&buf).into_owned() })
}

/// The length of `buf` without a character that is cut off at its end.
fn char_boundary(buf: &[u8]) -> usize {
    match std::str::from_utf8(buf) {
        Ok(_) => buf.len(),
        Err(e) if e.error_len().is_none() => e.valid_up_to(),
        Err(_) => buf.len(),
    }
}

/// `text` as markdown source for a document of `mime_type`: markdown as it is, plain text as a code block that no
/// line of it can close.
pub fn as_markdown(text: &str, mime_type: &str) -> String {
    if mime_type == "text/markdown" {
        return text.to_string();
    }
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    format!("{fence}\n{}\n{fence}", text.trim_end_matches('\n'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(bytes: &[u8]) -> (mu_testutil::TempDir, std::path::PathBuf) {
        let dir = mu_testutil::tmp();
        let p = dir.path().join("doc");
        std::fs::write(&p, bytes).unwrap();
        (dir, p)
    }

    #[test]
    fn pages_end_at_line_breaks_and_follow_each_other_to_the_end() {
        let text: String = (0..50).map(|i| format!("line {i:02}\n")).collect();
        let (_dir, p) = file(text.as_bytes());
        let (mut start, mut seen) = (0, String::new());
        let mut pages = 0;
        loop {
            let page = read_page(&p, start, 100).unwrap();
            assert!(page.text.len() <= 100 && page.text.ends_with('\n'), "{page:?}");
            assert_eq!(page.is_first(), start == 0);
            seen.push_str(&page.text);
            pages += 1;
            if page.is_last() {
                break;
            }
            start = page.end;
        }
        assert_eq!((seen, pages), (text, 5), "12 lines of 8 bytes fit a page of 100");
    }

    #[test]
    fn a_line_longer_than_a_page_is_cut_at_a_character() {
        let (_dir, p) = file("é".repeat(10).as_bytes());
        let page = read_page(&p, 0, 5).unwrap();
        assert_eq!((page.text.as_str(), page.end), ("éé", 4));
        let rest = read_page(&p, page.end, 100).unwrap();
        assert!(rest.is_last() && rest.text == "é".repeat(8));
    }

    #[test]
    fn a_missing_file_is_an_error_and_an_empty_one_is_one_empty_page() {
        assert!(read_page(Path::new("/nonexistent/mu-page"), 0, 10).is_err());
        let (_dir, p) = file(b"");
        let page = read_page(&p, 0, 10).unwrap();
        assert!(page.is_first() && page.is_last() && page.text.is_empty());
    }

    #[test]
    fn plain_text_is_fenced_longer_than_any_run_of_backticks_in_it() {
        assert_eq!(as_markdown("# a", "text/markdown"), "# a");
        assert_eq!(as_markdown("a\nb\n", "text/plain"), "```\na\nb\n```");
        let fenced = as_markdown("x ````` y", "text/plain");
        assert!(fenced.starts_with("``````\n") && fenced.ends_with("\n``````"), "{fenced}");
    }
}
