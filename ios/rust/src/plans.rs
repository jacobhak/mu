//! The plan store is read through the host; actions go to the live session's command queue.

use mu_base::events::{Command, ModeAction};
use mu_front::host::plans::{
    PARKED_PLAN, PARKED_PLANS, PLAN_TEXT_LIMIT, ParkedPlanArgs, ParkedPlanDetail, ParkedPlanList, ParkedPlanRow,
};
use serde_json::Value;
use tokio::sync::oneshot;

use crate::wire::{Action, hides};
use crate::{MobileClient, MobileError, Snapshot, failed};

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ParkedPlanSummary {
    pub id: String,
    pub title: String,
    pub mode: String,
    pub updated: String,
}

impl From<ParkedPlanRow> for ParkedPlanSummary {
    fn from(row: ParkedPlanRow) -> Self {
        let ParkedPlanRow { id, title, mode, updated } = row;
        let title = if title.trim().is_empty() { id.clone() } else { title };
        Self { id, title, mode, updated }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ParkedPlans {
    pub rows: Vec<ParkedPlanSummary>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ParkedPlanDocument {
    pub plan: ParkedPlanSummary,
    pub content: String,
    pub note: String,
    pub stale: bool,
    pub git: bool,
}

#[derive(uniffi::Enum)]
pub enum ParkedPlanAction {
    Refine { feedback: String },
    Approve,
    Deliver,
}

fn document(id: &str, detail: ParkedPlanDetail) -> Result<ParkedPlanDocument, MobileError> {
    if detail.row.id != id {
        return Err(failed("The host returned a different plan"));
    }
    if detail.content.trim().is_empty() || detail.content.len() > PLAN_TEXT_LIMIT {
        return Err(failed("This plan cannot be read in full on this device"));
    }
    if [&detail.content, &detail.row.title, &detail.note]
        .into_iter()
        .any(|s| s.chars().any(|c| hides(c) && !matches!(c, '\n' | '\t')))
    {
        return Err(failed("This plan contains hidden characters"));
    }
    Ok(ParkedPlanDocument {
        plan: detail.row.into(),
        content: detail.content,
        note: detail.note,
        stale: detail.stale,
        git: detail.git,
    })
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

fn mutation_ready(snapshot: &Snapshot, cwd: &str) -> Result<(), MobileError> {
    if !snapshot.ready || !snapshot.control {
        return Err(failed("Not in control of a connected session"));
    }
    if cwd.is_empty() || snapshot.cwd != cwd {
        return Err(failed("The session directory changed. Open Parked Plans again."));
    }
    if snapshot.running
        || snapshot.compacting
        || snapshot.sending
        || snapshot.approval.is_some()
        || snapshot.request.is_some()
        || !snapshot.queue.is_empty()
    {
        return Err(failed("Finish the current turn before acting on a parked plan"));
    }
    Ok(())
}

#[uniffi::export]
impl MobileClient {
    pub fn parked_plans(&self, cwd: String) -> Result<ParkedPlans, MobileError> {
        if cwd.trim().is_empty() {
            return Err(failed("The session has no working directory"));
        }
        let list: ParkedPlanList = self.host_answer_in(Some(&cwd), PARKED_PLANS, Value::Null)?;
        Ok(ParkedPlans {
            rows: list.rows.into_iter().filter(|row| valid_id(&row.id)).map(Into::into).collect(),
            warnings: list.warnings,
        })
    }

    pub fn parked_plan(&self, cwd: String, id: String) -> Result<ParkedPlanDocument, MobileError> {
        if cwd.trim().is_empty() || !valid_id(&id) {
            return Err(failed("Choose a parked plan in the current directory"));
        }
        let args = serde_json::to_value(ParkedPlanArgs { id: id.clone() }).map_err(failed)?;
        document(&id, self.host_answer_in(Some(&cwd), PARKED_PLAN, args)?)
    }

    pub fn act_on_parked_plan(
        &self,
        cwd: String,
        shown: ParkedPlanDocument,
        action: ParkedPlanAction,
    ) -> Result<(), MobileError> {
        mutation_ready(&self.snapshot(), &cwd)?;
        let current = self.parked_plan(cwd.clone(), shown.plan.id.clone())?;
        if shown != current {
            return Err(failed("The plan changed. Go back and reopen it before continuing."));
        }
        if current.stale && !matches!(action, ParkedPlanAction::Refine { .. }) {
            return Err(failed("The plan is stale. Refine it before approving or delivering."));
        }
        let id = current.plan.id;
        let command = match action {
            ParkedPlanAction::Refine { feedback } => {
                let feedback = feedback.trim();
                if feedback.is_empty() || feedback.len() > 16 << 10 {
                    return Err(failed("Enter feedback of at most 16 KiB"));
                }
                Command::RefinePlan { id, text: Some(feedback.into()) }
            }
            ParkedPlanAction::Approve => {
                Command::StartPlan { id, decision: ModeAction::Keep { model: None }, anyway: false }
            }
            ParkedPlanAction::Deliver if current.git => Command::Deliver(id),
            ParkedPlanAction::Deliver => return Err(failed("Worktree delivery needs a Git repository")),
        };
        mutation_ready(&self.snapshot(), &cwd)?;
        let (reply, result) = oneshot::channel();
        self.dispatch(Action::SessionCommand { command, reply }, None)?;
        result.blocking_recv().map_err(|_| failed("Session ended before sending the action"))?.map_err(failed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{demo::until, wire::ReplyChoice};

    #[test]
    fn a_saved_refinement_reopens_from_the_list_and_approval_removes_only_that_plan() {
        let client = MobileClient::sample_workspace().unwrap();
        let cwd = "/home/demo/code/toolbox";
        client.attach("release-docs".into(), false).unwrap();
        until(&client, |s| s.ready && s.control && s.cwd == cwd);
        let read = || client.parked_plan(cwd.into(), "release-checklist".into()).unwrap();
        let act = |shown, action| client.act_on_parked_plan(cwd.into(), shown, action);
        let ids = || client.parked_plans(cwd.into()).unwrap().rows.into_iter().map(|r| r.id).collect::<Vec<_>>();
        let original = read();
        for feedback in [" \n".to_owned(), "x".repeat((16 << 10) + 1)] {
            assert!(act(original.clone(), ParkedPlanAction::Refine { feedback }).is_err());
        }

        let feedback = "Include rollback checks.\nName the release owner.";
        act(original.clone(), ParkedPlanAction::Refine { feedback: feedback.into() }).unwrap();
        let review = until(&client, |s| s.request.is_some()).request.unwrap();
        client.respond(review.id, vec![ReplyChoice { indices: vec![0], text: String::new() }]).unwrap();
        until(&client, |s| !s.running && s.request.is_none() && s.mode.is_empty());

        assert_eq!(ids(), ["release-checklist", "archive-cleanup"]);
        let saved = read();
        assert!(saved.content.starts_with(&original.content) && saved.content.contains(feedback), "{}", saved.content);
        act(saved, ParkedPlanAction::Approve).unwrap();
        until(&client, |s| s.rows.iter().any(|r| r.text.contains("Plan approved: Improve the release checklist")));
        assert_eq!(ids(), ["archive-cleanup"]);
    }

    #[test]
    fn plan_reader_refuses_a_mismatched_hidden_or_incomplete_document() {
        let mut detail = ParkedPlanDetail {
            row: ParkedPlanRow { id: "known".into(), title: "A plan".into(), mode: "plan".into(), updated: "".into() },
            content: "Read the whole plan.\n".into(),
            note: "No drift".into(),
            stale: false,
            git: true,
        };
        assert_eq!(document("known", detail.clone()).unwrap().content, detail.content);
        assert!(document("another", detail.clone()).is_err());
        detail.content.push('\u{202e}');
        assert!(document("known", detail.clone()).is_err());
        detail.content = "x".repeat(PLAN_TEXT_LIMIT + 1);
        assert!(document("known", detail).is_err());
    }

    #[test]
    fn parked_plan_actions_require_control_and_the_reviewed_directory() {
        let mut view = Snapshot { ready: true, cwd: "/repo".into(), ..Default::default() };
        assert!(mutation_ready(&view, "/repo").is_err());
        view.control = true;
        assert!(mutation_ready(&view, "/other").is_err());
        assert!(mutation_ready(&view, "/repo").is_ok());
        view.running = true;
        assert!(mutation_ready(&view, "/repo").is_err());
    }
}
