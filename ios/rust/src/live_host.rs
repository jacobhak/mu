use std::{collections::BTreeMap, time::Duration};

use mu_base::wire::{ClientLine, SNAPSHOT_PAGE};
use mu_front::host::{
    agent_message,
    completion::PLUGINS,
    context::{CONTEXT_CHANGE, CONTEXT_WIRE},
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::{sync::oneshot, time::timeout};

use crate::{MobileClient, MobileError, failed, wire::Action};

type Reply = oneshot::Sender<Result<Value, String>>;

pub(crate) enum AttachedCall {
    Plugins(Reply),
    Readiness {
        args: Value,
        reply: Reply,
    },
    ChangeTrust {
        args: Value,
        reply: Reply,
    },
    MessageAgent {
        args: Value,
        reply: Reply,
    },
    /// A tool output the attachment's snapshot holds back; observers can read it too.
    ToolResult {
        token: String,
        reply: Reply,
    },
}

#[derive(Default)]
pub(crate) struct AttachedRequests(BTreeMap<u64, Reply>);

impl AttachedRequests {
    pub(crate) fn request(
        &mut self,
        request: AttachedCall,
        ready: bool,
        control: bool,
        wire: u32,
        last_id: &mut u64,
    ) -> Option<ClientLine> {
        let (call, args, reply, allowed) = match request {
            AttachedCall::Plugins(reply) => (PLUGINS, Value::Null, reply, Ok(())),
            AttachedCall::Readiness { args, reply } => {
                use mu_front::host::onboarding::{READINESS, WIRE, call_error};
                if wire < WIRE {
                    let _ = reply.send(Ok(Value::Null));
                    return None;
                }
                (READINESS, args, reply, call_error(READINESS, wire, control).map_or(Ok(()), Err))
            }
            AttachedCall::ChangeTrust { args, reply } => (
                CONTEXT_CHANGE,
                args,
                reply,
                if !control {
                    Err("Not in control of a connected session".into())
                } else if wire < CONTEXT_WIRE {
                    Err("Update and restart the host agent to change Context Trust".into())
                } else {
                    Ok(())
                },
            ),
            AttachedCall::MessageAgent { args, reply } => {
                (agent_message::SEND, args, reply, agent_message::authorize(wire, control))
            }
            AttachedCall::ToolResult { token, reply } => (SNAPSHOT_PAGE, json!({ "tool": token }), reply, Ok(())),
        };
        self.0.retain(|_, reply| !reply.is_closed());
        let error = if !ready {
            Some("Not connected to a session".into())
        } else if self.0.len() >= 8 {
            Some("Too many requests are pending".into())
        } else {
            allowed.err()
        };
        if let Some(error) = error {
            let _ = reply.send(Err(error));
            return None;
        }
        if reply.is_closed() {
            return None;
        }
        *last_id += 1;
        let id = *last_id;
        self.0.insert(id, reply);
        Some(ClientLine::Host { id, call: call.into(), args })
    }

    pub(crate) fn take_reply(&mut self, id: u64) -> Option<Reply> {
        self.0.remove(&id)
    }

    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }
}

impl MobileClient {
    pub(crate) fn attached_call<T: DeserializeOwned>(
        &self,
        make: impl FnOnce(Reply) -> AttachedCall,
    ) -> Result<T, MobileError> {
        let (reply, result) = oneshot::channel();
        let request = make(reply);
        let is_message = matches!(request, AttachedCall::MessageAgent { .. });
        if matches!(request, AttachedCall::Plugins(_) | AttachedCall::ToolResult { .. }) {
            self.control_session(Action::AttachedHost(request))?;
        } else {
            self.dispatch(Action::AttachedHost(request), None)?;
        }
        let unavailable = |reason| {
            failed(if is_message {
                "Delivery was not confirmed. Check with the recipient before sending again."
            } else {
                reason
            })
        };
        let answer = self
            .runtime
            .block_on(async { timeout(Duration::from_secs(30), result).await })
            .map_err(|_| unavailable("The agent did not answer the request"))?
            .map_err(|_| unavailable("The session disconnected before answering"))?
            .map_err(failed)?;
        serde_json::from_value(answer).map_err(failed)
    }
}
