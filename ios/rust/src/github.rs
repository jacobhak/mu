//! GitHub pull requests through the host: lists, a pull request's conversation, checks and reviews, its diff
//! split into numbered rows, and the writes a person confirms. The host finds the token and does the writing;
//! this device holds no GitHub credential and a write goes out only after a call with `confirm` set.

use std::collections::HashSet;
use std::time::Duration;

use mu_base::prlink::{MAX_LINKS_PER_SESSION, parse_pr_url};
use mu_front::host::github::model::{
    CheckConclusion, ChecksRollup, Comment, DiffSide as ApiSide, MergeMethod, Mergeable, PrDetail, PrState, PrSummary,
    ReviewDecision, ReviewVerdict, ViewedState,
};
use mu_front::host::github::{
    CheckLogArgs, CheckLogReply, DiffArgs, DiffReply, DiffScope, Feed, GITHUB_CHECK_LOG, GITHUB_PR, GITHUB_PR_DIFF,
    GITHUB_PR_SUMMARIES, GITHUB_PR_SUMMARIES_WIRE, GITHUB_PRS, GITHUB_STACK, GITHUB_STATUS, GITHUB_VIEWED,
    GITHUB_WRITE, GithubStatus, PrArgs, PrSummariesArgs, PrsArgs, PrsReply, Side, StackReply, StackStepArg, StatusArgs,
    Verdict, ViewedReply, WriteAction, WriteArgs, WriteReply,
};

use crate::settings::HostChannel;
use crate::{MobileError, PrLinkRow, failed};

pub(crate) const CALLS: &[&str] = &[
    GITHUB_STATUS,
    GITHUB_PRS,
    GITHUB_PR,
    GITHUB_PR_DIFF,
    GITHUB_WRITE,
    GITHUB_CHECK_LOG,
    GITHUB_VIEWED,
    GITHUB_STACK,
    GITHUB_PR_SUMMARIES,
];

const WIRE: u32 = 48;
/// Paging, check logs, diff scopes, viewed files, stacks and the writes beyond commenting and reviewing.
const MANAGE_WIRE: u32 = 49;
const FEATURE: &str = "GitHub pull requests";
const MANAGE: &str = "Managing pull requests";
/// A stack merge is several GitHub round trips.
const WRITE_TIMEOUT: Duration = Duration::from_secs(120);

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
    /// Pass back to read the next page; none on the last one.
    pub next_cursor: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PrCheckRow {
    pub name: String,
    pub workflow: Option<String>,
    pub state: PrCheckState,
    pub summary: String,
    pub url: Option<String>,
    pub required: bool,
    /// The GitHub Actions job whose log `github_check_log` reads; none for other checks.
    pub job_id: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PrReviewRow {
    pub author: String,
    pub verdict: PrVerdict,
    pub submitted_at: String,
    pub body: String,
    /// What `DismissReview` names.
    pub id: Option<u64>,
    pub dismissible: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PrCommentRow {
    pub id: String,
    pub author: String,
    pub created_at: String,
    pub body: String,
    /// What `EditComment` and `DeleteComment` name; conversation comments only.
    pub database_id: Option<u64>,
    pub editable: bool,
    pub deletable: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum PrMergeMethod {
    Squash,
    Merge,
    Rebase,
}

/// A method the repository allows, with the commit title and message it gets by default.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PrMergeChoice {
    pub method: PrMergeMethod,
    /// Empty for a rebase, which takes neither.
    pub title: String,
    pub message: String,
}

/// What can be done with a pull request and what the viewer may do.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PrActions {
    pub merge_blocked: Option<String>,
    pub methods: Vec<PrMergeChoice>,
    pub default_method: Option<PrMergeMethod>,
    /// The method auto-merge is on with.
    pub auto_merge: Option<PrMergeMethod>,
    pub auto_merge_allowed: bool,
    /// Merging goes through `Enqueue`.
    pub requires_queue: bool,
    pub in_queue: bool,
    pub can_merge: bool,
    /// The branch is behind and the viewer may update it.
    pub can_update_branch: bool,
    pub can_edit: bool,
    pub can_close: bool,
    pub can_reopen: bool,
    /// The head branch can be deleted along with a merge.
    pub head_deletable: bool,
    pub delete_branch_by_default: bool,
    /// The closed or merged pull request's branch is still there to delete.
    pub can_delete_branch: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PrCheckLog {
    pub log: String,
    pub truncated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum PrViewedState {
    Viewed,
    Unviewed,
    /// Changed since it was viewed.
    Dismissed,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PrViewedFile {
    pub path: String,
    pub state: PrViewedState,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum PrDiffScope {
    Whole,
    Commit { sha: String },
    Compare { base: String, head: String },
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PrStackMember {
    pub row: PullRequestRow,
    pub depth: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PrStack {
    pub base: String,
    /// Bottom first; empty when the pull request is in no stack.
    pub members: Vec<PrStackMember>,
    pub methods: Vec<PrMergeMethod>,
    pub default_method: Option<PrMergeMethod>,
    pub merge_blocked: Option<String>,
    pub rebase_number: Option<u64>,
    pub rebase_prompt: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PrStackStep {
    pub number: u64,
    pub head_sha: String,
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
    pub actions: PrActions,
    /// The commit of the viewer's last submitted review, for a `Compare` diff of what changed since.
    pub last_review_commit: Option<String>,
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
    Merge { method: PrMergeMethod, title: Option<String>, message: Option<String>, delete_branch: bool },
    EnableAutoMerge { method: PrMergeMethod, title: Option<String>, message: Option<String> },
    DisableAutoMerge,
    Enqueue,
    UpdateBranch,
    DeleteBranch,
    MergeStack { method: PrMergeMethod, base: String, steps: Vec<PrStackStep> },
    Close,
    Reopen,
    MarkReady,
    ConvertToDraft,
    Edit { title: String, body: String },
    EditComment { id: u64, body: String },
    DeleteComment { id: u64 },
    EditPendingComment { id: String, body: String },
    DeletePendingComment { id: String },
    DismissReview { review: u64, message: String },
    RerunFailedChecks,
    SetViewed { path: String, viewed: bool },
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct GithubWriteResult {
    /// False for a preview: nothing changed on GitHub.
    pub done: bool,
    pub summary: String,
    /// Only some of it happened; `summary` says what did and what did not.
    pub partial: bool,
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

fn row(p: PrSummary) -> PullRequestRow {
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

fn comment(c: Comment) -> PrCommentRow {
    PrCommentRow {
        id: c.id,
        author: c.author,
        created_at: c.created_at,
        body: c.body,
        database_id: c.database_id,
        editable: c.viewer_can_update && c.database_id.is_some(),
        deletable: c.viewer_can_delete && c.database_id.is_some(),
    }
}

/// A comment in a review thread, which no write edits.
fn thread_comment(c: Comment) -> PrCommentRow {
    PrCommentRow { database_id: None, editable: false, deletable: false, ..comment(c) }
}

fn method(m: MergeMethod) -> PrMergeMethod {
    match m {
        MergeMethod::Squash => PrMergeMethod::Squash,
        MergeMethod::Merge => PrMergeMethod::Merge,
        MergeMethod::Rebase => PrMergeMethod::Rebase,
    }
}

fn api_method(m: PrMergeMethod) -> MergeMethod {
    match m {
        PrMergeMethod::Squash => MergeMethod::Squash,
        PrMergeMethod::Merge => MergeMethod::Merge,
        PrMergeMethod::Rebase => MergeMethod::Rebase,
    }
}

/// `manage` is false on a host too old for these writes, which also says nothing about what the viewer may do.
fn actions(d: &PrDetail, manage: bool) -> PrActions {
    let can = d.merge_options.viewer;
    let state = d.summary.state;
    let live = state.is_live();
    PrActions {
        merge_blocked: if manage {
            d.merge_blocker()
        } else {
            Some(format!("{MANAGE} needs host protocol {MANAGE_WIRE} or later. Update mu on the host."))
        },
        methods: d
            .allowed_merge_methods
            .iter()
            .map(|&m| {
                let (title, message) = d.merge_message(m);
                PrMergeChoice { method: method(m), title, message }
            })
            .collect(),
        default_method: d.default_merge_method().map(method),
        auto_merge: d.auto_merge.map(method),
        auto_merge_allowed: manage && state == PrState::Open && d.merge_options.allow_auto_merge,
        requires_queue: d.merge_options.requires_queue,
        in_queue: d.is_in_merge_queue,
        can_merge: can.merge,
        can_update_branch: live && d.summary.mergeable == Mergeable::Behind && can.update_branch,
        can_edit: can.edit,
        can_close: live && can.close,
        can_reopen: state == PrState::Closed && can.reopen,
        head_deletable: d.head_deletable(),
        delete_branch_by_default: d.head_deletable() && d.merge_options.delete_branch_on_merge,
        can_delete_branch: manage && !live && d.head_deletable() && can.merge,
    }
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

fn detail(d: PrDetail, manage: bool) -> PullRequestDetail {
    let omitted = omitted(&d);
    let actions = actions(&d, manage);
    PullRequestDetail {
        actions,
        last_review_commit: d.last_review_commit,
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
                job_id: c.actions_job_id(),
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
                id: r.database_id,
                dismissible: r.viewer_can_dismiss && r.database_id.is_some() && r.verdict != ReviewVerdict::Dismissed,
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
                comments: t.comments.into_iter().map(thread_comment).collect(),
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
        GithubWrite::Merge { method, title, message, delete_branch } => {
            WriteAction::Merge { method: api_method(method), title, message, delete_branch }
        }
        GithubWrite::EnableAutoMerge { method, title, message } => {
            WriteAction::EnableAutoMerge { method: api_method(method), title, message }
        }
        GithubWrite::DisableAutoMerge => WriteAction::DisableAutoMerge,
        GithubWrite::Enqueue => WriteAction::Enqueue,
        GithubWrite::UpdateBranch => WriteAction::UpdateBranch,
        GithubWrite::DeleteBranch => WriteAction::DeleteBranch,
        GithubWrite::MergeStack { method, base, steps } => WriteAction::MergeStack {
            method: api_method(method),
            base,
            steps: steps.into_iter().map(|s| StackStepArg { number: s.number, head_sha: s.head_sha }).collect(),
        },
        GithubWrite::Close => WriteAction::Close,
        GithubWrite::Reopen => WriteAction::Reopen,
        GithubWrite::MarkReady => WriteAction::MarkReady,
        GithubWrite::ConvertToDraft => WriteAction::ConvertToDraft,
        GithubWrite::Edit { title, body } => WriteAction::Edit { title, body },
        GithubWrite::EditComment { id, body } => WriteAction::EditComment { id, body },
        GithubWrite::DeleteComment { id } => WriteAction::DeleteComment { id },
        GithubWrite::EditPendingComment { id, body } => WriteAction::EditPendingComment { id, body },
        GithubWrite::DeletePendingComment { id } => WriteAction::DeletePendingComment { id },
        GithubWrite::DismissReview { review, message } => WriteAction::DismissReview { review, message },
        GithubWrite::RerunFailedChecks => WriteAction::RerunFailedChecks,
        GithubWrite::SetViewed { path, viewed } => WriteAction::SetViewed { path, viewed },
    }
}

/// The wire a write needs.
fn write_wire(w: &GithubWrite) -> u32 {
    match w {
        GithubWrite::Comment { .. }
        | GithubWrite::LineComment { .. }
        | GithubWrite::ReplyThread { .. }
        | GithubWrite::ResolveThread { .. }
        | GithubWrite::SubmitReview { .. }
        | GithubWrite::DiscardPending => WIRE,
        _ => MANAGE_WIRE,
    }
}

fn stack(s: StackReply) -> PrStack {
    PrStack {
        base: s.base,
        members: s.members.into_iter().map(|m| PrStackMember { row: row(m.pr), depth: m.depth }).collect(),
        methods: s.methods.into_iter().map(method).collect(),
        default_method: s.default_method.map(method),
        merge_blocked: s.merge_blocked,
        rebase_number: s.rebase_number,
        rebase_prompt: s.rebase_prompt,
    }
}

#[uniffi::export]
pub fn github_pr_link(url: String) -> Option<PrLinkRow> {
    let target = parse_pr_url(&url)?;
    // The prose parser accepts punctuation after the number. Don't intercept .patch or .diff downloads.
    let number = url.split(['/', '?', '#']).nth(6)?;
    if target.host != "github.com" || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let repo = format!("{}/{}", target.owner, target.name);
    mu_front::host::github::parse_slug(&repo).ok()?;
    Some(PrLinkRow { repo, number: target.number, url })
}

#[uniffi::export]
impl HostChannel {
    /// Whether the host can reach GitHub, and the repository `cwd` belongs to.
    pub fn github_status(&self, cwd: Option<String>) -> Result<GithubFacts, MobileError> {
        self.require_wire(WIRE, FEATURE)?;
        let s: GithubStatus = self.typed(GITHUB_STATUS, &StatusArgs { cwd })?;
        Ok(GithubFacts { signed_in: s.signed_in, repo: s.repo })
    }

    #[uniffi::method(default(cursor = None))]
    pub fn github_pull_requests(
        &self,
        feed: PrFeed,
        cwd: Option<String>,
        limit: Option<u32>,
        cursor: Option<String>,
    ) -> Result<PullRequestList, MobileError> {
        self.require_wire(WIRE, FEATURE)?;
        if cursor.is_some() {
            self.require_wire(MANAGE_WIRE, "More pages of pull requests")?;
        }
        let feed = match feed {
            PrFeed::Authored => Feed::Authored,
            PrFeed::ReviewRequested => Feed::ReviewRequested,
            PrFeed::Repository { repo } => Feed::Repo { repo },
            PrFeed::Search { query } => Feed::Search { query },
        };
        let args = PrsArgs { feed, cwd, limit, cursor }.validated().map_err(failed)?;
        let reply: PrsReply = self.typed(GITHUB_PRS, &args)?;
        Ok(PullRequestList {
            repo: reply.repo,
            rows: reply.prs.into_iter().map(row).collect(),
            next_cursor: reply.next_cursor,
        })
    }

    /// Reads summaries in link order, skipping repeated, invalid, unavailable and non-github.com links.
    pub fn github_pull_request_summaries(&self, links: Vec<PrLinkRow>) -> Result<Vec<PullRequestRow>, MobileError> {
        let mut seen = HashSet::new();
        let targets: Vec<_> = links
            .into_iter()
            .filter_map(|link| {
                let target = parse_pr_url(&link.url)?;
                if target.host != "github.com" || target.number != link.number {
                    return None;
                }
                let repo = format!("{}/{}", target.owner, target.name);
                if !link.repo.eq_ignore_ascii_case(&repo) {
                    return None;
                }
                let args = PrArgs { repo: link.repo, number: link.number };
                args.validate_summary().ok()?;
                seen.insert((args.repo.to_ascii_lowercase(), args.number)).then_some(args)
            })
            .collect();
        if targets.is_empty() {
            return Ok(Vec::new());
        }
        self.require_wire(GITHUB_PR_SUMMARIES_WIRE, "Linked pull request summaries")?;
        let mut rows = Vec::new();
        for links in targets.chunks(MAX_LINKS_PER_SESSION) {
            let prs: Vec<PrSummary> = self.typed(GITHUB_PR_SUMMARIES, &PrSummariesArgs { links: links.to_vec() })?;
            rows.extend(prs.into_iter().map(row));
        }
        Ok(rows)
    }

    pub fn github_pull_request(&self, repo: String, number: u64) -> Result<PullRequestDetail, MobileError> {
        self.require_wire(WIRE, FEATURE)?;
        let args = PrArgs { repo, number }.validated().map_err(failed)?;
        let manage = self.facts().wire >= MANAGE_WIRE;
        self.typed::<_, PrDetail>(GITHUB_PR, &args).map(|d| detail(d, manage))
    }

    /// `scope` none is the whole pull request. `head_sha` of the answer is always the pull request's head.
    #[uniffi::method(default(scope = None))]
    pub fn github_pull_request_diff(
        &self,
        repo: String,
        number: u64,
        scope: Option<PrDiffScope>,
    ) -> Result<PullRequestDiff, MobileError> {
        self.require_wire(WIRE, FEATURE)?;
        let scope = match scope {
            None | Some(PrDiffScope::Whole) => None,
            Some(PrDiffScope::Commit { sha }) => Some(DiffScope::Commit { sha }),
            Some(PrDiffScope::Compare { base, head }) => Some(DiffScope::Compare { base, head }),
        };
        if scope.is_some() {
            self.require_wire(MANAGE_WIRE, "A diff of part of a pull request")?;
        }
        let args = DiffArgs { repo, number, scope }.validated().map_err(failed)?;
        self.typed::<_, DiffReply>(GITHUB_PR_DIFF, &args).map(diff)
    }

    /// The tail of an Actions job's log.
    pub fn github_check_log(&self, repo: String, job_id: u64) -> Result<PrCheckLog, MobileError> {
        self.require_wire(MANAGE_WIRE, "Check logs")?;
        let args = CheckLogArgs { repo, job_id }.validated().map_err(failed)?;
        let reply: CheckLogReply = self.typed(GITHUB_CHECK_LOG, &args)?;
        Ok(PrCheckLog { log: reply.log, truncated: reply.truncated })
    }

    pub fn github_viewed_files(&self, repo: String, number: u64) -> Result<Vec<PrViewedFile>, MobileError> {
        self.require_wire(MANAGE_WIRE, "Viewed files")?;
        let args = PrArgs { repo, number }.validated().map_err(failed)?;
        let reply: ViewedReply = self.typed(GITHUB_VIEWED, &args)?;
        let state = |s| match s {
            ViewedState::Viewed => PrViewedState::Viewed,
            ViewedState::Unviewed => PrViewedState::Unviewed,
            ViewedState::Dismissed => PrViewedState::Dismissed,
        };
        Ok(reply.files.into_iter().map(|f| PrViewedFile { path: f.path, state: state(f.state) }).collect())
    }

    pub fn github_stack(&self, repo: String, number: u64) -> Result<PrStack, MobileError> {
        self.require_wire(MANAGE_WIRE, "Pull request stacks")?;
        let args = PrArgs { repo, number }.validated().map_err(failed)?;
        self.typed::<_, StackReply>(GITHUB_STACK, &args).map(stack)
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
        self.require_wire(write_wire(&write), MANAGE)?;
        let args = WriteArgs { repo, number, head_sha, action: action(write), confirm }.validated().map_err(failed)?;
        let reply: WriteReply = self.typed_within(WRITE_TIMEOUT, GITHUB_WRITE, &args)?;
        Ok(GithubWriteResult { done: reply.done, summary: reply.summary, partial: reply.partial })
    }
}

mod view;

#[cfg(test)]
mod tests;
