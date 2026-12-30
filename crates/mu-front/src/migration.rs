//! Relay session snapshots between host streams without a host-to-host connection.
#[cfg(feature = "local-host")]
mod link;
#[cfg(feature = "local-host")]
use crate::host::sessions::{LiveRow, NewAgentArgs, start_on_remote};
#[cfg(feature = "local-host")]
use anyhow::Context;
use anyhow::{Result, ensure};
#[cfg(feature = "local-host")]
use link::Peer;
#[cfg(feature = "local-host")]
use mu_common::paths::Home;
#[cfg(feature = "local-host")]
use serde_json::json;

pub const METHOD: &str = "session_move";
pub const WIRE: u32 = 34;

pub fn validate(source: &str, id: &str, destination: &str) -> Result<()> {
    for name in [source, destination] {
        ensure!(
            !name.is_empty()
                && !name.starts_with('-')
                && name.bytes().all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)),
            "expected a trusted remote name or local"
        );
    }
    ensure!(source != destination, "already on {source}");
    ensure!(!id.is_empty() && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-'), "expected a session id");
    Ok(())
}

/// The caller releases its source session before entering here. Run on a Tokio LocalSet.
#[cfg(feature = "local-host")]
pub async fn relocate(home: Home, source: String, id: String, destination: String) -> Result<LiveRow> {
    validate(&source, &id, &destination)?;
    let launch = if destination == "local" { None } else { Some(link::target(&home, &destination).await?) };
    let mut dst = Peer::open(&home, &destination).await.with_context(|| format!("connecting to {destination}"))?;
    let mut src = Peer::open(&home, &source).await.with_context(|| format!("connecting to {source}"))?;
    let version = dst.call(json!({"op":"begin","id":id})).await.context("checking destination")?;
    let meta = src
        .call(json!({"op":"export","id":id,"version":version}))
        .await
        .context("exporting session and Git workspace")?;
    let chunks = meta["chunks"].as_u64().context("missing chunk count")?;
    ensure!((1..=1024).contains(&chunks), "invalid move size");
    for index in 0..chunks {
        let data = src.call(json!({"op":"read","index":index})).await?;
        dst.call(json!({"op":"write","index":index,"data":data})).await?;
    }
    let result = dst.call(json!({"op":"install","meta":meta})).await.context("installing session and Git workspace")?;
    let cwd = result.as_str().context("missing destination directory")?;
    let start = async {
        let row: LiveRow = if let Some(argv) = launch {
            let args = NewAgentArgs {
                remote: destination.clone(),
                args: vec!["--dir".into(), cwd.into(), "--resume".into(), id.clone()],
            };
            start_on_remote(&home, Some(argv), args, home.dir()).await.map_err(anyhow::Error::msg)?.0
        } else {
            serde_json::from_value(dst.call(json!({"op":"start"})).await?)?
        };
        ensure!(row.agent_id() == id && row.attach.is_some(), "destination did not return the moved agent");
        dst.call(json!({"op":"verify"})).await?;
        Ok::<_, anyhow::Error>(row)
    }
    .await;
    let start = match start {
        Ok(row) => row,
        Err(error) => {
            if dst.call(json!({"op":"rollback"})).await.is_ok() {
                return Err(error.context(format!(
                    "could not start {id} on {destination}; destination copy archived, retry from {source}"
                )));
            }
            return Err(error.context(format!("session {id} copied to {destination} ({cwd}); source not archived, check destination agent before resuming")));
        }
    };
    src.call(json!({"op":"archive"})).await.with_context(|| {
        format!("session {id} running on {destination}; could not confirm archive on {source}, do not resume both")
    })?;
    Ok(start)
}

/// Check that a named destination advertises both a trusted host stream and an agent start command.
/// Does not connect to the host stream or reserve the destination.
#[cfg(feature = "local-host")]
pub async fn check_destination(home: &Home, name: &str) -> Result<()> {
    if name != "local" {
        link::target(home, name).await?;
    }
    Ok(())
}
