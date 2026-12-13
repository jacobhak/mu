//! GitHub as a table, for the tests that drive the PR panel: a local server that answers the client's calls from the
//! PRs a test made and changes them as the calls say (a merge, a close, a new base).
use super::tests_kit as kit;
use mu_front::github::{ChecksRollup, PrState, PrSummary, ReviewDecision, SessionPrInput};
use mu_github::fake::{Fake, Req, Resp};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub(crate) struct Pr {
    pub head: String,
    pub base: String,
    pub sha: String,
    pub state: &'static str,
    pub draft: bool,
    pub title: Option<String>,
    pub behind: bool,
    pub conversation: Vec<String>,
    pub thread: Option<(bool, Vec<String>)>,
    pub can_dismiss: bool,
    pub dismissal: Option<String>,
}

/// The PRs the fake GitHub holds, and the one whose merge it refuses.
pub(crate) struct World {
    prs: Mutex<BTreeMap<u64, Pr>>,
    refuse_merge: Option<u64>,
}

impl World {
    /// PRs of `(number, head, base)`, all open.
    pub(crate) fn new(prs: &[(u64, &str, &str)]) -> Arc<World> {
        let prs = prs
            .iter()
            .map(|(n, head, base)| {
                let pr = Pr {
                    head: head.to_string(),
                    base: base.to_string(),
                    sha: sha(*n),
                    state: "OPEN",
                    draft: false,
                    title: None,
                    behind: false,
                    conversation: Vec::new(),
                    thread: None,
                    can_dismiss: false,
                    dismissal: None,
                };
                (*n, pr)
            })
            .collect();
        Arc::new(World { prs: Mutex::new(prs), refuse_merge: None })
    }

    pub(crate) fn with_refused_merge(mut self: Arc<Self>, n: u64) -> Arc<World> {
        Arc::get_mut(&mut self).expect("one owner").refuse_merge = Some(n);
        self
    }

    pub(crate) fn pr(&self, n: u64) -> Pr {
        self.prs.lock().unwrap().get(&n).cloned().expect("a PR the test made")
    }

    pub(crate) fn set(&self, n: u64, f: impl FnOnce(&mut Pr)) {
        f(self.prs.lock().unwrap().get_mut(&n).expect("a PR the test made"));
    }
}

pub(crate) fn sha(n: u64) -> String {
    format!("{n:040x}")
}

fn node(n: u64, p: &Pr) -> String {
    serde_json::json!({
        "id": format!("PR_{n}"), "number": n,
        "title": p.title.clone().unwrap_or_else(|| format!("PR {n}")),
        "url": format!("https://github.com/acme/mu/pull/{n}"), "state": p.state, "isDraft": p.draft,
        "headRefName": p.head, "headRepositoryOwner": {"login":"acme"},
        "baseRefName": p.base, "headRefOid": p.sha, "viewerCanEnableAutoMerge": true,
        "mergeable": "MERGEABLE", "mergeStateStatus": if p.behind { "BEHIND" } else { "CLEAN" },
        "reviewDecision": "CHANGES_REQUESTED", "updatedAt": "2026-01-01T00:00:00Z",
        "commits": {"nodes":[{"commit":{"statusCheckRollup":{"state":"FAILURE"}}}]}
    })
    .to_string()
}

fn detail_node(n: u64, p: &Pr) -> String {
    let base = node(n, p);
    let extra = r#","body":"the body",
      "checks":{"nodes":[{"commit":{"statusCheckRollup":{"contexts":{"nodes":[
        {"__typename":"CheckRun","name":"build","conclusion":"FAILURE","status":"COMPLETED","detailsUrl":"https://ci/1","title":"2 tests failed","startedAt":"2026-01-01T00:00:00Z","checkSuite":{"workflowRun":{"workflow":{"name":"CI"}}}},
        {"__typename":"CheckRun","name":"lint","conclusion":"SUCCESS","status":"COMPLETED","detailsUrl":"https://ci/2","title":null,"startedAt":"2026-01-01T00:00:00Z","checkSuite":{"workflowRun":{"workflow":{"name":"CI"}}}}
      ]}}}}]},
      "log":{"nodes":[{"commit":{"oid":"c1c1c1c1c1","messageHeadline":"first"}}]},
      "reviews":{"nodes":[{"author":{"login":"mara-k"},"state":"CHANGES_REQUESTED","submittedAt":"2026-01-02T00:00:00Z"}]},
      "reviewRequests":{"nodes":[]}"#;
    let mut node: Value = serde_json::from_str(&format!("{}{extra}}}", base.strip_suffix('}').unwrap())).unwrap();
    let comment = |body: &str| {
        json!({
            "author": {"login": "mara-k"}, "createdAt": "2026-01-02T00:00:00Z", "body": body,
        })
    };
    let comments = std::iter::once("Please **rename** it").chain(p.conversation.iter().map(String::as_str));
    node["comments"] = json!({"nodes": comments.map(comment).collect::<Vec<_>>()});
    let thread = p.thread.iter().map(|(resolved, replies)| {
        let comments = std::iter::once("Please check the spelling").chain(replies.iter().map(String::as_str));
        json!({
            "id": "thread-1", "path": "src/chips.rs", "line": 12, "diffSide": "RIGHT", "isResolved": resolved,
            "comments": {"nodes": comments.map(comment).collect::<Vec<_>>()},
        })
    });
    node["reviewThreads"] = json!({"nodes": thread.collect::<Vec<_>>()});
    if p.can_dismiss {
        node["reviews"]["nodes"][0]["databaseId"] = json!(31);
        if p.dismissal.is_some() {
            node["reviews"]["nodes"][0]["state"] = json!("DISMISSED");
        }
        node["reviews"]["nodes"].as_array_mut().unwrap().push(json!({
            "author": {"login": "another-reviewer"}, "state": "COMMENTED", "submittedAt": "2026-01-03T00:00:00Z",
        }));
    }
    node.to_string()
}

fn graphql(data: &str) -> Resp {
    Resp::ok(&format!(r#"{{"data":{data}}}"#))
}

pub(crate) fn serve(world: Arc<World>) -> Fake {
    Fake::spawn(move |req: &Req| {
        let body = req.json();
        if req.path == "/graphql" {
            let query = body["query"].as_str().unwrap_or("");
            let vars = &body["variables"];
            if query.contains("squashMergeAllowed") {
                let n = vars["k"].as_u64().unwrap_or(0);
                let snapshot = world.pr(n);
                let pr = detail_node(n, &snapshot);
                let permission = if snapshot.can_dismiss { "WRITE" } else { "READ" };
                return graphql(&format!(
                    r#"{{"repository":{{"viewerPermission":"{permission}","autoMergeAllowed":true,"squashMergeCommitTitle":"PR_TITLE","squashMergeAllowed":true,"mergeCommitAllowed":true,"rebaseMergeAllowed":true,"pullRequest":{pr}}}}}"#
                ));
            }
            if query.contains("p0:pullRequest") {
                let n = vars["k0"].as_u64().unwrap_or(0);
                return graphql(&format!(r#"{{"repository":{{"p0":{}}}}}"#, node(n, &world.pr(n))));
            }
            if query.contains("markPullRequestReadyForReview") {
                let mut prs = world.prs.lock().unwrap();
                let pr = prs.values_mut().find(|p| p.draft).expect("a draft to mark ready");
                pr.draft = false;
                return graphql(r#"{"markPullRequestReadyForReview":{"pullRequest":{"id":"x"}}}"#);
            }
            for name in ["unresolveReviewThread", "resolveReviewThread", "addPullRequestReviewThreadReply"] {
                if query.contains(name) {
                    let input = &vars["input"];
                    let thread = if name == "addPullRequestReviewThreadReply" {
                        &input["pullRequestReviewThreadId"]
                    } else {
                        &input["threadId"]
                    };
                    assert_eq!(thread, "thread-1");
                    let mut prs = world.prs.lock().unwrap();
                    let (resolved, replies) =
                        prs.values_mut().find_map(|p| p.thread.as_mut()).expect("a review thread");
                    if name == "addPullRequestReviewThreadReply" {
                        replies.push(input["body"].as_str().unwrap().to_string());
                    } else {
                        *resolved = name == "resolveReviewThread";
                    }
                    return graphql(&format!(r#"{{"{name}":{{"clientMutationId":null}}}}"#));
                }
            }
            if query.contains("enablePullRequestAutoMerge") {
                return graphql(r#"{"enablePullRequestAutoMerge":{"clientMutationId":null}}"#);
            }
            if query.contains("choices:") {
                return graphql(r#"{"repository":{"choices":{"pageInfo":{"hasNextPage":false},"nodes":[]}}}"#);
            }
            return graphql(r#"{"repository":{"pullRequest":{"id":"PR_1"}}}"#);
        }
        let n: u64 = req.path.split('/').nth(5).and_then(|s| s.parse().ok()).unwrap_or(0);
        match req.method.as_str() {
            "POST" if req.path.starts_with("/repos/acme/mu/issues/") && req.path.ends_with("/comments") => {
                world.set(n, |p| p.conversation.push(body["body"].as_str().unwrap().to_string()));
                Resp::new(201, "{}")
            }
            "GET" if req.path.contains("/actions/runs?") => {
                Resp::ok(r#"{"workflow_runs":[{"id":42,"workflow_id":7,"run_number":1,"conclusion":"failure"}]}"#)
            }
            "PUT" if req.path.ends_with("/reviews/31/dismissals") => {
                world.set(n, |p| p.dismissal = Some(body["message"].as_str().unwrap().to_string()));
                Resp::ok("{}")
            }
            "PUT" if req.path.ends_with("/update-branch") => {
                world.set(n, |p| p.behind = false);
                Resp::new(202, "{}")
            }
            "PUT" if world.refuse_merge == Some(n) => {
                Resp::new(405, r#"{"message":"Required status check is failing"}"#)
            }
            "PUT" => {
                world.set(n, |p| p.state = "MERGED");
                Resp::ok(r#"{"sha":"mergedsha","merged":true}"#)
            }
            "PATCH" => {
                if let Some(title) = body["title"].as_str() {
                    world.set(n, |p| p.title = Some(title.to_string()));
                }
                if body["state"] == "open" {
                    world.set(n, |p| p.state = "OPEN");
                }
                if let Some(to) = body["base"].as_str() {
                    world.set(n, |p| p.base = to.to_string());
                }
                if body["state"] == "closed" {
                    world.set(n, |p| p.state = "CLOSED");
                }
                Resp::ok("{}")
            }
            _ => Resp::ok("{}"),
        }
    })
}

/// The calls that are not reads, as `(method, path, body)`.
pub(crate) fn writes(fake: &Fake) -> Vec<(String, String, serde_json::Value)> {
    fake.requests()
        .into_iter()
        .filter(|r| r.path != "/graphql")
        .map(|r| (r.method.clone(), r.path.clone(), r.json()))
        .collect()
}

/// PR `n` as the service's poll would have read it from the table.
pub(crate) fn snapshot_of(world: &World, n: u64) -> PrSummary {
    let p = world.pr(n);
    let state = if p.state == "MERGED" {
        PrState::Merged
    } else if p.state == "CLOSED" {
        PrState::Closed
    } else if p.draft {
        PrState::Draft
    } else {
        PrState::Open
    };
    let mut s = kit::summary(n, &format!("PR {n}"), &p.head, &p.base, state);
    s.head_sha = p.sha;
    s.checks = ChecksRollup::Failing;
    s.review = ReviewDecision::ChangesRequested;
    s
}

/// What the app tells the service of a session in `acme/mu` that is in front.
pub(crate) fn input() -> SessionPrInput {
    SessionPrInput { repo: Some(kit::repo()), focused: true, ..Default::default() }
}
