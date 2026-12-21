//! `list`, `check` and `rows`.

mod watch;

use super::config;
use super::host::{AgentInfo, ClientInfo, Remote};
use super::manage::ANSWER_TIMEOUT;
use anyhow::{Result, bail};
use mu_base::contracts::{SOURCES as SOURCES_CONTRACT, SOURCES_ENV};
use serde_json::{Value, json};
use std::path::Path;

pub fn list() -> Result<i32> {
    let remotes = config::load();
    if remotes.is_empty() {
        println!(
            "no remotes configured: add [remote.NAME] with a host to {}",
            mu_common::paths::Home::from_env().config_path().display()
        );
        return Ok(0);
    }
    std::thread::scope(|s| -> Result<()> {
        let queries: Vec<_> = remotes.values().map(|r| s.spawn(move || r.list(Some(ANSWER_TIMEOUT)))).collect();
        println!("NAME\tHOST\tANSWERS");
        for (r, query) in remotes.values().zip(queries) {
            let answer = match query.join().map_err(|_| anyhow::anyhow!("listing {} panicked", r.name))? {
                Ok(_) => "yes".to_string(),
                Err(e) => format!("no: {}", format!("{e:#}").lines().next().unwrap_or_default()),
            };
            println!("{}\t{}\t{answer}", r.name, r.host);
        }
        Ok(())
    })?;
    Ok(0)
}

pub fn check(name: &str) -> Result<i32> {
    let remotes = config::load();
    let remote = config::pick(&remotes, name)?;
    let agents = remote.list(Some(ANSWER_TIMEOUT))?;
    println!("{name} ({}): list ok, {} agents", remote.host, agents.len());
    Ok(0)
}

fn connection(c: &ClientInfo, list: bool) -> Value {
    let mut v = json!({"host": c.host, "since": c.since});
    if list {
        v["observer"] = json!(c.observer);
    }
    if let Some(id) = &c.client_id {
        v["client_id"] = json!(id);
    }
    v
}

/// One session-source row (sources contract 2): the agent's fields plus `host`, `hint`, and `attach`, `helper`,
/// `stop`, `cancel` and `notify` as argument vectors, which mu runs without a shell, so an id never reaches one.
/// `state_key` is the key file `mu --attach` unlocks the agent with, only when the remote's config names one.
fn row(remote: &str, exe: &Path, a: &AgentInfo, state_key: Option<&Path>) -> Value {
    let exe = exe.to_string_lossy();
    let mut v = json!({
        "id": a.id,
        "cwd": a.cwd,
        "started": a.started,
        "title": a.title,
        "client": a.client.as_ref().map(|c| connection(c, false)),
        "clients": a.clients.as_ref().map(|cs| cs.iter().map(|c| connection(c, true)).collect::<Vec<_>>()),
        "waiting": a.waiting,
        "locked": a.locked,
        "running": a.running,
        "version": a.version,
        "stale": a.stale,
        "host": remote,
        "hint": format!("mu remote open {remote} --resume {}", a.id),
        "attach": [exe, "remote", "connect", remote, a.id],
        "helper": [exe, "remote", "helper", remote, a.id],
        "stop": [exe, "remote", "stop", remote, a.id],
        "cancel": [exe, "remote", "cancel", remote, a.id],
        "notify": [exe, "remote", "notify", remote, a.id, "-"],
    });
    if let Some(k) = state_key {
        v["state_key"] = json!(k.to_string_lossy());
    }
    v
}

/// Refuses a mu that offers another sources contract number than this program speaks.
fn check_contract(offered: Option<&str>) -> Result<()> {
    match offered {
        Some(n) if n != SOURCES_CONTRACT.to_string() => {
            bail!("mu remote rows speaks sources contract {SOURCES_CONTRACT}; this mu offers {n}")
        }
        _ => Ok(()),
    }
}

/// Publish this capability line only after a successful listing: consumers use `list_complete` to infer absence.
fn target(remote: &str, exe: &Path, stale_agents: usize) -> Value {
    let exe = exe.to_string_lossy();
    json!({
        "remote": remote,
        "host": [exe, "remote", "host", remote],
        "new": [exe, "remote", "new", remote],
        "update": [exe, "remote", "update", remote],
        "status": [exe, "remote", "status", remote, "--json"],
        "stale_agents": stale_agents,
        "list_complete": true,
    })
}

pub(crate) fn started_row(remote: &Remote, id: &str) -> Result<Value> {
    let key = remote.state_key.as_ref().map(|_| remote.state_key_path());
    Ok(row(&remote.name, &std::env::current_exe()?, &AgentInfo { id: id.into(), ..Default::default() }, key.as_deref()))
}

fn lines_of(remote: &Remote, exe: &Path) -> Vec<Value> {
    let name = &remote.name;
    let Ok(found) = remote.list(Some(ANSWER_TIMEOUT)) else {
        return vec![json!({"remote": name, "list_failed": true})];
    };
    let key = remote.state_key.as_ref().map(|_| remote.state_key_path());
    let agents = found.iter().filter(|a| a.is_agent());
    let stale = agents.clone().filter(|a| a.stale).count();
    let mut out = vec![target(name, exe, stale)];
    out.extend(agents.map(|a| row(name, exe, a, key.as_deref())));
    out
}

pub fn rows(name: Option<&str>, watch: bool) -> Result<i32> {
    check_contract(std::env::var(SOURCES_ENV).ok().as_deref())?;
    let cfg = config::load();
    let exe = std::env::current_exe()?;
    if watch || matches!(std::env::var("MU_SOURCES_WATCH").as_deref(), Ok("1")) {
        return watch::run(cfg, name, &exe);
    }
    let chosen = config::chosen(&cfg, name)?;
    let found: Vec<Vec<Value>> = std::thread::scope(|s| {
        let handles: Vec<_> = chosen.into_iter().map(|r| s.spawn(|| lines_of(r, &exe))).collect();
        handles.into_iter().map(|h| h.join().unwrap_or_default()).collect()
    });
    for v in found.into_iter().flatten() {
        println!("{v}");
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_sources_contract_is_refused() {
        assert!(check_contract(None).is_ok() && check_contract(Some("2")).is_ok());
        let e = check_contract(Some("3")).unwrap_err().to_string();
        assert_eq!(e, "mu remote rows speaks sources contract 2; this mu offers 3");
    }

    #[test]
    fn a_row_passes_on_every_connection_the_agent_lists() {
        let line = json!({
            "id": "x",
            "client": {"host": "laptop", "since": 6, "client_id": "aec079de-bbeb-44a7-a5c9-222302358bea"},
            "clients": [
                {"host": "laptop", "since": 6, "client_id": "aec079de-bbeb-44a7-a5c9-222302358bea"},
                {"host": "laptop", "since": 7, "observer": true, "client_id": "9914d06b-13b6-4871-9c6c-459adf893569"},
                {"host": "laptop", "since": 8, "observer": true},
            ],
        });
        let agent = serde_json::from_value(line.clone()).unwrap();
        let v = row("far", Path::new("/m"), &agent, None);
        assert_eq!(v["client"], line["client"]);
        let mut clients = line["clients"].clone();
        clients[0]["observer"] = json!(false);
        assert_eq!(v["clients"], clients);
        let none = AgentInfo { id: "y".into(), clients: Some(Vec::new()), ..Default::default() };
        assert_eq!(row("far", Path::new("/m"), &none, None)["clients"], json!([]), "nobody connected is said");
    }
}
