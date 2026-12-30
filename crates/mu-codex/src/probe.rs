//! Lazy binary resolution and zero-token readiness / model discovery probe for `codex app-server`.

use crate::client::{Client, SpawnOpts};
use crate::protocol::{AccountInfo, ModelInfo};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

const PROBE_TIMEOUT: Duration = Duration::from_secs(20);

/// Result of probing Codex app-server readiness on the current host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Readiness {
    NotInstalled { command: String },
    NotAuthenticated { path: PathBuf, version: String, detail: String },
    Ready { path: PathBuf, version: String, account: Option<AccountInfo>, models: Vec<ModelInfo> },
    Error { path: Option<PathBuf>, message: String },
}

/// Resolve the Codex CLI executable path.
pub fn resolve_command(configured: Option<&str>, config_base_dir: &Path) -> Option<PathBuf> {
    if let Some(raw) = configured.map(str::trim).filter(|s| !s.is_empty()) {
        let p = Path::new(raw);
        if p.is_absolute() {
            return p.is_file().then(|| p.to_path_buf());
        }
        if raw.contains(std::path::MAIN_SEPARATOR) || raw.contains('/') {
            let joined = config_base_dir.join(p);
            return joined.is_file().then_some(joined);
        }
        return find_on_path(raw);
    }
    find_on_path("codex")
}

fn find_on_path(program: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(program);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Probe `codex app-server` via `initialize` + `account/read` + `model/list`, consuming zero prompt tokens.
pub async fn probe_readiness(
    configured_command: Option<&str>,
    config_base_dir: &Path,
    fetch_models: bool,
) -> Readiness {
    let display_cmd = configured_command.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("codex").to_string();
    let Some(path) = resolve_command(configured_command, config_base_dir) else {
        return Readiness::NotInstalled { command: display_cmd };
    };

    let mut opts = SpawnOpts::new(path.clone(), std::env::temp_dir());
    opts.init_timeout = PROBE_TIMEOUT;
    opts.request_timeout = PROBE_TIMEOUT;

    let client = match Client::spawn(opts).await {
        Ok(c) => c,
        Err(e) => {
            return Readiness::Error { path: Some(path), message: format!("app-server initialize failed: {e:#}") };
        }
    };
    let version = client.init().version();
    let handle = client.handle();

    let acct = match handle.account_read().await {
        Ok(a) => a,
        Err(e) => {
            let _ = client.close().await;
            return Readiness::Error { path: Some(path), message: format!("account/read failed: {e}") };
        }
    };
    if acct.account.is_none() && acct.requires_openai_auth {
        let _ = client.close().await;
        return Readiness::NotAuthenticated {
            path,
            version,
            detail: "Not signed in to Codex. Run `codex login` to authenticate.".into(),
        };
    }

    let models = if fetch_models {
        match handle.model_list(false).await {
            Ok(list) => list,
            Err(e) => {
                let _ = client.close().await;
                return Readiness::Error { path: Some(path), message: format!("model/list failed: {e}") };
            }
        }
    } else {
        Vec::new()
    };

    let _ = client.close().await;
    Readiness::Ready { path, version, account: acct.account, models }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_missing_absolute_returns_none() {
        assert!(resolve_command(Some("/nonexistent-mu-codex-binary"), Path::new("/tmp")).is_none());
    }
}
