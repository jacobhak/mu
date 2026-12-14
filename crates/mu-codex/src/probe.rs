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

impl Readiness {
    /// What `/login codex` tells the user: `Ok` is the notice, `Err` the error.
    pub fn report(&self) -> Result<String, String> {
        match self {
            Self::Ready { path, version, account, models } => {
                let acct = account
                    .as_ref()
                    .and_then(|a| a.email.as_deref().or(a.plan_type.as_deref()))
                    .map(|s| format!(" · {s}"))
                    .unwrap_or_default();
                Ok(format!(
                    "Codex ready ({version} at {}{acct}, {} models). Pick a `codex/…` model in /model.",
                    path.display(),
                    models.len()
                ))
            }
            Self::NotInstalled { command } => Err(format!(
                "Codex CLI `{command}` not found. Install `@openai/codex` or set `[codex] command` in config.toml."
            )),
            Self::NotAuthenticated { path, version, detail } => {
                Err(format!("Codex {version} at {}: {detail}", path.display()))
            }
            Self::Error { path, message } => {
                let where_ = path.as_ref().map(|p| format!(" ({})", p.display())).unwrap_or_default();
                Err(format!("Codex probe failed{where_}: {message}"))
            }
        }
    }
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
    fn report_formats_each_state() {
        let path = PathBuf::from("/bin/codex");
        let acct = AccountInfo {
            account_type: "chatgpt".into(),
            email: Some("a@b.com".into()),
            plan_type: Some("pro".into()),
            workspace_name: None,
        };
        let ready =
            Readiness::Ready { path: path.clone(), version: "0.177.4".into(), account: Some(acct), models: Vec::new() };
        assert_eq!(
            ready.report(),
            Ok("Codex ready (0.177.4 at /bin/codex · a@b.com, 0 models). Pick a `codex/…` model in /model.".into())
        );
        assert!(Readiness::NotInstalled { command: "codex".into() }.report().is_err());
        assert!(
            Readiness::NotAuthenticated { path: path.clone(), version: "0.177.4".into(), detail: "sign in".into() }
                .report()
                .is_err()
        );
        assert!(Readiness::Error { path: Some(path), message: "boom".into() }.report().is_err());
    }

    #[test]
    fn resolve_missing_absolute_returns_none() {
        assert!(resolve_command(Some("/nonexistent-mu-codex-binary"), Path::new("/tmp")).is_none());
    }
}
