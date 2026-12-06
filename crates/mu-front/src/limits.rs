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

/// How often `mu agent list` is polled.
pub const LIST_POLL: Duration = Duration::from_secs(2);
