//! Scenes of the markdown area (`mu-gui --shots`): prose and thinking as the agent's view holds them, and diffs.
use super::Scene;
use super::fixtures;
use crate::theme::{Theme, metrics};
use crate::views::diff;
use crate::views::markdown::{self, Style};
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, App, Window, div};
use mu_base::events::AgentEvent;
use mu_front::block::Block;
use mu_front::github::{PrService, RefInfo, RefKey, RefKind, RefState, Repo};
use mu_front::text::markdown::Markdown;
use std::path::PathBuf;
use std::rc::Rc;

pub fn scenes() -> Vec<Scene> {
    vec![
        Scene { area: "Markdown", name: "prose", width: 760.0, height: 980.0, light: true, build: prose_wide },
        Scene {
            area: "Markdown",
            name: "prose, narrow",
            width: 300.0,
            height: 1400.0,
            light: false,
            build: prose_narrow,
        },
        Scene { area: "Markdown", name: "thinking", width: 560.0, height: 240.0, light: false, build: thinking },
        Scene {
            area: "Markdown",
            name: "diff, edit folded",
            width: 760.0,
            height: 640.0,
            light: false,
            build: diff_folded,
        },
        Scene {
            area: "Markdown",
            name: "diff, edit expanded",
            width: 760.0,
            height: 1100.0,
            light: false,
            build: diff_expanded,
        },
        Scene { area: "Markdown", name: "diff, new file", width: 760.0, height: 200.0, light: false, build: diff_new },
    ]
}

/// The prose blocks the agent's view holds for `src`, each with whether its links are clickable. A reply is
/// several blocks where its top-level nodes end, and the transcript draws each one.
fn prose_blocks(src: &str) -> Vec<(Markdown, bool)> {
    let v = fixtures::view([AgentEvent::Text(src.into()), AgentEvent::BlockEnd]);
    v.entries()
        .iter()
        .filter_map(|e| match &e.block {
            Block::Prose { md, linked } => Some((md.clone(), *linked)),
            _ => None,
        })
        .collect()
}

fn thinking_block(src: &str) -> Markdown {
    let v = fixtures::view([AgentEvent::Thinking(src.into()), AgentEvent::BlockEnd]);
    match &v.entries().first().expect("the thinking is a block").block {
        Block::Thinking { md, .. } => md.clone(),
        other => panic!("expected thinking, got {other:?}"),
    }
}

fn prose_scene(t: &Theme, src: &str) -> AnyElement {
    let service = PrService::fixed();
    let repo = Repo::github("acme", "mu");
    let dir = PathBuf::from("/workspace/mu");
    let sha = "a120c6df2b61c8e32bd259159a52ba4abec9b365";
    service.set_ref(
        RefKey::sha(dir.clone(), &repo, sha),
        RefState::Resolved(RefInfo {
            kind: RefKind::Commit,
            title: "Keep the reconnecting client".into(),
            url: format!("https://github.com/acme/mu/commit/{sha}"),
        }),
    );
    let refs = markdown::Refs::new(service.scope(Some(repo), Some(dir)));
    let open_file: markdown::OpenFile = Rc::new(|_, _, _, _| {});
    let blocks = prose_blocks(src)
        .iter()
        .map(|(md, linked)| {
            markdown::view_reply(
                t,
                md,
                Style { linked: *linked, muted: false, refs: Some(refs.clone()) },
                None,
                None,
                Some(open_file.clone()),
            )
        })
        .collect::<Vec<_>>();
    div().p(pt(metrics::PAD)).flex().flex_col().gap(pt(metrics::STACK)).children(blocks).into_any_element()
}

fn prose_wide(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    prose_scene(t, PROSE)
}

fn prose_narrow(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    prose_scene(t, PROSE)
}

fn thinking(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let md = thinking_block(THINKING);
    let style = Style { linked: false, muted: true, refs: None };
    div().p(pt(metrics::PAD)).child(markdown::view(t, &md, style)).into_any_element()
}

fn diff_folded(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    div().p(pt(metrics::PAD)).child(diff::view(t, "scene-diff".into(), SERVE, "rust", EDIT, false)).into_any_element()
}

fn diff_expanded(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    div().p(pt(metrics::PAD)).child(diff::view(t, "scene-diff".into(), SERVE, "rust", EDIT, true)).into_any_element()
}

fn diff_new(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    div()
        .p(pt(metrics::PAD))
        .child(diff::view(t, "scene-diff".into(), "src/run/takeover.rs", "rust", NEW_FILE, true))
        .into_any_element()
}

const SERVE: &str = "src/run/serve.rs";

const PROSE: &str = r#"
# Attach reconnect

The reconnect flag is read in `src/run/serve.rs:370`. A hello with the same client id should *take over* without `Busy`. See a120c6df2b61c8e32bd259159a52ba4abec9b365 and the [remote contracts](https://example.com/remote).

## Plan

1. Compare the client id in `join()`.
2. Show the takeover in the transcript.
   - a nested bullet, with ~~the old wording~~ the new one
3. Test it with two connections.

- [x] Compare the client id in join()
- [ ] Document the rule in remote-contracts.md

> Only the **client id** decides. The `take` flag is for a different client, so it stays.

> [!WARNING]
> A different client still gets **Busy** unless it asks to take over.

---

```mermaid
flowchart LR
  Client[Desktop App] -->|hello| Serve[mu agent]
  Serve -->|take over| Session[Active Turn]
```

| Case | Before | After |
|-----|:------:|------:|
| same client id | `Busy` | takes over |
| different client | `Busy` | `Busy` |

```rust
enum Pushed {
    SignIn { url: String, code: Option<String> },
}
```

```diff
--- a/src/run/serve.rs
+++ b/src/run/serve.rs
@@ -370,3 +370,3 @@
-    if hello.take {
+    if hello.take || same_client {
         self.take_over(hello);
     }
```

![diagram](images/flow.png)

Line one ends with a hard break\
and line two follows it. A long unbroken run of words wraps at the width of the tile, the way a reply in the transcript does when the window is narrow or wide.
"#;

const THINKING: &str = r#"
The reconnect flag is sent but serve.rs never reads it, so the fix belongs in `join()`.

I'll make a hello with the same client id take over, and test it with two connections. Check whether `take()` also clears the old client's pending requests:

- the pending requests
- the subscriptions
"#;

/// Two hunks: an edit with a partly changed line and a new line, then a test block long enough to pass the
/// terminal's cut-off, so the folded card shows "N more lines".
const EDIT: &str = r#"--- a/src/run/serve.rs
+++ b/src/run/serve.rs
@@ -370,9 +370,10 @@ impl Serve {
     if let Some(old) = &self.client {
-        if old.who == hello.client && !hello.client.is_empty() {
+        if old.who == hello.client || hello.take {
             self.take_over(hello);
             return Ok(());
         }
         if !hello.take {
             return Err(Busy);
         }
+        log::info!("takeover of {}", old.who);
     }
     self.client = Some(hello.into());
@@ -402,4 +403,44 @@ impl Serve {
     fn join(&mut self, hello: Hello) -> Result<(), Busy> {
+    #[test]
+    fn attach_takes_over_the_same_client() {
+        let first = connect("laptop");
+        let second = connect("laptop");
+        assert!(second.is_ok(), "same client id takes over");
+        assert_eq!(first.state(), State::Closed);
+    }
+
+    #[test]
+    fn attach_busy_for_another_client() {
+        let first = connect("laptop");
+        let second = connect("phone");
+        assert_eq!(second.unwrap_err(), Busy);
+        assert_eq!(first.state(), State::Open);
+    }
+
+    #[test]
+    fn attach_takes_over_after_a_drop() {
+        let first = connect("laptop");
+        drop(first);
+        let second = connect("laptop");
+        assert!(second.is_ok());
+    }
+
+    #[test]
+    fn attach_keeps_the_transcript() {
+        let first = connect("laptop");
+        let history = first.history();
+        let second = connect("laptop");
+        assert_eq!(second.history(), history);
+    }
+
+    #[test]
+    fn attach_rejects_an_empty_client_id() {
+        let first = connect("");
+        assert!(first.is_err());
+    }
+
+    #[test]
+    fn attach_reports_the_takeover() {
+        let first = connect("laptop");
+        let second = connect("laptop");
+        assert!(first.notified_of_takeover());
+        assert!(second.is_ok());
+    }
+
+    #[test]
+    fn attach_drops_stale_requests() {
+        let first = connect("laptop");
+        first.request("pending");
+        let second = connect("laptop");
+        assert_eq!(second.pending(), 0);
+    }
     fn join_inner(&mut self, hello: Hello) -> Result<(), Busy> {
         let same = self.client.as_ref().is_some_and(|c| c.who == hello.client);
         if same && !hello.take {
             log::debug!("reconnect with the same client id");
         }
         self.join_locked(hello)
     }
"#;

const NEW_FILE: &str = r#"--- /dev/null
+++ b/src/run/takeover.rs
@@ -0,0 +1,6 @@
+//! A second client with the same id takes the session over.
+
+pub fn takes_over(old: &str, new: &str) -> bool {
+    old == new && !new.is_empty()
+}
+"#;
