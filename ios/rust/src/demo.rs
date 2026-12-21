//! The simulator's sample host speaks SSH over a private memory stream. No listener, shell or network fallback.
mod presentations;
mod scenarios;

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
        let mut client = Self::new()?;
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).map_err(failed)?;
        let pin = key.public_key().fingerprint(HashAlg::Sha256).to_string();
        Arc::get_mut(&mut client.identity).unwrap().sample = Some(Sample {
            runtime: client.runtime.handle().clone(),
            config: Arc::new(server::Config { keys: vec![key], ..Default::default() }),
            workspace: Workspace::default(),
        });
        let connection =
            crate::ssh::Connection::new(client.identity.clone(), "sample.invalid".into(), 0, "demo".into(), pin);
        client.state.lock().unwrap().host =
            Some(Arc::new(crate::Host { connection, profile: "demo".into(), route: crate::Route::Direct }));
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
mod tests {
    use super::*;
    use crate::{Snapshot, wire::ReplyChoice};
    use std::time::Duration;

    fn until(client: &MobileClient, ready: impl Fn(&Snapshot) -> bool) -> Snapshot {
        let mut view = client.state.lock().unwrap().session.as_ref().unwrap().view.clone();
        client.runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(8), view.wait_for(ready))
                .await
                .expect("sample did not advance")
                .expect("sample disconnected")
                .clone()
        })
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
        let started = root.start_agent(cwd.clone()).unwrap();
        root.stop_agent(started.id).unwrap();
        let files = root.outline(cwd.clone()).unwrap();
        let readme = files.iter().find(|f| f.name == "README.md").unwrap();
        assert!(root.read_file(readme.path.clone()).unwrap().text.unwrap().contains("Notes"));
        assert!(root.usage().unwrap().replies > 0);
        assert!(root.model_choices(cwd).unwrap().len() >= 2);
    }

    #[test]
    fn sample_lists_every_model_and_command_and_switches_mode() {
        let root = MobileClient::sample_workspace().unwrap();
        let session = root.session_client().unwrap();
        session.attach("release-docs".into(), false).unwrap();
        until(&session, |s| s.ready);
        let models = session.model_choices(String::new()).unwrap();
        assert!(models.len() > 40, "the whole catalogue is listed, not a prefix: {}", models.len());
        session.set_model("lab/model-57".into()).unwrap();
        assert_eq!(until(&session, |s| s.model_id == "lab/model-57").model, "Lab 57");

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
}
