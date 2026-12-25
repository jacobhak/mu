use std::collections::HashSet;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;
use serde_json::Value;
use tokio::time::timeout;

use crate::{Host, MobileClient, MobileError, failed, ssh};

const CHECK_WAIT: Duration = Duration::from_secs(45);
const INSTALL_WAIT: Duration = Duration::from_secs(15 * 60);
const RESTART_WAIT: u64 = 0;
const RESTART_TIMEOUT: Duration = Duration::from_secs(120);

const RUNTIMES: [(&str, Option<&str>); 4] =
    [("mu", None), ("Claude Code", Some("claude")), ("Codex", Some("codex")), ("Antigravity", Some("antigravity"))];

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct SoftwareItem {
    pub name: String,
    pub runtime: Option<String>,
    pub detail: String,
    pub available: bool,
}

#[derive(uniffi::Object)]
pub struct HostUpdate {
    items: Vec<SoftwareItem>,
    host: Weak<Host>,
    used: Mutex<HashSet<Option<String>>>,
}

#[uniffi::export]
impl HostUpdate {
    pub fn items(&self) -> Vec<SoftwareItem> {
        self.items.clone()
    }

    pub fn available_count(&self) -> u32 {
        self.items.iter().filter(|item| item.available).count() as u32
    }

    pub fn summary(&self) -> String {
        match self.available_count() {
            0 => "All software is up to date".into(),
            1 => "1 update available".into(),
            n => format!("{n} updates available"),
        }
    }
}

fn release_label(tag: &str) -> &str {
    if let Some((date, sha)) = tag.strip_prefix("mu-").and_then(|s| s.split_once('-'))
        && date.len() == 8
        && date.bytes().all(|b| b.is_ascii_digit())
        && sha.len() == 40
        && sha.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return &tag[..tag.len() - sha.len() + mu_base::git::short_sha(sha).len()];
    }
    tag
}

fn parse_items(status: &Value) -> Result<Vec<SoftwareItem>> {
    let Some(update) = status.get("update").filter(|v| v.is_object()) else {
        bail!("Unreadable host update status");
    };
    let Some(mu_state) = update["status"].as_str() else {
        bail!("Unreadable host update status");
    };
    if mu_state == "available" && update["tag"].as_str().is_none_or(|t| t.trim().is_empty()) {
        bail!("The available release has no tag");
    }

    let mut items = Vec::new();
    for (name, runtime) in RUNTIMES {
        let info = match runtime {
            None => update,
            Some(key) => {
                let Some(v) = status["runtimes"].get(key) else { continue };
                v
            }
        };
        let version =
            if runtime.is_some() { &info["version"] } else { &status["version"] }.as_str().unwrap_or("Unknown");
        let latest = info[if runtime.is_some() { "latest" } else { "tag" }].as_str().filter(|s| !s.trim().is_empty());
        let (version, latest) = if runtime.is_none() {
            let version = version.split_once(" oh-my-pi crates ").map_or(version, |(mu, _)| mu);
            (release_label(version), latest.map(release_label))
        } else {
            (version, latest)
        };
        let state = info["status"].as_str();
        let detail = match (state, latest) {
            (Some("available"), Some(v)) => format!("{version} → {v}"),
            (Some("up_to_date"), _) => format!("{version} · Up to date"),
            (Some("dev"), _) => format!("{version} · Development build"),
            (Some("no_releases"), _) => "No releases have been published yet".into(),
            _ => {
                info["reason"].as_str().or(status["error"].as_str()).unwrap_or("Could not check for updates").to_owned()
            }
        };
        items.push(SoftwareItem {
            name: name.to_owned(),
            runtime: runtime.map(str::to_owned),
            detail,
            available: state == Some("available") && latest.is_some(),
        });
    }
    Ok(items)
}

async fn run(host: &Host, command: &str, wait: Duration) -> Result<ssh::CommandOutput> {
    timeout(wait, host.connection.run_status(command))
        .await
        .map_err(|_| anyhow!("the command timed out after {}s", wait.as_secs()))?
}

async fn check(host: &Arc<Host>) -> Result<Arc<HostUpdate>> {
    let command = format!("{} update --check --json", ssh::mu(&host.profile)?);
    let out = run(host, &command, CHECK_WAIT).await?;
    let parsed = serde_json::from_slice::<Value>(&out.stdout);
    // `mu update --check --json` can exit 1 after reporting an unknown result and its reason.
    if !(out.status == Some(1) && matches!(&parsed, Ok(v) if v["update"]["status"].as_str() == Some("unknown"))) {
        out.exit_result()?;
    }
    let status = parsed.context("Unreadable host update status")?;
    let items = parse_items(&status)?;
    Ok(Arc::new(HostUpdate { items, host: Arc::downgrade(host), used: Mutex::default() }))
}

#[derive(Deserialize)]
struct RestartRow {
    id: String,
    status: String,
    #[serde(default)]
    reason: Option<String>,
}

fn restart_summary(out: ssh::CommandOutput) -> Result<String> {
    let (mut restarted, mut busy, mut waiting, mut failed) = (0, 0, 0, 0);
    let stdout = String::from_utf8_lossy(&out.stdout);
    for line in stdout.lines().filter(|line| !line.trim().is_empty()) {
        let row: RestartRow = serde_json::from_str(line).context("Unreadable agent restart result")?;
        if row.id.is_empty() {
            bail!("Agent restart result has no ID");
        }
        match row.status.as_str() {
            "restarted" => restarted += 1,
            "skipped_waiting" => waiting += 1,
            "failed" if row.reason.as_deref().is_some_and(|r| r.starts_with("still busy")) => busy += 1,
            _ => failed += 1,
        }
    }
    let plural = if restarted == 1 { "" } else { "s" };
    let mut summary = format!("Restarted {restarted} stale agent{plural}");
    if busy > 0 {
        summary.push_str(&format!(", {busy} busy (restart when idle)"));
    }
    if waiting > 0 {
        summary.push_str(&format!(", {waiting} waiting for an answer (left paused)"));
    }
    if failed > 0 {
        summary.push_str(&format!(", {failed} failed"));
    }
    if let Err(error) = out.exit_result()
        && (busy + failed == 0 || out.status != Some(1))
    {
        if restarted + busy + waiting + failed == 0 {
            return Err(error);
        }
        bail!("{summary}; {error}");
    }
    if failed > 0 {
        bail!("{summary}");
    }
    Ok(summary)
}

async fn install_item(host: &Host, runtime: Option<&str>) -> Result<String> {
    let mu = ssh::mu(&host.profile)?;
    match runtime {
        Some(name) => {
            run(host, &format!("{mu} update --runtime {name}"), INSTALL_WAIT)
                .await
                .and_then(|out| out.exit_result())
                .with_context(|| format!("{name} update did not complete successfully"))?;
            Ok("Updater finished · Check again to verify".into())
        }
        None => {
            run(host, &format!("{mu} update"), INSTALL_WAIT)
                .await
                .and_then(|out| out.exit_result())
                .context("mu update did not complete successfully; agent restart was not run")?;
            Ok("Updated".into())
        }
    }
}

async fn restart_stale(host: &Host) -> Result<String> {
    let mu = ssh::mu(&host.profile)?;
    run(host, &format!("{mu} agent restart --stale --wait {RESTART_WAIT} --json"), RESTART_TIMEOUT)
        .await
        .and_then(restart_summary)
        .context("mu update completed, but restarting stale agents did not complete successfully")
}

#[uniffi::export]
impl MobileClient {
    pub fn check_host_update(&self) -> Result<Arc<HostUpdate>, MobileError> {
        self.block(check(&self.host()?))
    }

    /// The confirmation belongs to the exact host selection that produced it, not to the next connection.
    pub fn install_host_software(
        &self,
        update: Arc<HostUpdate>,
        runtime: Option<String>,
    ) -> Result<String, MobileError> {
        let host = self.host()?;
        if !Weak::ptr_eq(&update.host, &Arc::downgrade(&host)) {
            return Err(failed("The host connection changed. Check for updates again."));
        }
        if let Some(name) = runtime.as_deref()
            && !matches!(name, "claude" | "codex" | "antigravity")
        {
            return Err(failed(format!("Unsupported runtime: {name}")));
        }
        if !update.items.iter().any(|item| item.runtime == runtime && item.available) {
            return Err(failed("No update is available to install"));
        }
        if !update.used.lock().map_err(|_| failed("update lock poisoned"))?.insert(runtime.clone()) {
            return Err(failed("This update check was already used. Check for updates again."));
        }
        let installed = self.block(install_item(&host, runtime.as_deref()));
        if runtime.is_none() {
            // The new mu may have lifecycle state.
            host.predates_lifecycle.store(false, std::sync::atomic::Ordering::Relaxed);
        }
        installed
    }

    /// Restarts idle agents on an older build immediately; busy agents keep running and waiting agents stay paused.
    pub fn restart_stale_agents(&self) -> Result<String, MobileError> {
        let host = self.host()?;
        self.block(restart_stale(&host))
    }
}
