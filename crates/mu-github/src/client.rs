//! GitHub GraphQL and REST calls. Lookups are batched into one aliased query; REST reads send
//! `If-None-Match`; a rate limit blocks every call until it lifts.
use crate::repo::Repo;
use crate::token::Token;
use crate::types::*;
use reqwest::Method;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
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
const FILES_PER_PAGE: usize = 100;
const PR_FILE_LIMIT: usize = 3000;
const COMMIT_FILE_LIMIT: usize = 3000;
const COMPARE_FILE_LIMIT: usize = 300;
const MAX_FILE_BYTES: usize = 1024 * 1024;
const MAX_LOG_BYTES: usize = 64 * 1024;
const MAX_LOG_LINES: usize = 200;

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
    etags: HashMap<String, (String, Reply)>,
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

#[derive(Clone)]
struct Reply {
    body: Vec<u8>,
    has_next: bool,
    /// Where a redirect points; redirects are not followed.
    location: Option<String>,
}

impl Reply {
    fn json(&self) -> Result<Value> {
        if self.body.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&self.body).map_err(|e| Error::Parse(e.to_string()))
    }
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
            let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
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
        self.send_with_accept(method, url, body, use_etag, "application/vnd.github+json").await
    }

    async fn send_with_accept(
        &self,
        method: Method,
        url: &str,
        body: Option<String>,
        use_etag: bool,
        accept: &str,
    ) -> Result<Reply> {
        if let Some(retry_after) = self.rate_limited_for() {
            return Err(Error::RateLimited { retry_after });
        }
        let mut rb = self
            .inner
            .http
            .request(method, url)
            .bearer_auth(self.inner.token.expose())
            .header("Accept", accept)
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
                Some((_, cached)) => Ok(cached.clone()),
                None => Err(Error::Parse("304 without a cached body".into())),
            };
        }
        if status >= 400 {
            return Err(http_error(status, &bytes));
        }
        // Only use the relation, not the URL: the next request stays on our API origin.
        let has_next = headers.get_all("link").iter().filter_map(|v| v.to_str().ok()).any(|link| {
            link.split(',')
                .filter_map(|part| part.split_once('>'))
                .any(|(_, params)| params.split(';').any(|p| matches!(p.trim(), "rel=\"next\"" | "rel=next")))
        });
        let location = (300..400).contains(&status).then(|| header("location")).flatten();
        let reply = Reply { body: bytes.to_vec(), has_next, location };
        if use_etag && let Some(etag) = header("etag") {
            let mut st = self.inner.state.lock().unwrap_or_else(PoisonError::into_inner);
            if st.etags.len() >= MAX_ETAGS && !st.etags.contains_key(url) {
                st.etags.clear();
            }
            st.etags.insert(url.to_string(), (etag, reply.clone()));
        }
        Ok(reply)
    }

    async fn rest(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value> {
        let use_etag = method == Method::GET;
        let url = format!("{}{path}", self.inner.api);
        let reply = self.send(method, &url, body.map(|b| b.to_string()), use_etag).await?;
        reply.json()
    }

    /// The `data` object of a GraphQL reply. Partial data survives errors about missing nodes.
    async fn graphql(&self, query: String, variables: Map<String, Value>) -> Result<Value> {
        self.graphql_data(query, variables, true).await
    }

    async fn graphql_data(&self, query: String, variables: Map<String, Value>, allow_partial: bool) -> Result<Value> {
        let url = format!("{}/graphql", self.inner.api);
        let body = json!({ "query": query, "variables": variables }).to_string();
        let reply = self.send(Method::POST, &url, Some(body), false).await?;
        let v: Value = serde_json::from_slice(&reply.body).map_err(|e| Error::Parse(e.to_string()))?;
        let errors = v["errors"].as_array().map(Vec::as_slice).unwrap_or_default();
        if errors.iter().any(|e| e["type"] == "RATE_LIMITED") {
            self.block_for(DEFAULT_BACKOFF);
            return Err(Error::RateLimited { retry_after: DEFAULT_BACKOFF });
        }
        if v["data"].is_null() || (!allow_partial && !errors.is_empty()) {
            let msg = errors.first().and_then(|e| e["message"].as_str()).unwrap_or("empty reply");
            return Err(Error::Graphql(msg.to_string()));
        }
        Ok(v["data"].clone())
    }

    pub async fn search_open_prs(&self, limit: u32) -> Result<[Vec<PrSummary>; 2]> {
        let viewer = self.graphql("{viewer{login}}".into(), Map::new()).await?;
        let login = viewer["viewer"]["login"].as_str().ok_or_else(|| Error::Parse("missing viewer login".into()))?;
        let vars = Map::from_iter([
            ("review".into(), json!(format!("is:pr is:open review-requested:{login} sort:updated-desc"))),
            ("mine".into(), json!(format!("is:pr is:open author:{login} sort:updated-desc"))),
            ("limit".into(), json!(limit.clamp(1, 100))),
        ]);
        let fields = format!("nodes{{... on PullRequest{{repository{{name owner{{login}}}} {PR_FIELDS}}}}}");
        let data = self.graphql(format!(
            "query($review:String!,$mine:String!,$limit:Int!){{review:search(query:$review,type:ISSUE,first:$limit){{{fields}}} mine:search(query:$mine,type:ISSUE,first:$limit){{{fields}}}}}"
        ), vars).await?;
        Ok(["review", "mine"].map(|group| {
            data[group]["nodes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|n| {
                    let repo =
                        Repo::github(n["repository"]["owner"]["login"].as_str()?, n["repository"]["name"].as_str()?);
                    parse_pr(&repo, n)
                })
                .filter(|p| p.state.is_live())
                .collect()
        }))
    }

    pub async fn viewer_login(&self) -> Result<String> {
        let viewer = self.graphql("{viewer{login}}".into(), Map::new()).await?;
        viewer["viewer"]["login"]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| Error::Parse("missing viewer login".into()))
    }

    pub async fn default_branch(&self, repo: &Repo) -> Result<String> {
        let v = self.rest(Method::GET, &format!("/repos/{repo}"), None).await?;
        v["default_branch"].as_str().map(str::to_string).ok_or_else(|| Error::Parse("missing default branch".into()))
    }

    pub async fn search_prs(&self, query: &str, limit: u32) -> Result<Vec<PrSummary>> {
        Ok(self.search_prs_page(query, limit, None).await?.0)
    }

    /// One page of a search, and the cursor of the next one when there is one.
    pub async fn search_prs_page(
        &self,
        query: &str,
        limit: u32,
        cursor: Option<&str>,
    ) -> Result<(Vec<PrSummary>, Option<String>)> {
        let trimmed = query.trim();
        let lower = trimmed.to_ascii_lowercase();
        let q = if lower.contains("is:pr") || lower.contains("type:pr") {
            trimmed.to_string()
        } else if trimmed.is_empty() {
            "is:pr is:open sort:updated-desc".to_string()
        } else {
            format!("is:pr {trimmed} sort:updated-desc")
        };
        let vars = Map::from_iter([
            ("q".into(), json!(q)),
            ("limit".into(), json!(limit.clamp(1, 100))),
            ("cursor".into(), json!(cursor)),
        ]);
        let fields = format!(
            "pageInfo{{hasNextPage endCursor}} nodes{{... on PullRequest{{repository{{name owner{{login}}}} {PR_FIELDS}}}}}"
        );
        let data = self
            .graphql(
                format!(
                    "query($q:String!,$limit:Int!,$cursor:String){{search(query:$q,type:ISSUE,first:$limit,after:$cursor){{{fields}}}}}"
                ),
                vars,
            )
            .await?;
        let page = &data["search"]["pageInfo"];
        let next = (page["hasNextPage"] == true).then(|| page["endCursor"].as_str().map(str::to_string)).flatten();
        let prs = data["search"]["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|n| {
                let repo = Repo::github(n["repository"]["owner"]["login"].as_str()?, n["repository"]["name"].as_str()?);
                parse_pr(&repo, n)
            })
            .collect();
        Ok((prs, next))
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

    pub async fn pr_files(&self, repo: &Repo, number: u64) -> Result<PrFiles> {
        let url = self.files_url(repo, &["pulls", &number.to_string(), "files"])?;
        self.paged_files(&url, PR_FILE_LIMIT, false).await
    }

    pub async fn commit_files(&self, repo: &Repo, sha: &str) -> Result<PrFiles> {
        let url = self.files_url(repo, &["commits", sha])?;
        self.paged_files(&url, COMMIT_FILE_LIMIT, true).await
    }

    pub async fn compare(&self, repo: &Repo, base: &str, head: &str) -> Result<PrFiles> {
        let url = self.files_url(repo, &["compare", &format!("{base}...{head}")])?;
        // Only page one has files. Pagination of comparison commits does not affect that list.
        let reply = self.send(Method::GET, &format!("{url}?per_page=1&page=1"), None, true).await?;
        let files = parse_files(&reply.json()?["files"], COMPARE_FILE_LIMIT)?;
        let truncated = files.len() == COMPARE_FILE_LIMIT;
        Ok(PrFiles { files, truncated })
    }

    /// Raw UTF-8 text of a file at `git_ref`, used for expanding diff context lines on demand.
    pub async fn file_contents(&self, repo: &Repo, path: &str, git_ref: &str) -> Result<String> {
        let mut url = self.files_url(repo, &["contents"])?;
        {
            let mut segments =
                url.path_segments_mut().map_err(|_| Error::Transport("invalid GitHub API URL".into()))?;
            for part in path.split('/').filter(|p| !p.is_empty()) {
                segments.push(part);
            }
        }
        url.query_pairs_mut().append_pair("ref", git_ref);
        let reply =
            self.send_with_accept(Method::GET, url.as_str(), None, true, "application/vnd.github.raw+json").await?;
        if reply.body.len() > MAX_FILE_BYTES {
            return Err(Error::Refused("File is too large to expand".into()));
        }
        String::from_utf8(reply.body).map_err(|_| Error::Refused("Binary file cannot be expanded".into()))
    }

    /// Tail of a GitHub Actions job log, capped to the last lines so large logs stay bounded.
    pub async fn check_run_log(&self, repo: &Repo, job_id: u64) -> Result<String> {
        Ok(self.check_run_log_tail(repo, job_id).await?.0)
    }

    /// The log's tail, and whether anything before it was left out.
    pub async fn check_run_log_tail(&self, repo: &Repo, job_id: u64) -> Result<(String, bool)> {
        let id = job_id.to_string();
        let url = self.files_url(repo, &["actions", "jobs", &id, "logs"])?;
        let mut reply = self.send_with_accept(Method::GET, url.as_str(), None, false, "text/plain").await?;
        if let Some(location) = reply.location.take() {
            // GitHub redirects to a signed URL on another host, which must not get the token.
            let transport = |e: reqwest::Error| Error::Transport(e.without_url().to_string());
            let resp = self.inner.http.get(location).send().await.map_err(transport)?;
            let status = resp.status().as_u16();
            let bytes = resp.bytes().await.map_err(transport)?;
            if status >= 300 {
                return Err(Error::Http { status, message: "could not download the log".into() });
            }
            reply.body = bytes.to_vec();
        }
        let text = String::from_utf8_lossy(&reply.body);
        let lines: Vec<&str> = text.lines().collect();
        let start = lines.len().saturating_sub(MAX_LOG_LINES);
        let mut tail = lines[start..].join("\n");
        let mut truncated = start > 0;
        if tail.len() > MAX_LOG_BYTES {
            let mut cut = tail.len() - MAX_LOG_BYTES;
            while cut < tail.len() && !tail.is_char_boundary(cut) {
                cut += 1;
            }
            tail = tail[cut..].to_string();
            truncated = true;
        }
        Ok((tail, truncated))
    }

    fn files_url(&self, repo: &Repo, suffix: &[&str]) -> Result<reqwest::Url> {
        let mut url =
            reqwest::Url::parse(&self.inner.api).map_err(|_| Error::Transport("invalid GitHub API URL".into()))?;
        url.path_segments_mut()
            .map_err(|_| Error::Transport("invalid GitHub API URL".into()))?
            .pop_if_empty()
            .extend(["repos", &repo.owner, &repo.name])
            .extend(suffix.iter().copied());
        Ok(url)
    }

    async fn paged_files(&self, url: &reqwest::Url, limit: usize, wrapped: bool) -> Result<PrFiles> {
        let mut files = Vec::new();
        for page in 1..=limit.div_ceil(FILES_PER_PAGE) {
            let url = format!("{url}?per_page={FILES_PER_PAGE}&page={page}");
            let reply = self.send(Method::GET, &url, None, true).await?;
            let body = reply.json()?;
            let list = if wrapped { &body["files"] } else { &body };
            files.extend(parse_files(list, limit - files.len())?);
            if files.len() == limit || !reply.has_next {
                let truncated = files.len() == limit;
                return Ok(PrFiles { files, truncated });
            }
        }
        Ok(PrFiles { files, truncated: true })
    }

    pub async fn viewed_files(&self, repo: &Repo, number: u64) -> Result<HashMap<String, ViewedState>> {
        let query = "query($o:String!,$n:String!,$k:Int!,$cursor:String){repository(owner:$o,name:$n){\
            pullRequest(number:$k){files(first:100,after:$cursor){\
                totalCount nodes{path viewerViewedState} pageInfo{hasNextPage endCursor}}}}}";
        let mut vars = repo_vars(repo);
        vars.insert("k".into(), json!(number));
        vars.insert("cursor".into(), Value::Null);
        let mut seen = HashSet::new();
        let mut page_budget = None;
        let mut viewed = HashMap::new();
        loop {
            let data = self.graphql_data(query.into(), vars.clone(), false).await?;
            let pr = &data["repository"]["pullRequest"];
            if pr.is_null() {
                return Err(Error::NotFound);
            }
            let files = &pr["files"];
            // Each page must advance through a connection with finitely many files.
            let remaining = page_budget.get_or_insert_with(|| files["totalCount"].as_u64().unwrap_or_default());
            *remaining = remaining.saturating_sub(1);
            for file in files["nodes"].as_array().ok_or_else(|| Error::Parse("missing viewed files".into()))? {
                let path = file["path"].as_str().ok_or_else(|| Error::Parse("missing viewed file path".into()))?;
                let state = match file["viewerViewedState"].as_str() {
                    Some("VIEWED") => ViewedState::Viewed,
                    Some("UNVIEWED") => ViewedState::Unviewed,
                    Some("DISMISSED") => ViewedState::Dismissed,
                    _ => return Err(Error::Parse("unknown file viewed state".into())),
                };
                viewed.insert(path.to_string(), state);
            }
            match files["pageInfo"]["hasNextPage"].as_bool() {
                Some(false) => return Ok(viewed),
                Some(true) => {
                    if *remaining == 0 {
                        return Err(Error::Parse("viewed files pagination exceeded its total count".into()));
                    }
                    let cursor = files["pageInfo"]["endCursor"]
                        .as_str()
                        .filter(|s| !s.is_empty() && seen.insert(s.to_string()))
                        .ok_or_else(|| Error::Parse("missing or repeated viewed files cursor".into()))?;
                    vars.insert("cursor".into(), json!(cursor));
                }
                None => return Err(Error::Parse("missing viewed files page info".into())),
            }
        }
    }

    pub async fn set_file_viewed(&self, pr_id: &str, path: &str, viewed: bool) -> Result<()> {
        let name = if viewed { "markFileAsViewed" } else { "unmarkFileAsViewed" };
        let query = format!(
            "mutation($id:ID!,$path:String!){{{name}(input:{{pullRequestId:$id,path:$path}}){{pullRequest{{id}}}}}}"
        );
        let vars = Map::from_iter([("id".into(), json!(pr_id)), ("path".into(), json!(path))]);
        let data = self.graphql_data(query, vars, false).await?;
        if data[name]["pullRequest"]["id"].as_str().is_none() {
            return Err(Error::Graphql("missing updated pull request".into()));
        }
        Ok(())
    }

    async fn last_submitted_review_commit(&self, repo: &Repo, number: u64, viewer: &str) -> Result<Option<String>> {
        // Resolve a pending latest review without looking through other reviewers' pages.
        let mut vars = repo_vars(repo);
        vars.insert("k".into(), json!(number));
        vars.insert("viewer".into(), json!(viewer));
        let query = "query($o:String!,$n:String!,$k:Int!,$viewer:String!){repository(owner:$o,name:$n){\
            pullRequest(number:$k){\
                reviews(last:1,author:$viewer,states:[APPROVED,CHANGES_REQUESTED,COMMENTED,DISMISSED]){\
                    nodes{commit{oid}}}}}}";
        let data = self.graphql_data(query.into(), vars, false).await?;
        Ok(data["repository"]["pullRequest"]["reviews"]["nodes"][0]["commit"]["oid"].as_str().map(str::to_string))
    }

    async fn pending_review(&self, pr: &Value, review: &Value) -> Result<Option<PendingReview>> {
        if review["state"] != "PENDING" {
            return Ok(None);
        }
        let id = review["id"].as_str().ok_or_else(|| Error::Parse("missing pending review ID".into()))?;
        let total = review["comments"]["totalCount"].as_u64().unwrap_or_default();
        let mut pending = PendingReview { id: id.into(), comments: Vec::new() };
        if total == 0 {
            return Ok(Some(pending));
        }
        // Sides are on GraphQL threads, not review comments. Look beyond the display window when needed.
        let mut threads = &pr["reviewThreads"];
        let mut thread_cursors = HashSet::new();
        let mut page;
        loop {
            for thread in nodes(threads) {
                collect_pending(thread, &thread["comments"], &mut pending);
                let mut comments = &thread["comments"];
                let mut comment_cursors = HashSet::new();
                let mut comment_page;
                while (pending.comments.len() as u64) < total {
                    let Some(cursor) = page_cursor(comments, "hasNextPage", "endCursor")? else { break };
                    if !comment_cursors.insert(cursor.to_owned()) {
                        return Err(Error::Parse("repeated review comment cursor".into()));
                    }
                    let vars = Map::from_iter([("id".into(), thread["id"].clone()), ("cursor".into(), json!(cursor))]);
                    let query = format!(
                        "query($id:ID!,$cursor:String!){{node(id:$id){{...on PullRequestReviewThread{{\
                         comments(first:100,after:$cursor){{pageInfo{{hasNextPage endCursor}} nodes{{{THREAD_COMMENT_FIELDS}}}}}}}}}}}"
                    );
                    comment_page = self.graphql_data(query, vars, false).await?;
                    comments = &comment_page["node"]["comments"];
                    collect_pending(thread, comments, &mut pending);
                }
                if (pending.comments.len() as u64) >= total {
                    return Ok(Some(pending));
                }
            }
            let Some(cursor) = page_cursor(threads, "hasPreviousPage", "startCursor")? else { break };
            if !thread_cursors.insert(cursor.to_owned()) {
                return Err(Error::Parse("repeated review thread cursor".into()));
            }
            let vars = Map::from_iter([("id".into(), pr["id"].clone()), ("cursor".into(), json!(cursor))]);
            let fields = thread_fields();
            let query = format!(
                "query($id:ID!,$cursor:String!){{node(id:$id){{...on PullRequest{{\
                 reviewThreads(last:50,before:$cursor){{pageInfo{{hasPreviousPage startCursor}} nodes{{{fields}}}}}}}}}}}"
            );
            page = self.graphql_data(query, vars, false).await?;
            threads = &page["node"]["reviewThreads"];
        }
        Ok(Some(pending))
    }

    pub async fn pr_detail(&self, repo: &Repo, number: u64) -> Result<PrDetail> {
        let mut vars = repo_vars(repo);
        vars.insert("k".into(), json!(number));
        let fields = thread_fields();
        let query = format!(
            "query($o:String!,$n:String!,$k:Int!){{viewer{{login}} repository(owner:$o,name:$n){{\
             viewerPermission squashMergeAllowed mergeCommitAllowed rebaseMergeAllowed autoMergeAllowed deleteBranchOnMerge \
             mergeCommitTitle mergeCommitMessage squashMergeCommitTitle squashMergeCommitMessage \
             pullRequest(number:$k){{{PR_FIELDS} {PR_DETAIL_FIELDS} \
                 reviewThreads(last:50){{totalCount pageInfo{{hasPreviousPage startCursor}} nodes{{{fields}}}}}}}}}}}"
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
        let contexts = &node["checks"]["nodes"][0]["commit"]["statusCheckRollup"]["contexts"];
        let omitted = Omitted {
            comments: omitted_nodes(&node["comments"]),
            threads: omitted_nodes(&node["reviewThreads"]),
            commits: omitted_nodes(&node["log"]),
            checks: omitted_nodes(contexts),
            reviews: omitted_nodes(&node["reviews"]),
        };
        // The viewer's last review may not be in the panel's window of 100 reviews.
        let latest = &node["viewerLatestReview"];
        let last_review_commit = if latest["state"] == "PENDING" {
            match data["viewer"]["login"].as_str() {
                Some(viewer) => self.last_submitted_review_commit(repo, number, viewer).await?,
                None => None,
            }
        } else {
            latest["commit"]["oid"].as_str().map(str::to_string)
        };
        let pending_review = self.pending_review(node, latest).await?;
        let can_dismiss = matches!(r["viewerPermission"].as_str(), Some("ADMIN" | "MAINTAIN" | "WRITE"));
        let may = |field: &str| node[field].as_bool().unwrap_or_default();
        let merge_options = MergeOptions {
            viewer: ViewerCan {
                merge: can_dismiss,
                update_branch: may("viewerCanUpdateBranch"),
                edit: may("viewerCanUpdate"),
                close: may("viewerCanClose"),
                reopen: may("viewerCanReopen"),
            },
            allow_auto_merge: r["autoMergeAllowed"].as_bool() == Some(true)
                && node["viewerCanEnableAutoMerge"].as_bool() != Some(false),
            requires_queue: !node["mergeQueue"].is_null() || !node["mergeQueueEntry"].is_null(),
            delete_branch_on_merge: r["deleteBranchOnMerge"].as_bool().unwrap_or_default(),
            head_in_same_repo: node["headRepository"]["nameWithOwner"]
                .as_str()
                .is_some_and(|head| head.eq_ignore_ascii_case(&repo.slug())),
            head_exists: !node["headRef"].is_null(),
            node_id: text(&node["id"]),
            head_owner: text(&node["headRepositoryOwner"]["login"]),
            merge_commit_title: text(&r["mergeCommitTitle"]),
            merge_commit_message: text(&r["mergeCommitMessage"]),
            squash_merge_commit_title: text(&r["squashMergeCommitTitle"]),
            squash_merge_commit_message: text(&r["squashMergeCommitMessage"]),
            commit_messages: self.merge_commit_messages(repo, number, r, &node["log"]).await?,
        };
        Ok(PrDetail {
            viewer_is_author: node["viewerDidAuthor"].as_bool().unwrap_or_else(|| {
                data["viewer"]["login"]
                    .as_str()
                    .zip(node["author"]["login"].as_str())
                    .is_some_and(|(viewer, author)| viewer.eq_ignore_ascii_case(author))
            }),
            pending_review,
            id: text(&node["id"]),
            last_review_commit,
            summary,
            body: text(&node["body"]),
            author: text(&node["author"]["login"]),
            created_at: text(&node["createdAt"]),
            labels: nodes(&node["labels"])
                .iter()
                .filter(|n| !n.is_null())
                .map(|n| Label { name: text(&n["name"]), color: text(&n["color"]) })
                .collect(),
            assignees: nodes(&node["assignees"])
                .iter()
                .filter_map(|n| n["login"].as_str().map(str::to_string))
                .collect(),
            milestone: node["milestone"]["title"].as_str().map(str::to_string),
            closing_issues: nodes(&node["closingIssuesReferences"]).iter().filter_map(parse_closing_issue).collect(),
            additions: node["additions"].as_u64().unwrap_or_default(),
            deletions: node["deletions"].as_u64().unwrap_or_default(),
            changed_files: node["changedFiles"].as_u64().unwrap_or_default(),
            auto_merge: match node["autoMergeRequest"]["mergeMethod"].as_str() {
                Some("MERGE") => Some(MergeMethod::Merge),
                Some("SQUASH") => Some(MergeMethod::Squash),
                Some("REBASE") => Some(MergeMethod::Rebase),
                _ => None,
            },
            is_in_merge_queue: !node["mergeQueueEntry"].is_null(),
            checks: dedupe_checks(nodes(contexts).iter().filter_map(parse_check).collect()),
            reviews: latest_reviews(nodes(&node["reviews"]), can_dismiss),
            requested_reviewers: nodes(&node["reviewRequests"])
                .iter()
                .map(|n| reviewer_name(&n["requestedReviewer"]))
                .filter(|s| !s.is_empty())
                .collect(),
            comments: parse_comments(&node["comments"]),
            threads: nodes(&node["reviewThreads"]).iter().filter_map(parse_thread).collect(),
            commits: nodes(&node["log"]).iter().filter_map(|n| parse_commit(&n["commit"])).collect(),
            allowed_merge_methods: allowed,
            merge_options,
            omitted,
        })
    }

    async fn merge_commit_messages(
        &self,
        repo: &Repo,
        number: u64,
        repository: &Value,
        log: &Value,
    ) -> Result<Vec<(String, String)>> {
        let parse = |page: &Value| {
            nodes(page)
                .iter()
                .filter_map(|n| {
                    let commit = &n["commit"];
                    Some((commit["messageHeadline"].as_str()?.to_owned(), text(&commit["messageBody"])))
                })
                .collect::<Vec<_>>()
        };
        let mut pages = vec![parse(log)];
        if repository["squashMergeAllowed"] == true
            && !matches!(repository["squashMergeCommitMessage"].as_str(), Some("BLANK" | "PR_BODY"))
        {
            let mut page_info = log["pageInfo"].clone();
            let mut seen = HashSet::new();
            while page_info["hasPreviousPage"] == true {
                let cursor = page_info["startCursor"]
                    .as_str()
                    .filter(|cursor| seen.insert(cursor.to_string()))
                    .ok_or_else(|| Error::Parse("invalid commit page cursor".into()))?;
                let mut vars = repo_vars(repo);
                vars.insert("k".into(), json!(number));
                vars.insert("cursor".into(), json!(cursor));
                let data = self
                    .graphql(
                        "query($o:String!,$n:String!,$k:Int!,$cursor:String!){repository(owner:$o,name:$n){\
                         pullRequest(number:$k){commits(last:100,before:$cursor){pageInfo{hasPreviousPage startCursor}\
                         nodes{commit{messageHeadline messageBody}}}}}}"
                            .into(),
                        vars,
                    )
                    .await?;
                let page = &data["repository"]["pullRequest"]["commits"];
                if page.is_null() {
                    return Err(Error::Parse("missing commit page".into()));
                }
                pages.push(parse(page));
                page_info = page["pageInfo"].clone();
            }
        }
        Ok(pages.into_iter().rev().flatten().collect())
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
        self.merge_with_message(repo, number, method, expected_head_sha, title, None).await
    }

    pub async fn merge_with_message(
        &self,
        repo: &Repo,
        number: u64,
        method: MergeMethod,
        expected_head_sha: &str,
        title: Option<&str>,
        message: Option<&str>,
    ) -> Result<String> {
        let current = self.prs(repo, &[number]).await?.pop().flatten().ok_or(Error::NotFound)?;
        mergeable_now(&current, expected_head_sha)?;
        let mut body = json!({ "merge_method": method.api(), "sha": expected_head_sha });
        if let Some(t) = title {
            body["commit_title"] = json!(t);
        }
        if let Some(message) = message {
            body["commit_message"] = json!(message);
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

    pub async fn set_auto_merge(&self, id: &str, enabled: Option<AutoMerge<'_>>) -> Result<()> {
        let mut input = json!({"pullRequestId": id});
        if let Some(options) = enabled {
            input["mergeMethod"] = json!(options.method.api().to_ascii_uppercase());
            input["expectedHeadOid"] = json!(options.head_sha);
            if let Some(title) = options.title {
                input["commitHeadline"] = json!(title);
            }
            if let Some(message) = options.message {
                input["commitBody"] = json!(message);
            }
            self.mutate("enablePullRequestAutoMerge", "EnablePullRequestAutoMergeInput", input).await
        } else {
            self.mutate("disablePullRequestAutoMerge", "DisablePullRequestAutoMergeInput", input).await
        }
    }

    pub async fn enqueue(&self, id: &str, sha: &str) -> Result<()> {
        self.mutate(
            "enqueuePullRequest",
            "EnqueuePullRequestInput",
            json!({"pullRequestId": id, "expectedHeadOid": sha}),
        )
        .await
    }

    pub async fn update_branch(&self, repo: &Repo, number: u64, sha: &str) -> Result<()> {
        let path = format!("/repos/{repo}/pulls/{number}/update-branch");
        match self.rest(Method::PUT, &path, Some(json!({"expected_head_sha": sha}))).await {
            Ok(_) => Ok(()),
            Err(Error::Http { status: 409, .. }) => Err(Error::HeadMoved { expected: sha.into(), actual: None }),
            Err(Error::Http { status: 422, message }) => Err(Error::Refused(message)),
            Err(e) => Err(e),
        }
    }

    pub async fn reopen(&self, repo: &Repo, number: u64) -> Result<()> {
        let path = format!("/repos/{repo}/pulls/{number}");
        self.rest(Method::PATCH, &path, Some(json!({"state": "open"}))).await.map(|_| ())
    }

    pub async fn convert_to_draft(&self, id: &str) -> Result<()> {
        self.mutate("convertPullRequestToDraft", "ConvertPullRequestToDraftInput", json!({"pullRequestId": id})).await
    }

    pub async fn reply_to_thread(&self, thread: &str, body: &str) -> Result<()> {
        self.mutate(
            "addPullRequestReviewThreadReply",
            "AddPullRequestReviewThreadReplyInput",
            json!({"pullRequestReviewThreadId": thread, "body": body}),
        )
        .await
    }

    pub async fn set_thread_resolved(&self, thread: &str, resolved: bool) -> Result<()> {
        let (name, input_type) = if resolved {
            ("resolveReviewThread", "ResolveReviewThreadInput")
        } else {
            ("unresolveReviewThread", "UnresolveReviewThreadInput")
        };
        self.mutate(name, input_type, json!({"threadId": thread})).await
    }

    pub async fn add_conversation_comment(&self, repo: &Repo, number: u64, body: &str) -> Result<()> {
        let path = format!("/repos/{repo}/issues/{number}/comments");
        self.rest(Method::POST, &path, Some(json!({"body": body}))).await.map(|_| ())
    }

    pub async fn update_conversation_comment(&self, repo: &Repo, id: u64, body: &str) -> Result<()> {
        let path = format!("/repos/{repo}/issues/comments/{id}");
        self.rest(Method::PATCH, &path, Some(json!({"body": body}))).await.map(|_| ())
    }

    pub async fn delete_conversation_comment(&self, repo: &Repo, id: u64) -> Result<()> {
        let path = format!("/repos/{repo}/issues/comments/{id}");
        self.rest(Method::DELETE, &path, None).await.map(|_| ())
    }

    pub async fn add_single_line_comment(&self, detail: &PrDetail, anchor: &ReviewLine, body: &str) -> Result<()> {
        if anchor.line == 0 || anchor.start.is_some_and(|(line, _)| line == 0) {
            return Err(Error::Refused("A review comment needs a diff line.".into()));
        }
        let side = |side| match side {
            DiffSide::Left => "LEFT",
            DiffSide::Right => "RIGHT",
        };
        let mut payload = json!({
            "commit_id": detail.summary.head_sha,
            "path": anchor.path,
            "line": anchor.line,
            "side": side(anchor.side),
            "body": body,
        });
        if let Some((line, diff_side)) = anchor.start {
            payload["start_line"] = json!(line);
            payload["start_side"] = json!(side(diff_side));
        }
        let path = format!("/repos/{}/pulls/{}/comments", detail.summary.repo, detail.summary.number);
        self.rest(Method::POST, &path, Some(payload)).await.map(|_| ())
    }

    pub async fn add_file_comment(&self, detail: &PrDetail, path: &str, body: &str, pending: bool) -> Result<()> {
        if pending {
            let mut thread = json!({"path": path, "subjectType": "FILE", "body": body});
            if let Some(review) = &detail.pending_review {
                thread["pullRequestReviewId"] = json!(review.id);
                self.mutate("addPullRequestReviewThread", "AddPullRequestReviewThreadInput", thread).await
            } else {
                self.mutate(
                    "addPullRequestReview",
                    "AddPullRequestReviewInput",
                    json!({"pullRequestId": detail.id, "commitOID": detail.summary.head_sha, "threads": [thread]}),
                )
                .await
            }
        } else {
            let payload = json!({
                "commit_id": detail.summary.head_sha,
                "path": path,
                "subject_type": "file",
                "body": body,
            });
            let url = format!("/repos/{}/pulls/{}/comments", detail.summary.repo, detail.summary.number);
            self.rest(Method::POST, &url, Some(payload)).await.map(|_| ())
        }
    }

    pub async fn update_pending_comment(&self, id: &str, body: &str) -> Result<()> {
        self.mutate(
            "updatePullRequestReviewComment",
            "UpdatePullRequestReviewCommentInput",
            json!({"pullRequestReviewCommentId": id, "body": body}),
        )
        .await
    }

    pub async fn add_pending_line(&self, detail: &PrDetail, anchor: &ReviewLine, body: &str) -> Result<()> {
        if anchor.line == 0 || anchor.start.is_some_and(|(line, _)| line == 0) {
            return Err(Error::Refused("A review comment needs a diff line.".into()));
        }
        let side = |side| match side {
            DiffSide::Left => "LEFT",
            DiffSide::Right => "RIGHT",
        };
        let mut thread = json!({"path": anchor.path, "line": anchor.line, "side": side(anchor.side), "body": body});
        if let Some((line, diff_side)) = anchor.start {
            thread["startLine"] = json!(line);
            thread["startSide"] = json!(side(diff_side));
        }
        if let Some(review) = &detail.pending_review {
            thread["pullRequestReviewId"] = json!(review.id);
            self.mutate("addPullRequestReviewThread", "AddPullRequestReviewThreadInput", thread).await
        } else {
            // Create the review and first comment together. No event leaves the review pending.
            self.mutate(
                "addPullRequestReview",
                "AddPullRequestReviewInput",
                json!({"pullRequestId": detail.id, "commitOID": detail.summary.head_sha, "threads": [thread]}),
            )
            .await
        }
    }

    pub async fn delete_pending_comment(&self, id: &str) -> Result<()> {
        self.mutate("deletePullRequestReviewComment", "DeletePullRequestReviewCommentInput", json!({"id": id})).await
    }

    pub async fn submit_review(&self, detail: &PrDetail, event: ReviewEvent, body: &str) -> Result<()> {
        let event = match event {
            ReviewEvent::Comment => "COMMENT",
            _ if detail.viewer_is_author => {
                return Err(Error::Refused("You cannot approve or request changes on your own pull request.".into()));
            }
            ReviewEvent::Approve => "APPROVE",
            ReviewEvent::RequestChanges => "REQUEST_CHANGES",
        };
        let mut input = json!({"event": event});
        if !body.is_empty() {
            input["body"] = json!(body);
        }
        if let Some(review) = &detail.pending_review {
            input["pullRequestReviewId"] = json!(review.id);
            self.mutate("submitPullRequestReview", "SubmitPullRequestReviewInput", input).await
        } else {
            input["pullRequestId"] = json!(detail.id);
            input["commitOID"] = json!(detail.summary.head_sha);
            self.mutate("addPullRequestReview", "AddPullRequestReviewInput", input).await
        }
    }

    pub async fn discard_review(&self, id: &str) -> Result<()> {
        self.mutate("deletePullRequestReview", "DeletePullRequestReviewInput", json!({"pullRequestReviewId": id})).await
    }

    pub async fn dismiss_review(&self, repo: &Repo, number: u64, review: u64, message: &str) -> Result<()> {
        let path = format!("/repos/{repo}/pulls/{number}/reviews/{review}/dismissals");
        self.rest(Method::PUT, &path, Some(json!({"message": message}))).await.map(|_| ())
    }

    async fn mutate(&self, name: &str, input_type: &str, input: Value) -> Result<()> {
        let vars = Map::from_iter([("input".into(), input)]);
        let query = format!("mutation($input:{input_type}!){{{name}(input:$input){{clientMutationId}}}}");
        let data = self.graphql_data(query, vars, false).await?;
        if !data[name].is_object() {
            return Err(Error::Parse(format!("missing {name} payload")));
        }
        Ok(())
    }

    /// Deletes an exact branch at `sha`, unless it is the base of an open PR. Absence is a no-op.
    pub async fn delete_branch(&self, repo: &Repo, branch: &str, sha: &str) -> Result<()> {
        let name = format!("refs/heads/{branch}");
        if !self.deletable_branch(repo, branch, &name, sha).await? {
            return Ok(());
        }
        let mut path = format!("/repos/{}/{}/git/refs/heads/", repo.owner, repo.name);
        for byte in branch.bytes() {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'/') {
                path.push(char::from(byte));
            } else {
                use std::fmt::Write as _;
                write!(path, "%{byte:02X}").expect("writing to String");
            }
        }
        match self.rest(Method::DELETE, &path, None).await {
            Ok(_) | Err(Error::Http { status: 404, .. } | Error::NotFound) => Ok(()),
            Err(e) => Err(e),
        }
    }

    async fn deletable_branch(&self, repo: &Repo, branch: &str, name: &str, sha: &str) -> Result<bool> {
        let mut vars = repo_vars(repo);
        vars.insert("base".into(), json!(branch));
        vars.insert("ref".into(), json!(name));
        let query = "query($o:String!,$n:String!,$base:String!,$ref:String!){repository(owner:$o,name:$n){\
                     id ref(qualifiedName:$ref){target{oid}} pullRequests(first:1,states:[OPEN],baseRefName:$base){\
                     totalCount}}}";
        let data = match self.graphql_data(query.into(), vars, false).await {
            Err(Error::NotFound) => return Ok(false),
            result => result?,
        };
        let r = &data["repository"];
        match r.get("ref") {
            Some(Value::Null) => return Ok(false),
            Some(reference) => {
                let tip =
                    reference["target"]["oid"].as_str().ok_or_else(|| Error::Parse("missing branch tip".into()))?;
                if tip != sha {
                    return Err(Error::HeadMoved { expected: sha.into(), actual: Some(tip.into()) });
                }
            }
            None => return Err(Error::Parse("missing branch ref".into())),
        }
        match r["pullRequests"]["totalCount"].as_u64() {
            Some(0) => Ok(true),
            Some(_) => Err(Error::Refused(format!("branch {branch} is the base of an open pull request"))),
            None => Err(Error::Parse("missing open pull request count".into())),
        }
    }

    pub async fn edit_choices(&self, repo: &Repo) -> Result<EditChoices> {
        Ok(EditChoices {
            branches: self
                .choice_list(repo, "refs(first:100,after:$cursor,refPrefix:\"refs/heads/\")", "name", true)
                .await?,
            labels: self.choice_list(repo, "labels(first:100,after:$cursor)", "name", false).await?,
            users: self.choice_list(repo, "assignableUsers(first:100,after:$cursor)", "login", false).await?,
        })
    }

    async fn choice_list(&self, repo: &Repo, field: &str, key: &str, case_sensitive: bool) -> Result<Vec<String>> {
        let query = format!(
            "query($o:String!,$n:String!,$cursor:String){{repository(owner:$o,name:$n){{\
             choices:{field}{{pageInfo{{hasNextPage endCursor}} nodes{{{key}}}}}}}}}"
        );
        let mut vars = repo_vars(repo);
        let mut cursor = Value::Null;
        let mut seen_cursors = HashSet::new();
        let mut seen_names = HashSet::new();
        let mut out = Vec::new();
        loop {
            vars.insert("cursor".into(), cursor);
            let data = self.graphql_data(query.clone(), vars.clone(), false).await?;
            let r = &data["repository"];
            if r.is_null() {
                return Err(Error::NotFound);
            }
            let page = &r["choices"];
            let has_next = page["pageInfo"]["hasNextPage"]
                .as_bool()
                .ok_or_else(|| Error::Parse("missing edit choices pagination".into()))?;
            for name in nodes(page).iter().filter_map(|n| n[key].as_str()) {
                let normalized = if case_sensitive { name.to_owned() } else { name.to_ascii_lowercase() };
                if seen_names.insert(normalized) {
                    out.push(name.to_owned());
                }
            }
            if !has_next {
                return Ok(out);
            }
            cursor = page["pageInfo"]["endCursor"].clone();
            if !cursor.as_str().is_some_and(|s| seen_cursors.insert(s.to_owned())) {
                return Err(Error::Parse("invalid edit choices page cursor".into()));
            }
        }
    }

    /// Applies changes relative to the form's original values, leaving unrelated metadata alone.
    pub async fn edit_pr(&self, repo: &Repo, number: u64, before: &PrEdit, after: &PrEdit) -> Result<()> {
        let pull = format!("/repos/{repo}/pulls/{number}");
        let issue = format!("/repos/{repo}/issues/{number}");
        let mut patch = Map::new();
        for (key, old, new) in [
            ("title", &before.title, &after.title),
            ("body", &before.body, &after.body),
            ("base", &before.base, &after.base),
        ] {
            if old != new {
                patch.insert(key.to_owned(), json!(new));
            }
        }
        let labels = format!("{issue}/labels");
        let removed_labels = difference(&before.labels, &after.labels)
            .into_iter()
            .map(|label| self.label_path(&labels, label))
            .collect::<Result<Vec<_>>>()?;
        if !patch.is_empty() {
            self.rest(Method::PATCH, &pull, Some(Value::Object(patch))).await?;
        }
        for url in removed_labels {
            // Another editor may already have removed this label since we read the PR.
            let result = self.send(Method::DELETE, url.as_str(), None, false).await;
            if let Err(e) = result
                && e != Error::NotFound
            {
                return Err(e);
            }
        }
        let added_labels = difference(&after.labels, &before.labels);
        if !added_labels.is_empty() {
            self.rest(Method::POST, &labels, Some(json!({"labels": added_labels}))).await?;
        }
        let assignees = format!("{issue}/assignees");
        let reviewers = format!("{pull}/requested_reviewers");
        for (method, from, other) in [(Method::DELETE, before, after), (Method::POST, after, before)] {
            let changed = difference(&from.assignees, &other.assignees);
            if !changed.is_empty() {
                self.rest(method.clone(), &assignees, Some(json!({"assignees": changed}))).await?;
            }
            let (users, teams): (Vec<_>, Vec<_>) =
                difference(&from.reviewers, &other.reviewers).into_iter().partition(|reviewer| !reviewer.contains('/'));
            let mut body = Map::new();
            if !users.is_empty() {
                body.insert("reviewers".to_owned(), json!(users));
            }
            if !teams.is_empty() {
                let slugs: Vec<_> =
                    teams.into_iter().filter_map(|team| team.split_once('/').map(|(_, slug)| slug)).collect();
                body.insert("team_reviewers".to_owned(), json!(slugs));
            }
            if !body.is_empty() {
                self.rest(method, &reviewers, Some(Value::Object(body))).await?;
            }
        }
        Ok(())
    }

    fn label_path(&self, path: &str, label: &str) -> Result<reqwest::Url> {
        if matches!(label, "" | "." | "..") {
            return Err(Error::Refused(format!("cannot address label {label:?} by name")));
        }
        let mut url =
            reqwest::Url::parse(&format!("{}{path}", self.inner.api)).map_err(|e| Error::Parse(e.to_string()))?;
        url.path_segments_mut().map_err(|_| Error::Parse("invalid GitHub API URL".into()))?.push(label);
        Ok(url)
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
        self.graphql_data(
            "mutation($id:ID!){markPullRequestReadyForReview(input:{pullRequestId:$id}){pullRequest{id}}}".into(),
            vars,
            false,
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
        let (restarted, failed) = self.rerun_failed_runs(repo, head_sha).await?;
        failed.map_or(Ok(restarted), Err)
    }

    /// Returns the number of restarted runs and the first restart error, if any.
    pub async fn rerun_failed_runs(&self, repo: &Repo, head_sha: &str) -> Result<(usize, Option<Error>)> {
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
        for (done, id) in ids.iter().enumerate() {
            let p = format!("/repos/{}/{}/actions/runs/{id}/rerun-failed-jobs", repo.owner, repo.name);
            if let Err(e) = self.rest(Method::POST, &p, None).await {
                return Ok((done, Some(e)));
            }
        }
        Ok((ids.len(), None))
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

fn parse_files(list: &Value, remaining: usize) -> Result<Vec<PrFile>> {
    let list = list.as_array().ok_or_else(|| Error::Parse("missing GitHub file list".into()))?;
    list.iter().take(remaining).map(|file| PrFile::deserialize(file).map_err(|e| Error::Parse(e.to_string()))).collect()
}

fn repo_vars(repo: &Repo) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("o".into(), json!(repo.owner));
    m.insert("n".into(), json!(repo.name));
    m
}

const PR_FIELDS: &str = "number title url state isDraft headRefName headRepositoryOwner{login} baseRefName headRefOid mergeable mergeStateStatus \
    reviewDecision updatedAt commits(last:1){nodes{commit{statusCheckRollup{state}}}}";

const PR_DETAIL_FIELDS: &str = "
    id body author{login} viewerDidAuthor createdAt additions deletions changedFiles
    labels(first:100){nodes{name color}} assignees(first:100){nodes{login}} milestone{title}
    closingIssuesReferences(first:100){nodes{number title state stateReason url}}
    headRepository{nameWithOwner} headRef{id} viewerCanEnableAutoMerge
    viewerCanUpdate viewerCanUpdateBranch viewerCanClose viewerCanReopen
    autoMergeRequest{mergeMethod} mergeQueue{id} mergeQueueEntry{id}
    checks:commits(last:1){nodes{commit{statusCheckRollup{contexts(first:100){totalCount nodes{
        __typename
        ...on CheckRun{name conclusion status detailsUrl title startedAt completedAt
            annotations(first:20){nodes{path location{start{line}} message blobUrl}}
            isRequired(pullRequestNumber:$k) checkSuite{workflowRun{workflow{name}}}}
        ...on StatusContext{context state targetUrl description createdAt updatedAt isRequired(pullRequestNumber:$k)}
    }}}}}}
    log:commits(last:100){totalCount pageInfo{hasPreviousPage startCursor} nodes{commit{oid messageHeadline messageBody committedDate
        author{name user{login}} statusCheckRollup{state}}}}
    reviews(last:100){totalCount nodes{databaseId:fullDatabaseId author{login} state submittedAt body}}
    viewerLatestReview{id state commit{oid} comments(first:1){totalCount}}
    reviewRequests(first:100){nodes{requestedReviewer{__typename ...on User{login} ...on Team{name slug organization{login}}}}}
    comments(last:100){totalCount nodes{id databaseId:fullDatabaseId author{login} createdAt body viewerCanUpdate viewerCanDelete}}
";

const THREAD_COMMENT_FIELDS: &str = "id databaseId:fullDatabaseId author{login} createdAt body state
    pullRequestReview{id} path line originalLine outdated diffHunk";

fn thread_fields() -> String {
    format!(
        "id path line originalLine startLine originalStartLine diffSide startDiffSide isResolved isOutdated
         comments(first:20){{totalCount pageInfo{{hasNextPage endCursor}} nodes{{{THREAD_COMMENT_FIELDS}}}}}"
    )
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

fn reviewer_name(node: &Value) -> String {
    if let Some((org, slug)) = node["organization"]["login"].as_str().zip(node["slug"].as_str()) {
        format!("{org}/{slug}")
    } else {
        text(if node["login"].is_string() { &node["login"] } else { &node["name"] })
    }
}

fn difference<'a>(from: &'a [String], other: &[String]) -> Vec<&'a str> {
    let mut seen: HashSet<_> = other.iter().map(|name| name.to_ascii_lowercase()).collect();
    from.iter().filter(|name| !name.is_empty() && seen.insert(name.to_ascii_lowercase())).map(String::as_str).collect()
}

fn nodes_array(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn nodes(connection: &Value) -> &[Value] {
    nodes_array(if connection["nodes"].is_array() { &connection["nodes"] } else { connection })
}

fn omitted_nodes(connection: &Value) -> usize {
    connection["totalCount"]
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or_default()
        .saturating_sub(nodes(connection).len())
}

fn parse_checks_rollup(n: &Value) -> ChecksRollup {
    match n["statusCheckRollup"]["state"].as_str() {
        Some("FAILURE" | "ERROR") => ChecksRollup::Failing,
        Some("PENDING" | "EXPECTED") => ChecksRollup::Pending,
        Some("SUCCESS") => ChecksRollup::Passing,
        _ => ChecksRollup::None,
    }
}

fn parse_pr(repo: &Repo, n: &Value) -> Option<PrSummary> {
    let number = n["number"].as_u64()?;
    let state = match n["state"].as_str()? {
        "MERGED" => PrState::Merged,
        "CLOSED" => PrState::Closed,
        _ if n["isDraft"].as_bool() == Some(true) => PrState::Draft,
        _ => PrState::Open,
    };
    let checks = parse_checks_rollup(&n["commits"]["nodes"][0]["commit"]);
    let review = match n["reviewDecision"].as_str() {
        Some("APPROVED") => ReviewDecision::Approved,
        Some("CHANGES_REQUESTED") => ReviewDecision::ChangesRequested,
        Some("REVIEW_REQUIRED") => ReviewDecision::ReviewRequired,
        _ => ReviewDecision::None,
    };
    let mergeable = match n["mergeStateStatus"].as_str() {
        Some("DIRTY") => Mergeable::Conflicts,
        Some("BEHIND") => Mergeable::Behind,
        Some("BLOCKED") => Mergeable::Blocked,
        Some("UNSTABLE") => Mergeable::Unstable,
        Some("CLEAN" | "HAS_HOOKS") => Mergeable::Clean,
        _ => match n["mergeable"].as_str() {
            Some("CONFLICTING") => Mergeable::Conflicts,
            Some("MERGEABLE") => Mergeable::Clean,
            _ => Mergeable::Unknown,
        },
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
        Some("Issue") => Resolved::Issue(IssueLite { state: parse_issue_state(n), title, url }),
        _ => Resolved::Missing,
    }
}

fn parse_issue_state(n: &Value) -> IssueState {
    match (n["state"].as_str(), n["stateReason"].as_str()) {
        (Some("CLOSED"), Some("NOT_PLANNED")) => IssueState::NotPlanned,
        (Some("CLOSED"), _) => IssueState::Completed,
        _ => IssueState::Open,
    }
}

fn parse_closing_issue(n: &Value) -> Option<ClosingIssue> {
    Some(ClosingIssue {
        number: n["number"].as_u64()?,
        title: text(&n["title"]),
        state: parse_issue_state(n),
        url: text(&n["url"]),
    })
}

fn parse_commit(n: &Value) -> Option<Commit> {
    Some(Commit {
        sha: n["oid"].as_str()?.to_string(),
        headline: text(&n["messageHeadline"]),
        author: n["author"]["user"]["login"].as_str().map_or_else(|| text(&n["author"]["name"]), str::to_string),
        committed_at: text(&n["committedDate"]),
        checks: parse_checks_rollup(n),
    })
}

fn parse_check_annotation(n: &Value) -> Option<CheckAnnotation> {
    let line = parse_line(&n["location"]["start"]["line"])?;
    let url = n["blobUrl"].as_str()?;
    Some(CheckAnnotation {
        path: n["path"].as_str()?.to_string(),
        line,
        message: n["message"].as_str()?.to_string(),
        url: if url.contains('#') { url.to_string() } else { format!("{url}#L{line}") },
    })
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
                required: n["isRequired"].as_bool().unwrap_or_default(),
                completed_at: text(&n["completedAt"]),
                annotations: nodes(&n["annotations"]).iter().filter_map(parse_check_annotation).collect(),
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
                annotations: Vec::new(),
                started_at: text(&n["createdAt"]),
                required: n["isRequired"].as_bool().unwrap_or_default(),
                completed_at: if conclusion == CheckConclusion::Pending {
                    String::new()
                } else {
                    text(&n["updatedAt"])
                },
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
fn latest_reviews(list: &[Value], can_dismiss: bool) -> Vec<Review> {
    let mut by_author: Vec<Review> = Vec::new();
    for n in list {
        let verdict = match n["state"].as_str() {
            Some("APPROVED") => ReviewVerdict::Approved,
            Some("CHANGES_REQUESTED") => ReviewVerdict::ChangesRequested,
            Some("DISMISSED") => ReviewVerdict::Dismissed,
            Some("COMMENTED") => ReviewVerdict::Commented,
            _ => continue,
        };
        let database_id = database_id(n);
        let r = Review {
            database_id,
            viewer_can_dismiss: database_id.is_some()
                && can_dismiss
                && matches!(verdict, ReviewVerdict::Approved | ReviewVerdict::ChangesRequested),
            author: text(&n["author"]["login"]),
            verdict,
            submitted_at: text(&n["submittedAt"]),
            body: text(&n["body"]),
        };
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

fn parse_comments(connection: &Value) -> Vec<Comment> {
    let mut out: Vec<_> = nodes(connection).iter().filter(|n| !n.is_null()).map(parse_comment).collect();
    out.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    out
}

fn parse_line(v: &Value) -> Option<u32> {
    v.as_u64().and_then(|l| u32::try_from(l).ok())
}

fn database_id(n: &Value) -> Option<u64> {
    let id = &n["databaseId"];
    id.as_u64().or_else(|| id.as_str()?.parse().ok())
}

fn page_cursor<'a>(connection: &'a Value, more: &str, cursor: &str) -> Result<Option<&'a str>> {
    let info = &connection["pageInfo"];
    if info[more] == true {
        return info[cursor].as_str().map(Some).ok_or_else(|| Error::Parse("missing review page cursor".into()));
    }
    Ok(None)
}

fn collect_pending(thread: &Value, connection: &Value, review: &mut PendingReview) {
    for comment in nodes(connection) {
        if comment["state"] != "PENDING" || comment["pullRequestReview"]["id"].as_str() != Some(review.id.as_str()) {
            continue;
        }
        let Some(id) = comment["id"].as_str() else { continue };
        let side = |v: &Value| match v.as_str() {
            Some("LEFT") => Some(DiffSide::Left),
            Some("RIGHT") => Some(DiffSide::Right),
            _ => None,
        };
        review.comments.push(PendingComment {
            id: id.into(),
            body: text(&comment["body"]),
            anchor: ReviewLine {
                path: text(&thread["path"]),
                line: parse_line(&thread["line"]).or_else(|| parse_line(&thread["originalLine"])).unwrap_or_default(),
                side: side(&thread["diffSide"]).unwrap_or(DiffSide::Right),
                start: parse_line(&thread["startLine"])
                    .or_else(|| parse_line(&thread["originalStartLine"]))
                    .zip(side(&thread["startDiffSide"])),
            },
        });
    }
}

fn parse_comment(n: &Value) -> Comment {
    Comment {
        id: text(&n["id"]),
        database_id: database_id(n),
        author: text(&n["author"]["login"]),
        created_at: text(&n["createdAt"]),
        body: text(&n["body"]),
        path: n["path"].as_str().map(str::to_string),
        line: parse_line(&n["line"]).or_else(|| parse_line(&n["originalLine"])),
        is_outdated: n["outdated"].as_bool().unwrap_or_default(),
        viewer_can_update: n["viewerCanUpdate"].as_bool().unwrap_or_default(),
        viewer_can_delete: n["viewerCanDelete"].as_bool().unwrap_or_default(),
    }
}

fn parse_thread(n: &Value) -> Option<Thread> {
    let id = n["id"].as_str()?.to_string();
    let path = text(&n["path"]);
    let line = parse_line(&n["line"]);
    let original_line = parse_line(&n["originalLine"]);
    let is_outdated = n["isOutdated"].as_bool().unwrap_or_default();
    let visible = |c: &&Value| !c.is_null() && c["state"] != "PENDING";
    let mut submitted = nodes(&n["comments"]).iter().filter(visible).peekable();
    let diff_hunk = submitted.peek().map(|c| text(&c["diffHunk"])).unwrap_or_default();
    let mut comments: Vec<_> = submitted.map(parse_comment).collect();
    if comments.is_empty() && nodes(&n["comments"]).iter().any(|c| c["state"] == "PENDING") {
        return None;
    }
    comments.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    for c in &mut comments {
        if c.path.is_none() {
            c.path = Some(path.clone());
        }
        c.line = c.line.or(line).or(original_line);
        c.is_outdated |= is_outdated;
    }
    Some(Thread {
        id,
        path,
        side: if n["diffSide"] == "LEFT" { DiffSide::Left } else { DiffSide::Right },
        line,
        original_line,
        is_resolved: n["isResolved"].as_bool().unwrap_or_default(),
        is_outdated,
        diff_hunk,
        comments,
        omitted_comments: omitted_nodes(&n["comments"]),
    })
}

#[cfg(test)]
mod tests;
