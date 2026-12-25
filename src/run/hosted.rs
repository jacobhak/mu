//! The hosting terminal uses the same request IDs and first-answer arbitration as socket clients.

use mu_base::events::AgentEvent;
use mu_base::wire::{AgentLine, ClientAdapter, Incoming, WireCommand, from_line};
use tokio::sync::mpsc::UnboundedSender;

pub(super) struct Terminal {
    ui: UnboundedSender<AgentEvent>,
    adapter: ClientAdapter,
}

impl Terminal {
    pub fn new(ui: UnboundedSender<AgentEvent>, replies: UnboundedSender<WireCommand>) -> Self {
        Self { ui, adapter: ClientAdapter::new(replies) }
    }

    /// Only shared requests need to round-trip through the wire adapter. The local terminal keeps its PTY.
    pub fn forward(&self, event: AgentEvent) -> Option<AgentEvent> {
        let copy = match event {
            AgentEvent::Ask { .. }
            | AgentEvent::Approve { .. }
            | AgentEvent::Review { .. }
            | AgentEvent::WebSetup { .. } => return Some(event),
            AgentEvent::To { .. } | AgentEvent::Rewound => return Some(event),
            // The terminal looks its row up; the server pushes it to the others.
            AgentEvent::Lifecycle => {
                let _ = self.ui.send(AgentEvent::Lifecycle);
                return Some(event);
            }
            AgentEvent::PtyOpen { .. }
            | AgentEvent::QueuePopped(_)
            | AgentEvent::QueuedDropped(_)
            | AgentEvent::RewindPoints(_) => None,
            _ => serde_json::to_value(&event).ok().and_then(|v| serde_json::from_value(v).ok()),
        };
        let _ = self.ui.send(event);
        copy
    }

    pub fn deliver(&self, line: &str) {
        if let Ok(AgentLine::Event(event)) = from_line(line)
            && let Incoming::Event(event) = self.adapter.incoming(event)
        {
            let _ = self.ui.send(event);
        }
    }
}
