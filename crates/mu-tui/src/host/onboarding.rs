use super::local::{Local, Registry};
use super::{Answer, pending};
use mu_base::config::Configs;
use mu_base::model_config::concrete_selector;
use mu_base::permissions::PermissionMode;
use mu_common::fs::{FileLock, write_private};
use mu_common::paths::Home;
use mu_front::host::onboarding::{Check, Issue, ModelReadiness, READINESS, Readiness, SET_DEFAULT, SetDefault};
use serde_json::Value;
use std::io::ErrorKind;
use std::rc::Rc;
use std::time::Duration;

pub(super) fn register(r: &mut Registry) {
    r.add(READINESS, readiness);
    r.add(SET_DEFAULT, set_default);
}

fn readiness(l: &Rc<Local>, args: Value) -> Answer {
    let l = l.clone();
    pending(args, |args: Option<Check>| async move {
        let saved_permission = saved_mode(&l.home)?;
        let new_profile = first_setup(&l.home, saved_permission.is_some())?;
        let (default_model, model) = match Configs::try_reload_in(&l.home) {
            Ok(cfg) => {
                let default = cfg.role("default");
                let model = match args.and_then(|a| a.selector).or_else(|| default.clone()) {
                    Some(selector) => check_model(&l, &cfg, selector).await,
                    None => ModelReadiness::NoModel,
                };
                (default, model)
            }
            Err(_) => (None, blocked(Issue::Configuration, None, "Fix config.toml or models.toml on this host.")),
        };
        Ok(Readiness {
            new_profile,
            permission_required: new_profile && saved_permission.is_none(),
            permissions_flag: l.permissions_flag,
            saved_permission,
            default_model,
            model,
        })
    })
}

fn set_default(l: &Rc<Local>, args: Value) -> Answer {
    let l = l.clone();
    pending(args, |a: SetDefault| async move {
        if !concrete_selector(&a.selector) {
            return Err("the default must be a concrete provider/model selector".to_string());
        }
        first_setup(&l.home, saved_mode(&l.home)?.is_some())?;
        let cfg = Configs::try_reload_in(&l.home).map_err(|_| "Fix config.toml or models.toml on this host.")?;
        match check_model(&l, &cfg, a.selector).await {
            ModelReadiness::Ready { selector } => l.providers.cfg().save_default_in(&l.home, &selector),
            ModelReadiness::Blocked { message, .. } => Err(message),
            ModelReadiness::NoModel => Err("Choose a model to save as the default.".into()),
        }
    })
}

fn saved_mode(home: &Home) -> Result<Option<PermissionMode>, String> {
    let path = home.config_path();
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok(text
            .parse::<toml_edit::DocumentMut>()
            .ok()
            .and_then(|doc| PermissionMode::parse(doc.get("permissions")?.get("mode")?.as_str()?))),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn first_setup(home: &Home, permission_saved: bool) -> Result<bool, String> {
    let profile = home.profile_home();
    let pending = profile.join("onboarding-pending");
    let exists = |path: &std::path::Path| path.try_exists().map_err(|e| format!("{}: {e}", path.display()));
    let existing = || -> Result<bool, String> {
        for name in ["config.toml", "models.toml", "providers.toml", "mcp.json"] {
            if exists(&profile.join(name))? {
                return Ok(true);
            }
        }
        Ok(mu_session::session::list::has_conversation(home))
    };
    if !exists(&pending)? && existing()? && !exists(&pending)? {
        return Ok(false);
    }
    let _lock = FileLock::exclusive(&pending.with_extension("lock")).map_err(|e| format!("first setup: {e}"))?;
    if !exists(&pending)? {
        if existing()? {
            return Ok(false);
        }
        write_private(&pending, b"").map_err(|e| format!("{}: {e}", pending.display()))?;
    } else if permission_saved && mu_session::session::list::has_conversation(home) {
        std::fs::remove_file(&pending).map_err(|e| format!("{}: {e}", pending.display()))?;
        return Ok(false);
    }
    Ok(true)
}

fn blocked(issue: Issue, provider: Option<&str>, message: impl Into<String>) -> ModelReadiness {
    ModelReadiness::Blocked { issue, provider: provider.map(str::to_owned), message: message.into() }
}

async fn check_model(l: &Local, cfg: &Configs, selector: String) -> ModelReadiness {
    let (base, _) = mu_base::models::split_level(&selector);
    let concrete = if let Some(role) = base.strip_prefix('@') { cfg.role(role) } else { Some(base) };
    let Some(concrete) = concrete.filter(|id| concrete_selector(id)) else {
        return blocked(Issue::Model, None, "Choose a configured role or a provider/model with /model.");
    };
    let provider = concrete.split_once('/').map(|(p, _)| p);
    let (model, _) = match l.providers.resolve_with_config(&selector, cfg) {
        Ok(resolved) => resolved,
        Err(_) if l.providers.store().is_locked() => {
            return blocked(Issue::Unlock, provider, "Unlock this host's credentials, then try again.");
        }
        Err(_)
            if provider == Some(mu_base::chatgpt::PROVIDER_ID)
                && !l.providers.is_direct(mu_base::chatgpt::PROVIDER_ID) =>
        {
            return blocked(
                Issue::SignIn,
                provider,
                "Sign in to ChatGPT on this host with /login, then choose a model.",
            );
        }
        Err(_) => return blocked(Issue::Configuration, provider, "Check this model and providers.toml on the host."),
    };
    let checked = tokio::time::timeout(Duration::from_secs(12), check_route(l, cfg, &model)).await;
    match checked {
        Ok(Ok(())) => ModelReadiness::Ready { selector },
        Ok(Err((issue, message))) => blocked(issue, provider, message),
        Err(_) => {
            blocked(Issue::Configuration, provider, "The model readiness check timed out. Try again on this host.")
        }
    }
}

async fn check_route(l: &Local, cfg: &Configs, model: &mu_base::models::ModelSpec) -> Result<(), (Issue, String)> {
    let dir = &l.profile_home;
    let runtime = |message: &str| (Issue::Runtime, message.to_string());
    if model.is_claude_code() {
        let c = &cfg.mu.claude;
        if !c.enabled {
            return Err(runtime("Claude Code is disabled on this host. Enable [claude] or choose another model."));
        }
        return match mu_claude::probe_readiness(c.command.as_deref(), dir, c.config_dir.as_deref(), false).await {
            mu_claude::Readiness::Ready { .. } => Ok(()),
            mu_claude::Readiness::NotAuthenticated { config_dir, .. } => {
                Err((Issue::SignIn, claude_sign_in_message(config_dir.as_deref())))
            }
            _ => Err(runtime("Check the Claude Code installation on this host with /login claude-code.")),
        };
    }
    if model.is_codex() {
        let c = &cfg.mu.codex;
        if !c.enabled {
            return Err(runtime("Codex is disabled on this host. Enable [codex] or choose another model."));
        }
        return match mu_codex::probe_readiness(c.command.as_deref(), dir, false).await {
            mu_codex::Readiness::Ready { .. } => Ok(()),
            mu_codex::Readiness::NotAuthenticated { .. } => {
                Err((Issue::SignIn, "Run `codex login` on this host.".into()))
            }
            _ => Err(runtime("Check the Codex installation on this host with /login codex.")),
        };
    }
    if model.is_antigravity() {
        let c = &cfg.mu.antigravity;
        if !c.enabled {
            return Err(runtime("Antigravity is disabled on this host. Enable [antigravity] or choose another model."));
        }
        return match mu_antigravity::probe_readiness(
            c.command.as_deref(),
            dir,
            c.gemini_dir.as_deref(),
            c.app_data_dir.as_deref(),
            false,
        )
        .await
        {
            mu_antigravity::Readiness::Ready { .. } => Ok(()),
            mu_antigravity::Readiness::NotAuthenticated { .. } => {
                Err((Issue::SignIn, "Run `antigravity` (or `agy`) on this host to sign in.".into()))
            }
            _ => Err(runtime("Check the Antigravity installation on this host with /login antigravity.")),
        };
    }
    if model.native {
        return l.providers.check_direct_route(model).await.map_err(|_| {
            if l.providers.store().is_locked() {
                (Issue::Unlock, "Unlock this host's credentials, then try again.".into())
            } else {
                (Issue::SignIn, "Check the provider's credentials on this host with /login.".into())
            }
        });
    }
    if !l.plugins.gateway_available() {
        if mu_provider::provider::providers::native_def(&model.provider).is_some() {
            return Err((
                Issue::SignIn,
                "Sign in to this provider on the host with /login, or choose another model.".into(),
            ));
        }
        return Err((
            Issue::Gateway,
            "No gateway is ready on this host. Check mu doctor or choose a direct provider.".into(),
        ));
    }
    match l.providers.gateway_models().await {
        Ok(rows) if rows.iter().any(|r| r.id == model.id) => Ok(()),
        Ok(_) => Err((
            Issue::Model,
            "This model is not listed by the gateway. Refresh /model or choose another model.".into(),
        )),
        Err(_) => {
            Err((Issue::Gateway, "The host gateway could not list models. Check gateway sign-in with /login.".into()))
        }
    }
}

fn claude_sign_in_message(config_dir: Option<&std::path::Path>) -> String {
    match config_dir {
        Some(d) => format!(
            "Run `claude auth login` on this host (checked {}; set [claude] config_dir or CLAUDE_CONFIG_DIR for another account).",
            d.display()
        ),
        None => {
            "Run `claude auth login` on this host (set [claude] config_dir or CLAUDE_CONFIG_DIR for another account)."
                .into()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::claude_sign_in_message;
    use std::path::Path;

    #[test]
    fn claude_sign_in_message_names_the_checked_config_dir() {
        let with_dir = claude_sign_in_message(Some(Path::new("/home/u/.claude")));
        assert!(with_dir.contains("/home/u/.claude"), "{with_dir}");
        assert!(with_dir.contains("[claude] config_dir"), "{with_dir}");
        assert!(with_dir.contains("CLAUDE_CONFIG_DIR"), "{with_dir}");

        let without_dir = claude_sign_in_message(None);
        assert!(without_dir.contains("claude auth login"), "{without_dir}");
        assert!(without_dir.contains("[claude] config_dir"), "{without_dir}");
    }
}
