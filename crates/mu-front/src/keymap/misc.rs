//! Binds for wizards and desktop panels and views.

use super::Bind;

binds! {
    /// Give up on the running wizard or sign-in.
    WIZARD_CANCEL = "wizard", "cancel", ["esc"];
    /// The desktop app's floating panel: close it.
    FLOAT_CLOSE = "float", "close", ["esc"];
    /// The desktop app's floating panel: promote it into a tile.
    FLOAT_OPEN_IN_TILE = "float", "open_in_tile", ["o"];
    /// The desktop app's read-only views (review, plan, files, output): close the tile.
    VIEW_CLOSE = "view", "close", ["q"];
    /// The desktop app's memory view: save the file.
    MEMORY_SAVE = "memory", "save", ["macos:super+s", "ctrl+s"];
    /// The desktop app's tab name being typed: keep it.
    RENAME_KEEP = "rename", "keep", ["enter"];
    /// The desktop app's tab name being typed: revert it.
    RENAME_CANCEL = "rename", "cancel", ["esc"];

    PR_MERGE = "pr", "merge", ["m"];
    PR_MERGE_OPTIONS = "pr", "merge_options", ["."];
    PR_METHOD_SQUASH = "pr", "method_squash", ["1"];
    PR_METHOD_MERGE = "pr", "method_merge", ["2"];
    PR_METHOD_REBASE = "pr", "method_rebase", ["3"];
    PR_COMMIT_TITLE = "pr", "commit_title", ["t"];
    PR_COMMIT_MESSAGE = "pr", "commit_message", ["T"];
    PR_AUTO_MERGE = "pr", "auto_merge", ["A"];
    PR_DELETE_AFTER = "pr", "delete_after", ["D"];
    PR_DELETE_BRANCH = "pr", "delete_branch", ["d"];
    PR_UPDATE_BRANCH = "pr", "update_branch", ["u"];
    PR_REOPEN = "pr", "reopen", ["O"];
    PR_DRAFT = "pr", "draft", ["v"];
    PR_EDIT = "pr", "edit", ["e"];
    PR_MERGE_STACK = "pr", "merge_stack", ["M"];
    PR_CLOSE = "pr", "close", ["x"];
    PR_READY = "pr", "ready", ["alt+r"];
    PR_RERUN = "pr", "rerun", ["alt+shift+r"];
    PR_SEND = "pr", "send", ["a"];
    PR_OPEN = "pr", "open", ["o"];
    PR_REFRESH = "pr", "refresh", ["g"];
    PR_COPY_URL = "pr", "copy_url", ["y"];
    PR_REBASE_STACK = "pr", "rebase_stack", ["B"];
    PR_ACTIVATE = "pr", "activate", ["enter"];
    PR_BACK = "pr", "back", ["backspace"];
    PR_LIST_UP = "pull_requests", "up", ["up", "k"];
    PR_LIST_DOWN = "pull_requests", "down", ["down", "j"];
    PR_LIST_NEXT = "pull_requests", "next", ["tab", "shift+tab"];
    PR_LIST_REVIEW = "pull_requests", "review_requested", ["1"];
    PR_LIST_MINE = "pull_requests", "my_prs", ["2"];
    PR_LIST_SEARCH = "pull_requests", "search", ["3"];
    PR_LIST_FILTER = "pull_requests", "filter", ["/"];
    PR_LIST_FILES = "pull_requests", "files", ["f"];
    PR_LIST_OPEN = "pull_requests", "open", ["enter"];
    PR_LIST_BROWSER = "pull_requests", "browser", ["o"];
    PR_LIST_REFRESH = "pull_requests", "refresh", ["g"];
    PR_TOGGLE_PASSING = "pr", "toggle_passing", ["space"];
    PR_FILES = "pr", "files", ["f"];
    PR_CHECK_LOG = "pr", "check_log", ["l"];
    PR_CONVERSATION = "pr", "conversation", ["C"];
    PR_EDIT_COMMENT = "pr", "edit_comment", ["E"];
    PR_DELETE_COMMENT = "pr", "delete_comment", ["alt+d"];
    PR_REPLY = "pr", "reply", ["r"];
    PR_RESOLVE = "pr", "resolve", ["R"];
    PR_SEND_REVIEW = "pr", "send_review", ["F"];
    PR_DISMISS_REVIEW = "pr", "dismiss_review", ["X"];
    PR_WRITE_REVIEW_TEXT = "pr_write", "post", ["macos:super+enter", "ctrl+enter"];
    PR_CANCEL_REVIEW_TEXT = "pr_write", "cancel", ["esc"];

    PR_DIFF_UP = "pr_diff", "up", ["up", "k"];
    PR_DIFF_DOWN = "pr_diff", "down", ["down", "j"];
    PR_DIFF_FOCUS = "pr_diff", "focus", ["tab", "shift+tab"];
    PR_DIFF_SELECT = "pr_diff", "select", ["enter"];
    PR_DIFF_VIEWED = "pr_diff", "viewed", ["v"];
    PR_DIFF_SCOPE = "pr_diff", "scope", ["s"];
    PR_DIFF_PREV_COMMIT = "pr_diff", "prev_commit", ["["];
    PR_DIFF_NEXT_COMMIT = "pr_diff", "next_commit", ["]"];
    PR_DIFF_NEXT_THREAD = "pr_diff", "next_thread", ["n"];
    PR_DIFF_PREV_THREAD = "pr_diff", "prev_thread", ["p"];
    PR_DIFF_FOLD = "pr_diff", "fold", ["space"];
    PR_DIFF_OPEN = "pr_diff", "open", ["o"];
    PR_DIFF_CLOSE = "pr_diff", "close", ["q", "esc"];
    PR_DIFF_COMMENT = "pr_diff", "comment", ["c"];
    PR_DIFF_RANGE = "pr_diff", "range", ["V"];
    PR_DIFF_RANGE_UP = "pr_diff", "range_up", ["shift+up"];
    PR_DIFF_RANGE_DOWN = "pr_diff", "range_down", ["shift+down"];
    PR_DIFF_REPLY = "pr_diff", "reply", ["r"];
    PR_DIFF_RESOLVE = "pr_diff", "resolve", ["R"];
    PR_DIFF_REVIEW = "pr_diff", "review", ["S"];
    PR_DIFF_DISCARD = "pr_diff", "discard", ["D"];
    PR_DIFF_DELETE_COMMENT = "pr_diff", "delete_comment", ["d"];
    PR_DIFF_EDIT_COMMENT = "pr_diff", "edit_comment", ["e"];
    PR_DIFF_FILE_COMMENT = "pr_diff", "file_comment", ["F"];
    PR_DIFF_FILTER = "pr_diff", "filter", ["/"];
    PR_DIFF_FIND = "pr_diff", "find", ["macos:super+f", "ctrl+f"];
    PR_DIFF_SPLIT = "pr_diff", "split", ["x"];
    PR_DIFF_WHITESPACE = "pr_diff", "whitespace", ["W"];
    PR_DIFF_COPY = "pr_diff", "copy", ["y"];
    PR_DIFF_PREV_FILE = "pr_diff", "prev_file", ["{"];
    PR_DIFF_NEXT_FILE = "pr_diff", "next_file", ["}"];
    PR_DIFF_APPROVE = "pr_diff_write", "approve", ["ctrl+1"];
    PR_DIFF_REQUEST_CHANGES = "pr_diff_write", "request_changes", ["ctrl+2"];
    PR_DIFF_REVIEW_COMMENT = "pr_diff_write", "review_comment", ["ctrl+3"];
    PR_DIFF_WRITE = "pr_diff_write", "post", ["macos:super+enter", "ctrl+enter"];
    PR_DIFF_CANCEL_WRITE = "pr_diff_write", "cancel", ["esc"];
}

/// The actions shared by the PR panel's Files command and the diff tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    PrFiles,
    PrDiffUp,
    PrDiffDown,
    PrDiffFocus,
    PrDiffSelect,
    PrDiffViewed,
    PrDiffScope,
    PrDiffPrevCommit,
    PrDiffNextCommit,
    PrDiffNextThread,
    PrDiffPrevThread,
    PrDiffFold,
    PrDiffOpen,
    PrDiffClose,
    PrDiffComment,
    PrDiffRange,
    PrDiffRangeUp,
    PrDiffRangeDown,
    PrDiffReply,
    PrDiffResolve,
    PrDiffReview,
    PrDiffDiscard,
    PrDiffDeleteComment,
    PrDiffEditComment,
    PrDiffFileComment,
    PrDiffFilter,
    PrDiffFind,
    PrDiffSplit,
    PrDiffWhitespace,
    PrDiffCopy,
    PrDiffPrevFile,
    PrDiffNextFile,
    PrDiffApprove,
    PrDiffRequestChanges,
    PrDiffReviewComment,
    PrDiffWrite,
    PrDiffCancelWrite,
}

impl Action {
    pub const ALL: &[Self] = &[
        Self::PrFiles,
        Self::PrDiffUp,
        Self::PrDiffDown,
        Self::PrDiffFocus,
        Self::PrDiffSelect,
        Self::PrDiffViewed,
        Self::PrDiffScope,
        Self::PrDiffPrevCommit,
        Self::PrDiffNextCommit,
        Self::PrDiffNextThread,
        Self::PrDiffPrevThread,
        Self::PrDiffFold,
        Self::PrDiffOpen,
        Self::PrDiffClose,
        Self::PrDiffComment,
        Self::PrDiffRange,
        Self::PrDiffRangeUp,
        Self::PrDiffRangeDown,
        Self::PrDiffReply,
        Self::PrDiffResolve,
        Self::PrDiffReview,
        Self::PrDiffDiscard,
        Self::PrDiffDeleteComment,
        Self::PrDiffEditComment,
        Self::PrDiffFileComment,
        Self::PrDiffFilter,
        Self::PrDiffFind,
        Self::PrDiffSplit,
        Self::PrDiffWhitespace,
        Self::PrDiffCopy,
        Self::PrDiffPrevFile,
        Self::PrDiffNextFile,
        Self::PrDiffApprove,
        Self::PrDiffRequestChanges,
        Self::PrDiffReviewComment,
        Self::PrDiffWrite,
        Self::PrDiffCancelWrite,
    ];

    pub const fn bind(self) -> &'static Bind {
        match self {
            Self::PrFiles => &PR_FILES,
            Self::PrDiffUp => &PR_DIFF_UP,
            Self::PrDiffDown => &PR_DIFF_DOWN,
            Self::PrDiffFocus => &PR_DIFF_FOCUS,
            Self::PrDiffSelect => &PR_DIFF_SELECT,
            Self::PrDiffViewed => &PR_DIFF_VIEWED,
            Self::PrDiffScope => &PR_DIFF_SCOPE,
            Self::PrDiffPrevCommit => &PR_DIFF_PREV_COMMIT,
            Self::PrDiffNextCommit => &PR_DIFF_NEXT_COMMIT,
            Self::PrDiffNextThread => &PR_DIFF_NEXT_THREAD,
            Self::PrDiffPrevThread => &PR_DIFF_PREV_THREAD,
            Self::PrDiffFold => &PR_DIFF_FOLD,
            Self::PrDiffOpen => &PR_DIFF_OPEN,
            Self::PrDiffClose => &PR_DIFF_CLOSE,
            Self::PrDiffComment => &PR_DIFF_COMMENT,
            Self::PrDiffRange => &PR_DIFF_RANGE,
            Self::PrDiffRangeUp => &PR_DIFF_RANGE_UP,
            Self::PrDiffRangeDown => &PR_DIFF_RANGE_DOWN,
            Self::PrDiffReply => &PR_DIFF_REPLY,
            Self::PrDiffResolve => &PR_DIFF_RESOLVE,
            Self::PrDiffReview => &PR_DIFF_REVIEW,
            Self::PrDiffDiscard => &PR_DIFF_DISCARD,
            Self::PrDiffDeleteComment => &PR_DIFF_DELETE_COMMENT,
            Self::PrDiffEditComment => &PR_DIFF_EDIT_COMMENT,
            Self::PrDiffFileComment => &PR_DIFF_FILE_COMMENT,
            Self::PrDiffFilter => &PR_DIFF_FILTER,
            Self::PrDiffFind => &PR_DIFF_FIND,
            Self::PrDiffSplit => &PR_DIFF_SPLIT,
            Self::PrDiffWhitespace => &PR_DIFF_WHITESPACE,
            Self::PrDiffCopy => &PR_DIFF_COPY,
            Self::PrDiffPrevFile => &PR_DIFF_PREV_FILE,
            Self::PrDiffNextFile => &PR_DIFF_NEXT_FILE,
            Self::PrDiffApprove => &PR_DIFF_APPROVE,
            Self::PrDiffRequestChanges => &PR_DIFF_REQUEST_CHANGES,
            Self::PrDiffReviewComment => &PR_DIFF_REVIEW_COMMENT,
            Self::PrDiffWrite => &PR_DIFF_WRITE,
            Self::PrDiffCancelWrite => &PR_DIFF_CANCEL_WRITE,
        }
    }

    pub fn from_id(ctx: &str, name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|action| {
            let bind = action.bind();
            (bind.ctx, bind.name) == (ctx, name)
        })
    }
}
