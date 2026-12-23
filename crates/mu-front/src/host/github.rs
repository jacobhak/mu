//! GitHub pull requests as a client that holds no credential sees them: the host finds the token, reads, and
//! writes only what a client confirmed. A write call without `confirm` changes nothing and answers with the
//! sentence the client should show before asking again.
pub use mu_github as model;
use mu_github::{
    AutoMerge, Client, DiffSide, MergeMethod, Mergeable, PrDetail, PrEdit, PrFiles, PrState, PrSummary, Repo,
    ReviewEvent, ReviewLine, ReviewVerdict, StackStep, ViewedState,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

pub const GITHUB_STATUS: &str = "github_status";
pub const GITHUB_PRS: &str = "github_prs";
pub const GITHUB_PR: &str = "github_pr";
pub const GITHUB_PR_DIFF: &str = "github_pr_diff";
pub const GITHUB_WRITE: &str = "github_write";
pub const GITHUB_CHECK_LOG: &str = "github_check_log";
pub const GITHUB_VIEWED: &str = "github_viewed";
pub const GITHUB_STACK: &str = "github_stack";
pub const GITHUB_PR_SUMMARIES: &str = "github_pr_summaries";
pub const GITHUB_PR_SUMMARIES_WIRE: u32 = 50;

pub const STACK_MAX: usize = 20;
pub const TITLE_MAX: usize = 256;
pub const CURSOR_MAX: usize = 256;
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
    /// `next_cursor` of the page before.
    #[serde(default)]
    pub cursor: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrsReply {
    pub repo: Option<String>,
    pub prs: Vec<PrSummary>,
    #[serde(default)]
    pub next_cursor: Option<String>,
}

/// Which changes of a pull request to show.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DiffScope {
    Whole,
    Commit {
        sha: String,
    },
    /// What changed from `base` to `head`, such as since the viewer's last review.
    Compare {
        base: String,
        head: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffArgs {
    pub repo: String,
    pub number: u64,
    #[serde(default)]
    pub scope: Option<DiffScope>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckLogArgs {
    pub repo: String,
    /// The GitHub Actions job of the check.
    pub job_id: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckLogReply {
    pub log: String,
    /// The start of the log was omitted.
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewedFile {
    pub path: String,
    pub state: ViewedState,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewedReply {
    pub files: Vec<ViewedFile>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StackMember {
    pub pr: PrSummary,
    /// Distance from the bottom of the stack.
    pub depth: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StackReply {
    /// The branch the stack lands on.
    pub base: String,
    /// Bottom first; empty when the pull request is in no stack.
    pub members: Vec<StackMember>,
    pub methods: Vec<MergeMethod>,
    pub default_method: Option<MergeMethod>,
    pub merge_blocked: Option<String>,
    /// The lowest open pull request in the stack.
    pub rebase_number: Option<u64>,
    pub rebase_prompt: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrArgs {
    /// `owner/name`.
    pub repo: String,
    pub number: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrSummariesArgs {
    pub links: Vec<PrArgs>,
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
    Merge {
        method: MergeMethod,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        message: Option<String>,
        #[serde(default)]
        delete_branch: bool,
    },
    EnableAutoMerge {
        method: MergeMethod,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        message: Option<String>,
    },
    DisableAutoMerge,
    Enqueue,
    UpdateBranch,
    DeleteBranch,
    /// Merges the stack containing the pull request, `steps` being its open members, bottom first.
    MergeStack {
        method: MergeMethod,
        base: String,
        steps: Vec<StackStepArg>,
    },
    Close,
    Reopen,
    MarkReady,
    ConvertToDraft,
    Edit {
        title: String,
        body: String,
    },
    EditComment {
        id: u64,
        body: String,
    },
    DeleteComment {
        id: u64,
    },
    EditPendingComment {
        id: String,
        body: String,
    },
    DeletePendingComment {
        id: String,
    },
    DismissReview {
        review: u64,
        message: String,
    },
    RerunFailedChecks,
    SetViewed {
        path: String,
        viewed: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StackStepArg {
    pub number: u64,
    pub head_sha: String,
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
    /// Only some of it happened; `summary` says what did and what did not.
    #[serde(default)]
    pub partial: bool,
}

fn method_words(method: MergeMethod) -> &'static str {
    match method {
        MergeMethod::Squash => "by squash and merge",
        MergeMethod::Merge => "with a merge commit",
        MergeMethod::Rebase => "by rebase and merge",
    }
}

fn message_words(title: &Option<String>, message: &Option<String>) -> String {
    match (title, message) {
        (Some(t), Some(_)) => format!(", with the commit title \u{201c}{t}\u{201d} and your commit message"),
        (Some(t), None) => format!(", with the commit title \u{201c}{t}\u{201d}"),
        (None, Some(_)) => ", with your commit message".into(),
        (None, None) => String::new(),
    }
}

fn sha_ok(sha: &str) -> bool {
    (1..=64).contains(&sha.len()) && sha.bytes().all(|c| c.is_ascii_hexdigit())
}

fn id_ok(what: &str, id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > 200 || id.chars().any(char::is_control) {
        return Err(format!("The {what} id is invalid"));
    }
    Ok(())
}

fn path_ok(path: &str) -> Result<(), String> {
    if path.is_empty() || path.len() > 1024 || path.chars().any(char::is_control) {
        return Err("The file path is empty, too long or has control characters".into());
    }
    Ok(())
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
        if let Some(c) = &self.cursor
            && (c.is_empty() || c.len() > CURSOR_MAX || c.chars().any(|c| !c.is_ascii_graphic()))
        {
            return Err("The page cursor is invalid".into());
        }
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

    pub fn validate_summary(&self) -> Result<(), String> {
        parse_slug(&self.repo)?;
        if !(1..=i32::MAX as u64).contains(&self.number) {
            return Err(format!("A pull request number must be between 1 and {}", i32::MAX));
        }
        Ok(())
    }
}

impl PrSummariesArgs {
    pub fn validated(mut self) -> Result<Self, String> {
        let max = mu_base::prlink::MAX_LINKS_PER_SESSION;
        if self.links.len() > max {
            return Err(format!("At most {max} pull request links can be read at a time"));
        }
        for link in &self.links {
            link.validate_summary()?;
        }
        let mut seen = HashSet::new();
        self.links.retain(|link| seen.insert((link.repo.to_ascii_lowercase(), link.number)));
        Ok(self)
    }
}

impl DiffArgs {
    pub fn validated(self) -> Result<Self, String> {
        parse_slug(&self.repo)?;
        if self.number == 0 {
            return Err("A pull request number is positive".into());
        }
        let ok = match &self.scope {
            None | Some(DiffScope::Whole) => true,
            Some(DiffScope::Commit { sha }) => sha_ok(sha),
            Some(DiffScope::Compare { base, head }) => sha_ok(base) && sha_ok(head),
        };
        if !ok {
            return Err("A diff scope takes commit ids".into());
        }
        Ok(self)
    }
}

impl CheckLogArgs {
    pub fn validated(self) -> Result<Self, String> {
        parse_slug(&self.repo)?;
        if self.job_id == 0 {
            return Err("A job id is positive".into());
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
                path_ok(path)?;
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
            WriteAction::Merge { method, title, message, .. }
            | WriteAction::EnableAutoMerge { method, title, message } => {
                if *method == MergeMethod::Rebase && (title.is_some() || message.is_some()) {
                    return Err("A rebase merge takes no commit message".into());
                }
                if let Some(t) = title {
                    *t = need("The commit title", t)?;
                    if t.len() > TITLE_MAX || t.contains(['\n', '\r']) {
                        return Err(format!("A commit title is one line of at most {TITLE_MAX} bytes"));
                    }
                }
                if let Some(m) = message {
                    *m = text_ok("The commit message", m, BODY_MAX)?;
                }
            }
            WriteAction::MergeStack { base, steps, .. } => {
                if base.is_empty() || base.len() > 255 || base.chars().any(char::is_control) {
                    return Err("The base branch is invalid".into());
                }
                if steps.is_empty() || steps.len() > STACK_MAX {
                    return Err(format!("A stack merge takes 1 to {STACK_MAX} pull requests"));
                }
                if steps.iter().any(|s| s.number == 0 || !sha_ok(&s.head_sha)) {
                    return Err("Every pull request of the stack needs its number and head commit".into());
                }
                if !steps.iter().any(|s| s.number == self.number && self.head_sha.as_deref() == Some(&s.head_sha)) {
                    return Err("The stack to merge must include this pull request at the head you see".into());
                }
            }
            WriteAction::Edit { title, body } => {
                *title = need("The title", title)?;
                if title.len() > TITLE_MAX || title.contains(['\n', '\r']) {
                    return Err(format!("A title is one line of at most {TITLE_MAX} bytes"));
                }
                *body = text_ok("The description", body, BODY_MAX)?;
            }
            WriteAction::EditComment { id, body } => {
                *body = need("The comment", body)?;
                if *id == 0 {
                    return Err("The comment id is invalid".into());
                }
            }
            WriteAction::EditPendingComment { id, body } => {
                *body = need("The comment", body)?;
                id_ok("comment", id)?;
            }
            WriteAction::DeletePendingComment { id } => id_ok("comment", id)?,
            WriteAction::DeleteComment { id } => {
                if *id == 0 {
                    return Err("The comment id is invalid".into());
                }
            }
            WriteAction::DismissReview { review, message } => {
                *message = need("The dismissal message", message)?;
                if *review == 0 {
                    return Err("The review id is invalid".into());
                }
            }
            WriteAction::SetViewed { path, .. } => path_ok(path)?,
            WriteAction::ResolveThread { .. }
            | WriteAction::DiscardPending
            | WriteAction::DisableAutoMerge
            | WriteAction::Enqueue
            | WriteAction::UpdateBranch
            | WriteAction::DeleteBranch
            | WriteAction::Close
            | WriteAction::Reopen
            | WriteAction::MarkReady
            | WriteAction::ConvertToDraft
            | WriteAction::RerunFailedChecks => {}
        }
        if let WriteAction::ReplyThread { thread, .. } | WriteAction::ResolveThread { thread, .. } = &self.action {
            id_ok("thread", thread)?;
        }
        let needs_head = matches!(
            self.action,
            WriteAction::Merge { .. }
                | WriteAction::EnableAutoMerge { .. }
                | WriteAction::Enqueue
                | WriteAction::UpdateBranch
                | WriteAction::DeleteBranch
                | WriteAction::MergeStack { .. }
                | WriteAction::RerunFailedChecks
        );
        if needs_head && self.head_sha.as_deref().is_none_or(str::is_empty) {
            return Err("This needs the head commit you are looking at".into());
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
            WriteAction::Merge { method, title, message, delete_branch } => {
                let branch = if *delete_branch {
                    " Its head branch is then deleted."
                } else {
                    " The head branch is kept, unless the repository deletes merged branches itself."
                };
                format!("Merge {pr} {}{}.{branch}", method_words(*method), message_words(title, message))
            }
            WriteAction::EnableAutoMerge { method, title, message } => format!(
                "Turn on auto-merge for {pr}: GitHub merges it {}{} once its requirements are met.",
                method_words(*method),
                message_words(title, message)
            ),
            WriteAction::DisableAutoMerge => format!("Turn off auto-merge for {pr}."),
            WriteAction::Enqueue => format!("Add {pr} to the merge queue, which merges it when its checks pass."),
            WriteAction::UpdateBranch => {
                format!("Update the head branch of {pr} by merging its base branch into it, which adds a commit.")
            }
            WriteAction::DeleteBranch => format!("Delete the head branch of {pr} from GitHub."),
            WriteAction::MergeStack { method, base, steps } => {
                let list = steps.iter().map(|s| format!("#{}", s.number)).collect::<Vec<_>>().join(", ");
                format!(
                    "Merge the stack of {pr} into {base} {}, bottom first: {list}. A pull request not yet pointed at \
                     {base} is retargeted first. It stops at the first one that fails, leaving the earlier ones merged.",
                    method_words(*method)
                )
            }
            WriteAction::Close => format!("Close {pr} without merging it."),
            WriteAction::Reopen => format!("Reopen {pr}."),
            WriteAction::MarkReady => format!("Mark {pr} ready for review, which notifies its reviewers."),
            WriteAction::ConvertToDraft => format!("Convert {pr} to a draft, so it cannot be merged."),
            WriteAction::Edit { title, .. } => {
                format!("Set the title of {pr} to \u{201c}{title}\u{201d} and save its description.")
            }
            WriteAction::EditComment { .. } => format!("Change your conversation comment on {pr}."),
            WriteAction::DeleteComment { .. } => format!("Delete a conversation comment on {pr}. It cannot be undone."),
            WriteAction::EditPendingComment { .. } => format!("Change an unsent review comment on {pr}."),
            WriteAction::DeletePendingComment { .. } => format!("Delete an unsent review comment on {pr}."),
            WriteAction::DismissReview { .. } => {
                format!("Dismiss a review of {pr}. Your message is visible to everyone who can see it.")
            }
            WriteAction::RerunFailedChecks => format!("Run the failed GitHub Actions jobs of {pr} again."),
            WriteAction::SetViewed { path, viewed: true } => format!("Mark {path} of {pr} as viewed by you."),
            WriteAction::SetViewed { path, viewed: false } => format!("Mark {path} of {pr} as not viewed by you."),
        }
    }

    /// Why the pull request as it is now does not allow this write. A stack merge is checked by `check_stack`.
    pub fn check(&self, detail: &PrDetail) -> Result<(), String> {
        if self.head_sha.as_deref().is_some_and(|h| h != detail.summary.head_sha) {
            return Err(MOVED.into());
        }
        let state = detail.summary.state;
        let require = |ok: bool, why: &str| if ok { Ok(()) } else { Err(why.to_owned()) };
        let open = || match state {
            PrState::Open => Ok(()),
            PrState::Draft => Err("A draft cannot be merged: mark it ready for review first".to_owned()),
            PrState::Merged => Err("The pull request is already merged".to_owned()),
            PrState::Closed => Err("The pull request is closed".to_owned()),
        };
        let allowed = |m: &MergeMethod| {
            require(detail.allowed_merge_methods.contains(m), "That merge method is disabled in this repository")
        };
        let has_thread = |id: &str| {
            require(
                detail.threads.iter().any(|t| t.id == id),
                "That thread is not on this pull request any more. Refresh it.",
            )
        };
        let has_pending = |id: &str| {
            require(
                detail.pending_review.iter().flat_map(|p| &p.comments).any(|c| c.id == id),
                "That unsent comment is gone. Refresh the pull request.",
            )
        };
        match &self.action {
            WriteAction::Comment { .. } | WriteAction::LineComment { .. } | WriteAction::Edit { .. } => Ok(()),
            WriteAction::SetViewed { .. } | WriteAction::MergeStack { .. } => Ok(()),
            WriteAction::ReplyThread { thread, .. } | WriteAction::ResolveThread { thread, .. } => has_thread(thread),
            WriteAction::SubmitReview { verdict, body } => require(
                *verdict != Verdict::Comment || !body.is_empty() || detail.pending_review.is_some(),
                "A comment-only review needs a note or pending comments",
            ),
            WriteAction::DiscardPending => {
                require(detail.pending_review.is_some(), "You have no pending review on this pull request")
            }
            WriteAction::Merge { method, delete_branch, .. } => {
                open()?;
                require(
                    !detail.merge_options.requires_queue,
                    "The repository merges through a queue: add it to the merge queue instead",
                )?;
                allowed(method)?;
                require(!delete_branch || detail.head_deletable(), "Its head branch cannot be deleted from here")
            }
            WriteAction::EnableAutoMerge { method, .. } => {
                open()?;
                require(detail.merge_options.allow_auto_merge, "Auto-merge is not available for this pull request")?;
                allowed(method)
            }
            WriteAction::DisableAutoMerge => require(detail.auto_merge.is_some(), "Auto-merge is not on"),
            WriteAction::Enqueue => require(
                state == PrState::Open && detail.merge_options.requires_queue && !detail.is_in_merge_queue,
                "The pull request must be open, outside the queue, in a repository with a merge queue",
            ),
            WriteAction::UpdateBranch => require(
                state.is_live() && detail.summary.mergeable == Mergeable::Behind,
                "The pull request is not behind its base",
            ),
            WriteAction::DeleteBranch => require(
                !state.is_live() && detail.head_deletable(),
                "Only the branch of a closed or merged pull request in this repository can be deleted",
            ),
            WriteAction::Close => require(state.is_live(), "The pull request is not open"),
            WriteAction::Reopen => require(state == PrState::Closed, "The pull request is not closed"),
            WriteAction::MarkReady => require(state == PrState::Draft, "The pull request is not a draft"),
            WriteAction::ConvertToDraft => require(state == PrState::Open, "The pull request is not open for review"),
            WriteAction::EditComment { id, .. } => require(
                detail.comments.iter().any(|c| c.database_id == Some(*id) && c.viewer_can_update),
                "You cannot edit that comment",
            ),
            WriteAction::DeleteComment { id } => require(
                detail.comments.iter().any(|c| c.database_id == Some(*id) && c.viewer_can_delete),
                "You cannot delete that comment",
            ),
            WriteAction::EditPendingComment { id, .. } | WriteAction::DeletePendingComment { id } => has_pending(id),
            WriteAction::DismissReview { review, .. } => require(
                detail.reviews.iter().any(|r| {
                    r.database_id == Some(*review) && r.viewer_can_dismiss && r.verdict != ReviewVerdict::Dismissed
                }),
                "You cannot dismiss that review",
            ),
            WriteAction::RerunFailedChecks => {
                require(detail.checks.iter().any(|c| c.conclusion.is_failure()), "No check has failed")
            }
        }
    }

    /// The open pull requests of `stack` a confirmed stack merge merges, bottom first.
    pub fn check_stack(&self, stack: &StackReply) -> Result<Vec<PrSummary>, String> {
        let WriteAction::MergeStack { method, base, steps } = &self.action else {
            return Err("Not a stack merge".into());
        };
        if let Some(why) = &stack.merge_blocked {
            return Err(why.clone());
        }
        let live: Vec<PrSummary> = stack.members.iter().map(|m| m.pr.clone()).filter(|p| p.state.is_live()).collect();
        if *base != stack.base || !live.iter().map(|p| p.number).eq(steps.iter().map(|s| s.number)) {
            return Err("The stack changed since you opened it. Refresh it and check again.".into());
        }
        if live.iter().zip(steps).any(|(p, s)| p.head_sha != s.head_sha) {
            return Err(MOVED.into());
        }
        if !stack.methods.contains(method) {
            return Err("That merge method is disabled in this repository".into());
        }
        Ok(live)
    }
}

const MOVED: &str = "The pull request has new commits since you opened it. Refresh it and review again.";

/// The stack holding `number` among `prs`, with what merging it takes; `detail` is of that pull request.
pub fn stack_reply(prs: &[PrSummary], number: u64, detail: &PrDetail) -> StackReply {
    let chain = mu_github::derive_stacks(prs)
        .into_iter()
        .find(|c| c.iter().any(|e| prs[e.index].number == number))
        .filter(|c| c.len() > 1)
        .unwrap_or_default();
    let members: Vec<StackMember> = chain
        .iter()
        .map(|e| StackMember { pr: prs[e.index].clone(), depth: u32::try_from(e.depth).unwrap_or(u32::MAX) })
        .collect();
    let base = members.first().map_or_else(|| detail.summary.base_ref.clone(), |m| m.pr.base_ref.clone());
    let live: Vec<PrSummary> = members.iter().map(|m| m.pr.clone()).filter(|p| p.state.is_live()).collect();
    let merged: Vec<u64> = members.iter().filter(|m| m.pr.state == PrState::Merged).map(|m| m.pr.number).collect();
    let merge_blocked = if members.is_empty() {
        Some("The pull request is not in a stack".to_owned())
    } else if live.is_empty() {
        Some("The stack has no open pull request".to_owned())
    } else if let Some(draft) = live.iter().find(|p| p.state == PrState::Draft) {
        Some(format!("#{} is a draft: mark it ready for review first", draft.number))
    } else if detail.merge_options.requires_queue {
        Some("The repository merges through a queue".to_owned())
    } else if !detail.merge_options.viewer.merge {
        Some("You do not have permission to merge here".to_owned())
    } else if detail.allowed_merge_methods.is_empty() {
        Some("The repository allows no way to merge".to_owned())
    } else {
        None
    };
    StackReply {
        rebase_number: live.first().map(|p| p.number),
        rebase_prompt: (!live.is_empty()).then(|| mu_github::rebase_prompt(&live, &merged, &base)),
        methods: detail.allowed_merge_methods.clone(),
        default_method: detail.default_merge_method(),
        merge_blocked,
        base,
        members,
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
    let query = match a.feed {
        Feed::Authored => {
            let login = client.viewer_login().await.map_err(failure)?;
            format!("is:pr is:open author:{login} sort:updated-desc")
        }
        Feed::ReviewRequested => {
            let login = client.viewer_login().await.map_err(failure)?;
            format!("is:pr is:open review-requested:{login} sort:updated-desc")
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
            format!("is:pr is:open repo:{} sort:updated-desc", repo.slug())
        }
        Feed::Search { query } => query,
    };
    let (mut prs, next_cursor) = client.search_prs_page(&query, limit, a.cursor.as_deref()).await.map_err(failure)?;
    prs.truncate(limit as usize);
    Ok(PrsReply { repo: repo_slug, prs, next_cursor })
}

/// Distinct summaries in link order; a link GitHub cannot find leaves no row.
pub async fn summaries(client: &Client, a: PrSummariesArgs) -> Result<Vec<PrSummary>, String> {
    let links = a.validated()?.links;
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    for (i, link) in links.iter().enumerate() {
        groups.entry(link.repo.to_ascii_lowercase()).or_default().push((i, link.number));
    }
    let mut rows = vec![None; links.len()];
    for group in groups.values() {
        let repo = parse_slug(&links[group[0].0].repo)?;
        let numbers: Vec<_> = group.iter().map(|&(_, number)| number).collect();
        let found = match client.prs(&repo, &numbers).await {
            Ok(found) => found,
            Err(mu_github::Error::NotFound) => continue,
            Err(e) => return Err(failure(e)),
        };
        for (&(i, _), pr) in group.iter().zip(found) {
            rows[i] = pr;
        }
    }
    Ok(rows.into_iter().flatten().collect())
}

pub async fn detail(client: &Client, a: PrArgs) -> Result<PrDetail, String> {
    let a = a.validated()?;
    client.pr_detail(&parse_slug(&a.repo)?, a.number).await.map_err(failure)
}

pub async fn diff(client: &Client, a: DiffArgs) -> Result<DiffReply, String> {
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
    let files = match a.scope {
        None | Some(DiffScope::Whole) => client.pr_files(&repo, a.number).await,
        Some(DiffScope::Commit { sha }) => client.commit_files(&repo, &sha).await,
        Some(DiffScope::Compare { base, head }) => client.compare(&repo, &base, &head).await,
    }
    .map_err(failure)?;
    Ok(diff_reply(head, files))
}

pub async fn check_log(client: &Client, a: CheckLogArgs) -> Result<CheckLogReply, String> {
    let a = a.validated()?;
    let (log, truncated) = client.check_run_log_tail(&parse_slug(&a.repo)?, a.job_id).await.map_err(failure)?;
    Ok(CheckLogReply { log, truncated })
}

pub async fn viewed(client: &Client, a: PrArgs) -> Result<ViewedReply, String> {
    let a = a.validated()?;
    let states = client.viewed_files(&parse_slug(&a.repo)?, a.number).await.map_err(failure)?;
    let mut files: Vec<ViewedFile> = states.into_iter().map(|(path, state)| ViewedFile { path, state }).collect();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(ViewedReply { files })
}

/// The target PR, up to 100 open PRs and merged ancestors found along the target's base chain.
async fn stack_candidates(client: &Client, repo: &Repo, number: u64) -> Result<Vec<PrSummary>, String> {
    let query = format!("is:pr is:open repo:{} sort:updated-desc", repo.slug());
    let mut prs = client.search_prs(&query, 100).await.map_err(failure)?;
    let target = client
        .prs(repo, &[number])
        .await
        .map_err(failure)?
        .into_iter()
        .next()
        .flatten()
        .ok_or("not found on GitHub")?;
    prs.retain(|p| p.number != number);
    let default = client.default_branch(repo).await.map_err(failure)?;
    // A pull request whose head is the default branch (from a fork, say) is not below every other one.
    prs.retain(|p| p.head_ref != default);
    prs.push(target.clone());
    let mut base = target.base_ref;
    for _ in 0..STACK_MAX {
        if base == default {
            break;
        }
        if let Some(parent) = prs.iter().find(|p| p.head_ref == base) {
            base = parent.base_ref.clone();
            continue;
        }
        let found = client.prs_for_heads(repo, std::slice::from_ref(&base)).await.map_err(failure)?;
        let merged = found
            .into_iter()
            .flat_map(|(_, prs)| prs)
            .filter(|p| p.state == PrState::Merged && !prs.iter().any(|q| q.number == p.number))
            .max_by(|a, b| a.updated_at.cmp(&b.updated_at));
        let Some(parent) = merged else { break };
        base = parent.base_ref.clone();
        prs.push(parent);
    }
    Ok(prs)
}

pub async fn stack(client: &Client, a: PrArgs) -> Result<StackReply, String> {
    let a = a.validated()?;
    let repo = parse_slug(&a.repo)?;
    let detail = client.pr_detail(&repo, a.number).await.map_err(failure)?;
    let prs = stack_candidates(client, &repo, a.number).await?;
    Ok(stack_reply(&prs, a.number, &detail))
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
        return Ok(WriteReply { done: false, summary, partial: false });
    }
    let repo = parse_slug(&a.repo)?;
    let detail = client.pr_detail(&repo, a.number).await.map_err(failure)?;
    a.check(&detail)?;
    let pr = format!("{}#{}", a.repo, a.number);
    let head = a.head_sha.as_deref().unwrap_or_default();
    let partial = |summary| Ok(WriteReply { done: true, summary, partial: true });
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
        WriteAction::ReplyThread { thread, body } => client.reply_to_thread(thread, body).await,
        WriteAction::ResolveThread { thread, resolved } => client.set_thread_resolved(thread, *resolved).await,
        WriteAction::SubmitReview { verdict, body } => {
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
        WriteAction::Merge { method, title, message, delete_branch } => {
            client
                .merge_with_message(&repo, a.number, *method, head, title.as_deref(), message.as_deref())
                .await
                .map_err(failure)?;
            if *delete_branch && let Err(e) = client.delete_branch(&repo, &detail.summary.head_ref, head).await {
                return partial(format!("Merged {pr}, but could not delete its head branch: {e}."));
            }
            Ok(())
        }
        WriteAction::EnableAutoMerge { method, title, message } => {
            let options =
                AutoMerge { method: *method, title: title.as_deref(), message: message.as_deref(), head_sha: head };
            client.set_auto_merge(&detail.id, Some(options)).await
        }
        WriteAction::DisableAutoMerge => client.set_auto_merge(&detail.id, None).await,
        WriteAction::Enqueue => client.enqueue(&detail.id, head).await,
        WriteAction::UpdateBranch => client.update_branch(&repo, a.number, head).await,
        WriteAction::DeleteBranch => client.delete_branch(&repo, &detail.summary.head_ref, head).await,
        WriteAction::MergeStack { method, base, .. } => {
            let stack = stack_reply(&stack_candidates(client, &repo, a.number).await?, a.number, &detail);
            let live = a.check_stack(&stack)?;
            let steps: Vec<StackStep> = live
                .iter()
                .map(|p| StackStep {
                    number: p.number,
                    expected_head_sha: p.head_sha.clone(),
                    title: mu_github::merge_title(p, *method),
                })
                .collect();
            // `merge_stack` retargets only the ones above the bottom.
            if let Some(bottom) = live.first().filter(|p| p.base_ref != *base) {
                client.update_base(&repo, bottom.number, base).await.map_err(failure)?;
            }
            let outcome = client.merge_stack(&repo, &steps, *method, base).await;
            let Some((stopped, why)) = outcome.failed else {
                return Ok(WriteReply { done: true, summary, partial: false });
            };
            if outcome.merged.is_empty() {
                return Err(format!("Nothing was merged. Stopped at #{stopped}: {why}"));
            }
            let merged = outcome.merged.iter().map(|n| format!("#{n}")).collect::<Vec<_>>().join(", ");
            return partial(format!(
                "Merged {merged}. Stopped at #{stopped}, which may already point at {base}: {why}."
            ));
        }
        WriteAction::Close => client.close(&repo, a.number).await,
        WriteAction::Reopen => client.reopen(&repo, a.number).await,
        WriteAction::MarkReady => client.mark_ready(&repo, a.number).await,
        WriteAction::ConvertToDraft => client.convert_to_draft(&detail.id).await,
        WriteAction::Edit { title, body } => {
            let before = PrEdit::from(&detail);
            let after = PrEdit { title: title.clone(), body: body.clone(), ..before.clone() };
            client.edit_pr(&repo, a.number, &before, &after).await
        }
        WriteAction::EditComment { id, body } => client.update_conversation_comment(&repo, *id, body).await,
        WriteAction::DeleteComment { id } => client.delete_conversation_comment(&repo, *id).await,
        WriteAction::EditPendingComment { id, body } => client.update_pending_comment(id, body).await,
        WriteAction::DeletePendingComment { id } => client.delete_pending_comment(id).await,
        WriteAction::DismissReview { review, message } => {
            client.dismiss_review(&repo, a.number, *review, message).await
        }
        WriteAction::RerunFailedChecks => match client.rerun_failed_runs(&repo, head).await.map_err(failure)? {
            (0, None) => return Err("No failed GitHub Actions run to start again".into()),
            (0, Some(e)) => Err(e),
            (n, Some(e)) => return partial(format!("Started {n} failed run(s) again, then stopped: {e}.")),
            (_, None) => Ok(()),
        },
        WriteAction::SetViewed { path, viewed } => client.set_file_viewed(&detail.id, path, *viewed).await,
    }
    .map_err(failure)?;
    Ok(WriteReply { done: true, summary, partial: false })
}

#[cfg(test)]
mod tests;
