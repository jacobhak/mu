use mu_front::host::agent_message::{Message, validate};

use crate::{MobileClient, MobileError, failed, live_host::AttachedCall};

#[uniffi::export]
impl MobileClient {
    pub fn send_agent_message(&self, recipient: String, text: String) -> Result<String, MobileError> {
        let message = Message { recipient, text };
        validate(&message, &self.snapshot().session_id).map_err(failed)?;
        let args = serde_json::to_value(message).map_err(failed)?;
        self.attached_call(|reply| AttachedCall::MessageAgent { args, reply })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Snapshot, lifecycle::observer_call, ssh::attach_command};
    use std::time::Duration;

    fn until(client: &MobileClient, ready: impl Fn(&Snapshot) -> bool) -> Snapshot {
        let mut view = client.state.lock().unwrap().session.as_ref().unwrap().view.clone();
        client.runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(8), view.wait_for(ready)).await.unwrap().unwrap().clone()
        })
    }

    #[test]
    fn sample_message_reaches_only_the_selected_agent_without_leaving_the_sender() {
        let root = MobileClient::sample_workspace().unwrap();
        let sender = root.session_client().unwrap();
        let recipient = root.session_client().unwrap();
        sender.attach("release-docs".into(), false).unwrap();
        recipient.attach("history-audit".into(), false).unwrap();
        let before = until(&sender, |s| s.ready && s.control);
        until(&recipient, |s| s.ready && s.control);
        let host = root.host().unwrap();
        let command = attach_command(&host.profile, "release-docs").unwrap();
        let send = mu_front::host::agent_message::SEND;
        let error = root
            .runtime
            .block_on(observer_call(
                &host,
                &command,
                send,
                serde_json::json!({
                    "recipient": "history-audit", "text": "not from an observer"
                }),
            ))
            .unwrap_err();
        assert!(error.to_string().contains("controlling"));
        let message = "The release checklist is ready for your audit.";
        assert!(sender.send_agent_message("release-docs".into(), message.into()).is_err());
        assert!(sender.send_agent_message("/some/file.jsonl".into(), message.into()).is_err());
        assert!(sender.send_agent_message("history".into(), message.into()).is_err());
        assert_eq!(
            sender.send_agent_message("history-audit".into(), message.into()).unwrap(),
            "Delivered to the sample agent"
        );
        let after = until(&recipient, |s| s.rows.iter().any(|r| r.text.contains(message)));
        assert!(!after.rows.iter().any(|r| r.text.contains("not from an observer")));
        assert_eq!(sender.snapshot().session_id, before.session_id);
        assert_eq!(sender.snapshot().rows, before.rows);
    }
}
