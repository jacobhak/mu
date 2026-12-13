//! `[autocompact]` timing: where a session stands relative to the compaction its newest reply
//! schedules. The state is derived afresh on every check, from the reply's timestamp, the clock and
//! whether a compaction already ran for that reply, so no caller can act on a stale snapshot.

use std::time::Duration;

/// How late an idle compaction may still start. Timers measure monotonic time, which stands still
/// while the machine sleeps; a deadline seen later than this was missed, and compacting then would
/// re-read a context whose cache may be gone.
pub(super) const LATE_LIMIT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Idle {
    /// Nothing scheduled: off, nothing to compact, or a context of at most `min_tokens`.
    Off,
    /// The compaction for the reply at `anchor` runs once `wait` has passed.
    Waiting { anchor: i64, wait: Duration },
    /// The compaction for the reply at `anchor` runs now.
    Due { anchor: i64 },
    /// The compaction for the newest reply already ran (or failed); the next reply schedules another.
    Done,
    /// The deadline passed unseen by more than `LATE_LIMIT`; the next reply schedules another.
    Missed,
}

impl Idle {
    /// How long until the compaction runs: zero when due, `None` when nothing is scheduled.
    pub(super) fn wait(self) -> Option<Duration> {
        match self {
            Idle::Waiting { wait, .. } => Some(wait),
            Idle::Due { .. } => Some(Duration::ZERO),
            Idle::Off | Idle::Done | Idle::Missed => None,
        }
    }
}

/// The state for a reply at `anchor` (ms since the epoch) that has not been compacted for yet, at
/// wall-clock `now`.
pub(super) fn timing(anchor: i64, after_idle: Duration, now: i64) -> Idle {
    let ms = |d: Duration| i64::try_from(d.as_millis()).unwrap_or(i64::MAX);
    let deadline = anchor.saturating_add(ms(after_idle));
    if now < deadline {
        let wait = Duration::from_millis(u64::try_from(deadline - now).unwrap_or(0));
        Idle::Waiting { anchor, wait }
    } else if now <= deadline.saturating_add(ms(LATE_LIMIT)) {
        Idle::Due { anchor }
    } else {
        Idle::Missed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_until_the_idle_time_then_is_due_and_then_missed() {
        let after = Duration::from_secs(240);
        let t = 1_000_000;
        assert_eq!(timing(t, after, t), Idle::Waiting { anchor: t, wait: after });
        assert_eq!(timing(t, after, t + 100_000), Idle::Waiting { anchor: t, wait: Duration::from_secs(140) });
        assert_eq!(timing(t, after, t + 240_000), Idle::Due { anchor: t });
        assert_eq!(timing(t, after, t + 240_000 + 60_000), Idle::Due { anchor: t }, "late but within the limit");
        assert_eq!(timing(t, after, t + 240_000 + 60_001), Idle::Missed, "e.g. the machine slept");
        assert_eq!(timing(t, after, t + 46 * 60_000), Idle::Missed, "a 46 minute tool wait");
    }

    #[test]
    fn only_a_scheduled_compaction_has_a_wait() {
        assert_eq!(Idle::Due { anchor: 1 }.wait(), Some(Duration::ZERO));
        assert_eq!(Idle::Waiting { anchor: 1, wait: Duration::from_secs(3) }.wait(), Some(Duration::from_secs(3)));
        for s in [Idle::Off, Idle::Done, Idle::Missed] {
            assert_eq!(s.wait(), None, "{s:?}");
        }
    }
}
