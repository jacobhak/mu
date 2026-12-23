//! Values the client returns. Timestamps are GitHub's ISO-8601 UTC strings, which sort as text.
use crate::repo::Repo;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PrState {
    Open,
    Draft,
    Merged,
    Closed,
}

impl PrState {
    /// Open or draft: can still be merged.
    pub fn is_live(self) -> bool {
        matches!(self, Self::Open | Self::Draft)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum IssueState {
    Open,
    /// Closed as completed.
    Completed,
    NotPlanned,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ChecksRollup {
    Failing,
    Pending,
    Passing,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CheckConclusion {
    Failure,
    Cancelled,
    Pending,
    Success,
    Neutral,
    Skipped,
}

impl CheckConclusion {
    pub fn is_failure(self) -> bool {
        matches!(self, Self::Failure | Self::Cancelled)
    }

    /// Sort key: failures first.
    fn rank(self) -> u8 {
        self as u8
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckItem {
    pub name: String,
    pub workflow: Option<String>,
    pub conclusion: CheckConclusion,
    pub url: Option<String>,
    /// One line: the check's own title, else a word for its conclusion.
    pub summary: String,
    pub started_at: String,
    pub required: bool,
    pub completed_at: String,
    #[serde(default)]
    pub annotations: Vec<CheckAnnotation>,
}

impl CheckItem {
    /// Extracts the GitHub Actions job ID from a check's details URL (`.../actions/runs/<run>/job/<id>`).
    pub fn actions_job_id(&self) -> Option<u64> {
        let url = self.url.as_deref()?;
        let path = url.split(['?', '#']).next()?;
        if !path.contains("/actions/runs/") {
            return None;
        }
        let mut parts = path.rsplit('/');
        let id = parts.next()?.parse::<u64>().ok()?;
        let seg = parts.next()?;
        (seg == "job" || seg == "jobs").then_some(id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckAnnotation {
    pub path: String,
    pub line: u32,
    pub message: String,
    pub url: String,
}

impl CheckAnnotation {
    pub fn label(&self) -> String {
        format!("{}:{}: {}", self.path, self.line, self.message)
    }
}

/// One item per workflow and name, the latest start winning; failures first, then by name.
pub fn dedupe_checks(items: Vec<CheckItem>) -> Vec<CheckItem> {
    let mut out: Vec<CheckItem> = Vec::new();
    for it in items {
        match out.iter_mut().find(|o| o.workflow == it.workflow && o.name == it.name) {
            Some(o) if o.started_at < it.started_at => *o = it,
            Some(_) => {}
            None => out.push(it),
        }
    }
    out.sort_by(|a, b| (a.conclusion.rank(), &a.name).cmp(&(b.conclusion.rank(), &b.name)));
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ReviewDecision {
    Approved,
    ChangesRequested,
    ReviewRequired,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ReviewVerdict {
    Approved,
    ChangesRequested,
    Commented,
    Dismissed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Review {
    #[serde(default)]
    pub database_id: Option<u64>,
    /// Whether to offer dismissal; GitHub also checks branch restrictions on write.
    #[serde(default)]
    pub viewer_can_dismiss: bool,
    pub author: String,
    pub verdict: ReviewVerdict,
    pub submitted_at: String,
    pub body: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Mergeable {
    Clean,
    Behind,
    Conflicts,
    Unknown,
    Blocked,
    Unstable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrFile {
    pub filename: String,
    pub previous_filename: Option<String>,
    pub additions: u32,
    pub deletions: u32,
    /// GitHub omits patches for some files, including binary files.
    pub patch: Option<String>,
    pub blob_url: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrFiles {
    pub files: Vec<PrFile>,
    /// The endpoint's file limit was reached; GitHub may have omitted more files.
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrSummary {
    pub repo: Repo,
    pub number: u64,
    pub title: String,
    pub url: String,
    pub state: PrState,
    pub head_ref: String,
    pub base_ref: String,
    pub head_sha: String,
    pub checks: ChecksRollup,
    pub review: ReviewDecision,
    pub mergeable: Mergeable,
    pub updated_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    pub id: String,
    pub database_id: Option<u64>,
    pub author: String,
    pub created_at: String,
    pub body: String,
    /// Set on review comments.
    pub path: Option<String>,
    pub line: Option<u32>,
    pub is_outdated: bool,
    #[serde(default)]
    pub viewer_can_update: bool,
    #[serde(default)]
    pub viewer_can_delete: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DiffSide {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ReviewEvent {
    Approve,
    RequestChanges,
    Comment,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewLine {
    pub path: String,
    /// Zero for a file-level comment fetched from GitHub (not a writable line anchor).
    pub line: u32,
    pub side: DiffSide,
    pub start: Option<(u32, DiffSide)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingComment {
    pub id: String,
    pub anchor: ReviewLine,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingReview {
    pub id: String,
    pub comments: Vec<PendingComment>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ViewedState {
    Viewed,
    Unviewed,
    Dismissed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Thread {
    pub id: String,
    pub path: String,
    pub line: Option<u32>,
    pub original_line: Option<u32>,
    pub side: DiffSide,
    pub is_resolved: bool,
    pub is_outdated: bool,
    pub diff_hunk: String,
    pub comments: Vec<Comment>,
    pub omitted_comments: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Commit {
    pub sha: String,
    pub headline: String,
    pub author: String,
    pub committed_at: String,
    pub checks: ChecksRollup,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MergeMethod {
    Squash,
    Merge,
    Rebase,
}

impl MergeMethod {
    /// Squash when allowed, else merge, else rebase.
    pub fn preferred(allowed: &[MergeMethod]) -> Option<MergeMethod> {
        [Self::Squash, Self::Merge, Self::Rebase].into_iter().find(|m| allowed.contains(m))
    }

    pub(crate) fn api(self) -> &'static str {
        match self {
            Self::Squash => "squash",
            Self::Merge => "merge",
            Self::Rebase => "rebase",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeOptions {
    pub allow_auto_merge: bool,
    pub requires_queue: bool,
    pub delete_branch_on_merge: bool,
    pub head_in_same_repo: bool,
    pub head_exists: bool,
    pub node_id: String,
    pub head_owner: String,
    pub merge_commit_title: String,
    pub merge_commit_message: String,
    pub squash_merge_commit_title: String,
    pub squash_merge_commit_message: String,
    /// Headline and body of each commit, oldest first (all commits for COMMIT_MESSAGES).
    pub commit_messages: Vec<(String, String)>,
    #[serde(default)]
    pub viewer: ViewerCan,
}

/// What GitHub says the viewer may do; branch rules are still checked on write.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewerCan {
    pub merge: bool,
    pub update_branch: bool,
    pub edit: bool,
    pub close: bool,
    pub reopen: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct AutoMerge<'a> {
    pub method: MergeMethod,
    pub title: Option<&'a str>,
    pub message: Option<&'a str>,
    pub head_sha: &'a str,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EditChoices {
    pub branches: Vec<String>,
    pub labels: Vec<String>,
    pub users: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PrEdit {
    pub title: String,
    pub body: String,
    pub base: String,
    /// User logins or `organization/team-slug` for existing team requests.
    pub reviewers: Vec<String>,
    pub labels: Vec<String>,
    pub assignees: Vec<String>,
}

impl From<&PrDetail> for PrEdit {
    fn from(detail: &PrDetail) -> Self {
        Self {
            title: detail.summary.title.clone(),
            body: detail.body.clone(),
            base: detail.summary.base_ref.clone(),
            reviewers: detail.requested_reviewers.clone(),
            labels: detail.labels.iter().map(|label| label.name.clone()).collect(),
            assignees: detail.assignees.clone(),
        }
    }
}

/// One PR of a stack to merge: the head the user saw, and the commit title the confirm showed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StackStep {
    pub number: u64,
    pub expected_head_sha: String,
    pub title: Option<String>,
}

/// What a stack merge did: the PRs it merged, and the one it stopped at.
#[derive(Debug, PartialEq, Eq)]
pub struct StackMerge {
    pub merged: Vec<u64>,
    pub failed: Option<(u64, crate::Error)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Label {
    pub name: String,
    pub color: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClosingIssue {
    pub number: u64,
    pub title: String,
    pub state: IssueState,
    pub url: String,
}

/// Items outside the fetched pages, before any deduplication.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Omitted {
    /// Conversation comments only; review threads have a separate count.
    pub comments: usize,
    pub threads: usize,
    pub commits: usize,
    pub checks: usize,
    pub reviews: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrDetail {
    #[serde(default)]
    pub viewer_is_author: bool,
    #[serde(default)]
    pub pending_review: Option<PendingReview>,
    /// GraphQL node ID.
    pub id: String,
    /// Commit the authenticated viewer last submitted a review on, if any.
    pub last_review_commit: Option<String>,
    pub summary: PrSummary,
    pub body: String,
    pub author: String,
    pub created_at: String,
    pub labels: Vec<Label>,
    pub assignees: Vec<String>,
    pub milestone: Option<String>,
    pub closing_issues: Vec<ClosingIssue>,
    pub additions: u64,
    pub deletions: u64,
    pub changed_files: u64,
    pub auto_merge: Option<MergeMethod>,
    pub is_in_merge_queue: bool,
    pub checks: Vec<CheckItem>,
    /// Latest verdict per reviewer.
    pub reviews: Vec<Review>,
    pub requested_reviewers: Vec<String>,
    /// Conversation comments, oldest first.
    pub comments: Vec<Comment>,
    pub threads: Vec<Thread>,
    pub commits: Vec<Commit>,
    pub allowed_merge_methods: Vec<MergeMethod>,
    #[serde(default)]
    pub merge_options: MergeOptions,
    pub omitted: Omitted,
}

impl PrDetail {
    pub fn merge_message(&self, method: MergeMethod) -> (String, String) {
        let options = &self.merge_options;
        let pr = &self.summary;
        match method {
            MergeMethod::Rebase => (String::new(), String::new()),
            MergeMethod::Merge => {
                let title = if options.merge_commit_title == "PR_TITLE" {
                    pr.title.clone()
                } else {
                    let owner = if options.head_owner.is_empty() { &pr.repo.owner } else { &options.head_owner };
                    format!("Merge pull request #{} from {owner}/{}", pr.number, pr.head_ref)
                };
                let body = match options.merge_commit_message.as_str() {
                    "BLANK" => String::new(),
                    "PR_BODY" => self.body.clone(),
                    _ => pr.title.clone(),
                };
                (title, body)
            }
            MergeMethod::Squash => {
                let single = if options.commit_messages.len() == 1 && self.omitted.commits == 0 {
                    options.commit_messages.first()
                } else {
                    None
                };
                let headline = single
                    .filter(|_| options.squash_merge_commit_title != "PR_TITLE")
                    .map_or(pr.title.as_str(), |(title, _)| title);
                let title = format!("{headline} (#{})", pr.number);
                let body =
                    match options.squash_merge_commit_message.as_str() {
                        "BLANK" => String::new(),
                        "PR_BODY" => self.body.clone(),
                        _ => match single {
                            Some((_, body)) => body.clone(),
                            None => options
                                .commit_messages
                                .iter()
                                .map(|(title, body)| {
                                    if body.is_empty() { format!("* {title}") } else { format!("* {title}\n\n{body}") }
                                })
                                .collect::<Vec<_>>()
                                .join("\n\n"),
                        },
                    };
                (title, body)
            }
        }
    }

    pub fn default_merge_method(&self) -> Option<MergeMethod> {
        MergeMethod::preferred(&self.allowed_merge_methods)
    }

    /// The head branch exists in the same repository. Deletion also checks its tip and open dependents.
    pub fn head_deletable(&self) -> bool {
        self.merge_options.head_in_same_repo && self.merge_options.head_exists
    }

    /// Why this pull request cannot be merged now, as far as GitHub has said. Behind is not a reason: GitHub
    /// refuses it only where the branch rules ask for an up-to-date branch.
    pub fn merge_blocker(&self) -> Option<String> {
        let why = match self.summary.state {
            PrState::Draft => "A draft cannot be merged: mark it ready for review first",
            PrState::Merged => "The pull request is already merged",
            PrState::Closed => "The pull request is closed",
            PrState::Open if self.is_in_merge_queue => "The pull request is already in the merge queue",
            PrState::Open if !self.merge_options.viewer.merge => "You do not have permission to merge here",
            PrState::Open if self.allowed_merge_methods.is_empty() && !self.merge_options.requires_queue => {
                "The repository allows no way to merge"
            }
            PrState::Open => match self.summary.mergeable {
                Mergeable::Conflicts => return Some(format!("Conflicts with {}", self.summary.base_ref)),
                Mergeable::Blocked => "Blocked: required reviews or checks",
                _ => return None,
            },
        };
        Some(why.into())
    }
}

/// A pull request as a reference chip needs it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrLite {
    pub state: PrState,
    pub title: String,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueLite {
    pub state: IssueState,
    pub title: String,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Resolved {
    Pr(PrLite),
    Issue(IssueLite),
    Missing,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, wf: &str, c: CheckConclusion, at: &str) -> CheckItem {
        CheckItem {
            name: name.into(),
            workflow: Some(wf.into()),
            conclusion: c,
            url: None,
            summary: String::new(),
            started_at: at.into(),
            required: false,
            completed_at: String::new(),
            annotations: Vec::new(),
        }
    }

    #[test]
    fn dedupe_keeps_latest_and_sorts_failures_first() {
        use CheckConclusion::*;
        let out = dedupe_checks(vec![
            item("build", "ci", Failure, "2026-01-01T00:00:00Z"),
            item("build", "ci", Success, "2026-01-02T00:00:00Z"),
            item("lint", "ci", Success, "2026-01-01T00:00:00Z"),
            item("test", "ci", Failure, "2026-01-01T00:00:00Z"),
            item("build", "other", Pending, "2026-01-01T00:00:00Z"),
        ]);
        let got: Vec<_> = out.iter().map(|i| (i.name.as_str(), i.workflow.as_deref().unwrap(), i.conclusion)).collect();
        assert_eq!(
            got,
            [("test", "ci", Failure), ("build", "other", Pending), ("build", "ci", Success), ("lint", "ci", Success)]
        );
    }

    #[test]
    fn preferred_method_is_squash_then_merge_then_rebase() {
        use MergeMethod::*;
        assert_eq!(MergeMethod::preferred(&[Rebase, Merge, Squash]), Some(Squash));
        assert_eq!(MergeMethod::preferred(&[Rebase, Merge]), Some(Merge));
        assert_eq!(MergeMethod::preferred(&[Rebase]), Some(Rebase));
        assert_eq!(MergeMethod::preferred(&[]), None);
    }
}
