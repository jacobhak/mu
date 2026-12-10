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
    pub author: String,
    pub verdict: ReviewVerdict,
    pub submitted_at: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Mergeable {
    Clean,
    Behind,
    Conflicts,
    Unknown,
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
    pub author: String,
    pub created_at: String,
    pub body: String,
    /// Set on review comments.
    pub path: Option<String>,
    pub line: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Commit {
    pub sha: String,
    pub headline: String,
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
pub struct PrDetail {
    pub summary: PrSummary,
    pub body: String,
    pub checks: Vec<CheckItem>,
    /// Latest verdict per reviewer.
    pub reviews: Vec<Review>,
    pub requested_reviewers: Vec<String>,
    /// Conversation and review comments, oldest first.
    pub comments: Vec<Comment>,
    pub commits: Vec<Commit>,
    pub allowed_merge_methods: Vec<MergeMethod>,
}

impl PrDetail {
    pub fn default_merge_method(&self) -> Option<MergeMethod> {
        MergeMethod::preferred(&self.allowed_merge_methods)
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
