use super::Tools;
use crate::walk::{block_on_walk, walk_options};
use mu_base::tool::ToolOutput;
use omp_xfs::glob::{GlobError, GlobOptions, glob};
use omp_xfs::{FileType, Fs};
use serde::Deserialize;

#[derive(Deserialize)]
pub struct Args {
    pattern: String,
    path: Option<String>,
}

impl Args {
    pub(super) fn paths(&self) -> Vec<String> {
        vec![self.path.clone().unwrap_or_else(|| ".".into())]
    }
}

const MAX: usize = 200;

impl Tools {
    pub async fn glob(&self, a: Args) -> ToolOutput {
        let (root, prefix) = match self.search_root(a.path.as_deref()) {
            Ok(r) => r,
            Err(e) => return ToolOutput::err(e),
        };
        let cwd = self.cwd.clone();
        tokio::task::spawn_blocking(move || glob_blocking(&cwd, root, prefix, a))
            .await
            .unwrap_or_else(|e| ToolOutput::err(format!("glob failed: {e}")))
    }
}

fn glob_blocking(cwd: &std::path::Path, root: std::path::PathBuf, prefix: Option<String>, a: Args) -> ToolOutput {
    // Non-recursive: the pattern applies to the root-relative path as written (`*.rs` is top level only).
    let (pattern, exclude) = split_exclusions(&root, a.pattern);
    let opts = GlobOptions {
        pattern,
        exclude,
        file_type: Some(FileType::File),
        sort_by_mtime: true,
        include_node_modules: Some(true),
        walk: walk_options(),
        ..Default::default()
    };
    let v = match block_on_walk(glob(&Fs::native(), &root, &opts)) {
        Ok(v) => v,
        Err(GlobError::Pattern(e)) => return ToolOutput::err(format!("Invalid pattern: {e}")),
        Err(GlobError::Walk(e)) => return ToolOutput::err(format!("Walk failed: {e}")),
    };
    if v.is_empty() {
        return search_result("No files found matching pattern".into());
    }
    let extra = v.len().saturating_sub(MAX);
    let mut lines: Vec<String> =
        v.into_iter().take(MAX).map(|e| super::uri::shown(cwd, &root, prefix.as_deref(), &root.join(e.path))).collect();
    if extra > 0 {
        lines.push(format!("… {extra} more"));
    }
    search_result(lines.join("\n"))
}

/// Splits the `;`-separated `!glob` exclusions off `pattern`; only exclusions means every file.
/// A part naming an existing entry under `root` is a pattern, not an exclusion.
fn split_exclusions(root: &std::path::Path, pattern: String) -> (String, Vec<String>) {
    let (mut include, mut exclude) = (Vec::new(), Vec::new());
    for part in pattern.split(';').map(str::trim).filter(|p| !p.is_empty()) {
        match part.strip_prefix('!') {
            Some(glob) if root.join(part).symlink_metadata().is_err() => {
                // `./x` is anchored to the root, which the walker spells `/x`.
                exclude.push(glob.strip_prefix('.').filter(|g| g.starts_with('/')).unwrap_or(glob).to_string())
            }
            _ => include.push(part),
        }
    }
    if exclude.is_empty() {
        return (pattern, exclude);
    }
    let include = if include.is_empty() { "**/*".into() } else { include.join(";") };
    (include, exclude)
}

/// The result text, with how many rows it lists recorded for the UI.
fn search_result(text: String) -> ToolOutput {
    let n = text.lines().count();
    let mut out = ToolOutput::ok(text);
    out.meta = Some(mu_base::tool::ToolMeta::Search(mu_base::tool::SearchMeta { what: "files".into(), n }));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "current_thread")]
    async fn a_root_inside_a_hidden_directory_is_still_globbed() {
        let d = std::env::temp_dir().join(format!("mu-walk-{}", uuid::Uuid::new_v4())).join(".hid/docs");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("a.md"), "x\n").unwrap();
        let t = Tools::for_test();
        let o = t.glob(Args { pattern: "*.md".into(), path: Some(d.display().to_string()) }).await;
        assert!(o.text.ends_with("a.md"), "{}", o.text);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn pattern_is_root_relative_and_newest_first() {
        let d = super::super::grep::tests::tree();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::File::options().write(true).open(d.join("a.rs")).unwrap().set_modified(old).unwrap();
        let mut t = Tools::for_test();
        t.cwd = d.clone();
        let o = t.glob(Args { pattern: "*.rs".into(), path: None }).await;
        assert_eq!(o.text, "big.rs\na.rs");
        let o = t.glob(Args { pattern: "**/b.rs".into(), path: None }).await;
        assert_eq!(o.text, "sub/b.rs");
        let o = t.glob(Args { pattern: "**/*.rs".into(), path: None }).await;
        assert_eq!(o.text.lines().last(), Some("a.rs"), "{}", o.text);
        assert!(!o.text.contains("gen.rs") && !o.text.contains("c.rs"), "{}", o.text);
        let o = t.glob(Args { pattern: "[".into(), path: None }).await;
        assert!(o.is_error && o.text.starts_with("Invalid pattern"), "{}", o.text);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn bang_entries_exclude_files_and_directories() {
        let d = std::env::temp_dir().join(format!("mu-walk-{}", uuid::Uuid::new_v4()));
        for f in ["a.rs", "a_test.rs", "gen/c.rs", "src/b.rs", "src/b_test.rs", "src/gen/d.rs", "!keep.rs"] {
            std::fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
            std::fs::write(d.join(f), "x\n").unwrap();
        }
        let mut t = Tools::for_test();
        t.cwd = d.clone();
        let t = &t;
        let found = |pattern: &str| {
            let args = Args { pattern: pattern.into(), path: None };
            async move {
                let o = t.glob(args).await;
                assert!(!o.is_error, "{}", o.text);
                let mut lines: Vec<String> = o.text.lines().map(String::from).collect();
                lines.sort();
                lines
            }
        };
        // Without `/` at any depth; a directory goes with everything in it.
        assert_eq!(found("**/*.rs;!*_test.rs;!gen").await, ["!keep.rs", "a.rs", "src/b.rs"]);
        // `/` and `./` anchor to the searched directory.
        for anchored in ["**/*.rs;!/gen/", "**/*.rs;!./gen"] {
            let got = found(anchored).await;
            assert!(!got.contains(&"gen/c.rs".into()) && got.contains(&"src/gen/d.rs".into()), "{got:?}");
        }
        assert_eq!(found("!*_test.rs; !src").await, ["!keep.rs", "a.rs", "gen/c.rs"]);
        // An existing file whose name starts with `!` is globbed, not read as an exclusion.
        assert_eq!(found("!keep.rs").await, ["!keep.rs"]);
        let o = t.glob(Args { pattern: "*.rs;![".into(), path: None }).await;
        assert!(o.is_error && o.text.starts_with("Invalid pattern"), "{}", o.text);
    }
}
