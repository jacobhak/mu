//! Drives `mu remote` with a private profile and a controllable SSH command.
#![allow(clippy::unwrap_used)]

use mu_testutil as common;

use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(8);

struct World {
    root: common::TempDir,
    config: PathBuf,
    ssh: PathBuf,
}

impl World {
    fn new() -> Self {
        let root = common::tmp();
        let profile = root.join("profiles/desktop");
        fs::create_dir_all(&profile).unwrap();
        Self { config: profile.join("config.toml"), ssh: root.join("ssh"), root }
    }

    fn configure(&self, config: &str) {
        let next = self.root.join("next.toml");
        fs::write(&next, config).unwrap();
        fs::rename(next, &self.config).unwrap();
    }

    fn mu(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mu"));
        cmd.current_dir(self.root.path())
            .env("HOME", self.root.path())
            .env("XDG_RUNTIME_DIR", self.root.path())
            .env("MU_HOME", self.root.path())
            .env("MU_TEST_HOME", self.root.path())
            .env("MU_PROFILE", "desktop")
            .env("TEST_DIR", self.root.path())
            .env("MU_SSH_PROGRAM", &self.ssh)
            .env("MU_SOURCES_CONTRACT", "2")
            .env_remove("MU_SOURCES_WATCH")
            .kill_on_drop(true);
        cmd
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = self.mu();
        cmd.arg("remote").args(args);
        cmd
    }

    fn watch(&self, args: &[&str]) -> Rows {
        Rows::spawn(self.command(args))
    }
}

struct Rows {
    child: Child,
    from: Lines<BufReader<ChildStdout>>,
    to: Option<ChildStdin>,
}

impl Rows {
    fn spawn(mut cmd: Command) -> Self {
        let mut child = cmd.env("MU_SOURCES_WATCH", "1").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let from = BufReader::new(child.stdout.take().unwrap()).lines();
        let to = child.stdin.take();
        Self { child, from, to }
    }

    async fn refresh(&mut self) {
        self.to.as_mut().unwrap().write_all(b"refresh\n").await.unwrap();
    }

    async fn next(&mut self) -> Value {
        let line = timeout(WAIT, self.from.next_line()).await.expect("rows did not respond").unwrap().unwrap();
        let v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["watch"], 1, "{line}");
        v
    }

    async fn refreshed(&mut self) {
        assert_eq!(self.next().await, json!({"watch": 1, "refresh": true}));
    }

    async fn close(mut self) {
        self.to.take();
        assert!(timeout(WAIT, self.child.wait()).await.expect("rows did not exit after EOF").unwrap().success());
        assert!(self.from.next_line().await.unwrap().is_none());
    }
}

fn assert_gone(path: &Path) {
    let pid: libc::pid_t = fs::read_to_string(path).unwrap().trim().parse().unwrap();
    // SAFETY: signal zero checks whether the subprocess still exists, without sending a signal.
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1, "discovery subprocess {pid} still exists");
    assert_eq!(std::io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
}

#[tokio::test]
async fn ssh_watches_share_profile_transport_and_reconcile_independently_until_revoked_or_closed() {
    let world = World::new();
    world.configure("[remote.fast]\nhost='fast'\n[remote.slow]\nhost='slow'\n");
    common::write_executable(
        &world.ssh,
        r#"#!/bin/sh
set -eu
printf '%s\n' "$*" >> "$TEST_DIR/calls"
case "$*" in *'ControlMaster=auto'*'ControlPersist=10m'*) ;; *) exit 99;; esac
for last in "$@"; do :; done
[ "$last" = "export MU_PROFILE='desktop'; mu agent list --json --watch --remote" ] || exit 99
while [ "$#" -gt 2 ]; do shift; done
name=$1
printf '%s\n' "$$" > "$TEST_DIR/$name.pid"
printf '{"reset":true,"upsert":[{"id":"%s","stale":true},{"id":"stable"}],"removed":[]}\n' "$name"
while read -r line; do
  [ "$line" = 'refresh' ] || exit 99
  if [ "$name" = 'fast' ]; then
    printf '%s\n' '{"reset":false,"upsert":[{"id":"fast","running":true}],"removed":["stable"]}'
    printf '%s\n' '{"reset":false,"upsert":[],"removed":[],"refresh":true}'
  fi
done
"#,
    );
    let mut rows = world.watch(&["rows"]);
    let first = rows.next().await;
    let second = rows.next().await;
    assert_ne!(first["remote"], second["remote"]);
    for initial in [first, second] {
        assert_eq!(initial["reset"], true);
        assert!(initial.get("refresh").is_none());
        assert_eq!(initial["target"]["list_complete"], true);
        assert_eq!(initial["target"]["stale_agents"], 1);
        assert_eq!(initial["target"]["host"][1], "remote");
        assert_eq!(initial["target"]["host"][2], "host");
        assert_eq!(initial["upsert"].as_array().unwrap().len(), 2);
    }
    rows.refresh().await;
    let delta = rows.next().await;
    assert_eq!(delta["remote"], "fast", "slow doesn't answer refreshes");
    assert_eq!(delta["reset"], false);
    assert_eq!(delta["upsert"].as_array().unwrap().len(), 1);
    assert_eq!(delta["upsert"][0]["id"], "fast");
    assert_eq!(delta["upsert"][0]["running"], true);
    assert_eq!(delta["removed"], json!(["stable"]));
    assert_eq!(delta["target"]["stale_agents"], 0);
    assert!(delta.get("refresh").is_none());
    let ack = rows.next().await;
    assert_eq!(ack["remote"], "fast");
    assert_eq!(ack["refresh"], true);
    assert_eq!(ack["upsert"], json!([]));

    world.configure("[remote.fast]\nhost='fast'\n");
    let revoked = rows.next().await;
    assert_eq!(
        revoked,
        json!({"watch": 1, "remote": "slow", "reset": true, "upsert": [], "removed": [],
        "target": {"remote": "slow", "list_failed": true}})
    );
    assert_gone(&world.root.join("slow.pid"));
    rows.refreshed().await;
    rows.close().await;
    assert_gone(&world.root.join("fast.pid"));
    let calls = fs::read_to_string(world.root.join("calls")).unwrap();
    assert_eq!(calls.lines().count(), 2, "discover and refresh share one SSH process per trusted remote: {calls}");
}

#[tokio::test]
async fn a_broken_profile_override_withdraws_its_remote_without_dialing_the_shared_alias() {
    let world = World::new();
    fs::write(world.root.join("config.toml"), "[remote.box]\nhost='shared'\n").unwrap();
    world.configure("[remote.box]\nhost='profile'\n");
    common::write_executable(
        &world.ssh,
        r#"#!/bin/sh
set -eu
while [ "$#" -gt 2 ]; do shift; done
printf '%s\n' "$1" >> "$TEST_DIR/calls"
printf '{"reset":true,"upsert":[{"id":"%s"}],"removed":[]}\n' "$1"
while read -r line; do
  [ "$line" = 'refresh' ] || exit 99
  printf '%s\n' '{"reset":false,"upsert":[],"removed":[],"refresh":true}'
done
"#,
    );
    let mut rows = world.watch(&["rows"]);
    assert_eq!(rows.next().await["upsert"][0]["id"], "profile");

    world.configure("[remote.box]\nhost='profile\n");
    assert_eq!(
        rows.next().await,
        json!({"watch": 1, "remote": "box", "reset": true, "upsert": [], "removed": [],
            "target": {"remote": "box", "list_failed": true}})
    );
    rows.refresh().await;
    rows.refreshed().await;
    rows.close().await;
    assert_eq!(fs::read_to_string(world.root.join("calls")).unwrap(), "profile\n");
}

#[tokio::test]
async fn a_failed_watch_completes_the_refresh_without_evidence_of_removal() {
    let world = World::new();
    world.configure("[remote.fast]\nhost='fast'\n");
    common::write_executable(
        &world.ssh,
        r#"#!/bin/sh
printf '%s\n' '{"reset":true,"upsert":[{"id":"live"}],"removed":[]}'
read -r request
[ "$request" = refresh ] && exit 255
"#,
    );
    let mut rows = world.watch(&["rows"]);
    assert_eq!(rows.next().await["upsert"][0]["id"], "live");
    rows.refresh().await;
    assert_eq!(
        rows.next().await,
        json!({"watch": 1, "remote": "fast", "reset": false, "upsert": [], "removed": [], "refresh": true,
            "target": {"remote": "fast", "list_failed": true}})
    );
    rows.refreshed().await;
    rows.close().await;
}

#[tokio::test]
async fn file_helpers_copy_bytes_without_overwriting_an_existing_upload() {
    let world = World::new();
    world.configure("[remote.box]\nhost='alias'\n");
    common::write_executable(&world.ssh, "#!/bin/sh\nfor last do :; done\nexec sh -c \"$last\"\n");
    let path = world.root.join("a folder/it's here");
    let helper = |verb: &str| world.command(&["helper", "box", "abc", verb, path.to_str().unwrap()]);
    let mut child = helper("write").stdin(Stdio::piped()).spawn().unwrap();
    let bytes = b"\x00\xff\n";
    child.stdin.take().unwrap().write_all(bytes).await.unwrap();
    assert!(child.wait().await.unwrap().success());
    assert!(!helper("write").output().await.unwrap().status.success());
    let read = helper("read").output().await.unwrap();
    assert!(read.status.success());
    assert_eq!(read.stdout, bytes);
}

#[tokio::test]
async fn updating_one_host_restarts_only_its_stale_agents() {
    let world = World::new();
    world.configure("[remote.box]\nhost='alias'\n[remote.other]\nhost='other'\n");
    common::write_executable(
        &world.ssh,
        r#"#!/bin/sh
set -eu
while [ "$#" -gt 2 ]; do shift; done
[ "$1" = alias ] || exit 99
case "$2" in
  *'mu update --check --json')
    if [ -f updated ]; then echo '{"version":"2"}'; else echo '{"version":"1"}'; fi ;;
  *'mu update') touch updated ;;
  *'mu agent restart '*"'--stale'"*' --json') echo '{"id":"a","status":"restarted"}' ;;
  *) exit 99 ;;
esac
"#,
    );
    let output = world.command(&["update", "box", "--json"]).output().await.unwrap();
    assert!(output.status.success(), "{output:?}");
    let result: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["remote"], "box");
    assert_eq!(result["from"], "1");
    assert_eq!(result["to"], "2");
    assert_eq!(result["restart"]["restarted"], 1);
}

#[tokio::test]
async fn a_broken_profile_override_prevents_connecting() {
    let world = World::new();
    fs::write(world.root.join("config.toml"), "[remote.box]\nhost='shared'\n").unwrap();
    world.configure("[remote.box]\nhost='profile\n");
    common::write_executable(&world.ssh, "#!/bin/sh\ntouch \"$TEST_DIR/called\"\n");

    let output = world.command(&["connect", "box", "abc"]).output().await.unwrap();
    assert!(!world.root.join("called").exists(), "SSH was invoked: {output:?}");
    assert!(!output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("unknown remote `box`"), "{output:?}");
}

#[tokio::test]
async fn mobile_discovery_does_not_advertise_configured_remotes() {
    let world = World::new();
    world.configure("[remote.box]\nhost='shared'\n");
    let output = world.mu().args(["agent", "list", "--json", "--mobile"]).output().await.unwrap();
    assert!(output.status.success(), "{output:?}");
    let listing: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(listing["sources"], false);
}

#[tokio::test]
async fn unknown_hosts_and_ssh_options_are_not_executed() {
    let world = World::new();
    common::write_executable(&world.ssh, "#!/bin/sh\ntouch \"$TEST_DIR/called\"\n");
    for config in
        ["", "[remote.hidden]\nhost='-oProxyCommand=false'\n", "[remote.hidden]\nhost='hidden'\ntrusted=false\n"]
    {
        world.configure(config);
        let output = world.command(&["connect", "hidden", "abc"]).output().await.unwrap();
        assert!(!output.status.success());
        assert!(!world.root.join("called").exists());
    }
}
