//! What a live mu process announces about its open session (the owner record's data).

use std::path::PathBuf;

/// The client an agent serves: its host name and when it attached (unix seconds).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ClientInfo {
    pub host: String,
    pub since: i64,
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
    /// The client an agent serves, when one is attached.
    pub client: Option<ClientInfo>,
}
