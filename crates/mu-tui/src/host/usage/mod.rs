mod limits;
mod stats;

use super::local::{Local, Registry};
use super::{Answer, pending};
use mu_front::host::usage::{USAGE, UsageArgs, UsageReply};
use serde_json::Value;
use std::rc::Rc;

pub(super) fn register(r: &mut Registry) {
    r.add(USAGE, query);
}

fn query(local: &Rc<Local>, args: Value) -> Answer {
    let profile = local.profile_home.clone();
    let peek = local.providers.gateway_peek_fn();
    let start = local.plugins.gateway_start();
    let cfg = local.providers.cfg();
    let agy_config = cfg.mu.antigravity.command.clone();
    let codex_enabled = cfg.mu.codex.enabled;
    let codex_config = cfg.mu.codex.command.clone();
    let claude = cfg.mu.claude.clone();
    pending(args, move |args: UsageArgs| async move {
        let now = jiff::Timestamp::now().as_millisecond();
        let stats_home = profile.clone();
        let stats = (!args.limits_only)
            .then(|| tokio::task::spawn_blocking(move || stats::refresh_stats(&stats_home, args.range, now)));
        let cache_home = profile.clone();
        let cached =
            tokio::task::spawn_blocking(move || limits::load_limits(&cache_home)).await.map_err(|e| e.to_string())?;
        let (mut limits, mut limits_error) = match cached {
            Ok(cached) => (cached, None),
            Err(e) => (None, Some(e)),
        };
        if args.refresh_limits {
            let agy_home = profile.clone();
            let agy =
                tokio::task::spawn_blocking(move || mu_antigravity::resolve_command(agy_config.as_deref(), &agy_home))
                    .await
                    .map_err(|e| e.to_string())?;
            let codex = if codex_enabled {
                let codex_home = profile.clone();
                tokio::task::spawn_blocking(move || mu_codex::resolve_command(codex_config.as_deref(), &codex_home))
                    .await
                    .map_err(|e| e.to_string())?
            } else {
                None
            };
            let endpoint = async {
                match peek().await {
                    Some(endpoint) => Ok(endpoint),
                    None => start().await,
                }
            };
            let gateway = limits::fetch_gateway(endpoint, now);
            let claude = limits::fetch_claude_code(
                &profile,
                claude.enabled,
                claude.command.as_deref(),
                claude.config_dir.as_deref(),
                now,
            );
            let refreshed = limits::refresh_limits(
                &profile,
                gateway,
                agy.as_deref(),
                codex.as_deref(),
                claude,
                limits.as_ref(),
                now,
            )
            .await;
            limits = refreshed.snapshot;
            if limits.is_some() || refreshed.limits_error.is_some() {
                limits_error = refreshed.limits_error;
            }
        }
        Ok(UsageReply {
            stats: match stats {
                Some(task) => task.await.map_err(|e| e.to_string())??,
                None => Default::default(),
            },
            limits,
            limits_error,
            host: mu_common::host::name(),
        })
    })
}
