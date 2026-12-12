//! GitHub as a table, for the tests that drive the PR panel: a local server that answers the client's calls from the
//! PRs a test made and changes them as the calls say (a merge, a close, a new base).
use super::tests_kit as kit;
use mu_front::github::{ChecksRollup, PrState, PrSummary, ReviewDecision, SessionPrInput};
use mu_github::fake::{Fake, Req, Resp};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub(crate) struct Pr {
    pub head: String,
    pub base: String,
    pub sha: String,
    pub state: &'static str,
    pub draft: bool,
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
                let pr =
                    Pr { head: head.to_string(), base: base.to_string(), sha: sha(*n), state: "OPEN", draft: false };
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
    format!(
        r#"{{"number":{n},"title":"PR {n}","url":"https://github.com/acme/mu/pull/{n}","state":"{}","isDraft":{},
        "headRefName":"{}","headRepositoryOwner":{{"login":"acme"}},"baseRefName":"{}","headRefOid":"{}",
        "mergeable":"MERGEABLE","mergeStateStatus":"CLEAN","reviewDecision":"CHANGES_REQUESTED",
        "updatedAt":"2026-01-01T00:00:00Z",
        "commits":{{"nodes":[{{"commit":{{"statusCheckRollup":{{"state":"FAILURE"}}}}}}]}}}}"#,
        p.state, p.draft, p.head, p.base, p.sha
    )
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
      "reviewRequests":{"nodes":[]},
      "comments":{"nodes":[{"author":{"login":"mara-k"},"createdAt":"2026-01-02T00:00:00Z","body":"Please **rename** it"}]},
      "reviewThreads":{"nodes":[]}"#;
    format!("{}{extra}}}", base.strip_suffix('}').unwrap())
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
                let pr = detail_node(n, &world.pr(n));
                return graphql(&format!(
                    r#"{{"repository":{{"squashMergeAllowed":true,"mergeCommitAllowed":false,"rebaseMergeAllowed":true,"pullRequest":{pr}}}}}"#
                ));
            }
            if query.contains("p0:pullRequest") {
                let n = vars["k0"].as_u64().unwrap_or(0);
                return graphql(&format!(r#"{{"repository":{{"p0":{}}}}}"#, node(n, &world.pr(n))));
            }
            if query.contains("markPullRequestReadyForReview") {
                return graphql(r#"{"markPullRequestReadyForReview":{"pullRequest":{"id":"x"}}}"#);
            }
            return graphql(r#"{"repository":{"pullRequest":{"id":"PR_1"}}}"#);
        }
        let n: u64 = req.path.split('/').nth(5).and_then(|s| s.parse().ok()).unwrap_or(0);
        match req.method.as_str() {
            "PUT" if world.refuse_merge == Some(n) => {
                Resp::new(405, r#"{"message":"Required status check is failing"}"#)
            }
            "PUT" => {
                world.set(n, |p| p.state = "MERGED");
                Resp::ok(r#"{"sha":"mergedsha","merged":true}"#)
            }
            "PATCH" => {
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
    let state = if p.state == "MERGED" { PrState::Merged } else { PrState::Open };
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
