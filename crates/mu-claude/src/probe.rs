//! Lazy binary resolution, version check, `claude auth status`, and `initialize` model probe.

use crate::client::{Client, SpawnOpts};
use crate::protocol::{MIN_CLAUDE_VERSION, ModelInfo, parse_version, version_supported};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;

const PROBE_TIMEOUT: Duration = Duration::from_secs(15);

/// Result of probing Claude Code readiness on the current host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Readiness {
    NotInstalled { command: String },
    UnsupportedVersion { path: PathBuf, version: String, minimum: String },
    NotAuthenticated { path: PathBuf, version: String, config_dir: Option<PathBuf>, detail: String },
    Ready { path: PathBuf, version: String, config_dir: Option<PathBuf>, auth_method: String, models: Vec<ModelInfo> },
    Error { path: Option<PathBuf>, message: String },
}

impl Readiness {
    /// What `/login claude-code` tells the user: `Ok` is the notice, `Err` the error.
    pub fn report(&self) -> Result<String, String> {
        match self {
            Self::Ready { path, version, config_dir, auth_method, models } => {
                let cfg_note = config_dir.as_ref().map(|d| format!(" · config {}", d.display())).unwrap_or_default();
                Ok(format!(
                    "Claude Code ready ({version} at {}, auth: {auth_method}{cfg_note}, {} models). Pick a `claude-code/…` model in /model.",
                    path.display(),
                    models.len()
                ))
            }
            Self::NotInstalled { command } => Err(format!(
                "Claude Code CLI `{command}` not found. Install Claude Code or set `[claude] command` in config.toml."
            )),
            Self::UnsupportedVersion { path, version, minimum } => {
                Err(format!("Claude Code at {} is {version}; upgrade to >= {minimum}.", path.display()))
            }
            Self::NotAuthenticated { path, version, config_dir, detail } => {
                let cfg_note = config_dir.as_ref().map(|d| format!(" (config {})", d.display())).unwrap_or_default();
                Err(format!("Claude Code {version} at {}{cfg_note}: {detail}", path.display()))
            }
            Self::Error { path, message } => {
                let where_ = path.as_ref().map(|p| format!(" ({})", p.display())).unwrap_or_default();
                Err(format!("Claude Code probe failed{where_}: {message}"))
            }
        }
    }
}

/// Resolve the Claude Code executable path.
///
/// - If `configured` is `Some`:
///   - Absolute path -> used as-is if it exists.
///   - Relative path with a separator (`./claude`, `bin/claude`) -> resolved against `config_base_dir`
///     (never the project cwd).
///   - Bare name (`claude`, `claude-beta`) -> searched on `PATH`.
/// - If `configured` is `None` -> `"claude"` searched on `PATH`.
pub fn resolve_command(configured: Option<&str>, config_base_dir: &Path) -> Option<PathBuf> {
    let raw = configured.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("claude");
    let p = Path::new(raw);
    if p.is_absolute() {
        return p.is_file().then(|| p.to_path_buf());
    }
    if raw.contains(std::path::MAIN_SEPARATOR) || raw.contains('/') {
        let joined = config_base_dir.join(p);
        return joined.is_file().then_some(joined);
    }
    find_on_path(raw)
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

/// Extract the first JSON object from stdout (tolerating trailing control/ANSI bytes).
fn parse_first_json_object(raw: &str) -> Option<Value> {
    let start = raw.find('{')?;
    let mut de = serde_json::Deserializer::from_str(&raw[start..]).into_iter::<Value>();
    de.next()?.ok()
}

/// Probe `claude --version`, `claude auth status`, and optionally `initialize` for the model list.
pub async fn probe_readiness(
    configured_command: Option<&str>,
    config_base_dir: &Path,
    config_dir: Option<&Path>,
    fetch_models: bool,
) -> Readiness {
    let display_cmd = configured_command.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("claude").to_string();
    let Some(path) = resolve_command(configured_command, config_base_dir) else {
        return Readiness::NotInstalled { command: display_cmd };
    };

    // 1. Version check.
    let ver_out = tokio::time::timeout(
        PROBE_TIMEOUT,
        Command::new(&path)
            .arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output(),
    )
    .await;
    let ver_raw = match ver_out {
        Ok(Ok(o)) if o.status.success() => String::from_utf8_lossy(&o.stdout).trim().to_string(),
        Ok(Ok(o)) => {
            let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
            return Readiness::Error {
                path: Some(path),
                message: format!("`--version` failed (exit {:?}): {err}", o.status.code()),
            };
        }
        Ok(Err(e)) => return Readiness::Error { path: Some(path), message: format!("failed to run: {e}") },
        Err(_) => return Readiness::Error { path: Some(path), message: "timed out checking version".into() },
    };

    let Some(parsed_ver) = parse_version(&ver_raw) else {
        return Readiness::Error { path: Some(path), message: format!("unrecognized version output: {ver_raw}") };
    };
    let min_str = format!("{}.{}.{}", MIN_CLAUDE_VERSION.0, MIN_CLAUDE_VERSION.1, MIN_CLAUDE_VERSION.2);
    if !version_supported(parsed_ver) {
        return Readiness::UnsupportedVersion { path, version: ver_raw, minimum: min_str };
    }

    // 2. Auth status check.
    let mut auth_cmd = Command::new(&path);
    auth_cmd.args(["auth", "status"]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(dir) = config_dir {
        auth_cmd.env("CLAUDE_CONFIG_DIR", dir);
    }
    let auth_out = tokio::time::timeout(PROBE_TIMEOUT, auth_cmd.output()).await;
    let auth_json = match auth_out {
        Ok(Ok(o)) => {
            let stdout = String::from_utf8_lossy(&o.stdout);
            parse_first_json_object(&stdout)
        }
        Ok(Err(e)) => {
            return Readiness::Error { path: Some(path), message: format!("failed to run `auth status`: {e}") };
        }
        Err(_) => {
            return Readiness::Error { path: Some(path), message: "timed out checking `auth status`".into() };
        }
    };

    let effective_config_dir =
        config_dir.map(Path::to_path_buf).or_else(|| std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from)).or_else(
            || auth_json.as_ref().and_then(|v| v.get("configDirectory")).and_then(Value::as_str).map(PathBuf::from),
        );

    let logged_in = auth_json.as_ref().and_then(|v| v.get("loggedIn")).and_then(Value::as_bool).unwrap_or(false);
    let auth_method =
        auth_json.as_ref().and_then(|v| v.get("authMethod")).and_then(Value::as_str).unwrap_or("none").to_string();

    // Also allow API-key / cloud env routes if `authMethod` is non-"none" even if `loggedIn` is false.
    let authenticated = logged_in || (auth_method != "none" && !auth_method.is_empty());
    if !authenticated {
        return Readiness::NotAuthenticated {
            path,
            version: ver_raw,
            config_dir: effective_config_dir,
            detail: "Run `claude auth login` to authenticate Claude Code, or set `[claude] config_dir` / `CLAUDE_CONFIG_DIR` for another account.".to_string(),
        };
    }

    // 3. Optional `initialize` model probe (no prompt sent, zero tokens consumed).
    let models = if fetch_models {
        match Client::spawn(probe_opts(path.clone(), config_dir, "haiku")).await {
            Ok(client) => {
                let list = client.models().to_vec();
                let _ = client.close().await;
                list
            }
            Err(e) => {
                return Readiness::Error { path: Some(path), message: format!("initialize probe failed: {e}") };
            }
        }
    } else {
        Vec::new()
    };

    Readiness::Ready { path, version: ver_raw, config_dir: effective_config_dir, auth_method, models }
}

fn probe_opts(path: PathBuf, config_dir: Option<&Path>, model: &str) -> SpawnOpts {
    let mut opts = SpawnOpts::new(path, std::env::temp_dir(), model);
    opts.enable_mu_mcp = false;
    opts.replay_user_messages = false;
    opts.config_dir = config_dir.map(Path::to_path_buf);
    opts.init_timeout = PROBE_TIMEOUT;
    opts.control_timeout = PROBE_TIMEOUT;
    opts
}

/// The context window of `model`, from a short-lived process that is sent no prompt.
pub async fn context_window(path: &Path, config_dir: Option<&Path>, model: &str) -> Option<u32> {
    let client = Client::spawn(probe_opts(path.to_path_buf(), config_dir, model)).await.ok()?;
    let window = client.handle().context_window().await;
    let _ = client.close().await;
    window
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_report_words_each_readiness() {
        let path = PathBuf::from("/bin/claude");
        let ready = Readiness::Ready {
            path: path.clone(),
            version: "2.1.0".into(),
            config_dir: Some(PathBuf::from("/cfg")),
            auth_method: "claude.ai".into(),
            models: Vec::new(),
        };
        assert_eq!(
            ready.report(),
            Ok("Claude Code ready (2.1.0 at /bin/claude, auth: claude.ai · config /cfg, 0 models). Pick a `claude-code/…` model in /model.".into())
        );
        assert_eq!(
            Readiness::NotInstalled { command: "claude".into() }.report(),
            Err("Claude Code CLI `claude` not found. Install Claude Code or set `[claude] command` in config.toml."
                .into())
        );
        let old = Readiness::UnsupportedVersion { path: path.clone(), version: "1.0".into(), minimum: "2.0".into() };
        assert_eq!(old.report(), Err("Claude Code at /bin/claude is 1.0; upgrade to >= 2.0.".into()));
        let anon = Readiness::NotAuthenticated {
            path: path.clone(),
            version: "2.1.0".into(),
            config_dir: Some(PathBuf::from("/cfg")),
            detail: "not logged in".into(),
        };
        assert_eq!(anon.report(), Err("Claude Code 2.1.0 at /bin/claude (config /cfg): not logged in".into()));
        let broke = Readiness::Error { path: Some(path), message: "boom".into() };
        assert_eq!(broke.report(), Err("Claude Code probe failed (/bin/claude): boom".into()));
        assert_eq!(
            Readiness::Error { path: None, message: "boom".into() }.report(),
            Err("Claude Code probe failed: boom".into())
        );
    }

    #[test]
    fn parses_noisy_auth_json() {
        let raw = "{\r\n\"loggedIn\":true,\r\n\"authMethod\":\"claude.ai\"\r\n}\r\nB ";
        let v = parse_first_json_object(raw).expect("json");
        assert_eq!(v["loggedIn"], true);
        assert_eq!(v["authMethod"], "claude.ai");
    }

    #[tokio::test]
    async fn not_authenticated_reports_config_dir_and_override_hint() {
        let dir = mu_testutil::tmp();
        let fake = dir.join("fake-claude");
        let cfg_dir = dir.join("claude-cfg");
        mu_testutil::write_executable(
            &fake,
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo '2.1.337 (Claude Code)'; else echo '{\"loggedIn\":false,\"authMethod\":\"none\",\"configDirectory\":\"/fallback\"}'; fi\n",
        );

        let res = probe_readiness(Some(fake.to_str().unwrap()), &dir, Some(&cfg_dir), false).await;
        match res {
            Readiness::NotAuthenticated { config_dir, detail, .. } => {
                assert_eq!(config_dir, Some(cfg_dir));
                assert!(detail.contains("[claude] config_dir"), "{detail}");
                assert!(detail.contains("CLAUDE_CONFIG_DIR"), "{detail}");
            }
            other => panic!("expected NotAuthenticated, got {other:?}"),
        }
    }
}
