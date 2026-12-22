//! What a live mu process announces about its open session (the owner record's data).

use std::path::{Path, PathBuf};

/// Session id from a file named `<timestamp>_<id>.jsonl`.
pub fn id_of(path: &Path) -> String {
    let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    name.rsplit_once('_').map_or(name.clone(), |(_, id)| id.to_string())
}

/// A connection an agent serves: its host name and when it attached (unix seconds). `observer` marks a
/// connection that only watches; the owner record's `clients` lists every connection.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ClientInfo {
    pub host: String,
    pub since: i64,
    /// The client's handshake id, stable across reconnects; absent when it was not reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub observer: bool,
}

/// A live mu process with a session open, from its owner record.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LiveSession {
    pub path: PathBuf,
    pub pid: u32,
    pub print_run: bool,
    pub inbox: bool,
    pub started: String,
    /// `tui`, `print`, `subagent` or `acp`; a record from an older mu is guessed from its flags.
    pub kind: Option<String>,
    pub agent: Option<String>,
    pub cwd: Option<PathBuf>,
    /// The session that spawned this one.
    pub parent: Option<PathBuf>,
    /// SIGUSR1 cancels the current turn (an interactive mu that said so).
    pub abort: bool,
    /// An agent has a question or approval that waits for a client.
    pub waiting: bool,
    /// The agent's state encryption is on and still locked.
    #[serde(default)]
    pub locked: bool,
    /// First interactive connection, for readers that predate `clients`.
    pub client: Option<ClientInfo>,
    /// All interactive and observing connections.
    #[serde(default)]
    pub clients: Vec<ClientInfo>,
    /// The agent has an active turn or unfinished background jobs.
    #[serde(default)]
    pub running: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn client_identity_is_optional_in_existing_records() {
        let old = json!({"host": "laptop", "since": 12});
        let mut info: ClientInfo = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(info.client_id, None);
        assert_eq!(serde_json::to_value(&info).unwrap(), old);

        let id = "aec079de-bbeb-44a7-a5c9-222302358bea";
        info.client_id = Some(id.into());
        let encoded = serde_json::to_value(&info).unwrap();
        assert_eq!(encoded["client_id"], id);
        assert_eq!(serde_json::from_value::<ClientInfo>(encoded).unwrap(), info);
    }
}
