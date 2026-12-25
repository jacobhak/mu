//! `git://`: read-only views of the repository the session works in, through `read`.

use super::{Tools, spill, uri};
use crate::permissions::Gate;
use omp_vcs::git::GitRepo;
use omp_vcs::{DiffOptions, Error, HeadState, LogOptions, StatusOptions, TreeNodeKind, UntrackedMode};
use std::fmt::Write;
use std::path::{Path, PathBuf};
use tokio_util::sync::CancellationToken;

pub(crate) const PREFIX: &str = "git://";

const FORMS: &str = "git://status, git://log[/<rev>|<a..b>], git://diff[/staged|/unstaged|/<base>|/<a..b>|/<a...b>] or git://show/<rev>:<path>";
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
/// A patch above this goes to an `artifact://` file instead of the page.
const INLINE_PATCH_BYTES: usize = 64 * 1024;
const MAX_PATCH_BYTES: usize = 64 * 1024 * 1024;
const MAX_DIFF_INPUT_BYTES: usize = 256 * 1024 * 1024;
const MAX_BLOB_BYTES: u64 = 32 * 1024 * 1024;
const MAX_LINK_BYTES: u64 = 4096;
const LOG_LIMIT: usize = 30;
const MAX_LOG_LIMIT: usize = 200;

#[derive(Debug, PartialEq)]
enum Kind {
    Status { untracked: UntrackedMode, paths: Vec<String> },
    Log { target: String, limit: usize, path: Option<String>, grep: Option<String> },
    Diff { spec: DiffSpec, stat: bool, paths: Vec<String> },
    Show { rev: String, path: String },
}

#[derive(Debug, PartialEq)]
enum DiffSpec {
    Uncommitted,
    Staged,
    Unstaged,
    /// Merge base of `<base>` and HEAD to HEAD.
    Since(String),
    Range(String, String),
    MergeBase(String, String),
}

#[derive(Debug)]
pub(crate) struct GitUrl {
    kind: Kind,
    pub sel: Option<String>,
    pub raw: bool,
    /// The URL without its selector.
    pub url: String,
}

/// What a `git://` URL resolves to, for `read` to render.
pub(crate) enum Page {
    /// A generated report, or a file's bytes at a revision.
    Bytes(Vec<u8>),
    /// Entry names of a tree, directories with a trailing `/`.
    Dir(Vec<String>),
}

/// A repository-relative path: no `..`, no leading `/`, empty for the root.
fn repo_path(p: &str) -> Result<String, String> {
    if p.starts_with('/') || p.split('/').any(|s| s == "..") {
        return Err(format!("git:// paths are relative to the repository root: {p}"));
    }
    Ok(p.split('/').filter(|s| !s.is_empty() && *s != ".").collect::<Vec<_>>().join("/"))
}

fn rev(r: &str) -> Result<String, String> {
    if r.is_empty() || r.starts_with('-') {
        return Err(format!("Invalid git revision: `{r}`"));
    }
    Ok(r.to_string())
}

/// `a..b` or `a...b` as its two ends and whether it was the three-dot form.
fn range(spec: &str) -> Result<Option<(String, String, bool)>, String> {
    let (sep, three) = if spec.contains("...") { ("...", true) } else { ("..", false) };
    let Some((a, b)) = spec.split_once(sep) else { return Ok(None) };
    if a.contains("..") || b.contains("..") || b.starts_with('.') {
        return Err(format!("Invalid git range: `{spec}`"));
    }
    Ok(Some((rev(a)?, rev(b)?, three)))
}

/// Parses a whole `git://` argument of `read`, selector and `:raw` included.
pub(crate) fn parse(input: &str) -> Result<GitUrl, String> {
    // A `show` URL keeps its `<rev>:` even when the path after it is all digits.
    let keeps_rev = |u: &str| !u.starts_with("git://show/") || u["git://show/".len()..].contains(':');
    let target = uri::read_target(input, |u| {
        keeps_rev(u) && uri::split_selector(u).is_none() && !u.ends_with(":raw") && !u.contains(":raw:")
    });
    let rest = target.path.strip_prefix(PREFIX).ok_or_else(|| format!("not a git:// URL: {input}"))?;
    let (at, query) = rest.split_once('?').unwrap_or((rest, ""));
    let decode = mu_base::image::percent_decode;
    let params: Vec<(String, String)> = query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (decode(k), decode(v))
        })
        .collect();
    let (head, tail) = at.split_once('/').unwrap_or((at, ""));
    let allowed: &[&str] = match head {
        "status" => &["untracked", "path"],
        "log" => &["limit", "path", "grep"],
        "diff" => &["stat", "path"],
        "show" => &[],
        _ => return Err(format!("Unknown git:// URL `{}`: use {FORMS}", target.path)),
    };
    if let Some((k, _)) = params.iter().find(|(k, _)| !allowed.contains(&k.as_str())) {
        return Err(format!("git://{head} has no `?{k}=` parameter"));
    }
    let get = |key: &str| params.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
    let paths = params
        .iter()
        .filter(|(k, v)| k == "path" && !v.is_empty())
        .map(|(_, v)| repo_path(v))
        .collect::<Result<Vec<_>, _>>()?;
    let tail = if head == "show" { tail.to_string() } else { decode(tail.trim_end_matches('/')) };
    let kind = match head {
        "status" => {
            if !tail.is_empty() {
                return Err("git://status takes no path: filter with `?path=`".into());
            }
            let untracked = match get("untracked") {
                None | Some("normal") => UntrackedMode::Normal,
                Some("no") => UntrackedMode::No,
                Some("all") => UntrackedMode::All,
                Some(v) => return Err(format!("Invalid ?untracked={v}: expected no, normal or all")),
            };
            Kind::Status { untracked, paths }
        }
        "log" => {
            let limit = match get("limit") {
                None => LOG_LIMIT,
                Some(v) => v
                    .parse::<usize>()
                    .ok()
                    .filter(|&n| n > 0)
                    .ok_or_else(|| format!("Invalid ?limit={v}: expected a positive integer"))?
                    .min(MAX_LOG_LIMIT),
            };
            if paths.len() > 1 {
                return Err("git://log takes a single ?path= filter".into());
            }
            let grep = get("grep").filter(|g| !g.is_empty()).map(String::from);
            Kind::Log { target: tail, limit, path: paths.into_iter().next(), grep }
        }
        "diff" => {
            let spec = match tail.as_str() {
                "" => DiffSpec::Uncommitted,
                "staged" => DiffSpec::Staged,
                "unstaged" => DiffSpec::Unstaged,
                t => match range(t)? {
                    Some((a, b, true)) => DiffSpec::MergeBase(a, b),
                    Some((a, b, false)) => DiffSpec::Range(a, b),
                    None => DiffSpec::Since(rev(t)?),
                },
            };
            let stat = match get("stat") {
                None | Some("0" | "false") => false,
                Some("1" | "true") => true,
                Some(v) => return Err(format!("Invalid ?stat={v}: expected 1, true, 0 or false")),
            };
            Kind::Diff { spec, stat, paths }
        }
        _ => {
            // Ref names cannot contain `:`, so the first one ends the revision.
            let (r, path) = tail.split_once(':').unwrap_or((&tail, ""));
            Kind::Show { rev: rev(&decode(r))?, path: repo_path(&decode(path))? }
        }
    };
    Ok(GitUrl { kind, sel: target.sel, raw: target.raw, url: target.path })
}

fn open(cwd: &Path) -> Result<GitRepo, String> {
    GitRepo::discover(cwd)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("git:// needs a git repository (none found from {})", cwd.display()))
}

pub(crate) enum Reach {
    Entry(PathBuf),
    Report(PathBuf),
}

impl Tools {
    pub(crate) fn git_reach(&self, input: &str) -> Option<Reach> {
        let url = parse(input).ok()?;
        let root = uri::physical(open(&self.cwd).ok()?.root());
        Some(match url.kind {
            Kind::Show { path, .. } if !path.is_empty() => Reach::Entry(root.join(path)),
            Kind::Show { .. } => Reach::Entry(root),
            _ => Reach::Report(root),
        })
    }
}

/// Blocking: call off the async thread.
pub(crate) fn resolve(url: &GitUrl, cwd: &Path, artifact_dir: &Path, gate: &Gate) -> Result<Page, String> {
    let repo = open(cwd)?;
    let root = uri::physical(repo.root());
    if !matches!(url.kind, Kind::Show { .. }) {
        gate.check_git_report(&root)?;
    }
    let text = match &url.kind {
        Kind::Status { untracked, paths } => status(&repo, *untracked, paths),
        Kind::Log { target, limit, path, grep } => log(&repo, target, *limit, path.clone(), grep.clone()),
        Kind::Diff { spec, stat, paths } => {
            let alloc = || Tools::next_artifact_in(artifact_dir);
            diff(&repo, spec, *stat, paths, &alloc, cwd)
        }
        Kind::Show { rev, path } => return show(&repo, rev, path, &root, gate),
    }?;
    Ok(Page::Bytes(text.into_bytes()))
}

fn show(repo: &GitRepo, rev: &str, path: &str, root: &Path, gate: &Gate) -> Result<Page, String> {
    let err = |e: Error| e.to_string();
    let sha = repo.resolve_ref(rev).map_err(err)?.ok_or_else(|| format!("Git revision not found: {rev}"))?;
    // A subtree revision would rebase its paths and bypass rules on their actual names.
    let commit = repo
        .resolve_ref(&format!("{sha}^{{commit}}"))
        .map_err(err)?
        .ok_or_else(|| format!("Git revision does not name a commit: {rev}"))?;
    let shown = if path.is_empty() { "." } else { path };
    let entry = repo
        .tree_entry_info(&commit, path)
        .map_err(err)?
        .ok_or_else(|| format!("Path not found at git revision {rev}: {shown}"))?;
    let blob = |max: u64| {
        if entry.size > max {
            return Err(format!("{shown} at {rev} is {} bytes, over the {max}-byte limit", entry.size));
        }
        Ok(repo.read_tree_blob(&commit, path, Some(max as usize)).map_err(err)?.bytes)
    };
    Ok(match entry.kind {
        TreeNodeKind::Tree => {
            let entries = repo.read_tree_dir(&commit, path).map_err(err)?;
            let dir = root.join(path);
            for entry in &entries {
                gate.check_git_dir_entry(&dir.join(&entry.name))?;
            }
            Page::Dir(
                entries.into_iter().map(|e| if e.kind == TreeNodeKind::Tree { e.name + "/" } else { e.name }).collect(),
            )
        }
        TreeNodeKind::Submodule => Page::Bytes(format!("Submodule (gitlink) at {shown} ({rev})").into_bytes()),
        TreeNodeKind::Symlink => {
            let target = String::from_utf8_lossy(&blob(MAX_LINK_BYTES)?).into_owned();
            Page::Bytes(format!("Symlink at {shown} ({rev}) -> {target}").into_bytes())
        }
        TreeNodeKind::Blob => Page::Bytes(blob(MAX_BLOB_BYTES)?),
    })
}

fn short(sha: &str) -> &str {
    &sha[..sha.len().min(7)]
}

fn head_line(head: &HeadState) -> String {
    match (head.branch(), head.commit()) {
        (Some(b), Some(c)) => format!("- Branch: `{b}` (`{}`)", short(c)),
        (Some(b), None) => format!("- Branch: `{b}` (unborn)"),
        (None, Some(c)) => format!("- Detached HEAD: `{}`", short(c)),
        (None, None) => "- HEAD: detached".to_string(),
    }
}

/// `upstream (N ahead, M behind)` for the checked-out branch, when it tracks one.
fn upstream(repo: &GitRepo, head: &HeadState) -> Option<String> {
    let (branch, commit) = (head.branch()?, head.commit()?);
    let remote = repo.config_get(&format!("branch.{branch}.remote")).ok()??;
    let merge = repo.config_get(&format!("branch.{branch}.merge")).ok()??;
    let name = merge.strip_prefix("refs/heads/").unwrap_or(&merge);
    let (tracking, label) = if remote == "." {
        (merge.clone(), name.to_string())
    } else {
        (format!("refs/remotes/{remote}/{name}"), format!("{remote}/{name}"))
    };
    let up = repo.resolve_ref(&tracking).ok()??;
    let ahead = repo.rev_list_range(&up, commit).ok()?.len();
    let behind = repo.rev_list_range(commit, &up).ok()?.len();
    Some(format!("- Upstream: `{label}` ({ahead} ahead, {behind} behind)"))
}

fn status(repo: &GitRepo, untracked: UntrackedMode, paths: &[String]) -> Result<String, String> {
    let err = |e: Error| e.to_string();
    let head = repo.head().map_err(err)?;
    let porcelain = repo
        .status_porcelain(&StatusOptions { untracked, pathspecs: paths.to_vec(), nul_terminated: true })
        .map_err(err)?;
    let [mut unmerged, mut staged, mut unstaged, mut new]: [Vec<String>; 4] = Default::default();
    let mut tokens = porcelain.split('\0');
    while let Some(entry) = tokens.next() {
        let (Some(xy), Some(path)) = (entry.get(..2), entry.get(3..)) else { continue };
        let x = xy.as_bytes()[0] as char;
        let y = xy.as_bytes()[1] as char;
        // A rename or copy is followed by its source path.
        let from = if matches!(x, 'R' | 'C') || matches!(y, 'R' | 'C') { tokens.next() } else { None };
        let label = |code: char| match from {
            Some(from) if matches!(code, 'R' | 'C') => format!("`{from}` → `{path}`"),
            _ => format!("`{path}`"),
        };
        match xy {
            "??" => new.push(format!("- `{path}`")),
            "!!" => {}
            _ if x == 'U' || y == 'U' || xy == "AA" || xy == "DD" => unmerged.push(format!("- `{xy}` `{path}`")),
            _ => {
                if x != ' ' {
                    staged.push(format!("- `{x}` {}", label(x)));
                }
                if y != ' ' {
                    unstaged.push(format!("- `{y}` {}", label(y)));
                }
            }
        }
    }
    let mut out = format!("# Git Status\n\n## HEAD\n{}\n", head_line(&head));
    if let Some(line) = upstream(repo, &head) {
        let _ = writeln!(out, "{line}");
    }
    if let Some(op) = repo.operation_kind().map_err(err)? {
        let _ = writeln!(out, "- Operation: {op}");
    }
    let sections = [("Unmerged", unmerged), ("Staged", staged), ("Unstaged", unstaged), ("Untracked", new)];
    if sections.iter().all(|(_, rows)| rows.is_empty()) {
        out.push_str(if paths.is_empty() { "\nClean working tree." } else { "\nNo matching changes." });
        return Ok(out);
    }
    for (title, rows) in sections.iter().filter(|(_, rows)| !rows.is_empty()) {
        let _ = write!(out, "\n## {title} ({})\n{}\n", rows.len(), rows.join("\n"));
    }
    out.push_str("\nPatches: `git://diff`, `git://diff/staged`, `git://diff/unstaged`");
    Ok(out)
}

fn log(
    repo: &GitRepo,
    target: &str,
    limit: usize,
    path: Option<String>,
    grep: Option<String>,
) -> Result<String, String> {
    let (base, tip) = match range(target)? {
        Some((a, b, true)) => return Err(format!("git://log does not take `...`: use git://log/{a}..{b}")),
        Some((a, b, false)) => (Some(a), Some(b)),
        None if target.is_empty() => (None, None),
        None => (None, Some(rev(target)?)),
    };
    let options = LogOptions { rev: tip, base, path, grep, limit };
    let entries = repo.log_commits(&options, &CancellationToken::new()).map_err(|e| e.to_string())?;
    let mut out = format!("# Git Log: `{}`\n", if target.is_empty() { "HEAD" } else { target });
    if entries.is_empty() {
        out.push_str("\nNo commits matched.");
    }
    for e in entries {
        let date = e.date.get(..10).unwrap_or(&e.date);
        let _ = write!(out, "\n- `{}` ({date}, {}) {}", e.short_sha, e.author_name, e.subject);
    }
    Ok(out)
}

fn diff(
    repo: &GitRepo,
    spec: &DiffSpec,
    stat_only: bool,
    paths: &[String],
    alloc: spill::Alloc,
    cwd: &Path,
) -> Result<String, String> {
    let err = |e: Error| e.to_string();
    let merge_base = |a: &str, b: &str| {
        repo.merge_base(a, b).map_err(err)?.ok_or_else(|| format!("No merge base between `{a}` and `{b}`"))
    };
    let two =
        |base: String, head: &str| DiffOptions { base: Some(base), head: Some(head.to_string()), ..Default::default() };
    let (heading, mut options) = match spec {
        DiffSpec::Uncommitted => {
            // An unborn HEAD has no tree: everything tracked is new against the empty one.
            let base = repo.head_sha().map_err(err)?.unwrap_or_else(|| EMPTY_TREE.into());
            let options = DiffOptions { base: Some(base), ..Default::default() };
            ("Uncommitted changes (HEAD → working tree)".to_string(), options)
        }
        DiffSpec::Staged => {
            ("Staged changes (HEAD → index)".to_string(), DiffOptions { cached: true, ..Default::default() })
        }
        DiffSpec::Unstaged => ("Unstaged changes (index → working tree)".to_string(), DiffOptions::default()),
        DiffSpec::Since(base) => {
            let from = merge_base(base, "HEAD")?;
            (format!("Changes on HEAD since `{base}` (merge base `{}`)", short(&from)), two(from, "HEAD"))
        }
        DiffSpec::Range(a, b) => (format!("Diff: `{a}` → `{b}`"), two(a.clone(), b)),
        DiffSpec::MergeBase(a, b) => {
            let from = merge_base(a, b)?;
            (format!("Changes on `{b}` since `{a}` (merge base `{}`)", short(&from)), two(from, b))
        }
    };
    options.files = paths.to_vec();
    options.max_input_bytes = Some(MAX_DIFF_INPUT_BYTES);
    options.skip_large_files = true;
    let mut out = format!("# {heading}\n\n");
    match repo.numstat(&options) {
        Ok(stats) if stats.is_empty() => {
            out.push_str("No changes.");
            return Ok(out);
        }
        Ok(stats) => {
            let added: u64 = stats.iter().filter_map(|s| s.added).map(u64::from).sum();
            let removed: u64 = stats.iter().filter_map(|s| s.removed).map(u64::from).sum();
            let _ = writeln!(out, "Files changed: {} (+{added} -{removed})\n", stats.len());
            for s in stats {
                let counts = match (s.skipped, s.added, s.removed) {
                    (true, ..) => "skipped: too large to diff".to_string(),
                    (_, None, None) => "binary".to_string(),
                    (_, a, r) => format!("+{} -{}", a.unwrap_or(0), r.unwrap_or(0)),
                };
                let _ = writeln!(out, "- `{}` ({counts})", s.path);
            }
        }
        Err(Error::OutputTooLarge { .. }) => out.push_str("[Stats unavailable: the diff exceeds the limits.]\n"),
        Err(e) => return Err(e.to_string()),
    }
    if stat_only {
        return Ok(out);
    }
    options.max_bytes = Some(MAX_PATCH_BYTES);
    let patch = match repo.diff_text(&options) {
        Ok(patch) => patch,
        Err(Error::OutputTooLarge { .. }) => {
            out.push_str("\n[Patch exceeds 64 MiB; stats only. Narrow it with `?path=`.]");
            return Ok(out);
        }
        Err(e) => return Err(e.to_string()),
    };
    if patch.len() <= INLINE_PATCH_BYTES {
        let _ = write!(out, "\n## Patch\n```diff\n{}\n```", patch.trim_end());
        return Ok(out);
    }
    let (kb, lines) = (patch.len() / 1024, patch.lines().count());
    match spill::save(&patch, cwd, alloc) {
        Some(n) => {
            let _ = write!(
                out,
                "\n## Patch\nFull patch ({kb} KB, {lines} lines) saved to `artifact://{n}`. Narrow it with `?path=`."
            );
        }
        None => {
            let _ = write!(out, "\n[Patch ({kb} KB) could not be saved; stats only. Narrow it with `?path=`.]");
        }
    }
    Ok(out)
}

#[cfg(test)]
#[path = "git_tests.rs"]
mod tests;
