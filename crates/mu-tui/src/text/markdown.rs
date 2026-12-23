//! Markdown to styled transcript lines in the active theme (mu-front lays them out).

pub use mu_front::text::markdown::{code_blocks, links};

use crate::text::highlight::syntax;
use crate::text::line::{Line, to_lines};
use crate::theme::{self, Role};
use mu_front::layout::LayoutCx;
use mu_front::style::Attrs;

/// Renders `md` wrapped to `width` columns. Never ends with a blank line.
pub fn render(md: &str, width: usize) -> Vec<Line> {
    to_lines(&mu_front::text::markdown::render(md, &LayoutCx::new(width, syntax())), theme::get())
}

/// `text` word-wrapped to `width` columns in one style.
pub fn words(text: &str, fg: Option<Role>, attrs: Attrs, width: usize) -> Vec<Line> {
    to_lines(&mu_front::text::markdown::words(text, fg, attrs, width), theme::get())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::line::{line_text, line_width, to_ansi_with};
    use mu_front::github::{RefInfo, RefKey, RefKind, RefSource, RefState, Repo};
    use mu_front::text::markdown::Markdown;
    use std::path::PathBuf;

    const SHA: &str = "abcdef1234567890abcdef1234567890abcdef12";
    const PATCH: &str = "@@ -42 +42 @@\n-    retry_immediately();\n+    wait_for_backoff();\n";
    const REVIEW: &str = concat!(
        "The retry loop now honors the server's backoff.\n\n",
        "> [!WARNING]\n> Check `src/retry.rs:42` before applying this change.\n\n",
        "```diff src/retry.rs\n@@ -42 +42 @@\n-    retry_immediately();\n+    wait_for_backoff();\n```\n\n",
        "Introduced by `abcdef1234567890abcdef1234567890abcdef12`.\n",
    );

    struct Session(PathBuf);

    impl RefSource for Session {
        fn session_repo(&self) -> Option<Repo> {
            Some(Repo::github("acme", "mu"))
        }
        fn known_repos(&self) -> Vec<Repo> {
            vec![]
        }
        fn dir(&self) -> Option<PathBuf> {
            Some(self.0.clone())
        }
        fn lookup(&self, key: &RefKey) -> RefState {
            if matches!(key, RefKey::Sha { sha, .. } if sha == SHA) {
                RefState::Resolved(RefInfo {
                    kind: RefKind::Commit,
                    title: "Respect retry backoff".into(),
                    url: format!("https://github.com/acme/mu/commit/{SHA}"),
                })
            } else {
                RefState::Missing
            }
        }
    }

    #[test]
    fn patch_review_reply_keeps_locations_and_commits_clickable_at_narrow_width() {
        let dir = mu_testutil::tmp();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/retry.rs"), "wait_for_backoff();\n").unwrap();
        let session = Session(dir.path().into());
        let md = Markdown::new(REVIEW);
        let file = format!("file://{}/src/retry.rs", dir.path().display());
        let commit = format!("https://github.com/acme/mu/commit/{SHA}");
        for width in [72, 32] {
            let rows = to_lines(&md.render(&LayoutCx::new(width, syntax()).refs(Some(&session)), true), theme::get());
            assert!(rows.iter().all(|row| line_width(row) <= width));
            let text = rows.iter().map(line_text).collect::<Vec<_>>().join("\n");
            for show in ["▏ Warning", "▤\u{a0}src/retry.rs:42", "```diff src/retry.rs", "◇\u{a0}abcdef1"] {
                assert!(text.contains(show), "{show:?} missing in {text:?}");
            }
            for url in [&file, &commit] {
                let clickable =
                    rows.iter().find(|row| row.iter().any(|s| s.link.as_deref() == Some(url.as_str()))).unwrap();
                let ansi = to_ansi_with(clickable, true);
                assert!(ansi.contains(&format!("\x1b]8;;{url}\x1b\\")), "{ansi:?}");
                assert_eq!(ansi.matches("\x1b]8;;\x1b\\").count(), 1);
                assert!(!to_ansi_with(clickable, false).contains("\x1b]8;;"));
            }
        }
        assert_eq!(code_blocks(REVIEW), [("diff".to_string(), PATCH.to_string())]);
    }
}
