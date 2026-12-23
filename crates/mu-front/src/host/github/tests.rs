use super::*;
use mu_github::fake::{Fake, Resp};
use mu_github::{PrFile, Token};
use serde_json::json;

fn client(fake: &Fake) -> Client {
    Client::with_api(Token::new("tok").unwrap(), &fake.url).unwrap()
}

fn args(action: WriteAction, confirm: bool) -> WriteArgs {
    WriteArgs { repo: "acme/widget".into(), number: 7, head_sha: Some("abc".into()), action, confirm }
}

/// Answers the detail read with one open pull request at `abc`; anything else is recorded as a write.
fn host() -> impl Fn(&mu_github::fake::Req) -> Resp + Send + Sync + 'static {
    |req| {
        let body = req.json();
        let query = body["query"].as_str().unwrap_or_default();
        if query.contains("viewerLatestReview") {
            return Resp::ok(
                &json!({"data":{"viewer":{"login":"me"},"repository":{"pullRequest":{
                    "number":7,"state":"OPEN","id":"PR_7","headRefOid":"abc",
                    "reviewThreads":{"nodes":[{"id":"thread","path":"a.rs","line":3,"diffSide":"RIGHT","isResolved":false,"comments":{"nodes":[]}}]}
                }}}})
                .to_string(),
            );
        }
        Resp::ok(
            r#"{"data":{"addPullRequestReview":{"clientMutationId":null},"addPullRequestReviewThreadReply":{"clientMutationId":null},"submitPullRequestReview":{"clientMutationId":null},"resolveReviewThread":{"clientMutationId":null}}}"#,
        )
    }
}

fn writes(fake: &Fake) -> Vec<String> {
    fake.requests()
        .into_iter()
        .filter(|r| r.method != "POST" || r.path != "/graphql" || !r.body.contains("viewerLatestReview"))
        .map(|r| format!("{} {}", r.method, r.path))
        .collect()
}

#[tokio::test]
async fn nothing_is_written_until_the_client_confirms() {
    let fake = Fake::start(host()).await;
    let c = client(&fake);
    let actions = [
        WriteAction::Comment { body: "hello".into() },
        WriteAction::LineComment {
            path: "a.rs".into(),
            line: 3,
            side: Side::Right,
            start_line: None,
            body: "x".into(),
        },
        WriteAction::ReplyThread { thread: "thread".into(), body: "r".into() },
        WriteAction::ResolveThread { thread: "thread".into(), resolved: true },
        WriteAction::SubmitReview { verdict: Verdict::Approve, body: String::new() },
        WriteAction::DiscardPending,
    ];
    for action in actions {
        let reply = write(&c, args(action, false)).await.unwrap();
        assert!(!reply.done, "{reply:?}");
        assert!(reply.summary.contains("acme/widget#7"), "{reply:?}");
    }
    assert!(fake.requests().is_empty(), "an unconfirmed call reached GitHub: {:?}", fake.requests());
}

#[tokio::test]
async fn a_confirmed_write_checks_the_head_and_the_thread_before_it_writes() {
    let fake = Fake::start(host()).await;
    let c = client(&fake);
    let mut stale = args(WriteAction::Comment { body: "hello".into() }, true);
    stale.head_sha = Some("old".into());
    assert!(write(&c, stale).await.unwrap_err().contains("new commits"));
    let missing = args(WriteAction::ResolveThread { thread: "gone".into(), resolved: true }, true);
    assert!(write(&c, missing).await.unwrap_err().contains("not on this pull request"));
    assert_eq!(writes(&fake), Vec::<String>::new(), "a refused write must not reach GitHub");

    let done = write(&c, args(WriteAction::Comment { body: " hello ".into() }, true)).await.unwrap();
    assert!(done.done);
    write(&c, args(WriteAction::ReplyThread { thread: "thread".into(), body: "r".into() }, true)).await.unwrap();
    write(&c, args(WriteAction::SubmitReview { verdict: Verdict::RequestChanges, body: "fix it".into() }, true))
        .await
        .unwrap();
    let w = writes(&fake);
    assert_eq!(w.len(), 3, "{w:?}");
    assert_eq!(w[0], "POST /repos/acme/widget/issues/7/comments");
    let comment = fake.requests().into_iter().find(|r| r.path.ends_with("/comments")).unwrap();
    assert_eq!(comment.json(), json!({"body":"hello"}));
    let review = fake.requests().into_iter().last().unwrap().json();
    assert_eq!(review["variables"]["input"]["event"], "REQUEST_CHANGES");
    assert_eq!(review["variables"]["input"]["pullRequestId"], "PR_7");
}

#[test]
fn arguments_are_checked_for_shape_before_anything_is_sent() {
    let ok = |a: WriteAction| args(a, true).validated();
    assert!(ok(WriteAction::Comment { body: "  ".into() }).is_err());
    assert!(ok(WriteAction::Comment { body: "x".repeat(BODY_MAX + 1) }).is_err());
    assert!(ok(WriteAction::Comment { body: "a\u{7}b".into() }).is_err());
    assert!(ok(WriteAction::SubmitReview { verdict: Verdict::RequestChanges, body: "".into() }).is_err());
    assert!(ok(WriteAction::SubmitReview { verdict: Verdict::Approve, body: "".into() }).is_ok());
    let line = |line, start_line| WriteAction::LineComment {
        path: "a.rs".into(),
        line,
        side: Side::Left,
        start_line,
        body: "b".into(),
    };
    assert!(ok(line(0, None)).is_err());
    assert!(ok(line(4, Some(5))).is_err());
    assert!(ok(line(4, Some(2))).is_ok());
    for repo in ["", "a", "a/", "/b", "a/b/c", "a b/c", "a/b;c", "../x"] {
        assert!(parse_slug(repo).is_err(), "{repo:?}");
    }
    assert_eq!(parse_slug("acme/my-repo.rs").unwrap().slug(), "acme/my-repo.rs");
    let mut zero = args(WriteAction::DiscardPending, true);
    zero.number = 0;
    assert!(zero.validated().is_err());
    let feed = |q: &str| PrsArgs { feed: Feed::Search { query: q.into() }, cwd: None, limit: Some(500), cursor: None };
    assert_eq!(feed("is:pr x").validated().unwrap().limit, Some(LIST_MAX));
    assert!(feed("a\nb").validated().is_err());
}

#[test]
fn large_patches_are_cut_at_a_line_and_say_so() {
    let (kept, cut) = clip_patch("@@ -1 +1 @@\n-a\n+bb\n+ccc", 20);
    assert!(cut);
    assert_eq!(kept, "@@ -1 +1 @@\n-a\n+bb");
    assert_eq!(clip_patch("short", 20), ("short".into(), false));
    let (kept, cut) = clip_patch("é\nééé", 4);
    assert!(cut && kept == "é", "{kept:?}");

    let file = |name: &str, patch: Option<String>| PrFile {
        filename: name.into(),
        previous_filename: None,
        additions: 1,
        deletions: 0,
        patch,
        blob_url: String::new(),
    };
    let big = "+x\n".repeat(PATCH_FILE_MAX);
    let files = PrFiles {
        files: (0..12).map(|i| file(&format!("f{i}"), Some(big.clone()))).chain([file("bin", None)]).collect(),
        truncated: false,
    };
    let reply = diff_reply("abc".into(), files);
    assert!(reply.truncated);
    assert!(reply.files[0].patch_truncated && reply.files[0].patch.as_ref().unwrap().len() <= PATCH_FILE_MAX);
    let total: usize = reply.files.iter().filter_map(|f| f.patch.as_ref()).map(String::len).sum();
    assert!(total <= PATCH_TOTAL_MAX, "{total}");
    assert!(reply.files[11].patch_truncated);
    assert!(reply.files[12].patch.is_none() && !reply.files[12].patch_truncated);
}

/// What the fake pull request #7 is like.
#[derive(Clone, Copy, Default)]
struct World {
    state: &'static str,
    draft: bool,
    behind: bool,
    queue: bool,
    auto: bool,
    /// Requests whose path ends so are refused.
    refuse: &'static str,
}

fn node(number: u64, head: &str, base: &str, sha: &str, w: World) -> serde_json::Value {
    let state = if w.state.is_empty() { "OPEN" } else { w.state };
    json!({
        "repository": {"name": "widget", "owner": {"login": "acme"}},
        "number": number, "title": format!("pr {number}"), "url": format!("https://github.com/acme/widget/pull/{number}"),
        "state": state, "isDraft": w.draft, "headRefName": head, "baseRefName": base, "headRefOid": sha,
        "mergeable": "MERGEABLE", "mergeStateStatus": if w.behind { "BEHIND" } else { "CLEAN" },
        "updatedAt": "2026-01-01T00:00:00Z"
    })
}

#[tokio::test]
async fn linked_pull_request_summaries_batch_by_repo_and_keep_link_order() {
    let fake = Fake::start(|req| {
        let repo = match req.json()["variables"]["n"].as_str() {
            Some("widget") => json!({
                "p0": {"number": 7, "state": "MERGED"},
                "p1": null,
                "p2": {"number": 8, "state": "OPEN", "isDraft": true}
            }),
            Some("other") => json!({"p0": {"number": 7, "state": "CLOSED"}}),
            _ => serde_json::Value::Null,
        };
        Resp::ok(&json!({"data": {"repository": repo}}).to_string())
    })
    .await;
    let link = |repo: &str, number| PrArgs { repo: repo.into(), number };
    let links = vec![
        link("acme/widget", 7),
        link("acme/other", 7),
        link("ACME/WIDGET", 7),
        link("acme/widget", 99),
        link("acme/gone", 7),
        link("acme/widget", 8),
    ];
    let rows = summaries(&client(&fake), PrSummariesArgs { links }).await.unwrap();
    assert_eq!(
        rows.iter().map(|pr| (pr.repo.name.as_str(), pr.number, pr.state)).collect::<Vec<_>>(),
        [("widget", 7, PrState::Merged), ("other", 7, PrState::Closed), ("widget", 8, PrState::Draft)]
    );
    let requests = fake.requests();
    assert_eq!(requests.len(), 3, "one query per repo");
    let bodies: Vec<_> = requests.iter().map(|req| req.json()).collect();
    let widget = bodies.iter().find(|body| body["variables"]["n"] == "widget").unwrap();
    assert_eq!(widget["variables"], json!({"o": "acme", "n": "widget", "k0": 7, "k1": 99, "k2": 8}));
    assert!(bodies.iter().all(|body| body["query"].as_str().unwrap().contains("p0:pullRequest(number:")));
}

#[tokio::test]
async fn linked_pull_request_summaries_validate_the_batch_before_querying_github() {
    let fake = Fake::start(|_| Resp::new(500, "unexpected request")).await;
    let c = client(&fake);
    let link = PrArgs { repo: "acme/widget".into(), number: 7 };
    for links in [
        vec![link.clone(), PrArgs { number: 0, ..link.clone() }],
        vec![PrArgs { number: i32::MAX as u64 + 1, ..link.clone() }],
        vec![PrArgs { repo: "https://github.com/acme/widget".into(), ..link.clone() }],
        vec![link; mu_base::prlink::MAX_LINKS_PER_SESSION + 1],
    ] {
        assert!(summaries(&c, PrSummariesArgs { links }).await.is_err());
    }
    assert!(summaries(&c, PrSummariesArgs { links: Vec::new() }).await.unwrap().is_empty());
    assert!(fake.requests().is_empty());
}

fn detail_reply(number: u64, w: World) -> Resp {
    let (head, base, sha) = match number {
        8 => ("b", "a", "bb"),
        _ => ("a", "main", "aa"),
    };
    let mut pr = node(number, head, base, sha, w);
    let extra = json!({
        "id": format!("PR_{number}"), "body": "body", "viewerDidAuthor": true,
        "headRepository": {"nameWithOwner": "acme/widget"}, "headRef": {"id": "ref"},
        "autoMergeRequest": w.auto.then(|| json!({"mergeMethod": "SQUASH"})),
        "mergeQueue": w.queue.then(|| json!({"id": "Q"})),
        "comments": {"nodes": [{"id": "IC", "databaseId": 5, "author": {"login": "me"}, "body": "c",
            "viewerCanUpdate": true, "viewerCanDelete": true}]},
        "reviews": {"nodes": [{"databaseId": 9, "state": "APPROVED", "author": {"login": "x"}, "submittedAt": "2026"}]},
        "checks": {"nodes": [{"commit": {"statusCheckRollup": {"contexts": {"nodes": [
            {"__typename": "CheckRun", "name": "test", "status": "COMPLETED", "conclusion": "FAILURE"}]}}}}]},
        "viewerLatestReview": {"state": "PENDING", "id": "PRR", "comments": {"totalCount": 1}},
        "reviewThreads": {"nodes": [{"id": "T", "path": "a.rs", "line": 3, "diffSide": "RIGHT", "comments": {"nodes": [
            {"id": "PC", "state": "PENDING", "body": "draft", "pullRequestReview": {"id": "PRR"}}]}}]}
    });
    pr.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    Resp::ok(
        &json!({"data": {"viewer": {"login": "me"}, "repository": {
            "viewerPermission": "ADMIN", "squashMergeAllowed": true, "autoMergeAllowed": true,
            "squashMergeCommitMessage": "PR_BODY", "pullRequest": pr}}})
        .to_string(),
    )
}

/// A GitHub holding the stack #7 (a into main) and #8 (b into a); `w` shapes #7.
fn github(w: World) -> impl Fn(&mu_github::fake::Req) -> Resp + Send + Sync + 'static {
    move |req| {
        if !w.refuse.is_empty() && req.path.ends_with(w.refuse) {
            return Resp::new(405, r#"{"message":"not allowed"}"#);
        }
        let body = req.json();
        let query = body["query"].as_str().unwrap_or_default();
        let number = body["variables"]["k"].as_u64().or_else(|| body["variables"]["k0"].as_u64()).unwrap_or(7);
        let data = |v: serde_json::Value| Resp::ok(&json!({ "data": v }).to_string());
        let stack = || [node(7, "a", "main", "aa", w), node(8, "b", "a", "bb", World::default())];
        if req.path == "/graphql" {
            if query.contains("viewerLatestReview") {
                return detail_reply(number, w);
            }
            if let Some(mutation) = query.strip_prefix("mutation").and_then(|q| q.split_once('{')) {
                let name = mutation.1.split('(').next().unwrap().to_owned();
                return data(json!({ name: {"clientMutationId": null, "pullRequest": {"id": "PR"}} }));
            }
            if query.contains("search(query:$q") {
                return data(json!({"search": {"nodes": stack()}}));
            }
            if query.contains("p0:pullRequest") {
                return data(json!({"repository": {"p0": stack()[usize::from(number == 8)]}}));
            }
            if query.contains("qualifiedName") {
                return data(
                    json!({"repository": {"ref": {"target": {"oid": "aa"}}, "pullRequests": {"totalCount": 0}}}),
                );
            }
            return data(json!({"repository": {"pullRequest": {"id": "PR_7", "reviews": {"nodes": []}}}}));
        }
        match req.path.split('?').next().unwrap() {
            "/repos/acme/widget" => Resp::ok(r#"{"default_branch":"main"}"#),
            "/repos/acme/widget/actions/runs" => Resp::ok(
                r#"{"workflow_runs":[{"id":1,"workflow_id":1,"conclusion":"failure"},{"id":2,"workflow_id":2,"conclusion":"failure"}]}"#,
            ),
            _ => Resp::ok("{}"),
        }
    }
}

fn mutations(fake: &Fake) -> Vec<String> {
    fake.requests()
        .into_iter()
        .filter_map(|r| {
            if r.path == "/graphql" {
                let q = r.json()["query"].as_str().unwrap_or_default().to_owned();
                let name = q.strip_prefix("mutation")?.split_once('{')?.1.split('(').next()?.to_owned();
                Some(name)
            } else {
                (r.method != "GET").then(|| format!("{} {}", r.method, r.path))
            }
        })
        .collect()
}

fn on_seven(action: WriteAction, confirm: bool) -> WriteArgs {
    WriteArgs { head_sha: Some("aa".into()), ..args(action, confirm) }
}

fn stack_merge(confirm: bool) -> WriteArgs {
    let step = |number, sha: &str| StackStepArg { number, head_sha: sha.into() };
    let action = WriteAction::MergeStack {
        method: MergeMethod::Squash,
        base: "main".into(),
        steps: vec![step(7, "aa"), step(8, "bb")],
    };
    on_seven(action, confirm)
}

#[tokio::test]
async fn every_management_write_previews_refuses_a_stale_head_and_then_writes() {
    use WriteAction as A;
    let open = World::default();
    let merge = A::Merge { method: MergeMethod::Squash, title: Some("T".into()), message: None, delete_branch: true };
    let cases: Vec<(A, World, &[&str])> = vec![
        (merge, open, &["PUT /repos/acme/widget/pulls/7/merge", "DELETE /repos/acme/widget/git/refs/heads/a"]),
        (
            A::EnableAutoMerge { method: MergeMethod::Squash, title: None, message: None },
            open,
            &["enablePullRequestAutoMerge"],
        ),
        (A::DisableAutoMerge, World { auto: true, ..open }, &["disablePullRequestAutoMerge"]),
        (A::Enqueue, World { queue: true, ..open }, &["enqueuePullRequest"]),
        (A::UpdateBranch, World { behind: true, ..open }, &["PUT /repos/acme/widget/pulls/7/update-branch"]),
        (A::DeleteBranch, World { state: "MERGED", ..open }, &["DELETE /repos/acme/widget/git/refs/heads/a"]),
        (A::Close, open, &["PATCH /repos/acme/widget/pulls/7"]),
        (A::Reopen, World { state: "CLOSED", ..open }, &["PATCH /repos/acme/widget/pulls/7"]),
        (A::MarkReady, World { draft: true, ..open }, &["markPullRequestReadyForReview"]),
        (A::ConvertToDraft, open, &["convertPullRequestToDraft"]),
        (A::Edit { title: "New".into(), body: "body".into() }, open, &["PATCH /repos/acme/widget/pulls/7"]),
        (A::EditComment { id: 5, body: "n".into() }, open, &["PATCH /repos/acme/widget/issues/comments/5"]),
        (A::DeleteComment { id: 5 }, open, &["DELETE /repos/acme/widget/issues/comments/5"]),
        (A::EditPendingComment { id: "PC".into(), body: "n".into() }, open, &["updatePullRequestReviewComment"]),
        (A::DeletePendingComment { id: "PC".into() }, open, &["deletePullRequestReviewComment"]),
        (
            A::DismissReview { review: 9, message: "stale".into() },
            open,
            &["PUT /repos/acme/widget/pulls/7/reviews/9/dismissals"],
        ),
        (
            A::RerunFailedChecks,
            open,
            &[
                "POST /repos/acme/widget/actions/runs/1/rerun-failed-jobs",
                "POST /repos/acme/widget/actions/runs/2/rerun-failed-jobs",
            ],
        ),
        (A::SetViewed { path: "a.rs".into(), viewed: true }, open, &["markFileAsViewed"]),
    ];
    for (action, world, expected) in cases {
        let fake = Fake::start(github(world)).await;
        let c = client(&fake);
        let preview = write(&c, on_seven(action.clone(), false)).await.unwrap();
        assert!(!preview.done && preview.summary.contains("acme/widget#7"), "{preview:?}");
        assert!(fake.requests().is_empty(), "{action:?} reached GitHub unconfirmed");
        let mut stale = on_seven(action.clone(), true);
        stale.head_sha = Some("01d".into());
        assert!(write(&c, stale).await.unwrap_err().contains("new commits"), "{action:?}");
        assert!(mutations(&fake).is_empty(), "{action:?} wrote over a stale head");
        let done = write(&c, on_seven(action.clone(), true)).await.unwrap_or_else(|e| panic!("{action:?}: {e}"));
        assert!(done.done && !done.partial, "{action:?}: {done:?}");
        assert_eq!(mutations(&fake), expected, "{action:?}");
    }
}

#[tokio::test]
async fn a_merge_says_it_deletes_the_branch_and_reports_when_it_could_not() {
    let fake = Fake::start(github(World { refuse: "/git/refs/heads/a", ..World::default() })).await;
    let c = client(&fake);
    let action = WriteAction::Merge { method: MergeMethod::Squash, title: None, message: None, delete_branch: true };
    let preview = write(&c, on_seven(action.clone(), false)).await.unwrap();
    assert!(preview.summary.contains("squash") && preview.summary.contains("branch is then deleted"), "{preview:?}");
    let done = write(&c, on_seven(action, true)).await.unwrap();
    assert!(done.done && done.partial, "{done:?}");
    assert!(done.summary.starts_with("Merged acme/widget#7, but could not delete"), "{done:?}");
}

#[tokio::test]
async fn a_rerun_that_stops_midway_is_partial() {
    let fake = Fake::start(github(World { refuse: "/runs/2/rerun-failed-jobs", ..World::default() })).await;
    let done = write(&client(&fake), on_seven(WriteAction::RerunFailedChecks, true)).await.unwrap();
    assert!(done.partial && done.summary.starts_with("Started 1 failed run(s)"), "{done:?}");
}

#[tokio::test]
async fn a_stack_is_listed_bottom_first_and_merged_in_that_order() {
    let fake = Fake::start(github(World::default())).await;
    let c = client(&fake);
    let found = stack(&c, PrArgs { repo: "acme/widget".into(), number: 7 }).await.unwrap();
    assert_eq!(found.members.iter().map(|m| (m.pr.number, m.depth)).collect::<Vec<_>>(), [(7, 0), (8, 1)]);
    assert_eq!((found.base.as_str(), found.merge_blocked, found.rebase_number), ("main", None, Some(7)));
    assert!(found.rebase_prompt.unwrap().starts_with("Rebase the stack #7 › #8 onto main"));

    let preview = write(&c, stack_merge(false)).await.unwrap();
    for part in ["acme/widget#7", "#7, #8", "main", "squash"] {
        assert!(preview.summary.contains(part), "{preview:?}");
    }
    let mut stale = stack_merge(true);
    if let WriteAction::MergeStack { steps, .. } = &mut stale.action {
        steps[1].head_sha = "cc".into();
    }
    assert!(write(&c, stale).await.unwrap_err().contains("new commits"));
    assert!(mutations(&fake).is_empty());

    let done = write(&c, stack_merge(true)).await.unwrap();
    assert!(done.done && !done.partial, "{done:?}");
    assert_eq!(
        mutations(&fake),
        [
            "PUT /repos/acme/widget/pulls/7/merge",
            "PATCH /repos/acme/widget/pulls/8",
            "PUT /repos/acme/widget/pulls/8/merge"
        ]
    );
}

#[tokio::test]
async fn a_stack_merge_that_stops_says_what_merged() {
    let fake = Fake::start(github(World { refuse: "/pulls/8/merge", ..World::default() })).await;
    let done = write(&client(&fake), stack_merge(true)).await.unwrap();
    assert!(done.done && done.partial, "{done:?}");
    assert!(done.summary.starts_with("Merged #7. Stopped at #8"), "{done:?}");

    let fake = Fake::start(github(World { refuse: "/pulls/7/merge", ..World::default() })).await;
    let why = write(&client(&fake), stack_merge(true)).await.unwrap_err();
    assert!(why.starts_with("Nothing was merged. Stopped at #7"), "{why}");
}

#[test]
fn writes_that_move_branches_or_start_runs_need_the_head() {
    for action in [
        WriteAction::Merge { method: MergeMethod::Merge, title: None, message: None, delete_branch: false },
        WriteAction::UpdateBranch,
        WriteAction::DeleteBranch,
        WriteAction::RerunFailedChecks,
        stack_merge(true).action,
    ] {
        let mut a = on_seven(action.clone(), true);
        a.head_sha = None;
        assert!(a.validated().is_err(), "{action:?}");
    }
    let titled = WriteAction::Merge {
        method: MergeMethod::Rebase,
        title: Some("T".into()),
        message: None,
        delete_branch: false,
    };
    assert!(on_seven(titled, true).validated().is_err());
}

#[tokio::test]
async fn every_feed_pages_with_the_cursor_of_the_page_before() {
    let fake = Fake::start(|req| {
        let body = req.json();
        if body["query"] == "{viewer{login}}" {
            return Resp::ok(r#"{"data":{"viewer":{"login":"me"}}}"#);
        }
        let first = body["variables"]["cursor"].is_null();
        let number = if first { 1 } else { 2 };
        Resp::ok(
            &json!({"data": {"search": {
                "pageInfo": {"hasNextPage": first, "endCursor": "c1"},
                "nodes": [node(number, "h", "main", "aa", World::default())]}}})
            .to_string(),
        )
    })
    .await;
    let c = client(&fake);
    for feed in [
        Feed::Authored,
        Feed::ReviewRequested,
        Feed::Repo { repo: Some("acme/widget".into()) },
        Feed::Search { query: "x".into() },
    ] {
        let page = |cursor| PrsArgs { feed: feed.clone(), cwd: None, limit: None, cursor };
        let one = prs(&c, page(None)).await.unwrap();
        assert_eq!((one.prs[0].number, one.next_cursor.as_deref()), (1, Some("c1")), "{feed:?}");
        let two = prs(&c, page(one.next_cursor)).await.unwrap();
        assert_eq!((two.prs[0].number, two.next_cursor), (2, None), "{feed:?}");
    }
    let bad = PrsArgs { feed: Feed::Authored, cwd: None, limit: None, cursor: Some("a b".into()) };
    assert!(prs(&c, bad).await.is_err());
}

#[tokio::test]
async fn a_check_log_follows_the_redirect_without_the_token_and_keeps_the_tail() {
    let fake = Fake::start(|req| {
        let lines = |n: u32| (1..=n).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n");
        match req.path.as_str() {
            "/blob/long" => Resp::ok(&lines(250)),
            "/blob/short" => Resp::ok(&lines(2)),
            path => {
                let which = if path.contains("/jobs/1/") { "long" } else { "short" };
                let host = req.header("host").unwrap();
                Resp::new(302, "").header("Location", &format!("http://{host}/blob/{which}"))
            }
        }
    })
    .await;
    let c = client(&fake);
    let log = |job_id| check_log(&c, CheckLogArgs { repo: "acme/widget".into(), job_id });
    let long = log(1).await.unwrap();
    assert!(long.truncated && long.log.starts_with("line 51\n") && long.log.ends_with("line 250"), "{long:?}");
    let short = log(2).await.unwrap();
    assert_eq!((short.log.as_str(), short.truncated), ("line 1\nline 2", false));
    assert!(
        fake.requests().iter().filter(|r| r.path.starts_with("/blob")).all(|r| r.header("authorization").is_none())
    );
}
