//! Custom endpoint types the client needs: the data and validators, without the provider that
//! talks to them.

use serde::{Deserialize, Serialize};

/// The state of a custom endpoint's credential.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeyState {
    NotNeeded,
    Saved,
    /// Stored but not enabled for chat.
    Disabled,
    Missing,
}
