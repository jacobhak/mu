//! Mobile branch actions use the host's session entries, not transcript row positions.
use std::collections::BTreeSet;
use std::time::Duration;

use mu_base::events::{Command, RewindPoint};
use tokio::sync::oneshot;
use tokio::time::timeout;

use crate::wire::Action;
use crate::{MobileClient, MobileError, failed};

const WAIT: Duration = Duration::from_secs(30);
const CHANGED: &str = "The conversation changed. Open Rewind again to choose a point.";

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct RewindChoice {
    pub id: String,
    pub preview: String,
    pub reply: bool,
}

pub(crate) type Reply<T> = oneshot::Sender<Result<T, String>>;

#[derive(Default)]
pub(crate) struct Branch {
    // Keep an invalidated request in place until its unnumbered reply arrives.
    listing: Option<Option<Reply<Vec<RewindChoice>>>>,
    choices: BTreeSet<String>,
}

impl Branch {
    pub(crate) fn list(&mut self, reply: Reply<Vec<RewindChoice>>) -> Option<Command> {
        if self.listing.is_some() {
            let _ = reply.send(Err("Already loading rewind points".into()));
            return None;
        }
        self.choices.clear();
        self.listing = Some(Some(reply));
        Some(Command::ListRewind)
    }

    pub(crate) fn points(&mut self, points: Vec<RewindPoint>) {
        let Some(Some(reply)) = self.listing.take() else { return };
        let points: Vec<_> = points
            .into_iter()
            .rev()
            .map(|p| {
                let preview = p.text.lines().find(|line| !line.trim().is_empty()).unwrap_or_default().trim();
                let preview = mu_base::text::truncate_text(preview, 180);
                RewindChoice { id: p.id, preview, reply: p.reply }
            })
            .collect();
        let choices = points.iter().map(|p| p.id.clone()).collect();
        if reply.send(Ok(points)).is_ok() {
            self.choices = choices;
        }
    }

    pub(crate) fn rewind(&mut self, id: String) -> Result<Command, String> {
        if !self.choices.contains(&id) {
            return Err(CHANGED.into());
        }
        self.invalidate();
        Ok(Command::Rewind(id))
    }

    pub(crate) fn invalidate(&mut self) {
        self.choices.clear();
        if let Some(reply) = self.listing.as_mut().and_then(Option::take) {
            let _ = reply.send(Err(CHANGED.into()));
        }
    }

    pub(crate) fn disconnect(&mut self) {
        self.invalidate();
        self.listing = None;
    }
}

#[uniffi::export]
impl MobileClient {
    /// Continues in a host-side copy without changing the original session file.
    pub fn fork_session(&self) -> Result<(), MobileError> {
        self.branch_action(Action::ForkSession)
    }

    /// Lists the host's rewind points, most recent first.
    pub fn rewind_points(&self) -> Result<Vec<RewindChoice>, MobileError> {
        self.branch_action(Action::ListRewind)
    }

    /// Rewinds to a confirmed point from the current picker.
    pub fn rewind_session(&self, id: String) -> Result<(), MobileError> {
        self.branch_action(|reply| Action::Rewind { id, reply })
    }
}

impl MobileClient {
    fn branch_action<T>(&self, action: impl FnOnce(Reply<T>) -> Action) -> Result<T, MobileError> {
        let (reply, result) = oneshot::channel();
        self.dispatch(action(reply), None)?;
        self.runtime
            .block_on(async { timeout(WAIT, result).await })
            .map_err(|_| failed("The agent did not answer the branch request"))?
            .map_err(|_| failed("The session disconnected"))?
            .map_err(failed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Snapshot, demo::until};

    #[test]
    fn rewinding_before_a_prompt_returns_it_as_a_draft_and_drops_the_reply() {
        let client = MobileClient::sample_workspace().unwrap();
        client.attach("release-docs".into(), false).unwrap();
        let replied = |s: &Snapshot| s.rows.iter().any(|r| r.text.contains("RELEASING.md is written and linked"));
        until(&client, |s| s.ready && s.control && replied(s));
        let prompt = "Write down how we cut a release, based on scripts/release.sh.";
        let point = client.rewind_points().unwrap().into_iter().find(|p| !p.reply && p.preview == prompt).unwrap();
        client.rewind_session(point.id.clone()).unwrap();
        let rewound = until(&client, |s| !replied(s) && !s.restored_drafts.is_empty());
        assert_eq!(rewound.restored_drafts[0].text, prompt);
        assert!(client.rewind_session(point.id).is_err(), "a used point needs a fresh list");
    }
}
