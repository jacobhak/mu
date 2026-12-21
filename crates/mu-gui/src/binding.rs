//! Reconciles a tile's connection phase with agent listings. Polls requested before the phase was first
//! observed do not count. Acting requires `MISSES` consecutive reports of the same contradiction.
use crate::workspace::SavedSession;
use std::time::Instant;

/// The agent a session tile shows.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// An agent of this machine, by its id.
    Local { id: String },
    /// An agent of a remote: the remote's name, the id its source gave, and how to attach to it again.
    Remote { host: String, id: String, saved: SavedSession },
}

impl Target {
    /// The remote agent the list row `row` (`host/id`) names, attached by `saved`.
    /// The id is a file stem; the host label can itself contain slashes.
    pub fn remote(row: &str, saved: SavedSession) -> Self {
        let (host, id) = row.rsplit_once('/').unwrap_or(("", row));
        Self::Remote { host: host.to_string(), id: id.to_string(), saved }
    }

    /// The key of the agent's row in the list: a local agent's id, a remote one's `host/id`.
    pub fn row_key(&self) -> String {
        match self {
            Target::Local { id } => id.clone(),
            Target::Remote { host, id, .. } => format!("{host}/{id}"),
        }
    }

    pub fn local_id(&self) -> Option<&str> {
        match self {
            Target::Local { id } => Some(id),
            Target::Remote { .. } => None,
        }
    }

    /// How to attach to a remote agent again.
    pub fn saved(&self) -> Option<&SavedSession> {
        match self {
            Target::Local { .. } => None,
            Target::Remote { saved, .. } => Some(saved),
        }
    }
}

/// A session tile's connection to its agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// No agent: the tile waits for its first message.
    Draft,
    /// An agent is being started (or restarted) for the tile.
    Starting,
    /// The tile is connecting, or reading the agent's history.
    Attaching,
    /// Connected and caught up.
    Live,
    /// The link dropped; the tile retries it.
    Reconnecting,
    /// The link ended; the agent may run on.
    Detached,
    /// The agent reported an exit, the link failed, or reconciliation marked it absent.
    Exited,
    /// No connection could be made: a failed start, or no wire in common.
    Failed,
}

impl Phase {
    /// Whether to use the tile's turn state alongside the latest listing.
    pub fn connected(self) -> bool {
        matches!(self, Phase::Attaching | Phase::Live)
    }
}

/// What one poll found of a tile's agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seen {
    /// Listed. `ours` matches the tile's client ID; `None` means the poll cannot rule it in or out.
    Listed { ours: Option<bool> },
    /// A complete listing for the agent's host omitted it.
    Absent,
    /// The poll could not tell: the host did not answer, or the tile has no agent to look for.
    /// Breaks a streak of contradictory polls without counting as a contradiction.
    Unknown,
}

/// What the window does about a tile after a poll.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Keep,
    /// The agent is listed but the tile's client ID is missing from its connections.
    Reconnect,
    /// A complete listing omitted the agent repeatedly; stop retrying.
    Gone,
}

/// How many polls in a row must contradict a tile before it acts: one may have been read while the agent's record
/// was being written.
pub const MISSES: u8 = 2;

/// A tile's agent, and what the polls have said of it since the tile entered its phase.
#[derive(Clone, Debug, PartialEq)]
pub struct Binding {
    pub target: Target,
    /// The phase the last observation found, and since when (as first observed).
    phase: Option<(Phase, Instant)>,
    /// Count a missing agent or connection only once per reconciliation, even if it emits several deltas.
    last_miss: Option<Instant>,
    /// Polls in a row that did not list the agent.
    absent: u8,
    /// Polls in a row that listed the agent without a connection of this machine, while the tile was live.
    orphaned: u8,
}

impl Binding {
    pub fn new(target: Target) -> Self {
        Self { target, phase: None, last_miss: None, absent: 0, orphaned: 0 }
    }

    /// Folds in a poll that was asked at `asked`, while the tile is in `phase` (observed at `now`).
    pub fn observe(&mut self, phase: Phase, seen: Seen, asked: Instant, now: Instant) -> Act {
        if self.phase.is_none_or(|(p, _)| p != phase) {
            self.phase = Some((phase, now));
            self.absent = 0;
            self.orphaned = 0;
        }
        let since = self.phase.map_or(now, |(_, t)| t);
        if asked < since {
            return Act::Keep;
        }
        if matches!(seen, Seen::Absent | Seen::Listed { ours: Some(false) }) {
            if self.last_miss.is_some_and(|last| asked <= last) {
                return Act::Keep;
            }
            self.last_miss = Some(asked);
        }
        match (phase, seen) {
            (Phase::Draft | Phase::Starting | Phase::Failed | Phase::Exited, _) => Act::Keep,
            (_, Seen::Absent) => {
                self.orphaned = 0;
                self.absent = self.absent.saturating_add(1);
                if self.absent >= MISSES { Act::Gone } else { Act::Keep }
            }
            (Phase::Live, Seen::Listed { ours: Some(false) }) => {
                self.absent = 0;
                self.orphaned = self.orphaned.saturating_add(1);
                if self.orphaned >= MISSES {
                    self.orphaned = 0;
                    Act::Reconnect
                } else {
                    Act::Keep
                }
            }
            (_, Seen::Listed { .. } | Seen::Unknown) => {
                self.absent = 0;
                self.orphaned = 0;
                Act::Keep
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn local() -> Binding {
        Binding::new(Target::Local { id: "a".into() })
    }

    /// Polls `seen` `n` times, one second apart, each asked after the tile entered `phase`; the last act.
    fn polls(b: &mut Binding, phase: Phase, seen: Seen, n: u32, t0: Instant) -> Act {
        let mut act = Act::Keep;
        for i in 0..n {
            let at = t0 + Duration::from_secs(u64::from(i) + 1);
            act = b.observe(phase, seen, at, at);
        }
        act
    }

    #[test]
    fn a_live_tile_whose_agent_is_not_listed_twice_is_gone_and_once_is_not() {
        let t0 = Instant::now();
        let mut b = local();
        b.observe(Phase::Live, Seen::Listed { ours: Some(true) }, t0, t0);
        assert_eq!(polls(&mut b, Phase::Live, Seen::Absent, 1, t0), Act::Keep, "one poll may be mid-write");
        assert_eq!(polls(&mut b, Phase::Live, Seen::Absent, 1, t0 + Duration::from_secs(5)), Act::Gone);
    }

    #[test]
    fn unrelated_deltas_cannot_confirm_a_missing_agent() {
        let t0 = Instant::now();
        let mut b = local();
        for i in 0..5 {
            assert_eq!(b.observe(Phase::Live, Seen::Absent, t0, t0 + Duration::from_secs(i)), Act::Keep);
        }
        let next = t0 + Duration::from_secs(5);
        assert_eq!(b.observe(Phase::Live, Seen::Absent, next, next), Act::Gone);
    }

    #[test]
    fn a_listing_between_two_misses_starts_the_count_again() {
        let t0 = Instant::now();
        let mut b = local();
        b.observe(Phase::Live, Seen::Listed { ours: Some(true) }, t0, t0);
        assert_eq!(polls(&mut b, Phase::Live, Seen::Absent, 1, t0), Act::Keep);
        assert_eq!(
            polls(&mut b, Phase::Live, Seen::Listed { ours: Some(true) }, 1, t0 + Duration::from_secs(2)),
            Act::Keep
        );
        assert_eq!(polls(&mut b, Phase::Live, Seen::Absent, 1, t0 + Duration::from_secs(3)), Act::Keep);
    }

    #[test]
    fn an_unknown_poll_breaks_the_absent_and_missing_connection_streaks() {
        let t0 = Instant::now();
        for (contradiction, act) in [(Seen::Absent, Act::Gone), (Seen::Listed { ours: Some(false) }, Act::Reconnect)] {
            let mut b = local();
            b.observe(Phase::Live, Seen::Listed { ours: Some(true) }, t0, t0);
            for (i, seen) in [contradiction, Seen::Unknown, contradiction].into_iter().enumerate() {
                let t = t0 + Duration::from_secs(i as u64 + 1);
                assert_eq!(b.observe(Phase::Live, seen, t, t), Act::Keep, "poll {}: {seen:?}", i + 1);
            }
            let t = t0 + Duration::from_secs(4);
            assert_eq!(b.observe(Phase::Live, contradiction, t, t), act);
        }
    }

    #[test]
    fn detached_and_reconnecting_tiles_learn_their_agent_is_gone_too() {
        for phase in [Phase::Detached, Phase::Reconnecting, Phase::Attaching] {
            let t0 = Instant::now();
            let mut b = local();
            b.observe(phase, Seen::Unknown, t0, t0);
            assert_eq!(polls(&mut b, phase, Seen::Absent, MISSES.into(), t0), Act::Gone, "{phase:?}");
        }
    }

    #[test]
    fn tiles_with_no_agent_to_look_for_are_left_alone() {
        for phase in [Phase::Draft, Phase::Starting, Phase::Failed, Phase::Exited] {
            let t0 = Instant::now();
            let mut b = local();
            b.observe(phase, Seen::Unknown, t0, t0);
            assert_eq!(polls(&mut b, phase, Seen::Absent, 5, t0), Act::Keep, "{phase:?}");
        }
    }

    #[test]
    fn a_live_tile_missing_from_its_agents_clients_reconnects_once_per_count() {
        let t0 = Instant::now();
        let mut b = local();
        b.observe(Phase::Live, Seen::Unknown, t0, t0);
        let orphan = Seen::Listed { ours: Some(false) };
        assert_eq!(polls(&mut b, Phase::Live, orphan, 1, t0), Act::Keep);
        assert_eq!(polls(&mut b, Phase::Live, orphan, 1, t0 + Duration::from_secs(2)), Act::Reconnect);
        assert_eq!(polls(&mut b, Phase::Live, orphan, 1, t0 + Duration::from_secs(3)), Act::Keep, "counted again");
    }

    #[test]
    fn a_list_that_does_not_say_who_is_connected_never_reconnects() {
        let t0 = Instant::now();
        let mut b = local();
        b.observe(Phase::Live, Seen::Unknown, t0, t0);
        assert_eq!(polls(&mut b, Phase::Live, Seen::Listed { ours: None }, 10, t0), Act::Keep);
    }

    #[test]
    fn only_a_live_tile_reconnects_for_a_missing_connection() {
        let orphan = Seen::Listed { ours: Some(false) };
        for phase in [Phase::Attaching, Phase::Reconnecting, Phase::Detached] {
            let t0 = Instant::now();
            let mut b = local();
            b.observe(phase, Seen::Unknown, t0, t0);
            assert_eq!(polls(&mut b, phase, orphan, 5, t0), Act::Keep, "{phase:?}");
        }
    }

    #[test]
    fn a_poll_asked_before_the_phase_began_is_not_evidence() {
        let t0 = Instant::now();
        let mut b = local();
        let entered = t0 + Duration::from_secs(10);
        b.observe(Phase::Live, Seen::Unknown, entered, entered);
        for i in 0..5 {
            assert_eq!(b.observe(Phase::Live, Seen::Absent, t0 + Duration::from_secs(i), entered), Act::Keep);
        }
    }

    #[test]
    fn a_change_of_phase_starts_the_count_again() {
        let t0 = Instant::now();
        let mut b = local();
        b.observe(Phase::Live, Seen::Unknown, t0, t0);
        assert_eq!(polls(&mut b, Phase::Live, Seen::Absent, 1, t0), Act::Keep);
        let later = t0 + Duration::from_secs(5);
        b.observe(Phase::Reconnecting, Seen::Unknown, later, later);
        assert_eq!(polls(&mut b, Phase::Reconnecting, Seen::Absent, 1, later), Act::Keep);
        assert_eq!(polls(&mut b, Phase::Reconnecting, Seen::Absent, 1, later + Duration::from_secs(1)), Act::Gone);
    }

    #[test]
    fn a_remote_target_reads_its_host_and_id_from_the_row_key() {
        let saved = SavedSession { file: "remote/dev-vm/abc.jsonl".into(), cwd: "/w".into(), attach: None };
        for host in ["dev-vm", "/usr/local/bin/agent-source"] {
            let row = format!("{host}/abc");
            let t = Target::remote(&row, saved.clone());
            assert_eq!(t.row_key(), row);
            assert!(matches!(&t, Target::Remote { host: actual, id, .. } if actual == host && id == "abc"));
            assert_eq!(t.local_id(), None);
        }
    }
}
