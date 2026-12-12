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

/// How long a follower stays after its agent shows neither a running turn nor a waiting request.
pub const OBSERVER_LINGER: Duration = Duration::from_secs(60);

/// How much of an ask artifact's document is held and drawn at once, in bytes: the rest is read from the blob on disk
/// as the reader pages (`artifact::read_page`).
pub const ARTIFACT_PAGE_BYTES: usize = 64 * 1024;

/// The largest document an ask artifact may be, in bytes (checked by the tool, as it stores the file in the blob
/// store). A remote front end is sent it once; it never holds more than a page.
pub use mu_base::artifact::DOC_MAX_BYTES as ARTIFACT_DOC_MAX_BYTES;

/// How long a second launch of the desktop app waits for the running app's answer, and the running app waits for a
/// second launch's request.
pub const HANDOFF_WAIT: Duration = Duration::from_secs(2);

/// The longest request line the running desktop app reads from a second launch, in bytes.
pub const HANDOFF_LINE_BYTES: u64 = 4096;

/// How often `mu agent list` is polled.
pub const LIST_POLL: Duration = Duration::from_secs(2);

/// How often the desktop reads new usage from a running child's session.
pub const CHILD_USAGE_POLL: Duration = Duration::from_secs(1);
/// Maximum tail chunks to read after a child finishes.
pub const CHILD_USAGE_FINAL_READS: usize = 16;
