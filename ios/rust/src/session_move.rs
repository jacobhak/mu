//! Moves an idle session between two direct SSH connections. This device carries every byte: each host answers only
//! its own `session_move` calls on a `mu host --stdio` stream of its own, and neither host connects to the other.

use std::sync::Arc;
use std::time::Duration;

use mu_front::migration::{METHOD, WIRE as MOVE_WIRE};
use serde_json::{Value, json};
use tokio::time::timeout;

use crate::lifecycle::{HostLink, Via};
use crate::settings::Duplex;
use crate::{CONNECT_TIMEOUT, MobileClient, MobileError, failed};

/// Chunks are 512 KiB on the host, so this bounds one move to 64 MiB of session history and workspace.
const MAX_CHUNKS: u64 = 128;
const CALL_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct MovedSession {
    pub id: String,
    pub title: String,
    /// The working directory on the destination, which holds the session's copy of the workspace.
    pub cwd: String,
    /// The source session is archived; false means it must be left alone, because it still exists there.
    pub source_archived: bool,
    pub notice: String,
}

struct Peer<'a> {
    client: &'a MobileClient,
    label: &'static str,
    link: Option<HostLink<Box<dyn Duplex>>>,
    version: String,
    profile: String,
}

impl<'a> Peer<'a> {
    fn open(client: &'a MobileClient, label: &'static str) -> Result<Self, MobileError> {
        let host = client.host()?;
        let link = client
            .runtime
            .block_on(async {
                timeout(CONNECT_TIMEOUT, async {
                    let stream: Box<dyn Duplex> = Box::new(host.connection.host_stream(&host.profile, None).await?);
                    HostLink::open(stream, Via::Host).await
                })
                .await
            })
            .map_err(|_| failed(format!("The {label} did not answer in time")))?
            .map_err(|e| failed(format!("The {label}: {e:#}")))?;
        if link.wire < MOVE_WIRE {
            return Err(failed(format!("Moving sessions needs host protocol {MOVE_WIRE} or later on the {label}")));
        }
        let version = link.version.clone();
        let profile = link.host["profile"].as_str().unwrap_or_default().to_owned();
        Ok(Self { client, label, link: Some(link), version, profile })
    }

    /// A refusal leaves the transfer available for rollback. A timeout or broken stream does not.
    fn call(&mut self, args: Value) -> Result<Value, MobileError> {
        let label = self.label;
        let _runtime = self.client.runtime.enter();
        let mut link = self.link.take().ok_or_else(|| failed(format!("The {label} connection is closed")))?;
        let answer = self.client.runtime.block_on(async {
            let result = timeout(CALL_TIMEOUT, link.call(METHOD, args)).await;
            (result, link)
        });
        match answer {
            (Ok(result), link) => {
                if !link.broken {
                    self.link = Some(link);
                }
                result.map_err(|e| failed(format!("The {label}: {e:#}")))
            }
            (Err(_), _) => Err(failed(format!("The {label} did not answer; it may have acted"))),
        }
    }

    fn close(mut self) {
        if let Some(link) = self.link.take() {
            self.client.runtime.block_on(link.close());
        }
    }
}

impl Drop for Peer<'_> {
    fn drop(&mut self) {
        // The SSH stream closes its channel on the runtime, so drop it there.
        let _runtime = self.client.runtime.enter();
        drop(self.link.take());
    }
}

#[uniffi::export]
impl MobileClient {
    /// Why the attached session cannot move now, or `None` when it is idle and under this device's control.
    pub fn move_blocker(&self) -> Option<String> {
        let s = self.snapshot();
        if !s.ready || s.paused || s.reconnecting {
            return Some("Connect to the session to move it.".into());
        }
        if !s.control {
            return Some("This device must control the session to move it.".into());
        }
        if s.session_path.is_empty() {
            return Some("There is no saved session to move yet.".into());
        }
        if s.running || s.sending || s.compacting || s.request.is_some() || s.approval.is_some() {
            return Some("Wait until the session is idle to move it.".into());
        }
        if !s.jobs.is_empty() || !s.queue.is_empty() || s.terminal.is_some() {
            return Some("End running jobs, terminals and queued messages to move it.".into());
        }
        match self.scheduled_prompts() {
            Ok(rows) if rows.is_empty() => None,
            Ok(_) => Some("Remove scheduled prompts to move it.".into()),
            Err(e) => Some(format!("Cannot check scheduled prompts: {e}")),
        }
    }

    /// Archive the source only after verification. Never restart it while the destination might be running.
    pub fn move_session(&self, destination: Arc<MobileClient>) -> Result<MovedSession, MobileError> {
        if let Some(why) = self.move_blocker() {
            return Err(failed(why));
        }
        let (from, to) = (self.host()?, destination.host()?);
        let endpoint = |h: &crate::Host| {
            let (name, port, user) = h.connection.endpoint();
            (name.to_owned(), port, user.to_owned(), h.profile.clone())
        };
        if endpoint(&from) == endpoint(&to) {
            return Err(failed("The session is already on this host. Choose another saved connection."));
        }
        let s = self.snapshot();
        let (path, cwd, title) = (s.session_path, s.cwd, s.title);
        let id = mu_base::live::id_of(std::path::Path::new(&path));
        if id.is_empty() || !id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') {
            return Err(failed("The session file name is not a session id"));
        }

        let mut dst = Peer::open(&destination, "destination")?;
        let mut src = Peer::open(self, "source")?;
        if !dst.version.is_empty() && !src.version.is_empty() && dst.version != src.version {
            return Err(failed("The two hosts run different mu versions. Update mu on both before moving."));
        }
        if dst.profile != src.profile {
            return Err(failed(
                "The two hosts use different mu profiles. Move between connections that share a profile name.",
            ));
        }
        let version = dst.call(json!({"op": "begin", "id": id}))?;

        // The source agent holds the session lock, so it stops before its files can be exported.
        self.stop_agent(id.clone())?;
        let mut installed = false;
        let moved = (|| {
            let meta = src.call(json!({"op": "export", "id": id, "version": version}))?;
            let chunks = meta["chunks"].as_u64().ok_or_else(|| failed("The source returned no chunk count"))?;
            if !(1..=MAX_CHUNKS).contains(&chunks) {
                return Err(failed(
                    "The session and its workspace are too large to move from a phone (64 MiB at most).",
                ));
            }
            for index in 0..chunks {
                let data = src.call(json!({"op": "read", "index": index}))?;
                dst.call(json!({"op": "write", "index": index, "data": data}))?;
            }
            let dir = dst.call(json!({"op": "install", "meta": meta}))?;
            installed = true;
            let dir = dir.as_str().ok_or_else(|| failed("The destination returned no directory"))?.to_owned();
            dst.call(json!({"op": "start"}))?;
            dst.call(json!({"op": "verify"}))?;
            Ok(dir)
        })();
        match moved {
            Ok(dir) => {
                let archived = src.call(json!({"op": "archive"})).is_ok();
                dst.close();
                src.close();
                let notice = if archived {
                    "The session now runs on the destination. The source copy is archived.".to_owned()
                } else {
                    "The session runs on the destination, but the source copy could not be archived. Do not resume both."
                        .to_owned()
                };
                Ok(MovedSession { id, title, cwd: dir, source_archived: archived, notice })
            }
            Err(error) => {
                let rolled_back = !installed || dst.call(json!({"op": "rollback"})).is_ok();
                dst.close();
                src.close();
                if !rolled_back {
                    return Err(failed(format!(
                        "{error}. The source was not archived. Check the destination before resuming the source; the agent may be running there."
                    )));
                }
                let recovery = if self.resume_session(path, cwd).is_ok() {
                    "The session is running again on the source."
                } else {
                    "Resume the session from the source's archive."
                };
                Err(failed(format!("{error}. {recovery}")))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Snapshot;

    fn until(client: &MobileClient, ready: impl Fn(&Snapshot) -> bool) -> Snapshot {
        let mut view = client.state.lock().unwrap().session.as_ref().unwrap().view.clone();
        client.runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(8), view.wait_for(ready)).await.unwrap().unwrap().clone()
        })
    }

    fn attached(root: &MobileClient, id: &str) -> Arc<MobileClient> {
        let session = root.session_client().unwrap();
        session.attach(id.into(), false).unwrap();
        until(&session, |s| s.ready && s.control);
        session
    }

    fn ids(client: &MobileClient) -> Vec<String> {
        client.agent_overview().unwrap().agents.into_iter().map(|a| a.id).collect()
    }

    #[test]
    fn an_idle_session_moves_through_this_device_and_the_source_is_archived() {
        let source = MobileClient::sample_workspace().unwrap();
        let destination = Arc::new(MobileClient::sample_staging_workspace().unwrap());
        assert!(ids(&destination).is_empty());
        let session = attached(&source, "history-audit");
        assert_eq!(session.move_blocker(), None);
        let moved = session.move_session(destination.clone()).unwrap();
        assert!(moved.source_archived, "{}", moved.notice);
        assert_eq!(ids(&destination), ["history-audit"]);
        assert!(!ids(&source).contains(&"history-audit".to_owned()));
        let overview = source.agent_overview().unwrap();
        assert!(overview.ended.iter().all(|e| e.id != "history-audit"), "archived sessions leave Recent");
        let moved_session = attached(&destination, "history-audit");
        assert!(moved_session.snapshot().rows.len() > 1, "history travelled");
    }

    #[test]
    fn a_busy_session_and_the_same_host_are_refused_before_anything_stops() {
        let source = MobileClient::sample_workspace().unwrap();
        let session = attached(&source, "history-audit");
        let same = Arc::new(MobileClient::sample_workspace().unwrap());
        let error = session.move_session(same).unwrap_err().to_string();
        assert!(error.contains("already on this host") || error.contains("Wait until"), "{error}");
        assert!(ids(&source).contains(&"history-audit".to_owned()), "the source is untouched");
        let detached = source.session_client().unwrap();
        assert!(detached.move_blocker().is_some());
    }

    #[test]
    fn failed_launch_only_restarts_the_source_after_confirmed_rollback() {
        for (title, restored) in [("refuse-start", true), ("refuse-start-and-rollback", false)] {
            let source = MobileClient::sample_workspace().unwrap();
            let destination = Arc::new(MobileClient::sample_staging_workspace().unwrap());
            let session = attached(&source, "history-audit");
            session.run_slash(format!("/rename {title}"), session.snapshot().cwd).unwrap();
            until(&session, |s| s.title == title);
            let error = session.move_session(destination.clone()).unwrap_err().to_string();
            assert!(error.contains("launch refused"), "{error}");
            assert_eq!(error.contains("running again on the source"), restored, "{error}");
            assert_eq!(ids(&source).contains(&"history-audit".to_owned()), restored, "{error}");
            if !restored {
                assert!(error.contains("Check the destination before resuming"), "{error}");
            }
        }
    }

    #[test]
    fn a_destination_that_refuses_the_install_leaves_the_source_running_again() {
        let source = MobileClient::sample_workspace().unwrap();
        let destination = Arc::new(MobileClient::sample_staging_workspace().unwrap());
        let session = attached(&source, "history-audit");
        let cwd = session.snapshot().cwd;
        session.run_slash("/rename unmovable".into(), cwd).unwrap();
        until(&session, |s| s.title.contains("unmovable"));
        let error = session.move_session(destination.clone()).unwrap_err().to_string();
        assert!(error.contains("no room"), "{error}");
        assert!(error.contains("running again on the source"), "{error}");
        assert!(ids(&destination).is_empty());
        assert!(ids(&source).contains(&"history-audit".to_owned()));
    }
}
