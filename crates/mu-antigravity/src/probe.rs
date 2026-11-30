//! Lazy binary resolution and zero-token readiness / model discovery probe for `antigravity acp`.

use crate::client::{Client, RpcCallError, SpawnOpts};
use crate::protocol::{ModelInfo, TierInfo, is_auth_error};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

const PROBE_TIMEOUT: Duration = Duration::from_secs(20);

/// Result of probing Antigravity ACP readiness on the current host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Readiness {
    NotInstalled { command: String },
    NotAuthenticated { path: PathBuf, version: String, detail: String },
    Ready { path: PathBuf, version: String, tier: Option<TierInfo>, models: Vec<ModelInfo> },
    Error { path: Option<PathBuf>, message: String },
}

/// Resolve the Antigravity CLI executable path.
///
/// - If `configured` is `Some`:
///   - Absolute path -> used as-is if it exists.
///   - Relative path with a separator (`./antigravity`, `bin/agy`) -> resolved against `config_base_dir`.
///   - Bare name -> searched on `PATH`.
/// - If `configured` is `None` -> searches `PATH` for `"antigravity"`, then `"agy"`.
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
    find_on_path("antigravity").or_else(|| find_on_path("agy"))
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

/// Probe `antigravity acp` via `initialize` + `session/new` (+ `session/close`), consuming zero prompt tokens.
pub async fn probe_readiness(
    configured_command: Option<&str>,
    config_base_dir: &Path,
    gemini_dir: Option<&Path>,
    app_data_dir: Option<&str>,
    fetch_models: bool,
) -> Readiness {
    let display_cmd = configured_command.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("antigravity").to_string();
    let Some(path) = resolve_command(configured_command, config_base_dir) else {
        return Readiness::NotInstalled { command: display_cmd };
    };

    let mut opts = SpawnOpts::new(path.clone(), std::env::temp_dir());
    opts.gemini_dir = gemini_dir.map(Path::to_path_buf);
    opts.app_data_dir = app_data_dir.map(String::from);
    opts.init_timeout = PROBE_TIMEOUT;
    opts.request_timeout = PROBE_TIMEOUT;

    let client = match Client::spawn(opts).await {
        Ok(c) => c,
        Err(e) => {
            return Readiness::Error { path: Some(path), message: format!("ACP initialize failed: {e:#}") };
        }
    };
    let version = client.init().agent_info.version.clone();
    let handle = client.handle();

    let sess = match handle.session_new(&std::env::temp_dir(), &[], None).await {
        Ok(res) => res,
        Err(RpcCallError::Rpc(err)) if is_auth_error(&err) => {
            let _ = client.close().await;
            return Readiness::NotAuthenticated {
                path,
                version,
                detail: format!("{}. Run `mu auth login antigravity` (or `antigravity` to sign in).", err.message),
            };
        }
        Err(e) => {
            let _ = client.close().await;
            return Readiness::Error { path: Some(path), message: format!("ACP session/new failed: {e}") };
        }
    };

    let _ = handle.session_close(&sess.session_id).await;
    let _ = client.close().await;

    Readiness::Ready {
        path,
        version,
        tier: sess.tier,
        models: if fetch_models { sess.available_models } else { Vec::new() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_missing_absolute_returns_none() {
        let missing = "/nonexistent-mu-antigravity-binary-path";
        assert!(resolve_command(Some(missing), Path::new("/tmp")).is_none());
    }
}
