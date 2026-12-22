//! Scheduled prompts are agent host calls on the attached connection, not standalone profile calls.

use std::time::Duration;

use mu_front::host::schedule::{Request, Row, Status};
use tokio::sync::oneshot;

use crate::{MobileClient, MobileError, failed, wire::Action};

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ScheduledPromptStatus {
    Scheduled,
    Waiting,
    Paused,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ScheduledPrompt {
    pub id: String,
    pub prompt: String,
    pub delay: String,
    pub remaining: String,
    pub status: ScheduledPromptStatus,
}

impl From<Row> for ScheduledPrompt {
    fn from(row: Row) -> Self {
        let Row { id, prompt, delay, remaining, status } = row;
        let status = match status {
            Status::Scheduled => ScheduledPromptStatus::Scheduled,
            Status::Waiting => ScheduledPromptStatus::Waiting,
            Status::Paused => ScheduledPromptStatus::Paused,
        };
        Self { id, prompt, delay, remaining, status }
    }
}

impl MobileClient {
    fn schedule(&self, request: Request) -> Result<Vec<ScheduledPrompt>, MobileError> {
        let (reply, answer) = oneshot::channel();
        let action = Action::Schedule { request, reply };
        self.control_session(action)?;
        let rows = self
            .runtime
            .block_on(async { tokio::time::timeout(Duration::from_secs(20), answer).await })
            .map_err(|_| failed("The agent did not confirm the schedule request. Refresh before trying again."))?
            .map_err(|_| failed("The connection closed before the agent confirmed the schedule request"))?
            .map_err(failed)?;
        Ok(rows.into_iter().map(ScheduledPrompt::from).collect())
    }
}

#[uniffi::export]
impl MobileClient {
    pub fn scheduled_prompts(&self) -> Result<Vec<ScheduledPrompt>, MobileError> {
        self.schedule(Request::List {})
    }

    pub fn create_scheduled_prompt(&self, delay: String, prompt: String) -> Result<Vec<ScheduledPrompt>, MobileError> {
        self.schedule(Request::Create { delay, prompt })
    }

    pub fn edit_scheduled_prompt(
        &self,
        id: String,
        delay: String,
        prompt: String,
    ) -> Result<Vec<ScheduledPrompt>, MobileError> {
        self.schedule(Request::Edit { id, delay, prompt })
    }

    pub fn set_scheduled_prompt_paused(&self, id: String, paused: bool) -> Result<Vec<ScheduledPrompt>, MobileError> {
        self.schedule(Request::SetPaused { id, paused })
    }

    pub fn remove_scheduled_prompt(&self, id: String) -> Result<Vec<ScheduledPrompt>, MobileError> {
        self.schedule(Request::Remove { id })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_schedule_edits_are_scoped_to_the_active_agent() {
        let root = MobileClient::sample_workspace().unwrap();
        let attach = |id: &str| {
            let session = root.session_client().unwrap();
            session.attach(id.into(), false).unwrap();
            let mut view = session.state.lock().unwrap().session.as_ref().unwrap().view.clone();
            session.runtime.block_on(async {
                drop(
                    tokio::time::timeout(Duration::from_secs(8), view.wait_for(|s| s.ready && s.control))
                        .await
                        .unwrap()
                        .unwrap(),
                );
            });
            session
        };
        let first = attach("release-docs");
        assert!(first.scheduled_prompts().unwrap().is_empty());
        assert!(first.create_scheduled_prompt("tomorrow".into(), "sample only".into()).is_err());
        let records = first.create_scheduled_prompt("20m".into(), "sample only".into()).unwrap();
        let id = records[0].id.clone();
        let second = attach("orders-pagination");
        assert!(second.scheduled_prompts().unwrap().is_empty());
        assert!(second.remove_scheduled_prompt(id.clone()).is_err());
        first.edit_scheduled_prompt(id.clone(), "1h".into(), "edited sample\nsecond line".into()).unwrap();
        let paused = first.set_scheduled_prompt_paused(id.clone(), true).unwrap();
        assert_eq!(
            (paused[0].status, paused[0].prompt.as_str()),
            (ScheduledPromptStatus::Paused, "edited sample\nsecond line")
        );
        let resumed = first.set_scheduled_prompt_paused(id.clone(), false).unwrap();
        assert_eq!(resumed[0].status, ScheduledPromptStatus::Scheduled);
        assert!(first.remove_scheduled_prompt(id).unwrap().is_empty());
    }
}
