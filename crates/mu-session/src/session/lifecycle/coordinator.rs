//! The holder's side. One `Coordinator` per held session, used only from the holder's serialized
//! command loop, so accepting input, client actions and settlement cannot interleave. It is dropped
//! before the session is let go, which is what makes its writes safe.

use super::reducer::{AgentRefusal, Holder, Interruption, Staged, State, project};
use super::store::{Missing, Store, Writer, offer_current};
use crate::session::file::Durable;
use crate::session::owner;
use mu_base::lifecycle::*;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Weak;

/// Proof that input was durably accepted: release it to execution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputReceipt {
    work: WorkId,
    revision: Revision,
}

impl InputReceipt {
    pub fn work(&self) -> &WorkId {
        &self.work
    }

    pub fn revision(&self) -> Revision {
        self.revision
    }
}

/// What would make a finished-looking turn not finished. Every field is stated by the caller.
#[derive(Clone, Copy, Debug)]
pub struct Unfinished {
    /// Anything but a normal final assistant stop: an error, an abort, a truncation.
    pub abnormal_stop: bool,
    pub approval_or_question: bool,
    pub queued_input: bool,
    pub continuation: bool,
    pub jobs: bool,
    pub child_results: bool,
    pub wakes: bool,
}

/// Proof that a work succeeded and its reply is on disk.
pub struct SettledReply {
    work: WorkId,
    durable: Durable,
}

impl SettledReply {
    /// `None` when anything is outstanding: keep the work running, or `interrupted` after a failure.
    pub fn check(work: WorkId, unfinished: Unfinished, durable: Durable) -> Option<Self> {
        let Unfinished { abnormal_stop, approval_or_question, queued_input, continuation, jobs, child_results, wakes } =
            unfinished;
        let open = [abnormal_stop, approval_or_question, queued_input, continuation, jobs, child_results, wakes];
        (!open.contains(&true)).then_some(Self { work, durable })
    }
}

pub struct Coordinator {
    store: Store,
    session: SessionId,
    path: PathBuf,
    runtime: RuntimeId,
    state: State,
    last_operation: Option<OperationId>,
    /// The holder's session lock; nothing changes once it is let go.
    lease: Weak<()>,
}

fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// Records are keyed by id, so only the profile's one transcript of that id may change them: the
/// lock on a copy would not exclude the original's holder.
fn check_only_transcript(store: &Store, session: &SessionId, path: &Path) -> io::Result<()> {
    let refused = |why| io::Error::new(io::ErrorKind::InvalidInput, why);
    let found = store.resolve(session).map_err(|missing| {
        refused(match missing {
            Missing::Ambiguous => "more than one session file has this id",
            Missing::NotFound => "the session file is not in this profile",
        })
    })?;
    let (found, held) = (std::fs::metadata(found)?, std::fs::metadata(path)?);
    if (found.dev(), found.ino()) != (held.dev(), held.ino()) {
        return Err(refused("the session file is a copy of this profile's session"));
    }
    Ok(())
}

impl Coordinator {
    pub fn open(store: Store, writer: &Writer<'_>, path: &Path) -> io::Result<Self> {
        store.initialize()?;
        check_only_transcript(&store, writer.id(), path)?;
        let (record, last_operation) = store.load(path)?;
        let this = Self {
            store,
            session: writer.id().clone(),
            path: path.to_path_buf(),
            runtime: RuntimeId(new_id()),
            state: State::new(record),
            last_operation,
            lease: writer.lease(),
        };
        this.publish();
        Ok(this)
    }

    pub fn session(&self) -> &SessionId {
        &self.session
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn record(&self) -> &Record {
        &self.state.record
    }

    pub fn work(&self) -> Option<&WorkId> {
        self.state.live.work.as_ref().map(|w| &w.id)
    }

    /// Whether the current work was granted self-archive.
    pub fn granted(&self) -> bool {
        self.state.live.work.as_ref().is_some_and(|w| w.granted)
    }

    pub fn published(&self) -> Published {
        let live = &self.state.live;
        Published {
            session: self.session.clone(),
            runtime: self.runtime.clone(),
            revision: self.state.record.revision,
            work: self.work().cloned(),
            pending: live.work.as_ref().and_then(|w| w.finish),
            waiting: live.waiting.clone(),
        }
    }

    pub fn row_state(&self) -> (Group, Observation) {
        project(&self.state.record, &Holder::Live(self.published()))
    }

    /// Other processes read the live state from the owner record.
    fn publish(&self) {
        let published = self.published();
        owner::set_attention(|a| a.lifecycle = Some(published));
    }

    /// Adopts `next` only once its record is on disk, so effects never precede the write.
    fn commit(&mut self, next: State, operation: Option<&OperationId>) -> io::Result<()> {
        if self.lease.strong_count() == 0 {
            return Err(io::Error::other("the session lock was let go"));
        }
        if next.record != self.state.record {
            self.store.write(&Writer::owned(&self.path, self.lease.clone()), &next.record, operation)?;
            self.last_operation = operation.cloned();
        } else if operation.is_some() {
            self.last_operation = operation.cloned();
        }
        self.adopt(next);
        Ok(())
    }

    fn adopt(&mut self, next: State) {
        self.state = next;
        self.publish();
    }

    /// A client's action. A retry of the last applied operation succeeds without applying it again.
    pub fn request(&mut self, operation: &OperationId, request: &Request, now: i64) -> Result<(), Refusal> {
        if self.last_operation.as_ref() == Some(operation) {
            return Ok(());
        }
        if let Request::Accept { offer } = request
            && !offer_current(&self.path, &offer.reply)
        {
            return Err(Refusal::Changed);
        }
        let next = self.state.request(Some(&self.runtime), request, now)?;
        self.commit(next, Some(operation)).map_err(|_| Refusal::Unavailable)
    }

    /// A message or retry. On an error nothing was accepted: keep the draft.
    pub fn accept_input(&mut self) -> io::Result<InputReceipt> {
        let work = WorkId(new_id());
        let next = self.state.accepted(work.clone());
        self.commit(next, None)?;
        Ok(InputReceipt { work, revision: self.state.record.revision })
    }

    /// A rewind or edit of the conversation: older tokens, offers and intent are stale.
    pub fn revise(&mut self) -> io::Result<()> {
        let next = self.state.revised();
        self.commit(next, None)
    }

    /// Background work that is about to act or ask for attention.
    pub fn wake(&mut self) -> io::Result<()> {
        let next = self.state.woken(WorkId(new_id()));
        self.commit(next, None)
    }

    pub fn waiting(&mut self, request: RequestId) {
        self.adopt(self.state.waiting(request));
    }

    pub fn answered(&mut self) {
        self.adopt(self.state.answered());
    }

    pub fn interrupted(&mut self, why: Interruption) {
        self.adopt(self.state.interrupted(why));
    }

    /// From an explicit user action or a trusted workflow the user invoked; never from text.
    pub fn grant(&mut self) -> Result<(), AgentRefusal> {
        let next = self.state.granted()?;
        self.adopt(next);
        Ok(())
    }

    pub fn agent_archive(&mut self, action: AgentAction) -> Result<Staged, AgentRefusal> {
        let (next, staged) = self.state.agent(action)?;
        self.adopt(next);
        Ok(staged)
    }

    /// Any substantive tool call but `archive`.
    pub fn tool_called(&mut self) {
        self.adopt(self.state.tool_called());
    }

    /// On an error the work stays open and visible; report it.
    pub fn settle(&mut self, reply: SettledReply, now: i64) -> io::Result<()> {
        if *reply.durable.session() != self.session {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "the reply is from another session"));
        }
        let next = self.state.settled(&reply.work, reply.durable.reply(), now);
        self.commit(next, None)
    }
}

impl Drop for Coordinator {
    fn drop(&mut self) {
        owner::set_attention(|a| {
            if a.lifecycle.as_ref().is_some_and(|p| p.runtime == self.runtime) {
                a.lifecycle = None;
            }
        });
    }
}
