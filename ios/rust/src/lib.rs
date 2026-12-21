mod agent_message;
mod branch;
mod context_inspection;
mod conversation;
#[cfg(any(test, feature = "demo"))]
mod demo;
mod diagnostics;
mod download;
mod github;
mod highlight;
mod host_update;
mod inspect;
mod lifecycle;
mod live_host;
mod live_jobs;
mod membership;
mod onboarding;
mod plans;
mod presentations;
mod push;
mod schedule;
mod session_move;
mod settings;
mod settings_accounts;
mod settings_agent;
mod settings_dependencies;
mod settings_mcp;
mod settings_memory;
mod settings_models;
mod settings_permissions;
mod settings_remotes;
mod settings_web;
mod ssh;
mod supervision;
mod terminal;
mod theme;
mod tools;
mod unlock;
mod upload;
mod wire;
mod work_inspection;

#[cfg(test)]
mod agent_test;
#[cfg(test)]
mod capability;
#[cfg(test)]
mod live_test;
#[cfg(test)]
mod parity;

use russh::keys::{Algorithm, PrivateKey, ssh_key::LineEnding};
use zeroize::Zeroizing;

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::runtime::Runtime;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::timeout;

uniffi::setup_scaffolding!();

#[derive(Clone, Debug, uniffi::Record)]
pub struct Agent {
    pub id: String,
    pub title: String,
    pub cwd: String,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Row {
    pub role: String,
    pub text: String,
    /// The call a `tool` row stands for; its `text` is the one-line form of it.
    pub tool: Option<tools::ToolRun>,
    /// The images a `user` row's prompt carried.
    pub images: Vec<TranscriptImage>,
    /// Unix milliseconds, when the agent reports timing; for a `thinking` row, when this client saw it begin.
    pub started_ms: Option<i64>,
    /// Final elapsed milliseconds, not a local estimate.
    pub duration_ms: Option<u64>,
    /// The agent's working directory when this reply was received, if known.
    #[uniffi(default = None)]
    pub source_cwd: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, uniffi::Record)]
pub struct TranscriptImage {
    /// The hash the agent's host stores the image under, for `transcript_image`; empty when there is none.
    pub blob: String,
    /// The bytes of a small image that arrived inline; empty means load them by `blob`.
    pub data: Vec<u8>,
}

impl Row {
    pub(crate) fn text(role: &str, text: impl Into<String>) -> Self {
        Self {
            role: role.into(),
            text: text.into(),
            tool: None,
            images: Vec::new(),
            started_ms: None,
            duration_ms: None,
            source_cwd: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Approval {
    pub id: u64,
    pub text: String,
    /// The approval needs a one-time secret, which `approve_with_secret` sends.
    pub secret: Option<SecretPrompt>,
}

/// What a command's secret is for, as the agent says; never the secret itself.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct SecretPrompt {
    pub label: String,
    pub env: String,
    pub cwd: String,
    pub host: String,
}

#[derive(Clone, Debug, Default, PartialEq, uniffi::Record)]
pub struct Snapshot {
    /// Changes with every new connection of an attachment.
    pub connection_generation: u64,
    pub rows: Vec<Row>,
    pub approval: Option<Approval>,
    pub status: String,
    /// The connection dropped and is being reopened; the transcript is the last one read.
    pub reconnecting: bool,
    /// The app is in the background: the connection is closed until `resume`.
    pub paused: bool,
    pub control: bool,
    pub ready: bool,
    pub running: bool,
    /// Unix milliseconds for the last known running turn, including while reconnecting.
    pub turn_started_ms: Option<i64>,
    pub compacting: bool,
    pub sending: bool,
    pub queue: Vec<String>,
    pub jobs: Vec<String>,
    pub request: Option<wire::Request>,
    /// The model's name and `provider/model` id, as the agent last reported them; empty until it has.
    pub model: String,
    pub model_id: String,
    /// The model takes thinking levels; `thinking` is the current one (`off`, `low`, …).
    pub reasoning: bool,
    pub thinking: String,
    /// The model takes the `persistent` level.
    pub persistent: bool,
    /// The session's own tool-permission mode (`ask`, `edits`, `yolo`); empty until the agent has reported.
    pub permissions: String,
    /// The agent's active mode, such as `plan`; empty when none is on.
    pub mode: String,
    /// The last turn failed or was aborted and nothing has run since: `/retry` applies.
    pub can_retry: bool,
    /// An HTTP request is active on this connection, not a tool or a runtime turn.
    pub request_active: bool,
    /// The session file on the agent's host, once the agent has said.
    pub session_path: String,
    pub session_id: String,
    pub title: String,
    pub cwd: String,
    /// Estimated size of the next model input, rather than total usage across the session.
    pub context_tokens: Option<u64>,
    pub context_window: u32,
    /// Session spend in US dollars, when reported by the host.
    pub cost: f64,
    /// Descendant subagent spend in US dollars, when reported by the host.
    pub subagent_cost: f64,
    pub can_take_queued: bool,
    /// The pull requests linked to the session, oldest link first.
    pub pr_links: Vec<PrLinkRow>,
    /// The host's row of this session as it last pushed it; absent until it changes and on older hosts.
    pub session_row: Option<membership::SessionRow>,
    /// A stored conversation being read: no agent is attached and nothing was started.
    pub cold: bool,

    pub restored_drafts: Vec<RestoredDraft>,
    /// Stored conversation exists before the first row; the token for `load_earlier`.
    pub earlier: Option<String>,
    pub history_preview: Option<String>,
    /// Every job the agent reports, running ones first; `jobs` is the one-line form of the running ones.
    pub job_details: Vec<JobDetail>,
    /// The agent's todo list as it last reported it; empty when it keeps none.
    pub todo: Vec<TodoPhase>,
    /// The terminal of a bash call on a pty, from when the agent offers it until `terminal_dismiss`.
    pub terminal: Option<terminal::TerminalState>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize, uniffi::Record)]
pub struct PrLinkRow {
    /// `owner/name`.
    pub repo: String,
    pub number: u64,
    pub url: String,
}

impl From<&mu_base::prlink::PrLink> for PrLinkRow {
    fn from(link: &mu_base::prlink::PrLink) -> Self {
        Self { repo: format!("{}/{}", link.owner, link.name), number: link.number, url: link.url.clone() }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PasteRange {
    pub start: u32,
    pub end: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct RestoredDraft {
    pub id: u64,
    pub text: String,
    pub images: Vec<TranscriptImage>,
    pub pasted: Vec<PasteRange>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct TodoPhase {
    pub name: String,
    pub tasks: Vec<TodoTask>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct TodoTask {
    pub content: String,
    /// `pending`, `in_progress`, `completed`, `abandoned` or `blocked`.
    pub status: String,
    pub blocker: String,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct JobDetail {
    pub name: String,
    /// `bash`, or the subagent's agent name.
    pub kind: String,
    pub is_subagent: bool,
    /// `queued`, `running`, `done` or `failed`.
    pub state: String,
    pub task: String,
    /// The newest line of output, or the subagent's last step.
    pub output: String,
    /// How a finished bash job ended.
    pub note: String,
    pub model: String,
    pub ports: Vec<u16>,
    pub tools: u32,
    /// Unix seconds.
    pub started: i64,
    /// Unix milliseconds.
    pub started_ms: Option<i64>,
    /// Final elapsed milliseconds, when the host recorded the job's end.
    pub duration_ms: Option<u64>,
    /// What this subagent's own session has spent in US dollars, when known.
    pub cost: Option<f64>,
    /// The newest lines of a bash job's output, oldest first; empty for a subagent and until the job prints.
    pub tail: Vec<String>,
    /// A finished subagent's result, first line.
    pub result: String,
}

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum MobileError {
    #[error("{message}")]
    Failed { message: String },
}

fn failed(message: impl std::fmt::Display) -> MobileError {
    MobileError::Failed { message: message.to_string() }
}

struct Host {
    connection: ssh::Connection,
    profile: String,
    /// Learned from the first lifecycle call, so that an older host is not asked again on every refresh.
    predates_lifecycle: AtomicBool,
}

const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

impl Host {
    async fn run(
        &self,
        id: String,
        take: bool,
        input: mpsc::Receiver<wire::Action>,
        state: watch::Sender<Snapshot>,
    ) -> anyhow::Result<()> {
        let view = state.subscribe();
        let connect = |hello| {
            let path = &view.borrow().session_path;
            let id = if path.is_empty() { id.clone() } else { mu_base::live::id_of(std::path::Path::new(path)) };
            async move {
                let command = ssh::attach_command(&self.profile, &id)?;
                timeout(CONNECT_TIMEOUT, self.connection.stream(command, Some(hello))).await?
            }
        };
        wire::run(connect, take, input, state).await
    }
}

struct Session {
    task: JoinHandle<()>,
    input: mpsc::Sender<wire::Action>,
    view: watch::Receiver<Snapshot>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[derive(Default)]
struct ClientState {
    host: Option<Arc<Host>>,
    session: Option<Session>,
    /// When the last active presence pulse went out on the current attachment.
    pulsed: Option<std::time::Instant>,
}

/// Active pulses closer together than this are dropped.
const PRESENCE_THROTTLE: Duration = Duration::from_secs(1);

#[derive(uniffi::Object)]
pub struct MobileClient {
    state: Mutex<ClientState>,
    identity: Arc<ssh::Identity>,
    runtime: Arc<Runtime>,
}

impl MobileClient {
    fn host(&self) -> Result<Arc<Host>, MobileError> {
        self.state.lock().unwrap().host.clone().ok_or_else(|| failed("Choose a host first"))
    }

    fn with_identity(identity: ssh::Identity) -> Result<Self, MobileError> {
        let runtime =
            tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().map_err(failed)?;
        Ok(Self { state: Mutex::default(), identity: Arc::new(identity), runtime: Arc::new(runtime) })
    }

    fn control_session(&self, action: wire::Action) -> Result<watch::Receiver<Snapshot>, MobileError> {
        let state = self.state.lock().unwrap();
        let session = state.session.as_ref().ok_or_else(|| failed("Detached"))?;
        if session.task.is_finished() {
            return Err(failed("The session has ended"));
        }
        session.input.try_send(action).map_err(|_| failed("Session busy or ended"))?;
        Ok(session.view.clone())
    }

    fn submit(&self, action: wire::Action) -> Result<(), MobileError> {
        let state = self.state.lock().unwrap();
        let session = state.session.as_ref().ok_or_else(|| failed("Detached"))?;
        let view = session.view.borrow();
        if !view.ready || !view.control {
            return Err(failed("Not in control of a connected session"));
        }
        if let wire::Action::Approve(id, _) | wire::Action::ApproveWithSecret(id, _) = &action
            && view.approval.as_ref().map(|a| a.id) != Some(*id)
        {
            return Err(failed("This approval is no longer pending"));
        }
        session.input.try_send(action).map_err(|_| failed("Session busy or disconnected"))
    }
}

#[uniffi::export]
impl MobileClient {
    #[uniffi::constructor]
    pub fn new() -> Result<Self, MobileError> {
        Self::with_identity(ssh::Identity::generate().map_err(failed)?)
    }

    #[uniffi::constructor]
    pub fn from_key(data: Vec<u8>, passphrase: Option<String>) -> Result<Self, MobileError> {
        let data = Zeroizing::new(data);
        let passphrase = Zeroizing::new(passphrase.unwrap_or_default());
        if data.len() > 64 * 1024 {
            return Err(failed("SSH key exceeds 64 KiB"));
        }
        let key = PrivateKey::from_openssh(data.as_slice()).map_err(|_| failed("Invalid OpenSSH private key"))?;
        let key = if key.is_encrypted() {
            key.decrypt(passphrase.as_bytes()).map_err(|_| failed("Could not unlock SSH key"))?
        } else {
            key
        };
        if key.algorithm() != Algorithm::Ed25519 {
            return Err(failed("Choose an Ed25519 OpenSSH key"));
        }
        Self::with_identity(ssh::Identity::from_key(key))
    }

    pub fn private_key(&self) -> Result<Vec<u8>, MobileError> {
        let key = self.identity.key().to_openssh(LineEnding::LF).map_err(|_| failed("Could not encode SSH key"))?;
        Ok(key.as_bytes().to_vec())
    }

    pub fn public_key(&self) -> Result<String, MobileError> {
        self.identity.public_key().map_err(failed)
    }

    pub fn connect(
        &self,
        host: String,
        port: u16,
        user: String,
        pin: String,
        profile: String,
    ) -> Result<lifecycle::Overview, MobileError> {
        let connection = ssh::Connection::new(self.identity.clone(), host, port, user, pin);
        let host = Arc::new(Host { connection, profile, predates_lifecycle: AtomicBool::default() });
        *self.state.lock().unwrap() = ClientState::default();
        let agents = self
            .runtime
            .block_on(async { timeout(CONNECT_TIMEOUT, host.connection.list(&host.profile)).await })
            .map_err(|_| failed("SSH discovery timed out"))?
            .map_err(failed)?;
        self.state.lock().unwrap().host = Some(host);
        Ok(agents)
    }

    pub fn attach(&self, id: String, take: bool) -> Result<(), MobileError> {
        let mut state = self.state.lock().unwrap();
        let host = state.host.clone().ok_or_else(|| failed("Choose a host first"))?;
        state.session = None;
        state.pulsed = None;
        // Every attachment owns a fresh channel pair. A late event from the previous
        // connection cannot update the new transcript or consume its actions.
        let (input, actions) = mpsc::channel(16);
        let (output, mut view) = watch::channel(Snapshot { status: "connecting".into(), ..Default::default() });
        view.mark_changed();
        let task = self.runtime.spawn(async move {
            let result = host.run(id, take, actions, output.clone()).await;
            output.send_modify(|s| {
                s.reconnecting = false;
                s.paused = false;
                s.ready = false;
                s.control = false;
                s.approval = None;
                s.request = None;
                s.request_active = false;
                s.running = false;
                s.status = match result {
                    Ok(()) => "Detached".into(),
                    Err(error) => format!("Disconnected: {error:#}"),
                };
            });
        });
        state.session = Some(Session { task, input, view });
        Ok(())
    }

    /// Reads the stored conversation at `path` on the host without starting or attaching to an agent. The
    /// transcript pages with `load_earlier` and `load_tool_result`; sending takes `resume_session` and `attach`.
    pub fn attach_cold(&self, path: String, title: String, cwd: String) -> Result<(), MobileError> {
        let mut state = self.state.lock().unwrap();
        let host = state.host.clone().ok_or_else(|| failed("Choose a host first"))?;
        state.session = None;
        let (input, actions) = mpsc::channel(16);
        let (output, mut view) = watch::channel(Snapshot { status: "connecting".into(), ..Default::default() });
        view.mark_changed();
        let task = self.runtime.spawn(async move {
            let load = async {
                let args = serde_json::json!({
                    "session": path, "upto": null, "budget": mu_front::limits::PAGE_BYTES,
                    "timings": true, "compact": true, "usage": true,
                });
                let answer = lifecycle::host_call(&host, mu_front::host::history::HISTORY_PAGE, args).await?;
                Ok(serde_json::from_value::<mu_front::host::history::Page>(answer)?)
            };
            let result = wire::run_cold(path.clone(), title, cwd, load, actions, output.clone()).await;
            output.send_modify(|s| {
                s.ready = false;
                if let Err(error) = result {
                    s.status = format!("Disconnected: {error:#}");
                } else {
                    s.status = "Detached".into();
                }
            });
        });
        state.session = Some(Session { task, input, view });
        Ok(())
    }

    pub fn snapshot(&self) -> Snapshot {
        self.state
            .lock()
            .unwrap()
            .session
            .as_ref()
            .map(|s| s.view.borrow().clone())
            .unwrap_or_else(|| Snapshot { status: "Detached".into(), ..Default::default() })
    }

    pub fn changed_snapshot(&self) -> Option<Snapshot> {
        let mut state = self.state.lock().unwrap();
        let view = state.session.as_mut()?.view.borrow_and_update();
        view.has_changed().then(|| view.clone())
    }

    /// Wake the UI on link transitions without polling the full transcript faster while streaming.
    pub async fn wait_for_link_change(&self, ready: bool) -> bool {
        let Some(mut view) = self.state.lock().unwrap().session.as_ref().map(|s| s.view.clone()) else {
            return false;
        };
        view.wait_for(|s| s.ready != ready).await.is_ok()
    }

    pub fn prompt(&self, text: String) -> Result<(), MobileError> {
        self.submit_message(text, Vec::new(), false)
    }

    pub fn approve(&self, id: u64, allow: bool) -> Result<(), MobileError> {
        self.submit(wire::Action::Approve(id, allow))
    }

    /// Allows the pending approval `id` once with the secret it asked for. The secret is sent and not kept.
    pub fn approve_with_secret(&self, id: u64, secret: Vec<u8>) -> Result<(), MobileError> {
        let secret = Zeroizing::new(secret);
        let text = std::str::from_utf8(&secret).map_err(|_| failed("The secret is not text"))?;
        self.submit(wire::Action::ApproveWithSecret(id, wire::SecretText::new(text.to_owned())))
    }

    /// The app leaves the foreground: detach from the agent and keep what is on screen. Never forces control.
    pub fn suspend(&self) -> Result<(), MobileError> {
        // The next queued resume must not mistake the old ready snapshot for a fresh attachment.
        let mut view = self.control_session(wire::Action::Suspend)?;
        self.runtime.block_on(async {
            view.wait_for(|s| s.paused).await.map(drop).map_err(|_| failed("The session has ended"))
        })
    }

    /// The app is back: reconnect without taking control. Fails when the session already ended.
    pub fn resume(&self) -> Result<(), MobileError> {
        self.control_session(wire::Action::Resume).map(drop)
    }

    /// The person is at this session (`true`: focus or a real interaction) or left it (`false`: blur). Sent only
    /// from a connection in control; an observer, a closed link or an agent below wire 61 sends nothing. Active
    /// pulses are throttled to one a second.
    pub fn presence(&self, active: bool) {
        let mut state = self.state.lock().unwrap();
        let now = std::time::Instant::now();
        if active && state.pulsed.is_some_and(|at| now.duration_since(at) < PRESENCE_THROTTLE) {
            return;
        }
        let Some(session) = state.session.as_ref() else { return };
        let view = session.view.borrow();
        if !view.ready || !view.control {
            return;
        }
        let sent = session.input.try_send(wire::Action::Presence(active)).is_ok();
        drop(view);
        if sent {
            state.pulsed = active.then_some(now);
        }
    }

    pub fn detach(&self) {
        self.state.lock().unwrap().session = None;
    }

    pub fn disconnect(&self) {
        *self.state.lock().unwrap() = ClientState::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polling_delivers_each_update_once_including_the_final_disconnect() {
        let client = MobileClient::new().unwrap();
        let (output, view) = watch::channel(Snapshot::default());
        let (input, _actions) = mpsc::channel(1);
        let task = client.runtime.spawn(std::future::pending());
        client.state.lock().unwrap().session = Some(Session { task, input, view });
        assert!(client.changed_snapshot().is_none());
        output.send_modify(|s| s.rows.push(Row::text("assistant", "hello")));
        assert_eq!(client.changed_snapshot().unwrap().rows[0].text, "hello");
        assert!(client.changed_snapshot().is_none());
        output.send_modify(|s| s.status = "Detached".into());
        drop(output);
        assert_eq!(client.changed_snapshot().unwrap().status, "Detached");
        assert!(client.changed_snapshot().is_none());
    }

    #[test]
    fn a_session_ending_before_it_takes_the_message_returns_a_send_error() {
        let client = MobileClient::new().unwrap();
        let (_output, view) = watch::channel(Snapshot { ready: true, control: true, ..Snapshot::default() });
        let (input, mut actions) = mpsc::channel(1);
        let task = client.runtime.spawn(async move {
            drop(actions.recv().await.unwrap());
        });
        client.state.lock().unwrap().session = Some(Session { task, input, view });
        assert!(client.prompt("keep this draft".into()).is_err());
    }

    #[test]
    fn presence_pulses_only_from_a_controlling_ready_session_and_active_ones_are_throttled() {
        let client = MobileClient::new().unwrap();
        let (output, view) = watch::channel(Snapshot::default());
        let (input, mut actions) = mpsc::channel(8);
        let task = client.runtime.spawn(std::future::pending());
        client.state.lock().unwrap().session = Some(Session { task, input, view });
        let sent = |actions: &mut mpsc::Receiver<wire::Action>| match actions.try_recv() {
            Ok(wire::Action::Presence(active)) => Some(active),
            Ok(_) => panic!("only presence is expected"),
            Err(_) => None,
        };

        client.presence(true);
        assert_eq!(sent(&mut actions), None, "not ready");
        output.send_modify(|s| s.ready = true);
        client.presence(true);
        assert_eq!(sent(&mut actions), None, "an observer sends no pulse");
        output.send_modify(|s| s.control = true);
        client.presence(true);
        assert_eq!(sent(&mut actions), Some(true));
        client.presence(true);
        assert_eq!(sent(&mut actions), None, "throttled");
        client.presence(false);
        assert_eq!(sent(&mut actions), Some(false), "blur is never throttled");
        client.presence(true);
        assert_eq!(sent(&mut actions), Some(true), "a new focus pulses at once");
        client.state.lock().unwrap().pulsed = Some(std::time::Instant::now() - PRESENCE_THROTTLE);
        client.presence(true);
        assert_eq!(sent(&mut actions), Some(true), "after the interval");
    }

    #[test]
    fn detached_client_cannot_submit_or_take_over() {
        let client = MobileClient::new().unwrap();
        assert!(client.attach("session".into(), true).is_err());
        assert!(client.prompt("hello".into()).is_err());
        assert!(client.approve(1, true).is_err());
        assert!(!client.snapshot().ready);
        assert!(client.changed_snapshot().is_none());
    }

    #[test]
    fn importing_a_saved_or_encrypted_key_preserves_the_public_identity() {
        let client = MobileClient::new().unwrap();
        let public = client.public_key().unwrap();
        let saved = MobileClient::from_key(client.private_key().unwrap(), None).unwrap();
        assert_eq!(saved.public_key().unwrap(), public);
        let encrypted = client.identity.key().encrypt(&mut rand::rng(), b"test-only").unwrap();
        let data = encrypted.to_openssh(LineEnding::LF).unwrap();
        assert!(MobileClient::from_key(data.as_bytes().to_vec(), Some("wrong".into())).is_err());
        let imported = MobileClient::from_key(data.as_bytes().to_vec(), Some("test-only".into())).unwrap();
        assert_eq!(imported.public_key().unwrap(), public);
        assert!(MobileClient::from_key(vec![0; 65537], None).is_err());
    }

    #[test]
    fn freshly_generated_keys_are_distinct() {
        let client = MobileClient::new().unwrap();
        let key = client.public_key().unwrap();
        assert!(key.starts_with("ssh-ed25519 "));
        assert_eq!(key, client.public_key().unwrap());
        assert_ne!(key, MobileClient::new().unwrap().public_key().unwrap());
    }
}
