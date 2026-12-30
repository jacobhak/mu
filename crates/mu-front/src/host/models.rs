//! Models: `/model`, the `/roles` role editor, model sets and plan tiers (table row "/model, /roles
//! editor, model sets").

use mu_base::custom::KeyState;
use mu_base::model_config::RoleMeta;
use mu_base::roles::RoleView;
use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use super::{Reply, decode};

pub const MODEL_ROWS: &str = "model_rows";
pub const SET_MODEL_EXCLUDED: &str = "set_model_excluded";
pub const ROLE_TABLE: &str = "role_table";
pub const PLAN_TIERS: &str = "plan_tiers";
pub const REFRESH_SOURCES: &str = "refresh_sources";
pub const REFRESH_SOURCE: &str = "refresh_source";
pub const CLAUDE_PROBE: &str = "claude_probe";
pub const ANTIGRAVITY_PROBE: &str = "antigravity_probe";
pub const CODEX_PROBE: &str = "codex_probe";
pub const EDIT_ROLE: &str = "edit_role";
pub const EDIT_CUSTOM_ROLE: &str = "edit_custom_role";
pub const EDIT_FAILOVER: &str = "edit_failover";
pub const EDIT_ROLE_WITH_FAILOVER: &str = "edit_role_with_failover";
pub const EDIT_CUSTOM_ROLE_WITH_FAILOVER: &str = "edit_custom_role_with_failover";
pub const EDIT_FAILOVER_THRESHOLD: &str = "edit_failover_threshold";
pub const SET_TABLE: &str = "set_table";
pub const SWITCH_SET: &str = "switch_set";
pub const NEW_SET: &str = "new_set";
pub const DELETE_SET: &str = "delete_set";
pub const RENAME_SET: &str = "rename_set";
pub const IMPORT_MODELS: &str = "import_models";
pub const IMPORT_OFFERS: &str = "import_offers";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeProbe {
    ClaudeCode,
    Antigravity,
    Codex,
}

impl RuntimeProbe {
    pub fn method(self) -> &'static str {
        match self {
            Self::ClaudeCode => CLAUDE_PROBE,
            Self::Antigravity => ANTIGRAVITY_PROBE,
            Self::Codex => CODEX_PROBE,
        }
    }

    pub fn checking(self) -> String {
        let what = match self {
            Self::ClaudeCode => "Claude Code CLI",
            Self::Antigravity => "Antigravity ACP",
            Self::Codex => "Codex app-server",
        };
        format!("Checking {what} readiness…")
    }

    pub fn report(self, reply: Reply) -> Result<String, String> {
        match self {
            Self::ClaudeCode => decode::<ProbeReply<ClaudeReady>>(reply)?.report(self, |r| {
                let config = r.config_dir.map(|dir| format!(" · config {}", dir.display())).unwrap_or_default();
                format!(", auth: {}{config}", r.auth_method)
            }),
            Self::Antigravity => decode::<ProbeReply<AntigravityReady>>(reply)?
                .report(self, |r| r.tier.map(|tier| format!(" · {}", tier.name)).unwrap_or_default()),
            Self::Codex => decode::<ProbeReply<CodexReady>>(reply)?.report(self, |r| {
                r.account.and_then(|a| a.email.or(a.plan_type)).map(|a| format!(" · {a}")).unwrap_or_default()
            }),
        }
    }
}

// Decode the provider wire shape without importing their model types.
#[derive(Deserialize)]
enum ProbeReply<T> {
    NotInstalled {
        command: String,
    },
    UnsupportedVersion {
        path: PathBuf,
        version: String,
        minimum: String,
    },
    NotAuthenticated {
        path: PathBuf,
        version: String,
        config_dir: Option<PathBuf>,
        detail: String,
    },
    Ready {
        path: PathBuf,
        version: String,
        models: Vec<IgnoredAny>,
        #[serde(flatten)]
        details: T,
    },
    Error {
        path: Option<PathBuf>,
        message: String,
    },
}

impl<T> ProbeReply<T> {
    fn report(self, probe: RuntimeProbe, note: impl FnOnce(T) -> String) -> Result<String, String> {
        let (name, config, install, pick) = match probe {
            RuntimeProbe::ClaudeCode => ("Claude Code", "claude", "Claude Code", "a `claude-code/…`"),
            RuntimeProbe::Antigravity => ("Antigravity", "antigravity", "Antigravity", "an `antigravity/…`"),
            RuntimeProbe::Codex => ("Codex", "codex", "`@openai/codex`", "a `codex/…`"),
        };
        match self {
            Self::Ready { path, version, models, details } => Ok(format!(
                "{name} ready ({version} at {}{}, {} models). Pick {pick} model in /model.",
                path.display(),
                note(details),
                models.len()
            )),
            Self::NotInstalled { command } => Err(format!(
                "{name} CLI `{command}` not found. Install {install} or set `[{config}] command` in config.toml."
            )),
            Self::UnsupportedVersion { path, version, minimum } if probe == RuntimeProbe::ClaudeCode => {
                Err(format!("{name} at {} is {version}; upgrade to >= {minimum}.", path.display()))
            }
            Self::UnsupportedVersion { .. } => {
                Err("unreadable reply from the host: unexpected UnsupportedVersion".into())
            }
            Self::NotAuthenticated { path, version, config_dir, detail } => {
                let config = config_dir
                    .filter(|_| probe == RuntimeProbe::ClaudeCode)
                    .map(|dir| format!(" (config {})", dir.display()))
                    .unwrap_or_default();
                Err(format!("{name} {version} at {}{config}: {detail}", path.display()))
            }
            Self::Error { path, message } => {
                let location = path.map(|p| format!(" ({})", p.display())).unwrap_or_default();
                Err(format!("{name} probe failed{location}: {message}"))
            }
        }
    }
}

#[derive(Deserialize)]
struct ClaudeReady {
    config_dir: Option<PathBuf>,
    auth_method: String,
}

#[derive(Deserialize)]
struct AntigravityReady {
    tier: Option<ProbeTier>,
}

#[derive(Deserialize)]
struct ProbeTier {
    name: String,
}

#[derive(Deserialize)]
struct CodexReady {
    account: Option<ProbeAccount>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProbeAccount {
    email: Option<String>,
    plan_type: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ImportOffersArgs {
    #[serde(default)]
    pub include_runtimes: bool,
}

/// What `import_models` takes: a previewed offer's source and token, or a source or `null`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ImportArgs {
    Previewed { source: String, preview: String },
    Source(Option<String>),
}

/// A role a plan can be approved with: `model` is the selector to switch to, `None` for the current one.
#[derive(Serialize, Deserialize)]
pub struct Tier {
    pub role: String,
    pub detail: String,
    pub model: Option<String>,
}

/// The roles a plan review opens with, from the host's answer to `PLAN_TIERS`: a host that cannot say leaves the
/// review without a model choice (an approval then stays on the current model), and the message says why.
pub fn plan_tiers(answer: Result<Vec<Tier>, String>) -> (Vec<Tier>, Option<String>) {
    match answer {
        Ok(tiers) => (tiers, None),
        Err(e) => (Vec::new(), Some(format!("cannot list the plan tiers: {e}"))),
    }
}

/// Where a listed model comes from, with what the picker says beside it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ModelKind {
    /// A direct or custom provider's model; `key` is a custom endpoint's credential state.
    Direct { provider: String, key: Option<KeyState> },
    /// The gateway's; `native` names the provider when its models run on the user's own key or plan.
    Gateway { native: Option<String>, context_length: Option<u32> },
    /// A local CLI runtime's model (e.g. Claude Code).
    Runtime { runtime: String, detail: String },
    /// Only named in `models.toml`.
    Listed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelRow {
    pub id: String,
    pub kind: ModelKind,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ModelRows {
    /// Session switcher only. Absent on hosts without visibility controls.
    #[serde(default)]
    pub excluded: Option<Vec<String>>,
    pub roles: Vec<RoleView>,
    /// Direct and custom models, then the gateway's, then `models.toml`'s, each id once.
    pub rows: Vec<ModelRow>,
    /// The `provider/model` ids that take the `persistent` thinking level.
    #[serde(default)]
    pub persistent: Vec<String>,
    /// `providers.toml` did not read: the rows that do not depend on it are still listed.
    pub error: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub struct SetModelExcluded {
    pub id: String,
    pub excluded: bool,
}

/// What the role editor opens on.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RoleTable {
    pub set: String,
    pub path: PathBuf,
    pub roles: Vec<RoleView>,
    #[serde(default)]
    pub failover: std::collections::BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub wait_threshold: String,
    /// The `provider/model` ids that take the `persistent` thinking level.
    #[serde(default)]
    pub persistent: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EditFailover {
    pub set: String,
    pub role: String,
    pub chain: Vec<String>,
    pub threshold: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EditRole {
    pub set: String,
    pub role: String,
    pub model: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EditCustomRole {
    pub set: String,
    pub role: String,
    pub model: Option<String>,
    pub meta: RoleMeta,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EditRoleWithFailover {
    pub set: String,
    pub role: String,
    pub model: Option<String>,
    pub chain: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EditCustomRoleWithFailover {
    pub set: String,
    pub role: String,
    pub model: Option<String>,
    pub meta: RoleMeta,
    pub chain: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetRow {
    pub name: String,
    pub default: Option<String>,
    pub active: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SetTable {
    pub sets: Vec<SetRow>,
    /// omp's model config can still be copied.
    pub import_offer: bool,
}

/// What the new active set assigns, for the session's next model.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Switched {
    /// The active mode's first model selector the new set can serve.
    pub mode_model: Option<String>,
    pub default: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Imported {
    pub lines: Vec<String>,
    pub path: PathBuf,
    pub has_default: bool,
    /// Parts of a pi import that could not be written.
    #[serde(default)]
    pub failed: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Rename {
    pub old: String,
    pub new: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_base::roles;
    use serde_json::json;

    #[test]
    fn claude_probe_reports_legacy_replies() {
        let report = |value| RuntimeProbe::ClaudeCode.report(Ok(value));
        let ready = json!({"Ready": {
            "path": "/bin/claude", "version": "2.1.0", "config_dir": "/cfg",
            "auth_method": "claude.ai", "models": [{"value": "sonnet", "display_name": "Sonnet"}]
        }});
        assert_eq!(
            report(ready).unwrap(),
            "Claude Code ready (2.1.0 at /bin/claude, auth: claude.ai · config /cfg, 1 models). Pick a `claude-code/…` model in /model."
        );
        assert_eq!(
            report(json!({"UnsupportedVersion": {"path": "/bin/claude", "version": "1.0", "minimum": "2.0"}}))
                .unwrap_err(),
            "Claude Code at /bin/claude is 1.0; upgrade to >= 2.0."
        );
        assert_eq!(
            report(json!({"NotAuthenticated": {
                "path": "/bin/claude", "version": "2.1.0", "config_dir": "/cfg", "detail": "not logged in"
            }}))
            .unwrap_err(),
            "Claude Code 2.1.0 at /bin/claude (config /cfg): not logged in"
        );
        assert_eq!(
            report(json!({"NotInstalled": {"command": "claude"}})).unwrap_err(),
            "Claude Code CLI `claude` not found. Install Claude Code or set `[claude] command` in config.toml."
        );
    }

    #[test]
    fn codex_probe_prefers_the_email_and_falls_back_to_the_plan() {
        let report = |account| {
            RuntimeProbe::Codex
                .report(Ok(json!({"Ready": {
                    "path": "/bin/codex", "version": "0.177.4", "account": account,
                    "models": [{"id": "one", "displayName": "One"}, {"id": "two"}]
                }})))
                .unwrap()
        };
        assert_eq!(
            report(json!({"type": "chatgpt", "email": "dev@example.com", "planType": "pro"})),
            "Codex ready (0.177.4 at /bin/codex · dev@example.com, 2 models). Pick a `codex/…` model in /model."
        );
        assert_eq!(
            report(json!({"type": "chatgpt", "email": null, "planType": "pro"})),
            "Codex ready (0.177.4 at /bin/codex · pro, 2 models). Pick a `codex/…` model in /model."
        );
        assert_eq!(
            report(json!(null)),
            "Codex ready (0.177.4 at /bin/codex, 2 models). Pick a `codex/…` model in /model."
        );
        assert_eq!(
            RuntimeProbe::Codex
                .report(Ok(json!({"Error": {"path": null, "message": "runtime disabled"}})))
                .unwrap_err(),
            "Codex probe failed: runtime disabled"
        );
    }

    #[test]
    fn antigravity_probe_reports_legacy_tier_and_errors() {
        let report = |value| RuntimeProbe::Antigravity.report(Ok(value));
        assert_eq!(
            report(json!({"Ready": {
                "path": "/bin/agy", "version": "1.2", "tier": {"name": "Pro", "id": "pro", "upgrade_uri": null},
                "models": [{"id": "gemini", "name": "Gemini", "description": null}]
            }}))
            .unwrap(),
            "Antigravity ready (1.2 at /bin/agy · Pro, 1 models). Pick an `antigravity/…` model in /model."
        );
        assert_eq!(
            report(json!({"NotAuthenticated": {"path": "/bin/agy", "version": "1.2", "detail": "sign in"}}))
                .unwrap_err(),
            "Antigravity 1.2 at /bin/agy: sign in"
        );
        assert_eq!(
            report(json!({"Error": {"path": "/bin/agy", "message": "boom"}})).unwrap_err(),
            "Antigravity probe failed (/bin/agy): boom"
        );
        assert_eq!(RuntimeProbe::Antigravity.report(Err("connection lost".into())).unwrap_err(), "connection lost");
    }

    fn round<T: Serialize + serde::de::DeserializeOwned>(v: &T) -> T {
        serde_json::from_value(serde_json::to_value(v).unwrap()).unwrap()
    }

    #[test]
    fn replies_survive_a_round_trip() {
        let rows = ModelRows {
            excluded: Some(vec!["a/b".into()]),
            roles: vec![roles::unsaved("writer")],
            rows: vec![
                ModelRow {
                    id: "modal/x".into(),
                    kind: ModelKind::Direct { provider: "modal".into(), key: Some(KeyState::Missing) },
                },
                ModelRow {
                    id: "a/b".into(),
                    kind: ModelKind::Gateway { native: Some("a".into()), context_length: Some(8000) },
                },
                ModelRow { id: "c/d".into(), kind: ModelKind::Listed },
            ],
            error: Some("bad".into()),
            persistent: vec!["a/b".into()],
        };
        let back = round(&rows);
        assert_eq!(back.excluded, rows.excluded);
        let mut legacy = serde_json::to_value(&rows).unwrap();
        legacy.as_object_mut().unwrap().remove("excluded");
        assert!(serde_json::from_value::<ModelRows>(legacy).unwrap().excluded.is_none());
        assert_eq!((back.roles, back.rows, back.error), (rows.roles, rows.rows, rows.error));

        let table = RoleTable {
            set: "main".into(),
            path: "/m.toml".into(),
            roles: vec![roles::unsaved("x")],
            failover: Default::default(),
            wait_threshold: String::new(),
            persistent: Vec::new(),
        };
        let back = round(&table);
        assert_eq!((back.set, back.path, back.roles), (table.set, table.path, table.roles));

        let edit = EditCustomRole {
            set: "main".into(),
            role: "w".into(),
            model: None,
            meta: RoleMeta { description: Some("d".into()), fallback: vec!["default".into()], delegate: true },
        };
        assert_eq!(round(&edit).meta, edit.meta);

        let set =
            SetTable { sets: vec![SetRow { name: "main".into(), default: None, active: true }], import_offer: true };
        let back = round(&set);
        assert_eq!((back.sets, back.import_offer), (set.sets, true));

        let tier = |role: &str| Tier { role: role.into(), detail: String::new(), model: None };
        let (tiers, why) = plan_tiers(Ok(vec![tier("smol"), tier("default")]));
        assert_eq!((tiers.len(), why), (2, None));
        let (tiers, why) = plan_tiers(Err("gone".into()));
        assert_eq!((tiers.len(), why.as_deref()), (0, Some("cannot list the plan tiers: gone")));

        let sw = Switched { mode_model: Some("@plan".into()), default: Some("a/b".into()) };
        assert_eq!(round(&sw), sw);
        let imp = Imported { lines: vec!["l".into()], path: "/m".into(), has_default: true, failed: vec!["f".into()] };
        assert_eq!(round(&imp), imp);
    }
}
