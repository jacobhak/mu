//! What the desktop app's review and files views read: the working tree's changes against the branch's base, and an
//! outline of the working directory.

use super::local::{Local, Registry};
use super::{Answer, pending};
use std::path::Path;
use std::process::Command;
use std::rc::Rc;

pub use mu_front::host::review::{
    Changes, DiffArgs, FILES_OUTLINE, FileChange, MAX_DIFF_LINES, MAX_FILES, MAX_OUTLINE, OutlineArgs, OutlineLine,
    REVIEW_DIFF,
};

pub(super) fn register(r: &mut Registry) {
    r.add(REVIEW_DIFF, review_diff);
    r.add(FILES_OUTLINE, files_outline);
}

fn review_diff(_: &Rc<Local>, args: serde_json::Value) -> Answer {
    pending(args, |a: DiffArgs| async move {
        tokio::task::spawn_blocking(move || changes(&a.cwd))
            .await
            .map_err(|e| format!("cannot read the changes: {e}"))?
    })
}

fn files_outline(_: &Rc<Local>, args: serde_json::Value) -> Answer {
    pending(args, |a: OutlineArgs| async move {
        tokio::task::spawn_blocking(move || outline(&a.cwd, a.depth))
            .await
            .map_err(|e| format!("cannot list the directory: {e}"))
    })
}

fn git(cwd: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git").arg("-C").arg(cwd).args(args).output().map_err(|e| format!("cannot run git: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// The base the branch is compared with: the merge base with the first of the usual trunks that exists, unless
/// HEAD is already there.
fn base(cwd: &Path) -> Option<(String, String)> {
    let head = git(cwd, &["rev-parse", "HEAD"]).ok()?.trim().to_string();
    for trunk in ["origin/main", "origin/master", "main", "master"] {
        let Ok(mb) = git(cwd, &["merge-base", "HEAD", trunk]) else { continue };
        let mb = mb.trim().to_string();
        if mb != head {
            return Some((mb, format!("Branch since {}", trunk.trim_start_matches("origin/"))));
        }
        break;
    }
    Some((head, "Uncommitted changes".into()))
}

fn changes(cwd: &Path) -> Result<Changes, String> {
    git(cwd, &["rev-parse", "--is-inside-work-tree"]).map_err(|_| "not a git repository".to_string())?;
    let Some((base, scope)) = base(cwd) else {
        // A repository with no commit yet: everything staged or not is new.
        return Ok(Changes { scope: "No commits yet".into(), ..Default::default() });
    };
    let diff = git(cwd, &["diff", "--no-color", "--no-ext-diff", &base])?;
    let mut files = parts(&diff);
    let omitted = files.len().saturating_sub(MAX_FILES);
    files.truncate(MAX_FILES);
    Ok(Changes { scope, files, omitted })
}

/// A unified diff split by file, with each file's counts.
fn parts(diff: &str) -> Vec<FileChange> {
    let mut out: Vec<FileChange> = Vec::new();
    let mut lines = 0usize;
    for l in diff.lines() {
        if let Some(rest) = l.strip_prefix("diff --git ") {
            // `a/path b/path`: the new name is what follows ` b/`.
            let path = rest.rsplit_once(" b/").map_or(rest, |(_, p)| p).to_string();
            out.push(FileChange { path, plus: 0, minus: 0, diff: String::new() });
            lines = 0;
            continue;
        }
        let Some(f) = out.last_mut() else { continue };
        if l.starts_with("+++") || l.starts_with("---") || l.starts_with("index ") {
            continue;
        }
        if l.starts_with('+') {
            f.plus += 1;
        } else if l.starts_with('-') {
            f.minus += 1;
        }
        lines += 1;
        if lines <= MAX_DIFF_LINES {
            f.diff.push_str(l);
            f.diff.push('\n');
        }
    }
    out
}

/// Folders first, then files, each sorted by name; hidden entries and the usual build output stay out.
fn outline(cwd: &Path, depth: usize) -> Vec<OutlineLine> {
    const SKIP: [&str; 4] = ["target", "node_modules", "dist", "build"];
    fn walk(dir: &Path, level: usize, depth: usize, out: &mut Vec<OutlineLine>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        let mut entries: Vec<(String, bool)> = rd
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let dir = e.path().is_dir();
                (!name.starts_with('.') && !(dir && SKIP.contains(&name.as_str()))).then_some((name, dir))
            })
            .collect();
        entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
        for (name, is_dir) in entries {
            if out.len() >= MAX_OUTLINE {
                return;
            }
            out.push(OutlineLine { name: name.clone(), depth: level, dir: is_dir });
            if is_dir && level + 1 < depth {
                walk(&dir.join(&name), level + 1, depth, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(cwd, 0, depth.max(1), &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_diff_is_split_by_file_with_counts() {
        let diff = "diff --git a/src/a.rs b/src/a.rs\nindex 1..2 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,2 +1,2 @@\n-old\n+new\n same\ndiff --git a/b.txt b/b.txt\nnew file mode 100644\n--- /dev/null\n+++ b/b.txt\n@@ -0,0 +1 @@\n+hi\n";
        let files = parts(diff);
        assert_eq!(files.len(), 2);
        assert_eq!((files[0].path.as_str(), files[0].plus, files[0].minus), ("src/a.rs", 1, 1));
        assert!(files[0].diff.starts_with("@@ -1,2 +1,2 @@\n-old\n+new\n same"));
        assert_eq!((files[1].path.as_str(), files[1].plus, files[1].minus), ("b.txt", 1, 0));
    }

    #[test]
    fn an_outline_lists_folders_first_and_skips_hidden_and_build_output() {
        let root = std::env::temp_dir().join(format!("mu-outline-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["src/inner", "target", ".git", "docs"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::write(root.join("README.md"), "").unwrap();
        std::fs::write(root.join("src/lib.rs"), "").unwrap();
        let got: Vec<(String, usize, bool)> = outline(&root, 2).into_iter().map(|l| (l.name, l.depth, l.dir)).collect();
        let want =
            [("docs", 0, true), ("src", 0, true), ("inner", 1, true), ("lib.rs", 1, false), ("README.md", 0, false)];
        assert_eq!(got, want.map(|(n, d, k)| (n.to_string(), d, k)));
        let _ = std::fs::remove_dir_all(&root);
    }
}
