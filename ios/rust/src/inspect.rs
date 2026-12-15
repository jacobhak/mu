//! Review, file browsing and file reading through `mu host --stdio` calls, scoped to an agent's working directory.

use std::time::Duration;

use base64::Engine as _;
use mu_front::host::files::{READ_BYTES, ReadBytes, ReadReply};
use mu_front::host::review::{Changes, DiffArgs, FILES_OUTLINE, OutlineArgs, OutlineLine, REVIEW_DIFF};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::time::timeout;

use crate::lifecycle::{host_call, host_calls, observer_call};
use crate::{MobileClient, MobileError, Route, failed};

const CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// The largest file shown; the host refuses a larger one.
const FILE_MAX: u64 = 1 << 20;
const SNIFF: usize = mu_base::artifact::SNIFF;

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ChangedFile {
    pub path: String,
    pub plus: u64,
    pub minus: u64,
    /// Unified diff text; split it with `parse_diff`.
    pub diff: String,
    /// The host cut the diff before its end.
    pub truncated: bool,
    pub binary: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Review {
    /// `Branch since main`, `Uncommitted changes`, …
    pub scope: String,
    pub files: Vec<ChangedFile>,
    /// Files the host left out because there were too many.
    pub omitted: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum DiffKind {
    Meta,
    Hunk,
    Add,
    Del,
    Context,
    Note,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct DiffLine {
    pub kind: DiffKind,
    /// The line without its `+`, `-` or space marker.
    pub text: String,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct OutlineEntry {
    pub name: String,
    pub path: String,
    pub dir: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FileText {
    pub path: String,
    pub size: u64,
    /// `None` when the file is binary.
    pub text: Option<String>,
    pub binary: Option<Vec<u8>>,
}

/// Splits one file's unified diff into typed lines with line numbers.
#[uniffi::export]
pub fn parse_diff(diff: String) -> Vec<DiffLine> {
    let (mut old, mut new, mut in_hunk) = (0u32, 0u32, false);
    let mut out = Vec::new();
    for l in diff.lines() {
        let line = |kind, text: &str, old_line, new_line| DiffLine { kind, text: text.into(), old_line, new_line };
        if l.starts_with("@@ ") {
            match hunk_start(l) {
                Some((o, n)) => (old, new, in_hunk) = (o, n, true),
                None => in_hunk = false,
            }
            out.push(line(if in_hunk { DiffKind::Hunk } else { DiffKind::Meta }, l, None, None));
        } else if !in_hunk {
            out.push(line(DiffKind::Meta, l, None, None));
        } else if let Some(t) = l.strip_prefix('+') {
            out.push(line(DiffKind::Add, t, None, Some(new)));
            new += 1;
        } else if let Some(t) = l.strip_prefix('-') {
            out.push(line(DiffKind::Del, t, Some(old), None));
            old += 1;
        } else if l.starts_with('\\') {
            out.push(line(DiffKind::Note, l, None, None));
        } else {
            out.push(line(DiffKind::Context, l.strip_prefix(' ').unwrap_or(l), Some(old), Some(new)));
            old += 1;
            new += 1;
        }
    }
    out
}

/// The first old and new line numbers of `@@ -a,b +c,d @@ …`.
fn hunk_start(header: &str) -> Option<(u32, u32)> {
    let mut parts = header.split_whitespace().skip(1);
    let start = |p: &str, sign: char| p.strip_prefix(sign)?.split(',').next()?.parse().ok();
    Some((start(parts.next()?, '-')?, start(parts.next()?, '+')?))
}

fn changed_files(changes: Changes) -> Review {
    let files = changes
        .files
        .into_iter()
        .map(|f| {
            let lines = parse_diff(f.diff.clone());
            let seen = |kind| lines.iter().filter(|l| l.kind == kind).count();
            ChangedFile {
                binary: f.diff.lines().any(|l| l.starts_with("Binary files ") || l.starts_with("GIT binary patch")),
                truncated: seen(DiffKind::Add) < f.plus || seen(DiffKind::Del) < f.minus,
                path: f.path,
                plus: f.plus as u64,
                minus: f.minus as u64,
                diff: f.diff,
            }
        })
        .collect();
    Review { scope: changes.scope, files, omitted: changes.omitted as u64 }
}

fn entries(dir: &str, lines: Vec<OutlineLine>) -> Vec<OutlineEntry> {
    let base = dir.trim_end_matches('/');
    lines
        .into_iter()
        .filter(|l| l.depth == 0)
        .map(|l| OutlineEntry { path: format!("{base}/{}", l.name), name: l.name, dir: l.dir })
        .collect()
}

fn file_text(path: String, reply: ReadReply) -> Result<FileText, MobileError> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&reply.data_b64)
        .map_err(|e| failed(format!("{path}: bad file data: {e}")))?;
    let head = &bytes[..bytes.len().min(SNIFF)];
    let text = if head.contains(&0) { None } else { Some(String::from_utf8_lossy(&bytes).into_owned()) };
    let binary = text.is_none().then_some(bytes);
    Ok(FileText { path, size: reply.size, text, binary })
}

fn require_dir(dir: &str) -> Result<(), MobileError> {
    if dir.trim().is_empty() { Err(failed("The agent has no working directory")) } else { Ok(()) }
}

impl MobileClient {
    pub(crate) fn host_answer<T: DeserializeOwned>(&self, call: &str, args: Value) -> Result<T, MobileError> {
        self.host_answer_in(None, call, args)
    }

    /// `host_answer` with the direct host's process started in `cwd`, so what it lists (skills, commands) is that
    /// directory's. A destination's agent answers from its own.
    pub(crate) fn host_answer_in<T: DeserializeOwned>(
        &self,
        cwd: Option<&str>,
        call: &str,
        args: Value,
    ) -> Result<T, MobileError> {
        let host = self.host()?;
        let command = match &host.route {
            Route::Direct => None,
            Route::Remote(name) => Some(self.attached_command(name)?),
        };
        let answer = self
            .runtime
            .block_on(async {
                match &command {
                    None => match cwd {
                        None => timeout(CALL_TIMEOUT, host_call(&host, call, args)).await,
                        Some(cwd) => {
                            timeout(CALL_TIMEOUT, async {
                                Ok(host_calls(&host, Some(cwd), vec![(call.to_owned(), args)]).await?.remove(0))
                            })
                            .await
                        }
                    },
                    Some(command) => timeout(CALL_TIMEOUT, observer_call(&host, command, call, args)).await,
                }
            })
            .map_err(|_| failed(format!("{call} timed out")))?
            .map_err(|e| failed(format!("{e:#}")))?;
        serde_json::from_value(answer).map_err(|e| failed(format!("unexpected {call} answer: {e}")))
    }
}

#[uniffi::export]
impl MobileClient {
    /// The working tree against the branch's base, or the uncommitted changes when the branch is the base.
    pub fn review(&self, cwd: String) -> Result<Review, MobileError> {
        require_dir(&cwd)?;
        let args = serde_json::to_value(DiffArgs { cwd: cwd.into() }).map_err(failed)?;
        self.host_answer(REVIEW_DIFF, args).map(changed_files)
    }

    /// The folders and files directly under `dir`, folders first.
    pub fn outline(&self, dir: String) -> Result<Vec<OutlineEntry>, MobileError> {
        require_dir(&dir)?;
        let args = serde_json::to_value(OutlineArgs { cwd: dir.clone().into(), depth: 1 }).map_err(failed)?;
        self.host_answer(FILES_OUTLINE, args).map(|lines| entries(&dir, lines))
    }

    pub fn read_file(&self, path: String) -> Result<FileText, MobileError> {
        let args = serde_json::to_value(ReadBytes { path: path.clone().into(), max: FILE_MAX }).map_err(failed)?;
        let reply: ReadReply = self.host_answer(READ_BYTES, args)?;
        file_text(path, reply)
    }
}

#[cfg(test)]
mod tests {
    use mu_front::host::review::FileChange;
    use serde_json::json;

    use super::*;

    const DIFF: &str = "\
new file mode 100644
@@ -1,3 +1,4 @@ fn main
 keep
-old
+new
+extra
 tail
\\ No newline at end of file
@@ -10 +11 @@
-x
+y
";

    #[test]
    fn diff_lines_carry_kinds_and_line_numbers() {
        let lines = parse_diff(DIFF.into());
        let shape: Vec<_> = lines.iter().map(|l| (l.kind, l.text.as_str(), l.old_line, l.new_line)).collect();
        use DiffKind::*;
        assert_eq!(
            shape,
            [
                (Meta, "new file mode 100644", None, None),
                (Hunk, "@@ -1,3 +1,4 @@ fn main", None, None),
                (Context, "keep", Some(1), Some(1)),
                (Del, "old", Some(2), None),
                (Add, "new", None, Some(2)),
                (Add, "extra", None, Some(3)),
                (Context, "tail", Some(3), Some(4)),
                (Note, "\\ No newline at end of file", None, None),
                (Hunk, "@@ -10 +11 @@", None, None),
                (Del, "x", Some(10), None),
                (Add, "y", None, Some(11)),
            ]
        );
    }

    #[test]
    fn a_line_that_looks_like_a_marker_stays_content_and_a_bad_header_is_meta() {
        let lines = parse_diff("@@ -1 +1 @@\n---flag\n+++flag\n@@ nonsense\n+not numbered\n".into());
        assert_eq!((lines[1].kind, lines[1].text.as_str()), (DiffKind::Del, "--flag"));
        assert_eq!((lines[2].kind, lines[2].text.as_str()), (DiffKind::Add, "++flag"));
        assert_eq!(lines[3].kind, DiffKind::Meta);
        assert_eq!((lines[4].kind, lines[4].new_line), (DiffKind::Meta, None));
        assert!(parse_diff(String::new()).is_empty());
    }

    fn change(diff: &str, plus: usize, minus: usize) -> FileChange {
        FileChange { path: "a.rs".into(), plus, minus, diff: diff.into() }
    }

    #[test]
    fn review_flags_cut_and_binary_files() {
        let changes = Changes {
            scope: "Branch since main".into(),
            files: vec![change(DIFF, 3, 2), change(DIFF, 9, 2), change("Binary files a/x and b/x differ\n", 0, 0)],
            omitted: 4,
        };
        let review = changed_files(changes);
        assert_eq!((review.scope.as_str(), review.omitted), ("Branch since main", 4));
        let flags: Vec<_> = review.files.iter().map(|f| (f.truncated, f.binary)).collect();
        assert_eq!(flags, [(false, false), (true, false), (false, true)]);
    }

    #[test]
    fn host_answers_decode_into_the_contract_types() {
        let changes: Changes = serde_json::from_value(json!({
            "scope": "Uncommitted changes",
            "files": [{"path": "src/a.rs", "plus": 1, "minus": 0, "diff": "@@ -1 +1 @@\n+a\n"}]
        }))
        .unwrap();
        assert_eq!(changed_files(changes).files[0].path, "src/a.rs");
        assert!(serde_json::from_value::<Changes>(json!({"files": "none"})).is_err());
    }

    #[test]
    fn outline_lists_direct_children_with_full_paths() {
        let line = |name: &str, depth, dir| OutlineLine { name: name.into(), depth, dir };
        let got = entries("/repo/", vec![line("src", 0, true), line("lib.rs", 1, false), line("a b.md", 0, false)]);
        let shape: Vec<_> = got.iter().map(|e| (e.path.as_str(), e.dir)).collect();
        assert_eq!(shape, [("/repo/src", true), ("/repo/a b.md", false)]);
    }

    fn reply(bytes: &[u8]) -> ReadReply {
        ReadReply { size: bytes.len() as u64, data_b64: base64::engine::general_purpose::STANDARD.encode(bytes) }
    }

    #[test]
    fn files_decode_as_text_unless_binary_or_corrupt() {
        let text = file_text("/a".into(), reply("héllo\n".as_bytes())).unwrap();
        assert_eq!((text.text.as_deref(), text.size), (Some("héllo\n"), 7));
        let bytes = [0x89, b'P', 0, 1];
        let file = file_text("/a".into(), reply(&bytes)).unwrap();
        assert_eq!(file.text, None);
        assert_eq!(file.binary.as_deref(), Some(bytes.as_slice()));
        let bad = ReadReply { size: 3, data_b64: "!!".into() };
        assert!(file_text("/a".into(), bad).unwrap_err().to_string().contains("bad file data"));
    }

    #[test]
    fn inspecting_without_a_host_or_directory_fails_with_a_message() {
        let client = MobileClient::new().unwrap();
        assert!(client.review("  ".into()).unwrap_err().to_string().contains("working directory"));
        assert!(client.outline(String::new()).is_err());
        assert!(client.review("/repo".into()).is_err());
        assert!(client.read_file("/repo/a".into()).is_err());
    }
}
