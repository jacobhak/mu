//! Read-only inspection on the parent agent's attached channel, not the standalone host channel.

use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub const CHILD_TRANSCRIPT: &str = "child_transcript";
pub const CHILD_TRANSCRIPT_WIRE: u32 = 46;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChildArgs {
    pub name: String,
    pub started_ms: i64,
}

impl ChildArgs {
    pub fn started_ms(started: SystemTime) -> Option<i64> {
        started.duration_since(UNIX_EPOCH).ok()?.as_millis().try_into().ok()
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ChildTranscript {
    /// A queued or just-started job may not have opened a child session yet.
    pub available: bool,
    pub truncated: bool,
    pub rows: Vec<ChildRow>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ChildRow {
    pub role: ChildRole,
    pub text: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChildRole {
    User,
    Assistant,
    Tool,
}
