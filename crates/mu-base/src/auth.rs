//! Credential types the client shows: the outcome of checking a key.

use serde::{Deserialize, Serialize};

/// The outcome of asking a provider whether a key works.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub enum Check {
    Valid,
    /// 401/403: the provider refused the key.
    Rejected(String),
    /// Anything else (no network, a 5xx): the key is neither confirmed nor refuted.
    Unreachable(String),
    /// The service has no free way to validate a key; the entry resolved and nothing was sent.
    Unchecked,
}
