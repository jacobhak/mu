//! Drives the real streaming `mu-remote rows` command with controllable adapter subprocesses.
#![allow(clippy::unwrap_used)]

use super::common;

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
        Self { config: root.join("remote.toml"), ssh: root.join("ssh"), root }
    }

    fn configure(&self, config: &str) {
        let next = self.root.join("next.toml");
        fs::write(&next, config).unwrap();
        fs::rename(next, &self.config).unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mu-remote"));
        cmd.args(args)
            .env("HOME", self.root.path())
            .env("XDG_RUNTIME_DIR", self.root.path())
            .env("MU_REMOTE_HOME", self.root.join("remote"))
            .env("MU_REMOTE_CONFIG", &self.config)
            .env("MU_PROFILE", "desktop")
            .env("TEST_DIR", self.root.path())
            .env("MU_SSH_PROGRAM", &self.ssh)
            .env("MU_SOURCES_CONTRACT", "2")
            .env_remove("MU_SOURCES_WATCH")
            .kill_on_drop(true);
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

fn ssh_remotes(slow_trusted: bool) -> String {
    format!(
        "[remote.fast]\nadapter='ssh'\nhost='fast'\ntrusted=true\n\
        [remote.slow]\nadapter='ssh'\nhost='slow'\ntrusted={slow_trusted}\n\
        [remote.hidden]\nadapter='ssh'\nhost='hidden'\ntrusted=false\n"
    )
}

#[tokio::test]
async fn ssh_watches_share_profile_transport_and_reconcile_independently_until_revoked_or_closed() {
    let world = World::new();
    world.configure(&ssh_remotes(true));
    common::write_executable(
        &world.ssh,
        r#"#!/bin/sh
set -eu
printf '%s\n' "$*" >> "$TEST_DIR/calls"
case "$*" in *'ControlMaster=auto'*'ControlPersist=10m'*) ;; *) exit 99;; esac
for last in "$@"; do :; done
[ "$last" = "export MU_PROFILE='desktop'; mu agent list --json --watch --remote" ] || exit 99
name=$MU_REMOTE_NAME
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
        assert_eq!(initial["target"]["host"][1], "host");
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

    world.configure(&ssh_remotes(false));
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
async fn a_failed_watch_completes_the_refresh_without_evidence_of_removal() {
    let world = World::new();
    world.configure("[remote.fast]\nadapter='ssh'\nhost='fast'\ntrusted=true\n");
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
async fn an_old_ssh_agent_falls_back_to_diff_polling_and_failure_is_not_removal() {
    let world = World::new();
    world.configure("[remote.old]\nadapter='ssh'\nhost='old'\ntrusted=true\n");
    common::write_executable(
        &world.ssh,
        r#"#!/bin/sh
for last in "$@"; do :; done
printf '%s\n' "$last" >> "$TEST_DIR/calls"
case "$last" in
  *' list --json --watch --remote') exit 2 ;;
  *' list --json') exec cat "$TEST_DIR/listing" ;;
  *) exit 99 ;;
esac
"#,
    );
    let listing = world.root.join("listing");
    fs::write(&listing, "{\"id\":\"a\",\"stale\":true}\n{\"id\":\"stable\"}\n{\"id\":\"w\",\"kind\":\"worker\"}\n")
        .unwrap();
    let mut rows = world.watch(&["rows", "old"]);
    let initial = rows.next().await;
    assert_eq!(initial["reset"], true);
    assert_eq!(initial["upsert"].as_array().unwrap().len(), 2);
    assert_eq!(initial["target"]["stale_agents"], 1);

    fs::remove_file(&listing).unwrap();
    let lost = rows.next().await; // The bounded fallback also reconciles without a request.
    assert_eq!(
        lost,
        json!({"watch": 1, "remote": "old", "reset": false, "upsert": [], "removed": [],
        "target": {"remote": "old", "list_failed": true}})
    );

    let restored = world.root.join("list-restored");
    fs::write(&restored, "{\"id\":\"b\"}\n{\"id\":\"stable\"}\n").unwrap();
    fs::rename(restored, &listing).unwrap();
    rows.refresh().await;
    let found = rows.next().await;
    assert_eq!(found["reset"], false);
    assert_eq!(found["removed"], json!(["a"]));
    assert_eq!(found["upsert"].as_array().unwrap().len(), 1);
    assert_eq!(found["upsert"][0]["id"], "b");
    assert_eq!(found["target"]["stale_agents"], 0);
    assert_eq!(found["target"]["list_complete"], true);
    assert_eq!(found["refresh"], true);
    rows.refreshed().await;
    rows.refresh().await;
    let unchanged = rows.next().await;
    assert_eq!(unchanged["upsert"], json!([]));
    assert_eq!(unchanged["removed"], json!([]));
    assert_eq!(unchanged["refresh"], true);
    rows.refreshed().await;
    fs::remove_file(listing).unwrap();
    rows.refresh().await;
    let failed = rows.next().await;
    assert_eq!(failed["refresh"], true);
    assert_eq!(failed["target"]["list_failed"], true);
    assert_eq!(failed["removed"], json!([]));
    rows.refreshed().await;
    rows.close().await;
    let calls = fs::read_to_string(world.root.join("calls")).unwrap();
    assert_eq!(calls.lines().filter(|line| line.ends_with("--watch --remote")).count(), 1, "{calls}");
}

#[tokio::test]
async fn custom_adapters_keep_their_one_shot_list_contract_in_watch_mode() {
    let world = World::new();
    let adapter = world.root.join("adapter");
    world.configure(&format!("[remote.custom]\nadapter={adapter:?}\ntrusted=true\n"));
    common::write_executable(
        &adapter,
        r#"#!/bin/sh
[ "$*" = 'list' ] || exit 99
[ -z "${MU_SOURCES_WATCH:-}" ] || exit 99
if read -r line; then exit 99; fi
printf '%s\n' '{"id":"a"}'
"#,
    );
    let mut rows = world.watch(&["rows"]);
    let first = rows.next().await;
    assert_eq!(first["target"]["list_complete"], true);
    assert!(first["target"].get("host").is_none());
    assert_eq!(first["upsert"][0]["id"], "a");
    rows.refresh().await;
    let second = rows.next().await;
    assert_eq!(second["upsert"], json!([]));
    assert_eq!(second["removed"], json!([]));
    assert_eq!(second["refresh"], true);
    rows.refreshed().await;
    rows.close().await;
}

#[tokio::test]
async fn an_empty_watch_waits_for_configuration_without_contacting_untrusted_remotes() {
    let world = World::new();
    world.configure("[remote.hidden]\nadapter='ssh'\nhost='hidden'\ntrusted=false\n");
    common::write_executable(&world.ssh, "#!/bin/sh\ntouch \"$TEST_DIR/called\"\n");
    let mut rows = world.watch(&["rows", "hidden"]);
    assert_eq!(rows.next().await, json!({"watch":1, "empty":true}));
    rows.refresh().await;
    rows.refreshed().await;
    assert!(!world.root.join("called").exists());
    world.configure("[remote.hidden]\nadapter='ssh'\nhost='hidden'\ntrusted=true\n");
    let listing = rows.next().await;
    assert_eq!(listing["remote"], "hidden");
    assert!(world.root.join("called").exists());
    rows.close().await;
}

#[tokio::test]
async fn the_reference_adapter_execs_mu_watch_and_only_the_opt_in_uses_it() {
    let world = World::new();
    world.configure("[remote.local]\nadapter='local'\ntrusted=true\n");
    let mu = world.root.join("mu");
    common::write_executable(
        &mu,
        r#"#!/bin/sh
case "$*" in
  'agent list --json') printf '%s\n' '{"id":"one-shot"}' ;;
  'agent list --json --watch --remote')
    printf '%s\n' '{"reset":true,"upsert":[{"id":"live"}],"removed":[]}'
    while read -r line; do
      [ "$line" = 'refresh' ] || exit 1
      printf '%s\n' '{"reset":false,"upsert":[],"removed":[],"refresh":true}'
    done ;;
  *) exit 1 ;;
esac
"#,
    );
    assert!(world.command(&["install-adapter", "local"]).status().await.unwrap().success());
    let listing = world.command(&["rows"]).env("MU_REMOTE_MU", &mu).output().await.unwrap();
    assert!(listing.status.success());
    let list = String::from_utf8(listing.stdout).unwrap();
    assert_eq!(list.lines().count(), 2, "{list}");
    assert_eq!(serde_json::from_str::<Value>(list.lines().nth(1).unwrap()).unwrap()["id"], "one-shot");

    let mut cmd = world.command(&["rows"]);
    cmd.env("MU_REMOTE_MU", &mu);
    let mut rows = Rows::spawn(cmd);
    assert_eq!(rows.next().await["upsert"][0]["id"], "live");
    rows.refresh().await;
    let reply = rows.next().await;
    assert_eq!(reply["upsert"], json!([]));
    assert_eq!(reply["refresh"], true);
    rows.refreshed().await;
    rows.close().await;
}
