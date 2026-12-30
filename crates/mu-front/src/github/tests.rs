use super::actions::{self, MergePlan, ReviewWrite};
use super::service::{Backend, pump};
use super::state::Core;
use super::*;
use crate::limits;
use mu_base::prlink::{LinkSource, PrLink};
use mu_github::fake::{Fake as Github, Resp};
use mu_github::{
    Client, DiffSide, Error, IssueLite, IssueState, MergeMethod, Mergeable, PrLite, Resolved, ReviewLine, Token,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const S: Duration = Duration::from_secs(1);

fn repo() -> Repo {
    Repo::github("acme", "mu")
}

fn summary(n: u64, head: &str, state: PrState) -> PrSummary {
    PrSummary {
        repo: repo(),
        number: n,
        title: format!("pr {n}"),
        url: format!("https://github.com/acme/mu/pull/{n}"),
        state,
        head_ref: head.into(),
        base_ref: "main".into(),
        head_sha: format!("{n:040x}"),
        checks: ChecksRollup::Passing,
        review: ReviewDecision::None,
        mergeable: Mergeable::Clean,
        updated_at: format!("2026-01-{n:02}T00:00:00Z"),
    }
}

fn github_data(data: Value) -> Resp {
    Resp::ok(&json!({"data": data}).to_string())
}

fn action_service(fake: &Github) -> PrService {
    PrService::fixed_with(Client::with_api(Token::new("tok").unwrap(), &fake.url).unwrap())
}

#[tokio::test]
async fn merging_returns_branch_cleanup_failure_separately_and_never_cleans_up_after_a_failed_merge() {
    for (head, expected) in [
        ("abc", Ok(Some(Error::Refused("branch topic is the base of an open pull request".into())))),
        ("moved", Err(Error::HeadMoved { expected: "abc".into(), actual: Some("moved".into()) })),
    ] {
        let fake = Github::start(move |req| match (req.method.as_str(), req.path.as_str()) {
            ("POST", "/graphql") if req.json()["variables"]["base"] == "topic" => {
                github_data(json!({"repository":{"ref":{"target":{"oid":"abc"}},"pullRequests":{"totalCount":1}}}))
            }
            ("POST", "/graphql") => {
                github_data(json!({"repository":{"p0":{"number":7,"state":"OPEN","headRefOid":head}}}))
            }
            ("PUT", "/repos/acme/mu/pulls/7/merge") => Resp::ok(r#"{"merged":true,"sha":"merge-tip"}"#),
            _ => Resp::new(500, "unexpected request"),
        })
        .await;
        let plan = MergePlan {
            repo: repo(),
            number: 7,
            method: MergeMethod::Squash,
            sha: "abc".into(),
            title: Some("Reviewed title".into()),
            message: Some("Reviewed message".into()),
            delete: Some("topic".into()),
        };
        assert_eq!(actions::merge(&action_service(&fake), plan).unwrap().await.unwrap(), expected);
        let reqs = fake.requests();
        if head == "abc" {
            assert_eq!(reqs.len(), 3);
            assert_eq!(reqs[1].path, "/repos/acme/mu/pulls/7/merge");
            assert_eq!(
                reqs[1].json(),
                json!({"merge_method":"squash","sha":"abc","commit_title":"Reviewed title","commit_message":"Reviewed message"})
            );
            assert_eq!(reqs[2].json()["variables"]["ref"], "refs/heads/topic");
        } else {
            assert_eq!(reqs.len(), 1);
        }
    }
}

#[tokio::test]
async fn stale_line_and_file_reviews_only_read_the_head() {
    let fake = Github::start(|req| {
        if req.path == "/graphql" && req.json()["variables"]["k"] == 7 {
            github_data(json!({"repository":{"pullRequest":{"number":7,"state":"OPEN","headRefOid":"moved"}}}))
        } else {
            Resp::new(500, "unexpected request")
        }
    })
    .await;
    let service = action_service(&fake);
    for write in [
        ReviewWrite::Line {
            anchor: ReviewLine { path: "file.rs".into(), line: 1, side: DiffSide::Right, start: None },
            body: "line comment".into(),
            head: "old".into(),
            pending: true,
        },
        ReviewWrite::File { path: "file.rs".into(), body: "file comment".into(), head: "old".into(), pending: false },
    ] {
        let error = actions::review_write(&service, repo(), 7, write).unwrap().await.unwrap().unwrap_err();
        assert_eq!(error, Error::Refused("The branch changed. Reopen Files Changed before commenting.".into()));
    }
    assert_eq!(fake.requests().len(), 2);
}

#[tokio::test]
async fn posting_a_comment_returns_detail_with_the_new_comment() {
    let comment = Mutex::new(None);
    let fake = Github::start(move |req| match req.path.as_str() {
        "/repos/acme/mu/issues/7/comments" if req.method == "POST" => {
            *comment.lock().unwrap() = req.json()["body"].as_str().map(str::to_owned);
            Resp::new(201, "{}")
        }
        "/graphql" => {
            let comments = comment.lock().unwrap().iter().map(|body| json!({"body":body})).collect::<Vec<_>>();
            github_data(json!({"repository":{"pullRequest":{"number":7,"state":"OPEN","comments":{"nodes":comments}}}}))
        }
        _ => Resp::new(500, "unexpected request"),
    })
    .await;
    let write = ReviewWrite::Conversation("Looks good".into());
    let detail = actions::review_write(&action_service(&fake), repo(), 7, write).unwrap().await.unwrap().unwrap();
    assert_eq!(detail.comments.iter().map(|c| c.body.as_str()).collect::<Vec<_>>(), ["Looks good"]);
}

#[test]
fn passing_to_failing_notifies_once_even_if_polls_are_coalesced() {
    use mu_base::config::NotifyKind;
    let core = Core::new(Availability::Ready);
    let now = Instant::now();
    core.watch("s", SessionPrInput::default(), now);
    let mut pr = summary(1, "work", PrState::Open);
    core.finish("s", Some(vec![pr.clone()]), now);
    assert!(core.take_notices().is_empty());
    pr.checks = ChecksRollup::Failing;
    core.finish("s", None, now);
    core.finish("s", Some(vec![pr.clone()]), now);
    pr.updated_at.push('Z');
    core.finish("s", Some(vec![pr]), now);
    let notices = core.take_notices();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].0, "s");
    assert_eq!(notices[0].1.len(), 1);
    assert_eq!(
        notices[0].1[0],
        PrNotice { kind: NotifyKind::PrChecksFailed, detail: "mu#1".into(), repo: repo(), number: 1 }
    );
    assert!(core.take_notices().is_empty());
}

#[test]
fn review_and_merge_notices_compare_the_same_pr_not_its_position() {
    use mu_base::config::NotifyKind;
    let core = Core::new(Availability::Ready);
    let now = Instant::now();
    core.watch("s", SessionPrInput::default(), now);
    let mut pr = summary(1, "work", PrState::Open);
    let mut other = summary(1, "work", PrState::Open);
    other.repo = Repo::github("acme", "other");
    core.finish("s", Some(vec![pr.clone(), other.clone()]), now);
    pr.review = ReviewDecision::ChangesRequested;
    other.state = PrState::Merged;
    let mut new = summary(2, "new", PrState::Open);
    new.checks = ChecksRollup::Failing;
    core.finish("s", Some(vec![other, new, pr]), now);
    let notices = core.take_notices();
    assert_eq!(
        notices[0].1.iter().map(|n| (n.kind, n.detail.as_str())).collect::<Vec<_>>(),
        [(NotifyKind::PrMerged, "other#1"), (NotifyKind::PrReview, "mu#1: changes requested"),]
    );
}

/// GitHub as a table; every call is logged.
#[derive(Default)]
struct Fake {
    heads: Mutex<HashMap<String, Vec<PrSummary>>>,
    numbers: Mutex<HashMap<u64, PrSummary>>,
    refs: Mutex<HashMap<u64, Resolved>>,
    limited: Mutex<Option<Duration>>,
    fail: Mutex<bool>,
    unauthorized: Mutex<bool>,
    calls: Mutex<Vec<String>>,
}

impl Fake {
    fn calls(&self) -> Vec<String> {
        std::mem::take(&mut *self.calls.lock().unwrap())
    }
}

impl Backend for Fake {
    fn rate_limited_for(&self) -> Option<Duration> {
        *self.limited.lock().unwrap()
    }

    async fn prs_for_heads(&self, _: &Repo, branches: &[String]) -> mu_github::Result<Vec<(String, Vec<PrSummary>)>> {
        let mut b = branches.to_vec();
        b.sort();
        self.calls.lock().unwrap().push(format!("heads {}", b.join(",")));
        if *self.unauthorized.lock().unwrap() {
            return Err(Error::Unauthorized);
        }
        let heads = self.heads.lock().unwrap();
        Ok(branches.iter().map(|b| (b.clone(), heads.get(b).cloned().unwrap_or_default())).collect())
    }

    async fn prs(&self, _: &Repo, numbers: &[u64]) -> mu_github::Result<Vec<Option<PrSummary>>> {
        self.calls.lock().unwrap().push(format!("prs {numbers:?}"));
        let all = self.numbers.lock().unwrap();
        Ok(numbers.iter().map(|n| all.get(n).cloned()).collect())
    }

    async fn resolve_refs(&self, refs: &[(Repo, u64)]) -> mu_github::Result<Vec<Resolved>> {
        self.calls.lock().unwrap().push(format!("refs {:?}", refs.iter().map(|r| r.1).collect::<Vec<_>>()));
        if *self.unauthorized.lock().unwrap() {
            return Err(Error::Unauthorized);
        }
        if *self.fail.lock().unwrap() {
            return Err(Error::Transport("down".into()));
        }
        let all = self.refs.lock().unwrap();
        Ok(refs.iter().map(|(_, n)| all.get(n).cloned().unwrap_or(Resolved::Missing)).collect())
    }
}

fn input(branch: &str, focused: bool) -> SessionPrInput {
    SessionPrInput { repo: Some(repo()), branch: Some(branch.into()), ahead: Some(1), links: vec![], focused }
}

fn core() -> Core {
    Core::new(Availability::Ready)
}

/// One worker pass at `t0 + secs`.
fn run(core: &Core, fake: &Fake, t0: Instant, secs: u64) -> Option<Duration> {
    mu_testutil::block_on(pump(core, fake, t0 + S * secs as u32))
}

#[test]
fn sessions_on_one_repo_are_asked_about_in_one_call() {
    let (core, fake, t0) = (core(), Fake::default(), Instant::now());
    fake.heads.lock().unwrap().insert("a".into(), vec![summary(1, "a", PrState::Open)]);
    core.watch("s1", input("a", true), t0);
    core.watch("s2", input("b", false), t0);
    assert!(core.snapshot("s1").is_none(), "nothing is known before the first read");
    run(&core, &fake, t0, 0);
    assert_eq!(fake.calls(), ["heads a,b"]);
    let s1 = core.snapshot("s1").unwrap();
    assert_eq!((s1.prs.len(), s1.current().map(|p| p.number), s1.badge), (1, Some(1), Some(PrState::Open)));
    assert!(core.snapshot("s2").unwrap().prs.is_empty());
}

#[test]
fn the_focused_session_is_read_every_30_seconds_and_the_others_every_2_minutes() {
    let (core, fake, t0) = (core(), Fake::default(), Instant::now());
    for b in ["a", "b"] {
        fake.heads.lock().unwrap().insert(b.into(), vec![summary(1, b, PrState::Open)]);
    }
    core.watch("focused", input("a", true), t0);
    core.watch("other", input("b", false), t0);
    run(&core, &fake, t0, 0);
    fake.calls();
    assert_eq!(run(&core, &fake, t0, 29), Some(S));
    assert!(fake.calls().is_empty());
    run(&core, &fake, t0, 30);
    assert_eq!(fake.calls(), ["heads a"]);
    run(&core, &fake, t0, 119);
    assert_eq!(fake.calls(), ["heads a"], "only the focused one came due at 60 and 90");
    run(&core, &fake, t0, 120);
    assert_eq!(fake.calls(), ["heads b"]);
}

#[test]
fn gaining_focus_refreshes_at_once() {
    let (core, fake, t0) = (core(), Fake::default(), Instant::now());
    fake.heads.lock().unwrap().insert("b".into(), vec![summary(1, "b", PrState::Open)]);
    core.watch("s", input("b", false), t0);
    run(&core, &fake, t0, 0);
    fake.calls();
    core.watch("s", input("b", false), t0 + S);
    run(&core, &fake, t0, 1);
    assert!(fake.calls().is_empty(), "watching again changes nothing");
    core.watch("s", input("b", true), t0 + S * 2);
    run(&core, &fake, t0, 2);
    assert_eq!(fake.calls(), ["heads b"]);
}

#[test]
fn a_push_refreshes_at_once_and_a_commit_does_not() {
    let (core, fake, t0) = (core(), Fake::default(), Instant::now());
    fake.heads.lock().unwrap().insert("a".into(), vec![summary(1, "a", PrState::Open)]);
    let ahead = |n| SessionPrInput { ahead: Some(n), ..input("a", false) };
    core.watch("s", ahead(2), t0);
    run(&core, &fake, t0, 0);
    fake.calls();
    core.watch("s", ahead(3), t0 + S);
    run(&core, &fake, t0, 1);
    assert!(fake.calls().is_empty(), "a new commit is not a push");
    core.watch("s", ahead(0), t0 + S * 2);
    run(&core, &fake, t0, 2);
    assert_eq!(fake.calls(), ["heads a"]);
}

#[test]
fn merged_and_closed_pull_requests_are_never_polled_again() {
    let (core, fake, t0) = (core(), Fake::default(), Instant::now());
    fake.heads
        .lock()
        .unwrap()
        .insert("a".into(), vec![summary(1, "a", PrState::Merged), summary(2, "a", PrState::Closed)]);
    core.watch("s", input("a", true), t0);
    run(&core, &fake, t0, 0);
    fake.calls();
    assert_eq!(run(&core, &fake, t0, 3600), None, "nothing is ever due");
    assert!(fake.calls().is_empty());
    // Focusing it again does not read it either; a push does.
    core.watch("s", input("a", false), t0 + S * 3601);
    core.watch("s", input("a", true), t0 + S * 3602);
    run(&core, &fake, t0, 3602);
    assert!(fake.calls().is_empty());
    core.watch("s", SessionPrInput { ahead: Some(0), ..input("a", true) }, t0 + S * 3603);
    run(&core, &fake, t0, 3603);
    assert_eq!(fake.calls(), ["heads a"]);
}

#[test]
fn a_session_without_a_pull_request_keeps_being_asked() {
    let (core, fake, t0) = (core(), Fake::default(), Instant::now());
    core.watch("s", input("a", true), t0);
    run(&core, &fake, t0, 0);
    assert!(core.snapshot("s").unwrap().prs.is_empty());
    fake.calls();
    run(&core, &fake, t0, 30);
    assert_eq!(fake.calls(), ["heads a"]);
}

#[test]
fn linked_pull_requests_are_read_by_number_and_deduplicated_with_the_branch() {
    let (core, fake, t0) = (core(), Fake::default(), Instant::now());
    fake.numbers.lock().unwrap().insert(5, summary(5, "x", PrState::Open));
    fake.heads.lock().unwrap().insert("a".into(), vec![summary(5, "x", PrState::Open), summary(6, "a", PrState::Open)]);
    let link = PrLink {
        host: "github.com".into(),
        owner: "acme".into(),
        name: "mu".into(),
        number: 5,
        url: "https://github.com/acme/mu/pull/5".into(),
        source: LinkSource::Tool,
        linked_at: String::new(),
    };
    core.watch("s", SessionPrInput { links: vec![link], ..input("a", true) }, t0);
    run(&core, &fake, t0, 0);
    assert_eq!(fake.calls(), ["heads a", "prs [5]"]);
    let numbers: Vec<u64> = core.snapshot("s").unwrap().prs.iter().map(|p| p.number).collect();
    assert_eq!(numbers, [5, 6]);
}

#[test]
fn a_stack_is_derived_from_the_pull_requests() {
    let (core, fake, t0) = (core(), Fake::default(), Instant::now());
    let mut child = summary(2, "b", PrState::Open);
    child.base_ref = "a".into();
    fake.heads.lock().unwrap().insert("b".into(), vec![child, summary(1, "a", PrState::Open)]);
    core.watch("s", input("b", true), t0);
    run(&core, &fake, t0, 0);
    let s = core.snapshot("s").unwrap();
    assert_eq!((s.stacks.len(), s.stack_extra()), (1, 1));
}

#[test]
fn stack_rows_order_live_chains_and_keep_the_selected_stack_separate() {
    let root = summary(1, "a", PrState::Merged);
    let mut child = summary(4, "b", PrState::Open);
    child.base_ref = "a".into();
    let mut cross = summary(4, "c", PrState::Open);
    cross.repo = Repo::github("acme", "aardvark");
    cross.base_ref = "a".into();
    let mut tied = summary(2, "tied", PrState::Open);
    tied.updated_at = child.updated_at.clone();
    let older = summary(3, "older", PrState::Draft);
    let closed = summary(6, "closed", PrState::Closed);
    let s = SessionPrs::new(vec![older, tied, cross, root.clone(), closed, child.clone()]);
    let (rows, selected) = s.stack_rows(Some(5));
    assert!(rows.iter().all(|r| r.show_repo));
    assert_eq!(
        rows.iter().map(|r| (r.repo.name.as_str(), r.number, r.depth, r.current)).collect::<Vec<_>>(),
        [
            ("aardvark", 4, 0, false),
            ("mu", 1, 0, false),
            ("mu", 4, 1, true),
            ("mu", 2, 0, false),
            ("mu", 3, 0, false),
            ("mu", 6, 0, false),
        ]
    );
    assert!(s.stack_rows(Some(2)).1.is_empty());
    assert_eq!(selected, [root, child]);
}

#[test]
fn stack_rows_hide_a_lone_pr_and_skip_repo_labels_in_a_single_repo() {
    let a = summary(1, "a", PrState::Open);
    assert!(SessionPrs::new(vec![a.clone()]).stack_rows(Some(0)).0.is_empty());
    let (rows, selected) = SessionPrs::new(vec![a, summary(2, "b", PrState::Open)]).stack_rows(None);
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| !r.show_repo && !r.current));
    assert!(selected.is_empty());
}

#[test]
fn extra_counts_live_unstacked_prs_or_all_when_settled() {
    use super::SessionPrs;
    let mut stacked_child = summary(5, "b", PrState::Open);
    stacked_child.base_ref = "a".into();
    let stacked_root = summary(1, "a", PrState::Merged);
    let open_other = summary(3, "c", PrState::Open);
    let merged_other = summary(4, "d", PrState::Merged);

    let s = SessionPrs::new(vec![summary(1, "a", PrState::Open), open_other.clone()]);
    assert_eq!((s.stack_extra(), s.unstacked_extra(), s.extra()), (0, 1, 1));

    let s = SessionPrs::new(vec![summary(1, "a", PrState::Open), merged_other.clone()]);
    assert_eq!((s.stack_extra(), s.unstacked_extra(), s.extra()), (0, 0, 0));

    let s = SessionPrs::new(vec![stacked_root, stacked_child, open_other, merged_other.clone()]);
    assert_eq!((s.stack_extra(), s.unstacked_extra(), s.extra()), (1, 1, 2));

    let s = SessionPrs::new(vec![summary(1, "a", PrState::Merged), merged_other]);
    assert_eq!((s.stack_extra(), s.unstacked_extra(), s.extra()), (0, 1, 1));
}

#[test]
fn nothing_is_asked_while_rate_limited() {
    let (core, fake, t0) = (core(), Fake::default(), Instant::now());
    *fake.limited.lock().unwrap() = Some(S * 42);
    core.watch("s", input("a", true), t0);
    core.lookup(&RefKey::number(&repo(), 1), t0);
    assert_eq!(run(&core, &fake, t0, 0), Some(S * 42));
    assert!(fake.calls().is_empty());
    *fake.limited.lock().unwrap() = None;
    run(&core, &fake, t0, 42);
    assert_eq!(fake.calls().len(), 2);
}

#[test]
fn the_change_counter_moves_only_when_something_shown_changed() {
    let (core, fake, t0) = (core(), Fake::default(), Instant::now());
    let rx = core.changes();
    fake.heads.lock().unwrap().insert("a".into(), vec![summary(1, "a", PrState::Open)]);
    core.watch("s", input("a", true), t0);
    run(&core, &fake, t0, 0);
    let first = *rx.borrow();
    assert!(first > 0);
    run(&core, &fake, t0, 30);
    assert_eq!(*rx.borrow(), first, "the same answer again is not a change");
    fake.heads.lock().unwrap().insert("a".into(), vec![summary(1, "a", PrState::Merged)]);
    run(&core, &fake, t0, 60);
    assert!(*rx.borrow() > first);
}

#[test]
fn unavailable_means_no_lookups_and_no_work() {
    for a in [Availability::NoToken, Availability::Disabled] {
        let (core, fake, t0) = (Core::new(a), Fake::default(), Instant::now());
        core.watch("s", input("a", true), t0);
        assert_eq!(core.lookup(&RefKey::number(&repo(), 1), t0), RefState::Unknown);
        assert_eq!(run(&core, &fake, t0, 0), None);
        assert!(fake.calls().is_empty());
    }
}

#[test]
fn a_refused_token_turns_features_off_and_is_looked_for_again_once_a_minute() {
    let (core, fake, t0) = (core(), Fake::default(), Instant::now());
    *fake.unauthorized.lock().unwrap() = true;
    core.watch("s", input("a", true), t0);
    run(&core, &fake, t0, 0);
    assert_eq!(core.availability(), Availability::NoToken, "a pass that GitHub refused");
    assert_eq!(run(&core, &fake, t0, 1), None, "no work while there is no token");

    let minute = limits::TOKEN_RETRY;
    core.token_failed(t0);
    assert!(!core.token_due(t0 + minute - S), "not before the minute is over");
    assert!(core.token_due(t0 + minute), "asked for work after it: look again");
    assert!(!core.token_due(t0 + minute + S), "once per minute, however often it is asked");
    assert!(core.token_due(t0 + minute * 2 + S));
    core.set_availability(Availability::Ready);
    assert!(!core.token_due(t0 + minute * 10), "with a token there is nothing to look for");
}

#[test]
fn asking_for_work_without_a_token_wakes_the_worker_and_with_one_does_not() {
    let (t0, none) = (Instant::now(), Core::new(Availability::NoToken));
    let woken = |core: &Core| {
        mu_testutil::block_on(async { tokio::time::timeout(Duration::ZERO, core.wake.notified()).await.is_ok() })
    };
    none.watch("s", input("a", true), t0);
    assert!(woken(&none), "a session watched for the first time");
    none.watch("s", input("a", true), t0);
    assert!(woken(&none), "the same session watched again");
    none.lookup(&RefKey::number(&repo(), 1), t0);
    assert!(woken(&none), "a reference looked at");
    let off = Core::new(Availability::Disabled);
    off.lookup(&RefKey::number(&repo(), 1), t0);
    assert!(!woken(&off), "a service that is off has no worker to wake");
    let ready = Core::new(Availability::Ready);
    ready.lookup(&RefKey::number(&repo(), 1), t0);
    assert!(woken(&ready), "a reference queued wakes the worker, as it did");
    ready.watch("s", input("a", true), t0);
    assert!(woken(&ready));
    ready.watch("s", input("a", true), t0);
    assert!(!woken(&ready), "nothing changed");
}

fn lite(state: PrState, n: u64) -> Resolved {
    Resolved::Pr(PrLite { state, title: "t".into(), url: format!("https://github.com/acme/mu/pull/{n}") })
}

#[test]
fn references_are_batched_resolved_and_remembered() {
    let (core, fake, t0) = (core(), Fake::default(), Instant::now());
    fake.refs.lock().unwrap().insert(1, lite(PrState::Merged, 1));
    fake.refs.lock().unwrap().insert(
        2,
        Resolved::Issue(IssueLite {
            state: IssueState::Open,
            title: "i".into(),
            url: "https://github.com/acme/mu/issues/2".into(),
        }),
    );
    let key = |n| RefKey::number(&repo(), n);
    for n in 1..=3 {
        assert_eq!(core.lookup(&key(n), t0), RefState::Pending);
    }
    assert_eq!(core.lookup(&key(1), t0), RefState::Pending, "asking again does not queue it twice");
    run(&core, &fake, t0, 0);
    assert_eq!(fake.calls(), ["refs [1, 2, 3]"]);
    let kind = |n| match core.lookup(&key(n), t0) {
        RefState::Resolved(i) => Some(i.kind),
        s => {
            assert_eq!(s, RefState::Missing);
            None
        }
    };
    assert_eq!(
        (kind(1), kind(2), kind(3)),
        (Some(RefKind::Pr(PrState::Merged)), Some(RefKind::Issue(IssueState::Open)), None)
    );
    run(&core, &fake, t0, 1);
    assert!(fake.calls().is_empty(), "known references are not asked for again");
}

#[test]
fn the_reference_cache_is_bounded() {
    let (core, fake, t0) = (Core::with_cache(Availability::Ready, 8), Fake::default(), Instant::now());
    for n in 1..=40 {
        core.lookup(&RefKey::number(&repo(), n), t0);
        if n % 10 == 0 {
            run(&core, &fake, t0, 0);
        }
    }
    assert!(core.cached_refs() <= 8, "{}", core.cached_refs());
    // The most recent are still known.
    assert_eq!(core.lookup(&RefKey::number(&repo(), 40), t0), RefState::Missing);
}

#[test]
fn a_failed_lookup_is_retried_after_a_wait_and_a_stale_one_is_refreshed() {
    let (core, fake, t0) = (core(), Fake::default(), Instant::now());
    let key = RefKey::number(&repo(), 1);
    *fake.fail.lock().unwrap() = true;
    core.lookup(&key, t0);
    run(&core, &fake, t0, 0);
    assert_eq!(fake.calls().len(), 1);
    let wait = limits::REF_RETRY;
    assert_eq!(core.lookup(&key, t0 + wait - S), RefState::Pending);
    run(&core, &fake, t0, 0);
    assert!(fake.calls().is_empty(), "not before the wait is over");
    *fake.fail.lock().unwrap() = false;
    fake.refs.lock().unwrap().insert(1, lite(PrState::Open, 1));
    let later = t0 + wait;
    assert_eq!(core.lookup(&key, later), RefState::Pending);
    mu_testutil::block_on(pump(&core, &fake, later));
    assert!(matches!(core.lookup(&key, later), RefState::Resolved(_)));
    fake.calls();
    // The PR merged: after the TTL the old state shows while the new one is fetched.
    fake.refs.lock().unwrap().insert(1, lite(PrState::Merged, 1));
    let stale = later + limits::REF_TTL;
    assert!(matches!(core.lookup(&key, stale), RefState::Resolved(i) if i.kind == RefKind::Pr(PrState::Open)));
    mu_testutil::block_on(pump(&core, &fake, stale));
    assert_eq!(fake.calls(), ["refs [1]"]);
    assert!(matches!(core.lookup(&key, stale), RefState::Resolved(i) if i.kind == RefKind::Pr(PrState::Merged)));
}

#[test]
fn a_commit_exists_when_local_git_has_it() {
    let dir = mu_testutil::repo();
    let sha = mu_testutil::sh(&dir, &["rev-parse", "HEAD"]).trim().to_string();
    let (core, fake, t0) = (core(), Fake::default(), Instant::now());
    let key = |sha: &str| RefKey::sha(dir.path().to_path_buf(), &repo(), sha);
    let missing = "0123456789abcdef";
    core.lookup(&key(&sha[..9]), t0);
    core.lookup(&key(missing), t0);
    run(&core, &fake, t0, 0);
    assert_eq!(fake.calls(), Vec::<String>::new(), "commits are never asked of GitHub");
    match core.lookup(&key(&sha[..9]), t0) {
        RefState::Resolved(i) => {
            assert_eq!(i.kind, RefKind::Commit);
            assert_eq!(i.url, format!("https://github.com/acme/mu/commit/{}", &sha[..9]));
        }
        s => panic!("{s:?}"),
    }
    assert_eq!(core.lookup(&key(missing), t0), RefState::Missing);
}

#[test]
fn the_scope_asks_the_service_and_names_the_known_repos() {
    let svc = PrService::disabled();
    let scope = svc.scope(Some(repo()), None);
    assert_eq!(scope.session_repo(), Some(repo()));
    assert_eq!(scope.lookup(&RefKey::number(&repo(), 1)), RefState::Unknown, "a disabled service resolves nothing");
    svc.watch("s", SessionPrInput { repo: Some(Repo::github("o", "lib")), ..Default::default() });
    svc.set_known_repos(&[Repo::github("o", "lib"), Repo::github("O", "LIB")]);
    assert_eq!(scope.known_repos(), [Repo::github("o", "lib")], "the same repo twice is one");
}
