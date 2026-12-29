//! The fixed limits that keep a front end's memory flat however long a session is (DESIGN.md, "Memory discipline").
//! They are constants, not settings: they are not visible behaviour, and a setting would let someone undo the
//! promise without noticing. They are listed in docs/desktop-app.md, and tests override them in code.

use std::time::Duration;

/// How much of the stored conversation an attaching client is sent beyond the turn in progress and the previous
/// turn, in bytes of wire lines: the rest is paged from disk (`history_page`).
pub const CATCHUP_BYTES: usize = 256 * 1024;

/// A page of stored history, in bytes of wire lines.
pub const PAGE_BYTES: usize = 128 * 1024;

/// How many viewport heights of blocks the app keeps above and below what is on screen.
pub const WINDOW_SCREENS: usize = 2;

/// The most raw block text a transcript keeps as closed blocks (the app's window): a safety cap over the window,
/// so a few huge blocks cannot exceed it.
pub const WINDOW_CAP_BYTES: usize = 1024 * 1024;

/// While the user browses older history the window may hold this many times the cap; it is brought back to the cap
/// when the transcript follows its end again.
pub const BROWSING_FACTOR: usize = 4;

/// How many tool outputs the app reads again from the host at once, for rows the reader opened whose output the
/// window had let go of.
pub const BODY_FETCHES: usize = 4;

/// How long a follower stays after its agent shows neither a running turn nor a waiting request.
pub const OBSERVER_LINGER: Duration = Duration::from_secs(60);

/// How much of an ask artifact's document is held and drawn at once, in bytes: the rest is read from the blob on disk
/// as the reader pages (`artifact::read_page`).
pub const ARTIFACT_PAGE_BYTES: usize = 64 * 1024;

/// How much report Markdown is shown before opening its inline reader, and processed per reader row.
pub const PRESENT_PREVIEW_BYTES: usize = 640;
pub const PRESENT_READER_ROW_BYTES: usize = 8 * 1024;

/// The largest document an ask artifact may be, in bytes (checked by the tool, as it stores the file in the blob
/// store). A remote front end is sent it once; it never holds more than a page.
pub use mu_base::artifact::DOC_MAX_BYTES as ARTIFACT_DOC_MAX_BYTES;

/// How long a second launch of the desktop app waits for the running app's answer, and the running app waits for a
/// second launch's request.
pub const HANDOFF_WAIT: Duration = Duration::from_secs(2);

/// The longest request line the running desktop app reads from a second launch, in bytes.
pub const HANDOFF_LINE_BYTES: u64 = 4096;

/// Delay before asking for independent confirmation of a missing agent or connection.
pub const LIST_POLL: Duration = Duration::from_secs(2);
/// Minimum interval between scans of the desktop's visible session history.
pub const RECENT_EVERY: Duration = Duration::from_secs(30);
/// Recent folders held for each host in the desktop app.
pub const MAX_RECENT_PROJECTS: usize = 8;
/// Maximum wait for the local agent watch to return a requested listing.
pub const LIST_WAIT: Duration = Duration::from_secs(15);

/// How often the desktop reads new usage from a running child's session.
pub const CHILD_USAGE_POLL: Duration = Duration::from_secs(1);
/// Maximum tail chunks to read after a child finishes.
pub const CHILD_USAGE_FINAL_READS: usize = 16;
/// How often the focused session's pull requests are refreshed, and how often every other session's that can still
/// change. Merged and closed ones are never polled.
pub const PR_POLL_FOCUSED: Duration = Duration::from_secs(30);
pub const PR_POLL_OTHER: Duration = Duration::from_secs(120);
pub const PR_SEARCH_INTERVAL: Duration = Duration::from_secs(120);
pub const PR_SEARCH_LIMIT: u32 = 30;

/// How often the desktop reads the account limits for its status bar again, and how often it redraws their reset
/// countdowns in between.
pub const QUOTA_REFRESH: Duration = Duration::from_secs(5 * 60);
pub const QUOTA_TICK: Duration = Duration::from_secs(60);
/// GPUI tooltips do not wrap long host diagnostics.
pub const LIMITS_TIP_COLUMNS: usize = 48;

/// How long the PR service waits before it looks for a GitHub token again after finding none (or one GitHub
/// refused), when it is asked for work.
pub const TOKEN_RETRY: Duration = Duration::from_secs(60);

/// The most sessions whose pull requests are watched at once.
pub const PR_WATCHED_MAX: usize = 256;

/// Pending PR notices per watched session.
pub const PR_NOTICE_MAX: usize = 32;

/// The most references (`#12`, a commit) whose state is remembered per process, least recently shown first out.
pub const REF_CACHE: usize = 1024;

/// How long a resolved reference is trusted before it is asked for again (an open PR gets merged).
pub const REF_TTL: Duration = Duration::from_secs(600);

/// How long after a failed lookup a reference is asked for again.
pub const REF_RETRY: Duration = Duration::from_secs(60);

/// The most references asked for in one round, and waiting to be asked for.
pub const REF_BATCH: usize = 60;
pub const REF_QUEUE: usize = 240;

/// The most repositories remembered as places `repo#12` may name.
pub const KNOWN_REPOS_MAX: usize = 64;

/// The largest review patch rendered automatically; larger patches require an explicit action.
pub const PR_DIFF_PREVIEW_LINES: usize = 160;
pub const PR_DIFF_PREVIEW_BYTES: usize = 48 * 1024;

/// Hard local limits even when explicitly loading a large patch. The remainder is available on GitHub.
pub const PR_DIFF_MAX_LINES: usize = 1200;
pub const PR_DIFF_MAX_BYTES: usize = 256 * 1024;

/// Maximum files shown in a PR diff scope (GitHub may independently cap its response).
pub const PR_DIFF_FILES: usize = 400;

pub const UPDATE_INTERVAL: Duration = Duration::from_secs(24 * 3600);
