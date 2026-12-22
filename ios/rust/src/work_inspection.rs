//! The attached parent is the authority for which child can be inspected.

use std::time::Duration;

use mu_front::host::work_inspection::{ChildRole, ChildTranscript};
use tokio::sync::oneshot;

use crate::{MobileClient, MobileError, failed, wire};

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct SubagentTranscript {
    pub available: bool,
    pub truncated: bool,
    pub rows: Vec<SubagentTranscriptLine>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct SubagentTranscriptLine {
    pub role: SubagentTranscriptRole,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum SubagentTranscriptRole {
    User,
    Assistant,
    Tool,
}

#[uniffi::export]
impl MobileClient {
    /// A bounded view of a child of the attached parent, for either a controller or an observer.
    pub fn subagent_transcript(&self, name: String, started_ms: i64) -> Result<SubagentTranscript, MobileError> {
        let (reply, result) = oneshot::channel();
        self.control_session(wire::Action::ChildTranscript { name, started_ms, reply })?;
        let answer = self
            .runtime
            .block_on(async { tokio::time::timeout(Duration::from_secs(20), result).await })
            .map_err(|_| failed("Child transcript read timed out"))?
            .map_err(|_| failed("The session disconnected while reading the child transcript"))?
            .map_err(failed)?;
        let ChildTranscript { available, truncated, rows } =
            serde_json::from_value(answer).map_err(|_| failed("Unexpected child transcript reply"))?;
        let rows = rows
            .into_iter()
            .map(|line| SubagentTranscriptLine {
                role: match line.role {
                    ChildRole::User => SubagentTranscriptRole::User,
                    ChildRole::Assistant => SubagentTranscriptRole::Assistant,
                    ChildRole::Tool => SubagentTranscriptRole::Tool,
                },
                text: line.text,
            })
            .collect();
        Ok(SubagentTranscript { available, truncated, rows })
    }
}
