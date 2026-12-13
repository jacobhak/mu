#[cfg(feature = "shots")]
use gpui::prelude::*;
#[cfg(feature = "shots")]
use gpui::{AnyElement, App, Window};

use super::*;
use crate::pr_panel::tests_kit as kit;

pub(crate) fn detail() -> PrDetail {
    let mut detail = kit::open();
    detail.viewer_is_author = false;
    detail.pending_review = None;
    detail.id = "PR_214".into();
    detail.changed_files = 4;
    detail.summary.title = "Keep queued messages until the transport acknowledges them".into();
    detail.last_review_commit = Some("review-commit".into());
    detail.threads[0].path = "src/outbox.rs".into();
    detail.threads[0].side = DiffSide::Right;
    detail.threads[0].line = Some(89);
    detail.threads[0].original_line = Some(89);
    detail.threads[0].comments[0].body = "Could the ACK race the reconnect?".into();
    detail.threads[0].comments[1].body = "The receiver deduplicates by message ID.".into();
    detail.threads[1].path = "src/outbox.rs".into();
    detail.threads[1].side = DiffSide::Left;
    detail.threads[1].original_line = Some(88);
    detail
}

pub(super) fn files() -> PrFiles {
    let added = "@@ -0,0 +1 @@\n+# Keep messages until ACK";
    let patch = "@@ -87,4 +87,6 @@ fn drain_outbox()\n while let Some(msg) = outbox.front() {\n-    transport.send(outbox.pop().unwrap())?;\n+    transport.send(msg.clone()).await?;\n+    outbox.ack(msg.id);\n }\n+self.flush_checkpoint()?;\n Ok(())";
    let files = [
        ("docs/reconnect.md", added, 1, 0),
        ("src/transport.rs", "@@ -51 +51 @@\n-transport.flush();\n+transport.flush().await?;", 1, 1),
        ("src/outbox.rs", patch, 3, 1),
        ("tests/replay.rs", "@@ -18 +18,2 @@ fn reconnect()\n    reconnect();\n+   assert!(outbox.is_empty());", 1, 0),
    ]
    .into_iter()
    .map(|(filename, patch, additions, deletions)| PrFile {
        filename: filename.into(),
        previous_filename: None,
        additions,
        deletions,
        patch: Some(patch.into()),
        blob_url: format!("https://github.com/acme/mu/blob/main/{filename}"),
    })
    .collect();
    PrFiles { files, truncated: false }
}

pub(super) fn tile(theme: Theme, cx: &mut Context<PrDiff>) -> PrDiff {
    let mut tile = PrDiff::empty(Arc::new(PrService::disabled()), kit::repo(), detail(), theme, cx);
    tile.install_files(files());
    tile.viewed = Some(HashMap::from([
        ("docs/reconnect.md".into(), ViewedState::Viewed),
        ("src/transport.rs".into(), ViewedState::Viewed),
    ]));
    tile.choose_file(Some(2));
    tile.jump_thread(true);
    tile.jump_thread(true);
    tile
}

#[cfg(feature = "shots")]
pub(crate) fn sample(t: &Theme, _: &mut Window, cx: &mut App) -> AnyElement {
    cx.new(|cx| tile(t.clone(), cx)).into_any_element()
}

#[cfg(feature = "shots")]
pub(crate) fn sample_review(t: &Theme, window: &mut Window, cx: &mut App) -> AnyElement {
    use mu_front::composer::Field;
    use mu_github::{PendingComment, PendingReview, ReviewEvent, ReviewLine};

    let t = t.clone();
    let view = window.use_keyed_state("scene-write-review", cx, move |window, cx| {
        let mut tile = tile(t, cx);
        tile.detail.pending_review = Some(PendingReview {
            id: "pending-review".into(),
            comments: vec![PendingComment {
                id: "pending-reconnect".into(),
                anchor: ReviewLine { path: "src/outbox.rs".into(), line: 88, side: DiffSide::Right, start: None },
                body: "Could we add a retry test here?".into(),
            }],
        });
        tile.rebuild_patch();
        tile.open_draft(write::DraftKind::Submit(ReviewEvent::RequestChanges), window, cx).expect("review editor");
        tile.focus.focus(window, cx);
        if let Some(draft) = &mut tile.draft {
            draft.body.with_field(window, cx, |field| {
                field.set("Please cover the disconnect-between-send-and-ACK case.");
            });
        }
        tile
    });
    gpui::div().size_full().child(view).into_any_element()
}
