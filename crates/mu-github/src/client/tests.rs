use super::*;
use crate::fake::{Fake, Req, Resp};
use std::sync::atomic::{AtomicUsize, Ordering};

fn repo() -> Repo {
    Repo::github("acme", "widget")
}

fn client(fake: &Fake) -> Client {
    Client::with_api(Token::new("tok").unwrap(), &fake.url).unwrap()
}

fn pr_node(n: u64, head: &str, base: &str, state: &str, sha: &str) -> String {
    format!(
        r#"{{"number":{n},"title":"PR {n}","url":"https://github.com/acme/widget/pull/{n}","state":"{state}","isDraft":false,
        "headRefName":"{head}","headRepositoryOwner":{{"login":"acme"}},"baseRefName":"{base}","headRefOid":"{sha}","mergeable":"MERGEABLE","mergeStateStatus":"CLEAN",
        "reviewDecision":"APPROVED","updatedAt":"2026-01-0{n}T00:00:00Z",
        "commits":{{"nodes":[{{"commit":{{"statusCheckRollup":{{"state":"SUCCESS"}}}}}}]}}}}"#
    )
}

fn data(body: &str) -> Resp {
    Resp::ok(&format!(r#"{{"data":{body}}}"#))
}

#[tokio::test]
async fn heads_are_one_aliased_query_with_variables() {
    let fake = Fake::start(|_| {
        data(&format!(
            r#"{{"repository":{{"h0":{{"nodes":[{}]}},"h1":{{"nodes":[]}}}}}}"#,
            pr_node(1, "feat", "main", "OPEN", "aaa")
        ))
    })
    .await;
    let got = client(&fake).prs_for_heads(&repo(), &["feat".into(), "other".into()]).await.unwrap();
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].0, "feat");
    assert_eq!(got[0].1[0].number, 1);
    assert_eq!(got[0].1[0].state, PrState::Open);
    assert_eq!(got[0].1[0].checks, ChecksRollup::Passing);
    assert_eq!(got[0].1[0].review, ReviewDecision::Approved);
    assert_eq!(got[0].1[0].mergeable, Mergeable::Clean);
    assert!(got[1].1.is_empty());

    let reqs = fake.requests();
    assert_eq!(reqs.len(), 1);
    assert_eq!((reqs[0].method.as_str(), reqs[0].path.as_str()), ("POST", "/graphql"));
    assert_eq!(reqs[0].header("authorization"), Some("Bearer tok"));
    let body = reqs[0].json();
    let q = body["query"].as_str().unwrap();
    assert!(q.contains("h0:pullRequests(headRefName:$b0") && q.contains("h1:pullRequests(headRefName:$b1"), "{q}");
    assert_eq!(body["variables"], json!({"o":"acme","n":"widget","b0":"feat","b1":"other"}));
}

#[tokio::test]
async fn a_fork_pr_with_the_same_branch_name_is_not_the_branchs() {
    let fork = pr_node(2, "feat", "main", "OPEN", "bbb").replace(r#""login":"acme""#, r#""login":"stranger""#);
    let deleted = pr_node(3, "feat", "main", "OPEN", "ccc").replace(r#"{"login":"acme"}"#, "null");
    let fake = Fake::start(move |_| {
        data(&format!(
            r#"{{"repository":{{"h0":{{"nodes":[{fork},{},{deleted}]}}}}}}"#,
            pr_node(1, "feat", "main", "OPEN", "aaa").replace(r#""login":"acme""#, r#""login":"Acme""#)
        ))
    })
    .await;
    let got = client(&fake).prs_for_heads(&repo(), &["feat".into()]).await.unwrap();
    assert_eq!(got[0].1.iter().map(|p| p.number).collect::<Vec<_>>(), [1]);
}

#[tokio::test]
async fn prs_by_number_align_with_input() {
    let fake = Fake::start(|_| {
        data(&format!(
            r#"{{"repository":{{"p0":{},"p1":null,"p2":{}}}}}"#,
            pr_node(1, "a", "main", "MERGED", "s1"),
            pr_node(3, "c", "b", "CLOSED", "s3")
        ))
    })
    .await;
    let got = client(&fake).prs(&repo(), &[1, 2, 3]).await.unwrap();
    assert_eq!(got[0].as_ref().unwrap().state, PrState::Merged);
    assert!(got[1].is_none());
    assert_eq!(got[2].as_ref().unwrap().state, PrState::Closed);
    assert_eq!(fake.requests().len(), 1);
    assert_eq!(fake.requests()[0].json()["variables"]["k2"], 3);
}

#[tokio::test]
async fn drafts_and_conflicts_are_mapped() {
    let node = r#"{"number":4,"title":"t","url":"u","state":"OPEN","isDraft":true,"headRefName":"h","baseRefName":"b","headRefOid":"x",
        "mergeable":"CONFLICTING","mergeStateStatus":"DIRTY","reviewDecision":null,"updatedAt":"z","commits":{"nodes":[]}}"#;
    let fake = Fake::start(move |_| data(&format!(r#"{{"repository":{{"p0":{node}}}}}"#))).await;
    let pr = client(&fake).prs(&repo(), &[4]).await.unwrap().remove(0).unwrap();
    assert_eq!(
        (pr.state, pr.mergeable, pr.checks, pr.review),
        (PrState::Draft, Mergeable::Conflicts, ChecksRollup::None, ReviewDecision::None)
    );
}

#[tokio::test]
async fn references_resolve_across_repos_in_one_request() {
    let fake = Fake::start(|_| {
        data(
            r#"{"r0":{"issueOrPullRequest":{"__typename":"PullRequest","state":"MERGED","isDraft":false,"title":"A","url":"u0"}},
                "r1":{"issueOrPullRequest":{"__typename":"Issue","state":"CLOSED","stateReason":"NOT_PLANNED","title":"B","url":"u1"}},
                "r2":{"issueOrPullRequest":null},
                "r3":null,
                "r4":{"issueOrPullRequest":{"__typename":"Issue","state":"CLOSED","stateReason":"COMPLETED","title":"C","url":"u4"}},
                "r5":{"issueOrPullRequest":{"__typename":"Issue","state":"OPEN","stateReason":null,"title":"D","url":"u5"}}}"#,
        )
    })
    .await;
    let refs: Vec<(Repo, u64)> = vec![
        (repo(), 1),
        (Repo::github("other", "lib"), 2),
        (repo(), 3),
        (Repo::github("gone", "repo"), 4),
        (repo(), 5),
        (repo(), 6),
    ];
    let got = client(&fake).resolve_refs(&refs).await.unwrap();
    assert_eq!(got[0], Resolved::Pr(PrLite { state: PrState::Merged, title: "A".into(), url: "u0".into() }));
    assert_eq!(
        got[1],
        Resolved::Issue(IssueLite { state: IssueState::NotPlanned, title: "B".into(), url: "u1".into() })
    );
    assert_eq!(got[2], Resolved::Missing);
    assert_eq!(got[3], Resolved::Missing);
    assert!(matches!(&got[4], Resolved::Issue(i) if i.state == IssueState::Completed));
    assert!(matches!(&got[5], Resolved::Issue(i) if i.state == IssueState::Open));
    let reqs = fake.requests();
    assert_eq!(reqs.len(), 1);
    let vars = reqs[0].json()["variables"].clone();
    assert_eq!((vars["o1"].as_str(), vars["n1"].as_str(), vars["k1"].as_u64()), (Some("other"), Some("lib"), Some(2)));
}

#[tokio::test]
async fn graphql_errors_without_data_fail_and_partial_data_survives() {
    let fake = Fake::start(|_| Resp::ok(r#"{"data":null,"errors":[{"message":"boom"}]}"#)).await;
    assert_eq!(client(&fake).prs(&repo(), &[1]).await, Err(Error::Graphql("boom".into())));
    let fake = Fake::start(|_| {
        Resp::ok(
            r#"{"data":{"r0":null},"errors":[{"type":"NOT_FOUND","message":"Could not resolve to a Repository"}]}"#,
        )
    })
    .await;
    assert_eq!(client(&fake).resolve_refs(&[(repo(), 1)]).await.unwrap(), [Resolved::Missing]);
}

#[tokio::test]
async fn detail_collects_checks_reviews_comments_commits_and_methods() {
    let pr = pr_node(7, "feat", "main", "OPEN", "headsha");
    let extra = r#","body":"the body",
      "checks":{"nodes":[{"commit":{"statusCheckRollup":{"contexts":{"nodes":[
        {"__typename":"CheckRun","name":"build","conclusion":"FAILURE","status":"COMPLETED","detailsUrl":"https://ci/1","title":"2 tests failed","startedAt":"2026-01-01T00:00:00Z","checkSuite":{"workflowRun":{"workflow":{"name":"CI"}}}},
        {"__typename":"CheckRun","name":"build","conclusion":"SUCCESS","status":"COMPLETED","detailsUrl":"https://ci/2","title":null,"startedAt":"2026-01-02T00:00:00Z","checkSuite":{"workflowRun":{"workflow":{"name":"CI"}}}},
        {"__typename":"CheckRun","name":"lint","conclusion":null,"status":"IN_PROGRESS","detailsUrl":null,"title":null,"startedAt":"2026-01-02T00:00:00Z","checkSuite":{"workflowRun":{"workflow":{"name":"CI"}}}},
        {"__typename":"CheckRun","name":"docs","conclusion":"TIMED_OUT","status":"COMPLETED","detailsUrl":null,"title":null,"startedAt":"2026-01-02T00:00:00Z","checkSuite":{"workflowRun":null}},
        {"__typename":"StatusContext","context":"ci/legacy","state":"SUCCESS","targetUrl":"https://s","description":"ok then","createdAt":"2026-01-02T00:00:00Z"}
      ]}}}}]},
      "log":{"nodes":[{"commit":{"oid":"c1","messageHeadline":"first"}},{"commit":{"oid":"c2","messageHeadline":"second"}}]},
      "reviews":{"nodes":[
        {"author":{"login":"ann"},"state":"CHANGES_REQUESTED","submittedAt":"2026-01-01T00:00:00Z"},
        {"author":{"login":"ann"},"state":"APPROVED","submittedAt":"2026-01-02T00:00:00Z"},
        {"author":{"login":"ann"},"state":"COMMENTED","submittedAt":"2026-01-03T00:00:00Z"},
        {"author":{"login":"bob"},"state":"COMMENTED","submittedAt":"2026-01-01T00:00:00Z"},
        {"author":{"login":"cy"},"state":"PENDING","submittedAt":null}]},
      "reviewRequests":{"nodes":[{"requestedReviewer":{"__typename":"User","login":"dan"}},{"requestedReviewer":{"__typename":"Team","name":"core"}}]},
      "comments":{"nodes":[{"author":{"login":"ann"},"createdAt":"2026-01-05T00:00:00Z","body":"top **level**"}]},
      "reviewThreads":{"nodes":[{"path":"src/a.rs","line":12,"comments":{"nodes":[{"author":{"login":"bob"},"createdAt":"2026-01-04T00:00:00Z","body":"nit"}]}}]}"#;
    let pr = format!("{}{extra}}}", pr.strip_suffix('}').unwrap());
    let fake = Fake::start(move |_| {
        data(&format!(r#"{{"repository":{{"squashMergeAllowed":true,"mergeCommitAllowed":false,"rebaseMergeAllowed":true,"pullRequest":{pr}}}}}"#))
    })
    .await;
    let d = client(&fake).pr_detail(&repo(), 7).await.unwrap();
    assert_eq!(d.summary.number, 7);
    assert_eq!(d.body, "the body");
    let checks: Vec<_> = d.checks.iter().map(|c| (c.name.as_str(), c.conclusion, c.summary.as_str())).collect();
    assert_eq!(
        checks,
        [
            ("docs", CheckConclusion::Failure, "failed"),
            ("lint", CheckConclusion::Pending, "running"),
            ("build", CheckConclusion::Success, "passed"),
            ("ci/legacy", CheckConclusion::Success, "ok then"),
        ]
    );
    assert_eq!(d.checks[2].workflow.as_deref(), Some("CI"));
    assert_eq!(d.checks[2].url.as_deref(), Some("https://ci/2"));
    let reviews: Vec<_> = d.reviews.iter().map(|r| (r.author.as_str(), r.verdict)).collect();
    assert_eq!(reviews, [("ann", ReviewVerdict::Approved), ("bob", ReviewVerdict::Commented)]);
    assert_eq!(d.requested_reviewers, ["dan", "core"]);
    let comments: Vec<_> = d.comments.iter().map(|c| (c.author.as_str(), c.path.as_deref(), c.line)).collect();
    assert_eq!(comments, [("bob", Some("src/a.rs"), Some(12)), ("ann", None, None)]);
    assert_eq!(
        d.commits,
        [Commit { sha: "c1".into(), headline: "first".into() }, Commit { sha: "c2".into(), headline: "second".into() }]
    );
    assert_eq!(d.allowed_merge_methods, [MergeMethod::Squash, MergeMethod::Rebase]);
    assert_eq!(d.default_merge_method(), Some(MergeMethod::Squash));
}

fn merge_server(current_sha: &'static str, put_status: u16) -> impl Fn(&Req) -> Resp + Send + Sync + 'static {
    move |req| {
        if req.path == "/graphql" {
            data(&format!(r#"{{"repository":{{"p0":{}}}}}"#, pr_node(7, "feat", "main", "OPEN", current_sha)))
        } else if put_status == 200 {
            Resp::ok(r#"{"sha":"mergedsha","merged":true,"message":"ok"}"#)
        } else {
            Resp::new(put_status, r#"{"message":"Head branch was modified. Review and try the merge again."}"#)
        }
    }
}

#[tokio::test]
async fn merge_sends_method_sha_and_title() {
    let fake = Fake::start(merge_server("abc", 200)).await;
    let sha = client(&fake).merge(&repo(), 7, MergeMethod::Squash, "abc", Some("Add x (#7)")).await.unwrap();
    assert_eq!(sha, "mergedsha");
    let put = fake.requests().into_iter().find(|r| r.method == "PUT").unwrap();
    assert_eq!(put.path, "/repos/acme/widget/pulls/7/merge");
    assert_eq!(put.json(), json!({"merge_method":"squash","sha":"abc","commit_title":"Add x (#7)"}));
}

#[tokio::test]
async fn merge_refuses_locally_when_head_moved() {
    let fake = Fake::start(merge_server("newer", 200)).await;
    let err = client(&fake).merge(&repo(), 7, MergeMethod::Squash, "abc", None).await.unwrap_err();
    assert_eq!(err, Error::HeadMoved { expected: "abc".into(), actual: Some("newer".into()) });
    assert!(fake.requests().iter().all(|r| r.method != "PUT"), "no merge request was sent");
}

#[tokio::test]
async fn merge_conflict_from_github_means_head_moved() {
    let fake = Fake::start(merge_server("abc", 409)).await;
    let err = client(&fake).merge(&repo(), 7, MergeMethod::Merge, "abc", None).await.unwrap_err();
    assert_eq!(err, Error::HeadMoved { expected: "abc".into(), actual: None });
}

#[tokio::test]
async fn merge_refuses_non_open_prs_and_relays_github_refusals() {
    let fake =
        Fake::start(|_| data(&format!(r#"{{"repository":{{"p0":{}}}}}"#, pr_node(7, "f", "main", "MERGED", "abc"))))
            .await;
    let err = client(&fake).merge(&repo(), 7, MergeMethod::Squash, "abc", None).await.unwrap_err();
    assert!(matches!(err, Error::Refused(_)));
    assert!(fake.requests().iter().all(|r| r.method != "PUT"));

    let fake = Fake::start(merge_server("abc", 405)).await;
    let err = client(&fake).merge(&repo(), 7, MergeMethod::Squash, "abc", None).await.unwrap_err();
    assert_eq!(err, Error::Refused("Head branch was modified. Review and try the merge again.".into()));
}

#[tokio::test]
async fn close_patches_state() {
    let fake = Fake::start(|_| Resp::ok("{}")).await;
    client(&fake).close(&repo(), 7).await.unwrap();
    let r = &fake.requests()[0];
    assert_eq!((r.method.as_str(), r.path.as_str()), ("PATCH", "/repos/acme/widget/pulls/7"));
    assert_eq!(r.json(), json!({"state":"closed"}));
}

#[tokio::test]
async fn update_base_patches_the_base() {
    let fake = Fake::start(|_| Resp::ok("{}")).await;
    client(&fake).update_base(&repo(), 7, "main").await.unwrap();
    let r = &fake.requests()[0];
    assert_eq!((r.method.as_str(), r.path.as_str()), ("PATCH", "/repos/acme/widget/pulls/7"));
    assert_eq!(r.json(), json!({"base":"main"}));

    let fake = Fake::start(|_| Resp::new(422, r#"{"message":"Validation Failed"}"#)).await;
    assert_eq!(client(&fake).update_base(&repo(), 7, "gone").await, Err(Error::Refused("Validation Failed".into())));
}

type Bases = Arc<Mutex<HashMap<u64, String>>>;

/// A stack of PRs 1 › 2 › 3 on `main`, where GitHub retargets nothing by itself; `fail` is the number whose merge it
/// refuses.
fn stack_server(fail: Option<u64>, bases: Bases) -> impl Fn(&Req) -> Resp + Send + Sync + 'static {
    move |req| {
        if req.path == "/graphql" {
            let n = req.json()["variables"]["k0"].as_u64().unwrap_or(0);
            let base = bases.lock().unwrap().get(&n).cloned().unwrap_or_default();
            return data(&format!(
                r#"{{"repository":{{"p0":{}}}}}"#,
                pr_node(n, &format!("pr{n}"), &base, "OPEN", &format!("sha{n}"))
            ));
        }
        let n: u64 = req.path.split('/').nth(5).and_then(|s| s.parse().ok()).unwrap_or(0);
        match req.method.as_str() {
            "PATCH" => {
                let to = req.json()["base"].as_str().unwrap_or("").to_string();
                bases.lock().unwrap().insert(n, to);
                Resp::ok("{}")
            }
            _ if Some(n) == fail => Resp::new(405, r#"{"message":"not mergeable"}"#),
            _ => Resp::ok(r#"{"sha":"merged","merged":true}"#),
        }
    }
}

fn steps() -> Vec<StackStep> {
    (1..=3).map(|n| StackStep { number: n, expected_head_sha: format!("sha{n}"), title: None }).collect()
}

fn stack_bases() -> Bases {
    Arc::new(Mutex::new(HashMap::from([(1, "main".to_string()), (2, "pr1".to_string()), (3, "pr2".to_string())])))
}

#[tokio::test]
async fn merge_stack_retargets_each_pr_then_merges_bottom_up() {
    let fake = Fake::start(stack_server(None, stack_bases())).await;
    let done = client(&fake).merge_stack(&repo(), &steps(), MergeMethod::Squash, "main").await;
    assert_eq!(done, StackMerge { merged: vec![1, 2, 3], failed: None });
    let sent: Vec<(String, String)> =
        fake.requests().into_iter().filter(|r| r.path != "/graphql").map(|r| (r.method, r.path)).collect();
    let want = |m: &str, n: u64| {
        (m.to_string(), format!("/repos/acme/widget/pulls/{n}{}", if m == "PUT" { "/merge" } else { "" }))
    };
    assert_eq!(sent, [want("PUT", 1), want("PATCH", 2), want("PUT", 2), want("PATCH", 3), want("PUT", 3)]);
}

#[tokio::test]
async fn merge_stack_leaves_a_pr_github_already_retargeted_alone() {
    let bases = stack_bases();
    bases.lock().unwrap().insert(2, "main".into());
    let fake = Fake::start(stack_server(None, bases)).await;
    let done = client(&fake).merge_stack(&repo(), &steps()[..2], MergeMethod::Squash, "main").await;
    assert_eq!(done.merged, [1, 2]);
    assert!(fake.requests().iter().all(|r| r.method != "PATCH"), "nothing to retarget");
}

#[tokio::test]
async fn merge_stack_stops_at_the_first_failure() {
    let fake = Fake::start(stack_server(Some(2), stack_bases())).await;
    let done = client(&fake).merge_stack(&repo(), &steps(), MergeMethod::Squash, "main").await;
    assert_eq!(done.merged, [1]);
    assert_eq!(done.failed, Some((2, Error::Refused("not mergeable".into()))));
    assert!(fake.requests().iter().all(|r| !r.path.ends_with("/pulls/3/merge")), "the third PR is not tried");
}

#[tokio::test]
async fn merge_stack_stops_when_the_head_of_a_step_moved() {
    let mut s = steps();
    s[1].expected_head_sha = "stale".into();
    let fake = Fake::start(stack_server(None, stack_bases())).await;
    let done = client(&fake).merge_stack(&repo(), &s, MergeMethod::Squash, "main").await;
    assert_eq!(done.merged, [1]);
    assert!(matches!(done.failed, Some((2, Error::HeadMoved { .. }))));
    assert!(fake.requests().iter().all(|r| r.method != "PATCH"), "a PR that moved is not retargeted");
}

#[tokio::test]
async fn merge_stack_does_not_retarget_a_pr_that_is_no_longer_open() {
    let inner = stack_server(None, stack_bases());
    let fake = Fake::start(move |req| {
        if req.path == "/graphql" && req.json()["variables"]["k0"].as_u64() == Some(2) {
            let node = pr_node(2, "pr2", "pr1", "CLOSED", "sha2");
            return data(&format!(r#"{{"repository":{{"p0":{node}}}}}"#));
        }
        inner(req)
    })
    .await;
    let done = client(&fake).merge_stack(&repo(), &steps(), MergeMethod::Squash, "main").await;
    assert_eq!(done.merged, [1]);
    assert_eq!(done.failed, Some((2, Error::Refused("the pull request is closed".into()))));
    assert!(fake.requests().iter().all(|r| r.method != "PATCH"), "a closed PR is not edited");
}

#[tokio::test]
async fn mark_ready_looks_up_the_id_then_mutates() {
    let fake = Fake::start(|req| {
        if req.body.contains("mutation") {
            data(r#"{"markPullRequestReadyForReview":{"pullRequest":{"id":"PR_1"}}}"#)
        } else {
            data(r#"{"repository":{"pullRequest":{"id":"PR_1"}}}"#)
        }
    })
    .await;
    client(&fake).mark_ready(&repo(), 7).await.unwrap();
    let reqs = fake.requests();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[1].json()["variables"], json!({"id":"PR_1"}));
}

fn runs_server(count: Arc<AtomicUsize>) -> impl Fn(&Req) -> Resp + Send + Sync + 'static {
    move |req| {
        if req.method == "GET" {
            count.fetch_add(1, Ordering::SeqCst);
            if req.header("if-none-match") == Some("\"v1\"") {
                return Resp::new(304, "");
            }
            Resp::ok(
                r#"{"workflow_runs":[
                  {"id":10,"workflow_id":1,"run_number":1,"conclusion":"failure"},
                  {"id":11,"workflow_id":1,"run_number":2,"conclusion":"failure"},
                  {"id":20,"workflow_id":2,"run_number":5,"conclusion":"success"},
                  {"id":30,"workflow_id":3,"run_number":1,"conclusion":"timed_out"},
                  {"id":40,"workflow_id":4,"run_number":1,"conclusion":null}]}"#,
            )
            .header("ETag", "\"v1\"")
        } else {
            Resp::new(201, "")
        }
    }
}

#[tokio::test]
async fn rerun_restarts_failed_latest_runs_and_reuses_the_etag() {
    let gets = Arc::new(AtomicUsize::new(0));
    let fake = Fake::start(runs_server(gets.clone())).await;
    let c = client(&fake);
    assert_eq!(c.rerun_failed_checks(&repo(), "abc123").await.unwrap(), 2);
    assert_eq!(c.rerun_failed_checks(&repo(), "abc123").await.unwrap(), 2);
    let reqs = fake.requests();
    let posts: Vec<_> = reqs.iter().filter(|r| r.method == "POST").map(|r| r.path.as_str()).collect();
    assert_eq!(
        posts,
        [
            "/repos/acme/widget/actions/runs/11/rerun-failed-jobs",
            "/repos/acme/widget/actions/runs/30/rerun-failed-jobs",
            "/repos/acme/widget/actions/runs/11/rerun-failed-jobs",
            "/repos/acme/widget/actions/runs/30/rerun-failed-jobs",
        ]
    );
    let gets: Vec<_> = reqs.iter().filter(|r| r.method == "GET").collect();
    assert_eq!(gets[0].header("if-none-match"), None);
    assert_eq!(gets[1].header("if-none-match"), Some("\"v1\""));
    assert!(gets[0].path.contains("head_sha=abc123"));
}

#[tokio::test]
async fn rerun_rejects_a_non_hex_sha_without_a_request() {
    let fake = Fake::start(|_| Resp::ok("{}")).await;
    let err = client(&fake).rerun_failed_checks(&repo(), "x&y").await.unwrap_err();
    assert!(matches!(err, Error::Refused(_)));
    assert!(fake.requests().is_empty());
}

#[tokio::test]
async fn rate_limit_blocks_later_calls_without_network() {
    let fake = Fake::start(|_| Resp::new(429, r#"{"message":"slow down"}"#).header("Retry-After", "120")).await;
    let c = client(&fake);
    assert_eq!(c.prs(&repo(), &[1]).await, Err(Error::RateLimited { retry_after: Duration::from_secs(120) }));
    assert_eq!(fake.requests().len(), 1);
    let wait = c.rate_limited_for().unwrap();
    assert!(wait > Duration::from_secs(100) && wait <= Duration::from_secs(120));
    assert!(matches!(c.close(&repo(), 1).await, Err(Error::RateLimited { .. })));
    assert!(matches!(c.resolve_refs(&[(repo(), 1)]).await, Err(Error::RateLimited { .. })));
    assert_eq!(fake.requests().len(), 1, "blocked calls never reach the server");
}

#[tokio::test]
async fn graphql_rate_limit_error_also_blocks() {
    let fake = Fake::start(|_| {
        Resp::ok(r#"{"data":null,"errors":[{"type":"RATE_LIMITED","message":"API rate limit exceeded"}]}"#)
    })
    .await;
    let c = client(&fake);
    assert!(matches!(c.prs(&repo(), &[1]).await, Err(Error::RateLimited { .. })));
    assert!(c.rate_limited_for().is_some());
    assert!(matches!(c.prs(&repo(), &[1]).await, Err(Error::RateLimited { .. })));
    assert_eq!(fake.requests().len(), 1);
}

#[test]
fn rate_limit_headers() {
    let s = |v: &str| Some(v.to_string());
    let w = |status, ra, rem, reset| rate_limit_wait(status, ra, rem, reset, 1000);
    assert_eq!(w(429, s("30"), None, None), Some(Duration::from_secs(30)));
    assert_eq!(w(403, None, s("0"), s("1090")), Some(Duration::from_secs(90)));
    assert_eq!(w(403, s("5"), s("12"), None), Some(Duration::from_secs(5)));
    assert_eq!(w(429, None, None, None), Some(DEFAULT_BACKOFF));
    assert_eq!(w(403, None, s("0"), s("900")), Some(Duration::from_secs(1)));
    assert_eq!(w(429, s("999999"), None, None), Some(MAX_BACKOFF));
    assert_eq!(w(403, None, s("4999"), None), None);
    assert_eq!(w(200, s("5"), s("0"), None), None);
    assert_eq!(w(500, None, None, None), None);
}

#[tokio::test]
async fn auth_and_missing_map_to_typed_errors() {
    let fake = Fake::start(|_| Resp::new(401, r#"{"message":"Bad credentials"}"#)).await;
    assert_eq!(client(&fake).close(&repo(), 1).await, Err(Error::Unauthorized));
    let fake = Fake::start(|_| Resp::new(404, r#"{"message":"Not Found"}"#)).await;
    assert_eq!(client(&fake).close(&repo(), 1).await, Err(Error::NotFound));
    let fake = Fake::start(|_| Resp::new(500, r#"{"message":"oops"}"#)).await;
    assert_eq!(client(&fake).close(&repo(), 1).await, Err(Error::Http { status: 500, message: "oops".into() }));
}

#[tokio::test]
async fn unreachable_server_is_a_transport_error() {
    let c = Client::with_api(Token::new("t").unwrap(), "http://127.0.0.1:1").unwrap();
    assert!(matches!(c.close(&repo(), 1).await, Err(Error::Transport(_))));
}
