//! Encrypted credential state (`mu_common::sealed`): what a client asks of an agent to unlock it, set
//! its state key up, or change its recipients. The data key crosses only as base64 inside these calls;
//! no reply carries it or a private key. The attach stream is plain JSON lines, so the data key is as
//! private as the pipe that carries it (an ssh connection, a kubectl exec): see docs/remote.md.

use mu_common::sealed::Kind;
use serde::{Deserialize, Serialize};

pub const STATE_STATUS: &str = "state_status";
pub const STATE_WRAPPED: &str = "state_wrapped";
pub const STATE_UNLOCK: &str = "state_unlock";
pub const STATE_INIT: &str = "state_init";
pub const STATE_ADD_RECIPIENT: &str = "state_add_recipient";
pub const STATE_REMOVE_RECIPIENT: &str = "state_remove_recipient";

/// `enabled`: encryption is on or asked for. `initialised`: a state key exists. `locked`: it exists and
/// nothing has unlocked it. A client sets one up when `enabled && !initialised`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateStatus {
    pub enabled: bool,
    pub initialised: bool,
    pub locked: bool,
    pub kind: Option<Kind>,
}

impl StateStatus {
    pub fn needs_init(&self) -> bool {
        self.enabled && !self.initialised
    }
}

#[derive(Serialize, Deserialize)]
pub struct UnlockArgs {
    pub dk: String,
}

#[derive(Serialize, Deserialize)]
pub struct InitArgs {
    pub recipients: Vec<String>,
}

#[derive(Serialize, Deserialize)]
pub struct AddArgs {
    pub recipient: String,
}

#[derive(Serialize, Deserialize)]
pub struct RemoveArgs {
    pub fingerprint: String,
}

/// A recipient of the state key: its public key and fingerprint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recipient {
    pub key: String,
    pub fingerprint: String,
}
