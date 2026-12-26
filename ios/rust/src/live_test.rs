//! Exercise the public mobile API over loopback SSH without a shell or a user account.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[cfg(test)]
use mu_testutil::{Reply, fake_server, tmp, wait_until};
use russh::keys::{Algorithm, HashAlg, PrivateKey, PublicKey};
use russh::server::{self, Auth, Server as _, Session, VerifiedPublicKey};
use russh::{Channel, ChannelId};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::process::{ChildStdin, Command};
use tokio::task::JoinHandle;
use tokio::time::timeout;

use crate::MobileClient;
#[cfg(test)]
use crate::Snapshot;

pub(crate) const ANSWER: &str = r#"event: message_start
data: {"type":"message_start","message":{"id":"m1"}}

event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}

event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"from the agent"}}

event: content_block_stop
data: {"type":"content_block_stop","index":0}

event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"input_tokens":10,"output_tokens":2}}

event: message_stop
data: {"type":"message_stop"}

"#;

const USER: &str = "tester";

struct Env {
    bin: OsString,
    home: PathBuf,
    agent: String,
    allowed: String,
    resume: Mutex<Option<String>>,
    fresh: Mutex<Option<String>>,
    /// Set for the lifecycle journey, which attaches and resumes any session under `home`: the file its commands
    /// are logged to.
    journey: Mutex<Option<PathBuf>>,
}

impl Env {
    fn process(&self) -> Command {
        let mut c = Command::new(&self.bin);
        c.env_clear()
            .env("HOME", &self.home)
            .env("MU_HOME", &self.home)
            .env("MU_TEST_HOME", &self.home)
            .env("PATH", &self.home)
            .current_dir(&self.home)
            .kill_on_drop(true);
        c
    }

    /// What the journey also allows, with the directory the command changes to.
    fn journey_args(&self, command: &str) -> Option<(Vec<String>, Option<PathBuf>)> {
        let (dir, rest) = match command.strip_prefix("cd -- '").and_then(|c| c.split_once("' && ")) {
            Some((dir, rest)) => (Some(PathBuf::from(dir)), rest),
            None => (None, command),
        };
        // macOS names its temporary directory through a symlink, so both sides are resolved.
        let real = |p: &std::path::Path| p.canonicalize().unwrap_or_else(|_| p.to_owned());
        let inside = |p: &std::path::Path| real(p).starts_with(real(&self.home));
        if dir.as_ref().is_some_and(|d| !inside(d)) {
            return None;
        }
        let args = if let Some(id) = rest.strip_prefix("mu attach --stdio '").and_then(|r| r.strip_suffix('\'')) {
            vec!["attach".into(), "--stdio".into(), id.to_owned()]
        } else if rest == "mu host --stdio" {
            vec!["host".into(), "--stdio".into()]
        } else {
            let path = rest.strip_prefix("mu agent --detach --mobile --owner ios --resume '")?.strip_suffix('\'')?;
            if !inside(std::path::Path::new(path)) {
                return None;
            }
            ["agent", "--detach", "--mobile", "--owner", "ios", "--resume", path].map(String::from).to_vec()
        };
        Some((args, dir))
    }

    fn args(&self, command: &str) -> Option<Vec<String>> {
        for profile in ["fresh", "first"] {
            let prefix = format!("mu --profile '{profile}' ");
            if !command.contains(&prefix) {
                continue;
            }
            let plain = command.replacen(&prefix, "mu ", 1);
            let rest = match plain.strip_prefix("mu attach --stdio '").and_then(|r| r.strip_suffix('\'')) {
                Some(id) => vec!["attach".into(), "--stdio".into(), id.to_owned()],
                None if plain == "cd ~ && mu host --stdio" => vec!["host".into(), "--stdio".into()],
                None => self.args(&plain)?,
            };
            return Some(["--profile".into(), profile.into()].into_iter().chain(rest).collect());
        }
        let list = "env MU_MOBILE_ACTIVITY=1 MU_MOBILE_PRS=1 mu agent list --json --mobile";
        let attach = format!("mu attach --stdio '{}'", self.agent);
        let args = if command == list {
            vec!["agent", "list", "--json", "--mobile"]
        } else if command == "cd ~ && mu agent --detach --mobile --owner ios" {
            vec!["agent", "--detach", "--mobile", "--owner", "ios"]
        } else if let Some(id) =
            self.fresh.lock().unwrap().as_ref().filter(|id| command == format!("mu agent stop '{id}'"))
        {
            return Some(vec!["agent".into(), "stop".into(), id.clone()]);
        } else if command == format!("mu agent stop '{}'", self.agent) {
            vec!["agent", "stop", &self.agent]
        } else if command == "env MU_MOBILE_ACTIVITY=1 MU_MOBILE_PRS=1 mu agent list --json --mobile --watch-states" {
            vec!["agent", "list", "--json", "--mobile", "--watch-states"]
        } else if command == "mu host --stdio"
            || command == format!("cd -- '{}' && mu host --stdio", self.home.display())
        {
            vec!["host", "--stdio"]
        } else if command == attach {
            vec!["attach", "--stdio", &self.agent]
        } else {
            let path = self.resume.lock().unwrap().clone()?;
            let start = "mu agent --detach --mobile --owner ios";
            if command != format!("cd -- '{}' && {start} --resume '{path}'", self.home.display()) {
                return None;
            }
            let args = ["agent", "--detach", "--mobile", "--owner", "ios", "--resume", &path];
            return Some(args.map(String::from).to_vec());
        };
        Some(args.into_iter().map(String::from).collect())
    }
}

struct Gate(Arc<Env>);

impl server::Server for Gate {
    type Handler = Conn;
    fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Conn {
        Conn { env: self.0.clone(), stdin: HashMap::new(), tasks: Vec::new() }
    }
}

struct Conn {
    env: Arc<Env>,
    stdin: HashMap<ChannelId, ChildStdin>,
    tasks: Vec<JoinHandle<()>>,
}

impl Drop for Conn {
    fn drop(&mut self) {
        self.tasks.iter().for_each(JoinHandle::abort);
    }
}

impl server::Handler for Conn {
    type Error = russh::Error;

    async fn auth_publickey(&mut self, user: &str, key: VerifiedPublicKey<'_>) -> Result<Auth, Self::Error> {
        let known = key.public_key.fingerprint(HashAlg::Sha256).to_string() == self.env.allowed;
        Ok(if known && user == USER { Auth::Accept } else { Auth::reject() })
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
        let log = self.env.journey.lock().unwrap().clone();
        if let Some(log) = &log {
            use std::io::Write as _;
            if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(log) {
                let _ = writeln!(file, "{command}");
            }
        }
        let known = self
            .env
            .args(&command)
            .map(|args| (args, None))
            .or_else(|| log.is_some().then(|| self.env.journey_args(&command)).flatten());
        let Some((args, dir)) = known else {
            session.channel_failure(channel)?;
            return Ok(());
        };
        let started = std::time::Instant::now();
        let mut process = self.env.process();
        if let Some(dir) = dir {
            process.current_dir(dir);
        }
        if command.starts_with("env MU_MOBILE_ACTIVITY=1 MU_MOBILE_PRS=1 ") {
            process.env("MU_MOBILE_ACTIVITY", "1").env("MU_MOBILE_PRS", "1");
        }
        let mut child = process
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn mu");
        self.stdin.insert(channel, child.stdin.take().unwrap());
        let mut out = child.stdout.take().unwrap();
        session.channel_success(channel)?;
        let handle = session.handle();
        self.tasks.push(tokio::spawn(async move {
            let mut buf = vec![0u8; 16 << 10];
            while let Ok(n) = out.read(&mut buf).await {
                if n == 0 || handle.data(channel, buf[..n].to_vec()).await.is_err() {
                    break;
                }
            }
            let status = child.wait().await.ok().and_then(|s| s.code()).unwrap_or(1) as u32;
            if command.contains("agent list") && std::env::var_os("MU_SMOKE_TIMINGS").is_some() {
                eprintln!("agent list process: {:?}", started.elapsed());
            }
            let _ = handle.exit_status_request(channel, status).await;
            let _ = handle.eof(channel).await;
            let _ = handle.close(channel).await;
        }));
        Ok(())
    }

    async fn data(&mut self, channel: ChannelId, data: &[u8], _: &mut Session) -> Result<(), Self::Error> {
        if let Some(stdin) = self.stdin.get_mut(&channel) {
            let _ = stdin.write_all(data).await;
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

fn install_claude_probe(home: &std::path::Path) {
    mu_testutil::write_executable(
        home.join("claude"),
        r#"#!/bin/sh
case "$1" in
    --version) echo '2.1.353 (Claude Code)'; exit 0 ;;
    auth) echo '{"loggedIn":true,"authMethod":"claude.ai"}'; exit 0 ;;
esac
IFS= read -r line || exit 1
id=${line#*'"request_id":"'}
id=${id%%\"*}
printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s","response":{"models":[{"value":"haiku","displayName":"Haiku"}]}}}\n' "$id"
"#,
    );
}

#[test]
#[ignore = "requires MU_TEST_BINARY pointing to a built mu"]
fn client_streams_and_reconnects_to_a_snapshot_through_ssh() {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    let wait = |what: &str, ready: &mut dyn FnMut() -> bool| rt.block_on(wait_until(what, ready));
    let home = tmp();
    let bin = std::env::var_os("MU_TEST_BINARY").expect("MU_TEST_BINARY");
    let client = MobileClient::new().unwrap();
    let allowed = PublicKey::from_openssh(&client.public_key().unwrap()).unwrap();
    let mut env = Env {
        bin,
        home: home.path().to_owned(),
        agent: String::new(),
        allowed: allowed.fingerprint(HashAlg::Sha256).to_string(),
        resume: Mutex::default(),
        fresh: Mutex::default(),
        journey: Mutex::default(),
    };

    // The agent talks to a fake provider and stays up until the test ends.
    let (agent, _lines) = rt.block_on(async {
        let (base, _) = fake_server(vec![Reply::new(200, ANSWER).header("content-type", "text/event-stream")]).await;
        let store = json!({"version":1,"providers":{"anthropic":{"key":"test-only","baseUrl":base}}});
        std::fs::write(home.path().join("auth.json"), store.to_string()).unwrap();
        let mut agent = env
            .process()
            .args(["agent", "--model", "anthropic/claude-sonnet-5-5"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(agent.stdout.take().unwrap()).lines();
        let first = timeout(Duration::from_secs(30), lines.next_line()).await.unwrap().unwrap().unwrap();
        env.agent = serde_json::from_str::<Value>(&first).unwrap()["session"].as_str().unwrap().to_owned();
        (agent, lines)
    });
    let id = env.agent.clone();

    let host_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
    let pin = host_key.public_key().fingerprint(HashAlg::Sha256).to_string();
    let config = Arc::new(server::Config {
        keys: vec![host_key],
        auth_rejection_time: Duration::from_millis(1),
        auth_rejection_time_initial: Some(Duration::ZERO),
        ..Default::default()
    });
    let listener = rt.block_on(TcpListener::bind(("127.0.0.1", 0))).unwrap();
    let port = listener.local_addr().unwrap().port();
    let env = Arc::new(env);
    let mut gate = Gate(env.clone());
    let service = rt.spawn(async move {
        let _ = gate.run_on_socket(config, &listener).await;
    });

    let stranger = MobileClient::new().unwrap();
    let refused = stranger.connect("127.0.0.1".into(), port, USER.into(), pin.clone(), String::new());
    assert!(refused.is_err(), "a key the server was not given must be refused");

    let start = std::time::Instant::now();
    let agents = client.connect("127.0.0.1".into(), port, USER.into(), pin, String::new()).unwrap().agents;
    eprintln!("login and initial list: {:?}", start.elapsed());
    assert!(agents.iter().any(|a| a.id == id), "{agents:?}");
    let start = std::time::Instant::now();
    let live = client.agent_overview().unwrap();
    eprintln!("list on authenticated SSH: {:?}", start.elapsed());
    assert_eq!(live.agents, agents);

    let document = home.join("example.txt");
    std::fs::write(&document, "text from the remote host").unwrap();
    assert_eq!(
        client.read_file(document.display().to_string()).unwrap().text.as_deref(),
        Some("text from the remote host")
    );

    let said = |s: &Snapshot| s.rows.iter().any(|r| r.role == "assistant" && r.text == "from the agent");
    client.attach(id.clone(), false).unwrap();
    wait("control of the agent", &mut || {
        let s = client.snapshot();
        s.ready && s.control
    });
    client.prompt("hello".into()).unwrap();
    wait("the streamed answer", &mut || said(&client.snapshot()));
    assert!(client.snapshot().rows.iter().any(|r| r.role == "user" && r.text == "hello"));

    // The real host reads stored history by page, lists its commands and models, and expands nothing unknown.
    let path = client.snapshot().session_path;
    assert!(!path.is_empty(), "the agent says where its session is stored");
    let files = client.outline(client.snapshot().cwd).unwrap();
    assert!(files.iter().any(|f| f.name == "example.txt"));
    let page: mu_front::host::history::Page =
        client.host_answer("history_page", json!({"session": path, "upto": null, "budget": 65536})).unwrap();
    assert!(page.earlier.is_none());
    assert!(
        page.events
            .iter()
            .any(|e| matches!(e, mu_base::events::AgentEvent::UserPrompt { text, .. } if text == "hello"))
    );
    let commands = client.slash_suggestions(home.display().to_string());
    assert!(commands.iter().any(|s| s.name == "retry" && s.available));
    assert!(commands.iter().any(|s| s.name == "theme" && !s.available));
    install_claude_probe(home.path());
    let channel = client.open_host_channel(format!("{USER}@127.0.0.1:{port}/")).unwrap();
    let has_haiku = |refresh| channel.model_choices(refresh).unwrap().iter().any(|m| m.id == "claude-code/haiku");
    assert!(!has_haiku(false));
    assert!(has_haiku(true));
    assert!(client.run_slash("/definitely-not-a-command".into(), home.display().to_string()).is_err());

    client.suspend().unwrap();
    assert!(client.snapshot().paused);
    let start = std::time::Instant::now();
    client.resume().unwrap();
    rt.block_on(async {
        assert!(timeout(Duration::from_secs(10), client.wait_for_link_change(false)).await.unwrap());
    });
    eprintln!("foreground to ready: {:?}", start.elapsed());
    let resumed = client.changed_snapshot().unwrap();
    assert!(resumed.ready && resumed.control && said(&resumed));

    client.detach();
    assert!(!client.snapshot().ready);
    client.attach(id.clone(), true).unwrap();
    wait("the reconnected conversation", &mut || {
        let s = client.snapshot();
        assert!(s.ready || s.rows.is_empty(), "published a partial transcript during attach");
        s.ready && s.control
    });
    let connected = client.snapshot();
    assert!(said(&connected));
    assert_eq!(connected.rows.iter().filter(|r| r.role == "user" && r.text == "hello").count(), 1);

    client.detach();
    client.stop_agent(id.clone()).unwrap();
    rt.block_on(async {
        let mut agent = agent;
        timeout(Duration::from_secs(10), agent.wait()).await.unwrap().unwrap();
    });
    let last_activity = 1_700_000_000;
    std::fs::File::open(&path)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(last_activity))
        .unwrap();
    let overview = client.with_recent(client.agent_overview().unwrap(), vec![home.display().to_string()]).unwrap();
    assert!(overview.warnings.is_empty(), "{:?}", overview.warnings);
    let ended = overview.ended.into_iter().find(|s| s.id == id).expect("stopped session in history");
    *env.resume.lock().unwrap() = Some(ended.path.clone());
    {
        let _guard = crate::unlock::SEALED.blocking_lock();
        mu_common::sealed::init_recipients(home.path(), &[client.public_key().unwrap()]).unwrap();
        mu_common::sealed::lock();
    }
    std::fs::write(home.join("config.toml"), "[agent]\nstate_key = 'ssh'\n").unwrap();
    let resumed = client.resume_session(ended.path, ended.cwd).unwrap();
    assert_eq!(resumed.id, id);
    assert_eq!(ended.modified, last_activity as i64);
    assert_eq!(client.workspace_agents().unwrap().iter().find(|a| a.id == id).unwrap().modified, ended.modified);
    let badge = || client.workspace_agents().unwrap().into_iter().find(|a| a.id == id).unwrap().state;
    assert_eq!(badge(), "locked");
    assert_eq!(client.unlock_agent(id.clone()).unwrap(), "The agent's state is unlocked.");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while badge() == "locked" {
        assert!(std::time::Instant::now() < deadline, "agent stayed locked");
    }
    client.attach(id.clone(), false).unwrap();
    wait("history after resuming an ended session", &mut || said(&client.snapshot()));
    let rows = client.agent_overview().unwrap().agents;
    assert_eq!(rows.iter().find(|a| a.id == id).unwrap().modified, ended.modified);
    client.detach();
    client.stop_agent(id).unwrap();
    let fresh = client.start_agent("~/".into()).unwrap();
    *env.fresh.lock().unwrap() = Some(fresh.id.clone());
    client.stop_agent(fresh.id).unwrap();
    assert_eq!(PathBuf::from(fresh.cwd), home.path());
    service.abort();
}

/// Two isolated mu homes behind two loopback SSH servers and one scripted model, as a phone sees two saved hosts.
pub(crate) mod real_hosts {
    use super::*;

    /// A scripted Anthropic endpoint that picks each reply from the request body, because mu also sends title
    /// requests whose timing is not fixed.
    async fn model<R: Into<Option<String>>>(reply: impl Fn(&str) -> R + Send + Sync + 'static) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let reply = Arc::new(reply);
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let reply = reply.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 8192];
                    loop {
                        let n = sock.read(&mut chunk).await.unwrap_or(0);
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&buf[..p]).to_lowercase();
                            let len = head
                                .lines()
                                .find_map(|l| l.strip_prefix("content-length:").and_then(|v| v.trim().parse().ok()))
                                .unwrap_or(0usize);
                            if buf.len() >= p + 4 + len {
                                break;
                            }
                        }
                        if n == 0 {
                            return;
                        }
                    }
                    let req = String::from_utf8_lossy(&buf).into_owned();
                    let body =
                        if req.contains("3–7 word title") { Some(ANSWER.to_owned()) } else { reply(&req).into() };
                    let Some(body) = body else {
                        // Hold the response open until the client abandons this HTTP attempt.
                        let _ = sock.read(&mut chunk).await;
                        return;
                    };
                    let out = format!(
                        "HTTP/1.1 200 X\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(out.as_bytes()).await;
                });
            }
        });
        base
    }

    fn tool_use(name: &str, input: Value) -> String {
        let start = json!({"type": "content_block_start", "index": 0,
            "content_block": {"type": "tool_use", "id": "t1", "name": name, "input": {}}});
        let delta = json!({"type": "content_block_delta", "index": 0,
            "delta": {"type": "input_json_delta", "partial_json": input.to_string()}});
        format!(
            "event: message_start\ndata: {{\"type\":\"message_start\",\"message\":{{\"id\":\"m1\"}}}}\n\n\
             event: content_block_start\ndata: {start}\n\n\
             event: content_block_delta\ndata: {delta}\n\n\
             event: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n\
             event: message_delta\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"tool_use\"}},\"usage\":{{\"input_tokens\":10,\"output_tokens\":2}}}}\n\n\
             event: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n"
        )
    }

    fn env(bin: &OsString, home: &std::path::Path, client: &MobileClient) -> Env {
        let allowed = PublicKey::from_openssh(&client.public_key().unwrap()).unwrap();
        Env {
            bin: bin.clone(),
            home: home.to_owned(),
            agent: String::new(),
            allowed: allowed.fingerprint(HashAlg::Sha256).to_string(),
            resume: Mutex::default(),
            fresh: Mutex::default(),
            journey: Mutex::default(),
        }
    }

    fn point_at(home: &std::path::Path, base: &str) {
        let store = json!({"version":1,"providers":{"anthropic":{"key":"test-only","baseUrl":base}}});
        std::fs::write(home.join("auth.json"), store.to_string()).unwrap();
    }

    /// A detached-from-ssh agent in `cwd`; its stdout stays open so it never takes a broken pipe.
    async fn agent(
        env: &mut Env,
        cwd: &std::path::Path,
    ) -> (tokio::process::Child, tokio::io::Lines<BufReader<tokio::process::ChildStdout>>) {
        let mut agent = env
            .process()
            .current_dir(cwd)
            .args(["agent", "--model", "anthropic/claude-sonnet-5-5"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(agent.stdout.take().unwrap()).lines();
        let first = timeout(Duration::from_secs(30), lines.next_line())
            .await
            .expect("mu agent startup timed out")
            .unwrap()
            .expect("mu agent exited before reporting its session");
        env.agent = serde_json::from_str::<Value>(&first).unwrap()["session"].as_str().unwrap().to_owned();
        (agent, lines)
    }

    /// Serves `env` on a loopback port; returns the port, the host key pin and the server task.
    fn serve(rt: &tokio::runtime::Runtime, env: Arc<Env>) -> (u16, String, JoinHandle<()>) {
        let host_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let pin = host_key.public_key().fingerprint(HashAlg::Sha256).to_string();
        let config = Arc::new(server::Config {
            keys: vec![host_key],
            auth_rejection_time: Duration::from_millis(1),
            auth_rejection_time_initial: Some(Duration::ZERO),
            ..Default::default()
        });
        let listener = rt.block_on(TcpListener::bind(("127.0.0.1", 0))).unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut gate = Gate(env);
        let task = rt.spawn(async move {
            let _ = gate.run_on_socket(config, &listener).await;
        });
        (port, pin, task)
    }

    #[cfg(test)]
    fn screen(t: &crate::terminal::TerminalState) -> String {
        t.screen
            .iter()
            .map(|r| r.runs.iter().map(|r| r.text.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap()
    }

    #[cfg(not(test))]
    /// With `lifecycle`, a second conversation is left stored with no agent, and `run` gets `<its id>|<command log>`.
    pub(crate) fn with_simulator_host(
        home: &std::path::Path,
        lifecycle: bool,
        run: impl FnOnce(u16, String, String, Option<String>, MobileClient),
    ) {
        let rt = runtime();
        let bin = std::env::var_os("MU_TEST_BINARY").expect("MU_TEST_BINARY");
        let client = MobileClient::new().unwrap();
        let mut env = env(&bin, home, &client);
        let stalled = std::sync::atomic::AtomicBool::new(false);
        let base = rt.block_on(model(move |req| {
            let (_, body) = req.split_once("\r\n\r\n").unwrap();
            let request: Value = serde_json::from_str(body).unwrap();
            let id = request["model"].as_str().unwrap();
            let last = request["messages"].as_array().and_then(|msgs| msgs.last()).map(Value::to_string);
            if last.as_ref().is_some_and(|last| last.contains("Check the offline sync checklist")) {
                if !stalled.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    return None;
                }
                return Some(ANSWER.replace("from the agent", "The sync checklist is ready to review."));
            }
            if last.as_ref().is_some_and(|last| last.contains("reply without usage")) {
                return Some(
                    ANSWER
                        .replace("from the agent", "Reply without usage.")
                        .replace("\"input_tokens\":10,\"output_tokens\":2", "\"input_tokens\":0,\"output_tokens\":0"),
                );
            }
            // Keep the image turn open across the simulator's reconnect.
            if body.contains("which model") && !body.contains("\"type\":\"tool_result\"") && !body.contains("and again")
            {
                return Some(tool_use(
                    "ask",
                    json!({"questions": [{"id": "check", "question": "Check this attachment?", "confirm": true}]}),
                ));
            }
            if body.contains("please offer") && !body.contains("\"type\":\"tool_result\"") {
                return Some(tool_use("archive", json!({"action": "offer"})));
            }
            let turn = if body.contains("and again") { "second" } else { "first" };
            Some(ANSWER.replace("from the agent", &format!("{turn} model: {id}")))
        }));
        point_at(home, &base);
        let first = home.join("profiles/first");
        std::fs::create_dir_all(&first).unwrap();
        point_at(&first, &base);
        // An idle agent with no messages is not history. Only the returning profile has already chosen permissions.
        std::fs::write(home.join("config.toml"), "[permissions]\nmode = 'ask'\n").unwrap();
        install_claude_probe(home);
        // The agent can use the project, but the SSH login only allows host calls from home.
        let project = home.join("worktree");
        std::fs::create_dir(&project).unwrap();
        let (mut child, _lines) = rt.block_on(agent(&mut env, &project));
        let id = env.agent.clone();
        // Started after the first agent, so that lists know it as Active rather than as earlier history.
        let dormant = lifecycle.then(|| rt.block_on(agent(&mut env, &project)));
        let dormant_id = env.agent.clone();
        env.agent = id.clone();
        let log = home.join("commands.log");
        if lifecycle {
            *env.journey.lock().unwrap() = Some(log.clone());
        }
        let env = Arc::new(env);
        let (port, pin, service) = serve(&rt, env.clone());
        let journey = dormant.map(|(mut process, _lines)| {
            seed(&rt, &client, port, &pin, &dormant_id);
            rt.block_on(process.kill()).unwrap();
            std::fs::write(&log, "").unwrap();
            format!("{dormant_id}|{}", log.display())
        });
        run(port, pin, id, journey, client);
        for profile in ["fresh", "first"] {
            if !home.join("profiles").join(profile).exists() {
                continue;
            }
            rt.block_on(async {
                let cmd = || {
                    let mut cmd = env.process();
                    cmd.args(["--profile", profile, "agent"]);
                    cmd
                };
                let list = cmd().args(["list", "--json"]).output().await.unwrap();
                for line in String::from_utf8_lossy(&list.stdout).lines() {
                    let row: Value = serde_json::from_str(line).unwrap();
                    cmd().args(["stop", row["id"].as_str().unwrap()]).status().await.unwrap();
                }
            });
        }
        if lifecycle {
            // The journey resumes it as a detached agent of its own.
            let _ = rt.block_on(async { env.process().args(["agent", "stop", &dormant_id]).status().await });
        }
        service.abort();
        rt.block_on(child.kill()).unwrap();
    }

    /// One turn of the conversation `id`, so that it has something to read once its agent is gone.
    #[cfg(not(test))]
    fn seed(rt: &tokio::runtime::Runtime, client: &MobileClient, port: u16, pin: &str, id: &str) {
        let wait = |what: &str, ready: &mut dyn FnMut() -> bool| rt.block_on(mu_testutil::wait_until(what, ready));
        client.connect("127.0.0.1".into(), port, USER.into(), pin.into(), String::new()).unwrap();
        client.attach(id.into(), false).unwrap();
        wait("control of the second agent", &mut || {
            let s = client.snapshot();
            s.ready && s.control
        });
        client.prompt("Seeded dormant conversation".into()).unwrap();
        wait("its answer", &mut || {
            let s = client.snapshot();
            !s.running && s.rows.iter().any(|r| r.role == "assistant")
        });
        client.disconnect();
    }

    #[test]
    #[ignore = "requires MU_TEST_BINARY pointing to a built mu"]
    fn a_new_profiles_session_only_model_serves_the_first_task_without_becoming_the_default() {
        const MODEL: &str = "anthropic/claude-haiku-4-5";
        let rt = runtime();
        let wait = |what: &str, ready: &mut dyn FnMut() -> bool| rt.block_on(wait_until(what, ready));
        let bin = std::env::var_os("MU_TEST_BINARY").expect("MU_TEST_BINARY");
        let home = tmp();
        let client = MobileClient::new().unwrap();
        let env = Arc::new(env(&bin, home.path(), &client));
        let base = rt.block_on(model(|req| {
            let (_, body) = req.split_once("\r\n\r\n").unwrap();
            let request: Value = serde_json::from_str(body).unwrap();
            ANSWER.replace("from the agent", request["model"].as_str().unwrap())
        }));
        let profile = home.join("profiles/first");
        std::fs::create_dir_all(&profile).unwrap();
        point_at(&profile, &base);
        let (port, pin, service) = serve(&rt, env.clone());
        client.connect("127.0.0.1".into(), port, USER.into(), pin, "first".into()).unwrap();
        let channel = client.open_host_channel(format!("{USER}@127.0.0.1:{port}/first")).unwrap();

        let before = channel.onboarding_readiness(None).unwrap().unwrap();
        assert!(before.new_profile && before.permission_required && !before.can_send, "{before:?}");
        channel.set_default_permission_mode("ask".into()).unwrap();
        let chosen = channel.onboarding_readiness(Some(MODEL.into())).unwrap().unwrap();
        assert!(chosen.can_send, "{chosen:?}");
        assert_eq!((chosen.ready_model.as_deref(), chosen.default_model), (Some(MODEL), None));

        let agent = client.start_agent_with_options("~".into(), Some(MODEL.into()), None, None).unwrap();
        *env.fresh.lock().unwrap() = Some(agent.id.clone());
        client.attach(agent.id.clone(), false).unwrap();
        wait("control of the new agent", &mut || {
            let s = client.snapshot();
            s.ready && s.control
        });
        client.prompt("hello".into()).unwrap();
        wait("the first answer from the chosen model", &mut || {
            client.snapshot().rows.iter().any(|r| r.role == "assistant" && r.text == "claude-haiku-4-5")
        });
        let after = channel.onboarding_readiness(None).unwrap().unwrap();
        assert_eq!(after.default_model, None);

        client.detach();
        client.stop_agent(agent.id).unwrap();
        service.abort();
    }

    #[test]
    #[ignore = "requires MU_TEST_BINARY pointing to a built mu"]
    fn a_real_agent_runs_a_command_on_a_terminal_the_phone_types_into() {
        let rt = runtime();
        let wait = |what: &str, ready: &mut dyn FnMut() -> bool| rt.block_on(wait_until(what, ready));
        let bin = std::env::var_os("MU_TEST_BINARY").expect("MU_TEST_BINARY");
        let home = tmp();
        let client = MobileClient::new().unwrap();
        let mut env = env(&bin, home.path(), &client);
        let base = rt.block_on(model(|req| {
            if req.contains("\"tool_result\"") {
                ANSWER.replace("from the agent", "the terminal said it")
            } else {
                tool_use("bash", json!({"command": "printf 'Continue? '; read x; echo got-$x", "pty": true}))
            }
        }));
        point_at(home.path(), &base);
        let (_agent, _lines) = rt.block_on(agent(&mut env, home.path()));
        let id = env.agent.clone();
        let (port, pin, service) = serve(&rt, Arc::new(env));
        client.connect("127.0.0.1".into(), port, USER.into(), pin, String::new()).unwrap();
        client.attach(id.clone(), false).unwrap();
        wait("control of the agent", &mut || {
            let s = client.snapshot();
            s.ready && s.control
        });

        client.prompt("run it".into()).unwrap();
        wait("an interactive terminal showing the prompt", &mut || {
            client.terminal_state().is_some_and(|t| t.interactive && screen(&t).contains("Continue?"))
        });
        assert!(client.terminal_state().is_some_and(|t| t.tool == "t1" && !t.closed));
        client.terminal_resize(100, 30).unwrap();
        wait("the terminal's new size", &mut || client.terminal_state().is_some_and(|t| (t.cols, t.rows) == (100, 30)));
        client.terminal_input(b"y\r".to_vec()).unwrap();
        wait("the typed answer reaching the command", &mut || {
            client.terminal_state().is_none_or(|t| screen(&t).contains("got-y"))
        });
        wait("the turn to finish", &mut || {
            client.snapshot().rows.iter().any(|r| r.role == "assistant" && r.text == "the terminal said it")
        });
        if let Some(t) = client.terminal_state() {
            assert!(t.closed, "the command is over: {t:?}");
            client.terminal_dismiss().unwrap();
        }
        wait("the dismissed terminal to disappear", &mut || client.terminal_state().is_none());

        client.detach();
        client.stop_agent(id).unwrap();
        service.abort();
    }

    #[test]
    #[ignore = "requires MU_TEST_BINARY pointing to a built mu"]
    fn a_session_moves_between_two_real_hosts_through_the_phone() {
        let rt = runtime();
        let wait = |what: &str, ready: &mut dyn FnMut() -> bool| rt.block_on(wait_until(what, ready));
        let bin = std::env::var_os("MU_TEST_BINARY").expect("MU_TEST_BINARY");
        let (home_a, home_b) = (tmp(), tmp());
        // The isolated hosts have only their own home on PATH. Migration needs Git on both ends.
        let git = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|dir| dir.join("git"))
            .find(|path| path.is_file())
            .unwrap();
        for home in [&home_a, &home_b] {
            std::os::unix::fs::symlink(&git, home.join("git")).unwrap();
        }
        let (phone_a, phone_b) = (MobileClient::new().unwrap(), Arc::new(MobileClient::new().unwrap()));
        let (mut env_a, mut env_b) = (env(&bin, home_a.path(), &phone_a), env(&bin, home_b.path(), &phone_b));
        let base = rt.block_on(model(|_| ANSWER.to_owned()));
        point_at(home_a.path(), &base);
        point_at(home_b.path(), &base);

        // A Git workspace with a modified and an untracked file travels with the session.
        let work = mu_testutil::repo();
        std::fs::write(work.join("a.txt"), "edited on the source\n").unwrap();
        std::fs::write(work.join("new.txt"), "untracked\n").unwrap();

        let (_agent, _lines) = rt.block_on(agent(&mut env_a, &work));
        let id = env_a.agent.clone();
        env_b.agent = id.clone();
        let (port_a, pin_a, service_a) = serve(&rt, Arc::new(env_a));
        let (port_b, pin_b, service_b) = serve(&rt, Arc::new(env_b));
        phone_a.connect("127.0.0.1".into(), port_a, USER.into(), pin_a, String::new()).unwrap();
        phone_b.connect("127.0.0.1".into(), port_b, USER.into(), pin_b, String::new()).unwrap();
        assert!(phone_b.agent_overview().unwrap().agents.is_empty(), "the destination starts empty");

        phone_a.attach(id.clone(), false).unwrap();
        wait("control of the source agent", &mut || {
            let s = phone_a.snapshot();
            s.ready && s.control
        });
        phone_a.prompt("hello".into()).unwrap();
        wait("the answer", &mut || {
            phone_a.snapshot().rows.iter().any(|r| r.role == "assistant" && r.text == "from the agent")
        });
        wait("an idle, saved session", &mut || {
            let s = phone_a.snapshot();
            !s.running && !s.sending && !s.session_path.is_empty()
        });
        assert_eq!(phone_a.move_blocker(), None);

        let moved = phone_a.move_session(phone_b.clone()).unwrap();
        assert_eq!(moved.id, id);
        assert!(moved.source_archived, "{}", moved.notice);
        let dir = PathBuf::from(&moved.cwd);
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "edited on the source\n");
        assert_eq!(std::fs::read_to_string(dir.join("new.txt")).unwrap(), "untracked\n");
        assert_eq!(std::fs::read_to_string(dir.join("b.txt")).unwrap(), "one\n");

        let source = phone_a.agent_overview().unwrap();
        assert!(source.agents.iter().all(|a| a.id != id), "the source agent stopped");
        assert!(source.ended.iter().all(|e| e.id != id), "the archived source leaves Recent");
        let destination = phone_b.agent_overview().unwrap();
        assert!(destination.agents.iter().any(|a| a.id == id), "{:?}", destination.agents);

        phone_a.detach();
        phone_b.attach(id.clone(), false).unwrap();
        wait("history on the destination", &mut || {
            let s = phone_b.snapshot();
            s.ready && s.control && s.rows.iter().any(|r| r.role == "assistant" && r.text == "from the agent")
        });
        let rows = phone_b.snapshot().rows;
        assert_eq!(rows.iter().filter(|r| r.role == "user" && r.text == "hello").count(), 1);
        phone_b.prompt("again".into()).unwrap();
        wait("the moved agent answering", &mut || {
            phone_b.snapshot().rows.iter().filter(|r| r.role == "assistant" && r.text == "from the agent").count() == 2
        });

        phone_b.detach();
        phone_b.stop_agent(id).unwrap();
        service_a.abort();
        service_b.abort();
    }
}
