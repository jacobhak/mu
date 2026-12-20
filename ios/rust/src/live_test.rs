//! Exercise the public mobile API over loopback SSH without a shell or a user account.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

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

use crate::{MobileClient, Snapshot};

use crate::agent_test::ANSWER;

const USER: &str = "tester";

struct Env {
    bin: OsString,
    home: PathBuf,
    agent: String,
    allowed: String,
    resume: Mutex<Option<String>>,
    fresh: Mutex<Option<String>>,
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

    fn args(&self, command: &str) -> Option<Vec<String>> {
        let list = "mu agent list --json --mobile";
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
        } else if command == "mu agent list --json --mobile --watch-states" {
            vec!["agent", "list", "--json", "--mobile", "--watch-states"]
        } else if command == "mu host --stdio --sources" {
            vec!["host", "--stdio", "--sources"]
        } else if command == "mu host --stdio"
            || command == format!("cd -- '{}' && mu host --stdio", self.home.display())
        {
            vec!["host", "--stdio"]
        } else if command == attach || command == format!("gw-attach {}", self.agent) {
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
        let Some(args) = self.env.args(&command) else {
            session.channel_failure(channel)?;
            return Ok(());
        };
        let started = std::time::Instant::now();
        let mut child = self
            .env
            .process()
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

    // A session source on the SSH host reaches a remote "devbox": it lists a row whose own command opens the agent
    // (the row's id is not the agent's), starts agents with `new`, and stops and cancels by writing marker files.
    let source = home.join("source.sh");
    let script = source.display();
    let (stopped, cancelled) = (home.join("stopped"), home.join("cancelled"));
    std::fs::write(
        &source,
        format!(
            r#"case "$1" in
rows)
  printf '%s\n' '{{"remote":"devbox","new":["/bin/sh","{script}","new"],"list_complete":true}}'
  printf '%s\n' '{{"id":"gw-row","host":"devbox","cwd":"{cwd}","attach":"gw-attach {id}","stop":["/bin/sh","{script}","stop"],"cancel":["/bin/sh","{script}","cancel"]}}'
  ;;
new) shift; printf '%s\n' "$*" > '{new}'
  printf '%s\n' '{{"id":"gw-row","host":"devbox","cwd":"/srv/new","attach":"gw-attach {id}"}}' ;;
stop) echo stop > '{stopped}' ;;
cancel) echo cancel > '{cancelled}' ;;
esac
"#,
            cwd = home.path().display(),
            new = home.join("new-args").display(),
            stopped = stopped.display(),
            cancelled = cancelled.display(),
        ),
    )
    .unwrap();
    std::fs::write(
        home.join("config.toml"),
        format!("[sessions]\nsources = [[\"/bin/sh\", \"{script}\", \"rows\"]]\n"),
    )
    .unwrap();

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
    let discovery = client.connect("127.0.0.1".into(), port, USER.into(), pin, String::new()).unwrap();
    assert!(discovery.sources);
    let agents = discovery.agents;
    eprintln!("login and initial list: {:?}", start.elapsed());
    assert!(agents.iter().any(|a| a.id == id), "{agents:?}");
    let start = std::time::Instant::now();
    let live = client.agent_overview().unwrap();
    eprintln!("list on authenticated SSH: {:?}", start.elapsed());
    assert_eq!(live.agents, agents);

    let document = home.join("example.txt");
    std::fs::write(&document, "text from the remote host").unwrap();
    let files = client.outline(home.display().to_string()).unwrap();
    assert!(files.iter().any(|f| f.name == "example.txt"));
    assert_eq!(
        client.read_file(document.display().to_string()).unwrap().text.as_deref(),
        Some("text from the remote host")
    );

    // Through the gateway: the real host process lists the source's rows, and the agent is reached by the row's command.
    let names: Vec<_> = client.destinations().unwrap().into_iter().map(|d| d.name).collect();
    assert_eq!(names, ["", "devbox"]);
    let remote = client.select_destination("devbox".into()).unwrap();
    assert_eq!(remote.agents.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["gw-row"]);
    assert!(client.complete_directories("/".into()).is_err() && client.review(home.display().to_string()).is_err());
    client.attach("gw-row".into(), false).unwrap();
    wait("control through the gateway", &mut || {
        let s = client.snapshot();
        s.ready && s.control
    });
    let files = client.outline(home.display().to_string()).unwrap();
    assert!(files.iter().any(|f| f.name == "example.txt"), "inspection runs through the attached agent");
    client.detach();
    client.cancel_agent("gw-row".into()).unwrap();
    client.stop_agent("gw-row".into()).unwrap();
    assert_eq!(std::fs::read_to_string(&cancelled).unwrap().trim(), "cancel");
    assert_eq!(std::fs::read_to_string(&stopped).unwrap().trim(), "stop");
    let started = client.start_agent("/srv/new".into()).unwrap();
    assert_eq!((started.id.as_str(), started.cwd.as_str()), ("gw-row", "/srv/new"));
    assert_eq!(std::fs::read_to_string(home.join("new-args")).unwrap().trim(), "--dir /srv/new");
    client.select_destination(String::new()).unwrap();
    assert!(client.agent_overview().unwrap().agents.iter().all(|a| a.id != "gw-row"));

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
    client.model_choices(home.display().to_string()).unwrap();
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
    let badge = || client.workspace_agents().unwrap().into_iter().find(|a| a.id == id).unwrap().state;
    assert_eq!(badge(), "locked");
    assert_eq!(client.unlock_agent(id.clone()).unwrap(), "The agent's state is unlocked.");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while badge() == "locked" {
        assert!(std::time::Instant::now() < deadline, "agent stayed locked");
    }
    client.attach(id.clone(), false).unwrap();
    wait("history after resuming an ended session", &mut || said(&client.snapshot()));
    client.detach();
    client.stop_agent(id).unwrap();
    let fresh = client.start_agent("~/".into()).unwrap();
    *env.fresh.lock().unwrap() = Some(fresh.id.clone());
    client.stop_agent(fresh.id).unwrap();
    assert_eq!(PathBuf::from(fresh.cwd), home.path());
    service.abort();
}
