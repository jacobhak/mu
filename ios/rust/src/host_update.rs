use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;
use tokio::time::timeout;

use crate::{Host, MobileClient, MobileError, failed, ssh};

// Match `mu remote update`: check, install, and allow time to replace agents after the busy wait.
const CHECK_WAIT: Duration = Duration::from_secs(45);
const INSTALL_WAIT: Duration = Duration::from_secs(15 * 60);
const RESTART_WAIT: u64 = 600;
const RESTART_TIMEOUT: Duration = Duration::from_secs(RESTART_WAIT + 120);

#[derive(uniffi::Object)]
pub struct HostUpdate {
    version: String,
    tag: Option<String>,
    message: String,
    host: Weak<Host>,
    used: AtomicBool,
}

#[uniffi::export]
impl HostUpdate {
    pub fn version(&self) -> String {
        self.version.clone()
    }

    pub fn tag(&self) -> Option<String> {
        self.tag.clone()
    }

    pub fn message(&self) -> String {
        self.message.clone()
    }
}

#[derive(Deserialize)]
struct Check {
    version: String,
    update: Update,
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Update {
    Available { tag: String },
    UpToDate,
    Dev,
    NoReleases,
    Unknown { reason: String },
}

impl Check {
    fn into_update(self, host: &Arc<Host>) -> Result<Arc<HostUpdate>> {
        let (tag, message) = match self.update {
            Update::Available { tag } if tag.trim().is_empty() => bail!("The available release has no tag"),
            Update::Available { tag } => (Some(tag), "Update available".into()),
            Update::UpToDate => (None, "mu is up to date".into()),
            Update::Dev => (None, "This development build cannot be compared with releases".into()),
            Update::NoReleases => (None, "No releases have been published yet".into()),
            Update::Unknown { reason } => (None, format!("Could not check for updates: {reason}")),
        };
        Ok(Arc::new(HostUpdate {
            version: self.version,
            tag,
            message,
            host: Arc::downgrade(host),
            used: AtomicBool::new(false),
        }))
    }
}

async fn run(host: &Host, command: &str, wait: Duration) -> Result<ssh::CommandOutput> {
    timeout(wait, host.connection.run_status(command))
        .await
        .map_err(|_| anyhow!("the command timed out after {}s", wait.as_secs()))?
}

async fn check(host: &Arc<Host>) -> Result<Arc<HostUpdate>> {
    let command = format!("{} update --check --json", ssh::mu(&host.profile)?);
    let out = run(host, &command, CHECK_WAIT).await?;
    let parsed = serde_json::from_slice::<Check>(&out.stdout);
    // `mu update --check --json` can exit 1 after reporting an unknown result and its reason.
    if !(out.status == Some(1) && matches!(&parsed, Ok(Check { update: Update::Unknown { .. }, .. }))) {
        out.exit_result()?;
    }
    parsed.context("Unreadable host update status")?.into_update(host)
}

#[derive(Deserialize)]
struct RestartRow {
    id: String,
    status: String,
}

fn restart_summary(out: ssh::CommandOutput) -> Result<String> {
    let (mut restarted, mut waiting, mut failed) = (0, 0, 0);
    let stdout = String::from_utf8_lossy(&out.stdout);
    for line in stdout.lines().filter(|line| !line.trim().is_empty()) {
        let row: RestartRow = serde_json::from_str(line).context("Unreadable agent restart result")?;
        if row.id.is_empty() {
            bail!("Agent restart result has no ID");
        }
        match row.status.as_str() {
            "restarted" => restarted += 1,
            "skipped_waiting" => waiting += 1,
            _ => failed += 1,
        }
    }
    let plural = if restarted == 1 { "" } else { "s" };
    let mut summary = format!("Restarted {restarted} stale agent{plural}");
    if waiting > 0 {
        summary.push_str(&format!(", {waiting} waiting for an answer (left paused)"));
    }
    if failed > 0 {
        summary.push_str(&format!(", {failed} failed"));
    }
    if let Err(error) = out.exit_result()
        && (failed == 0 || out.status != Some(1))
    {
        if restarted + waiting + failed == 0 {
            return Err(error);
        }
        bail!("{summary}; {error}");
    }
    if failed > 0 {
        bail!("{summary}");
    }
    Ok(summary)
}

async fn install(host: &Host) -> Result<String> {
    let mu = ssh::mu(&host.profile)?;
    run(host, &format!("{mu} update"), INSTALL_WAIT)
        .await
        .and_then(|out| out.exit_result())
        .context("mu update did not complete successfully; agent restart was not run")?;
    let summary = run(host, &format!("{mu} agent restart --stale --wait {RESTART_WAIT} --json"), RESTART_TIMEOUT)
        .await
        .and_then(restart_summary)
        .context("mu update completed, but restarting stale agents did not complete successfully")?;
    Ok(format!("mu update completed. {summary}."))
}

#[uniffi::export]
impl MobileClient {
    pub fn check_host_update(&self) -> Result<Arc<HostUpdate>, MobileError> {
        self.block(check(&self.host()?))
    }

    /// The confirmation belongs to the exact host selection that produced it, not to the next connection.
    pub fn install_host_update(&self, update: Arc<HostUpdate>) -> Result<String, MobileError> {
        let host = self.host()?;
        if !Weak::ptr_eq(&update.host, &Arc::downgrade(&host)) {
            return Err(failed("The host connection changed. Check for updates again."));
        }
        if update.tag.is_none() {
            return Err(failed("No update is available to install"));
        }
        if update.used.swap(true, Ordering::Relaxed) {
            return Err(failed("This update check was already used. Check for updates again."));
        }
        self.block(install(&host))
    }
}
