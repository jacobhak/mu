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
    let (panel, vcx) = cx.add_window_view(|_, cx| PrPanel::new(Theme::build(0), ScrollHandle::new(), cx));
    let events = Rc::new(RefCell::new(Vec::new()));
    let seen = events.clone();
    vcx.update(|_, cx| cx.subscribe(&panel, move |_, ev: &PrEvent, _| seen.borrow_mut().push(ev.clone())).detach());
    let source = Source { service: service.clone(), key: "agent".into() };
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
    for (selector, shown) in [("pr-ready", true), ("pr-rerun", false), ("pr-merge", true), ("pr-open", true)] {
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

// ---------------------------------------------------------------- merge

#[gpui::test]
fn merge_asks_in_a_native_alert_first_and_then_merges_with_the_preferred_method(cx: &mut TestAppContext) {
    let world = World::new(&[(214, "jh/pr-chips", "main")]);
    let (rig, vcx) = rig(cx, world, &[214]);
    loaded(&rig, vcx);
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    click(vcx, "pr-merge");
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
    assert_eq!(*body, json!({"merge_method": "squash", "sha": sha(214), "commit_title": "PR 214 (#214)"}));
    wait_for(vcx, "the result", |vcx| note(&rig, vcx).is_some_and(|n| n.text.starts_with("Merged #214")));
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
    click(vcx, "pr-merge");
    assert!(!vcx.has_pending_prompt());
    assert_eq!(note(&rig, vcx).unwrap().text, "A draft cannot be merged: mark it ready for review first");
}

#[gpui::test]
fn close_asks_and_then_closes_the_pr(cx: &mut TestAppContext) {
    let world = World::new(&[(214, "jh/pr-chips", "main")]);
    let (rig, vcx) = rig(cx, world, &[214]);
    loaded(&rig, vcx);
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    click(vcx, "pr-close");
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
fn merge_stack_asks_once_lists_the_prs_and_merges_bottom_up(cx: &mut TestAppContext) {
    let (rig, vcx) = rig(cx, stack_world(), &[212, 214, 215]);
    loaded(&rig, vcx);
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    click(vcx, "pr-merge-stack");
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
    click(vcx, "pr-merge-stack");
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
    click(vcx, "pr-rebase-stack");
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
