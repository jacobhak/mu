//! `status`, `update` and `restart`: which `mu` each remote runs, bringing it to the latest release and replacing
//! the agents that still run the old build, all through the adapters' optional verbs of the same names.

use crate::adapter::{Adapter, AgentInfo, RestartOpts, Unsupported, UpdateOpts, Which};
use crate::config::{Config, Remote};
use crate::manage::on_adapter;
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::process::{Command, Stdio};
use std::time::Duration;

/// `mu update --check --json` asks GitHub.
const STATUS_WAIT: Duration = Duration::from_secs(45);
const UPDATE_WAIT: Duration = Duration::from_secs(15 * 60);
/// What `mu agent restart` waits for a busy agent by default.
const RESTART_WAIT: u64 = 600;
/// On top of the busy agents' wait: starting the new agents.
const RESTART_SLACK: Duration = Duration::from_secs(120);

fn first_line(e: &anyhow::Error) -> String {
    format!("{e:#}").lines().next().unwrap_or_default().to_string()
}

fn chosen<'a>(cfg: &'a Config, name: Option<&str>) -> Result<Vec<(&'a String, &'a Remote)>> {
    Ok(match name {
        Some(n) => match cfg.remote.get_key_value(n) {
            Some(kv) => vec![kv],
            None => bail!("unknown remote `{n}`; `mu-remote list` shows the configured ones"),
        },
        None => cfg.remote.iter().collect(),
    })
}

fn restart_timeout(wait: Option<u64>) -> Duration {
    Duration::from_secs(wait.unwrap_or(RESTART_WAIT)) + RESTART_SLACK
}

/// What `mu agent restart --json` printed, one object per agent.
#[derive(Debug, Default, Clone, PartialEq)]
struct Restarted {
    restarted: usize,
    skipped_waiting: usize,
    failed: usize,
    agents: Vec<Value>,
}

impl Restarted {
    fn parse(out: &str) -> Self {
        let mut r = Self::default();
        for v in out.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter(|v| v.get("id").is_some()) {
            match v["status"].as_str() {
                Some("restarted") => r.restarted += 1,
                Some("skipped_waiting") => r.skipped_waiting += 1,
                _ => r.failed += 1,
            }
            r.agents.push(v);
        }
        r
    }

    fn json(&self) -> Value {
        json!({
            "restarted": self.restarted,
            "skipped_waiting": self.skipped_waiting,
            "failed": self.failed,
            "agents": self.agents,
        })
    }

    fn describe(&self) -> String {
        let n = |c: usize| format!("{c} agent{}", if c == 1 { "" } else { "s" });
        let mut s = format!("restarted {}", n(self.restarted));
        if self.skipped_waiting > 0 {
            s.push_str(&format!(", {} waiting for an answer (left paused)", self.skipped_waiting));
        }
        if self.failed > 0 {
            s.push_str(&format!(", {} failed", self.failed));
        }
        s
    }
}

/// `mu-remote restart NAME`: the verb's lines, with `remote` added, or as text.
pub fn restart(name: &str, which: Which, wait: Option<u64>, json: bool) -> Result<i32> {
    on_adapter(name, "restart", |a| {
        let (out, result) = a.restart(&RestartOpts { which, wait }, Some(restart_timeout(wait)));
        let r = Restarted::parse(&out);
        for v in &r.agents {
            if json {
                let mut v = v.clone();
                v["remote"] = json!(name);
                println!("{v}");
            } else {
                let id = v["id"].as_str().unwrap_or("?");
                match v["reason"].as_str() {
                    Some(why) => println!("{name}  {id}  {}: {why}", v["status"].as_str().unwrap_or("?")),
                    None => println!("{name}  {id}  {}", v["status"].as_str().unwrap_or("?")),
                }
            }
        }
        if r.agents.is_empty() && !json && result.is_ok() {
            println!("no agents to restart on {name}");
        }
        result?;
        if r.failed > 0 {
            bail!("{} agent{} did not restart", r.failed, if r.failed == 1 { "" } else { "s" });
        }
        Ok(())
    })
}

/// How `update` ended on one remote.
struct Outcome {
    remote: String,
    /// `updated`, `up_to_date`, `upstream` (only omp/pi), `unsupported`, `skipped` or `failed`.
    status: &'static str,
    from: Option<String>,
    to: Option<String>,
    reason: Option<String>,
    /// `None` when no restart was asked for or it could not run.
    restart: Option<Restarted>,
}

impl Outcome {
    fn new(remote: &str, status: &'static str, reason: Option<String>) -> Self {
        Self { remote: remote.into(), status, from: None, to: None, reason, restart: None }
    }

    fn ok(&self) -> bool {
        self.status != "failed" && self.restart.as_ref().is_none_or(|r| r.failed == 0) && !self.restart_error()
    }

    /// A restart that was asked for and failed outright (not an agent that did not restart).
    fn restart_error(&self) -> bool {
        self.reason.is_some() && matches!(self.status, "updated" | "up_to_date")
    }

    fn json(&self) -> Value {
        json!({
            "remote": self.remote,
            "status": self.status,
            "from": self.from,
            "to": self.to,
            "reason": self.reason,
            "restart": self.restart.as_ref().map(Restarted::json),
        })
    }

    fn describe(&self) -> String {
        let versions = match (&self.from, &self.to) {
            (Some(f), Some(t)) if f != t => format!(" {f} -> {t}"),
            (_, Some(v)) | (Some(v), None) => format!(" ({v})"),
            _ => String::new(),
        };
        let mut s = format!("{}: {}{versions}", self.remote, self.status.replace('_', " "));
        if let Some(r) = &self.restart {
            s.push_str(&format!("; {}", r.describe()));
        }
        if let Some(why) = &self.reason {
            s.push_str(&format!(": {why}"));
        }
        s
    }
}

/// The identity of a `mu` build in a `status` object.
fn build_of(v: &Value) -> Option<String> {
    let version = v.get("version")?.as_str()?;
    Some(match v.get("sha").and_then(Value::as_str) {
        Some(sha) => format!("{version} ({sha})"),
        None => version.to_string(),
    })
}

fn update_one(name: &str, r: &Remote, opts: &UpdateOpts, restart: Option<u64>, named: bool) -> Outcome {
    let a = match Adapter::from_config(name, r) {
        Ok(a) => a,
        Err(e) => return Outcome::new(name, "failed", Some(first_line(&e))),
    };
    if !a.trusted() {
        let why = Some("not trusted to update mu (set trusted = true on a remote you control)".to_string());
        return Outcome::new(name, if named { "failed" } else { "skipped" }, why);
    }
    let before = opts.runtime.is_none().then(|| a.status(Some(STATUS_WAIT)).ok()).flatten();
    let mut progress = |p: &str| eprintln!("{name}: {p}");
    if let Err(e) = a.update(opts, Some(UPDATE_WAIT), &mut progress) {
        let status = if e.downcast_ref::<Unsupported>().is_some() { "unsupported" } else { "failed" };
        return Outcome::new(name, status, Some(first_line(&e)));
    }
    if opts.runtime.is_some() {
        return Outcome::new(name, "updated", None);
    }
    let mut out = Outcome::new(name, "upstream", None);
    out.from = before.as_ref().and_then(build_of);
    if opts.upstream.is_some() {
        return out;
    }
    let after = a.status(Some(STATUS_WAIT)).ok();
    out.to = after.as_ref().and_then(build_of);
    out.status = if out.from.is_some() && out.from == out.to { "up_to_date" } else { "updated" };
    if out.from == out.to {
        out.from = None;
    }
    if let Some(wait) = restart {
        let (lines, result) =
            a.restart(&RestartOpts { which: Which::Stale, wait: Some(wait) }, Some(restart_timeout(Some(wait))));
        let parsed = Restarted::parse(&lines);
        match result {
            Ok(()) => {}
            Err(e) if e.downcast_ref::<Unsupported>().is_some() => {
                out.reason = Some(format!("agents were not restarted: {}", first_line(&e)));
            }
            Err(e) if parsed.agents.is_empty() => out.reason = Some(format!("restart failed: {}", first_line(&e))),
            Err(_) => {}
        }
        out.restart = (!parsed.agents.is_empty() || out.reason.is_none()).then_some(parsed);
    }
    out
}

/// `mu-remote update`: every trusted remote (or `name`) in parallel. Without `--no-restart`, the agents that
/// still run the old build are then restarted when they are idle or finish their turn.
pub fn update(name: Option<&str>, opts: &UpdateOpts, restart: bool, wait: Option<u64>, json: bool) -> Result<i32> {
    let cfg = Config::load()?;
    let targets = chosen(&cfg, name)?;
    if targets.is_empty() {
        bail!("no remotes configured; `mu-remote list` shows the configured ones");
    }
    let restart = restart.then(|| wait.unwrap_or(RESTART_WAIT));
    let named = name.is_some();
    let outcomes: Vec<Outcome> = std::thread::scope(|s| {
        let handles: Vec<_> =
            targets.iter().map(|(n, r)| s.spawn(move || update_one(n, r, opts, restart, named))).collect();
        targets
            .iter()
            .zip(handles)
            .map(|((n, _), h)| {
                h.join().unwrap_or_else(|_| Outcome::new(n, "failed", Some("update panicked".to_string())))
            })
            .collect()
    });
    for o in &outcomes {
        if json {
            println!("{}", o.json());
        } else {
            println!("{}", o.describe());
        }
    }
    Ok(i32::from(!outcomes.iter().all(Outcome::ok)))
}

/// The local `mu`'s `update --check --json`.
fn local_status() -> Result<Value, String> {
    let out = Command::new(crate::paths::mu_program())
        .args(["update", "--check", "--json"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err("`mu update --check --json` failed".into());
    }
    serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())
}

fn ask(name: &str, r: &Remote) -> (Result<Value, String>, Option<Vec<AgentInfo>>) {
    let a = match Adapter::from_config(name, r) {
        Ok(a) => a,
        Err(e) => return (Err(first_line(&e)), None),
    };
    let status = a.status(Some(STATUS_WAIT)).map_err(|e| first_line(&e));
    let agents = a.list(Some(crate::rows::ANSWER_TIMEOUT)).ok();
    (status, agents)
}

/// One `status` line: the `mu` object plus `remote` (`null` for this machine), and the agents there.
fn status_json(remote: Option<&str>, status: &Result<Value, String>, agents: Option<&[AgentInfo]>) -> Value {
    let mut v = match status {
        Ok(v) => v.clone(),
        Err(e) => json!({"error": e}),
    };
    v["remote"] = json!(remote);
    let agents: Option<Vec<&AgentInfo>> = agents.map(|l| l.iter().filter(|a| a.is_agent()).collect());
    v["agents"] = json!(agents.as_ref().map(Vec::len));
    v["stale_agents"] = json!(agents.map(|l| l.iter().filter(|a| a.stale).count()));
    v
}

fn wire_cell(v: &Value) -> String {
    match (v["min_wire"].as_u64(), v["wire"].as_u64()) {
        (Some(lo), Some(hi)) if lo != hi => format!("{lo}..={hi}"),
        (_, Some(hi)) => hi.to_string(),
        _ => "-".into(),
    }
}

fn update_cell(v: &Value) -> String {
    let u = &v["update"];
    match u["status"].as_str() {
        Some("up_to_date") => "up to date".into(),
        Some("available") => format!("available {}", u["tag"].as_str().unwrap_or("")).trim_end().to_string(),
        Some("dev") => "dev build".into(),
        Some("no_releases") => "no releases".into(),
        Some(_) => "unknown".into(),
        None => "-".into(),
    }
}

/// `omp ok pi stale`; `-` when the remote does not say.
fn upstream_cell(v: &Value) -> String {
    let Some(tools) = v["upstream"].as_object() else { return "-".into() };
    let cells: Vec<String> = tools
        .iter()
        .filter(|(_, t)| t["installed"].as_bool().unwrap_or(false))
        .map(|(n, t)| format!("{n} {}", if t["stale"].as_bool().unwrap_or(false) { "stale" } else { "ok" }))
        .collect();
    if cells.is_empty() { "none".into() } else { cells.join(", ") }
}

/// The gateway daemons that run: `omp stale` for one behind its binary.
fn gateway_cell(v: &Value) -> String {
    let Some(g) = v["gateway"].as_object() else { return "-".into() };
    let cells: Vec<String> = g
        .iter()
        .filter(|(_, d)| d["running"].as_bool().unwrap_or(false))
        .map(|(n, d)| format!("{n} {}", if d["stale"].as_bool().unwrap_or(false) { "stale" } else { "ok" }))
        .collect();
    if cells.is_empty() { "-".into() } else { cells.join(", ") }
}

fn agents_cell(v: &Value) -> String {
    match (v["agents"].as_u64(), v["stale_agents"].as_u64()) {
        (Some(n), Some(s)) if s > 0 => format!("{n} ({s} stale)"),
        (Some(n), _) => n.to_string(),
        _ => "-".into(),
    }
}

fn status_table(lines: &[Value]) -> String {
    let head = ["REMOTE", "VERSION", "WIRE", "UPDATE", "UPSTREAM", "GATEWAY", "AGENTS"].map(String::from);
    let rows: Vec<[String; 7]> = lines
        .iter()
        .map(|v| {
            let name = v["remote"].as_str().unwrap_or("(local)").to_string();
            match v["error"].as_str() {
                Some(e) => {
                    let mut r =
                        [name, format!("error: {e}"), "-".into(), "-".into(), "-".into(), "-".into(), "-".into()];
                    r[6] = agents_cell(v);
                    r
                }
                None => [
                    name,
                    v["version"].as_str().unwrap_or("-").to_string(),
                    wire_cell(v),
                    update_cell(v),
                    upstream_cell(v),
                    gateway_cell(v),
                    agents_cell(v),
                ],
            }
        })
        .collect();
    let width: [usize; 6] =
        std::array::from_fn(|i| rows.iter().chain([&head]).map(|r| r[i].chars().count()).max().unwrap_or(0));
    let mut out = String::new();
    for r in std::iter::once(&head).chain(&rows) {
        let mut line = String::new();
        for (i, &w) in width.iter().enumerate() {
            line.push_str(&format!("{:<w$}  ", r[i]));
        }
        line.push_str(&r[6]);
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

/// `mu-remote status`: this machine's `mu` and each remote's (or `name`'s), as a table or JSON lines. A remote
/// that does not answer is on its line with the `error`; the exit status is 1 then.
pub fn status(name: Option<&str>, json: bool) -> Result<i32> {
    let cfg = Config::load()?;
    let targets = chosen(&cfg, name)?;
    let (local, remotes) = std::thread::scope(|s| {
        let handles: Vec<_> = targets.iter().map(|(n, r)| s.spawn(|| ask(n, r))).collect();
        let local = name.is_none().then(local_status);
        let remotes: Vec<_> = handles
            .into_iter()
            .map(|h| h.join().unwrap_or_else(|_| (Err("status panicked".to_string()), None)))
            .collect();
        (local, remotes)
    });
    let mut lines = Vec::new();
    if let Some(l) = &local {
        lines.push(status_json(None, l, None));
    }
    for ((n, _), (st, agents)) in targets.iter().zip(&remotes) {
        lines.push(status_json(Some(n), st, agents.as_deref()));
    }
    if json {
        for l in &lines {
            println!("{l}");
        }
    } else {
        print!("{}", status_table(&lines));
    }
    let failed = lines.iter().any(|l| l.get("error").is_some());
    Ok(i32::from(failed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restart_lines_are_counted_by_status() {
        let r = Restarted::parse(
            "{\"id\":\"a\",\"status\":\"restarted\"}\nnoise\n{\"id\":\"b\",\"status\":\"skipped_waiting\",\"reason\":\"x\"}\n\
             {\"id\":\"c\",\"status\":\"failed\",\"reason\":\"y\"}\n",
        );
        assert_eq!((r.restarted, r.skipped_waiting, r.failed, r.agents.len()), (1, 1, 1, 3));
        assert_eq!(r.describe(), "restarted 1 agent, 1 waiting for an answer (left paused), 1 failed");
    }

    #[test]
    fn the_status_table_names_staleness() {
        let ok = json!({
            "remote": "far", "version": "1.2.3", "wire": 27, "min_wire": 26,
            "update": {"status": "available", "tag": "mu-1"},
            "upstream": {"omp": {"installed": true, "stale": true}, "pi": {"installed": false, "stale": false}},
            "gateway": {"omp": {"running": true, "stale": false}, "pi": null},
            "agents": 3, "stale_agents": 2,
        });
        let down = json!({"remote": "down", "error": "no route", "agents": null, "stale_agents": null});
        let text = status_table(&[ok, down]);
        let rows: Vec<&str> = text.lines().collect();
        assert!(rows[1].contains("far") && rows[1].contains("26..=27") && rows[1].contains("available mu-1"), "{text}");
        assert!(
            rows[1].contains("omp stale") && rows[1].contains("omp ok") && rows[1].ends_with("3 (2 stale)"),
            "{text}"
        );
        assert!(rows[2].contains("error: no route"), "{text}");
    }

    #[test]
    fn an_update_that_changes_nothing_says_up_to_date() {
        let mut o = Outcome::new("far", "up_to_date", None);
        o.to = Some("1.2.3".into());
        assert_eq!(o.describe(), "far: up to date (1.2.3)");
        let mut o = Outcome::new("far", "updated", None);
        (o.from, o.to) = (Some("1".into()), Some("2".into()));
        o.restart = Some(Restarted { restarted: 2, ..Default::default() });
        assert_eq!(o.describe(), "far: updated 1 -> 2; restarted 2 agents");
        assert!(o.ok());
        o.restart = Some(Restarted { failed: 1, ..Default::default() });
        assert!(!o.ok());
    }
}
