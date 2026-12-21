//! Loopback-only test server. Match literal commands and return scripted data; never execute a shell.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use mu_base::events::{
    AgentEvent, Answer, Artifact, ArtifactKind, AskOption, AskQuestion, Command, JobKind, StatusSnapshot,
    SubagentState, SubagentStatus,
};
use mu_base::models::Thinking;
use mu_base::permissions::{ApprovalDecision, ApprovalRequest, ApprovalScope, SecretRequest};
use mu_base::wire::{
    AgentLine, ClientLine, History, MIN_WIRE, Role, SNAPSHOT_PAGE, SNAPSHOT_WIRE, SnapshotPage, WIRE, WireCommand,
    WireEvent, event_line, from_line, to_line,
};
use russh::keys::{Algorithm, HashAlg, PrivateKey};
use russh::server::{self, Auth, Server as _, Session, VerifiedPublicKey};
use russh::{Channel, ChannelId};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

const USER: &str = "smoke";
const AGENT: &str = "test1";
const PROMPT: &str = "hello from smoke test";
const APPROVAL_ID: u64 = 42;
const ARTIFACT_ASK_ID: u64 = 44;
/// What the gateway's source printed as the way to open the agent it started.
const GATEWAY_ATTACH: &str = "gw-open devbox gw1";
const MAX_LINE: usize = 1 << 20;
/// Two agents of the `split` profile that answer every prompt with their own name, for the side-by-side journey.
const SPLIT_LIST: &str = "mu --profile 'split' agent list --json --mobile";
const SPLIT_HOST: &str = "mu --profile 'split' host --stdio";
const SPLIT_AGENTS: [(&str, &str); 2] = [
    ("echo-a", "mu --profile 'split' attach --stdio 'echo-a'"),
    ("echo-b", "mu --profile 'split' attach --stdio 'echo-b'"),
];
/// Three agents of the `resume` profile: one whose link drops after unreceipted messages, one that asks for a secret
/// and one on an older host that refuses a second controller with `Busy` and admits an observer.
const RESUME_LIST: &str = "mu --profile 'resume' agent list --json --mobile";
const RESUME_HOST: &str = "mu --profile 'resume' host --stdio";
const RESUME_AGENTS: [(&str, &str); 3] = [
    ("keep-1", "mu --profile 'resume' attach --stdio 'keep-1'"),
    ("keep-2", "mu --profile 'resume' attach --stdio 'keep-2'"),
    ("keep-3", "mu --profile 'resume' attach --stdio 'keep-3'"),
];
const RESUME_TOKEN: &str = "proc-smoke-1";
/// A synthetic, disposable value: it exists only in this test.
const SMOKE_SECRET: &str = "synthetic-smoke-secret-0042";

#[tokio::main]
async fn main() -> Result<()> {
    let host_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).context("generate host key")?;
    let pin = host_key.public_key().fingerprint(HashAlg::Sha256);
    let config = Arc::new(server::Config {
        keys: vec![host_key],
        auth_rejection_time: Duration::from_millis(50),
        auth_rejection_time_initial: Some(Duration::ZERO),
        max_auth_attempts: 3,
        ..Default::default()
    });
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.context("bind loopback")?;
    let mut port = listener.local_addr()?.port();
    if let Ok(ms) = std::env::var("MU_SMOKE_RTT_MS") {
        let delay = Duration::from_secs_f64(ms.parse::<f64>()? / 2000.0);
        let relay = TcpListener::bind(("127.0.0.1", 0)).await?;
        let target = port;
        port = relay.local_addr()?.port();
        tokio::spawn(async move {
            while let Ok((app, _)) = relay.accept().await {
                let Ok(host) = tokio::net::TcpStream::connect(("127.0.0.1", target)).await else { break };
                let _ = app.set_nodelay(true);
                let _ = host.set_nodelay(true);
                let (ar, aw) = app.into_split();
                let (hr, hw) = host.into_split();
                tokio::spawn(forward(ar, hw, delay));
                tokio::spawn(forward(hr, aw, delay));
            }
        });
    }
    println!("{port} {pin}");
    use std::io::Write as _;
    std::io::stdout().flush()?;
    Host::default().run_on_socket(config, &listener).await.context("serve")
}

/// Delay by arrival time, not by chunk count: a burst still takes one trip.
async fn forward(
    mut reader: tokio::net::tcp::OwnedReadHalf,
    mut writer: tokio::net::tcp::OwnedWriteHalf,
    delay: Duration,
) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (tx, mut rx) = mpsc::channel(128);
    let receive = async move {
        let mut buf = [0; 16384];
        while let Ok(n) = reader.read(&mut buf).await {
            if n == 0 || tx.send((tokio::time::Instant::now() + delay, buf[..n].to_vec())).await.is_err() {
                break;
            }
        }
    };
    let send = async move {
        while let Some((at, bytes)) = rx.recv().await {
            tokio::time::sleep_until(at).await;
            if writer.write_all(&bytes).await.is_err() {
                break;
            }
        }
    };
    tokio::join!(receive, send);
}

#[derive(Clone, Default)]
struct Host {
    resume: Arc<Mutex<Resume>>,
}

/// What the resuming agent remembers across the connections of one client, as a running agent does.
#[derive(Default)]
struct Resume {
    client: Option<String>,
    /// The three prompts in order, as seen by the agent even when the receipts do not make it back.
    history: Vec<String>,
    /// Messages the agent enqueued without sending a receipt: their ids and text.
    unreceipted: Vec<(u64, String)>,
}

impl server::Server for Host {
    type Handler = Conn;
    fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Conn {
        Conn { stdin: HashMap::new(), resume: self.resume.clone() }
    }
}

struct Conn {
    /// Client bytes for the script of each attach channel; dropped on EOF.
    stdin: HashMap<ChannelId, mpsc::Sender<Vec<u8>>>,
    resume: Arc<Mutex<Resume>>,
}

impl server::Handler for Conn {
    type Error = russh::Error;

    async fn auth_publickey(&mut self, user: &str, _: VerifiedPublicKey<'_>) -> Result<Auth, Self::Error> {
        Ok(if user == USER { Auth::Accept } else { Auth::reject() })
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

    async fn shell_request(&mut self, channel: ChannelId, session: &mut Session) -> Result<(), Self::Error> {
        session.channel_failure(channel)
    }

    async fn exec_request(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let handle = session.handle();
        let command = unscoped(std::str::from_utf8(data).unwrap_or(""));
        trace(match command {
            "mu --profile 'terminals' agent list --json --mobile" | RESUME_LIST => "list",
            "mu --profile 'terminals' host --stdio" => "host",
            cmd if RESUME_AGENTS.iter().any(|(_, attach)| *attach == cmd) => "attach",
            cmd if cmd.ends_with(" --watch-states") => "workspace poll",
            RESUME_HOST => "host",
            cmd if cmd.ends_with(" --sources") => "gateway",
            _ => "unexpected command",
        })?;
        let watch = command.ends_with(" --watch-states");
        let command = command.strip_suffix(" --watch-states").unwrap_or(command);
        match command {
            cmd @ ("mu agent list --json --mobile"
            | "mu --profile 'terminals' agent list --json --mobile"
            | SPLIT_LIST
            | RESUME_LIST) => {
                session.channel_success(channel)?;
                let rows = match cmd {
                    SPLIT_LIST => vec![("echo-a", "Alpha", "idle"), ("echo-b", "Beta", "waiting")],
                    RESUME_LIST => {
                        vec![("keep-1", "Resume", "idle"), ("keep-2", "Secret", "idle"), ("keep-3", "Legacy", "idle")]
                    }
                    "mu agent list --json --mobile" => Vec::new(),
                    _ => vec![("test1", "Review deployment logs", "waiting")],
                };
                let agents: Vec<_> = rows
                    .into_iter()
                    .map(|(id, title, state)| {
                        let kind = if id == "test1" { "tui" } else { "agent" };
                        let cwd = match id {
                            "echo-a" => "/home/smoke/alpha",
                            "echo-b" => "/home/smoke/beta",
                            _ => "/home/smoke/work",
                        };
                        let mut row = serde_json::json!({"id":id,"title":title,"cwd":cwd,"state":state});
                        if !watch {
                            row["kind"] = kind.into();
                        }
                        row
                    })
                    .collect();
                tokio::spawn(async move {
                    let mut reply = serde_json::json!({"agents":agents});
                    if !watch {
                        reply["sources"] = true.into();
                    }
                    let _ = send(&handle, channel, reply.to_string()).await;
                    finish(&handle, channel, 0).await;
                });
            }
            cmd if RESUME_AGENTS.iter().any(|(_, attach)| *attach == cmd) => {
                let agent = RESUME_AGENTS.iter().find(|(_, attach)| *attach == cmd).map_or("", |(name, _)| name);
                session.channel_success(channel)?;
                let (tx, rx) = mpsc::channel(64);
                self.stdin.insert(channel, tx);
                let resume = self.resume.clone();
                tokio::spawn(async move {
                    let code = match resume_script(rx, &handle, channel, agent, resume).await {
                        Ok(()) => 0,
                        Err(e) => {
                            eprintln!("smoke-host: {e:#}");
                            1
                        }
                    };
                    finish(&handle, channel, code).await;
                });
            }
            cmd if SPLIT_AGENTS.iter().any(|(_, attach)| *attach == cmd) => {
                let agent = SPLIT_AGENTS.iter().find(|(_, attach)| *attach == cmd).map_or("", |(name, _)| name);
                session.channel_success(channel)?;
                let (tx, rx) = mpsc::channel(64);
                self.stdin.insert(channel, tx);
                tokio::spawn(async move {
                    let code = match echo_script(rx, &handle, channel, agent).await {
                        Ok(()) => 0,
                        Err(e) => {
                            eprintln!("smoke-host: {e:#}");
                            1
                        }
                    };
                    finish(&handle, channel, code).await;
                });
            }
            "cd -- '/home/smoke/work/' && mu agent --detach --mobile --owner ios" => {
                session.channel_success(channel)?;
                tokio::spawn(async move {
                    let started = serde_json::json!({"id":AGENT,"cwd":"/home/smoke/work"});
                    let _ = send(&handle, channel, started.to_string()).await;
                    finish(&handle, channel, 0).await;
                });
            }
            cmd @ ("mu host --stdio"
            | "mu host --stdio --sources"
            | "mu --profile 'terminals' host --stdio"
            | "mu --profile 'terminals' host --stdio --sources"
            | SPLIT_HOST
            | RESUME_HOST
            | "mu attach --stdio 'test1'"
            | GATEWAY_ATTACH) => {
                // The gateway's attach command opens the agent for a controller or, for inspection, an observer.
                let host_only = match cmd {
                    GATEWAY_ATTACH => None,
                    "mu attach --stdio 'test1'" => Some(false),
                    _ => Some(true),
                };
                session.channel_success(channel)?;
                let (tx, rx) = mpsc::channel(64);
                self.stdin.insert(channel, tx);
                tokio::spawn(async move {
                    let code = match script(rx, &handle, channel, host_only).await {
                        Ok(()) => 0,
                        Err(e) => {
                            eprintln!("smoke-host: {e:#}");
                            1
                        }
                    };
                    finish(&handle, channel, code).await;
                });
            }
            _ => session.channel_failure(channel)?,
        }
        Ok(())
    }

    async fn data(&mut self, channel: ChannelId, data: &[u8], _: &mut Session) -> Result<(), Self::Error> {
        if let Some(tx) = self.stdin.get(&channel) {
            let _ = tx.send(data.to_vec()).await;
        }
        Ok(())
    }

    async fn channel_close(&mut self, channel: ChannelId, session: &mut Session) -> Result<(), Self::Error> {
        self.channel_eof(channel, session).await
    }

    async fn channel_eof(&mut self, channel: ChannelId, _: &mut Session) -> Result<(), Self::Error> {
        self.stdin.remove(&channel);
        Ok(())
    }
}

async fn finish(handle: &server::Handle, channel: ChannelId, code: u32) {
    let _ = handle.exit_status_request(channel, code).await;
    let _ = handle.eof(channel).await;
    let _ = handle.close(channel).await;
}

/// `cd -- 'DIR' && mu host --stdio`, which the app sends to start a host process in a directory, is the host process.
fn unscoped(command: &str) -> &str {
    match command.strip_prefix("cd ").and_then(|rest| rest.rsplit_once(" && ")) {
        Some((_, host)) if host.ends_with("host --stdio") => host,
        _ => command,
    }
}

struct Lines {
    rx: mpsc::Receiver<Vec<u8>>,
    buf: Vec<u8>,
}

impl Lines {
    async fn next(&mut self) -> Result<Option<String>> {
        loop {
            if let Some(i) = self.buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.buf.drain(..=i).collect();
                return Ok(Some(String::from_utf8(line).context("client line is not UTF-8")?.trim_end().to_owned()));
            }
            if self.buf.len() > MAX_LINE {
                bail!("client line is too long");
            }
            match self.rx.recv().await {
                Some(chunk) => self.buf.extend_from_slice(&chunk),
                None => return Ok(None),
            }
        }
    }
}

async fn send(handle: &server::Handle, channel: ChannelId, line: String) -> Result<()> {
    handle.data(channel, format!("{line}\n").into_bytes()).await.map_err(|_| anyhow::anyhow!("client went away"))
}

fn text(s: &str) -> String {
    event_line(WireEvent::Event(AgentEvent::Text(s.into())))
}

async fn script(
    rx: mpsc::Receiver<Vec<u8>>,
    handle: &server::Handle,
    channel: ChannelId,
    expected: Option<bool>,
) -> Result<()> {
    let mut lines = Lines { rx, buf: Vec::new() };

    let first = lines.next().await?.context("client closed before its hello")?;
    let ClientLine::Hello { host_only: requested, role, take: false, .. } = from_line(&first)? else {
        bail!("expected a hello without forced takeover");
    };
    anyhow::ensure!(expected.unwrap_or(false) == requested, "wrong hello role");
    // An observer of an attach stream asks the agent for host calls; it never gets the conversation script.
    let host_only = requested || role == Role::Observe;
    let host = serde_json::json!({
        "home": "/home/smoke", "profile_home": "/home/smoke/.mu", "tmp": "/tmp", "cwd": "/home/smoke/work",
        "profile": null,
    });
    let hello = AgentLine::Hello { wire: WIRE, min_wire: Some(MIN_WIRE), version: "smoke".into(), host };
    send(handle, channel, to_line(&hello)).await?;
    if host_only {
        loop {
            let Some(line) = lines.next().await? else { return Ok(()) };
            match from_line(&line)? {
                ClientLine::Detach => return Ok(()),
                ClientLine::Host { id, call, args } => {
                    let result = host_call(&call, &args)?;
                    send(handle, channel, to_line(&AgentLine::HostReply { id, result: Ok(result) })).await?;
                }
                _ => {}
            }
        }
    }
    // The conversation on screen is the tail of a longer one: two older pages wait on the host.
    send(handle, channel, event_line(WireEvent::Event(AgentEvent::Earlier { upto: "e9".into() }))).await?;
    send(handle, channel, status("Sonnet", "anthropic/claude-sonnet-5-5", "medium")).await?;
    send(handle, channel, event_line(WireEvent::Event(AgentEvent::Role { control: true, controller: None }))).await?;
    send(handle, channel, event_line(WireEvent::CaughtUp)).await?;
    session_script(&mut lines, handle, channel).await
}

/// An agent that controls its client and answers each prompt with `<name> heard <text>`; a prompt that mentions
/// "jobs" also starts a background build.
async fn echo_script(
    rx: mpsc::Receiver<Vec<u8>>,
    handle: &server::Handle,
    channel: ChannelId,
    name: &str,
) -> Result<()> {
    let mut lines = Lines { rx, buf: Vec::new() };
    let first = lines.next().await?.context("client closed before its hello")?;
    let ClientLine::Hello { host_only: false, role: Role::Control, .. } = from_line(&first)? else {
        bail!("expected a controlling hello");
    };
    let host = serde_json::json!({
        "home": "/home/smoke", "profile_home": "/home/smoke/.mu", "tmp": "/tmp", "cwd": "/home/smoke/work",
        "profile": null,
    });
    let hello = AgentLine::Hello { wire: WIRE, min_wire: Some(MIN_WIRE), version: "smoke".into(), host };
    send(handle, channel, to_line(&hello)).await?;
    send(handle, channel, status("Sonnet", "anthropic/claude-sonnet-5-5", "medium")).await?;
    send(handle, channel, event_line(WireEvent::Event(AgentEvent::Role { control: true, controller: None }))).await?;
    send(handle, channel, event_line(WireEvent::CaughtUp)).await?;
    while let Some(line) = lines.next().await? {
        match from_line(&line)? {
            ClientLine::Message { id, command: Command::Prompt(input) } => {
                send(handle, channel, to_line(&AgentLine::Receipt { id, accepted: true })).await?;
                send(handle, channel, event(AgentEvent::user_prompt(input.text.clone()))).await?;
                send(handle, channel, text(&format!("{name} heard {}", input.text))).await?;
                if input.text.contains("jobs") {
                    let build = SubagentStatus {
                        name: "build".into(),
                        agent: "worker".into(),
                        tools: 0,
                        last: "Compiling mu".into(),
                        state: SubagentState::Running,
                        kind: JobKind::Bash,
                        cwd: Default::default(),
                        task: "cargo build".into(),
                        started: std::time::SystemTime::now(),
                        ended: None,
                        delivered: false,
                        note: None,
                        session: None,
                        model: None,
                        changes: None,
                        progress: None,
                        ports: vec![8080],
                        call: None,
                        result_line: None,
                    };
                    send(handle, channel, event(AgentEvent::Jobs(vec![build]))).await?;
                }
            }
            ClientLine::Detach => return Ok(()),
            _ => {}
        }
    }
    Ok(())
}

/// An agent whose process stays the same while its link drops. `keep-1` takes three messages, receipts the first and
/// drops the link on the third before receipting it; the next connection must be the same client, not forcing
/// control, and resend the two unreceipted messages in order with their own ids. `keep-2` asks for a command secret
/// and checks that the decision carries exactly the synthetic value.
async fn resume_script(
    rx: mpsc::Receiver<Vec<u8>>,
    handle: &server::Handle,
    channel: ChannelId,
    name: &str,
    state: Arc<Mutex<Resume>>,
) -> Result<()> {
    let mut lines = Lines { rx, buf: Vec::new() };
    let first = lines.next().await?.context("client closed before its hello")?;
    let ClientLine::Hello { host_only: false, role, take, reconnect, client, wire, snapshot, history, .. } =
        from_line(&first)?
    else {
        bail!("expected an agent hello");
    };
    anyhow::ensure!(!take, "a hello must never force control");
    if name == "keep-3" {
        return legacy_script(lines, handle, channel, role).await;
    }
    anyhow::ensure!(role == Role::Control, "expected a controlling hello");
    anyhow::ensure!(wire >= SNAPSHOT_WIRE && snapshot && history == History::Recent(0), "expected a snapshot hello");
    let (again, history) = {
        let mut s = state.lock().unwrap();
        // A hello that does not say it reconnects starts a new journey.
        let again = reconnect && s.client.is_some();
        if again {
            anyhow::ensure!(s.client.as_ref() == Some(&client), "the client id changed between connections");
        } else {
            *s = Resume::default();
        }
        s.client = Some(client);
        (again, s.history.clone())
    };
    let host = serde_json::json!({
        "home": "/home/smoke", "profile_home": "/home/smoke/.mu", "tmp": "/tmp", "cwd": "/home/smoke/work",
        "profile": null, "process_token": RESUME_TOKEN,
    });
    let hello = AgentLine::Hello { wire: WIRE, min_wire: Some(MIN_WIRE), version: "smoke".into(), host };
    send(handle, channel, to_line(&hello)).await?;
    send(handle, channel, event_line(WireEvent::Event(AgentEvent::Role { control: true, controller: None }))).await?;
    let blocks = history.into_iter().map(|text| vec![AgentEvent::user_prompt(text)]).collect();
    let data = serde_json::to_value(SnapshotPage { blocks, earlier: None, preview: None })?;
    send(handle, channel, to_line(&AgentLine::Pushed { name: SNAPSHOT_PAGE.into(), data })).await?;
    send(handle, channel, status("Sonnet", "anthropic/claude-sonnet-5-5", "medium")).await?;
    send(handle, channel, event_line(WireEvent::CaughtUp)).await?;

    if name == "keep-2" {
        let request = ApprovalRequest {
            tool: "bash".into(),
            call_id: "secret-1".into(),
            title: "bash: check repository status".into(),
            reason: "needs a token".into(),
            body: r#"for repo in client server worker; do
  cd "/home/smoke/work/$repo"
  gh auth status
  gh run list --limit 5
  gh pr status
  gh issue list
  gh release list
  gh workflow list
  gh repo view
done"#
                .into(),
            from: None,
            grant: None,
            models: Vec::new(),
            secret: Some(Box::new(SecretRequest {
                label: "Smoke token".into(),
                env: "SMOKE_TOKEN".into(),
                cwd: "/home/smoke/work".into(),
                host: "smoke-host".into(),
            })),
        };
        send(handle, channel, event_line(WireEvent::Approve { id: 60, request })).await?;
        loop {
            let line = lines.next().await?.context("client closed before answering")?;
            if let ClientLine::Command(WireCommand::Approval { id: 60, decision }) = from_line(&line)? {
                let ApprovalDecision::Allow { scope: ApprovalScope::Once, secret: Some(secret), .. } = decision else {
                    bail!("expected an allow once with a secret");
                };
                anyhow::ensure!(secret.expose() == SMOKE_SECRET, "the secret was not the one typed");
                break;
            }
        }
        let answered = WireEvent::Answered {
            id: 60,
            approval: true,
            summary: "bash: gh auth status".into(),
            host: "smoke".into(),
            answer: "allow once".into(),
        };
        send(handle, channel, event_line(answered)).await?;
        send(handle, channel, text("Secret received")).await?;
        while let Some(line) = lines.next().await? {
            if matches!(from_line(&line)?, ClientLine::Detach) {
                break;
            }
        }
        return Ok(());
    }

    if again {
        // The agent enqueued both messages before the link dropped: they must arrive again, in order, and be
        // acknowledged without being enqueued twice.
        let pending = std::mem::take(&mut state.lock().unwrap().unreceipted);
        let resumed = pending.is_empty();
        for (want_id, want_text) in pending {
            let line = lines.next().await?.context("client closed before resending")?;
            let ClientLine::Message { id, command: Command::Prompt(input) } = from_line(&line)? else {
                bail!("expected a resent prompt, got {line}");
            };
            anyhow::ensure!((id, input.text.as_str()) == (want_id, want_text.as_str()), "resent out of order");
            send(handle, channel, to_line(&AgentLine::Receipt { id, accepted: true })).await?;
        }
        let message = if resumed { "Back in the foreground" } else { "Resent in order" };
        send(handle, channel, text(message)).await?;
        while let Some(line) = lines.next().await? {
            if matches!(from_line(&line)?, ClientLine::Detach) {
                break;
            }
        }
        return Ok(());
    }

    while let Some(line) = lines.next().await? {
        match from_line(&line)? {
            ClientLine::Message { id, command: Command::Prompt(input) } => {
                {
                    let mut s = state.lock().unwrap();
                    let expected = ["first", "second", "third"].get(s.history.len()).copied();
                    anyhow::ensure!(expected == Some(input.text.as_str()), "unexpected prompt in resume journey");
                    s.history.push(input.text.clone());
                }
                if input.text == "first" {
                    send(handle, channel, to_line(&AgentLine::Receipt { id, accepted: true })).await?;
                    send(handle, channel, event(AgentEvent::user_prompt(input.text))).await?;
                } else {
                    let last = input.text == "third";
                    state.lock().unwrap().unreceipted.push((id, input.text));
                    if last {
                        // Lose both receipts, on just the attach channel or on the entire SSH connection.
                        if std::env::var_os("MU_SMOKE_DROP_SSH").is_some() {
                            handle
                                .disconnect(russh::Disconnect::ByApplication, "test drop".into(), String::new())
                                .await?;
                        }
                        return Ok(());
                    }
                }
            }
            ClientLine::Detach => return Ok(()),
            _ => {}
        }
    }
    Ok(())
}

/// An agent on a host that admits one controller. A controlling hello gets `Busy`; an observing one gets the live
/// conversation, read-only, and must never send anything.
async fn legacy_script(mut lines: Lines, handle: &server::Handle, channel: ChannelId, role: Role) -> Result<()> {
    if role == Role::Control {
        return send(handle, channel, to_line(&AgentLine::Busy { host: "desk".into(), since: 1 })).await;
    }
    let host = serde_json::json!({
        "home": "/home/smoke", "profile_home": "/home/smoke/.mu", "tmp": "/tmp", "cwd": "/home/smoke/work",
        "profile": null, "process_token": RESUME_TOKEN,
    });
    let hello = AgentLine::Hello { wire: SNAPSHOT_WIRE - 1, min_wire: Some(MIN_WIRE), version: "smoke".into(), host };
    send(handle, channel, to_line(&hello)).await?;
    send(handle, channel, status("Sonnet", "anthropic/claude-sonnet-5-5", "medium")).await?;
    let controller = mu_base::live::ClientInfo { host: "desk".into(), since: 1, client_id: None, observer: false };
    let role = AgentEvent::Role { control: false, controller: Some(controller) };
    send(handle, channel, event_line(WireEvent::Event(role))).await?;
    send(handle, channel, event(AgentEvent::user_prompt("typed at the desk"))).await?;
    send(handle, channel, text("Answered at the desk")).await?;
    send(handle, channel, event_line(WireEvent::CaughtUp)).await?;
    while let Some(line) = lines.next().await? {
        match from_line(&line)? {
            ClientLine::Detach => break,
            ClientLine::Message { .. } | ClientLine::Command(_) => bail!("an observer sent a command"),
            _ => {}
        }
    }
    Ok(())
}

fn status(name: &str, id: &str, thinking: &str) -> String {
    let status = StatusSnapshot {
        model_id: id.into(),
        model_name: name.into(),
        reasoning: true,
        thinking: thinking.into(),
        session_path: Some("/home/smoke/.mu/sessions/smoke.jsonl".into()),
        ..Default::default()
    };
    event_line(WireEvent::Event(AgentEvent::Status(status)))
}

fn event(e: AgentEvent) -> String {
    event_line(WireEvent::Event(e))
}

/// A small gradient, as a PNG with one stored (uncompressed) deflate block.
fn png() -> Vec<u8> {
    fn crc(bytes: &[u8]) -> u32 {
        let mut c = !0u32;
        for b in bytes {
            c ^= u32::from(*b);
            for _ in 0..8 {
                c = if c & 1 == 1 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
            }
        }
        !c
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend((data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend(data);
        out.extend(&body);
        out.extend(crc(&body).to_be_bytes());
    }
    let (w, h) = (64u32, 40u32);
    let mut raw = Vec::new();
    for y in 0..h {
        raw.push(0);
        for x in 0..w {
            raw.extend([(x * 255 / w) as u8, (y * 255 / h) as u8, 160]);
        }
    }
    let (mut a, mut b) = (1u32, 0u32);
    for byte in &raw {
        a = (a + u32::from(*byte)) % 65521;
        b = (b + a) % 65521;
    }
    let mut z = vec![0x78, 0x01, 0x01];
    z.extend((raw.len() as u16).to_le_bytes());
    z.extend((!(raw.len() as u16)).to_le_bytes());
    z.extend(&raw);
    z.extend(((b << 16) | a).to_be_bytes());
    let mut ihdr = Vec::new();
    ihdr.extend(w.to_be_bytes());
    ihdr.extend(h.to_be_bytes());
    ihdr.extend([8, 2, 0, 0, 0]);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

const NOTES: &str = "# Smoke notes\n\nThe full document is read before choosing.\n\n- first point\n- second point\n";

fn artifact_ask() -> WireEvent {
    let option = |label: &str, artifact| AskOption {
        label: label.into(),
        description: None,
        preview: None,
        kind: None,
        artifact: Some(artifact),
    };
    let stored = |kind, target: &str, blob: &str, bytes: usize, mime: &str| Artifact {
        kind,
        target: target.into(),
        blob: blob.into(),
        bytes: bytes as u64,
        mime_type: mime.into(),
    };
    let link = |target: &str| Artifact {
        kind: ArtifactKind::Link,
        target: target.into(),
        blob: String::new(),
        bytes: 0,
        mime_type: String::new(),
    };
    let question = AskQuestion {
        question: "Which design should I build?".into(),
        header: Some("Review the options".into()),
        context: Some("Each option has something to look at first.".into()),
        multi: false,
        recommended: None,
        confirm: false,
        skippable: false,
        options: vec![
            option(
                "Gradient mock-up",
                stored(ArtifactKind::Image, "/srv/app/mock.png", "smokeimg", png().len(), "image/png"),
            ),
            option(
                "Written plan",
                stored(ArtifactKind::Document, "/srv/app/plan.md", "smokedoc", NOTES.len(), "text/markdown"),
            ),
            option("Reference page", link("https://example.com/mu-smoke")),
            option("Build output", link("/srv/app/out.html")),
        ],
    };
    WireEvent::Ask { id: ARTIFACT_ASK_ID, questions: vec![question] }
}

fn trace(tag: &str) -> std::io::Result<()> {
    if let Some(path) = std::env::var_os("MU_SMOKE_TRACE") {
        use std::io::Write;
        let mut trace = std::fs::OpenOptions::new().append(true).create(true).open(path)?;
        writeln!(trace, "{tag}")?;
    }
    Ok(())
}

fn host_call(call: &str, args: &serde_json::Value) -> Result<serde_json::Value> {
    trace(call)?;
    Ok(match call {
        "mobile_gateway" => match args["op"].as_str() {
            Some("destinations") => serde_json::json!([
                {"name":"devbox","can_start":true}, {"name":"island","can_start":false}
            ]),
            Some("watch") if args["remote"] == "devbox" => serde_json::json!({"agents":[
                {"id":"gw0","title":"Gateway job","cwd":"/srv/app","state":"idle","note":""},
                {"id":"gw1","title":"","cwd":"/srv/app","state":"idle","note":""}
            ]}),
            Some("overview") if args["remote"] == "devbox" => serde_json::json!({"agents":[
                {"id":"gw0","title":"Gateway job","cwd":"/srv/app","state":"idle","controller":"","actions":["stop","cancel"],"note":""},
                {"id":"gw1","title":"","cwd":"/srv/app","state":"idle","controller":"","actions":[],"note":""}
            ]}),
            Some("attach") if args["remote"] == "devbox" && args["id"] == "gw1" => serde_json::json!(GATEWAY_ATTACH),
            Some("start") if args["remote"] == "devbox" && args["args"] == serde_json::json!(["--dir", "/srv/app"]) => {
                serde_json::json!({"id":"gw1","title":"","cwd":"/srv/app"})
            }
            _ => bail!("unexpected gateway request"),
        },
        _ => match call {
            "complete_dirs" => serde_json::json!(["/home/smoke/work/"]),
            "review_diff" => serde_json::json!({"scope":"Uncommitted changes", "files":[{
                "path":"README.md", "plus":1, "minus":1, "diff":"@@ -1 +1 @@\n-old\n+hello\n"
            }]}),
            "files_outline" => serde_json::json!([{"name":"README.md", "depth":0, "dir":false}]),
            "read_bytes" => serde_json::json!({"size":5,"data_b64":"aGVsbG8="}),
            "mobile_recent" => {
                anyhow::ensure!(args["live"] == serde_json::json!(["test1"]), "missing live session exclusion");
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs();
                serde_json::json!({"ended":[{"path":"/s/t_old.jsonl","title":"Previous work","cwd":"/home/smoke/work","modified":now-3600}],"warnings":[]})
            }
            "usage" => {
                let totals = |replies: u64, cost: f64| {
                    serde_json::json!({
                        "replies": replies, "input": 1200 * replies, "output": 300 * replies, "cache_read": 0,
                        "cache_write": 0, "cost": cost,
                    })
                };
                serde_json::json!({
                    "stats": {
                        "totals": totals(3, 0.42),
                        "providers": {"anthropic": totals(3, 0.42)},
                        "models": [{"provider": "anthropic", "model": "anthropic/claude-sonnet-5-5", "totals": totals(3, 0.42)}],
                        "buckets": [],
                    },
                    "limits": null, "limits_error": null, "host": "smoke",
                })
            }
            "history_page" => {
                anyhow::ensure!(args["session"] == "/home/smoke/.mu/sessions/smoke.jsonl", "unexpected session {args}");
                let (word, earlier) = match args["upto"].as_str() {
                    Some("e9") => ("Earlier", serde_json::json!("e4")),
                    Some("e4") => ("Oldest", serde_json::Value::Null),
                    other => bail!("unexpected history token {other:?}"),
                };
                serde_json::json!({
                    "events": [
                        AgentEvent::user_prompt(format!("{word} smoke question")),
                        AgentEvent::Text(format!("{word} smoke answer")),
                    ],
                    "earlier": earlier,
                })
            }
            "completions" => {
                let entry = |name: &str, desc: &str, needs_arg: bool| {
                    serde_json::json!({
                        "name": name, "desc": desc, "needs_arg": needs_arg, "args": [], "arg_descs": [],
                    })
                };
                serde_json::json!({"error": null, "entries": [
                    entry("retry", "Resend the last request after a failed or aborted turn", false),
                    entry("model", "Switch this session's model", false),
                    entry("thinking", "Set the thinking level", false),
                    entry("rename", "Rename this session", true),
                    entry("theme", "Pick a colour theme", false),
                    entry("mcp", "Manage MCP servers", false),
                ]})
            }
            "model_rows" => serde_json::json!({"roles": [], "error": null, "rows": [
                {"id": "anthropic/claude-sonnet-5-5", "kind": {"Direct": {"provider": "anthropic", "key": null}}},
                {"id": "local/tiny", "kind": "Listed"},
            ]}),
            "image_bytes" => match args["blob"].as_str() {
                Some("smokeimg") => serde_json::json!({"data_b64": STANDARD.encode(png())}),
                Some("smokedoc") => serde_json::json!({"data_b64": STANDARD.encode(NOTES)}),
                other => bail!("unexpected blob {other:?}"),
            },
            "expand" => serde_json::json!("UnknownCommand"),
            _ => bail!("unsupported host call {call}"),
        },
    })
}

async fn session_script(lines: &mut Lines, handle: &server::Handle, channel: ChannelId) -> Result<()> {
    loop {
        let Some(line) = lines.next().await? else { return Ok(()) };
        if let ClientLine::Message { id, command: Command::Prompt(input) } = from_line(&line)? {
            if input.text != PROMPT || input.images.len() != 1 || input.images[0].mime_type != "image/jpeg" {
                bail!("unexpected prompt");
            }
            send(handle, channel, to_line(&AgentLine::Receipt { id, accepted: true })).await?;
            send(handle, channel, event_line(WireEvent::Event(AgentEvent::user_prompt(input.text)))).await?;
            break;
        }
    }

    send(handle, channel, text("Hello ")).await?;
    send(handle, channel, text("from SSH")).await?;
    send(handle, channel, event_line(WireEvent::Event(AgentEvent::BlockEnd))).await?;
    let request = ApprovalRequest {
        tool: "smoke".into(),
        call_id: "smoke-1".into(),
        title: "smoke: approve the test step".into(),
        reason: "scripted smoke test".into(),
        body: "no command runs".into(),
        from: None,
        grant: None,
        models: Vec::new(),
        secret: None,
    };
    send(handle, channel, event_line(WireEvent::Approve { id: APPROVAL_ID, request })).await?;

    let allowed = loop {
        let line = lines.next().await?.context("client closed before answering")?;
        if let ClientLine::Command(WireCommand::Approval { id: APPROVAL_ID, decision }) = from_line(&line)? {
            break matches!(decision, ApprovalDecision::Allow { scope: ApprovalScope::Once, .. });
        }
    };
    let answered = WireEvent::Answered {
        id: APPROVAL_ID,
        approval: true,
        summary: "smoke: approve the test step".into(),
        host: "smoke".into(),
        answer: if allowed { "allow once" } else { "denied" }.into(),
    };
    send(handle, channel, event_line(answered)).await?;
    if allowed {
        send(handle, channel, text("Approved via SSH")).await?;
        let question = AskQuestion {
            question: "Which file should I update?".into(),
            header: None,
            context: None,
            multi: false,
            recommended: None,
            confirm: false,
            skippable: false,
            options: ["README.md", "index.html"]
                .map(|name| AskOption {
                    label: name.into(),
                    description: None,
                    preview: None,
                    kind: None,
                    artifact: None,
                })
                .to_vec(),
        };
        send(handle, channel, event_line(WireEvent::Ask { id: 43, questions: vec![question] })).await?;
        let line = lines.next().await?.context("no answer")?;
        let ClientLine::Command(WireCommand::Answer { id: 43, answers: Some(answers) }) = from_line(&line)? else {
            bail!("expected a choice");
        };
        anyhow::ensure!(matches!(answers.as_slice(), [Answer::Options(names)] if names == &["README.md"]));
        send(
            handle,
            channel,
            event_line(WireEvent::Answered {
                id: 43,
                approval: false,
                summary: "File".into(),
                host: "smoke".into(),
                answer: "README.md".into(),
            }),
        )
        .await?;
        send(handle, channel, text("Updated README.md")).await?;
    }
    conversation_script(lines, handle, channel).await
}

/// What the client does next: thinking and model changes, a retry of the turn that fails after them, and a question
/// whose options carry artifacts.
async fn conversation_script(lines: &mut Lines, handle: &server::Handle, channel: ChannelId) -> Result<()> {
    let mut model = ("Sonnet", "anthropic/claude-sonnet-5-5");
    let mut thinking = "medium";
    while let Some(line) = lines.next().await? {
        match from_line(&line)? {
            ClientLine::Command(WireCommand::Command(Command::SetThinking(level))) => {
                thinking = if level == Thinking::Low { "low" } else { "medium" };
                send(handle, channel, status(model.0, model.1, thinking)).await?;
            }
            ClientLine::Command(WireCommand::Command(Command::SetModel(id))) => {
                anyhow::ensure!(id == "local/tiny", "unexpected model {id}");
                model = ("Tiny", "local/tiny");
                send(handle, channel, status(model.0, model.1, thinking)).await?;
                send(handle, channel, event(AgentEvent::TurnStart)).await?;
                send(handle, channel, event(AgentEvent::Error("provider overloaded (scripted failure)".into())))
                    .await?;
                send(handle, channel, event(AgentEvent::TurnEnd { aborted: false })).await?;
            }
            ClientLine::Command(WireCommand::Command(Command::Retry)) => {
                send(handle, channel, event(AgentEvent::TurnStart)).await?;
                send(handle, channel, text("Retried OK")).await?;
                send(handle, channel, event(AgentEvent::TurnEnd { aborted: false })).await?;
                send(handle, channel, event_line(artifact_ask())).await?;
            }
            ClientLine::Command(WireCommand::Answer { id: ARTIFACT_ASK_ID, answers: Some(answers) }) => {
                anyhow::ensure!(
                    matches!(answers.as_slice(), [Answer::Options(names)] if names == &["Gradient mock-up"])
                );
                let answered = WireEvent::Answered {
                    id: ARTIFACT_ASK_ID,
                    approval: false,
                    summary: "Design".into(),
                    host: "smoke".into(),
                    answer: "Gradient mock-up".into(),
                };
                send(handle, channel, event_line(answered)).await?;
                send(handle, channel, text("Artifacts reviewed")).await?;
            }
            _ => {}
        }
    }
    Ok(())
}
