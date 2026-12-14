use super::tests_github::{World, input, serve, sha, snapshot_of, writes};
use super::tests_kit as kit;
use super::*;
use crate::e2e::poll;
use crate::pane;
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use mu_github::fake::Fake;
use mu_github::{Client, Token};
use serde_json::json;
use std::cell::RefCell;
use std::time::Duration;

// ---------------------------------------------------------------- the window

struct Rig {
    panel: Entity<PrPanel>,
    service: Arc<PrService>,
    world: Arc<World>,
    fake: Fake,
    events: Rc<RefCell<Vec<PrEvent>>>,
}

/// A panel following a session whose PRs are `numbers`, with the first as the one the service features.
fn rig<'a>(cx: &'a mut TestAppContext, world: Arc<World>, numbers: &[u64]) -> (Rig, &'a mut VisualTestContext) {
    cx.update(gpui_component::init);
    cx.executor().allow_parking();
    let fake = serve(world.clone());
    let client = Client::with_api(Token::new("tok").unwrap(), &fake.url).unwrap();
    let service = Arc::new(PrService::fixed_with(client));
    let prs = numbers.iter().map(|n| snapshot_of(&world, *n)).collect();
    service.set_prs("agent", input(), prs);
    cx.update(|cx| assert!(crate::keys::install(cx, &Default::default()).is_empty()));
    let (tile, vcx) = cx.add_window_view(|window, cx| {
        let kind = crate::shell::ViewKind::Pr { session: crate::shell::SessionKey(1) };
        let tile =
            crate::tile_views::TileView::new(kind, Theme::build(0), Rc::new(mu_front::keymap::Keymap::defaults()), cx);
        tile.focus_view(window, cx);
        tile
    });
    let panel = tile.read_with(vcx, |tile, _| tile.pr_panel().expect("PR tile"));
    let events = Rc::new(RefCell::new(Vec::new()));
    let seen = events.clone();
    vcx.update(|_, cx| {
        cx.subscribe(&panel, move |_, ev: &PrEvent, _| {
            if !matches!(ev, PrEvent::MergeOptionsChanged) {
                seen.borrow_mut().push(ev.clone());
            }
        })
        .detach()
    });
    let source = Source { service: service.clone(), key: Some("agent".into()) };
    panel.update(vcx, |p, cx| p.set_source(Some(source), cx));
    (Rig { panel, service, world, fake, events }, vcx)
}

/// Lets the window and the GitHub threads run until `done`, within a bound.
fn wait_for(vcx: &mut VisualTestContext, what: &str, done: impl FnMut(&mut VisualTestContext) -> bool) {
    poll(vcx, |vcx| vcx, Duration::from_secs(20), what, done, |_| String::new());
}

fn loaded(rig: &Rig, vcx: &mut VisualTestContext) {
    wait_for(vcx, "the panel to read the PR", |vcx| rig.panel.read_with(vcx, |p, _| p.detail().is_some()));
}

fn click(vcx: &mut VisualTestContext, selector: &'static str) {
    let b = vcx.debug_bounds(selector).unwrap_or_else(|| panic!("nothing is drawn with the selector `{selector}`"));
    vcx.simulate_click(b.center(), Modifiers::none());
}

fn key(vcx: &mut VisualTestContext, keys: &str) {
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    vcx.simulate_keystrokes(keys);
}

fn command(rig: &Rig, vcx: &mut VisualTestContext, command: Command) {
    vcx.update(|window, cx| rig.panel.update(cx, |p, cx| p.on_command(command, window, cx)));
}

fn drawn(vcx: &mut VisualTestContext, selector: &'static str) -> bool {
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    vcx.debug_bounds(selector).is_some()
}

fn note(rig: &Rig, vcx: &mut VisualTestContext) -> Option<Note> {
    rig.panel.read_with(vcx, |p, _| p.note().cloned())
}

fn put_requests(fake: &Fake) -> Vec<String> {
    writes(fake).into_iter().filter(|(m, ..)| m == "PUT").map(|(_, p, _)| p).collect()
}

// ---------------------------------------------------------------- what the panel shows

#[gpui::test]
fn it_reads_the_pr_of_its_session_off_the_ui_thread_and_draws_its_actions(cx: &mut TestAppContext) {
    let world = World::new(&[(214, "jh/pr-chips", "main")]);
    let (rig, vcx) = rig(cx, world, &[214]);
    assert_eq!(rig.panel.read_with(vcx, |p, _| p.number()), Some(214));
    loaded(&rig, vcx);
    let d = rig.panel.read_with(vcx, |p, _| p.detail().cloned()).unwrap();
    assert_eq!((d.summary.number, d.checks.len(), d.comments.len()), (214, 2, 1));
    for selector in ["pr-merge", "pr-close", "pr-rerun", "pr-open", "pr-send-check-0", "pr-send-comment-0"] {
        assert!(drawn(vcx, selector), "{selector} is drawn for an open PR with a failing check");
    }
    assert!(!drawn(vcx, "pr-ready"), "only a draft is marked ready");
    assert!(!drawn(vcx, "pr-merge-stack"), "a PR in no stack has no stack to merge");
}

#[gpui::test]
fn a_draft_offers_ready_for_review_and_no_rerun_and_a_merged_pr_only_opens_on_github(cx: &mut TestAppContext) {
    let world = World::new(&[(215, "jh/pr-sidebar", "main")]);
    let (rig, vcx) = rig(cx, world, &[215]);
    rig.panel.update(vcx, |p, cx| p.show(kit::draft(), Vec::new(), cx));
    for (selector, shown) in [("pr-ready", true), ("pr-rerun", false), ("pr-merge", false), ("pr-open", true)] {
        assert_eq!(drawn(vcx, selector), shown, "{selector} for a draft");
    }
    rig.panel.update(vcx, |p, cx| p.show(kit::merged(), Vec::new(), cx));
    for (selector, shown) in [("pr-merge", false), ("pr-close", false), ("pr-ready", false), ("pr-open", true)] {
        assert_eq!(drawn(vcx, selector), shown, "{selector} for a merged PR");
    }
}

#[gpui::test]
fn a_pr_in_a_stack_shows_the_stack_and_its_buttons(cx: &mut TestAppContext) {
    let world = World::new(&[(214, "jh/pr-chips", "main")]);
    let (rig, vcx) = rig(cx, world, &[214]);
    rig.panel.update(vcx, |p, cx| p.show(kit::open(), kit::stack(), cx));
    for selector in ["pr-merge-stack", "pr-rebase-stack", "pr-merge", "pr-passing"] {
        assert!(drawn(vcx, selector), "{selector} is drawn for a PR in a stack");
    }
    click(vcx, "pr-passing");
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(rig.panel.read_with(vcx, |p, _| p.passing_open), "the passing checks unfold on a click");
}

/// The poll's snapshot may lag the panel's own read: following it again must not read the PR again until it is newer.
#[gpui::test]
fn a_snapshot_older_than_the_read_does_not_read_the_pr_again(cx: &mut TestAppContext) {
    let (rig, vcx) = rig(cx, World::new(&[(214, "jh/pr-chips", "main")]), &[214]);
    loaded(&rig, vcx);
    let reads = || {
        rig.fake
            .requests()
            .iter()
            .filter(|r| r.json()["query"].as_str().is_some_and(|q| q.contains("squashMergeAllowed")))
            .count()
    };
    let before = reads();
    let read = rig.panel.read_with(vcx, |p, _| p.detail().unwrap().summary.clone());
    let mut older = read.clone();
    older.updated_at = "2000-01-01T00:00:00Z".into();
    older.title = "an older title".into();
    rig.service.set_prs("agent", input(), vec![older]);
    for _ in 0..5 {
        rig.panel.update(vcx, |p, cx| p.follow(cx));
        wait_for(vcx, "the panel to be idle", |vcx| !rig.panel.read_with(vcx, |p, _| p.waiting()));
    }
    assert_eq!(reads(), before, "an older snapshot is not a reason to read again");

    let mut newer = read;
    newer.updated_at = "2999-01-01T00:00:00Z".into();
    rig.service.set_prs("agent", input(), vec![newer]);
    rig.panel.update(vcx, |p, cx| p.follow(cx));
    wait_for(vcx, "a read for the newer snapshot", |_| reads() > before);
}

#[gpui::test]
fn the_panel_is_not_built_again_while_only_the_window_draws(cx: &mut TestAppContext) {
    let world = World::new(&[(214, "jh/pr-chips", "main")]);
    let (rig, vcx) = rig(cx, world, &[214]);
    loaded(&rig, vcx);
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let built = pane::draws("pr-panel");
    assert!(built > 0, "the first frame builds it");
    for _ in 0..20 {
        vcx.executor().advance_clock(Duration::from_millis(500));
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
    }
    assert_eq!(pane::draws("pr-panel"), built, "ten seconds of frames built the panel again");
    rig.panel.update(vcx, |p, cx| p.set_tile(true, false, cx));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(pane::draws("pr-panel") > built, "a change to it builds it");
}

#[gpui::test]
fn pr_cursor_opens_logs_unfolds_and_sends_and_survives_refresh(cx: &mut TestAppContext) {
    let (rig, vcx) = rig(cx, World::new(&[(214, "jh/pr-chips", "main")]), &[214]);
    loaded(&rig, vcx);
    key(vcx, "o");
    assert_eq!(vcx.opened_url().as_deref(), Some("https://github.com/acme/mu/pull/214"));
    key(vcx, "y");
    assert_eq!(vcx.read_from_clipboard().and_then(|c| c.text()).as_deref(), vcx.opened_url().as_deref());

    key(vcx, "down j j j j j j j j enter");
    assert_eq!(vcx.opened_url().as_deref(), Some("https://ci/1"));
    key(vcx, "a");
    assert!(matches!(&rig.events.borrow()[..], [PrEvent::Send(s)] if s.contains("2 tests failed")));
    key(vcx, "j space j o");
    assert_eq!(vcx.opened_url().as_deref(), Some("https://ci/2"));
    key(vcx, "k enter j enter");
    assert!(matches!(&rig.events.borrow()[..], [_, PrEvent::Send(s)] if s.contains("Please **rename** it")));

    let reads = || {
        rig.fake
            .requests()
            .iter()
            .filter(|r| r.json()["query"].as_str().is_some_and(|q| q.contains("squashMergeAllowed")))
            .count()
    };
    let before = reads();
    key(vcx, "g");
    wait_for(vcx, "a fresh detail read", |vcx| reads() > before && !rig.panel.read_with(vcx, |p, _| p.waiting()));
    key(vcx, "a");
    assert!(matches!(&rig.events.borrow()[..], [_, _, PrEvent::Send(s)] if s.contains("Please **rename** it")));
}

#[gpui::test]
fn a_failing_check_annotation_is_drawn_opened_and_sent_to_the_agent(cx: &mut TestAppContext) {
    let (rig, vcx) = rig(cx, World::new(&[(214, "jh/pr-chips", "main")]), &[214]);
    loaded(&rig, vcx);
    let url = "https://github.com/acme/mu/blob/headsha/src/chips.rs#L42";
    rig.panel.update(vcx, |p, cx| {
        let mut detail = p.detail().expect("loaded detail").clone();
        let check = &mut detail.checks[0];
        check.annotations.push(mu_github::CheckAnnotation {
            path: "src/chips.rs".into(),
            line: 42,
            message: "Expected repository name".into(),
            url: url.into(),
        });
        p.selected = Some(Item::check(check));
        p.show(detail, vec![], cx);
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let selector = crate::ux::press::item_id2("pr-check-annotation", 0, 0).to_string();
    assert!(vcx.debug_bounds(selector.leak()).is_some());

    key(vcx, "a j enter");
    assert_eq!(vcx.opened_url().as_deref(), Some(url));
    assert!(matches!(
        &rig.events.borrow()[..],
        [PrEvent::Send(prompt)] if prompt.contains("Annotations:\n- src/chips.rs:42: Expected repository name")
    ));
    key(vcx, "k o");
    assert_eq!(vcx.opened_url().as_deref(), Some("https://ci/1"));
    key(vcx, "j o");
    assert_eq!(vcx.opened_url().as_deref(), Some(url));
}

#[gpui::test]
fn keyboard_opens_references_and_unfolds_and_sends_a_resolved_thread(cx: &mut TestAppContext) {
    let (rig, vcx) = rig(cx, World::new(&[(214, "jh/pr-chips", "main")]), &[214]);
    loaded(&rig, vcx);
    rig.panel.update(vcx, |p, cx| p.show(kit::open(), vec![], cx));

    key(vcx, "down j j j j j j j j enter");
    assert_eq!(vcx.opened_url().as_deref(), Some("https://github.com/acme/mu/issues/198"));
    key(vcx, "j space");
    assert!(rig.panel.read_with(vcx, |p, _| p.description_open));
    key(vcx, "enter");
    assert!(!rig.panel.read_with(vcx, |p, _| p.description_open));

    key(vcx, "j j j j j j j");
    assert_eq!(rig.panel.read_with(vcx, |p, _| p.selected.clone()), Some(Item::Thread("old".into())));
    assert!(!rig.panel.read_with(vcx, |p, _| p.open_threads.contains("old")));
    key(vcx, "space a");
    assert!(rig.panel.read_with(vcx, |p, _| p.open_threads.contains("old")));
    assert!(
        matches!(&rig.events.borrow()[..], [PrEvent::Send(s)] if s.contains("on src/chips.rs:12 (outdated)") && s.contains("Compare the repository name") && s.contains("I'll add a test"))
    );
    key(vcx, "j enter");
    assert_eq!(vcx.opened_url().as_deref(), Some("https://github.com/acme/mu/pull/214/files"));
}

#[gpui::test]
fn conversation_editor_validates_cancels_and_posts_to_github(cx: &mut TestAppContext) {
    let (rig, vcx) = rig(cx, World::new(&[(214, "jh/pr-chips", "main")]), &[214]);
    loaded(&rig, vcx);
    assert!(drawn(vcx, "pr-conversation"));
    command(&rig, vcx, Command::Conversation);
    assert!(drawn(vcx, "pr-review-text"));
    command(&rig, vcx, Command::WriteReviewText);
    assert_eq!(note(&rig, vcx).unwrap().text, "Enter a comment");
    vcx.simulate_input("Do not post this");
    command(&rig, vcx, Command::CancelReviewText);
    assert!(!drawn(vcx, "pr-review-text"));
    assert!(writes(&rig.fake).is_empty());

    command(&rig, vcx, Command::Conversation);
    assert!(drawn(vcx, "pr-review-text"));
    vcx.simulate_input("Thanks for the update");
    command(&rig, vcx, Command::WriteReviewText);
    wait_for(vcx, "the posted comment to appear in the panel", |vcx| {
        rig.panel.read_with(vcx, |p, _| p.detail().unwrap().comments.iter().any(|c| c.body == "Thanks for the update"))
    });
    assert!(!drawn(vcx, "pr-review-text"));
    assert_eq!(
        writes(&rig.fake),
        vec![("POST".into(), "/repos/acme/mu/issues/214/comments".into(), json!({"body": "Thanks for the update"}),)]
    );
}

#[gpui::test]
fn replying_and_resolving_a_thread_show_the_returned_detail(cx: &mut TestAppContext) {
    let world = World::new(&[(214, "jh/pr-chips", "main")]);
    world.set(214, |p| p.thread = Some((false, Vec::new())));
    let (rig, vcx) = rig(cx, world, &[214]);
    loaded(&rig, vcx);
    assert!(drawn(vcx, "pr-send-review"));
    for _ in 0..24 {
        if rig.panel.read_with(vcx, |p, _| p.selected == Some(Item::Thread("thread-1".into()))) {
            break;
        }
        key(vcx, "j");
    }
    key(vcx, "r");
    assert!(drawn(vcx, "pr-review-text"));
    vcx.simulate_input("I will check it");
    key(vcx, "ctrl-enter");
    wait_for(vcx, "the reply to appear", |vcx| {
        rig.panel
            .read_with(vcx, |p, _| p.detail().unwrap().threads[0].comments.iter().any(|c| c.body == "I will check it"))
    });
    key(vcx, "shift-r");
    wait_for(vcx, "the thread to resolve", |vcx| {
        rig.panel.read_with(vcx, |p, _| p.detail().unwrap().threads[0].is_resolved)
    });
    assert!(!drawn(vcx, "pr-send-review"));
    key(vcx, "shift-r");
    wait_for(vcx, "the thread to reopen", |vcx| drawn(vcx, "pr-send-review"));
}

#[gpui::test]
fn sending_review_threads_batches_only_unresolved_threads_and_shows_pending_review(cx: &mut TestAppContext) {
    let (rig, vcx) = rig(cx, World::new(&[(214, "jh/pr-chips", "main")]), &[214]);
    loaded(&rig, vcx);
    let mut detail = kit::open();
    let mut second = detail.threads[0].clone();
    second.id = "another".into();
    second.path = "src/another.rs".into();
    second.comments[0].body = "One more thing".into();
    detail.threads.push(second);
    detail.pending_review = Some(mu_github::PendingReview { id: "pending".into(), comments: vec![] });
    rig.panel.update(vcx, |p, cx| p.show(detail, vec![], cx));
    assert!(drawn(vcx, "pr-pending-review"));
    assert!(drawn(vcx, "pr-send-review"));
    command(&rig, vcx, Command::SendReview);
    let events = rig.events.borrow();
    let [PrEvent::Send(prompt)] = events.as_slice() else { panic!("expected one prompt, got {events:?}") };
    assert!(prompt.contains("src/chips.rs:48") && prompt.contains("src/another.rs:48"));
    assert!(prompt.contains("One more thing") && prompt.contains("I'll add a test"));
    assert!(!prompt.contains("src/chips.rs:12"));
}

#[gpui::test]
fn dismissal_offers_a_confirmed_action_only_for_a_dismissible_review(cx: &mut TestAppContext) {
    let world = World::new(&[(214, "jh/pr-chips", "main")]);
    world.set(214, |p| p.can_dismiss = true);
    let (rig, vcx) = rig(cx, world, &[214]);
    loaded(&rig, vcx);
    assert!(drawn(vcx, "pr-dismiss-review-0") || drawn(vcx, "pr-dismiss-review-1"));
    vcx.update(|window, cx| rig.panel.update(cx, |p, cx| p.press(Act::Dismiss(31), window, cx)));
    assert!(drawn(vcx, "pr-review-text"));
    command(&rig, vcx, Command::WriteReviewText);
    assert!(!vcx.has_pending_prompt());
    vcx.simulate_input("The requested change was handled separately");
    command(&rig, vcx, Command::WriteReviewText);
    assert_eq!(vcx.pending_prompt().unwrap().0, "Dismiss the review on #214?");
    assert!(writes(&rig.fake).is_empty());
    vcx.simulate_prompt_answer("Cancel");
    assert!(drawn(vcx, "pr-review-text"));
    assert!(writes(&rig.fake).is_empty());
    command(&rig, vcx, Command::WriteReviewText);
    vcx.simulate_prompt_answer("Dismiss Review");
    wait_for(vcx, "the dismissal to appear", |vcx| {
        rig.panel.read_with(vcx, |p, _| {
            p.detail().unwrap().reviews.iter().any(|r| r.verdict == mu_github::ReviewVerdict::Dismissed)
        })
    });
    assert!(!drawn(vcx, "pr-review-text"));
    assert!(!drawn(vcx, "pr-dismiss-review-0") && !drawn(vcx, "pr-dismiss-review-1"));
    assert_eq!(rig.world.pr(214).dismissal.as_deref(), Some("The requested change was handled separately"));
}

#[gpui::test]
fn cursor_scrolls_the_selected_stack_action_into_view(cx: &mut TestAppContext) {
    let (rig, vcx) = rig(cx, stack_world(), &[214, 212, 215]);
    loaded(&rig, vcx);
    rig.panel.update(vcx, |p, cx| {
        let mut detail = p.detail().expect("loaded detail").clone();
        detail
            .commits
            .extend((0..50).map(|i| kit::commit(format!("{i:040x}"), "Commit", mu_github::ChecksRollup::None)));
        p.show(detail, p.stack.clone(), cx);
    });
    let in_view = |vcx: &mut VisualTestContext| {
        if !drawn(vcx, "pr-rebase-stack") {
            return false;
        }
        let action = vcx.debug_bounds("pr-rebase-stack").expect("last action");
        let viewport = rig.panel.read_with(vcx, |p, _| p.scroll.bounds());
        action.top() >= viewport.top() && action.bottom() <= viewport.bottom()
    };
    assert!(!in_view(vcx), "the stack action starts below the viewport");
    key(vcx, "up");
    wait_for(vcx, "the selected action to scroll into view", in_view);
    key(vcx, "enter");
    assert!(matches!(&rig.events.borrow()[..], [PrEvent::Rebase { .. }]));
}

#[gpui::test]
fn ready_and_rerun_keys_take_effect(cx: &mut TestAppContext) {
    let world = World::new(&[(214, "jh/pr-chips", "main")]);
    world.set(214, |p| p.draft = true);
    let (rig, vcx) = rig(cx, world, &[214]);
    loaded(&rig, vcx);
    key(vcx, "alt-r");
    wait_for(vcx, "GitHub to mark the pull request ready", |vcx| {
        note(&rig, vcx).is_some_and(|n| n.text.contains("is ready for review"))
            && !rig.panel.read_with(vcx, |p, _| p.waiting())
    });
    assert!(!rig.world.pr(214).draft);
    key(vcx, "alt-shift-r");
    wait_for(vcx, "GitHub to rerun the failed check", |_| {
        writes(&rig.fake).iter().any(|(m, p, _)| m == "POST" && p.ends_with("/actions/runs/42/rerun-failed-jobs"))
    });
}

// ---------------------------------------------------------------- merge

#[gpui::test]
fn merge_asks_in_a_native_alert_first_and_then_merges_with_the_preferred_method(cx: &mut TestAppContext) {
    let world = World::new(&[(214, "jh/pr-chips", "main")]);
    let (rig, vcx) = rig(cx, world, &[214]);
    loaded(&rig, vcx);
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    key(vcx, "m");
    let (title, detail) = vcx.pending_prompt().expect("a native alert asks");
    assert_eq!(title, "Squash and merge #214?");
    assert!(detail.contains("Commit title: PR 214 (#214)"), "{detail}");
    assert!(detail.contains("1 check failing and changes are requested"), "the warning line: {detail}");
    assert!(put_requests(&rig.fake).is_empty(), "nothing is merged before the yes");
    vcx.simulate_prompt_answer("Squash and Merge");
    wait_for(vcx, "the merge", |_| !put_requests(&rig.fake).is_empty());
    let puts = writes(&rig.fake);
    let (_, path, body) = puts.iter().find(|(m, ..)| m == "PUT").unwrap();
    assert_eq!(path, "/repos/acme/mu/pulls/214/merge");
    assert_eq!(
        *body,
        json!({"merge_method": "squash", "sha": sha(214), "commit_title": "PR 214 (#214)", "commit_message": ""})
    );
    wait_for(vcx, "the result", |vcx| note(&rig, vcx).is_some_and(|n| n.text.starts_with("Merged #214")));
}

#[gpui::test]
fn the_chosen_method_and_edited_title_reach_the_alert_and_github(cx: &mut TestAppContext) {
    let (rig, vcx) = rig(cx, World::new(&[(214, "topic", "main")]), &[214]);
    loaded(&rig, vcx);
    key(vcx, ".");
    assert!(drawn(vcx, "pr-method-merge"));
    key(vcx, "2");
    key(vcx, "t");
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    key(vcx, "home shift-end backspace n e w");
    key(vcx, "escape");
    key(vcx, "m");
    let (title, detail) = vcx.pending_prompt().expect("a native alert asks");
    assert_eq!(title, "Merge commit #214?");
    assert!(detail.contains("Commit title: new"), "{detail}");
    vcx.simulate_prompt_answer("Merge Commit");
    wait_for(vcx, "merge commit", |_| {
        writes(&rig.fake).into_iter().any(|(_, path, body)| {
            path.ends_with("/merge") && body["merge_method"] == "merge" && body["commit_title"] == "new"
        })
    });
}

#[gpui::test]
fn auto_merge_and_update_branch_are_reached_from_the_keyboard(cx: &mut TestAppContext) {
    let world = World::new(&[(214, "topic", "main")]);
    world.set(214, |p| p.behind = true);
    let (rig, vcx) = rig(cx, world, &[214]);
    loaded(&rig, vcx);
    key(vcx, "shift-a");
    wait_for(vcx, "auto-merge", |vcx| note(&rig, vcx).is_some_and(|n| n.text == "Enabled auto-merge"));
    assert!(
        rig.fake
            .requests()
            .iter()
            .any(|r| r.json()["query"].as_str().is_some_and(|q| q.contains("enablePullRequestAutoMerge")))
    );
    assert!(drawn(vcx, "pr-update-branch"));
    key(vcx, "u");
    wait_for(vcx, "branch update", |_| {
        writes(&rig.fake)
            .into_iter()
            .any(|(m, p, b)| m == "PUT" && p.ends_with("/update-branch") && b["expected_head_sha"] == sha(214))
    });
}

#[gpui::test]
fn a_closed_pr_can_be_reopened_and_its_title_saved_by_key(cx: &mut TestAppContext) {
    let world = World::new(&[(214, "topic", "main")]);
    world.set(214, |p| p.state = "CLOSED");
    let (rig, vcx) = rig(cx, world, &[214]);
    loaded(&rig, vcx);
    key(vcx, "shift-o");
    wait_for(vcx, "reopen", |vcx| note(&rig, vcx).is_some_and(|n| n.text == "Reopened the pull request"));
    assert_eq!(rig.world.pr(214).state, "OPEN");
    key(vcx, "e");
    assert!(drawn(vcx, "pr-edit-save"));
    key(vcx, "home shift-end backspace n e w");
    key(vcx, "ctrl-enter");
    wait_for(vcx, "save", |vcx| note(&rig, vcx).is_some_and(|n| n.text == "Saved pull request changes"));
    assert_eq!(rig.world.pr(214).title.as_deref(), Some("new"));
}

#[gpui::test]
fn a_no_in_the_alert_merges_nothing(cx: &mut TestAppContext) {
    let world = World::new(&[(214, "jh/pr-chips", "main")]);
    let (rig, vcx) = rig(cx, world, &[214]);
    loaded(&rig, vcx);
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    click(vcx, "pr-merge");
    vcx.simulate_prompt_answer("Cancel");
    vcx.run_until_parked();
    assert!(put_requests(&rig.fake).is_empty());
    assert!(!rig.panel.read_with(vcx, |p, _| p.waiting()));
}

#[gpui::test]
fn merge_is_refused_with_a_visible_note_when_the_head_moved_after_the_panel_read_it(cx: &mut TestAppContext) {
    let world = World::new(&[(214, "jh/pr-chips", "main")]);
    let (rig, vcx) = rig(cx, world, &[214]);
    loaded(&rig, vcx);
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    click(vcx, "pr-merge");
    // A push lands between the alert's question and its yes.
    rig.world.set(214, |p| p.sha = sha(9999));
    vcx.simulate_prompt_answer("Squash and Merge");
    wait_for(vcx, "the refusal", |vcx| note(&rig, vcx).is_some_and(|n| n.is_error()));
    let said = note(&rig, vcx).unwrap();
    assert_eq!(said.text, "The branch changed since the panel read it. Nothing was merged.");
    assert!(put_requests(&rig.fake).is_empty(), "no merge request was sent");
}

#[gpui::test]
fn merge_is_refused_before_the_alert_when_the_session_already_saw_a_newer_head(cx: &mut TestAppContext) {
    let world = World::new(&[(214, "jh/pr-chips", "main")]);
    let (rig, vcx) = rig(cx, world.clone(), &[214]);
    loaded(&rig, vcx);
    // The service's poll learns of the push; the panel's reading is older.
    world.set(214, |p| p.sha = sha(9999));
    rig.service.set_prs("agent", input(), vec![snapshot_of(&world, 214)]);
    // The poll's change reaches the panel, and Merge is pressed before the new reading is back.
    rig.panel.update_in(vcx, |p, window, cx| {
        p.follow(cx);
        p.press(Act::Merge, window, cx);
    });
    assert!(!vcx.has_pending_prompt(), "no alert for a merge that cannot go");
    let said = note(&rig, vcx).expect("the refusal is shown");
    assert!(said.is_error() && said.text.starts_with("The branch changed"), "{said:?}");
}

#[gpui::test]
fn a_draft_is_refused_with_the_reason_in_a_note(cx: &mut TestAppContext) {
    let world = World::new(&[(215, "jh/pr-sidebar", "main")]);
    let (rig, vcx) = rig(cx, world, &[215]);
    rig.panel.update(vcx, |p, cx| p.show(kit::draft(), Vec::new(), cx));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    key(vcx, "m");
    assert!(!vcx.has_pending_prompt());
    assert_eq!(note(&rig, vcx).unwrap().text, "A draft cannot be merged: mark it ready for review first");
}

#[gpui::test]
fn close_asks_and_then_closes_the_pr(cx: &mut TestAppContext) {
    let world = World::new(&[(214, "jh/pr-chips", "main")]);
    let (rig, vcx) = rig(cx, world, &[214]);
    loaded(&rig, vcx);
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    key(vcx, "x");
    assert_eq!(vcx.pending_prompt().unwrap().0, "Close #214?");
    vcx.simulate_prompt_answer("Close Pull Request");
    wait_for(vcx, "the close", |_| writes(&rig.fake).iter().any(|(m, _, b)| m == "PATCH" && b["state"] == "closed"));
}

// ---------------------------------------------------------------- the stack

fn stack_world() -> Arc<World> {
    World::new(&[
        (212, "jh/gh-poll", "main"),
        (214, "jh/pr-chips", "jh/gh-poll"),
        (215, "jh/pr-sidebar", "jh/pr-chips"),
    ])
}

#[gpui::test]
fn enter_pins_a_stack_pr_and_back_returns_to_the_session_pr(cx: &mut TestAppContext) {
    let (rig, vcx) = rig(cx, stack_world(), &[212, 214, 215]);
    loaded(&rig, vcx);
    let featured = rig.panel.read_with(vcx, |p, _| p.detail().unwrap().summary.number);
    let selected = if featured == 214 { 215 } else { 214 };
    rig.panel.update(vcx, |p, cx| {
        p.selected = Some(Item::Stack(kit::repo(), selected));
        cx.notify();
    });
    key(vcx, "enter");
    loaded(&rig, vcx);
    assert_eq!(rig.panel.read_with(vcx, |p, _| p.detail().unwrap().summary.number), selected);
    assert!(drawn(vcx, "pr-back"));
    key(vcx, "backspace");
    loaded(&rig, vcx);
    assert_eq!(rig.panel.read_with(vcx, |p, _| p.detail().unwrap().summary.number), featured);
    assert!(!drawn(vcx, "pr-back"));
}

#[gpui::test]
fn merge_stack_asks_once_lists_the_prs_and_merges_bottom_up(cx: &mut TestAppContext) {
    let (rig, vcx) = rig(cx, stack_world(), &[212, 214, 215]);
    loaded(&rig, vcx);
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    key(vcx, "shift-m");
    let (title, detail) = vcx.pending_prompt().expect("one alert asks");
    assert_eq!(title, "Merge 3 pull requests?");
    for line in ["#212 PR 212", "#214 PR 214", "#215 PR 215", "pointed at main"] {
        assert!(detail.contains(line), "{line}: {detail}");
    }
    vcx.simulate_prompt_answer("Merge Stack");
    wait_for(vcx, "the stack to merge", |vcx| note(&rig, vcx).is_some_and(|n| n.text.starts_with("Merged")));
    assert_eq!(note(&rig, vcx).unwrap().text, "Merged #212, #214, #215");
    assert_eq!(
        put_requests(&rig.fake),
        ["/repos/acme/mu/pulls/212/merge", "/repos/acme/mu/pulls/214/merge", "/repos/acme/mu/pulls/215/merge"]
    );
    let patches: Vec<_> = writes(&rig.fake).into_iter().filter(|(m, ..)| m == "PATCH").collect();
    assert_eq!(patches.len(), 2, "the two upper PRs were pointed at main");
    assert!(patches.iter().all(|(_, _, b)| *b == json!({"base": "main"})));
}

#[gpui::test]
fn merge_stack_stops_at_the_first_failure_and_says_where(cx: &mut TestAppContext) {
    let world = stack_world().with_refused_merge(214);
    let (rig, vcx) = rig(cx, world, &[212, 214, 215]);
    loaded(&rig, vcx);
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    key(vcx, "shift-m");
    vcx.simulate_prompt_answer("Merge Stack");
    wait_for(vcx, "the stop", |vcx| note(&rig, vcx).is_some_and(|n| n.is_error()));
    assert_eq!(note(&rig, vcx).unwrap().text, "Merged #212. Stopped at #214: Required status check is failing");
    let puts = put_requests(&rig.fake);
    assert!(!puts.iter().any(|p| p.contains("/215/")), "the third PR is not tried: {puts:?}");
}

// ---------------------------------------------------------------- the agent

#[gpui::test]
fn send_to_agent_asks_the_agent_to_address_the_check_and_the_comment(cx: &mut TestAppContext) {
    let world = World::new(&[(214, "jh/pr-chips", "main")]);
    let (rig, vcx) = rig(cx, world, &[214]);
    loaded(&rig, vcx);
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    click(vcx, "pr-send-check-0");
    click(vcx, "pr-send-comment-0");
    let got = rig.events.borrow().clone();
    assert_eq!(
        got,
        [
            PrEvent::Send(
                "The check \"CI / build\" is failing on pull request #214 (PR 214).\nWhat it says: 2 tests failed\n\
                 Log: https://ci/1\nPlease look into the failure and fix it."
                    .into()
            ),
            PrEvent::Send(
                "mara-k commented on pull request #214 (PR 214):\n\nPlease **rename** it\n\n\
                 Pull request: https://github.com/acme/mu/pull/214\nPlease address this comment."
                    .into()
            ),
        ]
    );
}

#[gpui::test]
fn rebase_stack_names_the_open_prs_the_base_and_what_merged(cx: &mut TestAppContext) {
    let world = stack_world();
    world.set(212, |p| p.state = "MERGED");
    let (rig, vcx) = rig(cx, world, &[212, 214, 215]);
    loaded(&rig, vcx);
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    key(vcx, "shift-b");
    let got = rig.events.borrow().clone();
    assert_eq!(got.len(), 1);
    let PrEvent::Rebase { prompt, number, head, .. } = &got[0] else { panic!("a rebase: {got:?}") };
    assert_eq!((*number, head.as_str()), (214, "jh/pr-chips"), "the lowest open PR picks the agent");
    assert_eq!(
        prompt,
        "Rebase the stack #214 › #215 onto main after #212 merged, force-push with lease each branch, and report. \
         Branches, bottom first: jh/pr-chips, jh/pr-sidebar."
    );
}

#[test]
fn a_stack_note_says_what_merged_and_where_it_stopped() {
    assert_eq!(stack_note(&[1, 2], None), Note::info("Merged #1, #2"));
    let stopped = Error::Refused("checks are failing".into());
    assert_eq!(stack_note(&[1], Some(&(2, stopped))), Note::error("Merged #1. Stopped at #2: Checks are failing"));
    let nothing = Error::HeadMoved { expected: "a".into(), actual: None };
    assert_eq!(
        stack_note(&[], Some(&(1, nothing))),
        Note::error("Nothing was merged. Stopped at #1: The PR's head moved since it was last read")
    );
}

#[gpui::test]
fn unstacked_prs_switch_in_the_panel_without_stack_buttons(cx: &mut TestAppContext) {
    let world = World::new(&[(214, "jh/feat-a", "main"), (218, "jh/feat-b", "main")]);
    let (rig, vcx) = rig(cx, world, &[214, 218]);
    loaded(&rig, vcx);
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(!drawn(vcx, "pr-merge-stack"), "unstacked PRs do not show Merge stack");
    assert!(!drawn(vcx, "pr-rebase-stack"), "unstacked PRs do not show Rebase stack");
    let featured = rig.panel.read_with(vcx, |p, _| p.detail().unwrap().summary.number);
    let other = if featured == 214 { 218 } else { 214 };
    rig.panel.update(vcx, |p, cx| {
        p.selected = Some(Item::Stack(kit::repo(), other));
        cx.notify();
    });
    key(vcx, "enter");
    loaded(&rig, vcx);
    assert_eq!(rig.panel.read_with(vcx, |p, _| p.detail().unwrap().summary.number), other);
    assert!(drawn(vcx, "pr-back"));
    rig.panel.update(vcx, |p, cx| {
        p.selected = Some(Item::Stack(kit::repo(), featured));
        cx.notify();
    });
    key(vcx, "enter");
    loaded(&rig, vcx);
    assert_eq!(rig.panel.read_with(vcx, |p, _| p.detail().unwrap().summary.number), featured);
    assert!(!drawn(vcx, "pr-back"), "selecting the featured PR returns to following it");
}

#[gpui::test]
fn mixed_stack_and_unstacked_pr_toggles_stack_buttons_by_selection(cx: &mut TestAppContext) {
    let world = World::new(&[(212, "jh/base", "main"), (214, "jh/top", "jh/base"), (218, "jh/side", "main")]);
    let (rig, vcx) = rig(cx, world, &[212, 214, 218]);
    loaded(&rig, vcx);
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert_eq!(rig.panel.read_with(vcx, |p, _| p.stack.len()), 3, "all three PRs are listed");
    assert!(drawn(vcx, "pr-merge-stack"), "the featured PR is in a stack");
    rig.panel.update(vcx, |p, cx| {
        p.selected = Some(Item::Stack(kit::repo(), 218));
        cx.notify();
    });
    key(vcx, "enter");
    loaded(&rig, vcx);
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(!drawn(vcx, "pr-merge-stack"), "the unstacked PR has no stack actions");
    assert!(!drawn(vcx, "pr-rebase-stack"));
}

#[test]
fn rows_of_marks_cross_repo_prs_and_keeps_active_stack_separate() {
    let mut a = kit::summary(10, "Base", "a", "main", PrState::Open);
    a.updated_at = "2026-01-01T00:00:00Z".into();
    let mut b = kit::summary(11, "Top", "b", "a", PrState::Open);
    b.updated_at = "2026-01-02T00:00:00Z".into();
    let mut cross = kit::summary(10, "Other repo", "c", "main", PrState::Open);
    cross.repo = Repo::github("acme", "widget");
    cross.updated_at = "2026-01-03T00:00:00Z".into();
    let snap = SessionPrs::new(vec![a, b, cross]);
    let (rows, stack_prs) = rows_of(&snap, Some(1));
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|r| r.show_repo), "cross-repo PRs show repo names");
    assert_eq!(stack_prs.iter().map(|p| p.number).collect::<Vec<_>>(), [10, 11]);
    let (_, unstacked) = rows_of(&snap, Some(2));
    assert!(unstacked.is_empty(), "the cross-repo PR is not in a stack");
}
#[test]
fn the_merge_title_and_warning_follow_the_method_and_the_state() {
    let s = kit::summary(7, "Add x", "feat", "main", PrState::Open);
    assert_eq!(merge_title(&s, MergeMethod::Squash).as_deref(), Some("Add x (#7)"));
    assert_eq!(merge_title(&s, MergeMethod::Merge).as_deref(), Some("Merge pull request #7 from acme/feat"));
    assert_eq!(merge_title(&s, MergeMethod::Rebase), None);
    let d = kit::open();
    assert_eq!(
        warning(&d.checks, ReviewDecision::ChangesRequested).as_deref(),
        Some("Careful: 1 check failing and changes are requested.")
    );
    assert_eq!(warning(&d.checks, ReviewDecision::Approved).as_deref(), Some("Careful: 1 check failing."));
    assert_eq!(warning(&[], ReviewDecision::Approved), None);
}
