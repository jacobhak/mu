//! When to notify the user (ring the terminal, or post an OS notice). A request for the user
//! (`ask`, an approval, plan review) notifies when it comes while no earlier one waits, whoever started
//! the turn: several waiting at once notify once, and one after the earlier ones were answered notifies
//! again. A turn the user typed also notifies when it ends, unless a background command or subagent is
//! still running or it already notified for a prompt. A turn mu started itself (a `mu notify` message, a finished
//! background job or subagent) notifies only for such a prompt, never because it finished; a failure
//! and a finished job are the same. Which kinds go out is the `[notify]` switches; `gate` applies them.
//! Pure state, so it is testable without a terminal.

use mu_base::config::{MuNotify, NotifyKind};

#[derive(Default)]
pub struct WokenBell {
    woken: bool,
    rang: bool,
    failed: bool,
    /// Requests shown and not yet answered.
    open: usize,
}

impl WokenBell {
    /// A turn began: a prompt answered between turns does not silence it.
    pub fn on_turn_start(&mut self) {
        self.rang = false;
        self.open = 0;
    }

    /// The running turn started without user input.
    pub fn on_woken(&mut self) {
        self.woken = true;
        self.rang = false;
        self.open = 0;
    }

    /// The running turn failed on a fatal error; it is reported as `TurnFailed` when it ends.
    pub fn on_turn_failed(&mut self) {
        self.failed = true;
    }

    /// The turn is waiting for the user (`ask`, an approval, plan review). True when it should
    /// notify now: no earlier request is still waiting, whether the user or mu started the turn.
    pub fn on_attention(&mut self) -> bool {
        self.rang = true;
        self.open += 1;
        self.open == 1
    }

    /// A request was answered, here or by another client.
    pub fn on_answered(&mut self) {
        self.open = self.open.saturating_sub(1);
    }

    /// The turn ended. Some kind when it should notify: the user started it, did not abort it, it never
    /// notified for a prompt and nothing runs in the background. The kind is `TurnFailed` after
    /// `on_turn_failed`, else `TurnEnd`; `finished_as` maps it onto the switches.
    pub fn on_turn_end(&mut self, aborted: bool, jobs_running: bool) -> Option<NotifyKind> {
        let failed = std::mem::take(&mut self.failed);
        let ring = !self.woken && !aborted && !jobs_running && !self.rang;
        *self = Self::default();
        ring.then_some(if failed { NotifyKind::TurnFailed } else { NotifyKind::TurnEnd })
    }
}

/// The kind a finished turn is reported as under the switches: a failure is `TurnFailed` only when its
/// switch is on. Otherwise it is an ordinary turn end, so the default settings notify as they always did.
pub fn finished_as(kind: NotifyKind, switches: &MuNotify) -> NotifyKind {
    match kind {
        NotifyKind::TurnFailed if !switches.turn_failed => NotifyKind::TurnEnd,
        kind => kind,
    }
}

/// `kind` when its switch is on and the view is not catching up: what a client is shown while it
/// catches up has already happened, so it does not notify.
pub fn gate(kind: NotifyKind, switches: &MuNotify, catching_up: bool) -> Option<NotifyKind> {
    (!catching_up && switches.wants(kind)).then_some(kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_woken_turn_does_not_ring_at_the_end() {
        let mut b = WokenBell::default();
        b.on_woken();
        assert_eq!(b.on_turn_end(false, false), None);
        assert_eq!(b.on_turn_end(false, false), Some(NotifyKind::TurnEnd), "the next turn is a user turn again");
    }

    #[test]
    fn a_failed_user_turn_ends_as_turn_failed_and_a_woken_one_stays_quiet() {
        let mut b = WokenBell::default();
        b.on_turn_failed();
        assert_eq!(b.on_turn_end(false, false), Some(NotifyKind::TurnFailed));
        assert_eq!(b.on_turn_end(false, false), Some(NotifyKind::TurnEnd), "the failure is reported once, not again");

        let mut b = WokenBell::default();
        b.on_woken();
        b.on_turn_failed();
        assert_eq!(b.on_turn_end(false, false), None);
    }

    #[test]
    fn a_request_rings_unless_an_earlier_one_still_waits() {
        let mut b = WokenBell::default();
        assert!(b.on_attention());
        assert!(!b.on_attention(), "a second request while the first waits");
        b.on_answered();
        assert!(!b.on_attention(), "the second still waits");
        b.on_answered();
        b.on_answered();
        assert!(b.on_attention(), "after both were answered, the next one rings");
        assert_eq!(b.on_turn_end(false, false), None, "a turn that asked does not ring at the end");
    }

    #[test]
    fn every_kind_goes_out_only_when_its_switch_is_on_and_not_while_catching_up() {
        const ALL: [NotifyKind; 5] =
            [NotifyKind::Request, NotifyKind::TurnEnd, NotifyKind::TurnFailed, NotifyKind::JobDone, NotifyKind::Locked];
        let defaults = MuNotify::default();
        assert_eq!(ALL.map(|k| gate(k, &defaults, false).is_some()), [true, true, false, false, false]);
        let all = MuNotify { turn_failed: true, job_done: true, locked: true, ..defaults };
        for k in ALL {
            assert_eq!(gate(k, &all, false), Some(k));
            assert_eq!(gate(k, &all, true), None, "{k:?} while catching up");
        }
    }
}
