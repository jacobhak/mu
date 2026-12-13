//! The reference adapter (`adapter = "local"`) passes `mu-remote check --full`: a synthetic worker is started
//! on this machine, connected to over the encrypted channel, fetched, stopped and gone.
#![allow(clippy::unwrap_used)]

mod common;

use std::path::Path;
use std::process::Command;

#[test]
fn the_local_adapter_passes_the_full_check() {
    let mu = common::mu_bin();
    let mr = Path::new(env!("CARGO_BIN_EXE_mu-remote"));
    let home = common::tmp();
    let config = home.join("config.toml");
    std::fs::write(&config, "[remote.here]\nadapter = \"local\"\ntrusted = true\n").unwrap();
    let path = std::env::join_paths(
        [mr.parent().unwrap(), mu.parent().unwrap()]
            .into_iter()
            .map(Path::to_path_buf)
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())),
    )
    .unwrap();
    let run = |args: &[&str]| {
        Command::new(mr)
            .args(args)
            .env("PATH", &path)
            .env("MU_REMOTE_HOME", home.join("state"))
            .env("MU_REMOTE_CONFIG", &config)
            .env("MU_REMOTE_MU", &mu)
            .env("MU_HOME", home.join("mu"))
            .env("MU_TEST_HOME", home.join("mu"))
            .env("HOME", &home)
            .env_remove("MU_PROFILE")
            .env_remove("OMP_PROFILE")
            .output()
            .unwrap()
    };
    let o = run(&["install-adapter", "local"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let o = run(&["check", "here", "--full"]);
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(o.status.success(), "{out}{}", String::from_utf8_lossy(&o.stderr));
    for step in [
        "version: ok",
        "list: ok",
        "worker start: ok",
        "worker connect: ok",
        "worker fetch: ok",
        "worker stop: ok",
        "worker gone: ok",
    ] {
        assert!(out.contains(step), "{step} is missing from:\n{out}");
    }
    assert!(out.contains("files: skipped"), "{out}");
}

#[test]
fn a_session_moves_to_a_named_remote_and_back() {
    use serde_json::Value;
    use std::{fs, os::unix::fs::PermissionsExt};

    let api = common::serve(vec![common::sse(common::ANSWER)]);
    let here = common::home_with_key(&api);
    let there = common::home_with_key(&api);
    let repo = common::repo();
    let mu = common::mu_bin();
    let mr = env!("CARGO_BIN_EXE_mu-remote");
    let config = here.join("remote.toml");
    fs::write(&config, "[remote.devbox]\nadapter = 'local'\ntrusted = true\n").unwrap();
    fs::write(here.join("config.toml"), format!("[sessions]\nsources = [[{mr:?}, 'rows']]\n")).unwrap();

    // The local adapter shares the caller's environment; isolate its mu processes in the other home.
    let remote_mu = there.join("remote-mu");
    fs::write(
        &remote_mu,
        "#!/bin/sh\nexport HOME=\"$TEST_REMOTE_HOME\" MU_HOME=\"$TEST_REMOTE_HOME\" MU_TEST_HOME=\"$TEST_REMOTE_HOME\"\nexec \"$TEST_REMOTE_MU\" \"$@\"\n",
    )
    .unwrap();
    fs::set_permissions(&remote_mu, fs::Permissions::from_mode(0o700)).unwrap();
    let path = std::env::join_paths(
        std::iter::once(Path::new(mr).parent().unwrap().to_path_buf())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())),
    )
    .unwrap();
    let run = |cmd: &mut Command, args: &[&str]| {
        let out = cmd
            .args(args)
            .env("PATH", &path)
            .env("MU_BIN", &mu)
            .env("MU_REMOTE_HOME", here.join("state"))
            .env("MU_REMOTE_CONFIG", &config)
            .env("MU_REMOTE_MU", &remote_mu)
            .env("TEST_REMOTE_HOME", &*there)
            .env("TEST_REMOTE_MU", &mu)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        out
    };
    let remote_command = || {
        let mut cmd = Command::new(mr);
        cmd.env("HOME", &*here).env_remove("MU_PROFILE").env_remove("OMP_PROFILE");
        cmd
    };
    run(&mut remote_command(), &["install-adapter", "local"]);

    fs::write(repo.join("a.txt"), "staged\n").unwrap();
    common::sh(&repo, &["add", "a.txt"]);
    fs::write(repo.join("b.txt"), "unstaged\n").unwrap();
    fs::write(repo.join("draft"), "untracked\n").unwrap();
    let head = common::sh(&repo, &["rev-parse", "HEAD"]);
    let status = common::sh(&repo, &["status", "--porcelain"]);
    let local_command = || common::mu(&here, &repo);
    let seed =
        run(&mut local_command(), &["-p", "round-trip prompt", "--model", common::MODEL, "--permissions", "yolo"]);
    let stderr = String::from_utf8(seed.stderr).unwrap();
    let source = Path::new(stderr.lines().find_map(|line| line.strip_prefix("session: ")).expect(&stderr));
    let name = source.file_name().unwrap();
    let id = source.file_stem().unwrap().to_str().unwrap().rsplit_once('_').unwrap().1;
    let check_transcript = |path: &Path| {
        let text = fs::read_to_string(path).unwrap();
        assert!(text.contains("round-trip prompt") && text.contains("hello from the fake"), "{}", path.display());
    };
    let check_checkout = |cwd: &Path, home: &Path| {
        assert!(cwd.starts_with(home.join("workspaces")), "agent started outside the transferred checkout: {cwd:?}");
        assert_eq!(common::sh(cwd, &["rev-parse", "HEAD"]), head);
        assert_eq!(common::sh(cwd, &["status", "--porcelain"]), status);
        assert_eq!(common::sh(cwd, &["show", ":a.txt"]), "staged\n");
        assert_eq!(fs::read_to_string(cwd.join("b.txt")).unwrap(), "unstaged\n");
        assert_eq!(fs::read_to_string(cwd.join("draft")).unwrap(), "untracked\n");
    };
    let check_archive = |home: &Path| {
        let entries: Vec<_> = fs::read_dir(home.join("archived-sessions")).unwrap().collect();
        assert_eq!(entries.len(), 1);
        check_transcript(&entries.into_iter().next().unwrap().unwrap().path().join(name));
    };

    let out = run(&mut local_command(), &["move", id, "devbox", "--json"]);
    let remote: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(remote["host"], "devbox");
    assert_eq!(Path::new(remote["live"]["path"].as_str().unwrap()).file_stem().unwrap(), id);
    assert!(!source.exists());
    check_archive(&here);
    // The start reply provides the attach command; the adapter's live listing supplies the actual cwd.
    let listed = run(&mut remote_command(), &["agents", "devbox", "--json"]);
    let listed = String::from_utf8(listed.stdout).unwrap();
    let agent = listed
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|row| row["id"] == id && row["remote"] == "devbox" && row["stale"] == false)
        .expect(&listed);
    let remote_cwd = Path::new(agent["cwd"].as_str().unwrap());
    run(&mut remote_command(), &["stop", "devbox", id]);

    let out = run(&mut local_command(), &["move", id, "local", "--from", "devbox", "--json"]);
    let local: Value = serde_json::from_slice(&out.stdout).unwrap();
    let returned = Path::new(local["live"]["path"].as_str().unwrap());
    assert_eq!(returned.file_name().unwrap(), name);
    assert!(returned.starts_with(here.join("sessions")));
    check_transcript(returned);
    check_archive(&there);
    check_checkout(Path::new(local["live"]["cwd"].as_str().unwrap()), &here);
    assert_eq!(common::sh(&repo, &["status", "--porcelain"]), status);
    run(&mut local_command(), &["agent", "stop", id]);
    check_checkout(remote_cwd, &there);
}

#[tokio::test]
async fn rows_opens_profile_usage_without_an_agent_and_refuses_a_changed_key() {
    use serde_json::{Value, json};
    use std::process::Stdio;
    use std::time::Duration;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let home = common::tmp();
    let config = home.join("remote.toml");
    let state = home.join("state");
    std::fs::write(&config, "[remote.here]\nadapter = 'local'\ntrusted = true\n[remote.other]\nadapter = 'local'\n")
        .unwrap();
    let mr = Path::new(env!("CARGO_BIN_EXE_mu-remote"));
    let path = std::env::join_paths(
        std::iter::once(mr.parent().unwrap().to_path_buf())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())),
    )
    .unwrap();
    let mu = common::mu_bin();
    let command = |exe: &Path| {
        let mut cmd = Command::new(exe);
        cmd.current_dir(&*home)
            .env("PATH", &path)
            .env("HOME", &*home)
            .env("MU_HOME", home.join("mu"))
            .env("MU_TEST_HOME", home.join("mu"))
            .env("MU_PROFILE", "usage-test")
            .env("MU_REMOTE_HOME", &state)
            .env("MU_REMOTE_CONFIG", &config)
            .env("MU_REMOTE_MU", &mu)
            .env("MU_SOURCES_CONTRACT", "2");
        cmd
    };
    let installed = command(mr).args(["install-adapter", "local"]).output().unwrap();
    assert!(installed.status.success(), "{}", String::from_utf8_lossy(&installed.stderr));
    let rows = command(mr).arg("rows").output().unwrap();
    assert!(rows.status.success(), "{}", String::from_utf8_lossy(&rows.stderr));
    let rows: Vec<Value> =
        String::from_utf8(rows.stdout).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    assert_eq!(rows.len(), 1, "no agents or untrusted remotes: {rows:?}");
    assert_eq!(rows[0]["remote"], "here");
    assert_eq!(rows[0]["host"], json!([mr, "host", "here"]));
    let rejected = command(mr).args(["host", "other"]).output().unwrap();
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("not trusted to run a main agent"));

    let argv: Vec<String> = serde_json::from_value(rows[0]["host"].clone()).unwrap();
    let open = || {
        let mut cmd = tokio::process::Command::from(command(Path::new(&argv[0])));
        cmd.args(&argv[1..]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        cmd
    };
    tokio::time::timeout(Duration::from_secs(30), async {
        let mut child = open().spawn().unwrap();
        let mut tx = child.stdin.take().unwrap();
        let mut rx = BufReader::new(child.stdout.take().unwrap()).lines();
        tx.write_all(b"{\"hello\":{\"wire\":32,\"version\":\"test\",\"host_only\":true}}\n").await.unwrap();
        let hello: Value = serde_json::from_str(&rx.next_line().await.unwrap().expect("host hello")).unwrap();
        assert_eq!(hello["hello"]["wire"], 32, "{hello}");
        assert_eq!(hello["hello"]["host"]["profile"], "usage-test");
        let request = json!({"host":{"id":1,"call":"usage","args":{"range":"24h","refresh_limits":false}}});
        tx.write_all(format!("{request}\n").as_bytes()).await.unwrap();
        loop {
            let line = rx.next_line().await.unwrap().expect("usage reply");
            let reply: Value = serde_json::from_str(&line).unwrap();
            if reply["hostReply"]["id"] == 1 {
                assert!(reply["hostReply"]["result"]["Ok"]["stats"].is_object(), "{reply}");
                break;
            }
        }
        drop(tx);
        let out = child.wait_with_output().await.unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));

        std::fs::remove_file(state.join("keys/bridge.key")).unwrap();
        let mut changed = open().spawn().unwrap();
        let stdin = changed.stdin.take();
        let out = changed.wait_with_output().await.unwrap();
        drop(stdin);
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("the key of profile host on remote here is not the one pinned"), "{err}");
    })
    .await
    .expect("host exchange timed out");
}

#[test]
fn the_local_adapter_stops_cancels_and_messages_an_agent() {
    let mr = Path::new(env!("CARGO_BIN_EXE_mu-remote"));
    let mu = common::mu_bin();
    let home = common::home_with_key(&common::serve(vec![common::sse(common::ANSWER)]));
    let cwd = common::tmp();
    let config = home.join("remote.toml");
    std::fs::write(&config, "[remote.here]\nadapter = \"local\"\ntrusted = true\n").unwrap();
    let path = std::env::join_paths(
        [mr.parent().unwrap(), mu.parent().unwrap()]
            .into_iter()
            .map(Path::to_path_buf)
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())),
    )
    .unwrap();
    let run = |args: &[&str]| {
        Command::new(mr)
            .args(args)
            .env("PATH", &path)
            .env("MU_REMOTE_HOME", home.join("state"))
            .env("MU_REMOTE_CONFIG", &config)
            .env("MU_REMOTE_MU", &mu)
            .env("MU_HOME", &home)
            .env("MU_TEST_HOME", &home)
            .env("HOME", &home)
            .env_remove("MU_PROFILE")
            .env_remove("OMP_PROFILE")
            .output()
            .unwrap()
    };
    let ok = |args: &[&str]| {
        let o = run(args);
        assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    ok(&["install-adapter", "local"]);

    let o = common::mu(&home, &cwd)
        .args(["agent", "--detach", "--model", common::MODEL, "--permissions", "yolo"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let started: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let id = started["id"].as_str().unwrap().to_string();
    let _kill = common::pid_of(&home, &id);

    let listed = |id: &str| {
        ok(&["agents", "here", "--json"])
            .lines()
            .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
            .any(|v| v["id"] == id && v["remote"] == "here")
    };
    assert!(listed(&id), "the agent is not listed");
    let out = ok(&["notify", "here", &id, "hello"]);
    assert!(out.contains("message to"), "{out}");
    ok(&["cancel", "here", &id]);
    let out = ok(&["stop", "here", &id]);
    assert!(out.contains("stopped"), "{out}");
    assert!(!listed(&id), "the agent is still listed after stop");

    // `mu-remote new here --resume <id>` restarts the stopped agent on the same session id.
    let resumed_line = ok(&["new", "here", "--resume", &id]);
    let resumed: serde_json::Value = serde_json::from_str(resumed_line.trim()).unwrap();
    assert_eq!(resumed["id"], id, "resumed row keeps the session id: {resumed}");
    assert_eq!(resumed["host"], "here");
    assert!(listed(&id), "the resumed agent is listed again");

    // Calling `new --resume <id>` while the agent is already live returns it without starting a duplicate.
    let again_line = ok(&["new", "here", "--resume", &id]);
    let again: serde_json::Value = serde_json::from_str(again_line.trim()).unwrap();
    assert_eq!(again["id"], id);
    let count = ok(&["agents", "here", "--json"]).lines().filter(|l| !l.trim().is_empty()).count();
    assert_eq!(count, 1, "still only one live agent");

    ok(&["stop", "here", &id]);
    assert!(!listed(&id), "the resumed agent stops cleanly");
}

#[test]
fn dropping_a_test_home_kills_detached_agents_and_removes_the_dir() {
    let home = common::home_with_key(&common::serve(vec![common::sse(common::ANSWER)]));
    let cwd = common::tmp();
    let o = common::mu(&home, &cwd)
        .args(["agent", "--detach", "--model", common::MODEL, "--permissions", "yolo"])
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let started: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let id = started["id"].as_str().unwrap().to_string();
    let rec: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(home.join("run").join(format!("{id}.json"))).unwrap()).unwrap();
    let pid = rec["pid"].as_i64().unwrap() as i32;
    assert!(common::pid_running(pid), "detached agent {pid} should be running");

    // Dropping the test home without any manual Pid guard must reap the detached agent and remove the dir.
    let home_path = home.to_path_buf();
    drop(home);
    assert!(!common::pid_running(pid), "detached agent {pid} survived test home drop");
    assert!(!home_path.exists(), "test home {} was not removed", home_path.display());
}
