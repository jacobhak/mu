use mu_front::host::completion::{PluginRow, SKILLS, SkillRow};
use mu_front::host::context::{CONTEXT_STATUS, Change, TrustStatus};
use serde_json::Value;

use crate::live_host::AttachedCall;
use crate::{MobileClient, MobileError, failed};

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct SkillInfo {
    pub name: String,
    pub description: String,
    pub hidden: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PluginInfo {
    pub name: String,
    pub label: String,
    pub running: bool,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ContextImport {
    pub importer: String,
    pub file: String,
    pub directory: String,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ContextTrustInfo {
    pub trusted: Vec<String>,
    pub refused: Vec<ContextImport>,
}

#[uniffi::export]
impl MobileClient {
    pub fn inspect_skills(&self, cwd: String) -> Result<Vec<SkillInfo>, MobileError> {
        let rows: Vec<SkillRow> = self.host_answer_in(Some(&cwd), SKILLS, Value::Null)?;
        Ok(rows.into_iter().map(|s| SkillInfo { name: s.name, description: s.description, hidden: s.hidden }).collect())
    }

    pub fn inspect_plugins(&self) -> Result<Vec<PluginInfo>, MobileError> {
        let rows: Vec<PluginRow> = self.attached_call(AttachedCall::Plugins)?;
        Ok(rows
            .into_iter()
            .map(|p| PluginInfo { name: p.name, label: p.label, running: p.running, detail: p.extra })
            .collect())
    }

    pub fn context_trust_info(&self, cwd: String) -> Result<ContextTrustInfo, MobileError> {
        let TrustStatus { trusted, refused } = self.host_answer_in(Some(&cwd), CONTEXT_STATUS, Value::Null)?;
        Ok(ContextTrustInfo {
            trusted: trusted.into_iter().map(|dir| dir.to_string_lossy().into_owned()).collect(),
            refused: refused
                .into_iter()
                .map(|r| ContextImport {
                    importer: r.importer.to_string_lossy().into_owned(),
                    file: r.path.to_string_lossy().into_owned(),
                    directory: r.dir.to_string_lossy().into_owned(),
                })
                .collect(),
        })
    }

    pub fn can_change_context_trust(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.session.as_ref().is_some_and(|session| {
            let view = session.view.borrow();
            view.ready && view.control
        })
    }

    pub fn change_context_trust(&self, directory: String, grant: bool) -> Result<(), MobileError> {
        let change = if grant { Change::Grant(directory.into()) } else { Change::Revoke(directory.into()) };
        let args = serde_json::to_value(change).map_err(failed)?;
        self.attached_call(|reply| AttachedCall::ChangeTrust { args, reply })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live_host::AttachedRequests;
    use mu_base::wire::ClientLine;
    use mu_front::host::{
        completion::PLUGINS,
        context::{CONTEXT_CHANGE, CONTEXT_WIRE},
    };
    use std::time::Duration;
    use tokio::{sync::oneshot, time::timeout};

    #[test]
    fn a_context_write_is_gated_again_on_the_live_stream() {
        let mut requests = AttachedRequests::default();
        let mut last_id = 0;
        for (ready, control, wire) in [(false, true, CONTEXT_WIRE), (true, false, CONTEXT_WIRE), (true, true, 45)] {
            let (reply, mut answer) = oneshot::channel();
            assert!(
                requests
                    .request(AttachedCall::ChangeTrust { args: Value::Null, reply }, ready, control, wire, &mut last_id)
                    .is_none()
            );
            assert!(answer.try_recv().unwrap().is_err());
        }
        let (reply, mut answer) = oneshot::channel();
        let request = requests.request(AttachedCall::Plugins(reply), true, false, 45, &mut last_id).unwrap();
        let ClientLine::Host { id, call, .. } = request else { panic!("expected a host call") };
        assert_eq!(call, PLUGINS);
        requests.take_reply(id).unwrap().send(Ok(Value::Null)).unwrap();
        assert_eq!(answer.try_recv().unwrap(), Ok(Value::Null));
    }

    #[test]
    fn sample_inspection_reports_metadata_and_only_changes_reviewed_directories() {
        let root = MobileClient::sample_workspace().unwrap();
        let project = "/home/demo/code/toolbox".to_owned();
        let session = root.session_client().unwrap();
        session.attach("release-docs".into(), false).unwrap();
        let mut view = session.state.lock().unwrap().session.as_ref().unwrap().view.clone();
        session.runtime.block_on(async {
            timeout(Duration::from_secs(8), view.wait_for(|s| s.ready && s.control)).await.unwrap().unwrap();
        });
        let host = root.host().unwrap();
        let attach = crate::ssh::attach_command(&host.profile, "release-docs").unwrap();
        let skills = session.inspect_skills(project.clone()).unwrap();
        assert!(skills.iter().any(|s| s.name == "release-notes" && !s.hidden));
        assert!(skills.iter().any(|s| s.name == "local-checklist" && s.hidden));
        assert!(session.inspect_plugins().unwrap().iter().any(|p| p.name == "mcp:docs" && p.running));
        let observed =
            root.runtime.block_on(crate::lifecycle::observer_call(&host, &attach, PLUGINS, Value::Null)).unwrap();
        let plugins: Vec<PluginRow> = serde_json::from_value(observed).unwrap();
        assert!(plugins.iter().any(|p| p.name == "mcp:docs" && p.running));
        let initial = session.context_trust_info(project.clone()).unwrap();
        let pending = initial.refused.first().unwrap().directory.clone();
        let args = serde_json::to_value(Change::Grant(pending.clone().into())).unwrap();
        let error =
            root.runtime.block_on(crate::lifecycle::observer_call(&host, &attach, CONTEXT_CHANGE, args)).unwrap_err();
        assert!(error.to_string().contains("controlling"));
        assert_eq!(session.context_trust_info(project.clone()).unwrap(), initial);
        assert!(session.change_context_trust("/".into(), true).is_err());
        session.change_context_trust(pending.clone(), true).unwrap();
        let granted = session.context_trust_info(project.clone()).unwrap();
        assert!(granted.trusted.contains(&pending));
        assert!(granted.refused.is_empty());
        session.change_context_trust(pending, false).unwrap();
        assert_eq!(session.context_trust_info(project).unwrap(), initial);
    }
}
