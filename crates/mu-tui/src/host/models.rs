//! Models: `/model`, the `/roles` editor, model sets and plan tiers.

use super::local::{Local, Registry};
use super::startup::ImportOffer;
use super::{Answer, pending, ready};
use mu_base::config::{self, Configs, ModelImportPreview, models_path};
use mu_base::model_config::{MAIN_SET, RuntimeImport};
use mu_base::pi_import::PiPlan;
use mu_base::roles::{self, RoleView};
use mu_front::host::models::{ImportArgs, ImportOffersArgs};
use mu_provider::model::{antigravity_models, claude_models, codex_models};
use mu_provider::pi_import;
use mu_provider::pi_import::Resolved;
use mu_provider::provider::client::Providers;
use mu_tools::context::Context;
use std::rc::Rc;

pub use mu_front::host::models::{
    ANTIGRAVITY_PROBE, CLAUDE_PROBE, CODEX_PROBE, DELETE_SET, EDIT_CUSTOM_ROLE, EDIT_CUSTOM_ROLE_WITH_FAILOVER,
    EDIT_FAILOVER, EDIT_FAILOVER_THRESHOLD, EDIT_ROLE, EDIT_ROLE_WITH_FAILOVER, EditCustomRole,
    EditCustomRoleWithFailover, EditFailover, EditRole, EditRoleWithFailover, IMPORT_MODELS, IMPORT_OFFERS, Imported,
    MODEL_ROWS, ModelKind, ModelRow, ModelRows, NEW_SET, PLAN_TIERS, REFRESH_SOURCE, REFRESH_SOURCES, RENAME_SET,
    ROLE_TABLE, Rename, RoleTable, SET_MODEL_EXCLUDED, SET_TABLE, SWITCH_SET, SetModelExcluded, SetRow, SetTable,
    Switched, Tier,
};

pub(crate) fn role_views(cfg: &Configs, ctx: &Context) -> Vec<RoleView> {
    let agents: Vec<(&str, &[String])> = ctx.agents.iter().map(|a| (a.name.as_str(), a.model.as_slice())).collect();
    roles::views(cfg, &agents)
}

pub(super) fn register(r: &mut Registry) {
    r.add(MODEL_ROWS, model_rows);
    r.add(SET_MODEL_EXCLUDED, set_model_excluded);
    r.add(ROLE_TABLE, role_table);
    r.add(PLAN_TIERS, plan_tiers);
    r.add(REFRESH_SOURCES, refresh_sources);
    r.add(REFRESH_SOURCE, refresh_source);
    r.add(CLAUDE_PROBE, claude_probe);
    r.add(ANTIGRAVITY_PROBE, antigravity_probe);
    r.add(CODEX_PROBE, codex_probe);
    r.add(EDIT_ROLE, edit_role);
    r.add(EDIT_CUSTOM_ROLE, edit_custom_role);
    r.add(EDIT_FAILOVER, edit_failover);
    r.add(EDIT_ROLE_WITH_FAILOVER, edit_role_with_failover);
    r.add(EDIT_CUSTOM_ROLE_WITH_FAILOVER, edit_custom_role_with_failover);
    r.add(EDIT_FAILOVER_THRESHOLD, edit_failover_threshold);
    r.add(SET_TABLE, set_table);
    r.add(SWITCH_SET, switch_set);
    r.add(NEW_SET, new_set);
    r.add(DELETE_SET, delete_set);
    r.add(RENAME_SET, rename_set);
    r.add(IMPORT_MODELS, import_models);
    r.add(IMPORT_OFFERS, import_offers);
}

fn cached_claude_models(cfg: &Configs) -> Vec<mu_claude::ModelInfo> {
    if !cfg.mu.claude.enabled {
        return Vec::new();
    }
    claude_models::models(&cfg.mu.claude)
}

fn cached_codex_models(cfg: &Configs) -> Vec<mu_codex::protocol::ModelInfo> {
    if !cfg.mu.codex.enabled {
        return Vec::new();
    }
    codex_models::models(&cfg.mu.codex)
}

fn cached_antigravity_models(cfg: &Configs) -> Vec<mu_antigravity::ModelInfo> {
    if !cfg.mu.antigravity.enabled {
        return Vec::new();
    }
    antigravity_models::models(&cfg.mu.antigravity)
}

/// `()`: the roles and every model the pickers list, from what is cached now (never the network).
fn model_rows(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |(): ()| Ok(catalogue(l)))
}

fn set_model_excluded(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |a: SetModelExcluded| {
        l.providers.cfg().set_model_excluded(&a.id, a.excluded)?;
        Ok(catalogue(l))
    })
}

fn catalogue(l: &Local) -> ModelRows {
    let providers = &l.providers;
    let (direct, error) = match providers.direct_models() {
        Ok(d) => (d, None),
        Err(e) => (Vec::new(), Some(format!("{e:#}"))),
    };
    let mut rows: Vec<ModelRow> = Vec::new();
    let listed = |rows: &[ModelRow], id: &str| rows.iter().any(|r| r.id == id);
    for m in direct {
        if !listed(&rows, &m.id) {
            rows.push(ModelRow { id: m.id, kind: ModelKind::Direct { provider: m.provider, key: m.key } });
        }
    }
    for m in cached_claude_models(&providers.cfg()) {
        let id = format!("{}/{}", mu_base::models::CLAUDE_CODE_PROVIDER, m.value);
        if !listed(&rows, &id) {
            rows.push(ModelRow {
                id,
                kind: ModelKind::Runtime { runtime: "Claude Code".into(), detail: m.display_name },
            });
        }
    }
    for m in cached_antigravity_models(&providers.cfg()) {
        let id = format!("{}/{}", mu_base::models::ANTIGRAVITY_PROVIDER, m.id);
        if !listed(&rows, &id) {
            rows.push(ModelRow { id, kind: ModelKind::Runtime { runtime: "Antigravity".into(), detail: m.name } });
        }
    }
    for m in cached_codex_models(&providers.cfg()) {
        let id = format!("{}/{}", mu_base::models::CODEX_PROVIDER, m.id);
        if !listed(&rows, &id) {
            let detail = if m.display_name.is_empty() { m.id.clone() } else { m.display_name };
            rows.push(ModelRow { id, kind: ModelKind::Runtime { runtime: "Codex".into(), detail } });
        }
    }
    for g in providers.cached_models() {
        if listed(&rows, &g.id) {
            continue;
        }
        let native = g.id.split_once('/').map(|(p, _)| p).filter(|p| providers.is_direct(p)).map(String::from);
        rows.push(ModelRow { id: g.id, kind: ModelKind::Gateway { native, context_length: g.context_length } });
    }
    for id in providers.cfg().listed_models() {
        if !listed(&rows, &id) {
            rows.push(ModelRow { id, kind: ModelKind::Listed });
        }
    }
    let persistent = persistent_models(providers);
    let excluded = Some(providers.cfg().picker_exclusions());
    ModelRows { roles: role_views(&providers.cfg(), &l.ctx()), rows, error, persistent, excluded }
}

fn role_table(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |(): ()| {
        let cfg = l.providers.cfg();
        let set = cfg.active_set().unwrap_or_else(|| MAIN_SET.into());
        let roles = role_views(&cfg, &l.ctx());
        let failover = roles.iter().map(|r| (r.name.clone(), cfg.failover_chain(&set, &r.name))).collect();
        let persistent = persistent_models(&l.providers);
        Ok(RoleTable {
            set,
            path: models_path(),
            roles,
            failover,
            wait_threshold: cfg.failover_wait_threshold_text(),
            persistent,
        })
    })
}

/// The models that take `persistent`.
fn persistent_models(providers: &Providers) -> Vec<String> {
    let codex = cached_codex_models(&providers.cfg())
        .into_iter()
        .map(|m| format!("{}/{}", mu_base::models::CODEX_PROVIDER, m.id));
    // A `providers.toml` that does not read is reported by the model list.
    let direct = providers.direct_models().unwrap_or_default().into_iter().map(|m| m.id);
    let gateway = providers.cached_models().into_iter().filter(|g| !g.codex_efforts.is_empty()).map(|g| g.id);
    codex
        .chain(direct)
        .chain(gateway)
        .filter(|id| providers.resolve(id).is_ok_and(|(m, _)| m.takes_persistent()))
        .collect()
}

/// `()`: the roles `cycle_order` offers when a plan is approved, those that resolve to a model.
fn plan_tiers(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |(): ()| {
        let providers = &l.providers;
        let cfg = &providers.cfg();
        let mut out = Vec::new();
        for r in cfg.role_cycle() {
            match cfg.role(&r) {
                Some(v) if providers.resolve(&format!("@{r}")).is_ok() => {
                    out.push(Tier { model: Some(format!("@{r}")), detail: v, role: r });
                }
                None if r == "default" => out.push(Tier { role: r, detail: "current model".into(), model: None }),
                _ => {}
            }
        }
        Ok(out)
    })
}

/// `()`: what a refresh asks, one `REFRESH_SOURCE` call each: the gateway when one is chosen, then every
/// custom endpoint that discovers. A `providers.toml` that does not read is shown by the picker; there is
/// nothing to fetch from it.
fn refresh_sources(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |(): ()| {
        let mut out = Vec::new();
        if l.plugins.gateway_available() {
            out.push("gateway".to_string());
        }
        if l.providers.cfg().mu.claude.enabled {
            out.push(mu_base::models::CLAUDE_CODE_PROVIDER.to_string());
        }
        if l.providers.cfg().mu.antigravity.enabled {
            out.push(mu_base::models::ANTIGRAVITY_PROVIDER.to_string());
        }
        if l.providers.cfg().mu.codex.enabled {
            out.push(mu_base::models::CODEX_PROVIDER.to_string());
        }
        if let Ok(custom) = l.providers.custom_registry().snapshot() {
            out.extend(custom.into_iter().filter(|(_, c)| c.discover).map(|(id, _)| format!("custom:{id}")));
        }
        Ok(out)
    })
}

/// One source's name from `REFRESH_SOURCES`: what failed, if anything. A failure keeps the rows
/// already listed.
fn refresh_source(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    pending(args, |source: String| {
        let providers = l.providers.clone();
        let gateway_chosen = l.plugins.gateway_available();
        async move {
            if source == mu_base::models::CLAUDE_CODE_PROVIDER {
                let cfg = &providers.cfg();
                if !cfg.mu.claude.enabled {
                    return Ok(None);
                }
                let base_dir = mu_common::paths::Home::from_env().profile_home();
                let res = mu_claude::probe_readiness(
                    cfg.mu.claude.command.as_deref(),
                    &base_dir,
                    cfg.mu.claude.config_dir.as_deref(),
                    true,
                )
                .await;
                if let mu_claude::Readiness::Ready { models, .. } = res {
                    claude_models::save_models(&cfg.mu.claude, &models);
                }
                return Ok(None);
            }
            if source == mu_base::models::ANTIGRAVITY_PROVIDER {
                let cfg = &providers.cfg();
                if !cfg.mu.antigravity.enabled {
                    return Ok(None);
                }
                let base_dir = mu_common::paths::Home::from_env().profile_home();
                let res = mu_antigravity::probe_readiness(
                    cfg.mu.antigravity.command.as_deref(),
                    &base_dir,
                    cfg.mu.antigravity.gemini_dir.as_deref(),
                    cfg.mu.antigravity.app_data_dir.as_deref(),
                    true,
                )
                .await;
                if let mu_antigravity::Readiness::Ready { models, .. } = res {
                    antigravity_models::save_models(&cfg.mu.antigravity, &models);
                }
                return Ok(None);
            }
            if source == mu_base::models::CODEX_PROVIDER {
                let cfg = &providers.cfg();
                if !cfg.mu.codex.enabled {
                    return Ok(None);
                }
                let base_dir = mu_common::paths::Home::from_env().profile_home();
                let res = mu_codex::probe_readiness(cfg.mu.codex.command.as_deref(), &base_dir, true).await;
                if let mu_codex::Readiness::Ready { models, .. } = res {
                    codex_models::save_models(&cfg.mu.codex, &models);
                }
                return Ok(None);
            }
            let Some(id) = source.strip_prefix("custom:") else {
                if !gateway_chosen {
                    return Ok(None);
                }
                return Ok(providers
                    .gateway_models()
                    .await
                    .err()
                    .map(|e| format!("gateway models unavailable: {e:#}")));
            };
            let Some(c) = providers.custom_registry().snapshot().ok().and_then(|mut all| all.remove(id)) else {
                return Ok(None);
            };
            Ok(c.refresh_models(providers.store())
                .await
                .err()
                .map(|e| format!("{}: its models were not refreshed: {e:#}", c.label())))
        }
    })
}

/// `()`: probe Claude Code CLI readiness on the agent host (and refresh cached models when ready).
fn claude_probe(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    pending(args, |(): ()| {
        let cfg = l.providers.cfg();
        async move {
            if !cfg.mu.claude.enabled {
                return Ok(mu_claude::Readiness::Error {
                    path: None,
                    message: "Claude Code runtime is disabled (`[claude] enabled = false` in config.toml)".into(),
                });
            }
            let base_dir = mu_common::paths::Home::from_env().profile_home();
            let res = mu_claude::probe_readiness(
                cfg.mu.claude.command.as_deref(),
                &base_dir,
                cfg.mu.claude.config_dir.as_deref(),
                true,
            )
            .await;
            if let mu_claude::Readiness::Ready { models, .. } = &res {
                claude_models::save_models(&cfg.mu.claude, models);
            }
            Ok(res)
        }
    })
}

/// `()`: probe Antigravity ACP readiness on the agent host (and refresh cached models when ready).
fn antigravity_probe(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    pending(args, |(): ()| {
        let cfg = l.providers.cfg();
        async move {
            if !cfg.mu.antigravity.enabled {
                return Ok(mu_antigravity::Readiness::Error {
                    path: None,
                    message: "Antigravity runtime is disabled (`[antigravity] enabled = false` in config.toml)".into(),
                });
            }
            let base_dir = mu_common::paths::Home::from_env().profile_home();
            let res = mu_antigravity::probe_readiness(
                cfg.mu.antigravity.command.as_deref(),
                &base_dir,
                cfg.mu.antigravity.gemini_dir.as_deref(),
                cfg.mu.antigravity.app_data_dir.as_deref(),
                true,
            )
            .await;
            if let mu_antigravity::Readiness::Ready { models, .. } = &res {
                antigravity_models::save_models(&cfg.mu.antigravity, models);
            }
            Ok(res)
        }
    })
}

/// `()`: probe Codex app-server readiness on the agent host (and refresh cached models when ready).
fn codex_probe(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    pending(args, |(): ()| {
        let cfg = l.providers.cfg();
        async move {
            if !cfg.mu.codex.enabled {
                return Ok(mu_codex::Readiness::Error {
                    path: None,
                    message: "Codex runtime is disabled (`[codex] enabled = false` in config.toml)".into(),
                });
            }
            let base_dir = mu_common::paths::Home::from_env().profile_home();
            let res = mu_codex::probe_readiness(cfg.mu.codex.command.as_deref(), &base_dir, true).await;
            if let mu_codex::Readiness::Ready { models, .. } = &res {
                codex_models::save_models(&cfg.mu.codex, models);
            }
            Ok(res)
        }
    })
}

fn edit_failover(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |a: EditFailover| l.providers.cfg().edit_failover(&a.set, &a.role, &a.chain, &a.threshold))
}

fn edit_role(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |a: EditRole| l.providers.cfg().edit_role(&a.set, &a.role, a.model.as_deref()))
}

fn edit_custom_role(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |a: EditCustomRole| l.providers.cfg().edit_custom_role(&a.set, &a.role, a.model.as_deref(), &a.meta))
}

fn edit_role_with_failover(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |a: EditRoleWithFailover| {
        l.providers.cfg().edit_role_with_failover(&a.set, &a.role, a.model.as_deref(), &a.chain)
    })
}

fn edit_custom_role_with_failover(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |a: EditCustomRoleWithFailover| {
        l.providers.cfg().edit_custom_role_with_failover(&a.set, &a.role, a.model.as_deref(), &a.meta, &a.chain)
    })
}

fn edit_failover_threshold(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |threshold: String| l.providers.cfg().edit_failover_threshold(&threshold))
}

fn set_table(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |(): ()| {
        let cfg = l.providers.cfg();
        let active = cfg.active_set();
        let models = cfg.models.borrow();
        let sets = cfg
            .set_names()
            .into_iter()
            .map(|name| SetRow {
                default: models.sets.get(&name).and_then(|r| r.get("default")).cloned(),
                active: active.as_deref() == Some(name.as_str()),
                name,
            })
            .collect();
        let import_offer = cfg.import_offer.borrow().is_some() || cfg.pi_import_offer.borrow().is_some();
        Ok(SetTable { sets, import_offer })
    })
}

/// `(name, mode)`: makes `name` the active set; `mode` is the session's active mode, if any.
fn switch_set(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |(name, mode): (String, Option<String>)| {
        let cfg = l.providers.cfg();
        cfg.switch_set(&name)?;
        let mode_model = mode.and_then(|m| {
            l.ctx()
                .mode(&m)?
                .model
                .iter()
                .find(|sel| match sel.strip_prefix('@') {
                    Some(role) => cfg.role(role).is_some(),
                    None => l.providers.resolve(sel).is_ok(),
                })
                .cloned()
        });
        Ok(Switched { mode_model, default: cfg.role("default") })
    })
}

/// `name`: the set the new one was copied from.
fn new_set(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |name: String| l.providers.cfg().new_set(&name))
}

fn delete_set(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |name: String| l.providers.cfg().delete_set(&name))
}

fn rename_set(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |r: Rename| l.providers.cfg().rename_set(&r.old, &r.new))
}

/// What one offer showed, for `import_models` to hold the source to.
#[derive(Clone)]
pub(super) enum Preview {
    Models(&'static str, Box<ModelImportPreview>),
    Pi(Box<(PiPlan, Resolved)>),
}

impl Preview {
    fn source(&self) -> &'static str {
        match self {
            Preview::Models(source, _) => source,
            Preview::Pi(_) => "pi",
        }
    }
}

const STALE: &str = "these settings changed since they were shown; look at them again before copying";

/// `null` keeps the legacy omp/pi listing; onboarding also offers model and effort settings from runtimes,
/// each offer naming its preview.
fn import_offers(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |a: Option<ImportOffersArgs>| {
        let mut shown = offers(l);
        let onboarding = a.is_some_and(|a| a.include_runtimes);
        if onboarding {
            for source in [RuntimeImport::ClaudeCode, RuntimeImport::Codex] {
                let preview = config::preview_runtime_import_in(&l.home, source);
                if preview.can_apply() {
                    shown.push((
                        ImportOffer {
                            source: source.provider().into(),
                            models_path: preview.target().to_path_buf(),
                            lines: preview.lines.clone(),
                            preview: None,
                        },
                        Preview::Models(source.provider(), Box::new(preview)),
                    ));
                }
            }
        }
        Ok(shown
            .into_iter()
            .map(|(mut offer, preview)| {
                offer.preview = onboarding.then(|| l.imports.hold(preview));
                offer
            })
            .collect::<Vec<_>>())
    })
}

/// The omp and pi offers.
fn offers(l: &Rc<Local>) -> Vec<(ImportOffer, Preview)> {
    let home = &l.home;
    let offer = |source: &str, lines| ImportOffer {
        source: source.into(),
        lines,
        models_path: config::models_path_in(home),
        preview: None,
    };
    let mut out = Vec::new();
    let preview = config::preview_omp_import_in(home);
    if preview.can_apply() {
        out.push((offer("omp", preview.lines.clone()), Preview::Models("omp", Box::new(preview))));
    }
    if let Some(plan) = config::pi_import_in(home) {
        let r = pi_import::resolve_in(home, &plan, l.providers.custom_registry(), l.providers.store(), false);
        if !r.is_empty() {
            out.push((offer("pi", r.lines.clone()), Preview::Pi(Box::new((plan, r)))));
        }
    }
    out
}

/// A source, or `null` for the only legacy omp/pi offer. With a preview's token, copies only what it
/// showed and refuses a source that changed since. Never replaces existing settings.
fn import_models(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |a: ImportArgs| {
        let cfg = l.providers.cfg();
        let (source, shown) = match a {
            ImportArgs::Source(source) => (source, None),
            ImportArgs::Previewed { source, preview } => {
                let shown = l.imports.get(&preview).filter(|p| p.source() == source).ok_or(STALE)?;
                (Some(source), Some(shown))
            }
        };
        let source = match source.as_deref() {
            Some(s @ ("omp" | "pi" | "claude-code" | "codex")) => s.to_string(),
            Some(other) => return Err(format!("unknown import source `{other}`: omp, pi, claude-code or codex")),
            None => match offers(l).as_slice() {
                [(one, _)] => one.source.clone(),
                [] => return Err("nothing to import: neither omp nor pi has setup mu can use".into()),
                _ => {
                    return Err(
                        "both omp and pi have setup to import: /modelset import omp, or /modelset import pi".into()
                    );
                }
            },
        };
        let home = &l.home;
        let preview = match source.as_str() {
            "omp" => Some(config::preview_omp_import_in(home)),
            "claude-code" => Some(config::preview_runtime_import_in(home, RuntimeImport::ClaudeCode)),
            "codex" => Some(config::preview_runtime_import_in(home, RuntimeImport::Codex)),
            _ => None,
        };
        if let Some(preview) = preview {
            // One that can no longer apply writes nothing, and says why.
            if preview.can_apply() && matches!(&shown, Some(Preview::Models(_, was)) if **was != preview) {
                return Err(STALE.into());
            }
            preview.apply(&cfg)?;
            return Ok(Imported {
                path: preview.target().to_path_buf(),
                lines: preview.lines,
                has_default: cfg.role("default").is_some(),
                failed: vec![],
            });
        }
        let plan = config::pi_import_in(home).ok_or_else(config::nothing_to_import_from_pi)?;
        let (registry, store) = (l.providers.custom_registry(), l.providers.store());
        let resolved = pi_import::resolve_in(home, &plan, registry, store, false);
        if resolved.is_empty() {
            return Err(format!("nothing to import from pi:\n{}", resolved.lines.join("\n")));
        }
        if let Some(Preview::Pi(was)) = &shown
            && (was.0 != plan || !resolved.within(&was.1))
        {
            return Err(STALE.into());
        }
        let done = resolved.apply_in(home, &cfg, registry, store, false);
        Ok(Imported {
            lines: resolved.lines,
            path: config::models_path_in(home),
            has_default: cfg.role("default").is_some(),
            failed: done.failed,
        })
    })
}
