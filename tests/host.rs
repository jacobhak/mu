//! `mu host --stdio`: the real binary as a host process, a private `MU_HOME`, and a scripted client speaking the
//! agent's wire lines over its stdin and stdout. It answers host calls and holds no session.
use mu_base::events::Command as AgentCommand;
use mu_base::wire::{ClientLine, WIRE};
use mu_front::host::usage::{USAGE, USAGE_WIRE, UsageArgs, UsageRange, UsageReply};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

fn home() -> mu_testutil::TempDir {
    let home = mu_testutil::tmp();
    std::fs::create_dir_all(home.join("empty-bin")).unwrap();
    home
}

fn mu(home: &Path, cwd: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_mu"));
    c.current_dir(cwd)
        .env("MU_TEST_HOME", home)
        .env("MU_HOME", home)
        .env("HOME", home)
        .env("PATH", home.join("empty-bin"))
        .env_remove("MU_PROFILE")
        .env_remove("OMP_PROFILE")
        .env_remove("PI_PROFILE")
        .env_remove("PI_CODING_AGENT_DIR")
        .env_remove("MU_GATEWAY_URL")
        .env_remove("MU_THEME")
        .env_remove("ANTHROPIC_API_KEY");
    c
}

/// A host process and its two streams. Reads wait at most 20 s, on a thread of their own.
struct HostProc {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: mpsc::Receiver<Option<Value>>,
}

impl HostProc {
    fn start(home: &Path, cwd: &Path) -> Self {
        let mut child = mu(home, cwd)
            .args(["host", "--stdio"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take();
        let stdout: ChildStdout = child.stdout.take().unwrap();
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            let mut r = BufReader::new(stdout);
            loop {
                let mut line = String::new();
                match r.read_line(&mut line) {
                    Ok(0) | Err(_) => {
                        let _ = tx.send(None);
                        return;
                    }
                    Ok(_) => {
                        let _ = tx.send(Some(serde_json::from_str(&line).unwrap_or(Value::Null)));
                    }
                }
            }
        });
        Self { child, stdin, lines }
    }

    fn send(&mut self, v: Value) {
        let stdin = self.stdin.as_mut().unwrap();
        writeln!(stdin, "{v}").unwrap();
        stdin.flush().unwrap();
    }

    /// The next line; `None` at the end of the stream.
    fn next(&mut self) -> Option<Value> {
        self.lines.recv_timeout(Duration::from_secs(20)).expect("a line within 20 s")
    }

    fn hello(&mut self, host_only: bool) -> Value {
        self.send(
            json!({"hello": {"wire": WIRE, "version": "test", "host": "test", "client": "c", "host_only": host_only}}),
        );
        self.next().expect("an answer to the hello")
    }

    fn call(&mut self, id: u64, call: &str, args: Value) -> Value {
        self.send(json!({"host": {"id": id, "call": call, "args": args}}));
        loop {
            let line = self.next().expect("the reply");
            if line["hostReply"]["id"] == id {
                return line["hostReply"]["result"].clone();
            }
        }
    }

    /// Whether the process ends within `wait`.
    fn ends_within(&mut self, wait: Duration) -> Option<i32> {
        let end = std::time::Instant::now() + wait;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.code();
            }
            if std::time::Instant::now() >= end {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for HostProc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn host_mcp_writes_survive_restart_without_an_omp_home() {
    let (home, cwd) = (home(), mu_testutil::tmp());
    let mut host = HostProc::start(&home, &cwd);
    host.hello(true);
    for (id, level, path) in [(1, "User", home.join("mcp.json")), (2, "Project", cwd.join(".mu/mcp.json"))] {
        let entry = json!({"Typed": {"command":format!("missing-{id}")}});
        let result = host.call(id, "mcp_add", json!([level, format!("server{id}"), entry]));
        assert_eq!(result["Ok"], json!(path), "{result}");
        assert!(path.exists());
    }
    drop(host);
    let mut host = HostProc::start(&home, &cwd);
    host.hello(true);
    let rows = host.call(3, "mcp_servers", json!(false));
    assert_eq!(rows["Ok"]["servers"].as_array().unwrap().len(), 2, "{rows}");
    let deps = host.call(4, "dependencies", Value::Null);
    let entries = deps["Ok"].as_array().unwrap();
    assert!(entries.iter().any(|d| d["id"] == "mcp:server1"));
    assert!(!entries.iter().any(|d| d["id"] == "mcp:server2"), "untrusted project server");
    assert!(!cwd.join(".omp").exists() && !home.join(".omp").exists());
}

#[test]
fn remote_activation_is_confirmed_once_and_visible_on_the_same_connection() {
    let (home, cwd) = (home(), mu_testutil::tmp());
    std::fs::create_dir(home.join("bin")).unwrap();
    for id in ["omp", "pi"] {
        mu_testutil::write_executable(home.join("bin").join(id), "#!/bin/sh\necho 1.0.0\n");
    }
    let mut host = HostProc::start(&home, &cwd);
    host.hello(true);
    let plan = host.call(1, "dependency_plan", json!({"id":"pi", "action":"activate"}));
    assert!(plan["Ok"]["facts"]["host"].as_str().is_some_and(|s| s.contains(&*home.display().to_string())), "{plan}");
    assert!(!home.join("config.toml").exists());
    let args = json!({"plan":plan["Ok"]["plan"]});
    host.send(json!({"host":{"id":2,"call":"dependency_run","args":args}}));
    let (mut done, mut accepted) = (false, false);
    for _ in 0..12 {
        let line = host.next().unwrap();
        if line["hostReply"]["id"] == 2 {
            assert!(line["hostReply"]["result"].get("Ok").is_some(), "{line}");
            accepted = true;
        } else if let Some(result) = line["pushed"]["data"].get("Done") {
            assert_eq!(line["pushed"]["name"], "dependency_step");
            assert!(result.get("Ok").is_some(), "{line}");
            done = true;
        }
        if done && accepted {
            break;
        }
    }
    assert!(done && accepted);
    assert!(host.call(3, "dependency_run", args).get("Err").is_some());
    let deps = host.call(4, "dependencies", Value::Null);
    let active: Vec<_> =
        deps["Ok"].as_array().unwrap().iter().filter(|d| d["enabled"] == true).map(|d| &d["id"]).collect();
    assert_eq!(active, ["pi"], "{deps}");
}

#[test]
fn a_host_only_connection_answers_host_calls_and_creates_no_session_or_owner_record() {
    let (home, cwd) = (home(), mu_testutil::tmp());
    let mut host = HostProc::start(&home, &cwd);
    let hello = host.hello(true);
    assert_eq!(hello["hello"]["wire"], WIRE, "{hello}");
    assert!(hello["hello"]["host"]["home"].is_string(), "the host's facts: {hello}");

    let completions = host.call(1, "completions", Value::Null);
    assert!(completions["Ok"]["entries"].is_array(), "{completions}");
    let servers = host.call(2, "mcp_servers", json!(false));
    assert!(servers.get("Ok").is_some(), "{servers}");
    let unknown = host.call(3, "no-such-call", Value::Null);
    assert!(unknown["Err"].as_str().unwrap().contains("no-such-call"), "{unknown}");

    let sessions = home.join("sessions");
    let files = |dir: &Path| -> usize {
        std::fs::read_dir(dir)
            .map(|d| d.flatten().filter(|e| e.path().is_file() || e.path().is_dir()).count())
            .unwrap_or(0)
    };
    assert_eq!(files(&sessions), 0, "no session directory entry");
    let run = home.join("run");
    assert_eq!(files(&run), 0, "no owner record");
    let listed = mu(&home, &cwd).args(["agent", "list", "--json"]).output().unwrap();
    assert!(String::from_utf8_lossy(&listed.stdout).trim().is_empty(), "not an agent: {listed:?}");
}

#[test]
fn host_only_streams_ignore_reliable_messages() {
    let (home, cwd) = (home(), mu_testutil::tmp());
    let mut host = HostProc::start(&home, &cwd);
    assert_eq!(host.hello(true)["hello"]["wire"], WIRE);
    let message = ClientLine::Message { id: 1, command: AgentCommand::Prompt("no session here".into()) };
    host.send(serde_json::to_value(message).unwrap());
    host.send(json!({"host": {"id": 1, "call": "completions", "args": null}}));
    loop {
        let line = host.next().expect("host call reply after the ignored message");
        assert!(line.get("receipt").is_none(), "a host-only stream has no session queue: {line}");
        if line["hostReply"]["id"] == 1 {
            assert!(line["hostReply"]["result"]["Ok"]["entries"].is_array(), "{line}");
            break;
        }
    }
}

#[test]
fn usage_returns_cached_limits_without_a_session_or_gateway() {
    let (home, cwd) = (home(), mu_testutil::tmp());
    std::fs::create_dir(home.join("usage")).unwrap();
    std::fs::write(home.join("usage/limits.json"), br#"{"fetched_at":123,"accounts":[]}"#).unwrap();
    let mut host = HostProc::start(&home, &cwd);
    host.hello(true);
    let args = UsageArgs { range: UsageRange::Hours24, refresh_limits: false };
    let result = host.call(1, USAGE, serde_json::to_value(args).unwrap());
    let reply: UsageReply = serde_json::from_value(result["Ok"].clone()).unwrap();
    assert_eq!(reply.stats.totals.replies, 0);
    assert_eq!(reply.limits.unwrap().fetched_at, 123);
    assert_eq!(reply.limits_error, None);
    assert!(!reply.host.is_empty());

    let args = UsageArgs { refresh_limits: true, ..args };
    let result = host.call(2, USAGE, serde_json::to_value(args).unwrap());
    let reply: UsageReply = serde_json::from_value(result["Ok"].clone()).unwrap();
    assert_eq!(reply.limits.unwrap().fetched_at, 123);
    assert!(reply.limits_error.unwrap().contains("no gateway"));
}

#[test]
fn usage_refuses_old_wire_without_ending_the_connection() {
    let (home, cwd) = (home(), mu_testutil::tmp());
    let mut host = HostProc::start(&home, &cwd);
    host.send(json!({"hello": {"wire": USAGE_WIRE - 1, "version": "test", "host_only": true}}));
    let hello = host.next().unwrap();
    assert_eq!(hello["hello"]["wire"], USAGE_WIRE - 1, "{hello}");
    let result = host.call(1, USAGE, json!({"range": "24h", "refresh_limits": false}));
    assert!(result["Err"].as_str().unwrap().contains("usage requires wire"));
    assert!(host.call(2, "completions", Value::Null)["Ok"]["entries"].is_array());
}

#[test]
fn closing_stdin_ends_the_host_process() {
    let (home, cwd) = (home(), mu_testutil::tmp());
    let mut host = HostProc::start(&home, &cwd);
    host.hello(true);
    host.stdin = None;
    assert_eq!(host.ends_within(Duration::from_secs(5)), Some(0), "it ends with its connection");
}

#[test]
fn detach_ends_it_too() {
    let (home, cwd) = (home(), mu_testutil::tmp());
    let mut host = HostProc::start(&home, &cwd);
    host.hello(true);
    host.send(json!("detach"));
    assert_eq!(host.ends_within(Duration::from_secs(5)), Some(0));
}

#[test]
fn a_hello_that_is_not_host_only_is_refused() {
    let (home, cwd) = (home(), mu_testutil::tmp());
    let mut host = HostProc::start(&home, &cwd);
    let answer = host.hello(false);
    assert!(answer["error"].as_str().unwrap().contains("host_only"), "{answer}");
    assert_eq!(host.ends_within(Duration::from_secs(5)), Some(1));
}

#[test]
fn a_different_wire_number_is_refused() {
    let (home, cwd) = (home(), mu_testutil::tmp());
    let mut host = HostProc::start(&home, &cwd);
    host.send(
        json!({"hello": {"wire": WIRE + 1, "version": "test", "host": "test", "client": "c", "host_only": true}}),
    );
    let answer = host.next().unwrap();
    let error = answer["error"].as_str().unwrap();
    assert!(error.contains("wire") && error.contains("update mu on the remote"), "{answer}");
    assert_eq!(host.ends_within(Duration::from_secs(5)), Some(1));
}
