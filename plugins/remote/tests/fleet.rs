//! `mu-remote status`, `update` and `restart` through the reference adapter, against a fake `mu` that logs its
//! arguments and keeps its "installed version" in a file.
#![allow(clippy::unwrap_used)]

mod common;

use serde_json::Value;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const FAKE_MU: &str = r#"#!/bin/sh
echo "$*" >> "$FAKE_DIR/log"
ver=$(cat "$FAKE_DIR/version" 2> /dev/null || echo 1.0.0)
case "$1 $2 $3" in
  "update --check --json")
    echo "{\"version\":\"$ver\",\"sha\":\"s$ver\",\"wire\":27,\"min_wire\":26,\"update\":{\"status\":\"up_to_date\",\"tag\":\"t\"},\"upstream\":{\"omp\":{\"installed\":true,\"stale\":true}},\"gateway\":null}" ;;
  "agent list --json")
    echo '{"id":"a1","cwd":"/w","version":"1.0.0","stale":true}'
    echo '{"id":"a2","cwd":"/w","version":"1.0.0","stale":true,"waiting":true}'
    echo "{\"id\":\"a3\",\"cwd\":\"/w\",\"version\":\"$ver\",\"stale\":false}" ;;
  "agent restart "*)
    echo '{"id":"a1","status":"restarted","reason":null}'
    echo '{"id":"a2","status":"skipped_waiting","reason":"it waits for an answer; it stays paused"}' ;;
  "update --upstream "*) echo "omp updated" ;;
  "update "*) echo 2.0.0 > "$FAKE_DIR/version"; echo "updated" ;;
  *) echo "unexpected: $*" >&2; exit 2 ;;
esac
"#;

struct Fleet {
    home: common::TempDir,
    mr: PathBuf,
    mu: PathBuf,
}

impl Fleet {
    fn new(config: &str) -> Self {
        let home = common::tmp();
        let mu = home.join("fake-mu");
        std::fs::write(&mu, FAKE_MU).unwrap();
        std::fs::set_permissions(&mu, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(home.join("config.toml"), config).unwrap();
        let f = Self { home, mr: Path::new(env!("CARGO_BIN_EXE_mu-remote")).to_path_buf(), mu };
        assert!(f.run(&["install-adapter", "local"]).0);
        f
    }

    fn run(&self, args: &[&str]) -> (bool, String, String) {
        let o = Command::new(&self.mr)
            .args(args)
            .env("MU_REMOTE_HOME", self.home.join("state"))
            .env("MU_REMOTE_CONFIG", self.home.join("config.toml"))
            .env("MU_REMOTE_MU", &self.mu)
            .env("FAKE_DIR", &*self.home)
            .env("HOME", &*self.home)
            .env_remove("MU_PROFILE")
            .env_remove("OMP_PROFILE")
            .output()
            .unwrap();
        (
            o.status.success(),
            String::from_utf8_lossy(&o.stdout).into_owned(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    }

    /// The JSON lines of a successful run.
    fn json(&self, args: &[&str]) -> Vec<Value> {
        let (ok, out, err) = self.run(args);
        assert!(ok, "{args:?}: {out}{err}");
        out.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    fn log(&self) -> Vec<String> {
        std::fs::read_to_string(self.home.join("log")).unwrap_or_default().lines().map(str::to_string).collect()
    }
}

const ONE: &str = "[remote.here]\nadapter = \"local\"\ntrusted = true\n";

#[test]
fn status_names_the_version_and_the_stale_agents_of_this_machine_and_each_remote() {
    let f = Fleet::new(ONE);
    let lines = f.json(&["status", "--json"]);
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["remote"], Value::Null);
    assert_eq!(lines[0]["version"], "1.0.0");
    let here = &lines[1];
    assert_eq!((here["remote"].as_str(), here["version"].as_str()), (Some("here"), Some("1.0.0")));
    assert_eq!((here["wire"].as_u64(), here["min_wire"].as_u64()), (Some(27), Some(26)));
    assert_eq!((here["agents"].as_u64(), here["stale_agents"].as_u64()), (Some(3), Some(2)));
    assert_eq!(here["upstream"]["omp"]["stale"], true);

    let one = f.json(&["status", "here", "--json"]);
    assert_eq!(one.len(), 1, "a named remote leaves this machine out");

    let (ok, table, _) = f.run(&["status"]);
    assert!(ok);
    let rows: Vec<Vec<&str>> = table.lines().map(|l| l.split_whitespace().collect()).collect();
    assert_eq!(rows[0][..3], ["REMOTE", "VERSION", "WIRE"]);
    assert!(table.contains("(local)") && table.contains("26..=27") && table.contains("3 (2 stale)"), "{table}");
}

#[test]
fn update_installs_then_restarts_the_stale_agents_and_reports_the_waiting_ones() {
    let f = Fleet::new(ONE);
    let lines = f.json(&["update", "--json"]);
    let o = &lines[0];
    assert_eq!((o["remote"].as_str(), o["status"].as_str()), (Some("here"), Some("updated")));
    assert_eq!((o["from"].as_str(), o["to"].as_str()), (Some("1.0.0 (s1.0.0)"), Some("2.0.0 (s2.0.0)")));
    assert_eq!(o["restart"]["restarted"], 1);
    assert_eq!(o["restart"]["skipped_waiting"], 1);
    assert_eq!(o["restart"]["failed"], 0);
    let log = f.log();
    let update = log.iter().position(|l| l == "update").unwrap();
    let restart = log.iter().position(|l| l == "agent restart --stale --wait 600 --json").unwrap();
    assert!(update < restart, "{log:?}");

    let (ok, text, _) = f.run(&["update", "here"]);
    assert!(ok);
    assert_eq!(
        text.trim(),
        "here: up to date (2.0.0 (s2.0.0)); restarted 1 agent, 1 waiting for an answer (left paused)"
    );
}

#[test]
fn no_restart_leaves_the_agents_and_upstream_only_leaves_mu() {
    let f = Fleet::new(ONE);
    let o = &f.json(&["update", "here", "--no-restart", "--tag", "v1", "--force", "--json"])[0];
    assert_eq!(o["status"], "updated");
    assert_eq!(o["restart"], Value::Null);
    assert!(f.log().contains(&"update --tag v1 --force".to_string()), "{:?}", f.log());
    assert!(!f.log().iter().any(|l| l.starts_with("agent restart")));

    let o = &f.json(&["update", "--upstream", "omp", "--json"])[0];
    assert_eq!((o["status"].as_str(), &o["restart"]), (Some("upstream"), &Value::Null));
    assert!(f.log().contains(&"update --upstream omp".to_string()), "{:?}", f.log());
    assert!(!f.log().iter().any(|l| l.starts_with("agent restart")));
}

#[test]
fn restart_runs_mu_agent_restart_and_tags_each_line_with_the_remote() {
    let f = Fleet::new(ONE);
    let lines = f.json(&["restart", "here", "--stale", "--wait", "5", "--json"]);
    assert_eq!(lines.len(), 2);
    assert!(lines.iter().all(|l| l["remote"] == "here"));
    assert_eq!(lines[1]["status"], "skipped_waiting");
    assert!(f.log().contains(&"agent restart --stale --wait 5 --json".to_string()), "{:?}", f.log());
    f.json(&["restart", "here", "a1", "--json"]);
    assert!(f.log().contains(&"agent restart a1 --json".to_string()), "{:?}", f.log());
    assert!(!f.run(&["restart", "here"]).0, "which agents is required");
}

#[test]
fn an_untrusted_remote_is_skipped_or_refused_and_an_adapter_without_update_is_unsupported() {
    let f = Fleet::new("[remote.here]\nadapter = \"local\"\ntrusted = false\n");
    let o = &f.json(&["update", "--json"])[0];
    assert_eq!(o["status"], "skipped");
    let (ok, out, _) = f.run(&["update", "here", "--json"]);
    assert!(!ok && out.contains("\"failed\""), "{out}");
    assert!(!f.run(&["restart", "here", "--all"]).0);
    assert!(!f.log().iter().any(|l| l == "update" || l.starts_with("agent restart")), "{:?}", f.log());

    let old = f.home.join("old-adapter");
    std::fs::write(
        &old,
        "#!/bin/sh\ncase $1 in version) echo '{\"contract\":2}' ;; list) ;; update | restart | status) echo 'immutable' >&2; exit 64 ;; esac\n",
    )
    .unwrap();
    std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(
        f.home.join("config.toml"),
        format!("[remote.img]\nadapter = \"{}\"\ntrusted = true\n", old.display()),
    )
    .unwrap();
    let o = &f.json(&["update", "--json"])[0];
    assert_eq!((o["status"].as_str(), o["reason"].as_str()), (Some("unsupported"), Some("immutable")));
    let (ok, _, err) = f.run(&["restart", "img", "--all"]);
    assert!(!ok);
    assert!(err.contains("cannot restart"), "{err}");
    let (ok, out, _) = f.run(&["status", "img", "--json"]);
    let s: Value = serde_json::from_str(out.lines().next().unwrap()).unwrap();
    assert!(!ok && s["error"].is_string(), "{out}");
}
