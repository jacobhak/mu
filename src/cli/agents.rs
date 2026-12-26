//! `mu agent list`, `stop`, `cancel` and `restart`: the agents running here, from their owner records.

use anyhow::Result;
use mu_base::prlink::PrMeta;
use mu_session::session::owner::{Build, LiveSession};
use mu_session::session::{control, list, listen, owner};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

mod watch;

pub fn watch_list(remote: bool) -> Result<i32> {
    watch::run(remote)
}

fn started(s: &LiveSession) -> i64 {
    s.started.parse::<jiff::Timestamp>().map_or(0, |t| t.as_second())
}

/// The row `mu agent list --json` prints for one agent. The desktop app reads it (`launch::AgentRow`); the golden
/// `tests/golden/agent-list-row.json` pins both sides.
/// `version`, `wire` and `min_wire` are null for an agent from before records named them; such an agent is `stale`.
fn row_of(
    s: &LiveSession,
    title: Option<String>,
    owner: Option<String>,
    build: Option<&Build>,
    current: &str,
    prs: &PrMeta,
) -> (i64, Value) {
    let started = started(s);
    let row = json!({
        "id": list::id_of(&s.path),
        "kind": s.kind,
        "cwd": s.cwd.as_ref().map(|c| c.to_string_lossy().into_owned()).unwrap_or_default(),
        "started": started,
        "title": title,
        "owner": owner,
        "client": s.client,
        "clients": s.clients,
        "running": s.running,
        "waiting": s.waiting,
        "locked": s.locked,
        "repo": prs.repo,
        "prs": prs.links,
        "version": build.map(|b| &b.version),
        "wire": build.map(|b| b.wire),
        "min_wire": build.map(|b| b.min_wire),
        "stale": build.is_none_or(|b| b.version != current),
    });
    (started, row)
}

/// One object per live agent: the shape `mu agent list --json` prints, a line each.
fn agents() -> Vec<Value> {
    let mut found: Vec<(i64, Value)> = owner::live_agents()
        .map(|(s, owner, build)| {
            let title = list::live_title(&s.path, false);
            let prs = mu_session::session::prs::read(&s.path);
            row_of(&s, title, owner, build.as_ref(), env!("MU_VERSION"), &prs)
        })
        .collect();
    found.sort_by_key(|(started, _)| *started);
    found.into_iter().map(|(_, row)| row).collect()
}

/// The session file's mtime in Unix seconds, 0 when unknown.
fn modified(path: &std::path::Path) -> i64 {
    path.metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .unwrap_or(0)
}

/// What `mu agent list --json --mobile` prints: the agents and the terminal sessions with a socket to attach to,
/// oldest first. Optional fields are gated because older parsers deny unknown fields.
fn mobile_listing(watch_states: bool) -> Value {
    use std::os::unix::fs::FileTypeExt;
    let activity = std::env::var_os("MU_MOBILE_ACTIVITY").is_some_and(|v| v == "1");
    let prs = !watch_states && std::env::var_os("MU_MOBILE_PRS").is_some_and(|v| v == "1");
    let mut found: Vec<(i64, Value)> = owner::live_sessions_with_turn_state()
        .filter_map(|(s, turn_running)| {
            let terminal = match s.kind.as_deref()? {
                "agent" => false,
                "tui" => listen::socket_path(&s.path).ok()?.metadata().ok()?.file_type().is_socket().then_some(true)?,
                _ => return None,
            };
            let state = match (s.locked, s.waiting, turn_running) {
                (true, ..) => "locked",
                (_, true, _) => "waiting",
                (_, _, true) => "running",
                _ if s.running => "background",
                _ => "idle",
            };
            let started = started(&s);
            let mut row = json!({
                "id": list::id_of(&s.path),
                "title": list::live_title(&s.path, terminal),
                "cwd": s.cwd.as_ref().map(|c| c.to_string_lossy()).unwrap_or_default(),
                "state": state,
            });
            if activity {
                row["modified"] = json!(modified(&s.path));
            }
            if !watch_states {
                row["kind"] = json!(s.kind);
                row["started"] = json!(started);
                row["controller"] = json!(s.client.as_ref().map_or("", |c| c.host.as_str()));
            }
            if prs {
                row["pr_links"] = mu_session::session::prs::read(&s.path)
                    .links
                    .into_iter()
                    .map(|l| json!({"repo": format!("{}/{}", l.owner, l.name), "number": l.number, "url": l.url}))
                    .collect();
            }
            Some((started, row))
        })
        .collect();
    found.sort_by_key(|(started, _)| *started);
    let agents: Vec<Value> = found.into_iter().map(|(_, row)| row).collect();
    if watch_states {
        return json!({ "agents": agents });
    }
    // Older mobile clients require this field even when there are no destinations.
    json!({ "sources": false, "agents": agents })
}

const STOP_WAIT: Duration = Duration::from_secs(15);

/// The one running agent whose session id starts with `prefix`.
fn find(prefix: &str) -> Result<LiveSession, String> {
    let mut hits: Vec<(String, LiveSession)> = owner::live_sessions_without_header_parents()
        .into_iter()
        .filter(|s| s.kind.as_deref() == Some("agent"))
        .map(|s| (list::id_of(&s.path), s))
        .filter(|(id, _)| id.starts_with(prefix))
        .collect();
    match hits.len() {
        0 => Err(format!("no agent with a session starting {prefix} is running here (`mu agent list` shows them)")),
        1 => Ok(hits.remove(0).1),
        _ => {
            let ids: Vec<&str> = hits.iter().map(|(id, _)| id.as_str()).collect();
            Err(format!("several agents match {prefix}: {}", ids.join(", ")))
        }
    }
}

/// Past this long without its record, an agent whose pid still answers is taken as gone: an
/// unreaped zombie answers too.
const RECORD_GRACE: Duration = Duration::from_secs(5);

/// An exited process nobody has reaped yet (a container without an init process leaves them).
/// Only Linux's `/proc` says so; elsewhere init reaps them.
fn is_zombie(pid: impl std::fmt::Display) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|s| s.rsplit_once(") ").map(|(_, rest)| rest.starts_with('Z')))
        .unwrap_or(false)
}

/// The agent has exited: its pid is dead, or its record has been gone for `RECORD_GRACE` (the record
/// goes first, while the process is still shutting down).
fn gone(s: &LiveSession, record_gone_since: &mut Option<Instant>) -> bool {
    // SAFETY: signal 0 only checks that the pid exists.
    if i32::try_from(s.pid).is_ok_and(|p| unsafe { libc::kill(p, 0) } != 0) || is_zombie(s.pid) {
        return true;
    }
    if owner::live_session(&s.path).is_some() {
        *record_gone_since = None;
        return false;
    }
    record_gone_since.get_or_insert_with(Instant::now).elapsed() >= RECORD_GRACE
}

pub fn stop(id: &str) -> Result<i32> {
    let s = match find(id) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("mu agent stop: {e}");
            return Ok(1);
        }
    };
    if let Err(e) = control::terminate_session(&s.path, s.pid, &s.started) {
        eprintln!("mu agent stop: {e}");
        return Ok(1);
    }
    let deadline = Instant::now() + STOP_WAIT;
    let mut record_gone_since = None;
    while !gone(&s, &mut record_gone_since) {
        if Instant::now() >= deadline {
            eprintln!("mu agent stop: agent {id} was asked to exit but still runs after 15 s");
            return Ok(1);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    println!("stopped agent {id}");
    Ok(0)
}

pub fn cancel(id: &str) -> Result<i32> {
    let result =
        find(id).and_then(|s| control::stop_session(&s.path, s.pid, &s.started, "agent").map_err(|e| e.to_string()));
    match result {
        Ok(text) => {
            println!("{text}");
            Ok(0)
        }
        Err(e) => {
            eprintln!("mu agent cancel: {e}");
            Ok(1)
        }
    }
}

/// How a restart of one agent ended.
enum Restart {
    Restarted,
    SkippedWaiting,
    Failed(String),
}

/// Stops `s` once it is idle and starts the installed `mu` on its session in its directory.
fn restart_one(s: &LiveSession, wait: Duration) -> Restart {
    let id = list::id_of(&s.path);
    let Some(cwd) = s.cwd.clone() else { return Restart::Failed("its record names no directory".into()) };
    let deadline = Instant::now() + wait;
    let mut s = s.clone();
    loop {
        if s.waiting {
            return Restart::SkippedWaiting;
        }
        if !s.running {
            break;
        }
        if Instant::now() >= deadline {
            return Restart::Failed(format!("still busy after {} s", wait.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(250));
        match owner::live_session(&s.path) {
            Some(now) if now.pid == s.pid && now.started == s.started => s = now,
            _ => return Restart::Failed("the agent exited or changed hands".into()),
        }
    }
    let Some(marker) = owner::restart_marker(&s.path) else { return Restart::Failed("bad session id".into()) };
    let owned = owner::record_owner(&s.path);
    if let Err(e) = std::fs::write(&marker, b"") {
        return Restart::Failed(format!("cannot write {}: {e}", marker.display()));
    }
    let stopped = control::terminate_session(&s.path, s.pid, &s.started).map_err(|e| e.to_string()).and_then(|_| {
        let deadline = Instant::now() + STOP_WAIT;
        let mut record_gone_since = None;
        while !gone(&s, &mut record_gone_since) {
            if Instant::now() >= deadline {
                return Err("it was asked to exit but still runs after 15 s".to_string());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    });
    let _ = std::fs::remove_file(&marker);
    if let Err(e) = stopped {
        return Restart::Failed(e);
    }
    match start(&id, &cwd, owned.as_deref()) {
        Ok(()) => Restart::Restarted,
        Err(e) => Restart::Failed(format!("stopped, but the new agent did not start: {e}")),
    }
}

/// `mu agent --resume ID --detach` from the executable on disk, which is the installed one.
fn start(id: &str, cwd: &std::path::Path, owner: Option<&str>) -> Result<(), String> {
    let exe = mu_common::paths::self_exe().map_err(|e| e.to_string())?;
    let mut command = std::process::Command::new(exe);
    command.args(["agent", "--resume", id, "--detach"]);
    if let Some(o) = owner {
        command.args(["--owner", o]);
    }
    let out = command
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    Err(err.lines().last().unwrap_or("it exited with an error").to_string())
}

pub fn restart(id: Option<&str>, stale: bool, json: bool, wait: u64) -> Result<i32> {
    let mut targets: Vec<LiveSession> = match id {
        Some(id) => match find(id) {
            Ok(s) => vec![s],
            Err(e) => {
                eprintln!("mu agent restart: {e}");
                return Ok(1);
            }
        },
        None => owner::live_sessions().into_iter().filter(|s| s.kind.as_deref() == Some("agent")).collect(),
    };
    if stale {
        targets.retain(|s| owner::record_build(&s.path).is_none_or(|b| b.version != env!("MU_VERSION")));
    }
    // An upgrade's first run of this build: draw the Active/Archived boundary while the old agents still hold
    // their sessions, or the resumed ones find them free and they read as imported history.
    if !targets.is_empty()
        && let Err(e) = mu_session::session::lifecycle::Store::new(mu_common::paths::Home::from_env()).initialize()
    {
        eprintln!("mu agent restart: cannot set up session state: {e}");
        return Ok(1);
    }
    let wait = Duration::from_secs(wait);
    let results: Vec<(String, Restart)> = std::thread::scope(|scope| {
        let jobs: Vec<_> =
            targets.iter().map(|s| (list::id_of(&s.path), scope.spawn(move || restart_one(s, wait)))).collect();
        jobs.into_iter()
            .map(|(id, job)| (id, job.join().unwrap_or_else(|_| Restart::Failed("internal error".into()))))
            .collect()
    });
    let mut failed = false;
    for (id, r) in &results {
        let (status, reason) = match r {
            Restart::Restarted => ("restarted", None),
            Restart::SkippedWaiting => ("skipped_waiting", Some("it waits for an answer; it stays paused")),
            Restart::Failed(e) => {
                failed = true;
                ("failed", Some(e.as_str()))
            }
        };
        if json {
            println!("{}", json!({ "id": id, "status": status, "reason": reason }));
        } else {
            match reason {
                Some(why) => println!("{id}  {status}: {why}"),
                None => println!("{id}  {status}"),
            }
        }
    }
    if results.is_empty() && !json {
        println!("no agents to restart");
    }
    Ok(i32::from(failed))
}

pub fn list(json: bool, mobile: bool, watch_states: bool) -> Result<i32> {
    if mobile {
        println!("{}", mobile_listing(watch_states));
        return Ok(0);
    }
    let rows = agents();
    if json {
        for r in &rows {
            println!("{r}");
        }
        return Ok(0);
    }
    if rows.is_empty() {
        println!("no agents are running");
    }
    for r in &rows {
        let client = match r["client"]["host"].as_str() {
            Some(h) => format!("client {h}"),
            None => "no client".into(),
        };
        let waiting = match (r["locked"] == true, r["waiting"] == true) {
            (true, _) => "  locked: attach to unlock",
            (false, true) => "  waiting for you",
            _ => "",
        };
        let title = r["title"].as_str().map(|t| format!("  {t}")).unwrap_or_default();
        println!("{}  {}  {client}{waiting}{title}", r["id"].as_str().unwrap_or(""), r["cwd"].as_str().unwrap_or(""));
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_base::live::ClientInfo;
    use mu_base::prlink::{GithubRepo, LinkSource, PrLink};

    /// The row of one agent with every field set, as the desktop app's `launch::AgentRow` reads it.
    #[test]
    fn the_row_is_the_golden_the_app_reads() {
        let laptop = ClientInfo { host: "laptop".into(), since: 1_700_000_000, client_id: None, observer: false };
        let phone = ClientInfo { host: "phone".into(), since: 1_700_000_001, client_id: None, observer: true };
        let s = LiveSession {
            path: "/s/2026-11-30T10-00-00_0192f3a1-aaaa.jsonl".into(),
            pid: 1,
            print_run: false,
            inbox: false,
            started: "2026-11-30T10:00:00Z".into(),
            kind: Some("agent".into()),
            agent: None,
            cwd: Some("/work".into()),
            parent: None,
            abort: false,
            waiting: true,
            locked: false,
            client: Some(laptop.clone()),
            clients: vec![laptop, phone],
            running: true,
        };
        let build = Build { version: "1.2.3".into(), wire: 30, min_wire: 26 };
        let prs = PrMeta {
            repo: Some(GithubRepo { host: "github.com".into(), owner: "acme".into(), name: "widget".into() }),
            links: vec![PrLink {
                host: "github.com".into(),
                owner: "acme".into(),
                name: "widget".into(),
                number: 42,
                url: "https://github.com/acme/widget/pull/42".into(),
                source: LinkSource::Created,
                linked_at: "2026-11-30T10:05:00.000Z".into(),
            }],
        };
        let (_, row) = row_of(&s, Some("A title".into()), Some("gui:4242".into()), Some(&build), "1.2.4", &prs);
        let golden: Value = serde_json::from_str(include_str!("../../tests/golden/agent-list-row.json")).unwrap();
        assert_eq!(row, golden, "the row changed: update tests/golden/agent-list-row.json and the app's `AgentRow`");
    }
}
