//! The simulator's sample host speaks SSH over a private memory stream. No listener, shell or network fallback.
mod context_inspection;
mod diagnostics;
mod github;
mod host_settings;
mod presentations;
mod scenarios;
mod schedule;
mod settings_accounts;
mod settings_agent;
mod settings_dependencies;
mod settings_mcp;
mod settings_memory;
mod settings_models;
mod settings_permissions;
mod settings_remotes;
mod settings_web;
mod upload;
mod work_inspection;

use std::collections::HashMap;
use std::sync::Arc;

use russh::keys::{Algorithm, HashAlg, PrivateKey};
use russh::server::{self, Auth, Session, VerifiedPublicKey};
use russh::{Channel, ChannelId};
use tokio::io::DuplexStream;
use tokio::sync::mpsc;

use crate::{MobileClient, MobileError, failed};
use scenarios::Workspace;

pub(crate) struct Sample {
    config: Arc<server::Config>,
    workspace: Workspace,
    runtime: tokio::runtime::Handle,
}

#[uniffi::export]
impl MobileClient {
    #[uniffi::constructor]
    pub fn sample_workspace() -> Result<Self, MobileError> {
        Self::sample_on("sample.invalid", Workspace::default())
    }

    /// A second sample host with no sessions, to move a sample session to.
    #[uniffi::constructor]
    pub fn sample_staging_workspace() -> Result<Self, MobileError> {
        Self::sample_on("staging.invalid", Workspace::empty())
    }
}

impl MobileClient {
    fn sample_on(host: &str, workspace: Workspace) -> Result<Self, MobileError> {
        let mut client = Self::new()?;
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).map_err(failed)?;
        let pin = key.public_key().fingerprint(HashAlg::Sha256).to_string();
        Arc::get_mut(&mut client.identity).unwrap().sample = Some(Sample {
            runtime: client.runtime.handle().clone(),
            config: Arc::new(server::Config { keys: vec![key], ..Default::default() }),
            workspace,
        });
        let connection = crate::ssh::Connection::new(client.identity.clone(), host.into(), 0, "demo".into(), pin);
        let predates_lifecycle = Default::default();
        let host = crate::Host { connection, profile: "demo".into(), predates_lifecycle };
        client.state.lock().unwrap().host = Some(Arc::new(host));
        Ok(client)
    }
}

impl Sample {
    pub(crate) fn stream(&self) -> DuplexStream {
        let (client, server) = tokio::io::duplex(128 * 1024);
        let config = self.config.clone();
        let handler = Handler { workspace: self.workspace.clone(), inputs: HashMap::new() };
        self.runtime.spawn(async move {
            if let Ok(session) = server::run_stream(config, server, handler).await {
                let _ = session.await;
            }
        });
        client
    }
}

struct Handler {
    workspace: Workspace,
    inputs: HashMap<ChannelId, mpsc::Sender<Vec<u8>>>,
}

impl server::Handler for Handler {
    type Error = russh::Error;

    async fn auth_publickey(&mut self, user: &str, _: VerifiedPublicKey<'_>) -> Result<Auth, Self::Error> {
        Ok(if user == "demo" { Auth::Accept } else { Auth::reject() })
    }

    async fn channel_open_session(
        &mut self,
        _: Channel<server::Msg>,
        reply: server::ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn exec_request(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let command = String::from_utf8_lossy(data).into_owned();
        let workspace = self.workspace.clone();
        let handle = session.handle();
        let (tx, input) = mpsc::channel(32);
        self.inputs.insert(channel, tx);
        session.channel_success(channel)?;
        tokio::spawn(async move {
            let (output, mut rx) = mpsc::channel::<String>(32);
            let drain = async {
                while let Some(line) = rx.recv().await {
                    if handle.data(channel, line.into_bytes()).await.is_err() {
                        break;
                    }
                }
            };
            let (result, ()) = tokio::join!(workspace.serve(&command, input, output), drain);
            let _ = handle.exit_status_request(channel, u32::from(result.is_err())).await;
            let _ = handle.eof(channel).await;
            let _ = handle.close(channel).await;
        });
        Ok(())
    }

    async fn data(&mut self, channel: ChannelId, data: &[u8], _: &mut Session) -> Result<(), Self::Error> {
        if let Some(tx) = self.inputs.get(&channel) {
            let _ = tx.send(data.to_vec()).await;
        }
        Ok(())
    }

    async fn channel_close(&mut self, channel: ChannelId, session: &mut Session) -> Result<(), Self::Error> {
        self.channel_eof(channel, session).await
    }

    async fn channel_eof(&mut self, channel: ChannelId, _: &mut Session) -> Result<(), Self::Error> {
        self.inputs.remove(&channel);
        Ok(())
    }
}

#[cfg(test)]
pub(crate) fn until(client: &MobileClient, ready: impl Fn(&crate::Snapshot) -> bool) -> crate::Snapshot {
    let mut view = client.state.lock().unwrap().session.as_ref().unwrap().view.clone();
    client.runtime.block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(8), view.wait_for(ready))
            .await
            .expect("sample did not advance")
            .expect("sample disconnected")
            .clone()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Snapshot, wire::ReplyChoice};

    #[test]
    fn sample_settings_read_the_device_and_host_through_one_guarded_channel() {
        let root = MobileClient::sample_workspace().unwrap();
        let device = root.device_facts().unwrap();
        assert!(
            device.sample && device.fingerprint.starts_with("SHA256:") && device.public_key.starts_with("ssh-ed25519 ")
        );
        let refused = root.open_host_channel("someone@else:22/".into()).err().unwrap();
        assert!(refused.to_string().contains("another host"));
        let channel = root.open_host_channel("sample".into()).unwrap();
        let facts = channel.facts();
        assert_eq!(
            (facts.profile.as_str(), facts.reported_profile.as_str(), facts.scope.as_str()),
            ("demo", "demo", "sample")
        );
        assert_eq!((facts.home.as_str(), facts.profile_home.as_str()), ("/home/demo", "/home/demo/.mu"));
        let startup = channel.startup().unwrap();
        assert!(startup.warnings.is_empty() && startup.untrusted_mcp_files == 0);
        assert!(channel.call("bash".into(), "null".into()).unwrap_err().to_string().contains("not a settings call"));
        // A session client shares the host, not the channel.
        let session = root.session_client().unwrap().open_host_channel("sample".into()).unwrap();
        assert_eq!(session.startup().unwrap(), startup);
        channel.close();
        assert!(channel.startup().unwrap_err().to_string().contains("closed"));
        assert!(session.startup().is_ok());
    }

    #[test]
    fn sample_history_holds_a_tool_output_until_it_is_opened() {
        let root = MobileClient::sample_workspace().unwrap();
        let session = root.session_client().unwrap();
        session.attach("history-audit".into(), false).unwrap();
        until(&session, |s| s.ready);
        session.load_earlier().unwrap();
        let status =
            |s: &Snapshot| s.rows.iter().filter_map(|r| r.tool.as_ref()).find(|t| t.id == "status").cloned().unwrap();
        let held = status(&session.snapshot());
        assert!(held.title.contains("git status") && held.detail && held.output.is_empty(), "{held:?}");

        // The newer wc command has the same call ID, but cannot satisfy this request.
        assert!(session.load_tool_result(held.id.clone(), "snapshot:expired".into()).is_err());
        session.load_tool_result(held.id.clone(), held.deferred.unwrap()).unwrap();
        let loaded = status(&session.snapshot());
        assert!(loaded.output.contains("Archived command output"), "{}", loaded.output);
        assert_eq!(loaded.deferred, None);
    }

    #[test]
    fn sample_supports_inspection_start_and_resume_without_a_real_host() {
        let root = MobileClient::sample_workspace().unwrap();
        let cwd = "/home/demo/code/notes-ios".to_owned();
        let list = root.with_recent(root.agent_overview().unwrap(), vec![cwd.clone(), "~".into()]).unwrap();
        assert!(list.warnings.is_empty(), "{:?}", list.warnings);
        let past = list.ended.first().unwrap();
        let resumed = root.resume_session(past.path.clone(), cwd.clone()).unwrap();
        assert_eq!(resumed.id, past.id);
        let dirs = root.complete_directories("~/code/".into()).unwrap();
        assert!(!dirs.is_empty());
        let started = root.start_agent_with_options(cwd.clone(), None, None, None).unwrap();
        root.stop_agent(started.id).unwrap();
        let files = root.outline(cwd).unwrap();
        let readme = files.iter().find(|f| f.name == "README.md").unwrap();
        assert!(root.read_file(readme.path.clone()).unwrap().text.unwrap().contains("Notes"));
        assert!(root.usage().unwrap().replies > 0);
        assert!(root.open_host_channel("sample".into()).unwrap().model_choices(false).unwrap().len() >= 2);
    }

    #[test]
    fn a_sample_launch_applies_options_before_attaching_and_refuses_an_observer() {
        use crate::lifecycle::observer_call;
        use mu_front::host::sessions::NEW_AGENT;
        use serde_json::json;

        let root = MobileClient::sample_workspace().unwrap();
        let list = root.agent_overview().unwrap();
        let host = root.host().unwrap();
        let attach = crate::ssh::attach_command(&host.profile, "release-docs").unwrap();
        let args = json!({"local": {"permissions": "ask"}});
        let error = root.runtime.block_on(observer_call(&host, &attach, NEW_AGENT, args)).unwrap_err();
        assert!(error.to_string().contains("standalone host controller"), "{error}");
        assert_eq!(root.agent_overview().unwrap(), list);

        let agent = root
            .start_agent_with_options(
                "~/code/".into(),
                Some("demo/mini".into()),
                Some("high".into()),
                Some("ask".into()),
            )
            .unwrap();
        assert_eq!(agent.cwd, "/home/demo/code");
        let session = root.session_client().unwrap();
        session.attach(agent.id, false).unwrap();
        let state = until(&session, |s| s.ready);
        assert_eq!(
            (state.model_id.as_str(), state.thinking.as_str(), state.permissions.as_str()),
            ("demo/mini", "high", "ask")
        );
    }

    #[test]
    fn sample_fork_reconnects_to_the_copy_and_the_original_can_still_be_resumed() {
        let root = MobileClient::sample_workspace().unwrap();
        let session = root.session_client().unwrap();
        session.attach("release-docs".into(), false).unwrap();
        let original = until(&session, |s| s.ready).session_path;
        session.fork_session().unwrap();
        let copy = until(&session, |s| s.ready && !s.session_path.is_empty() && s.session_path != original);
        assert!(copy.rows.iter().any(|r| r.text.contains("RELEASING.md is written")));

        session.suspend().unwrap();
        session.resume().unwrap();
        let reconnected = until(&session, |s| s.ready && s.control);
        assert_eq!(reconnected.session_path, copy.session_path);
        let point = session.rewind_points().unwrap().into_iter().find(|p| !p.reply).unwrap();
        session.rewind_session(point.id).unwrap();
        let rewound = until(&session, |s| s.rows.iter().any(|r| r.text.starts_with("Rewound conversation")));
        assert!(!rewound.rows.iter().any(|r| r.role == "user" || r.role == "assistant"));

        let resumed = root.resume_session(original.clone(), "/home/demo/code/toolbox".into()).unwrap();
        let source = root.session_client().unwrap();
        source.attach(resumed.id, false).unwrap();
        let reopened = until(&source, |s| s.ready);
        assert_eq!(reopened.session_path, original);
        assert!(reopened.rows.iter().any(|r| r.text.contains("RELEASING.md is written")));
    }

    #[test]
    fn sample_broker_enrolls_resolves_and_never_reuses_a_revoked_registration() {
        use scenarios::{PUSH_EVENT_FLAKY, PUSH_EVENT_GONE, PUSH_EVENT_ORDERS};
        const REG: &str = "11111111-2222-4333-8444-555555555555";
        const TOKEN: &str = "ab01ab01ab01ab01";
        let client = MobileClient::sample_workspace().unwrap();
        let unknown = client.push_resolve(REG.into(), PUSH_EVENT_ORDERS.into());
        assert!(unknown.is_err(), "resolve before enrollment");
        assert!(client.push_refresh(REG.into(), TOKEN.into()).is_err(), "refresh cannot create a registration");

        client.push_enroll(REG.into(), TOKEN.into()).unwrap();
        client.push_enroll(REG.into(), TOKEN.into()).expect("idempotent enrollment");
        client.push_refresh(REG.into(), "cd02cd02".into()).unwrap();
        let target = client.push_resolve(REG.into(), PUSH_EVENT_ORDERS.into()).unwrap();
        assert_eq!((target.source.as_str(), target.session.as_str()), ("", "orders-pagination"));
        assert!(
            client.agent_overview().unwrap().agents.iter().any(|a| a.id == target.session),
            "the resolved session is a live agent"
        );
        assert!(client.push_resolve(REG.into(), "00000000-0000-4000-8000-000000000000".into()).is_err());

        assert!(client.push_resolve(REG.into(), PUSH_EVENT_FLAKY.into()).is_err(), "first ask fails");
        assert_eq!(client.push_resolve(REG.into(), PUSH_EVENT_FLAKY.into()).unwrap().session, "orders-pagination");
        let gone = client.push_resolve(REG.into(), PUSH_EVENT_GONE.into()).unwrap();
        assert!(!client.agent_overview().unwrap().agents.iter().any(|a| a.id == gone.session));

        client.push_remove(REG.into()).unwrap();
        assert!(client.push_resolve(REG.into(), PUSH_EVENT_ORDERS.into()).is_err(), "removed");
        assert!(client.push_refresh(REG.into(), TOKEN.into()).is_err(), "refresh does not revive");
        assert!(client.push_enroll(REG.into(), TOKEN.into()).is_err(), "a revoked id is never reused");
    }

    #[test]
    fn sample_lists_every_model_and_command_and_switches_mode() {
        let root = MobileClient::sample_workspace().unwrap();
        let session = root.session_client().unwrap();
        session.attach("release-docs".into(), false).unwrap();
        until(&session, |s| s.ready);
        let channel = session.open_host_channel("sample".into()).unwrap();
        let models = channel.model_choices(true).unwrap();
        assert!(models.len() > 40, "the whole catalogue is listed, not a prefix: {}", models.len());
        assert_eq!(models[0].id, "@default");
        session.set_model("lab/model-57".into()).unwrap();
        assert_eq!(until(&session, |s| s.model_id == "lab/model-57").model, "Lab 57");
        session.set_model("@smol".into()).unwrap();
        until(&session, |s| s.model_id == "demo/mini");

        let hidden = |id: &str| channel.model_choices(false).unwrap().iter().find(|m| m.id == id).unwrap().hidden;
        channel.set_model_excluded("demo/mini".into(), true).unwrap();
        assert_eq!((hidden("demo/mini"), hidden("@smol")), (Some(true), None));
        channel.set_model_excluded("demo/mini".into(), false).unwrap();
        assert_eq!(hidden("demo/mini"), Some(false));

        let commands = session.slash_suggestions(String::new());
        assert!(commands.iter().any(|c| c.name == "focus" && c.available));
        session.run_slash("/focus".into(), String::new()).unwrap();
        until(&session, |s| s.mode == "focus");
        session.exit_mode().unwrap();
        until(&session, |s| s.mode.is_empty());
        assert!(session.exit_mode().unwrap_err().to_string().contains("No mode"));

        session.submit_message("release questions".into(), Vec::new(), false).unwrap();
        let ask = until(&session, |s| s.request.is_some()).request.unwrap();
        assert_eq!(ask.questions.len(), 3);
        let busy = session.run_slash("/focus later".into(), String::new()).unwrap_err().to_string();
        assert!(busy.contains("running turn"), "{busy}");
        let picks = vec![
            ReplyChoice { indices: vec![0], text: String::new() },
            ReplyChoice { indices: vec![0, 2], text: String::new() },
            ReplyChoice { indices: vec![], text: "Ada".into() },
        ];
        session.respond(ask.id, picks).unwrap();
        until(&session, |s| s.rows.iter().any(|r| r.text.contains("Release checklist recorded")));
    }

    #[test]
    fn sample_approval_and_plan_review_are_answerable() {
        let root = MobileClient::sample_workspace().unwrap();
        let orders = root.session_client().unwrap();
        orders.attach("orders-pagination".into(), false).unwrap();
        let approval = until(&orders, |s| s.ready && s.approval.is_some()).approval.unwrap();
        orders.approve(approval.id, true).unwrap();
        until(&orders, |s| s.rows.iter().any(|r| r.text.contains("Both tests pass")));
        let dashboard = root.session_client().unwrap();
        dashboard.attach("dash-dark".into(), false).unwrap();
        let plan = until(&dashboard, |s| s.ready && s.request.is_some()).request.unwrap();
        dashboard.respond(plan.id, vec![ReplyChoice { indices: vec![0], text: String::new() }]).unwrap();
        until(&dashboard, |s| s.ready && s.request.is_none() && !s.running);
        assert!(!root.review("/home/demo/code/dash-web".into()).unwrap().files.is_empty());
    }

    #[test]
    fn presentations_and_charts_survive_reattach_and_load_their_blob_references() {
        use crate::presentations::{NativeChartKind, PresentedItem, ReportPart, RichResult};

        let root = MobileClient::sample_workspace().unwrap();
        let client = root.session_client().unwrap();
        let attach = || client.attach("release-docs".into(), false).unwrap();
        attach();
        until(&client, |s| s.ready);
        client.submit_message("render latency artifacts".into(), Vec::new(), false).unwrap();
        let rich = |s: &Snapshot| -> Vec<RichResult> {
            s.rows.iter().filter_map(|row| row.tool.as_ref()?.rich.clone()).collect()
        };
        let finished = until(&client, |s| {
            !s.running
                && s.rows.iter().any(|row| {
                    row.tool
                        .as_ref()
                        .is_some_and(|run| run.name == "present" && run.status != crate::tools::ToolStatus::Running)
                })
        });
        let live = rich(&finished);
        assert_eq!(live.len(), 6, "{:?}", finished.rows.iter().map(|r| &r.text).collect::<Vec<_>>());
        let kinds: Vec<_> = live
            .iter()
            .filter_map(|result| match result {
                RichResult::Chart { value } => Some(value.kind),
                _ => None,
            })
            .collect();
        assert_eq!(
            kinds,
            [
                NativeChartKind::Line,
                NativeChartKind::Scatter,
                NativeChartKind::Time,
                NativeChartKind::Bar,
                NativeChartKind::Spark
            ]
        );

        client.detach();
        attach();
        assert_eq!(rich(&until(&client, |s| s.ready)), live);
        let RichResult::Presentation { items, .. } = &live[5] else { panic!("missing presentation") };
        let PresentedItem::Image { picture, .. } = &items[0] else { panic!("missing picture") };
        let PresentedItem::Report { report } = &items[2] else { panic!("missing report") };
        let thumb = picture.thumbnail.as_ref().unwrap().blob.clone();
        assert_ne!(thumb, picture.blob);
        assert!(!client.presented_thumbnail(thumb).unwrap().is_empty());
        assert!(!client.presented_original(picture.blob.clone()).unwrap().is_empty());
        assert!(client.presented_original("../../latency.png".into()).is_err());
        assert!(client.presented_original(report.blob.clone()).is_err());
        let parts = client.presented_report(report.clone()).unwrap();
        assert!(
            parts.iter().any(|part| matches!(part,
            ReportPart::Figure { alt, image: Some(image) } if alt == "Six latency runs" && image.blob == picture.blob))
        );
        assert!(parts.iter().any(|part| matches!(part,
            ReportPart::Figure { alt, image: None } if alt == "Outside illustration")));
    }

    #[test]
    fn a_running_subagent_keeps_its_parent_working_between_turns() {
        let root = MobileClient::sample_workspace().unwrap();
        let session = root.session_client().unwrap();
        session.attach("work-inspection".into(), false).unwrap();
        let snapshot = until(&session, |s| s.ready && !s.job_details.is_empty());
        assert!(!snapshot.running);
        assert!(snapshot.job_details.iter().any(|j| j.is_subagent && j.state == "running"));
        let delegate = snapshot.rows.iter().filter_map(|r| r.tool.as_ref()).find(|t| t.activity == "delegate").unwrap();
        assert_eq!(delegate.job.as_deref(), Some("scan-cache"), "the task call links to its subagent");
        let parent = root.workspace_agents().unwrap().into_iter().find(|a| a.id == "work-inspection").unwrap();
        assert_eq!(parent.state, "background");
    }

    #[test]
    fn sample_tracks_a_background_job_that_outlives_its_turn() {
        let root = MobileClient::sample_workspace().unwrap();
        let session = root.session_client().unwrap();
        session.attach("orders-pagination".into(), false).unwrap();
        let state =
            || root.workspace_agents().unwrap().into_iter().find(|a| a.id == "orders-pagination").unwrap().state;
        assert_eq!(state(), "waiting");
        let approval = until(&session, |s| s.ready && s.approval.is_some()).approval.unwrap();
        session.approve(approval.id, true).unwrap();
        until(&session, |s| !s.running && s.rows.iter().any(|r| r.text.contains("Both tests pass")));
        assert_eq!(state(), "background");
        let agent = root.agent_overview().unwrap().agents.into_iter().find(|a| a.id == "orders-pagination").unwrap();
        assert_eq!(agent.state, "background");
        assert_eq!(agent.actions, ["restart", "stop"]);
        session.stop_job("dev-server".into()).unwrap();
        until(&session, |s| s.job_details.iter().any(|j| j.name == "dev-server" && j.state == "failed"));
        assert_eq!(state(), "idle");
    }

    #[test]
    fn sample_links_the_same_pull_requests_in_the_live_list_and_session() {
        let root = MobileClient::sample_workspace().unwrap();
        let list = root.agent_overview().unwrap().agents;
        assert!(root.workspace_agents().unwrap().iter().all(|a| a.pr_links.is_empty()));
        for (id, numbers) in [("orders-pagination", &[318][..]), ("release-docs", &[318, 305][..])] {
            let agent = list.iter().find(|a| a.id == id).unwrap();
            let session = root.session_client().unwrap();
            session.attach(id.into(), false).unwrap();
            let snapshot = until(&session, |s| s.ready && !s.pr_links.is_empty());
            assert_eq!(agent.pr_links, snapshot.pr_links);
            assert_eq!(agent.pr_links.iter().map(|link| link.number).collect::<Vec<_>>().as_slice(), numbers);
        }
    }

    #[test]
    fn answering_changes_the_shared_review_but_not_a_fresh_sample() {
        let root = MobileClient::sample_workspace().unwrap();
        let list = root.agent_overview().unwrap().agents;
        assert!(list.len() >= 2);
        let waiting = list.iter().find(|a| a.id == "notes-sync").unwrap();
        assert_eq!(waiting.state, "waiting");
        let changes = |client: &MobileClient| client.review(waiting.cwd.clone()).unwrap().files;
        let initial = changes(&root);
        let session = root.session_client().unwrap();
        session.attach(waiting.id.clone(), false).unwrap();
        let snapshot = until(&session, |s| s.ready && s.request.is_some());
        let mut tools = snapshot.rows.iter().filter_map(|row| row.tool.as_ref());
        let read = tools.find(|r| r.name == "read").unwrap();
        assert_eq!(read.facts, "19 lines");
        let edit = tools.find(|r| r.name == "edit").unwrap();
        assert_eq!(edit.title, "Sources/Sync/SyncEngine.swift");
        let question = snapshot.request.unwrap();
        session.respond(question.id, vec![ReplyChoice { indices: vec![0], text: String::new() }]).unwrap();
        until(&session, |s| s.ready && s.request.is_none() && !s.running);
        let changed = changes(&root);
        assert_ne!(changed, initial);
        assert!(changed.iter().any(|file| file.diff.contains("LastWriterWins")));
        session.detach();
        session.attach(waiting.id.clone(), false).unwrap();
        assert!(until(&session, |s| s.ready).request.is_none());
        let fresh = MobileClient::sample_workspace().unwrap();
        assert_eq!(changes(&fresh), initial);
        assert_ne!(root.public_key().unwrap(), fresh.public_key().unwrap());
    }

    #[test]
    fn sample_software_updates_install_runtimes_and_mu_and_restart_stale_agents() {
        let root = MobileClient::sample_workspace().unwrap();
        let offer = root.check_host_update().unwrap();
        assert_eq!(offer.available_count(), 3);
        assert_eq!(
            root.install_host_software(offer.clone(), Some("antigravity".into())).unwrap(),
            "Updater finished · Check again to verify"
        );
        assert_eq!(
            root.install_host_software(offer.clone(), Some("claude".into())).unwrap(),
            "Updater finished · Check again to verify"
        );
        assert_eq!(root.install_host_software(offer, None).unwrap(), "Updated");
        let summary = root.restart_stale_agents().unwrap();
        assert_eq!(summary, "Restarted 4 stale agents, 3 waiting for an answer (left paused)");
        let after = root.check_host_update().unwrap();
        assert_eq!(after.available_count(), 0);
    }
}
