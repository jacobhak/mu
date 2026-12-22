//! GitHub pull requests as a client that holds no credential sees them: the host finds the token, reads, and
//! writes only what a client confirmed. A write call without `confirm` changes nothing and answers with the
//! sentence the client should show before asking again.
pub use mu_github as model;
use mu_github::{Client, DiffSide, PrDetail, PrFiles, PrSummary, Repo, ReviewEvent, ReviewLine};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const GITHUB_STATUS: &str = "github_status";
pub const GITHUB_PRS: &str = "github_prs";
pub const GITHUB_PR: &str = "github_pr";
pub const GITHUB_PR_DIFF: &str = "github_pr_diff";
pub const GITHUB_WRITE: &str = "github_write";

pub const LIST_DEFAULT: u32 = 30;
pub const LIST_MAX: u32 = 50;
pub const BODY_MAX: usize = 64 * 1024;
pub const QUERY_MAX: usize = 256;
pub const PATCH_FILE_MAX: usize = 200 * 1024;
pub const PATCH_TOTAL_MAX: usize = 2 * 1024 * 1024;

pub const NOT_SIGNED_IN: &str =
    "GitHub is not signed in on this host. Set GH_TOKEN there or run `gh auth login`; the token stays on the host.";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusArgs {
    /// A directory on the host whose `origin` names the repository.
    #[serde(default)]
    pub cwd: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GithubStatus {
    pub signed_in: bool,
    /// `owner/name` of `cwd`'s origin when it is a GitHub repository.
    pub repo: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Feed {
    /// Open pull requests the viewer wrote.
    Authored,
    ReviewRequested,
    /// Open pull requests of `repo`, else of `cwd`'s origin.
    Repo {
        #[serde(default)]
        repo: Option<String>,
    },
    Search {
        query: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrsArgs {
    pub feed: Feed,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrsReply {
    pub repo: Option<String>,
    pub prs: Vec<PrSummary>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrArgs {
    /// `owner/name`.
    pub repo: String,
    pub number: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffFile {
    pub filename: String,
    pub previous_filename: Option<String>,
    pub additions: u32,
    pub deletions: u32,
    /// GitHub omits the patch of a binary or very large file.
    pub patch: Option<String>,
    /// The host cut the patch at its size limit.
    pub patch_truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffReply {
    pub head_sha: String,
    pub files: Vec<DiffFile>,
    /// GitHub's file limit or this host's size limit left something out.
    pub truncated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Approve,
    RequestChanges,
    Comment,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WriteAction {
    /// A comment in the conversation.
    Comment {
        body: String,
    },
    /// A comment on a diff line (or from `start_line` to `line`), kept in the viewer's pending review until submitted.
    LineComment {
        path: String,
        line: u32,
        side: Side,
        #[serde(default)]
        start_line: Option<u32>,
        body: String,
    },
    ReplyThread {
        thread: String,
        body: String,
    },
    ResolveThread {
        thread: String,
        resolved: bool,
    },
    /// Submits the pending review, if there is one, with a verdict.
    SubmitReview {
        verdict: Verdict,
        body: String,
    },
    DiscardPending,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriteArgs {
    pub repo: String,
    pub number: u64,
    /// The head the client showed. The write is refused when the pull request has moved on.
    #[serde(default)]
    pub head_sha: Option<String>,
    pub action: WriteAction,
    /// Without it nothing is written.
    #[serde(default)]
    pub confirm: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriteReply {
    pub done: bool,
    /// What the action does (`done` false) or did (`done` true), as a sentence.
    pub summary: String,
}

/// `owner/name` of a repository on the host's GitHub.
pub fn parse_slug(slug: &str) -> Result<Repo, String> {
    let bad = || format!("`{slug}` is not a repository: use owner/name");
    let (owner, name) = slug.split_once('/').ok_or_else(bad)?;
    let part_ok = |p: &str| {
        !p.is_empty() && p.len() <= 100 && p.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
    };
    if !part_ok(owner) || !part_ok(name) || name.contains('/') || [owner, name].iter().any(|p| *p == "." || *p == "..")
    {
        return Err(bad());
    }
    Ok(Repo::github(owner, name))
}

fn text_ok(what: &str, text: &str, max: usize) -> Result<String, String> {
    let t = text.trim();
    if t.len() > max {
        return Err(format!("{what} takes at most {max} bytes"));
    }
    if t.chars().any(|c| c.is_control() && c != '\n' && c != '\t' && c != '\r') {
        return Err(format!("{what} has control characters"));
    }
    Ok(t.to_owned())
}

impl PrsArgs {
    pub fn validated(mut self) -> Result<Self, String> {
        self.limit = Some(self.limit.unwrap_or(LIST_DEFAULT).clamp(1, LIST_MAX));
        match &mut self.feed {
            Feed::Search { query } => {
                *query = text_ok("A search", query, QUERY_MAX)?;
                if query.contains('\n') {
                    return Err("A search is one line".into());
                }
            }
            Feed::Repo { repo: Some(slug) } => {
                parse_slug(slug)?;
            }
            _ => {}
        }
        Ok(self)
    }
}

impl PrArgs {
    pub fn validated(self) -> Result<Self, String> {
        parse_slug(&self.repo)?;
        if self.number == 0 {
            return Err("A pull request number is positive".into());
        }
        Ok(self)
    }
}

impl WriteArgs {
    pub fn validated(mut self) -> Result<Self, String> {
        parse_slug(&self.repo)?;
        if self.number == 0 {
            return Err("A pull request number is positive".into());
        }
        let need = |what: &str, body: &str| -> Result<String, String> {
            let b = text_ok(what, body, BODY_MAX)?;
            if b.is_empty() { Err(format!("{what} is empty")) } else { Ok(b) }
        };
        match &mut self.action {
            WriteAction::Comment { body } | WriteAction::ReplyThread { body, .. } => *body = need("The comment", body)?,
            WriteAction::LineComment { path, line, start_line, body, .. } => {
                *body = need("The comment", body)?;
                if path.is_empty() || path.len() > 1024 || path.chars().any(char::is_control) {
                    return Err("The file path is empty, too long or has control characters".into());
                }
                if *line == 0 || start_line.is_some_and(|s| s == 0 || s > *line) {
                    return Err("A review comment needs a diff line, and a range runs forward".into());
                }
            }
            WriteAction::SubmitReview { verdict, body } => {
                *body = text_ok("The review", body, BODY_MAX)?;
                if *verdict == Verdict::RequestChanges && body.is_empty() {
                    return Err("Requesting changes needs a note saying what to change".into());
                }
            }
            WriteAction::ResolveThread { .. } | WriteAction::DiscardPending => {}
        }
        if let WriteAction::ReplyThread { thread, .. } | WriteAction::ResolveThread { thread, .. } = &self.action
            && (thread.is_empty() || thread.len() > 200 || thread.chars().any(char::is_control))
        {
            return Err("The thread id is invalid".into());
        }
        Ok(self)
    }

    /// The sentence a client shows before asking to confirm.
    pub fn summary(&self) -> String {
        let pr = format!("{}#{}", self.repo, self.number);
        match &self.action {
            WriteAction::Comment { .. } => format!("Post a comment on {pr}. It is public to everyone who can see it."),
            WriteAction::LineComment { path, line, start_line, .. } => {
                let at = start_line.map_or(format!("line {line}"), |s| format!("lines {s} to {line}"));
                format!(
                    "Add a comment on {path}, {at}, to your pending review of {pr}. Nobody sees it until you submit the review."
                )
            }
            WriteAction::ReplyThread { .. } => format!("Reply in a review thread on {pr}."),
            WriteAction::ResolveThread { resolved: true, .. } => format!("Mark a review thread on {pr} resolved."),
            WriteAction::ResolveThread { resolved: false, .. } => format!("Reopen a review thread on {pr}."),
            WriteAction::SubmitReview { verdict, .. } => match verdict {
                Verdict::Approve => format!("Submit your pending review of {pr} and approve it."),
                Verdict::RequestChanges => format!("Submit your pending review of {pr} and request changes."),
                Verdict::Comment => format!("Submit your pending review of {pr} as comments, without a verdict."),
            },
            WriteAction::DiscardPending => format!("Discard your pending review of {pr} and its unsent comments."),
        }
    }
}

/// Cuts `patch` at a line end within `max` bytes.
pub fn clip_patch(patch: &str, max: usize) -> (String, bool) {
    if patch.len() <= max {
        return (patch.to_owned(), false);
    }
    let mut end = max;
    while !patch.is_char_boundary(end) {
        end -= 1;
    }
    let cut = patch[..end].rfind('\n').unwrap_or(end);
    (patch[..cut].to_owned(), true)
}

pub fn diff_reply(head_sha: String, files: PrFiles) -> DiffReply {
    let mut budget = PATCH_TOTAL_MAX;
    let mut truncated = files.truncated;
    let files = files
        .files
        .into_iter()
        .map(|f| {
            let (patch, cut) = match f.patch.as_deref() {
                Some(p) if budget > 0 => {
                    let (p, cut) = clip_patch(p, PATCH_FILE_MAX.min(budget));
                    budget = budget.saturating_sub(p.len());
                    (Some(p), cut)
                }
                Some(_) => (None, true),
                None => (None, false),
            };
            truncated |= cut;
            DiffFile {
                filename: f.filename,
                previous_filename: f.previous_filename,
                additions: f.additions,
                deletions: f.deletions,
                patch,
                patch_truncated: cut,
            }
        })
        .collect();
    DiffReply { head_sha, files, truncated }
}

fn failure(e: mu_github::Error) -> String {
    e.to_string()
}

pub async fn status(token: bool, cwd: Option<&Path>) -> GithubStatus {
    let repo = match cwd {
        Some(dir) => mu_github::origin_repo(dir).await.map(|r| r.slug()),
        None => None,
    };
    GithubStatus { signed_in: token, repo }
}

pub async fn prs(client: &Client, a: PrsArgs) -> Result<PrsReply, String> {
    let a = a.validated()?;
    let limit = a.limit.unwrap_or(LIST_DEFAULT);
    let mut repo_slug = None;
    let list = match a.feed {
        Feed::Authored => client.search_open_prs(limit).await.map_err(failure)?.into_iter().nth(1).unwrap_or_default(),
        Feed::ReviewRequested => {
            client.search_open_prs(limit).await.map_err(failure)?.into_iter().next().unwrap_or_default()
        }
        Feed::Repo { repo } => {
            let repo = match repo {
                Some(slug) => parse_slug(&slug)?,
                None => {
                    let dir = a.cwd.as_deref().ok_or("No repository: name one or give a working directory")?;
                    mu_github::origin_repo(Path::new(dir)).await.ok_or("That directory has no GitHub origin remote")?
                }
            };
            repo_slug = Some(repo.slug());
            client
                .search_prs(&format!("is:pr is:open repo:{} sort:updated-desc", repo.slug()), limit)
                .await
                .map_err(failure)?
        }
        Feed::Search { query } => client.search_prs(&query, limit).await.map_err(failure)?,
    };
    let mut prs = list;
    prs.truncate(limit as usize);
    Ok(PrsReply { repo: repo_slug, prs })
}

pub async fn detail(client: &Client, a: PrArgs) -> Result<PrDetail, String> {
    let a = a.validated()?;
    client.pr_detail(&parse_slug(&a.repo)?, a.number).await.map_err(failure)
}

pub async fn diff(client: &Client, a: PrArgs) -> Result<DiffReply, String> {
    let a = a.validated()?;
    let repo = parse_slug(&a.repo)?;
    let head = client
        .prs(&repo, &[a.number])
        .await
        .map_err(failure)?
        .into_iter()
        .next()
        .flatten()
        .ok_or("not found on GitHub")?
        .head_sha;
    let files = client.pr_files(&repo, a.number).await.map_err(failure)?;
    Ok(diff_reply(head, files))
}

fn side(s: Side) -> DiffSide {
    match s {
        Side::Left => DiffSide::Left,
        Side::Right => DiffSide::Right,
    }
}

pub async fn write(client: &Client, a: WriteArgs) -> Result<WriteReply, String> {
    let a = a.validated()?;
    let summary = a.summary();
    if !a.confirm {
        return Ok(WriteReply { done: false, summary });
    }
    let repo = parse_slug(&a.repo)?;
    let detail = client.pr_detail(&repo, a.number).await.map_err(failure)?;
    if a.head_sha.as_deref().is_some_and(|h| h != detail.summary.head_sha) {
        return Err("The pull request has new commits since you opened it. Refresh it and review again.".into());
    }
    let has_thread = |id: &str| detail.threads.iter().any(|t| t.id == id);
    match &a.action {
        WriteAction::Comment { body } => client.add_conversation_comment(&repo, a.number, body).await,
        WriteAction::LineComment { path, line, side: s, start_line, body } => {
            let anchor = ReviewLine {
                path: path.clone(),
                line: *line,
                side: side(*s),
                start: start_line.map(|l| (l, side(*s))),
            };
            client.add_pending_line(&detail, &anchor, body).await
        }
        WriteAction::ReplyThread { thread, body } => {
            if !has_thread(thread) {
                return Err("That thread is not on this pull request any more. Refresh it.".into());
            }
            client.reply_to_thread(thread, body).await
        }
        WriteAction::ResolveThread { thread, resolved } => {
            if !has_thread(thread) {
                return Err("That thread is not on this pull request any more. Refresh it.".into());
            }
            client.set_thread_resolved(thread, *resolved).await
        }
        WriteAction::SubmitReview { verdict, body } => {
            if *verdict == Verdict::Comment && body.is_empty() && detail.pending_review.is_none() {
                return Err("A comment-only review needs a note or pending comments".into());
            }
            let event = match verdict {
                Verdict::Approve => ReviewEvent::Approve,
                Verdict::RequestChanges => ReviewEvent::RequestChanges,
                Verdict::Comment => ReviewEvent::Comment,
            };
            client.submit_review(&detail, event, body).await
        }
        WriteAction::DiscardPending => match &detail.pending_review {
            Some(p) => client.discard_review(&p.id).await,
            None => return Err("You have no pending review on this pull request".into()),
        },
    }
    .map_err(failure)?;
    Ok(WriteReply { done: true, summary })
}

#[cfg(test)]
mod tests;
