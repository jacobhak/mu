//! Tells the agent whether the user is at this session, for push notifications: it is told when the tile gains
//! or loses the user's focus and when the user acts in it, never on a timer or on what the agent does.

use super::*;

/// A pulse inside this span of the last one is not sent again.
pub(crate) const PULSE_EVERY: Duration = Duration::from_secs(1);

/// What the agent was last told, and when.
#[derive(Default)]
pub(super) struct Presence {
    told: Option<(bool, Instant)>,
}

impl Presence {
    /// What to send for `present`, if anything: a change is always sent, a repeat of "present" only after
    /// [`PULSE_EVERY`], and "absent" only after "present".
    pub(super) fn due(&self, present: bool, now: Instant) -> Option<bool> {
        match (self.told, present) {
            (Some((true, at)), true) => (now.saturating_duration_since(at) >= PULSE_EVERY).then_some(true),
            (Some((true, _)), false) => Some(false),
            (_, true) => Some(true),
            (_, false) => None,
        }
    }

    pub(super) fn told(&mut self, present: bool, now: Instant) {
        self.told = Some((present, now));
    }

    /// A new connection knows nothing of what the last one was told.
    pub(super) fn forget(&mut self) {
        self.told = None;
    }
}

impl SessionView {
    /// The user is at this tile: its window is active, it shows the session and it has the focus.
    fn user_here(&self) -> bool {
        self.window_active && self.visible && self.tile_focus
    }

    /// Sends the presence the tile's state calls for: on a change of focus, window activation or connection.
    pub(super) fn sync_presence(&mut self) {
        let here = self.user_here();
        self.tell_presence(here);
    }

    /// The user acted in the window while this tile has the focus.
    pub fn pulse_presence(&mut self) {
        if self.user_here() {
            self.tell_presence(true);
        }
    }

    /// A refused send is not shown: the next change tries again.
    fn tell_presence(&mut self, present: bool) {
        let now = Instant::now();
        let Some(send) = self.presence.due(present, now) else { return };
        if self.draft.is_none() && !self.ended && self.session.as_ref().is_some_and(|s| s.send(Command::Presence(send)))
        {
            self.presence.told(send, now);
        }
    }
}
