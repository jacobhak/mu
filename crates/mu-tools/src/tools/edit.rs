use super::Tools;
use super::uri::Scheme;
use super::uri::physical;
use crate::permissions::{APPROVAL_LINES, Gate};
use async_trait::async_trait;
use mu_base::tool::{CHANGE_TEXT_MAX, FileChange, FileMeta, ToolMeta, ToolOutput};
use omp_edit::modes::hashline::input::{Patch, SplitOptions};
use omp_edit::modes::hashline::types::FileOp as HashlineOp;
use omp_edit::modes::sloppy::SloppyEngine;
use omp_edit::{
    ApplyRequest, ArgSnapshot, EditError, EditMode, EditResult, EditWriter, ModeEngine, PathPolicy, Session, UrlAnswer,
    WriteRequest, WriteResponse, engine::FileOp, engine::Location, session::SessionConfig,
};
use serde::Deserialize;
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::io::Read as _;
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
pub struct Args {
    input: String,
}

/// One file an edit payload writes, as omp-edit addresses it.
pub(crate) struct Target {
    pub authored: String,
    /// Where omp-edit writes it; `None` when it refuses the target.
    pub abs: Option<PathBuf>,
    /// An internal URL (`local://`), which stays inside mu's own pages.
    pub internal: bool,
    /// Deletions require the exact path, never a symlink's destination.
    pub exact: bool,
}

impl Args {
    /// The files the payload names, split and resolved as the editor does.
    pub(crate) fn targets(&self, t: &Tools) -> Result<Vec<Target>, String> {
        t.edit_targets(&self.input)
    }

    /// The paths as written; empty when the payload cannot be split.
    pub(crate) fn authored(&self, t: &Tools) -> Vec<String> {
        self.targets(t).map(|v| v.into_iter().map(|x| x.authored).collect()).unwrap_or_default()
    }
}

const SLOPPY_DELETE: &str = "@@:delete ";

struct Deletion {
    authored: String,
    absolute: PathBuf,
}

fn sloppy_deletions(mode: EditMode, input: &str, cwd: &Path) -> Result<Option<Vec<Deletion>>, String> {
    if mode != EditMode::Sloppy || !input.lines().any(|line| line.starts_with("@@:delete")) {
        return Ok(None);
    }
    if input.lines().count() > APPROVAL_LINES {
        return Err(format!("Deletion batches must fit the {APPROVAL_LINES}-line approval preview."));
    }
    let mut paths = Vec::new();
    for (i, line) in input.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()) {
        let error = || {
            format!(
                "Line {}: a deletion-only edit takes one `@@:delete <path>` per line and no other operations. \
                 Use a JSON-quoted path for a name with spaces. Nothing was changed.",
                i + 1
            )
        };
        let raw = line.strip_prefix(SLOPPY_DELETE).ok_or_else(error)?;
        let path: String = if raw.starts_with('"') {
            serde_json::from_str(raw).map_err(|_| error())?
        } else if raw.contains(char::is_whitespace) {
            return Err(error());
        } else {
            raw.into()
        };
        if path.contains("://")
            || path.chars().any(char::is_control)
            || matches!(path.rsplit('/').next(), Some("" | "." | ".."))
        {
            return Err(error());
        }
        let absolute = cwd.join(&path).components().collect();
        paths.push(Deletion { authored: path, absolute });
    }
    Ok(Some(paths))
}

#[derive(Clone, Copy, PartialEq)]
enum Header {
    Open,
    Find,
    Replace,
    Insert {
        before: bool,
    },
    /// `@@:begin` and `@@:end`: no anchor, no insert body.
    Other,
}

/// A row as omp-edit's sloppy parser reads it: a header is the whole row, from column zero.
fn header_of(line: &str) -> Option<Header> {
    Some(match line.strip_prefix("@@:")? {
        "find" => Header::Find,
        "rep" | "repn" => Header::Replace,
        "before" => Header::Insert { before: true },
        "after" => Header::Insert { before: false },
        "begin" | "end" => Header::Other,
        v if v == "open" || v.starts_with("open ") => Header::Open,
        _ => return None,
    })
}

/// The first row that starts like a sloppy header but is not one (`@@:replace`, `@@:find all`). The parser
/// reads such a row as text, so it would be written into the file. A row escaped with `\` does not count.
fn near_miss_header(input: &str) -> Option<(usize, &str)> {
    input
        .lines()
        .enumerate()
        .find(|(_, line)| line.starts_with("@@:") && header_of(line).is_none())
        .map(|(i, line)| (i + 1, line.trim_end()))
}

fn trim_blank<'a>(lines: &'a [&'a str]) -> &'a [&'a str] {
    let start = lines.iter().position(|l| !l.trim().is_empty()).unwrap_or(lines.len());
    let end = lines.iter().rposition(|l| !l.trim().is_empty()).map_or(start, |i| i + 1);
    &lines[start..end]
}

/// The first `@@:before`/`@@:after` whose body repeats the `@@:find` rows it is anchored on (the anchor goes in
/// the find only; the insert body holds just the new text). Returns the `@@:find` line number and the header.
/// Anchors under 8 non-blank characters (`}`, `end`) are skipped: new code legitimately repeats those.
fn repeated_anchor(input: &str) -> Option<(usize, &'static str)> {
    fn check(find: &[&str], body: &[&str], before: bool, at: usize) -> Option<(usize, &'static str)> {
        let (anchor, body) = (trim_blank(find), trim_blank(body));
        let chars: usize = anchor.iter().map(|l| l.trim().chars().count()).sum();
        let same =
            |a: &[&str], b: &[&str]| a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.trim_end() == y.trim_end());
        let hit = chars >= 8
            && body.len() >= anchor.len()
            && if before {
                same(&body[body.len() - anchor.len()..], anchor)
            } else {
                same(&body[..anchor.len()], anchor)
            };
        hit.then_some((at, if before { "@@:before" } else { "@@:after" }))
    }
    let (mut find, mut body): (Vec<&str>, Vec<&str>) = (Vec::new(), Vec::new());
    let (mut find_at, mut part) = (0, None::<Header>);
    for (i, line) in input.lines().enumerate() {
        let Some(h) = header_of(line) else {
            match part {
                Some(Header::Find) => find.push(line),
                Some(Header::Insert { .. }) => body.push(line),
                _ => {}
            }
            continue;
        };
        if let Some(Header::Insert { before }) = part
            && let Some(hit) = check(&find, &body, before, find_at)
        {
            return Some(hit);
        }
        match h {
            Header::Open => find.clear(),
            Header::Find => {
                find.clear();
                find_at = i + 1;
            }
            Header::Insert { .. } => body.clear(),
            Header::Replace | Header::Other => {}
        }
        part = Some(h);
    }
    match part {
        Some(Header::Insert { before }) => check(&find, &body, before, find_at),
        _ => None,
    }
}

/// Sloppy payload mistakes the parser would accept silently: a header-looking line it reads as text, and an
/// insert body that repeats its anchor. Refused before anything is written.
fn refuse_malformed(mode: EditMode, input: &str) -> Option<ToolOutput> {
    if mode != EditMode::Sloppy {
        return None;
    }
    if let Some((n, line)) = near_miss_header(input) {
        return Some(ToolOutput::err(format!(
            "Line {n}, `{line}`, starts with `@@:` but is not an edit header, so it would be written into the file \
             as text. Headers are `@@:open <path>`, `@@:find`, then one of `@@:rep`, `@@:repn`, `@@:before` and \
             `@@:after`, each spelled exactly so, alone on its row and starting at column zero. Nothing was changed."
        )));
    }
    let (n, header) = repeated_anchor(input)?;
    Some(ToolOutput::err(format!(
        "The `{header}` body for the `@@:find` at line {n} repeats the find rows, so they would appear twice. \
         The find rows are only the anchor; put just the new text in the insert body. If the repeat is \
         intended, make the find differ (add a neighbouring row to it). Nothing was changed."
    )))
}

#[cfg(test)]
impl Args {
    pub fn for_test(input: String) -> Self {
        Self { input }
    }
}

/// What the shell arm of the tool experiment says in place of omp-edit's "Use the write tool".
pub const SHELL_ARM_NEW_FILE: &str = "Create a new file with a quoted heredoc through `bash`.";

static MODE: std::sync::OnceLock<EditMode> = std::sync::OnceLock::new();

/// Set the edit format once at startup from `[edit] mode` (`MU_EDIT_MODE` overrides). Only the
/// formats that take a single `input` string are offered: `sloppy` (default) and `hashline`.
pub fn set_mode(configured: &str) -> Result<(), String> {
    let name = std::env::var("MU_EDIT_MODE").unwrap_or_else(|_| configured.to_string());
    let m = parse_mode(&name)?;
    match MODE.set(m) {
        Ok(()) => Ok(()),
        Err(again) if MODE.get() == Some(&again) => Ok(()),
        Err(_) => Err(format!("the edit mode is already {:?}; restart mu to change it", mode())),
    }
}

pub fn mode() -> EditMode {
    *MODE.get().unwrap_or(&EditMode::Sloppy)
}

fn parse_mode(name: &str) -> Result<EditMode, String> {
    match name.trim() {
        "" | "sloppy" => Ok(EditMode::Sloppy),
        "hashline" => Ok(EditMode::Hashline),
        other => Err(format!("unknown edit mode {other:?}; use \"sloppy\" or \"hashline\"")),
    }
}

pub fn is_hashline() -> bool {
    mode() == EditMode::Hashline
}

pub(super) fn description(mode: EditMode) -> String {
    let desc = omp_edit::description(mode);
    if mode == EditMode::Sloppy {
        format!(
            "{desc}\n\nTo delete whole files, send a standalone payload with one `@@:delete <path>` per line, \
             starting at column zero. Use relative or absolute filesystem paths; JSON-quote names with spaces. \
             Use direct paths to regular files (no symlinks or `..`) and at most {APPROVAL_LINES} lines. \
             Do not mix deletions with other edit headers or text."
        )
    } else {
        desc.into()
    }
}

/// Writes the files an edit changes and keeps each file's text before and after. A file the
/// payload did not name (omp-edit rebinds a section whose path is missing onto another file with the
/// same tag) is written only where the gate would let a write of it run.
struct FsWriter {
    changes: std::sync::Mutex<Vec<FileChange>>,
    /// The physical paths the payload names, which the gate judged before the call ran.
    named: HashSet<PathBuf>,
    gate: Gate,
}

fn werr(e: impl std::fmt::Display) -> EditError {
    EditError::Writer(e.to_string())
}

/// A file's text: `Some(None)` when it does not exist, `None` when it cannot be kept (binary or large).
async fn snapshot(p: &std::path::Path) -> Option<Option<String>> {
    match tokio::fs::metadata(p).await {
        Err(_) => Some(None),
        Ok(m) if m.len() as usize > CHANGE_TEXT_MAX => None,
        Ok(_) => tokio::fs::read_to_string(p).await.ok().map(Some),
    }
}

impl FsWriter {
    fn new(named: HashSet<PathBuf>, gate: Gate) -> Self {
        Self { changes: Default::default(), named, gate }
    }

    /// Refuses a write to a file the payload did not name and the gate would ask about.
    fn check(&self, r: &WriteRequest) -> EditResult<()> {
        for path in std::iter::once(&r.absolute).chain(r.move_to.as_ref()) {
            let p = physical(path);
            if !(self.named.contains(&p) || self.gate.allows_write("edit", &p)) {
                return Err(werr(format!(
                    "{} resolved to {}, a file this edit did not name; it was not changed. Repeat the edit with that path.",
                    r.display,
                    p.display()
                )));
            }
        }
        Ok(())
    }

    fn record(&self, path: &std::path::Path, old: Option<Option<String>>, new: Option<&str>) {
        let Some(old) = old else { return };
        if new.is_some_and(|n| n.len() > CHANGE_TEXT_MAX) {
            return;
        }
        if let Ok(mut c) = self.changes.lock() {
            c.push(FileChange { path: path.to_path_buf(), old, new: new.map(String::from) });
        }
    }
}

#[async_trait]
impl EditWriter for FsWriter {
    async fn write(&self, r: WriteRequest) -> EditResult<WriteResponse> {
        if r.op != FileOp::Noop {
            self.check(&r)?;
        }
        match r.op {
            FileOp::Delete => {
                let old = snapshot(&r.absolute).await;
                tokio::fs::remove_file(&r.absolute).await.map_err(werr)?;
                self.record(&r.absolute, old, None);
                Ok(WriteResponse::default())
            }
            FileOp::Noop => Ok(WriteResponse::default()),
            FileOp::Create | FileOp::Update => {
                let content = r.content.ok_or_else(|| werr("edit request omitted content"))?;
                let dest = r.move_to.as_deref().unwrap_or(&r.absolute);
                let old = snapshot(&r.absolute).await;
                if let Some(p) = dest.parent() {
                    tokio::fs::create_dir_all(p).await.map_err(werr)?;
                }
                // Through a symlink: the rename must replace the target, not the link.
                let target = physical(dest);
                let bytes = content.clone().into_bytes();
                tokio::task::spawn_blocking(move || mu_common::fs::write_atomic(&target, &bytes))
                    .await
                    .map_err(werr)?
                    .map_err(werr)?;
                if r.move_to.is_some() {
                    if let Ok(m) = tokio::fs::metadata(&r.absolute).await {
                        let _ = tokio::fs::set_permissions(dest, m.permissions()).await;
                    }
                    tokio::fs::remove_file(&r.absolute).await.map_err(werr)?;
                }
                self.record(dest, old, Some(&content));
                Ok(WriteResponse { written: content, ..Default::default() })
            }
        }
    }
}

fn deletion_requests(policy: &PathPolicy, paths: Vec<Deletion>) -> EditResult<(Vec<WriteRequest>, HashSet<PathBuf>)> {
    policy.enforce_write("", FileOp::Delete, None, &HashMap::new())?;
    let mut requests = Vec::new();
    let mut named = HashSet::new();
    for Deletion { authored: display, absolute } in paths {
        let failed = |e| werr(format!("Cannot delete {display:?}: {e}"));
        if absolute.canonicalize().map_err(failed)? != absolute {
            return Err(werr(format!("Cannot delete {display:?}: use a direct path without symlinks or `..`.")));
        }
        if !std::fs::symlink_metadata(&absolute).map_err(failed)?.is_file() {
            return Err(werr(format!("Cannot delete {display:?}: not a regular file.")));
        }
        if !named.insert(absolute.clone()) {
            return Err(werr(format!("Duplicate deletion target: {display:?}.")));
        }
        let mut head = Vec::new();
        std::fs::File::open(&absolute).and_then(|file| file.take(1024).read_to_end(&mut head)).map_err(failed)?;
        if let Some(message) = policy.auto_generated_message(&display, &head) {
            return Err(werr(message));
        }
        requests.push(WriteRequest {
            absolute,
            display,
            op: FileOp::Delete,
            move_to: None,
            content: None,
            flush_lsp: false,
            lsp_batch_id: None,
        });
    }
    Ok((requests, named))
}

impl Tools {
    fn edit_policy(&self, plan: bool) -> PathPolicy {
        PathPolicy {
            cwd: self.cwd.clone(),
            home_dir: std::env::var_os("HOME").map(Into::into).unwrap_or_default(),
            url_schemes: vec!["local".into(), "artifact".into(), "skill".into()],
            url_alias_schemes: vec![],
            plan_writable_roots: vec![self.local_root()],
            plan_active: plan,
            block_auto_generated: true,
        }
    }

    fn url_resolution(&self, url: &str) -> UrlAnswer {
        match self.resolve(url) {
            Ok(r) => match r.scheme {
                Some(Scheme::Local) => UrlAnswer::Backed { path: r.path, plan_writable: true },
                Some(sc) => UrlAnswer::Refused(format!("{}:// is read-only", sc.name())),
                None => UrlAnswer::Backed { path: r.path, plan_writable: false },
            },
            Err(e) => UrlAnswer::Refused(e),
        }
    }

    /// The files `input` writes: split by the active format's own parser and resolved by the
    /// editor's own policy, so the gate reads a payload as the editor does. Sloppy mode asks the engine
    /// itself, which routes `*** Update File:` hunks to a parser of their own; a payload neither parser
    /// accepts names the paths its headers declare, and the editor refuses it before writing.
    pub(crate) fn edit_targets(&self, input: &str) -> Result<Vec<Target>, String> {
        self.edit_targets_in(mode(), input)
    }

    pub(crate) fn edit_targets_in(&self, mode: EditMode, input: &str) -> Result<Vec<Target>, String> {
        if let Some(paths) = sloppy_deletions(mode, input, &self.cwd)? {
            return Ok(paths
                .into_iter()
                .map(|p| Target { abs: Some(p.absolute), internal: false, exact: true, authored: p.authored })
                .collect());
        }
        let authored: Vec<String> = if mode == EditMode::Sloppy {
            let engine = SloppyEngine { allow_fuzzy: true, fuzzy_threshold: 0.95 };
            let args = ArgSnapshot { input: Some(input.to_string()), complete: true, ..Default::default() };
            let mut paths = engine.inspect(&args).paths;
            let mut seen = HashSet::new();
            paths.retain(|p| seen.insert(p.clone()));
            paths
        } else {
            let patch =
                Patch::parse(input, &SplitOptions { cwd: Some(&self.cwd), path: None }).map_err(|e| e.to_string())?;
            let mut out = Vec::new();
            for s in &patch.sections {
                out.push(s.path.clone());
                if let Ok(Some(HashlineOp::Move { dest })) = s.file_op() {
                    out.push(dest.clone());
                }
            }
            out
        };
        let policy = self.edit_policy(false);
        Ok(authored
            .into_iter()
            .map(|a| {
                let mut urls = HashMap::new();
                if let Some(url) = policy.url_target(&a) {
                    urls.insert(url.to_string(), self.url_resolution(&url));
                }
                let abs = policy.resolve(&a, &urls).ok().map(|r| {
                    let Location::Disk(p) = r.location;
                    p
                });
                Target { internal: policy.is_internal_url(&a), abs, exact: false, authored: a }
            })
            .collect())
    }

    async fn delete_files(&self, policy: &PathPolicy, paths: Vec<Deletion>) -> ToolOutput {
        let (requests, named) = match deletion_requests(policy, paths) {
            Ok(prepared) => prepared,
            Err(e) => return ToolOutput::err(e.to_string()),
        };
        let writer = FsWriter::new(named, self.permissions.gate(&self.cwd));
        let mut out = ToolOutput::ok("");
        let mut lines = Vec::new();
        for request in requests {
            let absolute = request.absolute.clone();
            let display = request.display.clone();
            let result =
                if physical(&absolute) == absolute && std::fs::symlink_metadata(&absolute).is_ok_and(|m| m.is_file()) {
                    writer.write(request).await
                } else {
                    Err(werr(format!("Cannot delete {display:?}: target changed before deletion.")))
                };
            if let Err(e) = result {
                lines.push(e.to_string());
                out.is_error = true;
                break;
            }
            self.edit_store.invalidate(&Location::Disk(absolute));
            lines.push(format!("Deleted {display}"));
        }
        out.text = lines.join("\n");
        out.changes = writer.changes.into_inner().unwrap_or_default();
        out
    }

    pub async fn edit(&self, a: Args, plan: bool) -> ToolOutput {
        self.edit_files_in(mode(), &a.input, plan).await
    }

    pub(super) async fn edit_files_in(&self, mode: EditMode, input: &str, plan: bool) -> ToolOutput {
        let mut out = self.apply_edit(mode, input, plan).await;
        if self.tool_arm.get() == Some(mu_base::config::ToolArm::Shell) {
            // omp-edit's own message names a tool this arm does not offer.
            out.text = out.text.replace("Use the write tool to create new files.", SHELL_ARM_NEW_FILE);
        }
        out
    }

    async fn apply_edit(&self, mode: EditMode, input: &str, plan: bool) -> ToolOutput {
        let policy = self.edit_policy(plan);
        match sloppy_deletions(mode, input, &self.cwd) {
            Ok(Some(paths)) => return self.delete_files(&policy, paths).await,
            Err(e) => return ToolOutput::err(e),
            Ok(None) => {}
        }
        if let Some(refusal) = refuse_malformed(mode, input) {
            return refusal;
        }
        let named = self
            .edit_targets_in(mode, input)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|t| t.abs)
            .map(|p| physical(&p))
            .collect();
        let cfg = SessionConfig {
            mode,
            policy,
            allow_fuzzy: true,
            fuzzy_threshold: 0.95,
            enforce_seen_lines: true,
            max_columns: 768,
            raw_input: false,
        };
        let mut s = Session::new(cfg, self.edit_store.clone());
        s.set_args_json(&json!({"input": input}).to_string());
        s.finish();
        for url in s.begin_apply_url_targets() {
            let r = self.url_resolution(&url);
            s.provide(url, r);
        }
        let writer = FsWriter::new(named, self.permissions.gate(&self.cwd));
        match s.apply(ApplyRequest::default(), &writer).await {
            Ok(o) => {
                let mut out = ToolOutput::ok(o.text);
                out.meta =
                    o.files.first().map(|f| ToolMeta::File(FileMeta { path: f.display.clone(), ..Default::default() }));
                let diffs: Vec<&str> = o.files.iter().map(|f| f.diff.as_str()).filter(|d| !d.is_empty()).collect();
                if !diffs.is_empty() {
                    out.display = Some(diffs.join("\n"));
                }
                out.changes = writer.changes.into_inner().unwrap_or_default();
                out
            }
            Err(e) => ToolOutput::err(e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permissions::Permissions;
    use mu_base::config::MuPermissions;
    use mu_base::permissions::{PermissionMode, RuleSet};

    fn tools_in(dir: &std::path::Path) -> Tools {
        let mut t = Tools::for_test();
        t.cwd = dir.to_path_buf();
        t
    }

    #[test]
    fn targets_are_the_files_the_editor_resolves() {
        let t = tools_in(std::path::Path::new("/work"));
        let abs = |input: &str, mode| -> Vec<Option<PathBuf>> {
            t.edit_targets_in(mode, input).unwrap().into_iter().map(|x| x.abs).collect()
        };
        let some = |p: &str| Some(PathBuf::from(p));
        for header in ["file:///etc/zz#1A2B", "@/etc/zz", ":/etc/zz", "/etc/zz#1A2B"] {
            let input = format!("[{header}]\nPUT 1:\n+x");
            assert_eq!(abs(&input, EditMode::Hashline), [some("/etc/zz")], "{header}");
        }
        assert_eq!(
            abs("[a.ts#1A2B]\nMV ../moved.ts", EditMode::Hashline),
            [some("/work/a.ts"), some("/moved.ts")],
            "a move names its destination"
        );
        let sloppy = "@@:open /abs/x \n@@:find\na\n@@:rep\nb\n@@:open \"/abs/x\"\n@@:find\nc\n@@:after\nd";
        let targets = t.edit_targets_in(EditMode::Sloppy, sloppy).unwrap();
        assert_eq!(targets.iter().map(|x| x.authored.as_str()).collect::<Vec<_>>(), ["/abs/x"]);
        for begin in ["", "*** Begin Patch\n"] {
            let update = format!(
                "{begin}*** Update File: a.txt\n@@\n-old\n+new\n*** Update File: /abs/b.txt\n@@\n x\n+y\n*** End Patch"
            );
            assert_eq!(abs(&update, EditMode::Sloppy), [some("/work/a.txt"), some("/abs/b.txt")], "{update}");
        }
        assert!(t.edit_targets_in(EditMode::Hashline, "[local://plan.md#1A2B]\nPUT 1:\n+x").unwrap()[0].internal);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn sloppy_deletion_removes_exact_files_and_reports_changes() {
        let d = mu_testutil::tmp();
        let t = tools_in(d.path());
        let first = d.path().join("[keep#A1B2]");
        let second = d.path().join("name with spaces.txt ");
        let untouched = d.path().join("keep");
        for (path, text) in [(&first, "first\n"), (&second, "second\n"), (&untouched, "untouched\n")] {
            std::fs::write(path, text).unwrap();
        }
        let input = format!("@@:delete [keep#A1B2]\n@@:delete {}", json!(second));
        let out = t.edit_files_in(EditMode::Sloppy, &input, false).await;
        assert!(!out.is_error, "{}", out.text);
        assert!(!first.exists() && !second.exists());
        assert!(out.meta.is_none(), "a deleted file cannot be previewed");
        assert_eq!(std::fs::read_to_string(&untouched).unwrap(), "untouched\n");
        assert_eq!(
            out.changes,
            [
                FileChange { path: first, old: Some("first\n".into()), new: None },
                FileChange { path: second, old: Some("second\n".into()), new: None },
            ]
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn sloppy_deletion_refuses_malformed_mixed_or_missing_targets_before_writing() {
        let d = mu_testutil::tmp();
        let t = tools_in(d.path());
        let first = d.path().join("first.txt");
        let other = d.path().join("other.txt");
        std::fs::write(&first, "first\n").unwrap();
        std::fs::write(&other, "other\n").unwrap();
        for input in [
            "@@:delete first.txt\n@@:delete",
            "@@:delete first.txt\n@@:delete\tother.txt",
            "@@:delete first.txt\n@@:delete \"other.txt",
            "@@:delete first.txt\n@@:delete other.txt extra",
            r#"@@:delete "first.txt\n@@:delete other.txt""#,
            "@@:open other.txt\n@@:find\nother\n@@:rep\nupdated\n@@:delete first.txt",
            "@@:delete first.txt\n*** Delete File: other.txt",
            "@@:delete first.txt\n@@:delete missing/other.txt",
            "@@:delete first.txt\n@@:delete ./first.txt",
            "@@:delete first.txt\n@@:delete local://other.txt",
        ] {
            let out = t.edit_files_in(EditMode::Sloppy, input, false).await;
            assert!(out.is_error, "{input:?}: {}", out.text);
            assert!(out.changes.is_empty(), "{input:?}");
            assert_eq!(std::fs::read_to_string(&first).unwrap(), "first\n", "{input:?}");
            assert_eq!(std::fs::read_to_string(&other).unwrap(), "other\n", "{input:?}");
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn sloppy_deletion_keeps_plan_and_target_guards() {
        let d = mu_testutil::tmp();
        let t = tools_in(d.path());
        let file = d.path().join("keep.txt");
        let link = d.path().join("link.txt");
        std::fs::write(&file, "keep\n").unwrap();
        std::os::unix::fs::symlink(&file, &link).unwrap();
        std::fs::create_dir(d.path().join("dir")).unwrap();
        let generated = d.path().join("guard.go");
        std::fs::write(&generated, "// Code generated by protoc. DO NOT EDIT.\npackage guard\n").unwrap();
        for (input, plan, error) in [
            ("@@:delete keep.txt", true, "Plan mode"),
            ("@@:delete keep.txt\n@@:delete dir", false, "not a regular file"),
            ("@@:delete keep.txt\n@@:delete link.txt", false, "direct path"),
            ("@@:delete keep.txt\n@@:delete guard.go", false, "automatically generated"),
        ] {
            let out = t.edit_files_in(EditMode::Sloppy, input, plan).await;
            assert!(out.is_error && out.text.contains(error), "{}", out.text);
            assert!(out.changes.is_empty());
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "keep\n");
            assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
            assert!(generated.exists());
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn sloppy_deletion_header_can_still_be_written_as_escaped_text() {
        let d = mu_testutil::tmp();
        let t = tools_in(d.path());
        let note = d.path().join("note.txt");
        let keep = d.path().join("keep.txt");
        std::fs::write(&note, "before text\n").unwrap();
        std::fs::write(&keep, "keep\n").unwrap();
        let input = "@@:open note.txt\n@@:find\nbefore text\n@@:rep\n\\@@:delete keep.txt";
        let out = t.edit_files_in(EditMode::Sloppy, input, false).await;
        assert!(!out.is_error, "{}", out.text);
        assert_eq!(std::fs::read_to_string(&note).unwrap(), "@@:delete keep.txt\n");
        assert!(keep.exists());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn sloppy_deletion_rejects_a_parent_redirected_after_classification() {
        let d = mu_testutil::tmp();
        let cwd = d.path().join("work");
        let outside = d.path().join("other");
        let parent = cwd.join("dir");
        std::fs::create_dir_all(&parent).unwrap();
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(cwd.join("first"), "first").unwrap();
        std::fs::write(parent.join("file"), "inside").unwrap();
        std::fs::write(outside.join("file"), "outside").unwrap();
        let t = tools_in(&cwd);
        let input = "@@:delete first\n@@:delete dir/file";
        let targets = t.edit_targets_in(EditMode::Sloppy, input).unwrap();
        assert_eq!(targets[1].abs, Some(parent.join("file")));
        std::fs::rename(&parent, cwd.join("old")).unwrap();
        std::os::unix::fs::symlink(&outside, &parent).unwrap();
        let out = t.edit_files_in(EditMode::Sloppy, input, false).await;
        assert!(out.is_error, "{}", out.text);
        assert!(cwd.join("first").exists());
        assert!(outside.join("file").exists());
        assert!(cwd.join("old/file").exists());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn sloppy_deletion_cannot_hide_a_target_below_the_approval_preview() {
        let d = mu_testutil::tmp();
        let t = tools_in(d.path());
        std::fs::write(d.path().join("first"), "first").unwrap();
        std::fs::write(d.path().join("second"), "second").unwrap();
        let input = format!("@@:delete first{}@@:delete second", "\n".repeat(40));
        let out = t.edit_files_in(EditMode::Sloppy, &input, false).await;
        assert!(out.is_error, "{}", out.text);
        assert!(d.path().join("first").exists());
        assert!(d.path().join("second").exists());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_file_the_edit_did_not_name_is_written_only_where_the_gate_allows() {
        let d = std::env::temp_dir().join(format!("mu-fswriter-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let file = d.join("other.txt");
        std::fs::write(&file, "old\n").unwrap();
        let request = || WriteRequest {
            absolute: file.clone(),
            display: "other.txt".into(),
            op: FileOp::Update,
            move_to: None,
            content: Some("new\n".into()),
            flush_lsp: false,
            lsp_batch_id: None,
        };
        let asking = Permissions::new(&MuPermissions {
            mode: PermissionMode::Ask,
            readonly_bash: true,
            rules: RuleSet::default(),
        });
        let writer = FsWriter::new(HashSet::new(), asking.gate(&d));
        let err = writer.write(request()).await.unwrap_err().to_string();
        assert!(err.contains("did not name"), "{err}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "old\n");

        let named = HashSet::from([physical(&file)]);
        FsWriter::new(named, asking.gate(&d)).write(request()).await.unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "new\n");

        std::fs::write(&file, "old\n").unwrap();
        let yolo = Permissions::default();
        FsWriter::new(HashSet::new(), yolo.gate(&d)).write(request()).await.unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "new\n");
        std::fs::remove_dir_all(&d).ok();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_failed_write_leaves_the_file_and_a_symlink_intact() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("mu-fswriter-atomic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let locked = d.join("locked");
        std::fs::create_dir_all(&locked).unwrap();
        let file = locked.join("a.txt");
        std::fs::write(&file, "old\n").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap(); // allow-exec-mode: directory
        let request = |path: &std::path::Path| WriteRequest {
            absolute: path.to_path_buf(),
            display: "a.txt".into(),
            op: FileOp::Update,
            move_to: None,
            content: Some("new\n".into()),
            flush_lsp: false,
            lsp_batch_id: None,
        };
        let writer = FsWriter::new(HashSet::new(), Permissions::default().gate(&d));
        let probe = std::fs::File::create(locked.join("probe")).is_ok();
        let res = writer.write(request(&file)).await;
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap(); // allow-exec-mode: directory
        if !probe {
            assert!(res.is_err(), "a write that cannot create its temp file must fail");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "old\n");
        }

        let link = d.join("link.txt");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        writer.write(request(&link)).await.unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "new\n");
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn the_default_edit_mode_is_sloppy() {
        // An unset `[edit] mode` is the empty string.
        assert_eq!(parse_mode(""), Ok(EditMode::Sloppy));
        assert_eq!(mode(), EditMode::Sloppy);
        assert_eq!(parse_mode("hashline"), Ok(EditMode::Hashline));
        assert!(parse_mode("patch").is_err());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn the_shell_arm_names_a_heredoc_instead_of_the_write_tool() {
        let d = mu_testutil::tmp();
        let t = tools_in(d.path());
        t.tool_arm.set(Some(mu_base::config::ToolArm::Shell));
        let out = t.edit_files_in(EditMode::Hashline, "[no-such-file#0000]\nPUT 1:\n+x\n", false).await;
        assert!(out.is_error && out.text.contains(SHELL_ARM_NEW_FILE), "{}", out.text);
        assert!(!out.text.contains("write tool"), "{}", out.text);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn a_stale_hashline_edit_is_refused_with_the_surrounding_lines() {
        let d = mu_testutil::tmp();
        let t = tools_in(d.path());
        let file = d.path().join("f.txt");
        let text = |fourth: &str| format!("one\ntwo\nthree\n{fourth}\nfive\nsix\nseven\n");
        std::fs::write(&file, text("four")).unwrap();
        let read = t.read(serde_json::from_value(json!({"path": "f.txt"})).unwrap()).await;
        let tag = read.text.split(['#', ']']).nth(1).unwrap();
        std::fs::write(&file, text("changed")).unwrap();
        let out = t.edit_files_in(EditMode::Hashline, &format!("[f.txt#{tag}]\nPUT 4.=4:\n+4\n"), false).await;
        assert!(out.is_error, "{}", out.text);
        for row in ["3:three", "4:changed", "5:five"] {
            assert!(out.text.contains(row), "{row}: {}", out.text);
        }
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text("changed"));
    }

    #[test]
    fn near_miss_headers_are_found_and_real_ones_are_not() {
        let ok = "@@:begin\n@@:open a.rs\n@@:find\nx\n@@:rep\ny\n@@:open b.rs\n@@:find\nz\n@@:repn\n\n\
                  @@:find\nw\n@@:before\n\\@@:find\n\\@@:replace\n  @@:rep here\n@@ -1,2 +1,2 @@\n@@:after\nv\n@@:end\n";
        assert_eq!(near_miss_header(ok), None);
        for (bad, line) in [
            ("@@:open a\n@@:find\nx\n@@:replace\ny\n", 4),
            ("@@:find all\n", 1),
            ("@@:Find\n", 1),
            ("@@:rep \n", 1),
            ("@@:insert after\n", 1),
            ("@@:open\tb.rs\n", 1),
        ] {
            assert_eq!(near_miss_header(bad).map(|(n, _)| n), Some(line), "{bad:?}");
        }
    }

    #[test]
    fn a_near_miss_is_refused_in_sloppy_mode_only() {
        let input = "@@:open x.txt\n@@:find\na\n@@:rep\nb\n@@:replace\nc\n";
        let r = refuse_malformed(EditMode::Sloppy, input).unwrap();
        assert!(r.is_error && r.text.contains("Line 6") && r.text.contains("not an edit header"), "{}", r.text);
        assert!(refuse_malformed(EditMode::Hashline, input).is_none());
    }

    #[test]
    fn an_insert_body_that_repeats_its_anchor_is_found() {
        let before =
            "@@:open a.rs\n@@:find\n#[cfg(test)]\nimpl Args {\n@@:before\nfn new() {}\n\n#[cfg(test)]\nimpl Args {\n";
        assert_eq!(repeated_anchor(before), Some((2, "@@:before")));
        let after = "@@:open a.rs\n@@:find\nlet total = compute();\n@@:after\nlet total = compute();\nuse(total);\n";
        assert_eq!(repeated_anchor(after), Some((2, "@@:after")));
        let r = refuse_malformed(EditMode::Sloppy, after).unwrap();
        assert!(r.is_error && r.text.contains("line 2") && r.text.contains("only the anchor"), "{}", r.text);
    }

    #[test]
    fn correct_inserts_and_short_anchors_pass() {
        let ok = "@@:open a.rs\n@@:find\nlet total = compute();\n@@:after\nuse(total);\n\
                  @@:find\nimpl Args {\n@@:before\n#[cfg(test)]\n\
                  @@:find\n}\n@@:before\nfn f() {\n}\n\
                  @@:find\nlet x = 1;\n@@:rep\nlet x = 1;\nlet y = 2;\n";
        // A replacement body is not part of the insert before it, even when it ends with that insert's anchor.
        let replaced = format!(
            "{ok}{}",
            "@@:find\nlet total = compute();\n@@:before\nuse(total);\n\
             @@:find\nfn run() {}\n@@:rep\nfn run() {\nlet total = compute();\n"
        );
        assert_eq!(repeated_anchor(&replaced), None);
        assert_eq!(repeated_anchor(ok), None);
        assert!(refuse_malformed(EditMode::Sloppy, ok).is_none());
    }
}
