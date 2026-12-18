use super::*;
use crate::e2e::poll;
use gpui::prelude::*;
use gpui::{TestAppContext, VisualTestContext, div};
use mu_github::fake::{Fake, Resp};
use mu_github::{Client, Token};
use serde_json::json;
use std::time::Duration;

fn run(tile: &Entity<PrDiff>, cx: &mut VisualTestContext, action: Action) {
    tile.update_in(cx, |tile, window, cx| tile.action(action, window, cx));
}

#[test]
fn exact_sides_and_original_coordinates_select_different_rows() {
    let detail = sample::detail();
    let files = sample::files();
    let patch = Patch::new(&files.files[2], &detail.threads, false, None, &HashMap::new(), false, false);
    let current = patch.threads.iter().find(|(_, i)| *i == 0).unwrap().0;
    let outdated = patch.threads.iter().find(|(_, i)| *i == 1).unwrap().0;
    let rows = patch.rows.unwrap();
    assert_eq!(rows.address(current), Some(Address { left: None, right: Some(89) }));
    assert_eq!(rows.address(outdated), Some(Address { left: Some(88), right: None }));
    assert_eq!(rows.address(1), Some(Address { left: Some(87), right: Some(87) }));
}

#[test]
fn a_large_patch_keeps_whole_utf8_lines_and_is_loaded_explicitly() {
    assert_eq!(patch_prefix("a\nℤ\nz", 3, 4), "a\n");
    let mut file = sample::files().files.remove(0);
    file.patch =
        Some(format!("@@ -0,0 +1,{} @@\n{}", limits::PR_DIFF_MAX_LINES, "+line\n".repeat(limits::PR_DIFF_MAX_LINES)));
    let preview = Patch::new(&file, &[], false, None, &HashMap::new(), false, false);
    assert!(preview.large);
    assert_eq!(preview.row_count(), limits::PR_DIFF_PREVIEW_LINES);
    let expanded = Patch::new(&file, &[], true, None, &HashMap::new(), false, false);
    assert!(expanded.limited);
    assert_eq!(expanded.row_count(), limits::PR_DIFF_MAX_LINES);
}

#[gpui::test]
fn repeated_window_redraws_do_not_rebuild_the_diff_pane_and_line_moves_keep_its_rows(cx: &mut TestAppContext) {
    struct Host(Entity<PrDiff>);
    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }
    cx.update(gpui_component::init);
    let (host, vcx) = cx.add_window_view(|_, cx| Host(cx.new(|cx| sample::tile(Theme::build(0), cx))));
    let tile = host.read_with(vcx, |host, _| host.0.clone());
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let before = crate::pane::draws("pr-diff");
    assert!(before > 0);
    for _ in 0..3 {
        host.update(vcx, |_, cx| cx.notify());
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    }
    assert_eq!(crate::pane::draws("pr-diff"), before);
    let before = tile.read_with(vcx, |tile, _| (tile.line, tile.patch.lines.as_ptr()));
    run(&tile, vcx, Action::PrDiffUp);
    let after = tile.read_with(vcx, |tile, _| (tile.line, tile.patch.lines.as_ptr()));
    assert_ne!(before.0, after.0);
    assert_eq!(before.1, after.1, "moving the cursor must not prepare the patch again");
}

#[gpui::test]
fn viewed_success_advances_and_a_stale_scope_response_cannot_replace_the_patch(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    cx.executor().allow_parking();
    let fake = Fake::spawn(|req| {
        if req.path == "/graphql" {
            let body = req.json();
            if body["query"].as_str().is_some_and(|query| query.contains("markFileAsViewed")) {
                assert_eq!(body["variables"]["path"], "src/transport.rs");
                assert_eq!(body["variables"]["id"], "PR_214");
                return Resp::ok(r#"{"data":{"markFileAsViewed":{"pullRequest":{"id":"PR_214"}}}}"#);
            }
            return Resp::ok(
                r#"{"data":{"repository":{"pullRequest":{"files":{"totalCount":0,"nodes":[],"pageInfo":{"hasNextPage":false}}}}}}"#,
            );
        }
        let files = sample::files()
            .files
            .into_iter()
            .map(|file| {
                json!({
                    "filename": file.filename, "additions": file.additions, "deletions": file.deletions,
                    "patch": file.patch, "blob_url": file.blob_url,
                })
            })
            .collect::<Vec<_>>();
        if req.path.contains("/commits/") {
            Resp::ok(&json!({"files": &files[2..3]}).to_string())
        } else {
            Resp::ok(&json!(files).to_string())
        }
    });
    let client = Client::with_api(Token::new("tok").unwrap(), &fake.url).unwrap();
    cx.update(|cx| assert!(crate::keys::install(cx, &Default::default()).is_empty()));
    let (host, vcx) = cx.add_window_view(move |window, cx| {
        let kind = crate::shell::ViewKind::PrDiff { session: crate::shell::SessionKey(1) };
        let theme = Theme::build(0);
        let diff = cx.new(|cx| {
            PrDiff::new(
                PrService::fixed_with(client),
                crate::pr_panel::tests_kit::repo(),
                sample::detail(),
                theme.clone(),
                cx,
            )
        });
        let mut host =
            crate::tile_views::TileView::new(kind, theme, std::rc::Rc::new(mu_front::keymap::Keymap::defaults()), cx);
        host.set_pr_diff(diff, cx);
        host.focus_view(window, cx);
        host
    });
    let tile = host.read_with(vcx, |host, _| host.pr_diff().unwrap());
    let wait = |vcx: &mut VisualTestContext, what, done: fn(&PrDiff) -> bool| {
        poll(
            vcx,
            |vcx| vcx,
            Duration::from_secs(20),
            what,
            |vcx| tile.read_with(vcx, |tile, _| done(tile)),
            |_| String::new(),
        );
    };
    wait(vcx, "files and viewed state", |tile| tile.viewed_reason().is_none());
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    vcx.simulate_keystrokes("j v");
    wait(vcx, "selection to advance", |tile| tile.file == Some(2) && !tile.writing);
    assert!(tile.read_with(vcx, |tile, _| tile.is_viewed(&tile.files[1])));
    let previous = tile.read_with(vcx, |tile, _| tile.generation);
    vcx.simulate_keystrokes("s");
    wait(vcx, "commit patch", |tile| !tile.loading && tile.files.len() == 1);
    tile.update(vcx, |tile, cx| tile.files_loaded(previous, Ok(sample::files()), cx));
    assert!(tile.read_with(vcx, |tile, _| {
        tile.selected_file().is_some_and(|file| file.filename == "src/outbox.rs") && tile.viewed_reason().is_some()
    }));
}

#[gpui::test]
fn keyboard_range_comment_stays_pending_until_the_review_is_submitted(cx: &mut TestAppContext) {
    use serde_json::Value;
    use std::sync::Mutex;

    cx.update(gpui_component::init);
    cx.executor().allow_parking();
    let state = Mutex::new((Value::Null, false));
    let fake = Fake::spawn(move |req| {
        if req.path.contains("/files?") {
            let files = sample::files()
                .files
                .into_iter()
                .map(|file| {
                    json!({
                        "filename": file.filename, "additions": file.additions, "deletions": file.deletions,
                        "patch": file.patch, "blob_url": file.blob_url,
                    })
                })
                .collect::<Vec<_>>();
            return Resp::ok(&json!(files).to_string());
        }
        assert_eq!(req.path, "/graphql");
        let body = req.json();
        let query = body["query"].as_str().unwrap();
        let input = &body["variables"]["input"];
        let mut state = state.lock().unwrap();
        let (thread, submitted) = &mut *state;
        let data = if query.contains("AddPullRequestReviewInput") {
            assert_eq!(input["pullRequestId"], "PR_214");
            let line = &input["threads"][0];
            assert_eq!(
                line,
                &json!({"path":"src/outbox.rs", "line":89, "side":"RIGHT", "startLine":88,
                "startSide":"RIGHT", "body":"Cover reconnect here"})
            );
            *thread = json!({"id":"thread-1", "line":89, "startLine":88, "diffSide":"RIGHT", "startDiffSide":"RIGHT",
                "path":"src/outbox.rs", "comments":{"nodes":[{"id":"comment-1", "state":"PENDING",
                    "body":line["body"], "pullRequestReview":{"id":"draft"}}]}});
            json!({"addPullRequestReview":{"clientMutationId":null}})
        } else if query.contains("SubmitPullRequestReviewInput") {
            assert_eq!(input, &json!({"pullRequestReviewId":"draft", "event":"APPROVE", "body":"Please add a test"}));
            thread["comments"]["nodes"][0]["state"] = json!("SUBMITTED");
            *submitted = true;
            json!({"submitPullRequestReview":{"clientMutationId":null}})
        } else if query.contains("viewerLatestReview") {
            let latest = (!thread.is_null() && !*submitted).then(|| {
                json!({"id":"draft", "state":"PENDING",
                "comments":{"totalCount":1}})
            });
            let threads = (!thread.is_null()).then(|| thread.clone()).into_iter().collect::<Vec<_>>();
            json!({"repository":{"pullRequest":{"number":214, "state":"OPEN", "id":"PR_214", "headRefOid": sample::detail().summary.head_sha,
                "viewerLatestReview":latest, "reviewThreads":{"nodes":threads}}}})
        } else {
            json!({"repository":{"pullRequest":{"files":{"totalCount":0,"nodes":[],"pageInfo":{"hasNextPage":false}}}}})
        };
        Resp::ok(&json!({"data":data}).to_string())
    });
    let client = Client::with_api(Token::new("tok").unwrap(), &fake.url).unwrap();
    cx.update(|cx| assert!(crate::keys::install(cx, &Default::default()).is_empty()));
    let (host, vcx) = cx.add_window_view(move |window, cx| {
        let kind = crate::shell::ViewKind::PrDiff { session: crate::shell::SessionKey(1) };
        let theme = Theme::build(0);
        let diff = cx.new(|cx| {
            PrDiff::new(
                PrService::fixed_with(client),
                crate::pr_panel::tests_kit::repo(),
                sample::detail(),
                theme.clone(),
                cx,
            )
        });
        let mut host =
            crate::tile_views::TileView::new(kind, theme, std::rc::Rc::new(mu_front::keymap::Keymap::defaults()), cx);
        host.set_pr_diff(diff, cx);
        host.focus_view(window, cx);
        host
    });
    let tile = host.read_with(vcx, |host, _| host.pr_diff().unwrap());
    let wait = |vcx: &mut VisualTestContext, what, done: fn(&PrDiff) -> bool| {
        poll(
            vcx,
            |vcx| vcx,
            Duration::from_secs(20),
            what,
            |vcx| tile.read_with(vcx, |tile, _| done(tile)),
            |_| String::new(),
        );
    };
    let draw = |vcx: &mut VisualTestContext| vcx.update(|window, cx| window.draw(cx).clear(cx));
    wait(vcx, "files to load", |tile| tile.files.len() == 4);
    draw(vcx);
    vcx.simulate_keystrokes("j j enter j j shift-down c");
    draw(vcx);
    vcx.simulate_input("Do not post this");
    vcx.simulate_keystrokes("escape");
    assert!(tile.read_with(vcx, |tile, _| tile.draft.is_none() && tile.pending_comments().is_empty()));
    draw(vcx);
    vcx.simulate_keystrokes("c");
    draw(vcx);
    vcx.simulate_input("Cover reconnect here");
    vcx.simulate_keystrokes("ctrl-enter");
    wait(vcx, "range comment to appear inline as pending", |tile| {
        tile.draft.is_none()
            && tile.pending_comments().first().is_some_and(|c| c.body == "Cover reconnect here")
            && tile.patch.pending.values().any(|rows| rows.contains(&0))
    });
    run(&tile, vcx, Action::PrDiffDeleteComment);
    assert_eq!(vcx.pending_prompt().unwrap().0, "Delete pending comment?");
    vcx.simulate_prompt_answer("Cancel");
    run(&tile, vcx, Action::PrDiffDiscard);
    assert_eq!(vcx.pending_prompt().unwrap().0, "Discard pending review?");
    vcx.simulate_prompt_answer("Cancel");
    draw(vcx);
    vcx.simulate_keystrokes("shift-s");
    draw(vcx);
    vcx.simulate_input("Please add a test");
    vcx.simulate_keystrokes("tab enter ctrl-enter");
    wait(vcx, "submitted comment to replace the pending review", |tile| {
        tile.draft.is_none()
            && tile.detail.pending_review.is_none()
            && tile.detail.threads.iter().any(|t| t.comments.iter().any(|c| c.body == "Cover reconnect here"))
    });
    assert_eq!(
        fake.requests()
            .iter()
            .filter(|req| req.json()["query"].as_str().is_some_and(|q| q.starts_with("mutation")))
            .count(),
        2
    );
}

#[gpui::test]
fn keyboard_cannot_approve_the_viewers_own_pr(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    cx.update(|cx| assert!(crate::keys::install(cx, &Default::default()).is_empty()));
    let (host, vcx) = cx.add_window_view(|window, cx| {
        let kind = crate::shell::ViewKind::PrDiff { session: crate::shell::SessionKey(1) };
        let theme = Theme::build(0);
        let diff = cx.new(|cx| {
            let mut tile = sample::tile(theme.clone(), cx);
            tile.detail.viewer_is_author = true;
            tile
        });
        let mut host =
            crate::tile_views::TileView::new(kind, theme, std::rc::Rc::new(mu_front::keymap::Keymap::defaults()), cx);
        host.set_pr_diff(diff, cx);
        host.focus_view(window, cx);
        host
    });
    let tile = host.read_with(vcx, |host, _| host.pr_diff().unwrap());
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    vcx.simulate_keystrokes("shift-s");
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    vcx.simulate_keystrokes("ctrl-1");
    assert!(tile.read_with(vcx, |tile, _| {
        tile.write_error.as_ref().is_some_and(|note| note.text.contains("your own pull request"))
            && matches!(
                tile.draft.as_ref().map(|d| &d.kind),
                Some(write::DraftKind::Submit(mu_github::ReviewEvent::Comment))
            )
    }));
}
#[gpui::test]
fn a_reverse_range_is_ordered_and_does_not_cross_a_hunk(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let (tile, vcx) = cx.add_window_view(|_, cx| sample::tile(Theme::build(0), cx));
    tile.update(vcx, |tile, _| {
        let file = tile.file.unwrap();
        tile.files[file].patch = Some("@@ -1 +1,2 @@\n a\n+b\n@@ -10 +11 @@\n c".into());
        tile.rebuild_patch();
        let row = tile.patch.lines[1].0;
        tile.select_line(row, None);
        tile.extend_range(true).unwrap();
        assert_eq!(tile.line, Some(row), "a range stops at the hunk break");
        tile.extend_range(false).unwrap();
        let anchor = tile.line_anchor().unwrap();
        assert_eq!((anchor.start, anchor.line, anchor.side), (Some((1, DiffSide::Right)), 2, DiffSide::Right));
    });
}

#[gpui::test]
fn expanding_hunk_gap_fetches_file_once_and_blocks_comments_on_expanded_context(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    cx.executor().allow_parking();
    let detail = sample::detail();
    let head = detail.summary.head_sha.clone();
    let file_body = (1..=30).map(|n| format!("line {n}")).collect::<Vec<_>>().join("\n");
    let contents_hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hits = contents_hits.clone();
    let fake = Fake::spawn(move |req| {
        if req.path.contains("/files?") {
            return Resp::ok(
                &json!([{
                    "filename": "src/a.rs",
                    "additions": 1,
                    "deletions": 0,
                    "patch": "@@ -10,2 +10,3 @@ fn a()\n line 10\n+added\n line 11\n",
                    "blob_url": "https://github.com/acme/widget/blob/head/src/a.rs"
                }])
                .to_string(),
            );
        }
        if req.path.contains(&format!("/contents/src/a.rs?ref={head}")) {
            hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            return Resp::ok(&file_body);
        }
        if req.path == "/graphql" {
            return Resp::ok(
                r#"{"data":{"repository":{"pullRequest":{"files":{"totalCount":0,"nodes":[],"pageInfo":{"hasNextPage":false,"endCursor":null}}}}}}"#,
            );
        }
        Resp::new(404, r#"{"message":"Not Found"}"#)
    });
    let client = Client::with_api(Token::new("t").unwrap(), &fake.url).unwrap();
    let service = PrService::fixed_with(client);
    let (tile, vcx) = cx.add_window_view(|_, cx| {
        PrDiff::new(service, detail.summary.repo.clone(), detail.clone(), Theme::build(0), cx)
    });
    poll(
        vcx,
        |w| w,
        Duration::from_secs(3),
        "files loaded",
        |vcx| tile.read_with(vcx, |t, _| !t.loading && !t.files.is_empty()),
        |_| "files never loaded".into(),
    );

    tile.update(vcx, |tile, cx| {
        tile.area = Area::Patch;
        tile.expand_gap(0, crate::views::diff::ExpandDir::Up, cx);
    });
    poll(
        vcx,
        |w| w,
        Duration::from_secs(3),
        "file contents loaded",
        |vcx| tile.read_with(vcx, |t, _| t.file_loading.is_none() && !t.file_contents.is_empty()),
        |_| "file contents never loaded".into(),
    );
    assert_eq!(contents_hits.load(std::sync::atomic::Ordering::SeqCst), 1);

    tile.update(vcx, |tile, cx| {
        let (ctx_row, hunk_row) = {
            let rows = tile.patch.rows.as_ref().unwrap();
            let ctx = (0..rows.len())
                .find(|&i| rows.address(i) == Some(Address { left: Some(1), right: Some(1) }))
                .expect("expanded context line 1");
            let hunk = (0..rows.len())
                .find(|&i| rows.address(i) == Some(Address { left: None, right: Some(11) }))
                .expect("hunk added line 11");
            (ctx, hunk)
        };
        tile.select_line(ctx_row, None);
        assert_eq!(tile.line_reason(), Some("Line comments are only available on lines in the diff"));

        tile.select_line(hunk_row, None);
        assert_eq!(tile.line_reason(), None);

        tile.expand_gap(1, crate::views::diff::ExpandDir::Down, cx);
        tile.expand_gap(0, crate::views::diff::ExpandDir::All, cx);
        assert!(tile.patch.rows.as_ref().unwrap().gap(0).is_none());
    });
    assert_eq!(contents_hits.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[gpui::test]
fn deep_link_split_find_copy_filter_full_file_and_single_or_file_comments(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let single_posts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let pending_edits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let single_counter = single_posts.clone();
    let edit_counter = pending_edits.clone();
    let fake = Fake::spawn(move |req| {
        if req.method == "GET" && req.path.starts_with("/repos/acme/mu/pulls/214/files") {
            return Resp::ok(
                &serde_json::json!([
                    {
                        "filename": "src/a.rs",
                        "additions": 2,
                        "deletions": 2,
                        "patch": "@@ -1,3 +1,3 @@\n keep\n-  let x = 1;\n+let x = 1;\n-old_name\n+new_name\n",
                        "blob_url": "https://github.com/acme/mu/blob/head/src/a.rs"
                    },
                    {
                        "filename": "docs/big.txt",
                        "additions": 100,
                        "deletions": 0,
                        "patch": null,
                        "blob_url": "https://github.com/acme/mu/blob/head/docs/big.txt"
                    }
                ])
                .to_string(),
            );
        }
        if req.method == "GET" && req.path.starts_with("/repos/acme/mu/contents/docs/big.txt") {
            return Resp::ok("alpha\nbeta\ngamma\n");
        }
        if req.method == "POST" && req.path == "/repos/acme/mu/pulls/214/comments" {
            single_counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            return Resp::ok("{}");
        }
        if req.path == "/graphql" {
            let body = req.json();
            let q = body["query"].as_str().unwrap_or("");
            if q.contains("viewerViewedState") {
                return Resp::ok(
                    &serde_json::json!({
                        "data": {"repository": {"pullRequest": {"files": {
                            "totalCount": 2, "nodes": [], "pageInfo": {"hasNextPage": false, "endCursor": null}
                        }}}}
                    })
                    .to_string(),
                );
            }
            if q.contains("updatePullRequestReviewComment") {
                edit_counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                return Resp::ok(r#"{"data":{"updatePullRequestReviewComment":{"clientMutationId":null}}}"#);
            }
            if q.contains("pullRequest(number:$k)") {
                return Resp::ok(
                    &json!({"data":{"repository":{"pullRequest":{
                        "number": 214,
                        "state": "OPEN",
                        "id": "PR_214",
                        "headRefOid": sample::detail().summary.head_sha,
                        "viewerLatestReview": null,
                        "reviewThreads": {"nodes": []}
                    }}}})
                    .to_string(),
                );
            }
        }
        Resp::new(404, r#"{"message":"Not Found"}"#)
    });
    let mut detail = sample::detail();
    detail.pending_review = Some(mu_github::PendingReview {
        id: "REV_1".into(),
        comments: vec![mu_github::PendingComment {
            id: "PC_1".into(),
            anchor: mu_github::ReviewLine { path: "src/a.rs".into(), line: 3, side: DiffSide::Right, start: None },
            body: "initial".into(),
        }],
    });
    let service = Arc::new(PrService::fixed_with(Client::with_api(Token::new("t").unwrap(), &fake.url).unwrap()));
    let (tile, vcx) = cx.add_window_view(|_, cx| {
        let mut t = PrDiff::new(service, Repo::github("acme", "mu"), detail, Theme::build(0), cx);
        t.focus_target(
            crate::pr_panel::FileTarget { path: "src/a.rs".into(), line: Some(3), side: Some(DiffSide::Right) },
            cx,
        );
        t
    });
    poll(
        vcx,
        |w| w,
        Duration::from_secs(3),
        "files loaded and target focused",
        |vcx| tile.read_with(vcx, |t, _| !t.loading && t.files.len() == 2 && t.area == Area::Patch),
        |_| "files never loaded".into(),
    );

    // Split + ignore whitespace + find + copy + filter + next/prev file
    tile.update_in(vcx, |tile, window, cx| {
        assert_eq!(tile.selected_file().map(|f| f.filename.as_str()), Some("src/a.rs"));
        tile.action(Action::PrDiffSplit, window, cx);
        assert!(tile.split_view);
        tile.action(Action::PrDiffWhitespace, window, cx);
        assert!(tile.ignore_whitespace);
        tile.find_query = "new_name".into();
        tile.recompute_find_matches();
        assert_eq!(tile.find_matches.len(), 1);
        assert!(tile.copy_selected_lines(cx));
        assert!(tile.info_note.is_some());

        // Filter files by directory/name
        tile.filter_query = "docs/".into();
        tile.rebuild_file_entries();
        assert_eq!(tile.visible_file_indices().collect::<Vec<_>>(), vec![1]);
        tile.filter_query.clear();
        tile.rebuild_file_entries();

        // Jump to omitted-patch file and load full file
        assert!(tile.step_file(true));
        assert_eq!(tile.selected_file().map(|f| f.filename.as_str()), Some("docs/big.txt"));
        tile.load_full_file(cx);
    });
    poll(
        vcx,
        |w| w,
        Duration::from_secs(3),
        "full file loaded",
        |vcx| tile.read_with(vcx, |t, _| t.patch.full_file && t.patch.row_count() == 3),
        |_| "full file never loaded".into(),
    );

    // Edit existing pending comment on src/a.rs before posting new single comments
    tile.update_in(vcx, |tile, window, cx| {
        assert!(tile.step_file(false));
        tile.area = Area::Patch;
        tile.pending_selected = Some(0);
        tile.action(Action::PrDiffEditComment, window, cx);
        assert_eq!(tile.draft.as_ref().unwrap().body.text(cx), "initial");
        tile.draft.as_ref().unwrap().body.set_text("revised", window, cx);
        tile.action(Action::PrDiffWrite, window, cx);
    });
    poll(
        vcx,
        |w| w,
        Duration::from_secs(3),
        "pending comment edited",
        |vcx| pending_edits.load(std::sync::atomic::Ordering::SeqCst) == 1 && tile.read_with(vcx, |t, _| !t.writing),
        |_| "pending comment never edited".into(),
    );

    // Single file comment + single line comment with suggestion
    tile.update_in(vcx, |tile, window, cx| {
        assert!(tile.step_file(true));
        tile.action(Action::PrDiffFileComment, window, cx);
        tile.toggle_draft_single(cx);
        tile.draft.as_ref().unwrap().body.set_text("File note", window, cx);
        tile.action(Action::PrDiffWrite, window, cx);
    });
    poll(
        vcx,
        |w| w,
        Duration::from_secs(3),
        "single file comment posted",
        |vcx| single_posts.load(std::sync::atomic::Ordering::SeqCst) == 1 && tile.read_with(vcx, |t, _| !t.writing),
        |_| "single file comment never posted".into(),
    );

    tile.update_in(vcx, |tile, window, cx| {
        assert!(tile.step_file(false));
        tile.area = Area::Patch;
        let row = tile.patch.lines.last().unwrap().0;
        tile.select_line(row, None);
        tile.action(Action::PrDiffComment, window, cx);
        tile.insert_suggestion(window, cx);
        assert!(tile.draft.as_ref().unwrap().body.text(cx).contains("```suggestion"));
        tile.toggle_draft_single(cx);
        tile.action(Action::PrDiffWrite, window, cx);
    });
    poll(
        vcx,
        |w| w,
        Duration::from_secs(3),
        "single line comment posted",
        |vcx| single_posts.load(std::sync::atomic::Ordering::SeqCst) == 2 && tile.read_with(vcx, |t, _| !t.writing),
        |_| "single line comment never posted".into(),
    );
}
