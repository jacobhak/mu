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
        Self::spawn(mu(home, cwd).args(["host", "--stdio"]))
    }

    fn spawn(command: &mut Command) -> Self {
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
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
    #[track_caller]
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

fn watched_record(run: &Path, session: &Path, second: u32) -> (std::fs::File, std::path::PathBuf) {
    let id = mu_session::session::list::id_of(session);
    let record = run.join(format!("{id}.json"));
    let tmp = run.join(format!(".{id}.tmp"));
    let mut file = std::fs::File::create(&tmp).unwrap();
    mu_base::process::try_flock(&file, libc::LOCK_EX).unwrap();
    let row = json!({
        "pid": std::process::id(), "print_run": false, "kind": "agent", "running": false,
        "started": format!("2026-11-30T10:00:{second:02}Z"), "session": session.canonicalize().unwrap(),
        "cwd": session.parent().unwrap(), "version": "test-build", "wire": 38, "min_wire": 26,
    });
    file.write_all(row.to_string().as_bytes()).unwrap();
    std::fs::rename(tmp, &record).unwrap();
    (file, record)
}

#[test]
fn model_picker_exclusions_follow_the_profile_across_live_hosts() {
    use mu_front::host::models::{MODEL_ROWS, SET_MODEL_EXCLUDED};
    let home = home();
    let mut a = HostProc::start(&home, &home);
    let mut b = HostProc::start(&home, &home);
    a.hello(true);
    b.hello(true);
    let edit = |host: &mut HostProc, n, id: &str, excluded: bool| {
        host.call(n, SET_MODEL_EXCLUDED, json!({"id": id, "excluded": excluded}))["Ok"]["excluded"].clone()
    };
    assert_eq!(edit(&mut a, 1, "p/a", true), json!(["p/a"]));
    assert_eq!(b.call(1, MODEL_ROWS, Value::Null)["Ok"]["excluded"], json!(["p/a"]));
    assert_eq!(edit(&mut b, 2, "p/b", true), json!(["p/a", "p/b"]));
    assert_eq!(edit(&mut a, 2, "p/a", false), json!(["p/b"]));
}

#[test]
fn agent_list_watch_streams_only_changed_rows() {
    use mu_base::prlink::GithubRepo;
    use std::os::unix::fs::FileExt;
    use std::time::UNIX_EPOCH;

    let home = home();
    let cwd = mu_testutil::tmp();
    let run = home.join("run");
    std::fs::create_dir(&run).unwrap();
    let outside = cwd.join("resumed-from-here");
    std::fs::create_dir(&outside).unwrap();
    let a = outside.join("first.jsonl");
    let b = outside.join("second.jsonl");
    let slot = r#"{"type":"title","v":1,"title":""}"#;
    let message = json!({ "type": "message", "message": mu_base::message::Message::user("first\nline") });
    std::fs::write(&a, format!("{slot:255}\n{message}\n")).unwrap();
    std::fs::write(&b, "").unwrap();
    let (a_held, a_rec) = watched_record(&run, &a, 0);
    let (_b_held, b_rec) = watched_record(&run, &b, 1);

    let one_shot = mu(&home, &cwd).args(["agent", "list", "--json"]).output().unwrap();
    assert!(one_shot.status.success());
    let ordinary: Vec<Value> = BufReader::new(one_shot.stdout.as_slice())
        .lines()
        .map(|line| serde_json::from_str(&line.unwrap()).unwrap())
        .collect();
    let mut watch = HostProc::spawn(mu(&home, &cwd).args(["agent", "list", "--json", "--watch"]));
    let first = watch.next().unwrap();
    assert_eq!(first["reset"], true);
    assert_eq!(first["removed"], json!([]));
    let rows = first["upsert"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["id"], "first");
    assert_eq!(rows[0]["first_prompt"], "first line");
    assert!(rows[0]["modified"].is_i64());
    for (row, mut expected) in rows.iter().zip(ordinary) {
        let fields = expected.as_object_mut().unwrap();
        for key in ["kind", "version", "stale", "wire", "min_wire"] {
            fields.remove(key);
        }
        expected["first_prompt"] = if expected["id"] == "first" { json!("first line") } else { Value::Null };
        let path = if expected["id"] == "first" { &a } else { &b };
        let modified = path.metadata().unwrap().modified().unwrap().duration_since(UNIX_EPOCH).unwrap().as_secs();
        expected["modified"] = json!(modified);
        assert_eq!(*row, expected);
    }

    let mut record: Value = serde_json::from_slice(&std::fs::read(&a_rec).unwrap()).unwrap();
    record["running"] = json!(true);
    // Like owner::rewrite_with, close the writer after each update. FSEvents can wait for that close.
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&a_rec)
        .unwrap()
        .write_all_at(format!("{record} ").as_bytes(), 0)
        .unwrap();
    let next = watch.next().unwrap();
    assert_eq!(next["reset"], false);
    assert_eq!(next["removed"], json!([]));
    assert_eq!(next["upsert"].as_array().unwrap().len(), 1);
    assert_eq!(next["upsert"][0]["id"], "first");
    assert_eq!(next["upsert"][0]["running"], true);

    let modified = rows[0]["modified"].as_u64().unwrap() + 10;
    std::fs::File::open(&a).unwrap().set_modified(UNIX_EPOCH + Duration::from_secs(modified)).unwrap();
    let next = watch.next().unwrap();
    assert_eq!(next["upsert"].as_array().unwrap().len(), 1);
    assert_eq!(next["upsert"][0]["modified"], modified);
    assert_eq!(next["upsert"][0]["first_prompt"], "first line");

    mu_session::session::file::rewrite_title_slot(&a, "Renamed", "user").unwrap();
    let next = watch.next().unwrap();
    assert_eq!(next["upsert"].as_array().unwrap().len(), 1);
    assert_eq!(next["upsert"][0]["title"], "Renamed");
    assert!(next["upsert"][0].get("first_prompt").is_none());

    let repo = GithubRepo { host: "github.com".into(), owner: "acme".into(), name: "widget".into() };
    mu_session::session::prs::set_repo(&a, Some(repo.clone())).unwrap();
    let next = watch.next().unwrap();
    assert_eq!(next["upsert"].as_array().unwrap().len(), 1);
    assert_eq!(next["upsert"][0]["repo"], json!(repo));

    // No directory change accompanies dropping a flock; a repair may already be queued before the refresh.
    mu_base::process::try_flock(&a_held, libc::LOCK_UN).unwrap();
    writeln!(watch.stdin.as_mut().unwrap(), "refresh").unwrap();
    let next = watch.next().unwrap();
    if next.get("refresh").is_none() {
        assert_eq!(next, json!({ "reset": false, "upsert": [], "removed": ["first"] }));
        assert_eq!(watch.next().unwrap(), json!({ "reset": false, "upsert": [], "removed": [], "refresh": true }));
    } else {
        assert_eq!(next, json!({ "reset": false, "upsert": [], "removed": ["first"], "refresh": true }));
    }
    std::fs::remove_file(b_rec).unwrap();
    assert_eq!(watch.next().unwrap(), json!({ "reset": false, "upsert": [], "removed": ["second"] }));
    writeln!(watch.stdin.as_mut().unwrap(), "refresh").unwrap();
    assert_eq!(watch.next().unwrap(), json!({ "reset": false, "upsert": [], "removed": [], "refresh": true }));
    drop(watch.stdin.take());
    assert!(watch.next().is_none());
    assert!(watch.child.wait().unwrap().success());
}

#[test]
fn agent_list_watch_finds_the_first_agent_and_can_project_remote_rows() {
    let home = home();
    let cwd = mu_testutil::tmp();
    let mut watch = HostProc::spawn(mu(&home, &cwd).args(["agent", "list", "--json", "--watch", "--remote"]));
    assert_eq!(watch.next().unwrap(), json!({ "reset": true, "upsert": [], "removed": [] }));
    let run = home.join("run");
    std::fs::create_dir(&run).unwrap();
    let session = cwd.join("somewhere-else.jsonl");
    std::fs::write(&session, "").unwrap();
    let (_held, _) = watched_record(&run, &session, 0);
    let delta = watch.next().unwrap();
    assert_eq!(delta["reset"], false);
    assert_eq!(delta["removed"], json!([]));
    assert_eq!(
        delta["upsert"],
        json!([{
            "id": "somewhere-else", "kind": "agent", "cwd": cwd.path(), "started": 1796032800_i64, "title": null,
            "client": null, "clients": [], "running": false, "waiting": false, "locked": false,
            "version": "test-build", "stale": true
        }])
    );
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
fn mcp_import_preview_hides_raw_entries_and_keeps_late_writes() {
    let (home, cwd) = (home(), mu_testutil::tmp());
    let source = home.join(".claude.json");
    std::fs::write(&source, r#"{"mcpServers":{"web":{"url":"https://example.test/mcp?token=fixture-only"},"other":{"command":"test-program","args":["fixture-only"]}}}"#).unwrap();
    let mut host = HostProc::start(&home, &cwd);
    host.hello(true);
    let preview = host.call(1, "mcp_servers", json!(true));
    let rows = preview["Ok"]["found"].as_array().unwrap();
    let web = rows.iter().position(|row| row["name"] == "web").unwrap_or_else(|| panic!("{preview}"));
    let other = rows.iter().position(|row| row["name"] == "other").unwrap_or_else(|| panic!("{preview}"));
    assert_eq!(rows[web]["target"], "https://example.test");
    assert!(!preview.to_string().contains("fixture-only"));
    let target = home.join("mcp.json");
    assert!(!target.exists());
    std::fs::write(&target, r#"{"mcpServers":{"web":{"command":"mine"}}}"#).unwrap();
    assert!(host.call(2, "mcp_add", json!(["User", "web", {"Found": web}])).get("Err").is_some());
    let applied = host.call(3, "mcp_add", json!(["User", "other", {"Found": other}]));
    assert_eq!(applied["Ok"], json!(target), "{applied}");
    let saved: Value = serde_json::from_slice(&std::fs::read(target).unwrap()).unwrap();
    assert_eq!(saved["mcpServers"]["web"]["command"], "mine");
    assert_eq!(saved["mcpServers"]["other"]["args"][0], "fixture-only");
}

#[test]
fn a_confirmed_mcp_row_is_the_one_its_listing_showed() {
    let (home, cwd) = (home(), mu_testutil::tmp());
    let source = home.join(".claude.json");
    let server = |command: &str| json!({"mcpServers":{"web":{"command":command}}}).to_string();
    std::fs::write(&source, server("shown")).unwrap();
    let mut host = HostProc::start(&home, &cwd);
    host.hello(true);
    let shown = host.call(1, "mcp_servers", json!(true))["Ok"]["preview"].clone();
    std::fs::write(&source, server("replaced")).unwrap();
    assert_ne!(host.call(2, "mcp_servers", json!(true))["Ok"]["preview"], shown);
    let unknown = host.call(3, "mcp_add", json!(["User", "web", {"Previewed": {"preview": "unknown", "row": 0}}]));
    assert!(unknown.get("Err").is_some(), "{unknown}");
    let added = host.call(4, "mcp_add", json!(["User", "web", {"Previewed": {"preview": shown, "row": 0}}]));
    assert!(added.get("Ok").is_some(), "{added}");
    let saved: Value = serde_json::from_slice(&std::fs::read(home.join("mcp.json")).unwrap()).unwrap();
    assert_eq!(saved["mcpServers"]["web"]["command"], "shown");
}

#[test]
fn a_confirmed_import_is_refused_once_its_source_changed() {
    let (home, cwd) = (home(), mu_testutil::tmp());
    let pi = home.join(".pi/agent");
    let codex = home.join("codex");
    std::fs::create_dir_all(&pi).unwrap();
    std::fs::create_dir(&codex).unwrap();
    std::fs::write(pi.join("settings.json"), r#"{"theme":"dark"}"#).unwrap();
    std::fs::write(codex.join("config.toml"), "model = 'gpt-shown'\n").unwrap();
    let mut h = HostProc::spawn(mu(&home, &cwd).env("CODEX_HOME", &codex).args(["host", "--stdio"]));
    h.hello(true);
    let offers = |h: &mut HostProc, id| {
        let listed = h.call(id, "import_offers", json!({"include_runtimes": true}));
        let rows = listed["Ok"].as_array().unwrap().clone();
        move |source: &str| {
            let row = rows.iter().find(|row| row["source"] == source).unwrap_or_else(|| panic!("{listed}"));
            json!({"source": source, "preview": row["preview"]})
        }
    };
    let shown = offers(&mut h, 1);
    std::fs::write(pi.join("auth.json"), r#"{"anthropic":{"type":"api_key","key":"fixture-unshown-key"}}"#).unwrap();
    std::fs::write(codex.join("config.toml"), "model = 'gpt-unshown'\n").unwrap();
    // A later listing does not take over what is waiting to be confirmed.
    let again = offers(&mut h, 2);
    for (id, source) in [(3, "pi"), (4, "codex")] {
        let refused = h.call(id, "import_models", shown(source));
        assert!(refused["Err"].as_str().is_some_and(|e| e.contains("changed")), "{refused}");
    }
    assert!(!home.join("auth.json").exists() && !home.join("models.toml").exists());
    assert!(!home.join("config.toml").exists());

    let applied = h.call(5, "import_models", again("pi"));
    assert!(applied.get("Ok").is_some(), "{applied}");
    assert!(home.join("auth.json").exists());
    let applied = h.call(6, "import_models", again("codex"));
    assert!(applied.get("Ok").is_some(), "{applied}");
    assert!(std::fs::read_to_string(home.join("models.toml")).unwrap().contains("gpt-unshown"));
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
fn onboarding_survives_partial_setup_and_keeps_settings_in_the_active_profile() {
    let (home, cwd) = (home(), mu_testutil::tmp());
    let profile = home.join("profiles/work");
    std::fs::write(home.join("config.toml"), "[permissions]\nmode = 'yolo'\n").unwrap();
    let start = || HostProc::spawn(mu(&home, &cwd).env("MU_PROFILE", "work").args(["host", "--stdio"]));
    let mut host = start();
    host.hello(true);
    let before = host.call(1, "onboarding_readiness", Value::Null);
    assert_eq!(before["Ok"]["new_profile"], true, "{before}");
    assert_eq!(before["Ok"]["permission_required"], true);
    assert!(before["Ok"]["saved_permission"].is_null());
    assert_eq!(before["Ok"]["model"]["state"], "no_model");

    std::fs::write(profile.join("models.toml"), "set = 'work'\n[sets.work]\nsmol = 'test-local/small'\n").unwrap();
    drop(host);
    let mut host = start();
    host.hello(true);
    let sign_in = host.call(1, "onboarding_readiness", json!({"selector": "anthropic/test"}));
    assert_eq!(sign_in["Ok"]["permission_required"], true, "{sign_in}");
    assert_eq!(sign_in["Ok"]["model"]["issue"], "sign_in", "{sign_in}");

    let saved = host.call(2, "permissions_set_mode", json!({"mode": "ask"}));
    assert!(saved.get("Ok").is_some(), "{saved}");
    std::fs::write(
        profile.join("providers.toml"),
        "[providers.test-local]\nbase_url = 'http://127.0.0.1:1'\nauth = 'none'\n",
    )
    .unwrap();
    let session = host.call(3, "onboarding_readiness", json!({"selector": "test-local/example:low"}));
    assert_eq!(session["Ok"]["new_profile"], true, "{session}");
    assert_eq!(session["Ok"]["permission_required"], false);
    assert_eq!(session["Ok"]["saved_permission"], "ask");
    assert_eq!(session["Ok"]["model"]["state"], "ready", "{session}");
    assert!(session["Ok"]["default_model"].is_null(), "session preflight must not save a default");

    let save = host.call(4, "onboarding_set_default", json!({"selector": "test-local/example:low"}));
    assert!(save.get("Ok").is_some(), "{save}");
    let after = host.call(5, "onboarding_readiness", Value::Null);
    assert_eq!(after["Ok"]["model"]["selector"], "test-local/example:low", "{after}");
    let config = std::fs::read_to_string(profile.join("models.toml")).unwrap().parse::<toml::Table>().unwrap();
    assert_eq!(config["sets"]["work"]["default"].as_str(), Some("test-local/example:low"));
    assert_eq!(config["sets"]["work"]["smol"].as_str(), Some("test-local/small"));
    assert!(!home.join("models.toml").exists());
    assert_eq!(std::fs::read_to_string(home.join("config.toml")).unwrap(), "[permissions]\nmode = 'yolo'\n");

    let history = profile.join("sessions/project");
    std::fs::create_dir_all(&history).unwrap();
    std::fs::write(history.join("entry.jsonl"), "{\"type\":\"message\",\"message\":{\"role\":\"user\"}}\n").unwrap();
    let completed = host.call(6, "onboarding_readiness", Value::Null);
    assert_eq!(completed["Ok"]["new_profile"], false, "{completed}");
    assert_eq!(completed["Ok"]["saved_permission"], "ask");
}

#[test]
fn onboarding_distinguishes_existing_conversations_from_empty_sessions() {
    let (home, cwd) = (home(), mu_testutil::tmp());
    for (profile, has_history) in [("empty", false), ("existing", true)] {
        let sessions = home.join("profiles").join(profile).join("sessions/project");
        std::fs::create_dir_all(&sessions).unwrap();
        let path = sessions.join("entry.jsonl");
        let mut file = std::fs::File::create(path).unwrap();
        writeln!(file, "{}", json!({"type":"session", "cwd": cwd.to_path_buf()})).unwrap();
        if has_history {
            writeln!(file, "{}", json!({"type":"message", "message":{"role":"user","content":"hello"}})).unwrap();
        }
        let mut h = HostProc::spawn(mu(&home, &cwd).env("MU_PROFILE", profile).args(["host", "--stdio"]));
        h.hello(true);
        let ready = h.call(1, "onboarding_readiness", Value::Null);
        assert_eq!(ready["Ok"]["new_profile"], !has_history, "{ready}");
        assert_eq!(ready["Ok"]["permission_required"], !has_history, "{ready}");
        assert_eq!(ready["Ok"]["model"]["state"], "no_model");
    }
}

#[test]
fn onboarding_requires_wire_57_and_a_controlling_connection() {
    for (wire, role, why) in [(56, "control", "requires wire 57"), (WIRE, "observe", "controlling connection")] {
        let (home, cwd) = (home(), mu_testutil::tmp());
        let mut h = HostProc::start(&home, &cwd);
        h.send(json!({"hello": {"wire": wire, "role": role, "version": "test", "host": "test", "host_only": true}}));
        assert_eq!(h.next().unwrap()["hello"]["wire"], wire);
        let ready = h.call(1, "onboarding_readiness", Value::Null);
        assert!(ready["Err"].as_str().unwrap().contains(why), "{ready}");
        assert!(!home.join("onboarding-pending").exists());
        assert!(h.call(2, "model_rows", Value::Null).get("Ok").is_some());
    }
}

#[test]
fn onboarding_can_preview_and_apply_runtime_model_settings_without_importing_logins() {
    let (home, cwd) = (home(), mu_testutil::tmp());
    let codex = home.join("codex");
    std::fs::create_dir(&codex).unwrap();
    std::fs::write(codex.join("config.toml"), "model = 'gpt-test'\nmodel_reasoning_effort = 'high'\n").unwrap();
    std::fs::write(codex.join("auth.json"), "{\"OPENAI_API_KEY\":\"external-login-fixture\"}").unwrap();
    let mut h = HostProc::spawn(mu(&home, &cwd).env("CODEX_HOME", &codex).args(["host", "--stdio"]));
    h.hello(true);
    assert_eq!(h.call(1, "import_offers", Value::Null)["Ok"], json!([]));
    let preview = h.call(2, "import_offers", json!({"include_runtimes": true}));
    let codex_preview = preview["Ok"].as_array().unwrap().iter().find(|row| row["source"] == "codex").unwrap();
    assert!(codex_preview["lines"].to_string().contains("codex/gpt-test:high"), "{preview}");
    assert!(!home.join("models.toml").exists());
    let applied = h.call(3, "import_models", json!("codex"));
    assert_eq!(applied["Ok"]["has_default"], true, "{applied}");
    assert!(!home.join("auth.json").exists());
    assert!(h.call(4, "import_models", json!("codex")).get("Err").is_some());
}

#[test]
fn a_typed_host_launch_starts_an_agent_with_the_requested_options() {
    use mu_front::host::sessions::NEW_AGENT;

    let (home, cwd) = (home(), mu_testutil::tmp());
    std::fs::write(
        home.join("auth.json"),
        r#"{"version":1,"providers":{"anthropic":{"key":"test-key","baseUrl":"http://127.0.0.1:1"}}}"#,
    )
    .unwrap();
    let mut host = HostProc::start(&home, &cwd);
    host.hello(true);
    let model = "anthropic/claude-sonnet-5-5";
    let args = json!({"local": {"model": model, "thinking": "high", "permissions": "ask"}});
    let result = host.call(1, NEW_AGENT, args);
    let id = result["Ok"]["id"].as_str().unwrap_or_else(|| panic!("launch failed: {result}"));
    assert_eq!(result["Ok"]["cwd"], json!(cwd.path().canonicalize().unwrap()));
    host.send(json!("detach"));

    let mut agent = HostProc::spawn(mu(&home, &cwd).args(["attach", "--stdio", id]));
    assert!(agent.hello(false)["hello"].is_object());
    let status = (0..32)
        .find_map(|_| agent.next()?.get("event")?.get("Event")?.get("Status").cloned())
        .expect("the agent reports its status");
    assert_eq!(status["model_id"], model);
    assert_eq!(status["thinking"], "high");
    assert_eq!(status["permissions"], "ask");
    let readiness = agent.call(2, "onboarding_readiness", Value::Null);
    assert!(mu(&home, &cwd).args(["agent", "stop", id]).output().unwrap().status.success());
    assert_eq!(readiness["Ok"]["permissions_flag"], "ask", "{readiness}");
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
    let args = UsageArgs { range: UsageRange::Hours24, refresh_limits: false, limits_only: true };
    let result = host.call(1, USAGE, serde_json::to_value(args).unwrap());
    let reply: UsageReply = serde_json::from_value(result["Ok"].clone()).unwrap();
    assert_eq!(reply.stats.totals.replies, 0);
    assert_eq!(reply.limits.unwrap().fetched_at, 123);
    assert_eq!(reply.limits_error, None);
    assert!(!reply.host.is_empty());

    assert!(!home.join("usage/stats-v2.json").exists());
    let args = UsageArgs { refresh_limits: true, limits_only: false, ..args };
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

#[test]
fn the_session_archive_searches_across_projects_and_pages_past_recent_history() {
    use mu_front::host::sessions::{ArchivePage, SESSION_ARCHIVE};
    use std::time::UNIX_EPOCH;

    let (home, cwd) = (home(), mu_testutil::tmp());
    let write = |folder: &str, id: &str, project: &str, title: &str, seconds| {
        let dir = home.join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("2026-11-30T10-00-00_{id}.jsonl"));
        let mut file = std::fs::File::create(path).unwrap();
        writeln!(file, "{}", json!({"type":"title", "title":title})).unwrap();
        writeln!(file, "{}", json!({"type":"session", "cwd":project})).unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_secs(seconds)).unwrap();
    };
    for i in 0..103 {
        write("sessions/active-project", &format!("recent-{i:03}"), "/work/active", "Recent work", 20);
    }
    write("sessions/old-project", "v1", "/work/old-project", "Database migration", 10);
    write("profiles/private/sessions/secret", "secret", "/work/old-project", "Database migration", 30);

    let mut host = HostProc::start(&home, &cwd);
    assert!(host.hello(true).get("hello").is_some());
    let mut page = |id, query, cursor: Option<String>| -> ArchivePage {
        let result = host.call(id, SESSION_ARCHIVE, json!({"query":query,"cursor":cursor}));
        serde_json::from_value(result["Ok"].clone()).unwrap_or_else(|_| panic!("{result}"))
    };
    let first = page(1, "", None);
    assert_eq!(first.rows.len(), 40);
    assert_eq!(first.rows[0].id, "recent-000");
    let second = page(2, "", first.next_cursor);
    assert_eq!(second.rows.len(), 40);
    assert_eq!(second.rows[0].id, "recent-040", "equal timestamps must not skip rows");
    let third = page(3, "", second.next_cursor);
    assert_eq!(third.rows.len(), 24);
    assert_eq!(third.rows[0].id, "recent-080");
    assert_eq!(third.rows.last().unwrap().id, "v1");
    assert!(third.next_cursor.is_none());

    let found = page(4, "DATABASE old-project v1", None);
    assert_eq!(found.rows.len(), 1);
    assert_eq!(found.rows[0], *third.rows.last().unwrap());
    assert!(found.next_cursor.is_none());
}

/// An owner record with its session in `profile_home`, live while the returned lock is held.
fn live_record(
    profile_home: &Path,
    id: &str,
    kind: &str,
    title: Option<&str>,
    socket: bool,
    extra: Value,
) -> (std::fs::File, Option<std::os::unix::net::UnixListener>) {
    let run = profile_home.join("run");
    std::fs::create_dir_all(&run).unwrap();
    let session = profile_home.join(format!("2026-11-30T10-00-00_{id}.jsonl"));
    // The 256-byte title slot every session file starts with.
    let mut slot = json!({"type":"title", "title":title.unwrap_or(""), "pad":""});
    slot["pad"] = json!(" ".repeat(255 - slot.to_string().len()));
    let lines = [
        slot,
        json!({"type":"session", "cwd":"/work"}),
        json!({"type":"message", "message":{"role":"user", "content":"first words", "timestamp":1}}),
    ];
    std::fs::write(&session, lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
    let listener = socket.then(|| std::os::unix::net::UnixListener::bind(run.join(format!("{id}.sock"))).unwrap());
    let record = run.join(format!("{id}.json"));
    let mut owner = json!({"pid":std::process::id(), "print_run":false, "started":"2026-11-30T10:00:00Z",
        "session":session, "kind":kind, "cwd":"/work"});
    owner.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    std::fs::write(&record, owner.to_string()).unwrap();
    let lock = std::fs::File::open(record).unwrap();
    lock.lock().unwrap();
    (lock, listener)
}

#[test]
fn a_mobile_resume_of_a_served_session_returns_its_holder_without_starting_an_agent() {
    let (home, cwd) = (home(), mu_testutil::tmp());
    let _records = [
        live_record(&home, "held-agent", "agent", None, true, json!({})),
        live_record(&home, "held-tui", "tui", None, true, json!({})),
    ];
    for id in ["held-agent", "held-tui"] {
        let session = home.join(format!("2026-11-30T10-00-00_{id}.jsonl"));
        let out = mu(&home, &cwd)
            .args(["agent", "--detach", "--mobile", "--owner", "ios", "--resume"])
            .arg(&session)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(serde_json::from_slice::<Value>(&out.stdout).unwrap(), json!({"id":id, "cwd":"/work"}));
    }
    assert!(!home.join("logs").exists(), "nothing was started");
}

#[test]
#[ignore = "measure agent discovery with a long, untitled conversation"]
fn listing_a_large_untitled_session() {
    let (home, cwd) = (home(), mu_testutil::tmp());
    let _record = live_record(&home, "long", "tui", None, true, json!({}));
    let path = home.join("2026-11-30T10-00-00_long.jsonl");
    let mut file = std::io::BufWriter::new(std::fs::OpenOptions::new().append(true).open(path).unwrap());
    let line = json!({"type":"message", "message":{"role":"assistant", "content":"x".repeat(4096)}}).to_string();
    for _ in 0..8192 {
        writeln!(file, "{line}").unwrap();
    }
    file.flush().unwrap();
    for _ in 0..3 {
        let start = std::time::Instant::now();
        let out = mu(&home, &cwd).args(["agent", "list", "--json", "--mobile"]).output().unwrap();
        eprintln!("agent list with 32 MiB transcript: {:?}", start.elapsed());
        assert!(out.status.success());
        assert_eq!(serde_json::from_slice::<Value>(&out.stdout).unwrap()["agents"][0]["title"], "first words");
    }
}

#[test]
fn the_mobile_agent_list_reports_session_activity_only_when_asked() {
    let (home, cwd) = (home(), mu_testutil::tmp());
    let _record = live_record(&home, "idle", "agent", None, true, json!({"started":"2026-11-30T10:00:00Z"}));
    let session = home.join("2026-11-30T10-00-00_idle.jsonl");
    let modified = 1_796_100_000;
    std::fs::File::open(session).unwrap().set_modified(std::time::UNIX_EPOCH + Duration::from_secs(modified)).unwrap();
    for watch in [false, true] {
        let mut cmd = mu(&home, &cwd);
        cmd.env("MU_MOBILE_ACTIVITY", "1").args(["agent", "list", "--json", "--mobile"]);
        if watch {
            cmd.arg("--watch-states");
        }
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let listing: Value = serde_json::from_slice(&out.stdout).unwrap();
        let row = &listing["agents"][0];
        assert_eq!(row["modified"], modified);
        if !watch {
            assert_eq!(row["started"], 1_796_032_800);
        }
    }
}

#[test]
fn an_empty_linked_pr_list_needs_no_github_login() {
    let (home, cwd) = (home(), mu_testutil::tmp());
    let mut host = HostProc::start(&home, &cwd);
    host.hello(true);
    let result = host.call(1, "github_pr_summaries", json!({"links": []}));
    assert_eq!(result["Ok"], json!([]), "{result}");
}

#[test]
fn only_the_opted_in_full_mobile_listing_includes_pr_links() {
    use mu_base::prlink::{LinkSource, parse_pr_target};

    let (home, cwd) = (home(), mu_testutil::tmp());
    let _records = [
        live_record(&home, "linked", "agent", None, true, json!({})),
        live_record(&home, "unlinked", "agent", None, true, json!({})),
    ];
    let session = home.join("2026-11-30T10-00-00_linked.jsonl");
    for number in [318, 305] {
        let pr = parse_pr_target(&format!("acme/orders#{number}")).unwrap();
        mu_session::session::prs::add_link(&session, pr.link(LinkSource::Created, "2026-11-30T10:00:00Z".into()))
            .unwrap();
    }
    let list = |opt_in: Option<&str>, watch: bool| {
        let mut cmd = mu(&home, &cwd);
        cmd.env_remove("MU_MOBILE_PRS").args(["agent", "list", "--json", "--mobile"]);
        if let Some(value) = opt_in {
            cmd.env("MU_MOBILE_PRS", value);
        }
        if watch {
            cmd.arg("--watch-states");
        }
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["agents"].as_array().unwrap().clone()
    };
    for (opt_in, watch) in [(None, false), (Some("0"), false), (Some("1"), true)] {
        let rows = list(opt_in, watch);
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|row| row.get("pr_links").is_none()), "{rows:?}");
    }
    let rows = list(Some("1"), false);
    let links = |id: &str| &rows.iter().find(|r| r["id"] == id).unwrap()["pr_links"];
    assert_eq!(
        links("linked"),
        &json!([
            {"repo":"acme/orders", "number":318, "url":"https://github.com/acme/orders/pull/318"},
            {"repo":"acme/orders", "number":305, "url":"https://github.com/acme/orders/pull/305"},
        ])
    );
    assert_eq!(links("unlinked"), &json!([]));
}

#[test]
fn the_mobile_agent_list_is_one_object_with_only_what_a_row_shows() {
    let (home, cwd) = (home(), mu_testutil::tmp());
    let at = |minute: u8| format!("2026-11-30T10:0{minute}:00Z");
    let client = json!({"host":"laptop", "since":1});
    let other = home.join("profiles/other");
    let _records = [
        live_record(&home, "idle", "agent", None, true, json!({"started":at(0), "client":client})),
        live_record(&home, "running", "tui", Some("A title"), true, json!({"started":at(1), "running":true})),
        live_record(
            &home,
            "waiting",
            "tui",
            None,
            true,
            json!({"started":at(2), "running":true, "background_only":true, "waiting":true}),
        ),
        live_record(
            &home,
            "locked",
            "agent",
            Some("Sealed"),
            true,
            json!({"started":at(3), "running":true, "waiting":true, "locked":true}),
        ),
        live_record(
            &home,
            "jobs",
            "agent",
            None,
            true,
            json!({"started":at(4), "running":true, "background_only":true}),
        ),
        live_record(&home, "deaf", "tui", None, false, json!({})),
        live_record(&home, "print", "print", None, true, json!({})),
        live_record(&other, "elsewhere", "tui", None, true, json!({})),
    ];
    // A source that ran would leave this file behind.
    let ran = home.join("source-ran");
    let config = format!("[sessions]\nsources = [[\"/bin/sh\", \"-c\", \"echo > '{}'\"]]\n", ran.display());
    std::fs::write(home.join("config.toml"), config).unwrap();
    std::fs::write(other.join("config.toml"), "[sessions]\nsources = []\n").unwrap();
    let list = |args: &[&str]| -> String {
        let out = mu(&home, &cwd).args(args).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    };
    let parsed = |args: &[&str]| serde_json::from_str::<Value>(&list(args)).unwrap();
    let row = |id: &str, kind: &str, title: Value, minute: i64, controller: &str, state: &str| {
        json!({"id":id, "kind":kind, "title":title, "cwd":"/work", "started":1_796_032_800 + 60 * minute,
            "controller":controller, "state":state})
    };

    assert_eq!(
        parsed(&["agent", "list", "--json", "--mobile"]),
        json!({"sources":false, "agents":[
            row("idle", "agent", Value::Null, 0, "laptop", "idle"),
            row("running", "tui", json!("A title"), 1, "", "running"),
            row("waiting", "tui", json!("first words"), 2, "", "waiting"),
            row("locked", "agent", json!("Sealed"), 3, "", "locked"),
            row("jobs", "agent", Value::Null, 4, "", "background"),
        ]})
    );
    assert_eq!(
        parsed(&["agent", "list", "--json", "--mobile", "--watch-states"]),
        json!({"agents":[
            {"id":"idle", "title":null, "cwd":"/work", "state":"idle"},
            {"id":"running", "title":"A title", "cwd":"/work", "state":"running"},
            {"id":"waiting", "title":"first words", "cwd":"/work", "state":"waiting"},
            {"id":"locked", "title":"Sealed", "cwd":"/work", "state":"locked"},
            {"id":"jobs", "title":null, "cwd":"/work", "state":"background"},
        ]})
    );
    assert!(!ran.exists(), "listing does not run the sources");
    assert_eq!(
        parsed(&["--profile", "other", "agent", "list", "--json", "--mobile"]),
        json!({"sources":false, "agents":[row("elsewhere", "tui", json!("first words"), 0, "", "idle")]})
    );
    let ordinary: Vec<Value> = list(&["agent", "list", "--json"])
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap()["id"].clone())
        .collect();
    assert_eq!(ordinary, [json!("idle"), json!("locked"), json!("jobs")]);
}

#[test]
fn deflate_v1_negotiates_and_compresses_host_calls() {
    use base64::Engine as _;
    use mu_base::wire::stream::{Direction, ReadFrame, WireReader, WireWriter};
    use mu_base::wire::{AgentLine, CODEC_V1, ClientLine, History, MIN_WIRE, Role, WIRE};
    use std::pin::Pin;
    use std::process::Stdio;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::{Context, Poll};
    use tokio::io::{AsyncRead, ReadBuf};

    struct CountRead<R> {
        inner: R,
        bytes: Arc<AtomicUsize>,
    }
    impl<R: AsyncRead + Unpin> AsyncRead for CountRead<R> {
        fn poll_read(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            let before = buf.filled().len();
            let p = Pin::new(&mut self.inner).poll_read(cx, buf);
            if matches!(p, Poll::Ready(Ok(()))) {
                self.bytes.fetch_add(buf.filled().len() - before, Ordering::Relaxed);
            }
            p
        }
    }

    let (home, cwd) = (home(), mu_testutil::tmp());
    let sample = cwd.path().join("wire.rs");
    let full = include_str!("../../crates/mu-base/src/wire.rs");
    let body = &full[..full.floor_char_boundary(16_000.min(full.len()))];
    std::fs::write(&sample, body).unwrap();

    let rt = mu_base::runtime::current_thread_runtime().unwrap();
    rt.block_on(async {
        let run_host = |offer_codec: Option<&str>| {
            let home_path = home.path().to_path_buf();
            let cwd_path = cwd.path().to_path_buf();
            let sample_path = sample.clone();
            let offer = offer_codec.map(str::to_owned);
            async move {
                let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_mu"))
                    .args(["host", "--stdio"])
                    .current_dir(&cwd_path)
                    .env("MU_HOME", &home_path)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn()
                    .unwrap();
                let bytes = Arc::new(AtomicUsize::new(0));
                let mut writer = WireWriter::new(child.stdin.take().unwrap());
                let mut reader = WireReader::new(
                    CountRead { inner: child.stdout.take().unwrap(), bytes: bytes.clone() },
                    4 * 1024 * 1024,
                );
                writer
                    .send_line(&ClientLine::Hello {
                        wire: WIRE,
                        min_wire: Some(MIN_WIRE),
                        version: "test".into(),
                        reconnect: false,
                        host: "test".into(),
                        client: "c".into(),
                        take: false,
                        role: Role::Control,
                        attend: false,
                        host_only: true,
                        history: History::None,
                        snapshot: false,
                        history_checkpoint: None,
                        deferred_tools: false,
                        codec: offer.clone(),
                    })
                    .await
                    .unwrap();
                let ReadFrame::Value(h) = reader.next_frame().await.unwrap() else { panic!("no host hello") };
                let Ok(AgentLine::Hello { codec, .. }) = serde_json::from_value(h) else { panic!("not hello") };
                assert_eq!(codec, offer);
                if codec.as_deref() == Some(CODEC_V1) {
                    writer.enable_deflate_v1();
                    reader.enable_deflate_v1(Direction::AgentToClient);
                }

                // Measure post-hello RPC traffic across a real read_bytes call and a JSON-heavy models listing.
                bytes.store(0, Ordering::Relaxed);
                writer
                    .send_client_line(&ClientLine::Host {
                        id: 1,
                        call: "read_bytes".into(),
                        args: json!({"path": sample_path.to_string_lossy(), "max": 65536}),
                    })
                    .await
                    .unwrap();
                let ReadFrame::Value(r) = reader.next_frame().await.unwrap() else { panic!("no reply") };
                let Ok(AgentLine::HostReply { id: 1, result: Ok(val) }) = serde_json::from_value(r) else {
                    panic!("expected ok host reply");
                };
                let b64 = val["data_b64"].as_str().unwrap();
                let decoded = base64::engine::general_purpose::STANDARD.decode(b64).unwrap();
                assert_eq!(decoded, body.as_bytes());
                let read_bytes_wire = bytes.load(Ordering::Relaxed);

                writer
                    .send_client_line(&ClientLine::Host { id: 2, call: "model_rows".into(), args: Value::Null })
                    .await
                    .unwrap();
                let ReadFrame::Value(r2) = reader.next_frame().await.unwrap() else { panic!("no model_rows reply") };
                let Ok(AgentLine::HostReply { id: 2, result: Ok(models_val) }) = serde_json::from_value(r2) else {
                    panic!("expected ok model_rows reply");
                };
                writer
                    .send_client_line(&ClientLine::Host { id: 3, call: "key_rows".into(), args: Value::Null })
                    .await
                    .unwrap();
                let ReadFrame::Value(r3) = reader.next_frame().await.unwrap() else { panic!("no key_rows reply") };
                let Ok(AgentLine::HostReply { id: 3, result: Ok(keys_val) }) = serde_json::from_value(r3) else {
                    panic!("expected ok key_rows reply");
                };
                let total_wire = bytes.load(Ordering::Relaxed);

                writer.send_client_line(&ClientLine::Detach).await.unwrap();
                let status = child.wait().await.unwrap();
                assert!(status.success());
                (read_bytes_wire, total_wire, models_val, keys_val)
            }
        };

        let (plain_read, plain_total, plain_models, plain_keys) = run_host(None).await;
        let (comp_read, comp_total, comp_models, comp_keys) = run_host(Some(CODEC_V1)).await;
        assert_eq!(comp_models, plain_models);
        assert_eq!(comp_keys, plain_keys);
        let read_red = 1.0 - (comp_read as f64 / plain_read as f64);
        assert!(
            read_red >= 0.70,
            "expected >= 70% wire reduction on single 16KB source read_bytes, got {:.1}% ({comp_read} B vs plain {plain_read} B)",
            read_red * 100.0
        );
        let total_red = 1.0 - (comp_total as f64 / plain_total as f64);
        assert!(
            total_red >= 0.70,
            "expected >= 70% combined host RPC wire reduction, got {:.1}% ({comp_total} B vs plain {plain_total} B)",
            total_red * 100.0
        );
    });
}
