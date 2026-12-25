//! The pure transition function. `Coordinator` and the store persist what it returns.

use mu_base::lifecycle::*;

/// The work an owner is running: from an accepted input or wake until it settles or is interrupted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Work {
    pub id: WorkId,
    pub finish: Option<(Sequence, PendingFinish)>,
    /// An explicit user action or trusted workflow allows the agent to archive after this work.
    pub granted: bool,
}

/// Live state of a session, kept by its holder only: a crash loses it and commits nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Live {
    pub work: Option<Work>,
    pub waiting: Option<RequestId>,
    pub sequence: Sequence,
}

impl Live {
    fn next(&mut self) -> Sequence {
        self.sequence.0 += 1;
        self.sequence
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct State {
    pub record: Record,
    pub live: Live,
}

/// Why work stopped without succeeding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interruption {
    NoReply,
    Failed,
    Stopped,
    Truncated,
    Lost,
}

/// What `agent_archive` did; the tool reports it, never "archived".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Staged {
    Offer,
    Archive,
    /// The user already asked to archive; their request stands.
    UserRequestPending,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentRefusal {
    NoWork,
    /// `archive` needs a grant; the agent may `offer` instead.
    NotAuthorized,
}

impl State {
    pub fn new(record: Record) -> Self {
        Self { record, live: Live::default() }
    }

    fn set(&mut self, membership: Membership) {
        self.record = Record { revision: Revision(self.record.revision.0 + 1), membership };
    }

    fn file(&mut self, by: Actor, reply: Option<ReplyId>, now: i64) {
        self.set(Membership::Archived { origin: ArchiveOrigin::Filed { at: now, by }, reply });
    }

    /// Retires every `WorkToken` made for the current work, so that a retried or late request cannot
    /// act on it: the live sequence becomes part of the work's id.
    fn restamp(&mut self) {
        let sequence = self.live.next();
        if let Some(work) = &mut self.live.work {
            let base = work.id.0.split('#').next().unwrap_or_default();
            work.id = WorkId(format!("{base}#{}", sequence.0));
        }
    }

    fn offered(&self) -> Option<&ReplyId> {
        match &self.record.membership {
            Membership::Active { offer } => offer.as_ref(),
            Membership::Archived { .. } => None,
        }
    }

    fn quiet(&self) -> Result<(), Refusal> {
        match (&self.live.waiting, &self.live.work) {
            (Some(_), _) => Err(Refusal::NeedsInput),
            (None, Some(_)) => Err(Refusal::Busy),
            (None, None) => Ok(()),
        }
    }

    fn matching_work(&mut self, runtime: &RuntimeId, token: &WorkToken) -> Result<&mut Work, Refusal> {
        if self.live.waiting.is_some() {
            return Err(Refusal::NeedsInput);
        }
        if token.runtime != *runtime || token.revision != self.record.revision {
            return Err(Refusal::Changed);
        }
        self.live.work.as_mut().filter(|w| w.id == token.work).ok_or(Refusal::Changed)
    }

    /// Applies a client's request. `runtime` is `None` when nothing holds the session, which leaves
    /// no work for a live request to match.
    pub fn request(&self, runtime: Option<&RuntimeId>, request: &Request, now: i64) -> Result<State, Refusal> {
        let mut next = self.clone();
        match request {
            Request::ArchiveNow { revision } => {
                if *revision != self.record.revision || self.record.is_archived() {
                    return Err(Refusal::Changed);
                }
                self.quiet()?;
                next.file(Actor::User, self.offered().cloned(), now);
            }
            Request::ArchiveAfter { work } => {
                if self.record.is_archived() {
                    return Err(Refusal::Changed);
                }
                let sequence = next.live.next();
                let current = next.matching_work(runtime.ok_or(Refusal::Changed)?, work)?;
                current.finish = Some((sequence, PendingFinish::UserArchive));
            }
            Request::CancelArchive { pending } => {
                let current = next.matching_work(runtime.ok_or(Refusal::Changed)?, &pending.work)?;
                if current.finish.is_none_or(|(sequence, _)| sequence != pending.sequence) {
                    return Err(Refusal::Changed);
                }
                current.finish = None;
                current.granted = false;
                next.restamp();
            }
            Request::Accept { offer } | Request::Dismiss { offer } => {
                if offer.revision != self.record.revision || self.offered() != Some(&offer.reply) {
                    return Err(Refusal::Changed);
                }
                if matches!(request, Request::Accept { .. }) {
                    self.quiet()?;
                    next.file(Actor::User, Some(offer.reply.clone()), now);
                } else {
                    next.set(Membership::Active { offer: None });
                }
            }
            Request::Unarchive { archive } => {
                if archive.0 != self.record.revision || !self.record.is_archived() {
                    return Err(Refusal::Changed);
                }
                next.set(Membership::Active { offer: None });
            }
        }
        Ok(next)
    }

    /// A user message, retry, edit or rewind was accepted: the session is Active and every older
    /// token, intent and grant is stale.
    pub fn accepted(&self, work: WorkId) -> State {
        let mut next = self.clone();
        next.set(Membership::Active { offer: None });
        next.live.work = Some(Work { id: work, finish: None, granted: false });
        next
    }

    /// Background work that acts or asks for attention. Archived sessions resurface; a user's pending
    /// request survives progress of work that is already running.
    pub fn woken(&self, work: WorkId) -> State {
        let mut next = self.clone();
        if next.record.is_archived() || next.offered().is_some() {
            next.set(Membership::Active { offer: None });
        }
        next.live.work.get_or_insert(Work { id: work, finish: None, granted: false });
        next
    }

    /// The conversation changed under the record (rewind): Active, no offer, no work.
    pub fn revised(&self) -> State {
        let mut next = self.clone();
        next.set(Membership::Active { offer: None });
        next.live.work = None;
        next.live.waiting = None;
        next
    }

    pub fn waiting(&self, request: RequestId) -> State {
        let mut next = self.clone();
        next.live.waiting = Some(request);
        if let Some(work) = &mut next.live.work {
            work.finish = None;
            work.granted = false;
        }
        next.restamp();
        next
    }

    pub fn answered(&self) -> State {
        let mut next = self.clone();
        next.live.waiting = None;
        next
    }

    pub fn interrupted(&self, _why: Interruption) -> State {
        let mut next = self.clone();
        next.live.work = None;
        next.live.waiting = None;
        next
    }

    pub fn granted(&self) -> Result<State, AgentRefusal> {
        let mut next = self.clone();
        next.live.work.as_mut().ok_or(AgentRefusal::NoWork)?.granted = true;
        Ok(next)
    }

    pub fn agent(&self, action: AgentAction) -> Result<(State, Staged), AgentRefusal> {
        let mut next = self.clone();
        let sequence = next.live.next();
        let work = next.live.work.as_mut().ok_or(AgentRefusal::NoWork)?;
        if action == AgentAction::Archive && !work.granted {
            return Err(AgentRefusal::NotAuthorized);
        }
        if matches!(work.finish, Some((_, PendingFinish::UserArchive))) {
            return Ok((self.clone(), Staged::UserRequestPending));
        }
        let (finish, staged) = match action {
            AgentAction::Offer => (PendingFinish::AgentOffer, Staged::Offer),
            AgentAction::Archive => (PendingFinish::AgentArchive, Staged::Archive),
        };
        work.finish = Some((sequence, finish));
        Ok((next, staged))
    }

    /// Another substantive tool call: the agent's declaration that it was done no longer holds.
    pub fn tool_called(&self) -> State {
        let mut next = self.clone();
        if let Some(work) = &mut next.live.work
            && !matches!(work.finish, Some((_, PendingFinish::UserArchive)))
        {
            work.finish = None;
        }
        next
    }

    /// The work finished successfully with the stored reply `reply`.
    pub fn settled(&self, work: &WorkId, reply: &ReplyId, now: i64) -> State {
        let mut next = self.clone();
        let Some(current) = self.live.work.as_ref().filter(|w| w.id == *work && self.live.waiting.is_none()) else {
            return next;
        };
        next.live.work = None;
        match current.finish {
            Some((_, PendingFinish::UserArchive)) => next.file(Actor::User, Some(reply.clone()), now),
            Some((_, PendingFinish::AgentArchive)) if current.granted => {
                next.file(Actor::Agent, Some(reply.clone()), now)
            }
            Some((_, PendingFinish::AgentOffer)) if !next.record.is_archived() => {
                next.set(Membership::Active { offer: Some(reply.clone()) })
            }
            _ => {}
        }
        next
    }
}

/// Who holds a session, as far as a reader can tell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Holder {
    Dormant,
    /// The holder publishes lifecycle state.
    Live(Published),
    /// The holder predates lifecycle state.
    Legacy {
        running: bool,
        waiting: bool,
    },
    /// Locked with no readable owner record.
    Unknown,
}

/// The one place membership and execution combine. A busy or waiting holder wins over an archive
/// label, so a request is never hidden.
pub fn project(record: &Record, holder: &Holder) -> (Group, Observation) {
    let quiet_group = if record.is_archived() { Group::Archived } else { Group::Idle };
    let quiet = |holder: Quiet| match &record.membership {
        Membership::Active { offer } => RowState::Idle {
            revision: record.revision,
            holder,
            offer: offer.clone().map(|reply| OfferToken { revision: record.revision, reply }),
        },
        Membership::Archived { .. } => RowState::Archived { holder, archive: ArchiveToken(record.revision) },
    };
    let row = match holder {
        Holder::Dormant => quiet(Quiet::Dormant),
        Holder::Live(p) => {
            if let Some(request) = &p.waiting {
                RowState::NeedsYou { runtime: p.runtime.clone(), request: request.clone() }
            } else if let Some(work) = &p.work {
                let work = WorkToken { revision: record.revision, runtime: p.runtime.clone(), work: work.clone() };
                let pending =
                    p.pending.map(|(sequence, finish)| (PendingToken { work: work.clone(), sequence }, finish));
                RowState::Working { work, pending }
            } else {
                quiet(Quiet::Warm(p.runtime.clone()))
            }
        }
        Holder::Legacy { running, waiting } => {
            let group = if *waiting {
                Group::NeedsYou
            } else if *running {
                Group::Working
            } else {
                quiet_group
            };
            return (group, Observation::Unavailable { reason: Refusal::Unsupported });
        }
        Holder::Unknown => return (quiet_group, Observation::Unavailable { reason: Refusal::Unavailable }),
    };
    (row.group(), Observation::Current { row })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rt() -> RuntimeId {
        "rt".into()
    }

    fn working() -> State {
        State::new(Record::active()).accepted("w1".into())
    }

    fn token(s: &State) -> WorkToken {
        WorkToken { revision: s.record.revision, runtime: rt(), work: s.live.work.as_ref().unwrap().id.clone() }
    }

    /// Settles whatever work is current.
    fn settle(s: &State) -> State {
        let work = s.live.work.as_ref().map_or_else(|| "w1".into(), |w| w.id.clone());
        s.settled(&work, &"r1".into(), 7)
    }

    fn after(s: &State) -> State {
        s.request(Some(&rt()), &Request::ArchiveAfter { work: token(s) }, 1).unwrap()
    }

    fn filed_by(s: &State) -> Option<Actor> {
        match s.record.membership {
            Membership::Archived { origin: ArchiveOrigin::Filed { by, .. }, .. } => Some(by),
            _ => None,
        }
    }

    #[test]
    fn idle_archive_is_immediate_and_refused_when_stale_busy_or_waiting() {
        let idle = State::new(Record::active());
        let req = Request::ArchiveNow { revision: idle.record.revision };
        let done = idle.request(None, &req, 1).unwrap();
        assert_eq!(filed_by(&done), Some(Actor::User));
        assert_eq!(done.request(None, &req, 2), Err(Refusal::Changed));
        let busy = working();
        let now = Request::ArchiveNow { revision: busy.record.revision };
        assert_eq!(busy.request(Some(&rt()), &now, 1), Err(Refusal::Busy));
        assert_eq!(busy.waiting("q".into()).request(Some(&rt()), &now, 1), Err(Refusal::NeedsInput));
    }

    #[test]
    fn deferred_archive_commits_only_on_success() {
        let pending = after(&working());
        assert!(!pending.record.is_archived());
        assert_eq!(filed_by(&settle(&pending)), Some(Actor::User));
        for why in [Interruption::Failed, Interruption::Stopped, Interruption::Truncated, Interruption::Lost] {
            let stopped = pending.interrupted(why);
            assert!(!settle(&stopped).record.is_archived());
            assert_eq!(stopped.live.work, None);
        }
        let waited = pending.waiting("q".into()).answered();
        assert!(!settle(&waited).record.is_archived(), "a later success cannot revive it");
        assert!(!settle(&pending.accepted("w1".into())).record.is_archived(), "new input cancels");
        assert!(settle(&pending.tool_called()).record.is_archived(), "progress keeps a user's request");
        assert!(settle(&pending.woken("w2".into())).record.is_archived());
        assert_eq!(pending.settled(&"other".into(), &"r".into(), 1), pending);
    }

    #[test]
    fn a_late_cancel_never_cancels_a_second_request() {
        let pending = after(&working());
        let (first, _) = pending.live.work.as_ref().unwrap().finish.unwrap();
        let cancel = Request::CancelArchive { pending: PendingToken { work: token(&pending), sequence: first } };
        let cancelled = pending.request(Some(&rt()), &cancel, 1).unwrap();
        assert!(!settle(&cancelled).record.is_archived());
        let again = after(&cancelled);
        assert_eq!(again.request(Some(&rt()), &cancel, 1), Err(Refusal::Changed));
        assert_eq!(again.request(Some(&"other".into()), &cancel, 1), Err(Refusal::Changed));
    }

    #[test]
    fn a_retried_archive_request_cannot_restage_what_was_cancelled_or_interrupted_by_a_question() {
        let s = working();
        let ask = Request::ArchiveAfter { work: token(&s) };
        let asked = s.request(Some(&rt()), &ask, 1).unwrap();
        let (sequence, _) = asked.live.work.as_ref().unwrap().finish.unwrap();
        let cancel = Request::CancelArchive { pending: PendingToken { work: token(&asked), sequence } };
        let cancelled = asked.request(Some(&rt()), &cancel, 1).unwrap();
        assert_eq!(cancelled.request(Some(&rt()), &ask, 1), Err(Refusal::Changed));
        assert!(filed_by(&settle(&after(&cancelled))).is_some(), "a new request still works");

        let answered = s.waiting("q".into()).answered();
        assert_eq!(answered.request(Some(&rt()), &ask, 1), Err(Refusal::Changed));
        assert!(filed_by(&settle(&after(&answered))).is_some());
    }

    #[test]
    fn queued_input_leaves_an_open_question_waiting() {
        let queued = working().waiting("q".into()).accepted("w2".into());
        let now = Request::ArchiveNow { revision: queued.record.revision };
        assert_eq!(queued.request(Some(&rt()), &now, 1), Err(Refusal::NeedsInput));
        assert_eq!(settle(&queued).live.work, queued.live.work);
    }

    #[test]
    fn agent_archive_needs_a_grant_and_never_replaces_the_user() {
        let s = working();
        assert_eq!(s.agent(AgentAction::Archive), Err(AgentRefusal::NotAuthorized));
        let granted = s.granted().unwrap();
        let (staged, what) = granted.agent(AgentAction::Archive).unwrap();
        assert_eq!(what, Staged::Archive);
        assert_eq!(filed_by(&settle(&staged)), Some(Actor::Agent));
        assert!(!settle(&staged.tool_called()).record.is_archived());
        assert_eq!(after(&granted).agent(AgentAction::Offer).unwrap().1, Staged::UserRequestPending);
        let asked = after(&granted);
        let (seq, _) = asked.live.work.as_ref().unwrap().finish.unwrap();
        let cancel = Request::CancelArchive { pending: PendingToken { work: token(&asked), sequence: seq } };
        let cancelled = asked.request(Some(&rt()), &cancel, 1).unwrap();
        assert_eq!(cancelled.agent(AgentAction::Archive), Err(AgentRefusal::NotAuthorized));
    }

    #[test]
    fn offers_are_accepted_dismissed_and_invalidated() {
        let offered = settle(&working().agent(AgentAction::Offer).unwrap().0);
        let offer = OfferToken { revision: offered.record.revision, reply: "r1".into() };
        let accept = Request::Accept { offer: offer.clone() };
        assert_eq!(filed_by(&offered.request(None, &accept, 1).unwrap()), Some(Actor::User));
        let kept = offered.request(None, &Request::Dismiss { offer }, 1).unwrap();
        assert!(!kept.record.is_archived());
        assert_eq!(kept.request(None, &accept, 1), Err(Refusal::Changed));
        assert_eq!(offered.accepted("w2".into()).request(None, &accept, 1), Err(Refusal::Changed));
    }

    #[test]
    fn unarchive_restores_without_work_and_input_or_wake_resurfaces() {
        let archived = State::new(Record::imported());
        let undo = Request::Unarchive { archive: ArchiveToken(archived.record.revision) };
        let back = archived.request(None, &undo, 1).unwrap();
        assert!(!back.record.is_archived() && back.live.work.is_none());
        assert_eq!(back.request(None, &undo, 1), Err(Refusal::Changed));
        assert!(!archived.accepted("w".into()).record.is_archived());
        assert!(!archived.woken("w".into()).record.is_archived());
    }

    #[test]
    fn projection_never_hides_a_request_behind_an_archive() {
        let published = |work: Option<&str>, waiting: Option<&str>| {
            Holder::Live(Published {
                session: "s".into(),
                runtime: rt(),
                revision: Revision::default(),
                work: work.map(Into::into),
                pending: None,
                waiting: waiting.map(Into::into),
            })
        };
        let record = Record::imported();
        assert_eq!(project(&record, &Holder::Dormant).0, Group::Archived);
        assert_eq!(project(&record, &published(None, None)).0, Group::Archived);
        assert_eq!(project(&record, &published(Some("w"), None)).0, Group::Working);
        assert_eq!(project(&record, &published(Some("w"), Some("q"))).0, Group::NeedsYou);
        let legacy = project(&record, &Holder::Legacy { running: false, waiting: true });
        assert_eq!(legacy, (Group::NeedsYou, Observation::Unavailable { reason: Refusal::Unsupported }));
        assert_eq!(project(&Record::active(), &Holder::Dormant).0, Group::Idle);
    }
}
