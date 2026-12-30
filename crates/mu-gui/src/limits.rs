//! Fixed limits specific to the desktop app.

use std::time::Duration;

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

/// How often the desktop reads the account limits for its status bar again, and how often it redraws their reset
/// countdowns in between.
pub const QUOTA_REFRESH: Duration = Duration::from_secs(5 * 60);
pub const QUOTA_TICK: Duration = Duration::from_secs(60);
/// GPUI tooltips do not wrap long host diagnostics.
pub const LIMITS_TIP_COLUMNS: usize = 48;

pub const UPDATE_INTERVAL: Duration = Duration::from_secs(24 * 3600);
