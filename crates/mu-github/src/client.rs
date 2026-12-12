//! GitHub GraphQL and REST calls. Lookups are batched into one aliased query; REST reads send
//! `If-None-Match`; a rate limit blocks every call until it lifts.
use crate::repo::Repo;
use crate::token::Token;
use crate::types::*;
use reqwest::Method;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const DEFAULT_API: &str = "https://api.github.com";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const DEFAULT_BACKOFF: Duration = Duration::from_secs(60);
const MAX_BACKOFF: Duration = Duration::from_secs(3600);
const MAX_ETAGS: usize = 64;
const HEAD_CHUNK: usize = 25;
const NUMBER_CHUNK: usize = 25;
const REF_CHUNK: usize = 30;
const PRS_PER_HEAD: u32 = 20;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// GitHub asked us to wait; calls fail fast until then without touching the network.
    RateLimited {
        retry_after: Duration,
    },
    Unauthorized,
    NotFound,
    /// The PR's head is no longer the commit the caller last saw.
    HeadMoved {
        expected: String,
        actual: Option<String>,
    },
    /// GitHub or the PR's state forbids the action; the text says why.
    Refused(String),
    Http {
        status: u16,
        message: String,
    },
    Transport(String),
    Parse(String),
    Graphql(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RateLimited { retry_after } => write!(f, "GitHub rate limit; retry in {}s", retry_after.as_secs()),
            Self::Unauthorized => f.write_str("GitHub rejected the token"),
            Self::NotFound => f.write_str("not found on GitHub"),
            Self::HeadMoved { .. } => f.write_str("the PR's head moved since it was last read"),
            Self::Refused(why) => f.write_str(why),
            Self::Http { status, message } => write!(f, "GitHub {status}: {message}"),
            Self::Transport(e) => write!(f, "GitHub unreachable: {e}"),
            Self::Parse(e) => write!(f, "unexpected GitHub reply: {e}"),
            Self::Graphql(e) => write!(f, "GitHub: {e}"),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Default)]
struct State {
    blocked_until: Option<Instant>,
    etags: HashMap<String, (String, Vec<u8>)>,
}

struct Inner {
    http: reqwest::Client,
    token: Token,
    api: String,
    state: Mutex<State>,
}

#[derive(Clone)]
pub struct Client {
    inner: Arc<Inner>,
}

struct Reply {
    body: Vec<u8>,
}

impl Client {
    /// Talks to `MU_GITHUB_API` when set, else api.github.com.
    pub fn new(token: Token) -> Result<Self> {
        let api = std::env::var("MU_GITHUB_API").ok().filter(|s| !s.trim().is_empty());
        Self::with_api(token, api.as_deref().unwrap_or(DEFAULT_API))
    }

    /// `api` is the REST root; GraphQL is at `{api}/graphql`.
    pub fn with_api(token: Token, api: &str) -> Result<Self> {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            let _ = rustls::crypto::ring::default_provider().install_default();
        });
        let http = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| Error::Transport(e.to_string()))?;
        let inner =
            Inner { http, token, api: api.trim_end_matches('/').to_string(), state: Mutex::new(State::default()) };
        Ok(Self { inner: Arc::new(inner) })
    }

    /// How long calls will fail fast, if a rate limit is in force.
    pub fn rate_limited_for(&self) -> Option<Duration> {
        let st = self.inner.state.lock().unwrap_or_else(PoisonError::into_inner);
        st.blocked_until.and_then(|t| t.checked_duration_since(Instant::now())).filter(|d| !d.is_zero())
    }

    fn block_for(&self, wait: Duration) {
        let mut st = self.inner.state.lock().unwrap_or_else(PoisonError::into_inner);
        st.blocked_until = Some(Instant::now() + wait);
    }

    async fn send(&self, method: Method, url: &str, body: Option<String>, use_etag: bool) -> Result<Reply> {
        if let Some(retry_after) = self.rate_limited_for() {
            return Err(Error::RateLimited { retry_after });
        }
        let mut rb = self
            .inner
            .http
            .request(method, url)
            .bearer_auth(self.inner.token.expose())
            .header("Accept", "application/vnd.github+json")
            .header("User-Agent", "mu")
            .header("X-GitHub-Api-Version", "2022-11-28");
        if use_etag {
            let st = self.inner.state.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((etag, _)) = st.etags.get(url) {
                rb = rb.header("If-None-Match", etag.as_str());
            }
        }
        if let Some(b) = body {
            rb = rb.header("Content-Type", "application/json").body(b);
        }
        let resp = rb.send().await.map_err(|e| Error::Transport(e.without_url().to_string()))?;
        let status = resp.status().as_u16();
        let headers = resp.headers().clone();
        let bytes = resp.bytes().await.map_err(|e| Error::Transport(e.without_url().to_string()))?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let header = |k: &str| headers.get(k).and_then(|v| v.to_str().ok()).map(str::to_string);
        if let Some(wait) = rate_limit_wait(
            status,
            header("retry-after"),
            header("x-ratelimit-remaining"),
            header("x-ratelimit-reset"),
            now,
        ) {
            self.block_for(wait);
            return Err(Error::RateLimited { retry_after: wait });
        }
        if status == 304 {
            let st = self.inner.state.lock().unwrap_or_else(PoisonError::into_inner);
            return match st.etags.get(url) {
                Some((_, cached)) => Ok(Reply { body: cached.clone() }),
                None => Err(Error::Parse("304 without a cached body".into())),
            };
        }
        if status >= 400 {
            return Err(http_error(status, &bytes));
        }
        if use_etag && let Some(etag) = header("etag") {
            let mut st = self.inner.state.lock().unwrap_or_else(PoisonError::into_inner);
            if st.etags.len() >= MAX_ETAGS && !st.etags.contains_key(url) {
                st.etags.clear();
            }
            st.etags.insert(url.to_string(), (etag, bytes.to_vec()));
        }
        Ok(Reply { body: bytes.to_vec() })
    }

    async fn rest(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value> {
        let use_etag = method == Method::GET;
        let url = format!("{}{path}", self.inner.api);
        let reply = self.send(method, &url, body.map(|b| b.to_string()), use_etag).await?;
        if reply.body.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&reply.body).map_err(|e| Error::Parse(e.to_string()))
    }

    /// The `data` object of a GraphQL reply. Partial data survives errors about missing nodes.
    async fn graphql(&self, query: String, variables: Map<String, Value>) -> Result<Value> {
        let url = format!("{}/graphql", self.inner.api);
        let body = json!({ "query": query, "variables": variables }).to_string();
        let reply = self.send(Method::POST, &url, Some(body), false).await?;
        let v: Value = serde_json::from_slice(&reply.body).map_err(|e| Error::Parse(e.to_string()))?;
        let errors = v["errors"].as_array().map(Vec::as_slice).unwrap_or_default();
        if errors.iter().any(|e| e["type"] == "RATE_LIMITED") {
            self.block_for(DEFAULT_BACKOFF);
            return Err(Error::RateLimited { retry_after: DEFAULT_BACKOFF });
        }
        if v["data"].is_null() {
            let msg = errors.first().and_then(|e| e["message"].as_str()).unwrap_or("empty reply");
            return Err(Error::Graphql(msg.to_string()));
        }
        Ok(v["data"].clone())
    }

    /// For each branch, the PRs whose head it is (newest first, open and closed alike). A PR from a fork whose
    /// branch has the same name is not the branch's: only heads owned by `repo`'s owner count.
    pub async fn prs_for_heads(&self, repo: &Repo, branches: &[String]) -> Result<Vec<(String, Vec<PrSummary>)>> {
        let mut out = Vec::new();
        for chunk in branches.chunks(HEAD_CHUNK) {
            let mut vars = repo_vars(repo);
            let mut decl = String::from("$o:String!,$n:String!");
            let mut body = String::new();
            for (i, b) in chunk.iter().enumerate() {
                vars.insert(format!("b{i}"), json!(b));
                decl += &format!(",$b{i}:String!");
                body += &format!(
                    "h{i}:pullRequests(headRefName:$b{i},first:{PRS_PER_HEAD},orderBy:{{field:UPDATED_AT,direction:DESC}}){{nodes{{{PR_FIELDS}}}}}"
                );
            }
            let data = self.graphql(format!("query({decl}){{repository(owner:$o,name:$n){{{body}}}}}"), vars).await?;
            let repo_node = &data["repository"];
            if repo_node.is_null() {
                return Err(Error::NotFound);
            }
            for (i, b) in chunk.iter().enumerate() {
                let nodes = repo_node[format!("h{i}")]["nodes"].as_array().map(Vec::as_slice).unwrap_or_default();
                let own = nodes.iter().filter(|n| {
                    n["headRepositoryOwner"]["login"].as_str().is_some_and(|o| o.eq_ignore_ascii_case(&repo.owner))
                });
                out.push((b.clone(), own.filter_map(|n| parse_pr(repo, n)).collect()));
            }
        }
        Ok(out)
    }

    /// PRs by number, aligned with `numbers`; `None` for one that does not exist.
    pub async fn prs(&self, repo: &Repo, numbers: &[u64]) -> Result<Vec<Option<PrSummary>>> {
        let mut out = Vec::new();
        for chunk in numbers.chunks(NUMBER_CHUNK) {
            let mut vars = repo_vars(repo);
            let mut decl = String::from("$o:String!,$n:String!");
            let mut body = String::new();
            for (i, n) in chunk.iter().enumerate() {
                vars.insert(format!("k{i}"), json!(n));
                decl += &format!(",$k{i}:Int!");
                body += &format!("p{i}:pullRequest(number:$k{i}){{{PR_FIELDS}}}");
            }
            let data = self.graphql(format!("query({decl}){{repository(owner:$o,name:$n){{{body}}}}}"), vars).await?;
            let repo_node = &data["repository"];
            if repo_node.is_null() {
                return Err(Error::NotFound);
            }
            out.extend((0..chunk.len()).map(|i| parse_pr(repo, &repo_node[format!("p{i}")])));
        }
        Ok(out)
    }

    /// What `#n` is in each repo: a PR, an issue, or nothing. Aligned with `refs`.
    pub async fn resolve_refs(&self, refs: &[(Repo, u64)]) -> Result<Vec<Resolved>> {
        let mut out = Vec::new();
        for chunk in refs.chunks(REF_CHUNK) {
            let mut vars = Map::new();
            let mut decl = Vec::new();
            let mut body = String::new();
            for (i, (repo, n)) in chunk.iter().enumerate() {
                vars.insert(format!("o{i}"), json!(repo.owner));
                vars.insert(format!("n{i}"), json!(repo.name));
                vars.insert(format!("k{i}"), json!(n));
                decl.push(format!("$o{i}:String!,$n{i}:String!,$k{i}:Int!"));
                body += &format!(
                    "r{i}:repository(owner:$o{i},name:$n{i}){{issueOrPullRequest(number:$k{i}){{__typename \
                     ...on PullRequest{{state isDraft title url}} ...on Issue{{state stateReason title url}}}}}}"
                );
            }
            let data = self.graphql(format!("query({}){{{body}}}", decl.join(",")), vars).await?;
            out.extend((0..chunk.len()).map(|i| parse_resolved(&data[format!("r{i}")]["issueOrPullRequest"])));
        }
        Ok(out)
    }

    pub async fn pr_detail(&self, repo: &Repo, number: u64) -> Result<PrDetail> {
        let mut vars = repo_vars(repo);
        vars.insert("k".into(), json!(number));
        let query = format!(
            "query($o:String!,$n:String!,$k:Int!){{repository(owner:$o,name:$n){{\
             squashMergeAllowed mergeCommitAllowed rebaseMergeAllowed \
             pullRequest(number:$k){{{PR_FIELDS} body \
             checks:commits(last:1){{nodes{{commit{{statusCheckRollup{{contexts(first:100){{nodes{{__typename \
             ...on CheckRun{{name conclusion status detailsUrl title startedAt checkSuite{{workflowRun{{workflow{{name}}}}}}}} \
             ...on StatusContext{{context state targetUrl description createdAt}}}}}}}}}}}}}} \
             log:commits(last:100){{nodes{{commit{{oid messageHeadline}}}}}} \
             reviews(last:100){{nodes{{author{{login}} state submittedAt}}}} \
             reviewRequests(first:30){{nodes{{requestedReviewer{{__typename ...on User{{login}} ...on Team{{name}}}}}}}} \
             comments(last:100){{nodes{{author{{login}} createdAt body}}}} \
             reviewThreads(last:50){{nodes{{path line comments(first:20){{nodes{{author{{login}} createdAt body}}}}}}}}\
             }}}}}}"
        );
        let data = self.graphql(query, vars).await?;
        let r = &data["repository"];
        let node = &r["pullRequest"];
        let summary = parse_pr(repo, node).ok_or(Error::NotFound)?;
        let mut allowed = Vec::new();
        for (flag, m) in [
            ("squashMergeAllowed", MergeMethod::Squash),
            ("mergeCommitAllowed", MergeMethod::Merge),
            ("rebaseMergeAllowed", MergeMethod::Rebase),
        ] {
            if r[flag].as_bool().unwrap_or(false) {
                allowed.push(m);
            }
        }
        let contexts = nodes(&node["checks"]["nodes"][0]["commit"]["statusCheckRollup"]["contexts"]);
        Ok(PrDetail {
            summary,
            body: text(&node["body"]),
            checks: dedupe_checks(contexts.iter().filter_map(parse_check).collect()),
            reviews: latest_reviews(nodes(&node["reviews"])),
            requested_reviewers: nodes(&node["reviewRequests"])
                .iter()
                .map(|n| {
                    let who = &n["requestedReviewer"];
                    text(if who["login"].is_string() { &who["login"] } else { &who["name"] })
                })
                .filter(|s| !s.is_empty())
                .collect(),
            comments: parse_comments(node),
            commits: nodes(&node["log"])
                .iter()
                .map(|n| Commit { sha: text(&n["commit"]["oid"]), headline: text(&n["commit"]["messageHeadline"]) })
                .collect(),
            allowed_merge_methods: allowed,
        })
    }

    /// Merges after checking the head is still `expected_head_sha`; GitHub re-checks it too. Returns the merge commit.
    pub async fn merge(
        &self,
        repo: &Repo,
        number: u64,
        method: MergeMethod,
        expected_head_sha: &str,
        title: Option<&str>,
    ) -> Result<String> {
        let current = self.prs(repo, &[number]).await?.pop().flatten().ok_or(Error::NotFound)?;
        mergeable_now(&current, expected_head_sha)?;
        let mut body = json!({ "merge_method": method.api(), "sha": expected_head_sha });
        if let Some(t) = title {
            body["commit_title"] = json!(t);
        }
        let path = format!("/repos/{}/{}/pulls/{number}/merge", repo.owner, repo.name);
        match self.rest(Method::PUT, &path, Some(body)).await {
            Ok(v) => Ok(text(&v["sha"])),
            Err(Error::Http { status: 409, .. }) => {
                Err(Error::HeadMoved { expected: expected_head_sha.into(), actual: None })
            }
            Err(Error::Http { status: 405 | 422, message }) => Err(Error::Refused(message)),
            Err(e) => Err(e),
        }
    }

    pub async fn close(&self, repo: &Repo, number: u64) -> Result<()> {
        let path = format!("/repos/{}/{}/pulls/{number}", repo.owner, repo.name);
        self.rest(Method::PATCH, &path, Some(json!({ "state": "closed" }))).await.map(|_| ())
    }

    /// Points the PR at another base branch.
    pub async fn update_base(&self, repo: &Repo, number: u64, base: &str) -> Result<()> {
        let path = format!("/repos/{}/{}/pulls/{number}", repo.owner, repo.name);
        match self.rest(Method::PATCH, &path, Some(json!({ "base": base }))).await {
            Ok(_) => Ok(()),
            Err(Error::Http { status: 422, message }) => Err(Error::Refused(message)),
            Err(e) => Err(e),
        }
    }

    pub async fn mark_ready(&self, repo: &Repo, number: u64) -> Result<()> {
        let mut vars = repo_vars(repo);
        vars.insert("k".into(), json!(number));
        let data = self
            .graphql(
                "query($o:String!,$n:String!,$k:Int!){repository(owner:$o,name:$n){pullRequest(number:$k){id}}}".into(),
                vars,
            )
            .await?;
        let id = data["repository"]["pullRequest"]["id"].as_str().ok_or(Error::NotFound)?.to_string();
        let mut vars = Map::new();
        vars.insert("id".into(), json!(id));
        self.graphql(
            "mutation($id:ID!){markPullRequestReadyForReview(input:{pullRequestId:$id}){pullRequest{id}}}".into(),
            vars,
        )
        .await
        .map(|_| ())
    }

    /// Merges `steps` (a stack, bottom first) into `base` one after the other. Before each merge after the first, a PR
    /// that GitHub has not retargeted to `base` is, and read again. Stops at the first step that fails.
    pub async fn merge_stack(&self, repo: &Repo, steps: &[StackStep], method: MergeMethod, base: &str) -> StackMerge {
        let mut merged = Vec::new();
        for (i, step) in steps.iter().enumerate() {
            let sent = async {
                if i > 0 {
                    let now = self.prs(repo, &[step.number]).await?.pop().flatten().ok_or(Error::NotFound)?;
                    mergeable_now(&now, &step.expected_head_sha)?;
                    if now.base_ref != base {
                        self.update_base(repo, step.number, base).await?;
                    }
                }
                self.merge(repo, step.number, method, &step.expected_head_sha, step.title.as_deref()).await
            }
            .await;
            match sent {
                Ok(_) => merged.push(step.number),
                Err(error) => return StackMerge { merged, failed: Some((step.number, error)) },
            }
        }
        StackMerge { merged, failed: None }
    }

    /// Re-runs the failed jobs of each workflow's latest run for `head_sha`. Returns how many runs it restarted.
    pub async fn rerun_failed_checks(&self, repo: &Repo, head_sha: &str) -> Result<usize> {
        if head_sha.is_empty() || !head_sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Error::Refused("not a commit sha".into()));
        }
        let path = format!("/repos/{}/{}/actions/runs?head_sha={head_sha}&per_page=100", repo.owner, repo.name);
        let runs = self.rest(Method::GET, &path, None).await?;
        let mut latest: HashMap<u64, &Value> = HashMap::new();
        for run in nodes_array(&runs["workflow_runs"]) {
            let wf = run["workflow_id"].as_u64().unwrap_or(0);
            if latest.get(&wf).is_none_or(|l| l["run_number"].as_u64() < run["run_number"].as_u64()) {
                latest.insert(wf, run);
            }
        }
        let mut ids: Vec<u64> = latest
            .values()
            .filter(|r| matches!(r["conclusion"].as_str(), Some("failure" | "timed_out" | "cancelled")))
            .filter_map(|r| r["id"].as_u64())
            .collect();
        ids.sort_unstable();
        for id in &ids {
            let p = format!("/repos/{}/{}/actions/runs/{id}/rerun-failed-jobs", repo.owner, repo.name);
            self.rest(Method::POST, &p, None).await?;
        }
        Ok(ids.len())
    }
}

/// Whether `pr` still has the head the user saw and is open to be merged (not a draft, merged or closed).
fn mergeable_now(pr: &PrSummary, expected_head_sha: &str) -> Result<()> {
    if pr.head_sha != expected_head_sha {
        return Err(Error::HeadMoved { expected: expected_head_sha.into(), actual: Some(pr.head_sha.clone()) });
    }
    match pr.state {
        PrState::Open => Ok(()),
        PrState::Draft => Err(Error::Refused("the pull request is a draft".into())),
        PrState::Merged => Err(Error::Refused("the pull request is already merged".into())),
        PrState::Closed => Err(Error::Refused("the pull request is closed".into())),
    }
}

/// How long to wait, when the reply is a rate-limit refusal.
pub(crate) fn rate_limit_wait(
    status: u16,
    retry_after: Option<String>,
    remaining: Option<String>,
    reset: Option<String>,
    now_epoch: u64,
) -> Option<Duration> {
    let exhausted = remaining.as_deref().map(str::trim) == Some("0");
    if !(status == 429 || (status == 403 && (retry_after.is_some() || exhausted))) {
        return None;
    }
    let from_retry = retry_after.and_then(|s| s.trim().parse::<u64>().ok()).map(Duration::from_secs);
    let from_reset =
        reset.and_then(|s| s.trim().parse::<u64>().ok()).map(|r| Duration::from_secs(r.saturating_sub(now_epoch)));
    Some(from_retry.or(from_reset).unwrap_or(DEFAULT_BACKOFF).clamp(Duration::from_secs(1), MAX_BACKOFF))
}

fn http_error(status: u16, body: &[u8]) -> Error {
    let message = serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| v["message"].as_str().map(str::to_string))
        .unwrap_or_else(|| String::from_utf8_lossy(body).chars().take(200).collect());
    match status {
        401 => Error::Unauthorized,
        404 => Error::NotFound,
        _ => Error::Http { status, message },
    }
}

fn repo_vars(repo: &Repo) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("o".into(), json!(repo.owner));
    m.insert("n".into(), json!(repo.name));
    m
}

const PR_FIELDS: &str = "number title url state isDraft headRefName headRepositoryOwner{login} baseRefName headRefOid mergeable mergeStateStatus \
    reviewDecision updatedAt commits(last:1){nodes{commit{statusCheckRollup{state}}}}";

fn text(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

fn nodes_array(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn nodes(connection: &Value) -> &[Value] {
    nodes_array(if connection["nodes"].is_array() { &connection["nodes"] } else { connection })
}

fn parse_pr(repo: &Repo, n: &Value) -> Option<PrSummary> {
    let number = n["number"].as_u64()?;
    let state = match n["state"].as_str()? {
        "MERGED" => PrState::Merged,
        "CLOSED" => PrState::Closed,
        _ if n["isDraft"].as_bool() == Some(true) => PrState::Draft,
        _ => PrState::Open,
    };
    let checks = match n["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"].as_str() {
        Some("FAILURE" | "ERROR") => ChecksRollup::Failing,
        Some("PENDING" | "EXPECTED") => ChecksRollup::Pending,
        Some("SUCCESS") => ChecksRollup::Passing,
        _ => ChecksRollup::None,
    };
    let review = match n["reviewDecision"].as_str() {
        Some("APPROVED") => ReviewDecision::Approved,
        Some("CHANGES_REQUESTED") => ReviewDecision::ChangesRequested,
        Some("REVIEW_REQUIRED") => ReviewDecision::ReviewRequired,
        _ => ReviewDecision::None,
    };
    let mergeable = match (n["mergeable"].as_str(), n["mergeStateStatus"].as_str()) {
        (Some("CONFLICTING"), _) | (_, Some("DIRTY")) => Mergeable::Conflicts,
        (_, Some("BEHIND")) => Mergeable::Behind,
        (Some("MERGEABLE"), _) => Mergeable::Clean,
        _ => Mergeable::Unknown,
    };
    Some(PrSummary {
        repo: repo.clone(),
        number,
        title: text(&n["title"]),
        url: text(&n["url"]),
        state,
        head_ref: text(&n["headRefName"]),
        base_ref: text(&n["baseRefName"]),
        head_sha: text(&n["headRefOid"]),
        checks,
        review,
        mergeable,
        updated_at: text(&n["updatedAt"]),
    })
}

fn parse_resolved(n: &Value) -> Resolved {
    let (title, url) = (text(&n["title"]), text(&n["url"]));
    match n["__typename"].as_str() {
        Some("PullRequest") => {
            let state = match n["state"].as_str() {
                Some("MERGED") => PrState::Merged,
                Some("CLOSED") => PrState::Closed,
                _ if n["isDraft"].as_bool() == Some(true) => PrState::Draft,
                _ => PrState::Open,
            };
            Resolved::Pr(PrLite { state, title, url })
        }
        Some("Issue") => {
            let state = match (n["state"].as_str(), n["stateReason"].as_str()) {
                (Some("CLOSED"), Some("NOT_PLANNED")) => IssueState::NotPlanned,
                (Some("CLOSED"), _) => IssueState::Completed,
                _ => IssueState::Open,
            };
            Resolved::Issue(IssueLite { state, title, url })
        }
        _ => Resolved::Missing,
    }
}

fn parse_check(n: &Value) -> Option<CheckItem> {
    match n["__typename"].as_str()? {
        "CheckRun" => {
            let conclusion = if n["status"].as_str() != Some("COMPLETED") {
                CheckConclusion::Pending
            } else {
                match n["conclusion"].as_str() {
                    Some("SUCCESS") => CheckConclusion::Success,
                    Some("NEUTRAL") => CheckConclusion::Neutral,
                    Some("SKIPPED") => CheckConclusion::Skipped,
                    Some("CANCELLED") => CheckConclusion::Cancelled,
                    _ => CheckConclusion::Failure,
                }
            };
            let title = text(&n["title"]);
            Some(CheckItem {
                name: text(&n["name"]),
                workflow: n["checkSuite"]["workflowRun"]["workflow"]["name"].as_str().map(str::to_string),
                conclusion,
                url: n["detailsUrl"].as_str().map(str::to_string),
                summary: if title.is_empty() { conclusion_word(conclusion).into() } else { title },
                started_at: text(&n["startedAt"]),
            })
        }
        "StatusContext" => {
            let conclusion = match n["state"].as_str() {
                Some("SUCCESS") => CheckConclusion::Success,
                Some("PENDING" | "EXPECTED") => CheckConclusion::Pending,
                _ => CheckConclusion::Failure,
            };
            let desc = text(&n["description"]);
            Some(CheckItem {
                name: text(&n["context"]),
                workflow: None,
                conclusion,
                url: n["targetUrl"].as_str().map(str::to_string),
                summary: if desc.is_empty() { conclusion_word(conclusion).into() } else { desc },
                started_at: text(&n["createdAt"]),
            })
        }
        _ => None,
    }
}

fn conclusion_word(c: CheckConclusion) -> &'static str {
    match c {
        CheckConclusion::Failure => "failed",
        CheckConclusion::Cancelled => "cancelled",
        CheckConclusion::Pending => "running",
        CheckConclusion::Success => "passed",
        CheckConclusion::Neutral => "neutral",
        CheckConclusion::Skipped => "skipped",
    }
}

/// Per reviewer: the latest approval, change request or dismissal; a plain comment only when that is all they left.
fn latest_reviews(list: &[Value]) -> Vec<Review> {
    let mut by_author: Vec<Review> = Vec::new();
    for n in list {
        let verdict = match n["state"].as_str() {
            Some("APPROVED") => ReviewVerdict::Approved,
            Some("CHANGES_REQUESTED") => ReviewVerdict::ChangesRequested,
            Some("DISMISSED") => ReviewVerdict::Dismissed,
            Some("COMMENTED") => ReviewVerdict::Commented,
            _ => continue,
        };
        let r = Review { author: text(&n["author"]["login"]), verdict, submitted_at: text(&n["submittedAt"]) };
        match by_author.iter_mut().find(|o| o.author == r.author) {
            Some(o) => {
                let (o_plain, r_plain) = (o.verdict == ReviewVerdict::Commented, r.verdict == ReviewVerdict::Commented);
                let replace = match (o_plain, r_plain) {
                    (true, false) => true,
                    (false, true) => false,
                    _ => r.submitted_at >= o.submitted_at,
                };
                if replace {
                    *o = r;
                }
            }
            None => by_author.push(r),
        }
    }
    by_author
}

fn parse_comments(pr: &Value) -> Vec<Comment> {
    let one = |n: &Value, path: Option<String>, line: Option<u32>| Comment {
        author: text(&n["author"]["login"]),
        created_at: text(&n["createdAt"]),
        body: text(&n["body"]),
        path,
        line,
    };
    let mut out: Vec<Comment> = nodes(&pr["comments"]).iter().map(|n| one(n, None, None)).collect();
    for thread in nodes(&pr["reviewThreads"]) {
        let path = thread["path"].as_str().map(str::to_string);
        let line = thread["line"].as_u64().and_then(|l| u32::try_from(l).ok());
        out.extend(nodes(&thread["comments"]).iter().map(|n| one(n, path.clone(), line)));
    }
    out.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    out
}

#[cfg(test)]
mod tests;
