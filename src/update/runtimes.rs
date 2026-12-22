//! Version checks use the manifests of the native installers. Only the CLI itself installs software.
use anyhow::{Context, Result, bail};
use mu_base::config::Configs;
use mu_common::paths;
use serde_json::{Value, json};
use std::process::{Command, Stdio};
use std::time::Duration;

fn configured(cfg: &Configs, name: &str) -> bool {
    let (provider, enabled) = match name {
        "claude" => ("claude-code/", cfg.mu.claude.enabled),
        "codex" => ("codex/", cfg.mu.codex.enabled),
        "antigravity" => ("antigravity/", cfg.mu.antigravity.enabled),
        _ => return false,
    };
    let models = cfg.models.borrow();
    enabled
        && (paths::load_config().0.get(name).is_some()
            || models
                .sets
                .values()
                .flat_map(|s| s.values())
                .chain(models.models.keys())
                .chain(models.failover.sets.values().flat_map(|s| s.values().flatten()))
                .any(|id| id.starts_with(provider)))
}

fn command(cfg: &Configs, name: &str) -> Result<Command> {
    let base = paths::profile_home();
    let path = match name {
        "claude" => mu_claude::resolve_command(cfg.mu.claude.command.as_deref(), &base),
        "codex" => mu_codex::resolve_command(cfg.mu.codex.command.as_deref(), &base),
        "antigravity" => mu_antigravity::resolve_command(cfg.mu.antigravity.command.as_deref(), &base),
        _ => bail!("Unknown runtime"),
    }
    .with_context(|| format!("Cannot find the configured {name} executable"))?;
    let mut cmd = Command::new(path);
    cmd.stdin(Stdio::null());
    if name == "claude"
        && let Some(dir) = &cfg.mu.claude.config_dir
    {
        cmd.env("CLAUDE_CONFIG_DIR", dir);
    }
    Ok(cmd)
}

pub fn install(name: &str) -> Result<i32> {
    let cfg = Configs::load();
    if !configured(&cfg, name) {
        bail!("{name} is not configured")
    }
    let status = command(&cfg, name)?.arg("update").status()?;
    Ok(status.code().unwrap_or(1))
}

fn latest(cfg: &Configs, name: &str) -> Result<String> {
    let url = match name {
        "claude" => {
            let dir = cfg
                .mu
                .claude
                .config_dir
                .clone()
                .or_else(|| std::env::var_os("CLAUDE_CONFIG_DIR").map(Into::into))
                .unwrap_or_else(|| paths::home().join(".claude"));
            let settings =
                std::fs::read(dir.join("settings.json")).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok());
            let channel =
                if settings.is_some_and(|s| s["autoUpdatesChannel"] == "stable") { "stable" } else { "latest" };
            format!("https://downloads.claude.ai/claude-code-releases/{channel}")
        }
        "codex" => "https://registry.npmjs.org/@openai/codex/latest".to_owned(),
        "antigravity" => {
            let os = if cfg!(target_os = "macos") { "darwin" } else { "linux" };
            let arch = match std::env::consts::ARCH {
                "x86_64" => "amd64",
                "aarch64" => "arm64",
                _ => bail!("Unsupported architecture"),
            };
            let suffix = if cfg!(target_env = "musl") { "_musl" } else { "" };
            format!(
                "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests/{os}_{arch}{suffix}.json"
            )
        }
        _ => bail!("Unknown runtime"),
    };
    let out = Command::new("curl").args(["-qfsSL", "--max-time", "6", &url]).output()?;
    if !out.status.success() {
        bail!("Release service unavailable")
    }
    if name == "claude" {
        Ok(String::from_utf8(out.stdout)?.trim().to_owned())
    } else {
        Ok(serde_json::from_slice::<Value>(&out.stdout)?["version"].as_str().context("No version in manifest")?.into())
    }
}

fn version(v: &str) -> Result<[u64; 3]> {
    let parts = v.trim_start_matches('v').split('.').map(str::parse).collect::<Result<Vec<_>, _>>()?;
    parts.try_into().map_err(|_| anyhow::anyhow!("Unrecognized version"))
}

fn probe(cfg: &Configs, name: &str) -> Result<Value> {
    let mut cmd = tokio::process::Command::from(command(cfg, name)?);
    let out = mu_base::runtime::current_thread_runtime()?.block_on(async {
        tokio::time::timeout(Duration::from_secs(4), cmd.kill_on_drop(true).arg("--version").output()).await
    })??;
    if !out.status.success() {
        bail!("Version check failed")
    }
    let text = String::from_utf8(out.stdout)?;
    let installed = text.split_whitespace().find(|tok| version(tok).is_ok()).context("No version reported")?;
    let latest = latest(cfg, name)?;
    let status = if version(installed)? < version(&latest)? { "available" } else { "up_to_date" };
    Ok(json!({"version":installed,"latest":latest,"status":status}))
}

pub fn check() -> Value {
    let cfg = Configs::load();
    let mut result = json!({});
    for name in ["claude", "codex", "antigravity"] {
        if configured(&cfg, name) {
            result[name] = probe(&cfg, name).unwrap_or_else(|e| json!({"status":"unknown","reason":e.to_string()}));
        }
    }
    result
}
