//! GitHub pull requests through the host: lists, a pull request's conversation, checks and reviews, its diff
//! split into numbered rows, and the writes a person confirms. The host finds the token and does the writing;
//! this device holds no GitHub credential and a write goes out only after a call with `confirm` set.

use mu_front::host::github::model::{
    CheckConclusion, ChecksRollup, DiffSide as ApiSide, Mergeable, PrDetail, PrState, ReviewDecision, ReviewVerdict,
};
use mu_front::host::github::{
    DiffReply, Feed, GITHUB_PR, GITHUB_PR_DIFF, GITHUB_PRS, GITHUB_STATUS, GITHUB_WRITE, GithubStatus, PrArgs, PrsArgs,
    PrsReply, Side, StatusArgs, Verdict, WriteAction, WriteArgs, WriteReply,
};

use crate::settings::HostChannel;
use crate::{MobileError, failed};

pub(crate) const CALLS: &[&str] = &[GITHUB_STATUS, GITHUB_PRS, GITHUB_PR, GITHUB_PR_DIFF, GITHUB_WRITE];

const WIRE: u32 = 48;
const FEATURE: &str = "GitHub pull requests";

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum PrStatus {
    Open,
    Draft,
    Merged,
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum PrChecks {
    Failing,
    Pending,
    Passing,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum PrReviewState {
    Approved,
    ChangesRequested,
    ReviewRequired,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum PrMergeState {
    Clean,
    Behind,
    Conflicts,
    Unknown,
    Blocked,
    Unstable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum PrCheckState {
    Failure,
    Cancelled,
    Pending,
    Success,
    Neutral,
    Skipped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum PrVerdict {
    Approved,
    ChangesRequested,
    Commented,
    Dismissed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum PrSide {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum PrReviewEvent {
    Approve,
    RequestChanges,
    Comment,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct GithubFacts {
    /// The host has a token. It is never sent here.
    pub signed_in: bool,
    /// `owner/name` of the directory's `origin`, when it is a GitHub repository.
    pub repo: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PullRequestRow {
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub url: String,
    pub status: PrStatus,
    pub head_ref: String,
    pub base_ref: String,
    pub head_sha: String,
    pub checks: PrChecks,
    pub review: PrReviewState,
    pub mergeable: PrMergeState,
    pub updated_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PullRequestList {
    pub repo: Option<String>,
    pub rows: Vec<PullRequestRow>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PrCheckRow {
    pub name: String,
    pub workflow: Option<String>,
    pub state: PrCheckState,
    pub summary: String,
    pub url: Option<String>,
    pub required: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PrReviewRow {
    pub author: String,
    pub verdict: PrVerdict,
    pub submitted_at: String,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PrCommentRow {
    pub id: String,
    pub author: String,
    pub created_at: String,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PrThreadRow {
    pub id: String,
    pub path: String,
    /// The line in the current diff; none when the thread's line no longer exists.
    pub line: Option<u32>,
    pub side: PrSide,
    pub resolved: bool,
    pub outdated: bool,
    pub comments: Vec<PrCommentRow>,
    pub omitted_comments: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PrCommitRow {
    pub sha: String,
    pub headline: String,
    pub author: String,
    pub committed_at: String,
    pub checks: PrChecks,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PrPendingComment {
    pub id: String,
    pub path: String,
    pub line: u32,
    pub side: PrSide,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PullRequestDetail {
    pub summary: PullRequestRow,
    pub author: String,
    pub created_at: String,
    pub body: String,
    pub labels: Vec<String>,
    pub assignees: Vec<String>,
    pub requested_reviewers: Vec<String>,
    pub additions: u64,
    pub deletions: u64,
    pub changed_files: u64,
    pub viewer_is_author: bool,
    pub checks: Vec<PrCheckRow>,
    pub reviews: Vec<PrReviewRow>,
    pub comments: Vec<PrCommentRow>,
    pub threads: Vec<PrThreadRow>,
    pub commits: Vec<PrCommitRow>,
    /// The viewer's unsent review comments.
    pub pending: Vec<PrPendingComment>,
    /// What GitHub or the host left out, as a sentence.
    pub omitted: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum DiffRowKind {
    Hunk,
    Context,
    Added,
    Removed,
    Note,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct DiffRow {
    pub kind: DiffRowKind,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct DiffFileView {
    pub filename: String,
    pub previous_filename: Option<String>,
    pub additions: u32,
    pub deletions: u32,
    pub rows: Vec<DiffRow>,
    /// A binary or very large file has no patch to show.
    pub no_patch: bool,
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PullRequestDiff {
    pub head_sha: String,
    pub files: Vec<DiffFileView>,
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum GithubWrite {
    Comment { body: String },
    LineComment { path: String, line: u32, side: PrSide, start_line: Option<u32>, body: String },
    ReplyThread { thread: String, body: String },
    ResolveThread { thread: String, resolved: bool },
    SubmitReview { event: PrReviewEvent, body: String },
    DiscardPending,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct GithubWriteResult {
    /// False for a preview: nothing changed on GitHub.
    pub done: bool,
    pub summary: String,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum PrFeed {
    Authored,
    ReviewRequested,
    /// `None` is the repository of the working directory given.
    Repository {
        repo: Option<String>,
    },
    Search {
        query: String,
    },
}

fn status(s: PrState) -> PrStatus {
    match s {
        PrState::Open => PrStatus::Open,
        PrState::Draft => PrStatus::Draft,
        PrState::Merged => PrStatus::Merged,
        PrState::Closed => PrStatus::Closed,
    }
}

fn checks(c: ChecksRollup) -> PrChecks {
    match c {
        ChecksRollup::Failing => PrChecks::Failing,
        ChecksRollup::Pending => PrChecks::Pending,
        ChecksRollup::Passing => PrChecks::Passing,
        ChecksRollup::None => PrChecks::None,
    }
}

fn review(r: ReviewDecision) -> PrReviewState {
    match r {
        ReviewDecision::Approved => PrReviewState::Approved,
        ReviewDecision::ChangesRequested => PrReviewState::ChangesRequested,
        ReviewDecision::ReviewRequired => PrReviewState::ReviewRequired,
        ReviewDecision::None => PrReviewState::None,
    }
}

fn mergeable(m: Mergeable) -> PrMergeState {
    match m {
        Mergeable::Clean => PrMergeState::Clean,
        Mergeable::Behind => PrMergeState::Behind,
        Mergeable::Conflicts => PrMergeState::Conflicts,
        Mergeable::Unknown => PrMergeState::Unknown,
        Mergeable::Blocked => PrMergeState::Blocked,
        Mergeable::Unstable => PrMergeState::Unstable,
    }
}

fn side(s: ApiSide) -> PrSide {
    match s {
        ApiSide::Left => PrSide::Left,
        ApiSide::Right => PrSide::Right,
    }
}

fn row(p: mu_front::host::github::model::PrSummary) -> PullRequestRow {
    PullRequestRow {
        repo: p.repo.slug(),
        number: p.number,
        title: p.title,
        url: p.url,
        status: status(p.state),
        head_ref: p.head_ref,
        base_ref: p.base_ref,
        head_sha: p.head_sha,
        checks: checks(p.checks),
        review: review(p.review),
        mergeable: mergeable(p.mergeable),
        updated_at: p.updated_at,
    }
}

fn comment(c: mu_front::host::github::model::Comment) -> PrCommentRow {
    PrCommentRow { id: c.id, author: c.author, created_at: c.created_at, body: c.body }
}

fn omitted(d: &PrDetail) -> Option<String> {
    let o = &d.omitted;
    let parts: Vec<String> = [
        (o.comments, "conversation comments"),
        (o.threads, "review threads"),
        (o.commits, "commits"),
        (o.checks, "checks"),
        (o.reviews, "reviews"),
    ]
    .into_iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, what)| format!("{n} {what}"))
    .collect();
    (!parts.is_empty())
        .then(|| format!("Not shown: {}. Open the pull request on GitHub for all of it.", parts.join(", ")))
}

fn detail(d: PrDetail) -> PullRequestDetail {
    let omitted = omitted(&d);
    PullRequestDetail {
        author: d.author,
        created_at: d.created_at,
        body: d.body,
        labels: d.labels.into_iter().map(|l| l.name).collect(),
        assignees: d.assignees,
        requested_reviewers: d.requested_reviewers,
        additions: d.additions,
        deletions: d.deletions,
        changed_files: d.changed_files,
        viewer_is_author: d.viewer_is_author,
        checks: d
            .checks
            .into_iter()
            .map(|c| PrCheckRow {
                name: c.name,
                workflow: c.workflow,
                state: match c.conclusion {
                    CheckConclusion::Failure => PrCheckState::Failure,
                    CheckConclusion::Cancelled => PrCheckState::Cancelled,
                    CheckConclusion::Pending => PrCheckState::Pending,
                    CheckConclusion::Success => PrCheckState::Success,
                    CheckConclusion::Neutral => PrCheckState::Neutral,
                    CheckConclusion::Skipped => PrCheckState::Skipped,
                },
                summary: c.summary,
                url: c.url,
                required: c.required,
            })
            .collect(),
        reviews: d
            .reviews
            .into_iter()
            .map(|r| PrReviewRow {
                author: r.author,
                verdict: match r.verdict {
                    ReviewVerdict::Approved => PrVerdict::Approved,
                    ReviewVerdict::ChangesRequested => PrVerdict::ChangesRequested,
                    ReviewVerdict::Commented => PrVerdict::Commented,
                    ReviewVerdict::Dismissed => PrVerdict::Dismissed,
                },
                submitted_at: r.submitted_at,
                body: r.body,
            })
            .collect(),
        comments: d.comments.into_iter().map(comment).collect(),
        threads: d
            .threads
            .into_iter()
            .map(|t| PrThreadRow {
                id: t.id,
                path: t.path,
                line: t.line.or(t.original_line),
                side: side(t.side),
                resolved: t.is_resolved,
                outdated: t.is_outdated,
                comments: t.comments.into_iter().map(comment).collect(),
                omitted_comments: u32::try_from(t.omitted_comments).unwrap_or(u32::MAX),
            })
            .collect(),
        commits: d
            .commits
            .into_iter()
            .map(|c| PrCommitRow {
                sha: c.sha,
                headline: c.headline,
                author: c.author,
                committed_at: c.committed_at,
                checks: checks(c.checks),
            })
            .collect(),
        pending: d
            .pending_review
            .into_iter()
            .flat_map(|p| p.comments)
            .map(|c| PrPendingComment {
                id: c.id,
                path: c.anchor.path,
                line: c.anchor.line,
                side: side(c.anchor.side),
                body: c.body,
            })
            .collect(),
        omitted,
        summary: row(d.summary),
    }
}

/// A unified diff as rows with the line numbers of each side. A hunk header sets the counters.
pub(crate) fn diff_rows(patch: &str) -> Vec<DiffRow> {
    let (mut old, mut new) = (0u32, 0u32);
    let mut rows = Vec::new();
    for line in patch.lines() {
        if let Some(rest) = line.strip_prefix("@@") {
            let (a, b) = hunk_starts(rest);
            (old, new) = (a, b);
            rows.push(DiffRow { kind: DiffRowKind::Hunk, old_line: None, new_line: None, text: line.to_owned() });
            continue;
        }
        let (kind, text) = match line.as_bytes().first() {
            Some(b'+') => (DiffRowKind::Added, &line[1..]),
            Some(b'-') => (DiffRowKind::Removed, &line[1..]),
            Some(b'\\') => (DiffRowKind::Note, line),
            Some(b' ') => (DiffRowKind::Context, &line[1..]),
            _ => (DiffRowKind::Context, line),
        };
        let (old_line, new_line) = match kind {
            DiffRowKind::Added => (None, Some(new)),
            DiffRowKind::Removed => (Some(old), None),
            DiffRowKind::Context => (Some(old), Some(new)),
            _ => (None, None),
        };
        match kind {
            DiffRowKind::Added => new += 1,
            DiffRowKind::Removed => old += 1,
            DiffRowKind::Context => {
                old += 1;
                new += 1;
            }
            _ => {}
        }
        rows.push(DiffRow { kind, old_line, new_line, text: text.to_owned() });
    }
    rows
}

/// `-a,b +c,d @@ …` gives `(a, c)`.
fn hunk_starts(header: &str) -> (u32, u32) {
    let number = |sign: char| {
        header
            .split_whitespace()
            .find_map(|w| w.strip_prefix(sign))
            .and_then(|w| w.split(',').next())
            .and_then(|n| n.parse().ok())
            .unwrap_or(0)
    };
    (number('-'), number('+'))
}

fn diff(d: DiffReply) -> PullRequestDiff {
    PullRequestDiff {
        head_sha: d.head_sha,
        truncated: d.truncated,
        files: d
            .files
            .into_iter()
            .map(|f| DiffFileView {
                rows: f.patch.as_deref().map(diff_rows).unwrap_or_default(),
                no_patch: f.patch.is_none(),
                truncated: f.patch_truncated,
                filename: f.filename,
                previous_filename: f.previous_filename,
                additions: f.additions,
                deletions: f.deletions,
            })
            .collect(),
    }
}

fn action(w: GithubWrite) -> WriteAction {
    let api_side = |s| match s {
        PrSide::Left => Side::Left,
        PrSide::Right => Side::Right,
    };
    match w {
        GithubWrite::Comment { body } => WriteAction::Comment { body },
        GithubWrite::LineComment { path, line, side, start_line, body } => {
            WriteAction::LineComment { path, line, side: api_side(side), start_line, body }
        }
        GithubWrite::ReplyThread { thread, body } => WriteAction::ReplyThread { thread, body },
        GithubWrite::ResolveThread { thread, resolved } => WriteAction::ResolveThread { thread, resolved },
        GithubWrite::SubmitReview { event, body } => WriteAction::SubmitReview {
            verdict: match event {
                PrReviewEvent::Approve => Verdict::Approve,
                PrReviewEvent::RequestChanges => Verdict::RequestChanges,
                PrReviewEvent::Comment => Verdict::Comment,
            },
            body,
        },
        GithubWrite::DiscardPending => WriteAction::DiscardPending,
    }
}

#[uniffi::export]
impl HostChannel {
    /// Whether the host can reach GitHub, and the repository `cwd` belongs to.
    pub fn github_status(&self, cwd: Option<String>) -> Result<GithubFacts, MobileError> {
        self.require_wire(WIRE, FEATURE)?;
        let s: GithubStatus = self.typed(GITHUB_STATUS, &StatusArgs { cwd })?;
        Ok(GithubFacts { signed_in: s.signed_in, repo: s.repo })
    }

    pub fn github_pull_requests(
        &self,
        feed: PrFeed,
        cwd: Option<String>,
        limit: Option<u32>,
    ) -> Result<PullRequestList, MobileError> {
        self.require_wire(WIRE, FEATURE)?;
        let feed = match feed {
            PrFeed::Authored => Feed::Authored,
            PrFeed::ReviewRequested => Feed::ReviewRequested,
            PrFeed::Repository { repo } => Feed::Repo { repo },
            PrFeed::Search { query } => Feed::Search { query },
        };
        let args = PrsArgs { feed, cwd, limit }.validated().map_err(failed)?;
        let reply: PrsReply = self.typed(GITHUB_PRS, &args)?;
        Ok(PullRequestList { repo: reply.repo, rows: reply.prs.into_iter().map(row).collect() })
    }

    pub fn github_pull_request(&self, repo: String, number: u64) -> Result<PullRequestDetail, MobileError> {
        self.require_wire(WIRE, FEATURE)?;
        let args = PrArgs { repo, number }.validated().map_err(failed)?;
        self.typed::<_, PrDetail>(GITHUB_PR, &args).map(detail)
    }

    pub fn github_pull_request_diff(&self, repo: String, number: u64) -> Result<PullRequestDiff, MobileError> {
        self.require_wire(WIRE, FEATURE)?;
        let args = PrArgs { repo, number }.validated().map_err(failed)?;
        self.typed::<_, DiffReply>(GITHUB_PR_DIFF, &args).map(diff)
    }

    /// With `confirm` false the host only says what the write would do. Show that, and call again with `confirm`
    /// true only after the person agreed. `head_sha` is the head the person was looking at.
    pub fn github_write(
        &self,
        repo: String,
        number: u64,
        head_sha: Option<String>,
        write: GithubWrite,
        confirm: bool,
    ) -> Result<GithubWriteResult, MobileError> {
        self.require_wire(WIRE, FEATURE)?;
        let args = WriteArgs { repo, number, head_sha, action: action(write), confirm }.validated().map_err(failed)?;
        let reply: WriteReply = self.typed(GITHUB_WRITE, &args)?;
        Ok(GithubWriteResult { done: reply.done, summary: reply.summary })
    }
}

#[cfg(test)]
mod tests;
