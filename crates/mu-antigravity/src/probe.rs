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

impl Readiness {
    /// What `/login antigravity` tells the user: `Ok` is the notice, `Err` the error.
    pub fn report(&self) -> Result<String, String> {
        match self {
            Self::Ready { path, version, tier, models } => {
                let tier_note = tier.as_ref().map(|t| format!(" · {}", t.name)).unwrap_or_default();
                Ok(format!(
                    "Antigravity ready ({version} at {}{tier_note}, {} models). Pick an `antigravity/…` model in /switch.",
                    path.display(),
                    models.len()
                ))
            }
            Self::NotInstalled { command } => Err(format!(
                "Antigravity CLI `{command}` not found. Install Antigravity or set `[antigravity] command` in config.toml."
            )),
            Self::NotAuthenticated { path, version, detail } => {
                Err(format!("Antigravity {version} at {}: {detail}", path.display()))
            }
            Self::Error { path, message } => {
                let where_ = path.as_ref().map(|p| format!(" ({})", p.display())).unwrap_or_default();
                Err(format!("Antigravity probe failed{where_}: {message}"))
            }
        }
    }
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
    fn the_report_words_each_readiness() {
        let path = PathBuf::from("/bin/agy");
        let tier = TierInfo { name: "Pro".into(), id: "pro".into(), upgrade_uri: None };
        let ready =
            Readiness::Ready { path: path.clone(), version: "1.2".into(), tier: Some(tier), models: Vec::new() };
        assert_eq!(
            ready.report(),
            Ok("Antigravity ready (1.2 at /bin/agy · Pro, 0 models). Pick an `antigravity/…` model in /switch.".into())
        );
        let plain = Readiness::Ready { path: path.clone(), version: "1.2".into(), tier: None, models: Vec::new() };
        assert_eq!(
            plain.report(),
            Ok("Antigravity ready (1.2 at /bin/agy, 0 models). Pick an `antigravity/…` model in /switch.".into())
        );
        assert_eq!(
            Readiness::NotInstalled { command: "antigravity".into() }.report(),
            Err("Antigravity CLI `antigravity` not found. Install Antigravity or set `[antigravity] command` in config.toml.".into())
        );
        let anon = Readiness::NotAuthenticated { path: path.clone(), version: "1.2".into(), detail: "sign in".into() };
        assert_eq!(anon.report(), Err("Antigravity 1.2 at /bin/agy: sign in".into()));
        let broke = Readiness::Error { path: Some(path), message: "boom".into() };
        assert_eq!(broke.report(), Err("Antigravity probe failed (/bin/agy): boom".into()));
        assert_eq!(
            Readiness::Error { path: None, message: "boom".into() }.report(),
            Err("Antigravity probe failed: boom".into())
        );
    }

    #[test]
    fn resolve_missing_absolute_returns_none() {
        let missing = "/nonexistent-mu-antigravity-binary-path";
        assert!(resolve_command(Some(missing), Path::new("/tmp")).is_none());
    }
}
