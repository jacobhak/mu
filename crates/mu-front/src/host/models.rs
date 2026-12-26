//! Models: `/model`, the `/roles` role editor, model sets and plan tiers (table row "/model, /roles
//! editor, model sets").

use mu_base::custom::KeyState;
use mu_base::model_config::RoleMeta;
use mu_base::roles::RoleView;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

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
