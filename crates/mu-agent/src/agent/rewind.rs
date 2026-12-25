//! `/rewind` and `/fork`: going back to before an earlier prompt or to just after an earlier reply,
//! and branching into a copy of the session.
use super::session::Reopen;
use super::*;
use mu_base::events::RewindPoint;
use mu_session::session::{fork, format};

/// A prompt the model has not answered yet.
pub(super) struct Unanswered {
    /// Its session entry.
    pub(super) id: String,
    pub(super) input: UserInput,
    /// The length of `turn_msgs` before it.
    pub(super) hook_mark: usize,
    pub(super) since: usize,
    pub(super) tail: mu_session::session::file::Tail,
    pub(super) owner: Option<u64>,
}

/// What the user typed in `m`, or `None` for a message mu sent itself (a plan, a reminder).
fn prompt_of(m: &Message) -> Option<UserInput> {
    let Message::User { content, synthetic: false, command, .. } = m else { return None };
    let text = text_of(content);
    if text.starts_with("<system-reminder>") {
        return None;
    }
    let images = content.iter().filter_map(|b| if let Block::Image(i) = b { Some(i.clone()) } else { None }).collect();
    Some(UserInput { text, images, command: command.clone(), ..Default::default() })
}

/// The text of an assistant message that ends a turn (no tool calls, no error), or `None`.
fn closing_reply(m: &Message) -> Option<String> {
    let Message::Assistant { content, error_message: None, .. } = m else { return None };
    if !tool_calls(m).is_empty() || is_dismissal(m) {
        return None;
    }
    let text = text_of(content);
    (!text.trim().is_empty()).then_some(text)
}

impl Agent {
    /// The prompts and closing replies of the loaded conversation, oldest first. Those a
    /// compaction summarized away are not loaded, so they are not offered. The last message is not
    /// offered as a reply: rewinding to it changes nothing.
    pub(super) fn list_rewind(&self, origin: Option<u64>) {
        let last = self.messages.len().saturating_sub(1);
        let points = self
            .messages
            .entries()
            .iter()
            .enumerate()
            .filter_map(|(i, e)| {
                let id = e.id.clone()?;
                match prompt_of(&e.msg) {
                    Some(p) => Some(RewindPoint { id, text: p.text, reply: false }),
                    None if i < last => closing_reply(&e.msg).map(|text| RewindPoint { id, text, reply: true }),
                    None => None,
                }
            })
            .collect();
        self.emit(AgentEvent::RewindPoints(points).to_origin(origin));
    }

    /// Rewinds to entry `id`: for a prompt, the session continues from just before it, the way a
    /// reload would find it, and the prompt returns to the composer; for a reply, from just after.
    pub(super) async fn rewind(&mut self, id: &str, origin: Option<u64>) {
        let Some(m) = self.messages.position_of_id(id).map(|i| &self.messages[i]) else {
            return self.error("that point is not in the conversation any more");
        };
        let draft = prompt_of(m);
        let reply = closing_reply(m);
        if draft.is_none() && reply.is_none() {
            return self.error("that point is not in the conversation any more");
        }
        let Some(session) = self.session.as_mut() else { return self.error("no session yet") };
        let path = session.path.clone();
        let rewound = if draft.is_some() { session.rewind_before(id) } else { session.rewind_after(id) };
        if let Err(e) = rewound {
            return self.error(e.to_string());
        }
        if !self.reopen(&path, Reopen::Rewind).await {
            return;
        }
        if let Err(e) = self.lifecycle.revise() {
            self.error(format!("cannot save the session state: {e}"));
        }
        self.emit(AgentEvent::Rewound);
        if let Some(draft) = draft {
            let first = draft.text.lines().next().unwrap_or_default();
            self.notice(format!("── rewound to before: {}", mu_base::text::truncate_text(first, 80)));
            self.emit(AgentEvent::QueuePopped(draft).to_origin(origin));
        } else if let Some(reply) = reply {
            let first = reply.lines().find(|l| !l.trim().is_empty()).unwrap_or_default().trim();
            self.notice(format!("── rewound to after: {}", mu_base::text::truncate_text(first, 80)));
        }
    }

    /// `/handoff --local`: a new session in the same directory, with a brief of this one put in the
    /// composer for review. Nothing is sent and no provider is asked.
    pub(super) async fn handoff(&mut self, origin: Option<u64>) {
        let Some(from) = self.session.as_ref().map(|s| s.path.clone()) else {
            return self.error("nothing to hand off yet");
        };
        let brief = match mu_session::session::handoff::brief(&from) {
            Ok(Some(brief)) => brief,
            Ok(None) => return self.error("no recorded task to hand off"),
            Err(e) => return self.error(format!("handoff failed: {e:#}")),
        };
        let notice = format!("── new session: review the handoff brief before sending. Original: {}", from.display());
        self.new_conversation(false, notice).await;
        self.emit(AgentEvent::QueuePopped(brief.into()).to_origin(origin));
    }

    /// After a `Command::Withdraw` cancelled a pass the model had not answered: takes its prompt out
    /// of the conversation and the session. Returns it with who asked.
    pub(super) async fn withdraw(&mut self) -> Option<(UserInput, Option<u64>)> {
        let origin = self.ports.inbox.borrow_mut().withdraw.take()?;
        let asked = self.unanswered.take().filter(|p| !self.produced.get() && p.owner == origin)?;
        let at = self.messages.position_of_id(&asked.id)?;
        // Anything but the cancelled reply after it (a delivered steer) keeps it.
        if !self.messages.entries()[at + 1..].iter().all(|e| matches!(e.msg, Message::Assistant { .. })) {
            return None;
        }
        // A CLI runtime has seen the prompt: it restarts from the checkpoint before it.
        let runtime = self.claude.is_some() || self.antigravity.is_some() || self.codex.is_some();
        self.shutdown_claude().await;
        self.shutdown_antigravity().await;
        self.shutdown_codex().await;
        let session = self.session.as_mut()?;
        let path = session.path.clone();
        if let Err(e) = session.discard_tail(asked.tail) {
            self.error(e.to_string());
            return None;
        }
        if runtime {
            match format::load(&path) {
                Ok(l) => {
                    self.claude_checkpoint = l.claude_runtime.and_then(|v| serde_json::from_value(v).ok());
                    self.antigravity_checkpoint = l.antigravity_runtime.and_then(|v| serde_json::from_value(v).ok());
                    self.codex_checkpoint = l.codex_runtime.and_then(|v| serde_json::from_value(v).ok());
                }
                Err(e) => self.error(e.to_string()),
            }
        }
        self.messages.truncate(at);
        self.user_turn = self.user_turn.saturating_sub(1);
        self.compaction.since = asked.since;
        self.turn_msgs.truncate(asked.hook_mark);
        if let Err(e) = self.lifecycle.revise() {
            self.error(format!("cannot save the session state: {e}"));
        }
        self.emit(AgentEvent::Withdrawn);
        Some((asked.input, origin))
    }

    /// Continues in a copy of this session; the original stays as it is, to `/resume` later.
    pub(super) async fn fork(&mut self) {
        let Some(from) = self.session.as_ref().map(|s| s.path.clone()).filter(|_| !self.messages.is_empty()) else {
            return self.error("nothing to fork yet");
        };
        match fork::fork(&from, &self.cwd) {
            Ok(to) => {
                if self.reopen(&to, Reopen::Fork).await {
                    self.notice(format!("the original stays at {}", from.display()));
                }
            }
            Err(e) => self.error(format!("fork failed: {e:#}")),
        }
    }
}
