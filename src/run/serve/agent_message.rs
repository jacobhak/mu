use std::path::Path;

use mu_front::host::agent_message::{Message, validate};
use mu_session::session::{inbox, list::id_of, owner};
use serde_json::Value;

pub(super) fn send(sender: &Path, cwd: &Path, args: Value) -> Result<Value, String> {
    let message: Message = serde_json::from_value(args).map_err(|_| "Expected a recipient and message")?;
    let sender = id_of(sender);
    validate(&message, &sender)?;
    if !mu_base::secrets::redact(&message.text, cwd).hits.is_empty() {
        return Err("Remove the secret from the message before sending it".into());
    }
    let target = owner::live_sessions_without_header_parents()
        .into_iter()
        .find(|row| matches!(row.kind.as_deref(), Some("agent" | "tui")) && id_of(&row.path) == message.recipient)
        .ok_or("That agent is no longer running on this host")?;
    inbox::send(&target.path, Some(&format!("iOS {sender}")), &message.text, Path::new(".")).map(Value::String)
}
