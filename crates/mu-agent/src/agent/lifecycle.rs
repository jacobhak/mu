//! The agent's side of session lifecycle: one `Coordinator` for the held session, shared between the
//! turn and the command reader of `drive`, which never run at the same instant.

use mu_base::events::{AgentEvent, EventTx, LifecycleCall};
use mu_base::lifecycle::{AgentAction, Published, Refusal, RequestId};
use mu_session::session::file::SessionFile;
use mu_session::session::lifecycle::{
    AgentRefusal, Coordinator, Interruption, SettledReply, Staged, Store, Unfinished,
};
use std::cell::RefCell;
use std::io;
use std::rc::Rc;

/// The request a session holder reports as waiting while its state is locked. Lifecycle actions are refused
/// and every reader sees the session needing attention until the holder reports another request or none.
pub const LOCKED_REQUEST: &str = "state-locked";

#[derive(Default)]
struct Held {
    coordinator: Option<Coordinator>,
    /// A front end a person drives: the only kind that may offer to archive itself.
    interactive: bool,
    /// No session is held, but the tools are listed as if one were.
    preview: bool,
    /// The current turn's input is already recorded.
    admitted: bool,
    events: Option<EventTx>,
    /// Why the held session of an interactive run has no coordinator: nothing may be admitted to it.
    unavailable: Option<String>,
    locked: bool,
}

#[derive(Clone, Default)]
pub(super) struct Lifecycle(Rc<RefCell<Held>>);

fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

impl Lifecycle {
    pub fn new(events: EventTx) -> Self {
        Self(Rc::new(RefCell::new(Held { events: Some(events), ..Default::default() })))
    }

    pub fn set_interactive(&self) {
        self.0.borrow_mut().interactive = true;
    }

    pub fn interactive(&self) -> bool {
        self.0.borrow().interactive
    }

    /// Whether the held session's state could not be opened.
    pub fn unavailable(&self) -> bool {
        self.0.borrow().unavailable.is_some()
    }

    /// Whether input was recorded and the work it started has not been concluded.
    pub fn admitted(&self) -> bool {
        self.0.borrow().admitted
    }

    /// Whether the agent's own `archive` tool may be offered.
    pub fn tool_available(&self) -> bool {
        let held = self.0.borrow();
        held.interactive && (held.coordinator.is_some() || held.preview)
    }

    pub fn preview(&self) {
        self.0.borrow_mut().preview = true;
    }

    /// Takes on a session this process just locked. A print run's session is left out of lists
    /// instead, including when another print run resumes it. An error means membership cannot be
    /// changed until the record is repaired, and an interactive run admits nothing until then.
    pub fn attach(&self, session: &SessionFile, created: bool) -> std::io::Result<()> {
        self.close();
        let Some(writer) = session.writer() else { return Ok(()) };
        let store = Store::new(mu_common::paths::Home::from_env());
        if !self.0.borrow().interactive {
            if created {
                return store.mark_transient(&writer);
            }
            if store.is_transient(&session.path) {
                return Ok(());
            }
        }
        let mut coordinator = match Coordinator::open(store, &writer, &session.path) {
            Ok(c) => c,
            Err(e) => {
                let mut held = self.0.borrow_mut();
                if held.interactive {
                    held.unavailable = Some(e.to_string());
                }
                return Err(e);
            }
        };
        if self.0.borrow().locked {
            coordinator.waiting(RequestId(LOCKED_REQUEST.into()));
        }
        self.0.borrow_mut().coordinator = Some(coordinator);
        self.changed(None);
        Ok(())
    }

    /// Before the session is let go.
    pub fn close(&self) {
        let old = {
            let mut held = self.0.borrow_mut();
            held.unavailable = None;
            held.admitted = false;
            held.coordinator.take()
        };
        if let Some(old) = old {
            let before = old.published();
            drop(old);
            self.changed(Some(before));
        }
    }

    fn changed(&self, before: Option<Published>) {
        let held = self.0.borrow();
        if held.coordinator.as_ref().map(Coordinator::published) != before
            && let Some(events) = &held.events
        {
            let _ = events.send(AgentEvent::Lifecycle);
        }
    }

    fn with<T>(&self, change: impl FnOnce(&mut Coordinator) -> T) -> Option<T> {
        let before = self.0.borrow().coordinator.as_ref().map(Coordinator::published);
        let out = {
            let mut held = self.0.borrow_mut();
            let locked = held.locked;
            held.coordinator.as_mut().map(|c| {
                let out = change(c);
                // New input or an interruption must not hide that the state is still locked.
                if locked && c.published().waiting.is_none() {
                    c.waiting(RequestId(LOCKED_REQUEST.into()));
                }
                out
            })
        };
        self.changed(before);
        out
    }

    /// Records the turn's input, once: the session is Active and older actions are stale.
    pub fn admit(&self) -> std::io::Result<()> {
        if self.0.borrow().admitted {
            return Ok(());
        }
        self.accept()
    }

    /// New input, queued or steered into a running turn included.
    pub fn accept(&self) -> std::io::Result<()> {
        self.check_available()?;
        self.with(|c| c.accept_input().map(|_| ())).unwrap_or(Ok(()))?;
        self.0.borrow_mut().admitted = true;
        Ok(())
    }

    fn check_available(&self) -> io::Result<()> {
        match &self.0.borrow().unavailable {
            Some(why) => Err(io::Error::other(why.clone())),
            None => Ok(()),
        }
    }

    /// Background work that is about to act.
    pub fn wake(&self) -> std::io::Result<()> {
        self.check_available()?;
        self.with(Coordinator::wake).unwrap_or(Ok(()))
    }

    pub fn turn_over(&self) {
        self.0.borrow_mut().admitted = false;
    }

    pub fn revise(&self) -> std::io::Result<()> {
        self.with(Coordinator::revise).unwrap_or(Ok(()))
    }

    pub fn interrupted(&self, why: Interruption) {
        self.with(|c| c.interrupted(why));
    }

    /// What the host says waits for the user, `LOCKED_REQUEST` included.
    pub fn attention(&self, request: Option<String>) {
        self.0.borrow_mut().locked = request.as_deref() == Some(LOCKED_REQUEST);
        self.waiting(request);
    }

    /// A request now waits for the user, or none does.
    pub fn waiting(&self, request: Option<String>) {
        self.with(|c| match request {
            Some(id) => c.waiting(RequestId(id)),
            None => c.answered(),
        });
    }

    pub fn tool_called(&self) {
        self.with(Coordinator::tool_called);
    }

    /// Only for an explicit user action or a trusted workflow the user invoked.
    pub fn grant(&self) -> Result<(), AgentRefusal> {
        self.with(Coordinator::grant).unwrap_or(Err(AgentRefusal::NoWork))
    }

    pub fn agent_archive(&self, action: AgentAction) -> Result<Staged, AgentRefusal> {
        self.with(|c| c.agent_archive(action)).unwrap_or(Err(AgentRefusal::NoWork))
    }

    /// The turn ended successfully with the stored reply `reply`: apply what was asked for it.
    pub fn settle(&self, session: &SessionFile, reply: &str, outstanding: Unfinished) -> Result<(), String> {
        let Some(Some(work)) = self.with(|c| c.work().cloned()) else { return Ok(()) };
        // Nothing can be waiting on a turn that has ended.
        self.waiting(None);
        let durable = session.finalize(reply).map_err(|e| format!("{e:#}"))?;
        let Some(settled) = SettledReply::check(work, outstanding, durable) else { return Ok(()) };
        self.with(|c| c.settle(settled, now())).unwrap_or(Ok(())).map_err(|e| e.to_string())
    }

    /// A client's `session_action` on the held session.
    pub fn apply(&self, call: LifecycleCall) {
        let LifecycleCall { args, reply } = call;
        if self.0.borrow().locked {
            let _ = reply.send(Err(Refusal::NeedsInput));
            return;
        }
        let outcome = self
            .with(|c| {
                if *c.session() != args.session {
                    return Err(Refusal::Changed);
                }
                c.request(&args.operation, &args.request, now())
            })
            .unwrap_or(Err(Refusal::Unavailable));
        let _ = reply.send(outcome);
    }
}
