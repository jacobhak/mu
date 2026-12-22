//! The sample owns its plan store and delivery outcomes in memory.

use mu_front::host::plans::{
    PARKED_PLAN, PARKED_PLANS, ParkedPlanArgs, ParkedPlanDetail, ParkedPlanList, ParkedPlanRow,
};

use super::{
    ActionInput, ActionSpec, AgentEvent, Command, HashMap, Next, Reply, ReviewRequest, State, Step, TOOLBOX, Value,
    WireEvent, apply, event_line, json,
};

pub(super) struct Sample {
    documents: Vec<ParkedPlanDetail>,
    revisions: HashMap<String, Refinement>,
}

struct Refinement {
    request: u64,
    document: ParkedPlanDetail,
}

impl Default for Sample {
    fn default() -> Self {
        let plan = |id: &str, title: &str, content: &str| ParkedPlanDetail {
            row: ParkedPlanRow {
                id: id.into(),
                title: title.into(),
                mode: "plan".into(),
                updated: "2026-12-21T08:30:00Z".into(),
            },
            content: content.into(),
            note: "Written against 1ab2cd3 · none of the files it read changed".into(),
            stale: false,
            git: true,
        };
        Self {
            documents: vec![
                plan(
                    "release-checklist",
                    "Improve the release checklist",
                    "# Improve the release checklist\n\n1. Document how to verify the artifacts.\n2. Show what to check before tagging.\n\nVerification: review the runbook against the script.",
                ),
                plan(
                    "archive-cleanup",
                    "Clean up the release archives",
                    "# Clean up the release archives\n\nKeep release history and build metadata.\nMove outdated sample exports to a separate fixture directory.",
                ),
            ],
            revisions: HashMap::new(),
        }
    }
}

impl Sample {
    pub(super) fn call(&mut self, name: &str, args: &Value, cwd: &str) -> Option<Result<Value, String>> {
        Some(match name {
            PARKED_PLANS => serde_json::from_value::<()>(args.clone()).map_err(|e| e.to_string()).map(|()| {
                let documents = self.documents.iter().filter(|_| cwd == TOOLBOX);
                json!(ParkedPlanList { rows: documents.map(|p| p.row.clone()).collect(), warnings: Vec::new() })
            }),
            PARKED_PLAN => serde_json::from_value::<ParkedPlanArgs>(args.clone())
                .map_err(|e| e.to_string())
                .and_then(|a| self.at(cwd, &a.id).map(|i| json!(self.documents[i]))),
            _ => return None,
        })
    }

    fn at(&self, cwd: &str, id: &str) -> Result<usize, String> {
        self.documents
            .iter()
            .position(|p| cwd == TOOLBOX && p.row.id == id)
            .ok_or_else(|| format!("Plan '{id}' is not parked in this repository"))
    }
}

/// The sample's server handles these only on the interactive channel, independently of the UI.
pub(super) fn command(state: &mut State, session: &str, conn: u64, command: Command) -> Result<(), Command> {
    let id = match &command {
        Command::RefinePlan { id, .. } | Command::StartPlan { id, .. } | Command::Deliver(id) => id,
        _ => return Err(command),
    };
    let State { sessions, plans, files, .. } = state;
    let Some(s) =
        sessions.iter_mut().find(|s| s.id == session && s.controller.as_ref().is_some_and(|c| c.conn == conn))
    else {
        return Ok(());
    };
    if s.running || s.runner || !s.pending.is_empty() {
        s.push_event(AgentEvent::Error("Finish the current turn before acting on a parked plan".into()));
        return Ok(());
    }
    let index = match plans.at(&s.cwd, id) {
        Ok(index) => index,
        Err(error) => {
            s.push_event(AgentEvent::Error(error));
            return Ok(());
        }
    };
    match command {
        Command::RefinePlan { text, .. } => {
            let mut document = plans.documents[index].clone();
            let note = text.unwrap_or_else(|| "Bring the plan up to date.".into());
            document.content.push_str(&format!("\n\n## Refinement\n{note}"));
            document.row.updated = "2026-12-21T09:00:00Z".into();
            s.mode = Some(document.row.mode.clone());
            apply(s, files, Step::Start);
            apply(s, files, Step::Text("I refined the parked plan. Review the revision before saving it.".into()));
            apply(s, files, Step::Review { next: Next::ParkedPlan, request: review(&document) });
            let request = s.pending.last().expect("review added a request").id;
            plans.revisions.insert(session.into(), Refinement { request, document });
        }
        Command::StartPlan { .. } => {
            let document = plans.documents.remove(index);
            s.mode = None;
            s.notice(&format!("Plan approved: {}", document.row.title));
            apply(s, files, Step::Start);
            apply(s, files, Step::Text("The sample implemented the approved plan in this conversation.".into()));
            apply(s, files, Step::End { aborted: false });
        }
        Command::Deliver(id) => {
            plans.documents.remove(index);
            s.notice(&format!("Delivery {id} launched · worktree {TOOLBOX}-{id} · branch plan/{id}"));
            s.notice(&format!("Sample delivery completed · worktree {TOOLBOX}-{id} · branch plan/{id}"));
        }
        _ => unreachable!(),
    }
    Ok(())
}

fn review(d: &ParkedPlanDetail) -> ReviewRequest {
    ReviewRequest {
        header: "Plan review".into(),
        title: d.row.title.clone(),
        uri: None,
        file: None,
        content: d.content.clone(),
        note: Some(d.note.clone()),
        actions: vec![ActionSpec {
            id: "park".into(),
            label: "Save for later".into(),
            disabled: false,
            input: ActionInput::None,
            keeps_context: false,
            approves: false,
        }],
        default: 0,
        models: false,
        cancel_turn: true,
        cancel_notice: "Plan review cancelled; plan mode stays on".into(),
    }
}

pub(super) fn answer(
    state: &mut State,
    session: &str,
    conn: u64,
    request: u64,
    reply: &Reply,
    host: &str,
    line: &str,
) -> bool {
    let State { sessions, plans, files, .. } = state;
    let Some(s) =
        sessions.iter_mut().find(|s| s.id == session && s.controller.as_ref().is_some_and(|c| c.conn == conn))
    else {
        return false;
    };
    let Some(at) = s.pending.iter().position(|p| p.id == request && matches!(p.next, Next::ParkedPlan)) else {
        return false;
    };
    let Some(revision) = plans.revisions.get(session).filter(|r| r.request == request) else { return false };
    let park = matches!(reply, Reply::Pick(id, _) if id == "park");
    if !park && !matches!(reply, Reply::Cancel) {
        return true;
    }
    let document = revision.document.clone();
    plans.revisions.remove(session);
    let p = s.pending.remove(at);
    s.log.push(super::Entry {
        line: event_line(WireEvent::Answered {
            id: request,
            approval: false,
            summary: p.summary,
            host: host.into(),
            answer: line.into(),
        }),
        request: None,
    });
    if park {
        match plans.at(&s.cwd, &document.row.id) {
            Ok(index) => {
                s.notice(&format!("Plan parked: {}", document.row.title));
                s.mode = None;
                plans.documents[index] = document;
            }
            Err(error) => s.push_event(AgentEvent::Error(error)),
        }
    }
    apply(s, files, Step::End { aborted: !park });
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MobileClient, Snapshot, plans::ParkedPlanAction, wire::ReplyChoice};
    use std::time::Duration;

    fn until(client: &MobileClient, ready: impl Fn(&Snapshot) -> bool) -> Snapshot {
        let mut view = client.state.lock().unwrap().session.as_ref().unwrap().view.clone();
        client.runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(8), view.wait_for(ready)).await.unwrap().unwrap().clone()
        })
    }

    #[test]
    fn sample_refinement_parks_the_revision_then_approval_consumes_it() {
        let client = MobileClient::sample_workspace().unwrap();
        let read = |id: &str| client.parked_plan(TOOLBOX.into(), id.into());
        let original = read("release-checklist").unwrap();
        assert!(client.parked_plans("/home/demo/code/notes-ios".into()).unwrap().rows.is_empty());
        assert!(read("../release-checklist").is_err());
        assert!(client.act_on_parked_plan(TOOLBOX.into(), original.clone(), ParkedPlanAction::Approve).is_err());
        client.attach("release-docs".into(), false).unwrap();
        until(&client, |s| s.ready && s.control && s.cwd == TOOLBOX);
        client
            .act_on_parked_plan(
                TOOLBOX.into(),
                original.clone(),
                ParkedPlanAction::Refine { feedback: "Include rollback checks.".into() },
            )
            .unwrap();
        let request = until(&client, |s| s.request.is_some()).request.unwrap();
        assert!(request.questions[0].text.contains("Include rollback checks."));
        assert_eq!(read("release-checklist").unwrap(), original);
        client.respond(request.id, vec![ReplyChoice { indices: vec![0], text: String::new() }]).unwrap();
        until(&client, |s| !s.running && s.request.is_none() && s.mode.is_empty());
        let revised = read("release-checklist").unwrap();
        assert!(revised.content.contains("Include rollback checks."));
        assert!(client.act_on_parked_plan(TOOLBOX.into(), original, ParkedPlanAction::Approve).is_err());
        client.act_on_parked_plan(TOOLBOX.into(), revised, ParkedPlanAction::Approve).unwrap();
        until(&client, |s| s.rows.iter().any(|r| r.text.contains("Plan approved: Improve the release checklist")));
        assert!(read("release-checklist").is_err());
    }

    #[test]
    fn sample_delivery_reports_its_worktree_without_changing_the_session_directory() {
        let client = MobileClient::sample_workspace().unwrap();
        client.attach("release-docs".into(), false).unwrap();
        until(&client, |s| s.ready && s.control && s.cwd == TOOLBOX);
        let detail = client.parked_plan(TOOLBOX.into(), "archive-cleanup".into()).unwrap();
        client.act_on_parked_plan(TOOLBOX.into(), detail, ParkedPlanAction::Deliver).unwrap();
        let view = until(&client, |s| s.rows.iter().any(|r| r.text.contains("Sample delivery completed")));
        assert_eq!(view.cwd, TOOLBOX);
        assert!(view.rows.iter().any(|r| {
            r.text.contains("worktree /home/demo/code/toolbox-archive-cleanup · branch plan/archive-cleanup")
        }));
        assert_eq!(client.parked_plans(TOOLBOX.into()).unwrap().rows.len(), 1);
    }
}
