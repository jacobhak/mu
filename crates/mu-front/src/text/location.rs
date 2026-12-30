//! Source locations in prose and their local file links.
use crate::{open, style};
use std::ops::Range;
use std::path::Path;
#[cfg(feature = "local-host")]
use std::{os::unix::fs::PermissionsExt, sync::Arc};

#[derive(Debug, PartialEq, Eq)]
pub struct FileRef<'a> {
    pub range: Range<usize>,
    pub path: &'a str,
    pub line: u32,
    pub column: Option<u32>,
    pub end_line: Option<u32>,
}

/// File locations in plain text. The caller decides which ranges are already linked or in code.
pub fn file_references(text: &str) -> Vec<FileRef<'_>> {
    let mut out = Vec::new();
    let mut from = 0;
    for (i, _) in text.char_indices() {
        if i < from || i != 0 && !text[..i].ends_with(|c: char| c.is_whitespace() || "([{\"'".contains(c)) {
            continue;
        }
        if let Some(mut found) = location_at(&text[i..]) {
            found.range = i..i + found.range.end;
            from = found.range.end;
            out.push(found);
        }
    }
    out
}

fn path_char(c: char) -> bool {
    c.is_alphanumeric() || "_.@+-/".contains(c)
}

fn location_at(text: &str) -> Option<FileRef<'_>> {
    let start = usize::from(text.starts_with("~/"));
    let path_len = start + text[start..].find(|c| !path_char(c))?;
    let path = &text[..path_len];
    let rest = text[path_len..].strip_prefix(':')?;
    let name = Path::new(path).file_name()?.to_str()?;
    if path.starts_with("//")
        || path.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("www."))
        || path.ends_with('/')
        || !path.contains('/') && !has_extension(name)
    {
        return None;
    }
    let (line, mut rest) = number(rest)?;
    let mut column = None;
    let mut end_line = None;
    if let Some(after) = rest.strip_prefix(':').filter(|r| r.starts_with(|c: char| c.is_ascii_digit())) {
        let (col, after) = number(after)?;
        column = Some(col);
        rest = after;
    } else if let Some(after) = rest.strip_prefix(['-', '–']) {
        let (last, after) = number(after)?;
        end_line = Some(last);
        rest = after;
    }
    while let Some(after) = rest.strip_prefix(',').filter(|r| r.starts_with(|c: char| c.is_ascii_digit())) {
        rest = number(after)?.1;
        if let Some(after) = rest.strip_prefix(['-', '–']) {
            rest = number(after)?.1;
        }
    }
    if rest.starts_with(|c: char| !c.is_whitespace() && !")]}\"',.;:!?".contains(c)) {
        return None;
    }
    Some(FileRef { range: 0..text.len() - rest.len(), path, line, column, end_line })
}

fn number(text: &str) -> Option<(u32, &str)> {
    let n = text.find(|c: char| !c.is_ascii_digit()).unwrap_or(text.len());
    if n == 0 || n > 7 {
        return None;
    }
    let value = text[..n].parse().ok()?;
    (value > 0).then_some((value, &text[n..]))
}

fn has_extension(name: &str) -> bool {
    let Some((stem, ext)) = name.rsplit_once('.') else { return false };
    !stem.is_empty()
        && ext.len() <= 12
        && ext.starts_with(|c: char| c.is_ascii_alphabetic())
        && ext.bytes().all(|b| b.is_ascii_alphanumeric())
}

#[cfg(feature = "local-host")]
impl FileRef<'_> {
    /// A link to an existing regular file on this host. The location stays in the label: general
    /// terminal file openers expect the URI to contain only the path.
    pub fn local_link(&self, cwd: &Path, home: Option<&Path>) -> Option<Arc<str>> {
        let path = if let Some(sub) = self.path.strip_prefix("~/") { home?.join(sub) } else { cwd.join(self.path) };
        let real = open::resolve_for_open(path.to_str()?).ok()?;
        let meta = real.metadata().ok()?;
        if !meta.is_file() || meta.permissions().mode() & 0o111 != 0 {
            return None;
        }
        file_uri(real.to_str()?).map(Arc::from)
    }
}

fn file_uri(path: &str) -> Option<String> {
    if !path.starts_with('/')
        || path.split('/').skip(1).any(|p| matches!(p, "" | "." | ".."))
        || path.contains('\\')
        || path.chars().any(char::is_control)
        || path.len() > style::LINK_MAX
        || open::never_opened(path).is_some()
    {
        return None;
    }
    let mut uri = String::from("file://");
    let hex = b"0123456789ABCDEF";
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
            uri.push(char::from(b));
        } else {
            uri.push('%');
            uri.push(char::from(hex[(b >> 4) as usize]));
            uri.push(char::from(hex[(b & 15) as usize]));
        }
    }
    (uri.len() <= style::LINK_MAX).then_some(uri)
}

/// Only the local, path-only file URI form generated for a source location, not arbitrary Markdown URLs.
pub fn file_ref_link_ok(url: &str) -> bool {
    style::file_url_path(url).and_then(|path| file_uri(path.to_str()?)).is_some_and(|uri| uri == url)
}
