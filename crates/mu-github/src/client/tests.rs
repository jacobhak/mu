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
async fn merge_state_takes_priority_over_mergeable_with_fallback_for_unknown() {
    use Mergeable::*;
    let cases = [
        ("DIRTY", "MERGEABLE", Conflicts),
        ("BEHIND", "CONFLICTING", Behind),
        ("BLOCKED", "CONFLICTING", Blocked),
        ("UNSTABLE", "MERGEABLE", Unstable),
        ("CLEAN", "CONFLICTING", Clean),
        ("HAS_HOOKS", "UNKNOWN", Clean),
        ("UNKNOWN", "CONFLICTING", Conflicts),
        ("UNKNOWN", "MERGEABLE", Clean),
        ("UNKNOWN", "UNKNOWN", Unknown),
    ];
    let prs: Map<String, Value> = cases
        .iter()
        .enumerate()
        .map(|(i, (status, mergeable, _))| {
            let node = json!({"number": i + 1, "state": "OPEN", "mergeStateStatus": status, "mergeable": mergeable});
            (format!("p{i}"), node)
        })
        .collect();
    let fake = Fake::start(move |_| data(&json!({"repository": prs}).to_string())).await;
    let numbers: Vec<u64> = (1..=cases.len() as u64).collect();
    let got = client(&fake).prs(&repo(), &numbers).await.unwrap();
    for (pr, (status, mergeable, expected)) in got.into_iter().zip(cases) {
        assert_eq!(pr.unwrap().mergeable, expected, "{status} / {mergeable}");
    }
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
    let extra = r#","id":"PR_7","body":"the body","author":{"login":"dev"},"createdAt":"2026-01-01T00:00:00Z",
      "viewerLatestReview":{"state":"COMMENTED","commit":{"oid":"review-sha"}},
      "labels":{"nodes":[{"name":"bug","color":"ff8800"}]},"assignees":{"nodes":[{"login":"ann"}]},
      "milestone":{"title":"v2"},"additions":42,"deletions":7,"changedFiles":3,
      "closingIssuesReferences":{"nodes":[{"number":2,"title":"unexpected behavior","state":"CLOSED","stateReason":"NOT_PLANNED","url":"https://github.com/acme/widget/issues/2"}]},
      "autoMergeRequest":{"mergeMethod":"SQUASH"},"mergeQueueEntry":{"id":"MQ_1"},
      "checks":{"nodes":[{"commit":{"statusCheckRollup":{"contexts":{"totalCount":8,"nodes":[
        {"__typename":"CheckRun","name":"build","conclusion":"FAILURE","status":"COMPLETED","detailsUrl":"https://ci/1","title":"2 tests failed","startedAt":"2026-01-01T00:00:00Z","checkSuite":{"workflowRun":{"workflow":{"name":"CI"}}}},
        {"__typename":"CheckRun","name":"build","conclusion":"SUCCESS","status":"COMPLETED","detailsUrl":"https://ci/2","title":null,"startedAt":"2026-01-02T00:00:00Z","completedAt":"2026-01-02T00:01:00Z","isRequired":true,"checkSuite":{"workflowRun":{"workflow":{"name":"CI"}}}},
        {"__typename":"CheckRun","name":"lint","conclusion":null,"status":"IN_PROGRESS","detailsUrl":null,"title":null,"startedAt":"2026-01-02T00:00:00Z","isRequired":false,"checkSuite":{"workflowRun":{"workflow":{"name":"CI"}}}},
        {"__typename":"CheckRun","name":"docs","conclusion":"TIMED_OUT","status":"COMPLETED","detailsUrl":null,"title":null,"startedAt":"2026-01-02T00:00:00Z","checkSuite":{"workflowRun":null},"annotations":{"nodes":[
          null,
          {"path":"docs/usage.md","location":{"start":{"line":12}},"message":"Broken link","blobUrl":"https://github.com/acme/widget/blob/headsha/docs/usage.md"},
          {"path":"docs/keys.md","location":{"start":{"line":4}},"message":"Bad heading","blobUrl":"https://github.com/acme/widget/blob/headsha/docs/keys.md#L4-L6"}
        ]}},
        {"__typename":"StatusContext","context":"ci/legacy","state":"SUCCESS","targetUrl":"https://s","description":"ok then","createdAt":"2026-01-02T00:00:00Z","updatedAt":"2026-01-02T01:00:00Z","isRequired":true},
        null
      ]}}}}]},
      "log":{"totalCount":5,"nodes":[
        {"commit":{"oid":"c1","messageHeadline":"first","author":{"user":{"login":"dev"},"name":"Dev Name"},"committedDate":"2026-01-01T00:00:00Z","statusCheckRollup":{"state":"FAILURE"}}},
        {"commit":{"oid":"c2","messageHeadline":"second","author":{"user":null,"name":"Git Author"},"committedDate":"2026-01-02T00:00:00Z","statusCheckRollup":{"state":"SUCCESS"}}}
      ]},
      "reviews":{"totalCount":9,"nodes":[
        {"author":{"login":"ann"},"state":"CHANGES_REQUESTED","submittedAt":"2026-01-01T00:00:00Z"},
        {"author":{"login":"ann"},"state":"APPROVED","submittedAt":"2026-01-02T00:00:00Z","body":"LGTM"},
        {"author":{"login":"ann"},"state":"COMMENTED","submittedAt":"2026-01-03T00:00:00Z","body":"follow-up"},
        {"author":{"login":"bob"},"state":"COMMENTED","submittedAt":"2026-01-01T00:00:00Z"},
        {"author":{"login":"cy"},"state":"PENDING","submittedAt":null}]},
      "reviewRequests":{"nodes":[{"requestedReviewer":{"__typename":"User","login":"dan"}},{"requestedReviewer":{"__typename":"Team","name":"core"}}]},
      "comments":{"totalCount":6,"nodes":[
        {"id":"IC_1","databaseId":123,"author":{"login":"ann"},"createdAt":"2026-01-05T00:00:00Z","body":"top **level**"}
      ]},
      "reviewThreads":{"totalCount":8,"nodes":[
        {"id":"PRRT_1","path":"src/a.rs","diffSide":"LEFT","line":null,"originalLine":12,"isResolved":true,"isOutdated":true,"comments":{"totalCount":3,"nodes":[
          {"id":"PRRC_1","databaseId":"4294967296","author":{"login":"bob"},"createdAt":"2026-01-04T00:00:00Z","body":"nit","path":"src/a.rs","line":null,"originalLine":11,"outdated":true,"diffHunk":"@@ old hunk"},
          {"id":"PRRC_2","databaseId":null,"author":{"login":"ann"},"createdAt":"2026-01-04T01:00:00Z","body":"fixed"}
        ]}},
        {"id":"PRRT_2","path":"src/b.rs","diffSide":"RIGHT","line":14,"originalLine":12,"isResolved":false,"isOutdated":false,"comments":{"nodes":[]}}
      ]}"#;
    let pr = format!("{}{extra}}}", pr.strip_suffix('}').unwrap());
    let fake = Fake::start(move |_| {
        data(&format!(r#"{{"viewer":{{"login":"alex"}},"repository":{{"squashMergeAllowed":true,"mergeCommitAllowed":false,"rebaseMergeAllowed":true,"pullRequest":{pr}}}}}"#))
    })
    .await;
    let d = client(&fake).pr_detail(&repo(), 7).await.unwrap();
    assert_eq!(d.summary.number, 7);
    assert_eq!(d.id, "PR_7");
    assert_eq!(d.last_review_commit.as_deref(), Some("review-sha"));
    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    let body = requests[0].json();
    let query = body["query"].as_str().unwrap();
    assert!(query.contains("viewer{login}") && query.contains("viewerLatestReview{id state commit{oid}"), "{query}");
    assert!(query.contains("diffSide"), "{query}");
    assert!(query.contains("annotations(first:20){nodes{path location{start{line}} message blobUrl}}"), "{query}");
    assert_eq!(d.body, "the body");
    assert_eq!(d.author, "dev");
    assert_eq!(d.created_at, "2026-01-01T00:00:00Z");
    assert_eq!(d.labels, [Label { name: "bug".into(), color: "ff8800".into() }]);
    assert_eq!(d.assignees, ["ann"]);
    assert_eq!(d.milestone.as_deref(), Some("v2"));
    assert_eq!((d.additions, d.deletions, d.changed_files), (42, 7, 3));
    assert_eq!(d.auto_merge, Some(MergeMethod::Squash));
    assert!(d.is_in_merge_queue);
    assert_eq!(
        d.closing_issues,
        [ClosingIssue {
            number: 2,
            title: "unexpected behavior".into(),
            state: IssueState::NotPlanned,
            url: "https://github.com/acme/widget/issues/2".into(),
        }]
    );
    assert_eq!(d.omitted, Omitted { comments: 5, threads: 6, commits: 3, checks: 2, reviews: 4 });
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
    assert_eq!(
        d.checks[0].annotations,
        [
            CheckAnnotation {
                path: "docs/usage.md".into(),
                line: 12,
                message: "Broken link".into(),
                url: "https://github.com/acme/widget/blob/headsha/docs/usage.md#L12".into(),
            },
            CheckAnnotation {
                path: "docs/keys.md".into(),
                line: 4,
                message: "Bad heading".into(),
                url: "https://github.com/acme/widget/blob/headsha/docs/keys.md#L4-L6".into(),
            },
        ]
    );
    assert!(d.checks[1..].iter().all(|c| c.annotations.is_empty()));
    assert_eq!(d.checks[2].workflow.as_deref(), Some("CI"));
    assert_eq!(d.checks[2].url.as_deref(), Some("https://ci/2"));
    assert!(!d.checks[1].required);
    assert!(d.checks[1].completed_at.is_empty());
    assert!(d.checks[2].required);
    assert_eq!(d.checks[2].completed_at, "2026-01-02T00:01:00Z");
    assert!(d.checks[3].required);
    assert_eq!(d.checks[3].completed_at, "2026-01-02T01:00:00Z");
    let reviews: Vec<_> = d.reviews.iter().map(|r| (r.author.as_str(), r.verdict)).collect();
    assert_eq!(reviews, [("ann", ReviewVerdict::Approved), ("bob", ReviewVerdict::Commented)]);
    assert_eq!(d.reviews[0].body, "LGTM");
    assert_eq!(d.requested_reviewers, ["dan", "core"]);
    assert_eq!(d.comments.len(), 1);
    let c = &d.comments[0];
    assert_eq!((c.id.as_str(), c.database_id, c.path.as_deref(), c.line), ("IC_1", Some(123), None, None));
    assert!(!c.is_outdated);
    assert_eq!(d.threads.len(), 2);
    let thread = &d.threads[0];
    assert_eq!(
        (thread.id.as_str(), thread.path.as_str(), thread.line, thread.original_line),
        ("PRRT_1", "src/a.rs", None, Some(12))
    );
    assert_eq!(thread.side, DiffSide::Left);
    assert_eq!(d.threads[1].side, DiffSide::Right);
    assert!(thread.is_resolved && thread.is_outdated);
    assert_eq!(thread.diff_hunk, "@@ old hunk");
    assert_eq!(thread.omitted_comments, 1);
    let c = &thread.comments[0];
    assert_eq!(
        (c.id.as_str(), c.database_id, c.path.as_deref(), c.line),
        ("PRRC_1", Some(4294967296), Some("src/a.rs"), Some(11))
    );
    assert!(c.is_outdated);
    assert_eq!(thread.comments[1].line, Some(12));
    assert_eq!(d.threads[1].line, Some(14));
    assert!(d.threads[1].comments.is_empty());
    assert_eq!(
        d.commits,
        [
            Commit {
                sha: "c1".into(),
                headline: "first".into(),
                author: "dev".into(),
                committed_at: "2026-01-01T00:00:00Z".into(),
                checks: ChecksRollup::Failing,
            },
            Commit {
                sha: "c2".into(),
                headline: "second".into(),
                author: "Git Author".into(),
                committed_at: "2026-01-02T00:00:00Z".into(),
                checks: ChecksRollup::Passing,
            },
        ]
    );
    assert_eq!(d.allowed_merge_methods, [MergeMethod::Squash, MergeMethod::Rebase]);
    assert_eq!(d.default_merge_method(), Some(MergeMethod::Squash));
}

#[tokio::test]
async fn pending_viewer_review_does_not_replace_the_last_submitted_review() {
    let fake = Fake::start(|req| {
        let body = req.json();
        let query = body["query"].as_str().unwrap();
        if query.contains("viewerLatestReview") {
            data(
                r#"{"viewer":{"login":"alex"},"repository":{"pullRequest":{
                "number":7,"state":"OPEN","id":"PR_7",
                "viewerLatestReview":{"id":"PRR_pending","state":"PENDING","commit":{"oid":"unsubmitted"}}
            }}}"#,
            )
        } else {
            assert!(
                query
                    .contains("reviews(last:1,author:$viewer,states:[APPROVED,CHANGES_REQUESTED,COMMENTED,DISMISSED])")
            );
            assert_eq!(body["variables"], json!({"o":"acme","n":"widget","k":7,"viewer":"alex"}));
            data(r#"{"repository":{"pullRequest":{"reviews":{"nodes":[{"commit":{"oid":"submitted"}}]}}}}"#)
        }
    })
    .await;
    let detail = client(&fake).pr_detail(&repo(), 7).await.unwrap();
    assert_eq!(detail.last_review_commit.as_deref(), Some("submitted"));
    assert_eq!(detail.pending_review, Some(PendingReview { id: "PRR_pending".into(), comments: vec![] }));
    assert_eq!(fake.requests().len(), 2);
}

#[tokio::test]
async fn pending_comments_include_older_threads_and_replies_outside_the_display_window() {
    let fake = Fake::start(|req| {
        let body = req.json();
        let query = body["query"].as_str().unwrap();
        let vars = &body["variables"];
        let draft = |id| json!({"id":id,"state":"PENDING","pullRequestReview":{"id":"draft"},"body":id});
        let result = if query.contains("viewerLatestReview") {
            assert!(query.contains("startDiffSide") && query.contains("pullRequestReview{id}"));
            json!({"repository":{"pullRequest":{
                "number":7,"state":"OPEN","id":"PR_7","viewerDidAuthor":true,
                "viewerLatestReview":{"id":"draft","state":"PENDING","comments":{"totalCount":2}},
                "reviewThreads":{"pageInfo":{"hasPreviousPage":true,"startCursor":"earlier"},"nodes":[{
                    "id":"thread","path":"src/main.rs","line":8,"diffSide":"RIGHT","comments":{
                        "pageInfo":{"hasNextPage":true,"endCursor":"more"},
                        "nodes":[{"id":"public","state":"SUBMITTED","body":"published"}]
                    }
                }]}
            }}})
        } else if query.contains("...on PullRequestReviewThread") {
            assert_eq!(vars, &json!({"id":"thread","cursor":"more"}));
            json!({"node":{"comments":{"nodes":[draft("reply")]}}})
        } else {
            assert!(query.contains("reviewThreads(last:50,before:$cursor)"));
            assert_eq!(vars, &json!({"id":"PR_7","cursor":"earlier"}));
            json!({"node":{"reviewThreads":{"nodes":[{
                "id":"old","path":"old.rs","originalLine":9,"originalStartLine":7,"diffSide":"LEFT",
                "startDiffSide":"LEFT","comments":{"nodes":[draft("range")]}
            }]}}})
        };
        data(&result.to_string())
    })
    .await;
    let detail = client(&fake).pr_detail(&repo(), 7).await.unwrap();
    assert!(detail.viewer_is_author);
    assert_eq!(detail.threads[0].comments[0].id, "public");
    let draft = detail.pending_review.unwrap();
    assert_eq!(draft.id, "draft");
    assert_eq!(draft.comments.len(), 2);
    assert_eq!(draft.comments[0].id, "reply");
    assert_eq!(draft.comments[0].anchor.line, 8);
    assert_eq!(draft.comments[1].body, "range");
    assert_eq!(
        draft.comments[1].anchor,
        ReviewLine { path: "old.rs".into(), line: 9, side: DiffSide::Left, start: Some((7, DiffSide::Left)) }
    );
    assert_eq!(fake.requests().len(), 3);
}

fn file_json(filename: &str) -> Value {
    json!({"filename":filename,"additions":2,"deletions":1,"blob_url":"https://github.com/acme/widget/blob/abc/file"})
}

#[tokio::test]
async fn pr_files_paginates_and_caches_links_and_keeps_renames_and_missing_patches() {
    let fake = Fake::start(|req| match req.path.as_str() {
        "/repos/acme/widget/pulls/7/files?per_page=100&page=1" => {
            if req.header("if-none-match") == Some("\"v1\"") {
                return Resp::new(304, "");
            }
            let mut first = file_json("new.rs");
            first["previous_filename"] = json!("old.rs");
            first["patch"] = json!("@@ -1 +1,2 @@\n-old\n+new\n+extra");
            Resp::ok(&json!([first]).to_string())
                .header("ETag", "\"v1\"")
                .header("Link", "<https://api.github.com/repositories/123/pulls/7/files?page=2>; rel=\"next\"")
        }
        "/repos/acme/widget/pulls/7/files?per_page=100&page=2" => Resp::ok(&json!([file_json("img.png")]).to_string()),
        _ => Resp::new(404, "{}"),
    })
    .await;
    let c = client(&fake);
    let got = c.pr_files(&repo(), 7).await.unwrap();
    assert_eq!(got.files.len(), 2);
    assert!(!got.truncated);
    assert_eq!(got.files[0].filename, "new.rs");
    assert_eq!(got.files[0].previous_filename.as_deref(), Some("old.rs"));
    assert_eq!(got.files[0].patch.as_deref(), Some("@@ -1 +1,2 @@\n-old\n+new\n+extra"));
    assert_eq!((got.files[0].additions, got.files[0].deletions), (2, 1));
    assert_eq!(got.files[0].blob_url, "https://github.com/acme/widget/blob/abc/file");
    assert_eq!(got.files[1].filename, "img.png");
    assert_eq!(got.files[1].patch, None);
    assert_eq!(got.files[1].previous_filename, None);
    assert_eq!(c.pr_files(&repo(), 7).await.unwrap(), got);
    assert_eq!(fake.requests().len(), 4);
}

#[tokio::test]
async fn pr_files_reports_a_full_server_cap_as_possibly_truncated() {
    let fake = Fake::start(|req| {
        let page: usize = req.path.rsplit_once("&page=").unwrap().1.parse().unwrap();
        assert!((1..=30).contains(&page));
        let first = (page - 1) * 100;
        let files: Vec<_> = (first..first + 100).map(|i| file_json(&format!("file-{i}"))).collect();
        let reply = Resp::ok(&json!(files).to_string());
        if page < 30 {
            reply.header("Link", &format!("</files?page={}>; rel=\"next\"", page + 1))
        } else {
            // The API may omit the next link at its cap even when more files changed.
            reply
        }
    })
    .await;
    let got = client(&fake).pr_files(&repo(), 7).await.unwrap();
    assert!(got.truncated);
    assert_eq!(got.files.len(), 3000);
    assert_eq!(got.files[2999].filename, "file-2999");
    assert_eq!(fake.requests().len(), 30);
}

#[tokio::test]
async fn commit_files_reads_all_pages_but_compare_only_reads_page_one() {
    let fake = Fake::start(|req| match req.path.as_str() {
        "/repos/acme/widget/commits/abc?per_page=100&page=1" => {
            Resp::ok(&json!({"files":[file_json("a.rs")]}).to_string())
                .header("Link", "</commit/abc?page=2>; rel=\"next\"")
        }
        "/repos/acme/widget/commits/abc?per_page=100&page=2" => {
            Resp::ok(&json!({"files":[file_json("b.rs")]}).to_string())
        }
        "/repos/acme/widget/compare/main...topic%2Fchild?per_page=1&page=1" => {
            let files: Vec<_> = (0..301).map(|i| file_json(&format!("file-{i}"))).collect();
            Resp::ok(&json!({"files":files}).to_string()).header("Link", "</compare/main...topic?page=2>; rel=\"next\"")
        }
        "/repos/acme/widget/compare/abc...def?per_page=1&page=1" => {
            Resp::ok(&json!({"files":[file_json("range.rs")]}).to_string())
                .header("Link", "</compare/abc...def?page=2>; rel=\"next\"")
        }
        _ => Resp::new(404, "{}"),
    })
    .await;
    let c = client(&fake);
    let commit = c.commit_files(&repo(), "abc").await.unwrap();
    assert_eq!(commit.files.iter().map(|f| f.filename.as_str()).collect::<Vec<_>>(), ["a.rs", "b.rs"]);
    assert!(!commit.truncated);
    let compare = c.compare(&repo(), "main", "topic/child").await.unwrap();
    assert_eq!(compare.files.len(), 300);
    assert_eq!(compare.files[299].filename, "file-299");
    assert!(compare.truncated);
    let compare = c.compare(&repo(), "abc", "def").await.unwrap();
    assert_eq!(compare.files[0].filename, "range.rs");
    assert!(!compare.truncated);
    assert_eq!(fake.requests().len(), 4);
}

#[tokio::test]
async fn viewed_files_follows_cursors_and_distinguishes_all_states() {
    let fake = Fake::start(|req| {
        let body = req.json();
        assert!(body["query"].as_str().unwrap().contains("files(first:100,after:$cursor)"));
        let vars = &body["variables"];
        assert_eq!((&vars["o"], &vars["n"], &vars["k"]), (&json!("acme"), &json!("widget"), &json!(7)));
        let (files, more, cursor) = if vars["cursor"].is_null() {
            (json!([{"path":"seen.rs","viewerViewedState":"VIEWED"}]), true, Some("next/+="))
        } else {
            assert_eq!(vars["cursor"], "next/+=");
            let files = json!([
                {"path":"new.rs","viewerViewedState":"UNVIEWED"},
                {"path":"changed.rs","viewerViewedState":"DISMISSED"}
            ]);
            (files, false, None)
        };
        let body = json!({"repository":{"pullRequest":{"files":{
            "totalCount":3, "nodes":files, "pageInfo":{"hasNextPage":more,"endCursor":cursor}
        }}}});
        data(&body.to_string())
    })
    .await;
    let got = client(&fake).viewed_files(&repo(), 7).await.unwrap();
    assert_eq!(
        got,
        HashMap::from([
            ("seen.rs".to_string(), ViewedState::Viewed),
            ("new.rs".to_string(), ViewedState::Unviewed),
            ("changed.rs".to_string(), ViewedState::Dismissed),
        ])
    );
    assert_eq!(fake.requests().len(), 2);
}

#[tokio::test]
async fn viewed_file_mutations_use_node_id_and_path_and_surface_partial_errors() {
    let fake = Fake::start(|req| {
        let body = req.json();
        let query = body["query"].as_str().unwrap();
        let vars = &body["variables"];
        assert_eq!(vars["id"], "PR_7");
        assert!(query.contains("input:{pullRequestId:$id,path:$path}"));
        match vars["path"].as_str().unwrap() {
            "mark\"me.rs" => {
                assert!(query.contains("{markFileAsViewed("));
                data(r#"{"markFileAsViewed":{"pullRequest":{"id":"PR_7"}}}"#)
            }
            "unmark.rs" => {
                assert!(query.contains("{unmarkFileAsViewed("));
                data(r#"{"unmarkFileAsViewed":{"pullRequest":{"id":"PR_7"}}}"#)
            }
            _ => Resp::ok(r#"{"data":{"markFileAsViewed":null},"errors":[{"message":"File not in pull request"}]}"#),
        }
    })
    .await;
    let c = client(&fake);
    c.set_file_viewed("PR_7", "mark\"me.rs", true).await.unwrap();
    c.set_file_viewed("PR_7", "unmark.rs", false).await.unwrap();
    assert_eq!(
        c.set_file_viewed("PR_7", "missing.rs", true).await,
        Err(Error::Graphql("File not in pull request".into()))
    );
    assert_eq!(fake.requests().len(), 3);
}

#[tokio::test]
async fn detail_reads_merge_options_and_single_commit_defaults() {
    let fake = Fake::start(|req| {
        let payload = req.json();
        let query = payload["query"].as_str().unwrap();
        for field in ["autoMergeAllowed", "viewerCanEnableAutoMerge", "mergeQueue{id}", "messageHeadline messageBody"] {
            assert!(query.contains(field), "missing {field}");
        }
        let mut pr: Value = serde_json::from_str(&pr_node(7, "topic/work", "main", "OPEN", "abc")).unwrap();
        pr["id"] = json!("PR_7");
        pr["body"] = json!("The PR description");
        pr["headRepository"] = json!({"nameWithOwner": "ACME/widget"});
        pr["headRef"] = json!({"id": "REF_1"});
        pr["viewerCanEnableAutoMerge"] = json!(true);
        pr["mergeQueue"] = json!({"id": "MQ_1"});
        pr["log"] = json!({"totalCount": 1, "nodes": [{"commit": {
            "oid": "abc", "messageHeadline": "Commit headline", "messageBody": "Commit body"
        }}]});
        pr["reviewRequests"] = json!({"nodes": [{"requestedReviewer": {
            "name": "Core Team", "slug": "core", "organization": {"login": "acme"}
        }}]});
        data(
            &json!({"repository": {
                "squashMergeAllowed": true, "autoMergeAllowed": true, "deleteBranchOnMerge": true,
                "mergeCommitTitle": "PR_TITLE", "mergeCommitMessage": "PR_BODY",
                "squashMergeCommitTitle": "COMMIT_OR_PR_TITLE", "squashMergeCommitMessage": "COMMIT_MESSAGES",
                "pullRequest": pr
            }})
            .to_string(),
        )
    })
    .await;
    let mut detail = client(&fake).pr_detail(&repo(), 7).await.unwrap();
    let m = &detail.merge_options;
    assert!(m.allow_auto_merge && m.requires_queue && m.delete_branch_on_merge);
    assert!(m.head_in_same_repo && m.head_exists);
    assert_eq!(m.node_id, "PR_7");
    assert!(!detail.is_in_merge_queue);
    assert_eq!(PrEdit::from(&detail).reviewers, ["acme/core"]);
    assert_eq!(
        detail.merge_message(MergeMethod::Squash),
        ("Commit headline (#7)".to_owned(), "Commit body".to_owned())
    );
    assert_eq!(detail.merge_message(MergeMethod::Merge), ("PR 7".to_owned(), "The PR description".to_owned()));
    assert_eq!(detail.merge_message(MergeMethod::Rebase), (String::new(), String::new()));
    detail.merge_options = MergeOptions::default();
    assert_eq!(
        detail.merge_message(MergeMethod::Merge),
        ("Merge pull request #7 from acme/topic/work".to_owned(), "PR 7".to_owned())
    );
    assert_eq!(detail.merge_message(MergeMethod::Squash), ("PR 7 (#7)".to_owned(), String::new()));
}

#[tokio::test]
async fn detail_collects_older_commit_messages_for_squash_defaults() {
    let fake = Fake::start(|req| {
        let payload = req.json();
        if payload["variables"]["cursor"] == "older" {
            return data(
                r#"{"repository":{"pullRequest":{"commits":{"pageInfo":{"hasPreviousPage":false},
                "nodes":[{"commit":{"messageHeadline":"First","messageBody":"Details"}}]}}}}"#,
            );
        }
        let mut pr: Value = serde_json::from_str(&pr_node(7, "topic", "main", "OPEN", "abc")).unwrap();
        pr["headRepositoryOwner"] = json!({"login": "fork"});
        pr["headRepository"] = json!({"nameWithOwner": "fork/widget"});
        pr["headRef"] = Value::Null;
        pr["viewerCanEnableAutoMerge"] = json!(false);
        pr["body"] = json!("Description");
        pr["log"] = json!({"totalCount": 2, "pageInfo": {"hasPreviousPage": true, "startCursor": "older"},
            "nodes": [{"commit": {"oid": "abc", "messageHeadline": "Second", "messageBody": ""}}]});
        data(
            &json!({"repository": {
                "autoMergeAllowed": true, "squashMergeAllowed": true, "mergeCommitMessage": "BLANK",
                "squashMergeCommitMessage": "COMMIT_MESSAGES", "pullRequest": pr
            }})
            .to_string(),
        )
    })
    .await;
    let mut detail = client(&fake).pr_detail(&repo(), 7).await.unwrap();
    assert_eq!(fake.requests().len(), 2);
    let m = &detail.merge_options;
    assert!(!m.head_in_same_repo && !m.head_exists && !m.requires_queue && !m.allow_auto_merge);
    assert_eq!(detail.omitted.commits, 1);
    assert_eq!(
        detail.merge_message(MergeMethod::Squash),
        ("PR 7 (#7)".to_owned(), "* First\n\nDetails\n\n* Second".to_owned())
    );
    assert_eq!(
        detail.merge_message(MergeMethod::Merge),
        ("Merge pull request #7 from fork/topic".to_owned(), String::new())
    );
    detail.merge_options.squash_merge_commit_message = "PR_BODY".into();
    assert_eq!(detail.merge_message(MergeMethod::Squash), ("PR 7 (#7)".to_owned(), "Description".to_owned()));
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
async fn merge_with_message_sends_explicit_empty_body() {
    let fake = Fake::start(merge_server("abc", 200)).await;
    client(&fake).merge_with_message(&repo(), 7, MergeMethod::Merge, "abc", Some("Title"), Some("")).await.unwrap();
    assert_eq!(
        fake.requests()[1].json(),
        json!({
            "merge_method": "merge", "sha": "abc", "commit_title": "Title", "commit_message": ""
        })
    );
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

#[tokio::test]
async fn mutations_send_the_right_input_and_reject_graphql_errors_with_partial_data() {
    let fake = Fake::start(|req| {
        let body = req.json();
        let query = body["query"].as_str().unwrap();
        let name = [
            "enablePullRequestAutoMerge",
            "disablePullRequestAutoMerge",
            "enqueuePullRequest",
            "convertPullRequestToDraft",
        ]
        .into_iter()
        .find(|name| query.contains(*name))
        .unwrap();
        if body["variables"]["input"]["expectedHeadOid"] == "old" {
            return Resp::ok(r#"{"data":{"enqueuePullRequest":null},"errors":[{"message":"head changed"}]}"#);
        }
        data(&json!({(name): {"clientMutationId": null}}).to_string())
    })
    .await;
    let client = client(&fake);
    client
        .set_auto_merge(
            "PR_7",
            Some(AutoMerge {
                method: MergeMethod::Squash,
                title: Some("Headline"),
                message: Some("Body"),
                head_sha: "abc",
            }),
        )
        .await
        .unwrap();
    client
        .set_auto_merge(
            "PR_7",
            Some(AutoMerge { method: MergeMethod::Rebase, title: None, message: None, head_sha: "abc" }),
        )
        .await
        .unwrap();
    client.set_auto_merge("PR_7", None).await.unwrap();
    client.enqueue("PR_7", "abc").await.unwrap();
    client.convert_to_draft("PR_7").await.unwrap();
    assert_eq!(client.enqueue("PR_7", "old").await.unwrap_err(), Error::Graphql("head changed".into()));
    let requests = fake.requests();
    let expected = [
        (
            "EnablePullRequestAutoMergeInput",
            json!({"pullRequestId":"PR_7", "mergeMethod":"SQUASH",
            "commitHeadline":"Headline", "commitBody":"Body", "expectedHeadOid":"abc"}),
        ),
        (
            "EnablePullRequestAutoMergeInput",
            json!({"pullRequestId":"PR_7", "mergeMethod":"REBASE", "expectedHeadOid":"abc"}),
        ),
        ("DisablePullRequestAutoMergeInput", json!({"pullRequestId":"PR_7"})),
        ("EnqueuePullRequestInput", json!({"pullRequestId":"PR_7", "expectedHeadOid":"abc"})),
        ("ConvertPullRequestToDraftInput", json!({"pullRequestId":"PR_7"})),
    ];
    assert_eq!(requests.len(), expected.len() + 1);
    for (req, (input_type, input)) in requests.iter().zip(expected) {
        assert_eq!((&*req.method, &*req.path), ("POST", "/graphql"));
        let body = req.json();
        assert!(body["query"].as_str().unwrap().contains(input_type));
        assert_eq!(body["variables"]["input"], input);
    }
}

#[tokio::test]
async fn review_draft_writes_persist_and_submission_publishes_only_remaining_comments() {
    let state = Mutex::new((None::<Vec<Value>>, Vec::<Value>::new(), Vec::<Value>::new()));
    let fake = Fake::start(move |req| {
        assert_eq!((req.method.as_str(), req.path.as_str()), ("POST", "/graphql"));
        let body = req.json();
        let query = body["query"].as_str().unwrap();
        let input = &body["variables"]["input"];
        let mut state = state.lock().unwrap();
        let (draft, submitted, reviews) = &mut *state;
        let thread = |id: &str, input: &Value| {
            json!({
                "id":id,"path":input["path"],"line":input["line"],"diffSide":input["side"],
                "startLine":input["startLine"],"startDiffSide":input["startSide"],
                "comments":{"nodes":[{"id":id,"body":input["body"],"state":"PENDING",
                    "pullRequestReview":{"id":"draft"}}]}
            })
        };
        let name = if query.contains("viewerLatestReview") {
            let latest = draft.as_ref().map(|comments| {
                json!({
                    "id":"draft","state":"PENDING","comments":{"totalCount":comments.len()}
                })
            });
            let threads: Vec<_> = submitted.iter().chain(draft.iter().flatten()).collect();
            return data(
                &json!({"repository":{"pullRequest":{
                    "number":7,"state":"OPEN","id":"PR_7","headRefOid":"abc","viewerLatestReview":latest,
                    "reviewThreads":{"nodes":threads},"reviews":{"nodes":reviews}
                }}})
                .to_string(),
            );
        } else if query.contains("AddPullRequestReviewInput") {
            assert!(query.contains("addPullRequestReview(input:$input)"));
            assert_eq!(
                input,
                &json!({"pullRequestId":"PR_7","commitOID":"abc","threads":[{
                    "path":"old.rs","line":8,"side":"LEFT","startLine":5,"startSide":"LEFT","body":"range"
                }]})
            );
            assert!(draft.is_none());
            *draft = Some(vec![thread("first", &input["threads"][0])]);
            "addPullRequestReview"
        } else if query.contains("AddPullRequestReviewThreadInput") {
            assert_eq!(
                input,
                &json!({"pullRequestReviewId":"draft","path":"new.rs","line":9,"side":"RIGHT","body":"single"})
            );
            draft.as_mut().unwrap().push(thread("second", input));
            "addPullRequestReviewThread"
        } else if query.contains("DeletePullRequestReviewCommentInput") {
            assert_eq!(input, &json!({"id":"first"}));
            draft.as_mut().unwrap().retain(|t| t["id"] != input["id"]);
            "deletePullRequestReviewComment"
        } else if query.contains("SubmitPullRequestReviewInput") {
            assert_eq!(input, &json!({"pullRequestReviewId":"draft","event":"REQUEST_CHANGES","body":"Please revise"}));
            for mut thread in draft.take().unwrap() {
                thread["comments"]["nodes"][0]["state"] = json!("SUBMITTED");
                submitted.push(thread);
            }
            reviews.push(json!({"author":{"login":"viewer"},"state":"CHANGES_REQUESTED","body":input["body"]}));
            "submitPullRequestReview"
        } else {
            assert!(query.contains("DeletePullRequestReviewInput"));
            assert_eq!(input, &json!({"pullRequestReviewId":"draft"}));
            assert!(draft.take().is_some());
            "deletePullRequestReview"
        };
        assert!(query.contains(&format!("{name}(input:$input)")));
        data(&json!({(name):{"clientMutationId":null}}).to_string())
    })
    .await;
    let api = client(&fake);
    let repo = repo();
    let range = ReviewLine { path: "old.rs".into(), line: 8, side: DiffSide::Left, start: Some((5, DiffSide::Left)) };
    let single = ReviewLine { path: "new.rs".into(), line: 9, side: DiffSide::Right, start: None };
    let pr = api.pr_detail(&repo, 7).await.unwrap();
    assert!(pr.pending_review.is_none());
    api.add_pending_line(&pr, &range, "range").await.unwrap();
    let pr = api.pr_detail(&repo, 7).await.unwrap();
    assert!(pr.threads.is_empty());
    let review = pr.pending_review.as_ref().unwrap();
    assert_eq!(review.id, "draft");
    assert_eq!(review.comments, [PendingComment { id: "first".into(), anchor: range.clone(), body: "range".into() }]);
    api.add_pending_line(&pr, &single, "single").await.unwrap();
    let pr = api.pr_detail(&repo, 7).await.unwrap();
    assert_eq!(pr.pending_review.as_ref().unwrap().comments[1].anchor, single);
    api.delete_pending_comment("first").await.unwrap();
    let pr = api.pr_detail(&repo, 7).await.unwrap();
    assert_eq!(pr.pending_review.as_ref().unwrap().comments.len(), 1);
    api.submit_review(&pr, ReviewEvent::RequestChanges, "Please revise").await.unwrap();
    let pr = api.pr_detail(&repo, 7).await.unwrap();
    assert!(pr.pending_review.is_none());
    assert_eq!(pr.threads.len(), 1);
    assert_eq!(pr.threads[0].comments[0].body, "single");
    assert_eq!(pr.reviews[0].verdict, ReviewVerdict::ChangesRequested);
    assert_eq!(pr.reviews[0].body, "Please revise");
    api.add_pending_line(&pr, &range, "range").await.unwrap();
    let pr = api.pr_detail(&repo, 7).await.unwrap();
    api.discard_review(&pr.pending_review.unwrap().id).await.unwrap();
    let pr = api.pr_detail(&repo, 7).await.unwrap();
    assert!(pr.pending_review.is_none());
    assert_eq!(pr.threads.len(), 1);
    assert_eq!(fake.requests().len(), 13);
}

#[tokio::test]
async fn thread_and_conversation_writes_persist_in_their_own_places() {
    let state = Mutex::new((false, Vec::<Value>::new(), Vec::<Value>::new()));
    let fake = Fake::start(move |req| {
        let body = req.json();
        let mut state = state.lock().unwrap();
        let (resolved, replies, comments) = &mut *state;
        assert_eq!(req.method, "POST");
        if req.path == "/repos/acme/widget/issues/7/comments" {
            assert_eq!(body, json!({"body":"On the conversation"}));
            comments.push(json!({"id":"conversation","body":body["body"]}));
            return Resp::new(201, "{}");
        }
        assert_eq!(req.path, "/graphql");
        let query = body["query"].as_str().unwrap();
        if query.contains("viewerLatestReview") {
            return data(
                &json!({"repository":{"pullRequest":{
                    "number":7,"state":"OPEN","id":"PR_7","comments":{"nodes":comments},
                    "reviewThreads":{"nodes":[{"id":"thread","isResolved":resolved,"comments":{"nodes":replies}}]}
                }}})
                .to_string(),
            );
        }
        let input = &body["variables"]["input"];
        let name = if query.contains("AddPullRequestReviewThreadReplyInput") {
            assert_eq!(input, &json!({"pullRequestReviewThreadId":"thread","body":"On the thread"}));
            replies.push(json!({"id":"reply","body":input["body"],"state":"SUBMITTED"}));
            "addPullRequestReviewThreadReply"
        } else {
            assert_eq!(input, &json!({"threadId":"thread"}));
            if query.contains("UnresolveReviewThreadInput") {
                assert!(*resolved);
                *resolved = false;
                "unresolveReviewThread"
            } else {
                assert!(query.contains("ResolveReviewThreadInput"));
                assert!(!*resolved);
                *resolved = true;
                "resolveReviewThread"
            }
        };
        assert!(query.contains(&format!("{name}(input:$input)")));
        data(&json!({(name):{"clientMutationId":null}}).to_string())
    })
    .await;
    let api = client(&fake);
    let repo = repo();
    api.reply_to_thread("thread", "On the thread").await.unwrap();
    api.set_thread_resolved("thread", true).await.unwrap();
    api.add_conversation_comment(&repo, 7, "On the conversation").await.unwrap();
    let pr = api.pr_detail(&repo, 7).await.unwrap();
    assert!(pr.threads[0].is_resolved);
    assert_eq!(pr.threads[0].comments[0].body, "On the thread");
    assert_eq!(pr.comments[0].body, "On the conversation");
    assert!(pr.pending_review.is_none());
    api.set_thread_resolved("thread", false).await.unwrap();
    assert!(!api.pr_detail(&repo, 7).await.unwrap().threads[0].is_resolved);
    assert_eq!(fake.requests().len(), 6);
}

#[tokio::test]
async fn summary_only_reviews_and_dismissal_persist_and_own_pr_verdicts_do_not_write() {
    let reviews = Mutex::new(Vec::<Value>::new());
    let fake = Fake::start(move |req| {
        let body = req.json();
        let mut reviews = reviews.lock().unwrap();
        if req.path == "/repos/acme/widget/pulls/7/reviews/5000000000/dismissals" {
            assert_eq!(req.method, "PUT");
            assert_eq!(body, json!({"message":"Superseded by new commits"}));
            assert_eq!(reviews[0]["state"], "APPROVED");
            reviews[0]["state"] = json!("DISMISSED");
            return Resp::ok("{}");
        }
        assert_eq!((req.method.as_str(), req.path.as_str()), ("POST", "/graphql"));
        let query = body["query"].as_str().unwrap();
        let vars = &body["variables"];
        if query.contains("viewerLatestReview") {
            assert!(query.contains("viewerPermission") && query.contains("databaseId:fullDatabaseId"));
            return data(
                &json!({"repository":{"viewerPermission":"WRITE","pullRequest":{
                    "number":vars["k"],"state":"OPEN","id":if vars["k"] == 7 {"PR_7"} else {"PR_8"},"headRefOid":"abc",
                    "viewerDidAuthor":vars["k"] == 8,"reviews":{"nodes":&*reviews}
                }}})
                .to_string(),
            );
        }
        assert!(query.contains("AddPullRequestReviewInput") && query.contains("addPullRequestReview(input:$input)"));
        let input = &vars["input"];
        if input["pullRequestId"] == "PR_7" {
            assert_eq!(input, &json!({"pullRequestId":"PR_7","commitOID":"abc","event":"APPROVE","body":"Looks good"}));
            reviews.push(
                json!({"author":{"login":"viewer"},"state":"APPROVED","body":"Looks good","databaseId":"5000000000"}),
            );
        } else {
            assert_eq!(
                input,
                &json!({"pullRequestId":"PR_8","commitOID":"abc","event":"COMMENT","body":"Author's notes"})
            );
            reviews.push(json!({"author":{"login":"author"},"state":"COMMENTED","body":"Author's notes"}));
        }
        data(r#"{"addPullRequestReview":{"clientMutationId":null}}"#)
    })
    .await;
    let api = client(&fake);
    let repo = repo();
    let own = api.pr_detail(&repo, 8).await.unwrap();
    assert!(own.viewer_is_author && own.pending_review.is_none());
    for event in [ReviewEvent::Approve, ReviewEvent::RequestChanges] {
        assert!(matches!(api.submit_review(&own, event, "not allowed").await, Err(Error::Refused(_))));
    }
    assert_eq!(fake.requests().len(), 1);
    let pr = api.pr_detail(&repo, 7).await.unwrap();
    api.submit_review(&pr, ReviewEvent::Approve, "Looks good").await.unwrap();
    let pr = api.pr_detail(&repo, 7).await.unwrap();
    let approval = &pr.reviews[0];
    assert_eq!(approval.verdict, ReviewVerdict::Approved);
    assert!(approval.viewer_can_dismiss);
    assert_eq!(approval.database_id, Some(5_000_000_000));
    api.dismiss_review(&repo, 7, approval.database_id.unwrap(), "Superseded by new commits").await.unwrap();
    let pr = api.pr_detail(&repo, 7).await.unwrap();
    assert_eq!(pr.reviews[0].verdict, ReviewVerdict::Dismissed);
    assert!(!pr.reviews[0].viewer_can_dismiss);
    api.submit_review(&own, ReviewEvent::Comment, "Author's notes").await.unwrap();
    let own = api.pr_detail(&repo, 8).await.unwrap();
    assert!(own.reviews.iter().any(|r| r.verdict == ReviewVerdict::Commented && r.body == "Author's notes"));
}

#[tokio::test]
async fn update_branch_and_reopen_use_rest() {
    let fake = Fake::start(|_| Resp::new(202, "")).await;
    let client = client(&fake);
    client.update_branch(&repo(), 7, "abc").await.unwrap();
    client.reopen(&repo(), 7).await.unwrap();
    let reqs = fake.requests();
    assert_eq!((&*reqs[0].method, &*reqs[0].path), ("PUT", "/repos/acme/widget/pulls/7/update-branch"));
    assert_eq!(reqs[0].json(), json!({"expected_head_sha": "abc"}));
    assert_eq!((&*reqs[1].method, &*reqs[1].path), ("PATCH", "/repos/acme/widget/pulls/7"));
    assert_eq!(reqs[1].json(), json!({"state": "open"}));
}

#[tokio::test]
async fn delete_branch_checks_the_base_before_deleting_the_ref() {
    let fake = Fake::start(|req| {
        if req.method == "DELETE" {
            Resp::new(204, "")
        } else {
            data(r#"{"repository":{"ref":{"target":{"oid":"abc"}},"pullRequests":{"totalCount":0}}}"#)
        }
    })
    .await;
    client(&fake).delete_branch(&repo(), "topic/work#1", "abc").await.unwrap();
    let reqs = fake.requests();
    assert_eq!(reqs.len(), 2);
    assert!(reqs[0].json()["query"].as_str().unwrap().contains("states:[OPEN],baseRefName:$base"));
    assert_eq!(reqs[0].json()["variables"]["base"], "topic/work#1");
    assert_eq!(reqs[1].method, "DELETE");
    assert_eq!(reqs[1].path, "/repos/acme/widget/git/refs/heads/topic/work%231");
}

#[tokio::test]
async fn delete_branch_skips_missing_and_refuses_open_bases_and_changed_tips() {
    for (ref_value, open, expected) in [
        (Value::Null, 0, Ok(())),
        (
            json!({"target": {"oid": "abc"}}),
            1,
            Err(Error::Refused("branch topic/work is the base of an open pull request".into())),
        ),
        (
            json!({"target": {"oid": "def"}}),
            0,
            Err(Error::HeadMoved { expected: "abc".into(), actual: Some("def".into()) }),
        ),
    ] {
        let fake = Fake::start(move |_| {
            data(
                &json!({"repository": {
                    "id": "R_1", "ref": ref_value, "pullRequests": {"totalCount": open}
                }})
                .to_string(),
            )
        })
        .await;
        assert_eq!(client(&fake).delete_branch(&repo(), "topic/work", "abc").await, expected);
        assert_eq!(fake.requests().len(), 1);
    }
    let fake = Fake::start(|_| Resp::new(404, "")).await;
    client(&fake).delete_branch(&repo(), "topic/work", "abc").await.unwrap();
    assert_eq!(fake.requests().len(), 1);
}

#[tokio::test]
async fn delete_branch_accepts_a_ref_already_deleted_by_github() {
    let fake = Fake::start(|req| {
        if req.method == "DELETE" {
            Resp::new(404, "")
        } else {
            data(r#"{"repository":{"ref":{"target":{"oid":"abc"}},"pullRequests":{"totalCount":0}}}"#)
        }
    })
    .await;
    client(&fake).delete_branch(&repo(), "topic/work", "abc").await.unwrap();
    assert_eq!(fake.requests().len(), 2);
}

#[tokio::test]
async fn edit_choices_follows_each_picker_connection_and_dedupes() {
    let fake = Fake::start(|req| {
        let query = req.json();
        let request = query["query"].as_str().unwrap();
        let (key, first, second, cursor) = if request.contains("choices:refs(") {
            assert!(request.contains("refPrefix:\"refs/heads/\""));
            ("name", "main", "topic/work", "branch-page")
        } else if request.contains("choices:labels(") {
            ("name", "bug", "enhancement", "label-page")
        } else {
            assert!(request.contains("choices:assignableUsers("));
            ("login", "ann", "bob", "user-page")
        };
        let next = query["variables"]["cursor"].is_null();
        if !next {
            assert_eq!(query["variables"]["cursor"], cursor);
        }
        data(
            &json!({"repository": {"choices": {
                "pageInfo": {"hasNextPage": next, "endCursor": if next { Some(cursor) } else { None }},
                "nodes": [{(key):first}, {(key):if next { first } else { second }}]
            }}})
            .to_string(),
        )
    })
    .await;
    let choices = client(&fake).edit_choices(&repo()).await.unwrap();
    assert_eq!(choices.branches, ["main", "topic/work"]);
    assert_eq!(choices.labels, ["bug", "enhancement"]);
    assert_eq!(choices.users, ["ann", "bob"]);
    assert_eq!(fake.requests().len(), 6);
}

#[tokio::test]
async fn edit_pr_only_sends_deduped_deltas_and_encodes_label_paths() {
    let fake = Fake::start(|_| Resp::new(204, "")).await;
    let before = PrEdit {
        title: "before".into(),
        body: "unchanged".into(),
        base: "feature/base".into(),
        labels: vec!["keep".into(), "bug/ui #1".into()],
        assignees: vec!["ann".into()],
        reviewers: vec!["bob".into(), "acme/core".into()],
    };
    let client = client(&fake);
    let mut after = before.clone();
    after.labels = vec!["BUG/UI #1".into(), "keep".into(), "keep".into()];
    client.edit_pr(&repo(), 7, &before, &after).await.unwrap();
    assert!(fake.requests().is_empty());
    after.title = "after".into();
    after.base = "main".into();
    after.labels = vec!["keep".into(), "new".into(), "NEW".into()];
    after.assignees = vec!["dave".into(), "dave".into()];
    after.reviewers = vec!["bob".into(), "eve".into(), "eve".into()];
    client.edit_pr(&repo(), 7, &before, &after).await.unwrap();
    let expected = [
        ("PATCH", "/pulls/7", json!({"title":"after", "base":"main"})),
        ("DELETE", "/issues/7/labels/bug%2Fui%20%231", Value::Null),
        ("POST", "/issues/7/labels", json!({"labels":["new"]})),
        ("DELETE", "/issues/7/assignees", json!({"assignees":["ann"]})),
        ("DELETE", "/pulls/7/requested_reviewers", json!({"team_reviewers":["core"]})),
        ("POST", "/issues/7/assignees", json!({"assignees":["dave"]})),
        ("POST", "/pulls/7/requested_reviewers", json!({"reviewers":["eve"]})),
    ];
    let requests = fake.requests();
    assert_eq!(requests.len(), expected.len());
    for (req, (method, path, body)) in requests.iter().zip(expected) {
        assert_eq!(req.method, method);
        assert_eq!(req.path, format!("/repos/acme/widget{path}"));
        assert_eq!(req.json(), body);
    }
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

#[tokio::test]
async fn file_contents_fetches_raw_text_with_encoded_path_and_ref() {
    let fake = Fake::start(|req| {
        if req.path == "/repos/acme/widget/contents/dir/my%20file.rs?ref=abc123"
            && req.header("accept") == Some("application/vnd.github.raw+json")
        {
            return Resp::ok("line 1\nline 2\n").header("etag", "\"v1\"");
        }
        Resp::new(404, r#"{"message":"Not Found"}"#)
    })
    .await;
    let c = client(&fake);
    let body = c.file_contents(&repo(), "dir/my file.rs", "abc123").await.unwrap();
    assert_eq!(body, "line 1\nline 2\n");
    assert_eq!(c.file_contents(&repo(), "missing.rs", "abc123").await, Err(Error::NotFound));
}

#[tokio::test]
async fn new_pr_ux_endpoints_cover_search_logs_and_comment_mutations() {
    let fake = Fake::start(|req| {
        if req.path == "/repos/acme/widget/actions/jobs/42/logs" {
            let lines = (1..=250).map(|n| format!("log line {n}")).collect::<Vec<_>>().join("\n");
            return Resp::ok(&lines);
        }
        if req.method == "POST" && req.path == "/repos/acme/widget/pulls/7/comments" {
            return Resp::ok("{}");
        }
        if req.method == "PATCH" && req.path == "/repos/acme/widget/issues/comments/99" {
            return Resp::ok("{}");
        }
        if req.method == "DELETE" && req.path == "/repos/acme/widget/issues/comments/99" {
            return Resp::new(204, "");
        }
        if req.path == "/graphql" {
            let body = req.json();
            let q = body["query"].as_str().unwrap_or("");
            if q.contains("search(query:$q") {
                return data(
                    &json!({
                        "search": { "nodes": [{
                            "repository": { "name": "widget", "owner": { "login": "acme" } },
                            "number": 7, "title": "Fix UX", "url": "https://github.com/acme/widget/pull/7",
                            "state": "OPEN", "isDraft": false, "headRefName": "fix", "baseRefName": "main",
                            "headRefOid": "abc", "updatedAt": "2026-01-01T00:00:00Z"
                        }]}
                    })
                    .to_string(),
                );
            }
            if q.contains("updatePullRequestReviewComment") {
                return data(&json!({"updatePullRequestReviewComment":{"clientMutationId":null}}).to_string());
            }
            if q.contains("addPullRequestReview(") || q.contains("addPullRequestReviewThread(") {
                let name = if q.contains("addPullRequestReviewThread(") {
                    "addPullRequestReviewThread"
                } else {
                    "addPullRequestReview"
                };
                return data(&json!({(name):{"clientMutationId":null}}).to_string());
            }
        }
        Resp::new(404, r#"{"message":"Not Found"}"#)
    })
    .await;
    let c = client(&fake);
    let r = repo();
    let found = c.search_prs("author:octocat", 10).await.unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].number, 7);

    let log = c.check_run_log(&r, 42).await.unwrap();
    assert!(log.starts_with("log line 51\n"));
    assert!(log.ends_with("log line 250"));

    let item = CheckItem {
        name: "ci".into(),
        workflow: None,
        conclusion: CheckConclusion::Failure,
        url: Some("https://github.com/acme/widget/actions/runs/100/job/42?pr=7".into()),
        summary: String::new(),
        started_at: String::new(),
        completed_at: String::new(),
        required: false,
        annotations: Vec::new(),
    };
    assert_eq!(item.actions_job_id(), Some(42));

    let mut detail = PrDetail {
        id: "PR_1".into(),
        viewer_is_author: false,
        summary: found[0].clone(),
        body: String::new(),
        author: "alice".into(),
        created_at: String::new(),
        labels: Vec::new(),
        assignees: Vec::new(),
        milestone: None,
        closing_issues: Vec::new(),
        additions: 1,
        deletions: 0,
        changed_files: 1,
        checks: Vec::new(),
        reviews: Vec::new(),
        requested_reviewers: Vec::new(),
        comments: Vec::new(),
        threads: Vec::new(),
        commits: Vec::new(),
        last_review_commit: None,
        pending_review: None,
        allowed_merge_methods: Vec::new(),
        merge_options: Default::default(),
        auto_merge: None,
        is_in_merge_queue: false,
        omitted: Default::default(),
    };
    let anchor =
        ReviewLine { path: "src/lib.rs".into(), line: 10, side: DiffSide::Right, start: Some((8, DiffSide::Right)) };
    c.add_single_line_comment(&detail, &anchor, "nit").await.unwrap();
    c.add_file_comment(&detail, "src/lib.rs", "file note", false).await.unwrap();
    c.add_file_comment(&detail, "src/lib.rs", "pending file note", true).await.unwrap();
    detail.pending_review = Some(PendingReview { id: "REV_1".into(), comments: Vec::new() });
    c.add_file_comment(&detail, "src/lib.rs", "pending file note 2", true).await.unwrap();
    c.update_pending_comment("C_1", "updated").await.unwrap();
    c.update_conversation_comment(&r, 99, "edited").await.unwrap();
    c.delete_conversation_comment(&r, 99).await.unwrap();
}
