//! Settings: models, over the host channel (`HostChannel`). The host's role editor and model-set calls, with the
//! host's own validation and wording; this file only reshapes their replies for the screens.

use mu_base::chatgpt;
use mu_base::model_config::{RoleMeta, valid_set_name};
use mu_base::models::{Thinking, split_level};
use mu_base::roles::{self, RoleView};
use mu_front::host::keys::key_state_word;
use mu_front::host::models::{
    DELETE_SET, EDIT_CUSTOM_ROLE_WITH_FAILOVER, EDIT_FAILOVER_THRESHOLD, EDIT_ROLE_WITH_FAILOVER,
    EditCustomRoleWithFailover, EditRoleWithFailover, IMPORT_MODELS, IMPORT_OFFERS, ImportArgs, Imported, MODEL_ROWS,
    ModelKind, ModelRows, NEW_SET, REFRESH_SOURCE, REFRESH_SOURCES, RENAME_SET, ROLE_TABLE, Rename, RoleTable,
    SET_MODEL_EXCLUDED, SET_TABLE, SWITCH_SET, SetTable, Switched,
};
use mu_front::host::startup::ImportOffer;

use crate::settings::HostChannel;
use crate::{MobileError, failed};

/// The host calls this screen group makes; `settings::check_call` refuses any other name.
pub(crate) const CALLS: &[&str] = &[
    MODEL_ROWS,
    SET_MODEL_EXCLUDED,
    ROLE_TABLE,
    EDIT_ROLE_WITH_FAILOVER,
    EDIT_CUSTOM_ROLE_WITH_FAILOVER,
    EDIT_FAILOVER_THRESHOLD,
    SET_TABLE,
    SWITCH_SET,
    NEW_SET,
    DELETE_SET,
    RENAME_SET,
    IMPORT_OFFERS,
    IMPORT_MODELS,
    REFRESH_SOURCES,
    REFRESH_SOURCE,
];

/// A role as the editor lists it.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ModelsRoleRow {
    pub name: String,
    pub purpose: String,
    pub used_by: String,
    /// The assigned `provider/model[:level]` in the edited set.
    pub value: Option<String>,
    /// When unset: the role used instead and its model.
    pub fallback_role: Option<String>,
    pub fallback_value: Option<String>,
    /// What happens when nothing in the chain is set.
    pub unset: String,
    pub agents: Vec<String>,
    pub description: Option<String>,
    /// A custom role's `fallback` roles, in order.
    pub fallbacks: Vec<String>,
    pub delegate: bool,
    /// Whether the role is not one mu itself uses, so its metadata can be edited.
    pub custom: bool,
    /// Other sets that also assign the role.
    pub other_sets: Vec<String>,
    /// Rate-limit failover alternatives, in order.
    pub failover: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ModelsRoleTable {
    pub set: String,
    pub path: String,
    pub roles: Vec<ModelsRoleRow>,
    /// The global failover wait threshold, as written.
    pub wait_threshold: String,
    /// The `provider/model` ids that take the `persistent` thinking level.
    pub persistent: Vec<String>,
}

/// One assignable model with what the host says beside it.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ModelsEntry {
    pub id: String,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ModelsCatalogue {
    pub entries: Vec<ModelsEntry>,
    /// Why part of the list is missing, in the host's words.
    pub error: Option<String>,
}

/// What saving a role writes: the assignment, the failover chain and, for a custom role, its metadata.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ModelsRoleSave {
    pub role: String,
    /// `None` clears the assignment.
    pub model: Option<String>,
    pub custom: bool,
    pub description: Option<String>,
    pub fallbacks: Vec<String>,
    pub delegate: bool,
    pub chain: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ModelsSetRow {
    pub name: String,
    pub default: Option<String>,
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ModelsSets {
    pub sets: Vec<ModelsSetRow>,
    pub import_offer: bool,
}

/// What the new active set assigns.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ModelsSwitched {
    pub mode_model: Option<String>,
    pub default: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ModelsImportOffer {
    pub source: String,
    pub lines: Vec<String>,
    pub models_path: String,
    /// Holds the import to what `lines` showed; none from an older host or a listing that issues no token.
    pub preview: Option<String>,
}

impl From<ImportOffer> for ModelsImportOffer {
    fn from(o: ImportOffer) -> Self {
        Self { source: o.source, lines: o.lines, models_path: o.models_path.display().to_string(), preview: o.preview }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ModelsImported {
    pub lines: Vec<String>,
    pub path: String,
    pub has_default: bool,
    /// Parts of a pi import that could not be written.
    pub failed: Vec<String>,
}

/// A role's value split into the model and its thinking level.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ModelsRoleModel {
    pub model: String,
    pub level: Option<String>,
}

/// `provider/model[:level]` as the host reads it.
#[uniffi::export]
pub fn models_split_role_model(value: String) -> ModelsRoleModel {
    let (model, level) = split_level(&value);
    let level = level.map(|t| if t == Thinking::Low && value.ends_with(":minimal") { "low" } else { t.as_str() });
    ModelsRoleModel { model, level: level.map(str::to_owned) }
}

#[uniffi::export]
pub fn models_join_role_model(model: String, level: Option<String>) -> String {
    match level {
        Some(level) => format!("{model}:{level}"),
        None => model,
    }
}

/// A role name as the host's editor accepts it: a letter, then letters, digits, `-` or `_`.
#[uniffi::export]
pub fn models_valid_name(name: String) -> bool {
    valid_set_name(&name)
}

/// A role begun and not yet saved, as the host's editor shows it.
#[uniffi::export]
pub fn models_unsaved_role(name: String) -> ModelsRoleRow {
    role_row(roles::unsaved(&name), Vec::new())
}

#[uniffi::export]
pub fn models_thinking_levels(persistent: bool) -> Vec<String> {
    Thinking::levels(persistent).iter().map(|n| (*n).to_owned()).collect()
}

fn role_row(v: RoleView, chain: Vec<String>) -> ModelsRoleRow {
    let (fallback_role, fallback_value) = match v.fallback {
        Some((role, value)) => (Some(role), Some(value)),
        None => (None, None),
    };
    ModelsRoleRow {
        name: v.name,
        purpose: v.purpose,
        used_by: v.used_by,
        value: v.value,
        fallback_role,
        fallback_value,
        unset: v.unset,
        agents: v.agents,
        description: v.description,
        fallbacks: v.fallbacks,
        delegate: v.delegate,
        custom: v.custom,
        other_sets: v.other_sets,
        failover: chain,
    }
}

fn detail(kind: &ModelKind) -> String {
    let native_label = |provider: &str| if provider == chatgpt::PROVIDER_ID { chatgpt::LABEL } else { "key" };
    match kind {
        ModelKind::Direct { provider, key } => key.map_or_else(|| native_label(provider), key_state_word).to_owned(),
        ModelKind::Gateway { native: Some(provider), .. } => native_label(provider).into(),
        ModelKind::Gateway { native: None, context_length } => {
            context_length.map_or(String::new(), |c| format!("{}k ctx", c / 1000))
        }
        ModelKind::Runtime { runtime, detail } => {
            if detail.is_empty() {
                runtime.clone()
            } else {
                format!("{runtime} · {detail}")
            }
        }
        ModelKind::Listed => "models.toml".into(),
    }
}

impl HostChannel {
    fn edit(&self, name: &str, args: &impl serde::Serialize) -> Result<(), MobileError> {
        self.typed(name, args)
    }
}

#[uniffi::export]
impl HostChannel {
    /// The role editor's table for the active set.
    pub fn models_role_table(&self) -> Result<ModelsRoleTable, MobileError> {
        let table: RoleTable = self.typed(ROLE_TABLE, &())?;
        let mut failover = table.failover;
        let roles = table
            .roles
            .into_iter()
            .map(|v| {
                let chain = failover.remove(&v.name).unwrap_or_default();
                role_row(v, chain)
            })
            .collect();
        Ok(ModelsRoleTable {
            set: table.set,
            path: table.path.display().to_string(),
            roles,
            wait_threshold: table.wait_threshold,
            persistent: table.persistent,
        })
    }

    /// Every model the host's pickers list, from what it has cached.
    pub fn models_catalogue(&self) -> Result<ModelsCatalogue, MobileError> {
        let rows: ModelRows = self.typed(MODEL_ROWS, &())?;
        let entries = rows.rows.into_iter().map(|r| ModelsEntry { detail: detail(&r.kind), id: r.id }).collect();
        Ok(ModelsCatalogue { entries, error: rows.error })
    }

    /// Saves a role's assignment and failover chain (and a custom role's metadata) in `set` as one host edit.
    pub fn models_save_role(&self, set: String, save: ModelsRoleSave) -> Result<(), MobileError> {
        if !valid_set_name(&save.role) {
            return Err(failed("Role names are a letter, then letters, digits, - or _"));
        }
        if save.custom {
            let meta = RoleMeta { description: save.description, fallback: save.fallbacks, delegate: save.delegate };
            let args = EditCustomRoleWithFailover { set, role: save.role, model: save.model, meta, chain: save.chain };
            self.edit(EDIT_CUSTOM_ROLE_WITH_FAILOVER, &args)
        } else {
            let args = EditRoleWithFailover { set, role: save.role, model: save.model, chain: save.chain };
            self.edit(EDIT_ROLE_WITH_FAILOVER, &args)
        }
    }

    /// Removes a custom role from `set`: its assignment, failover chain and metadata.
    pub fn models_delete_role(&self, set: String, role: String) -> Result<(), MobileError> {
        let args = EditCustomRoleWithFailover { set, role, model: None, meta: RoleMeta::default(), chain: Vec::new() };
        self.edit(EDIT_CUSTOM_ROLE_WITH_FAILOVER, &args)
    }

    /// The global failover wait threshold, such as `30s`.
    pub fn models_set_threshold(&self, threshold: String) -> Result<(), MobileError> {
        self.edit(EDIT_FAILOVER_THRESHOLD, &threshold.trim())
    }

    pub fn models_sets(&self) -> Result<ModelsSets, MobileError> {
        let table: SetTable = self.typed(SET_TABLE, &())?;
        Ok(ModelsSets {
            sets: table
                .sets
                .into_iter()
                .map(|s| ModelsSetRow { name: s.name, default: s.default, active: s.active })
                .collect(),
            import_offer: table.import_offer,
        })
    }

    /// Makes `name` the active set; no session is asked about, so only the set's default is reported.
    pub fn models_switch_set(&self, name: String) -> Result<ModelsSwitched, MobileError> {
        let switched: Switched = self.typed(SWITCH_SET, &(name, None::<String>))?;
        Ok(ModelsSwitched { mode_model: switched.mode_model, default: switched.default })
    }

    /// Adds a set copied from the active one and makes it active; returns the set it was copied from.
    pub fn models_new_set(&self, name: String) -> Result<Option<String>, MobileError> {
        self.typed(NEW_SET, &name)
    }

    pub fn models_delete_set(&self, name: String) -> Result<(), MobileError> {
        self.edit(DELETE_SET, &name)
    }

    pub fn models_rename_set(&self, old: String, new: String) -> Result<(), MobileError> {
        self.edit(RENAME_SET, &Rename { old, new })
    }

    /// What can be copied from omp or pi.
    pub fn models_import_offers(&self) -> Result<Vec<ModelsImportOffer>, MobileError> {
        let offers: Vec<ImportOffer> = self.typed(IMPORT_OFFERS, &())?;
        Ok(offers.into_iter().map(Into::into).collect())
    }

    /// Copies an offer's `source` into the profile. With its `preview` token, the host copies only what the
    /// offer showed and refuses a source that changed since.
    pub fn models_import(&self, source: String, preview: Option<String>) -> Result<ModelsImported, MobileError> {
        let args = match preview {
            Some(preview) => ImportArgs::Previewed { source, preview },
            None => ImportArgs::Source(Some(source)),
        };
        let done: Imported = self.typed(IMPORT_MODELS, &args)?;
        Ok(ModelsImported {
            lines: done.lines,
            path: done.path.display().to_string(),
            has_default: done.has_default,
            failed: done.failed,
        })
    }

    /// Asks every model source to refresh its list; returns what failed, one line each, in the host's words.
    pub fn models_refresh(&self) -> Result<Vec<String>, MobileError> {
        let sources: Vec<String> = self.typed(REFRESH_SOURCES, &())?;
        let mut failures = Vec::new();
        for source in sources {
            let outcome: Option<String> = self.typed(REFRESH_SOURCE, &source)?;
            failures.extend(outcome);
        }
        Ok(failures)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MobileClient;
    use std::sync::Arc;

    fn channel() -> Arc<HostChannel> {
        MobileClient::sample_workspace().unwrap().open_host_channel("sample".into()).unwrap()
    }

    fn role(channel: &HostChannel, name: &str) -> ModelsRoleRow {
        channel.models_role_table().unwrap().roles.into_iter().find(|r| r.name == name).unwrap()
    }

    fn save(role: &str, model: Option<&str>, chain: &[&str]) -> ModelsRoleSave {
        ModelsRoleSave {
            role: role.into(),
            model: model.map(str::to_owned),
            custom: false,
            description: None,
            fallbacks: vec![],
            delegate: false,
            chain: chain.iter().map(|c| (*c).to_owned()).collect(),
        }
    }

    fn err(result: Result<impl std::fmt::Debug, MobileError>) -> String {
        result.unwrap_err().to_string()
    }

    #[test]
    fn sample_role_table_reads_roles_chains_and_the_threshold() {
        let channel = channel();
        let table = channel.models_role_table().unwrap();
        assert_eq!((table.set.as_str(), table.wait_threshold.as_str()), ("main", "30s"));
        assert!(table.path.ends_with("models.toml"));
        let default = role(&channel, "default");
        assert_eq!(default.value.as_deref(), Some("demo/standard:medium"));
        assert_eq!(default.failover, ["demo/mini", "lab/model-02"]);
        assert!(!default.custom && default.other_sets == ["travel"]);
        let memory = role(&channel, "memory");
        assert!(memory.value.is_none() && !memory.unset.is_empty());
        let triage = role(&channel, "triage");
        assert!(triage.custom && triage.delegate);
        assert_eq!(triage.fallbacks, ["smol"]);
        assert_eq!(triage.description.as_deref(), Some("Sorts incoming work before a subagent starts"));
        let catalogue = channel.models_catalogue().unwrap();
        assert!(catalogue.entries.len() > 40 && catalogue.error.is_none());
        assert!(catalogue.entries.iter().any(|e| e.id == "demo/mini"));
        assert_eq!(models_split_role_model("demo/standard:medium".into()).level.as_deref(), Some("medium"));
        assert_eq!(models_join_role_model("a/b".into(), Some("high".into())), "a/b:high");
        assert_eq!(models_thinking_levels(false).first().map(String::as_str), Some("off"));
        assert_eq!(models_thinking_levels(true).last().map(String::as_str), Some("persistent"));
    }

    #[test]
    fn sample_role_edits_read_back_and_the_host_refuses_bad_ones() {
        let channel = channel();
        channel.models_save_role("main".into(), save("scout", Some("lab/model-05:low"), &["demo/mini"])).unwrap();
        let scout = role(&channel, "scout");
        assert_eq!(
            (scout.value.as_deref(), scout.failover.as_slice()),
            (Some("lab/model-05:low"), &["demo/mini".to_owned()][..])
        );
        channel.models_save_role("main".into(), save("scout", None, &[])).unwrap();
        let scout = role(&channel, "scout");
        assert!(scout.value.is_none() && scout.failover.is_empty());

        for chain in [&["demo/mini", "lab/model-09"][..], &["lab/model-09", "demo/mini"], &["lab/model-09"]] {
            channel.models_save_role("main".into(), save("default", Some("demo/standard:medium"), chain)).unwrap();
            assert_eq!(role(&channel, "default").failover, chain);
        }

        assert!(
            err(channel.models_save_role("main".into(), save("scout", Some("demo/mini"), &["@smol"])))
                .contains("concrete provider/model")
        );
        assert!(
            err(channel.models_save_role("nowhere".into(), save("scout", Some("demo/mini"), &[])))
                .contains("no model set `nowhere`")
        );
        assert!(role(&channel, "scout").value.is_none(), "a refused edit changes nothing");
        assert!(err(channel.models_set_threshold("soon".into())).contains("invalid wait threshold"));
        channel.models_set_threshold(" 2m ".into()).unwrap();
        assert_eq!(channel.models_role_table().unwrap().wait_threshold, "2m");
    }

    #[test]
    fn sample_custom_roles_are_created_edited_and_removed() {
        let channel = channel();
        assert!(!models_valid_name("9lives".into()) && models_valid_name("reviewer".into()));
        let unsaved = models_unsaved_role("reviewer".into());
        assert!(unsaved.custom && unsaved.value.is_none() && unsaved.failover.is_empty());
        let mut review = save("reviewer", Some("lab/model-07"), &[]);
        review.custom = true;
        review.description = Some("  Checks diffs  ".into());
        review.fallbacks = vec!["@smol".into(), "smol".into()];
        review.delegate = true;
        channel.models_save_role("main".into(), review).unwrap();
        let made = role(&channel, "reviewer");
        assert!(made.custom && made.delegate);
        assert_eq!(made.description.as_deref(), Some("Checks diffs"));
        assert_eq!(made.fallbacks, ["smol"]);
        let mut edited = save("reviewer", None, &["lab/model-02"]);
        edited.custom = true;
        edited.fallbacks = vec!["smol".into()];
        channel.models_save_role("main".into(), edited).unwrap();
        let inherited = role(&channel, "reviewer");
        assert!(!inherited.delegate && inherited.description.is_none() && inherited.value.is_none());
        assert_eq!(inherited.fallback_role.as_deref(), Some("smol"));
        assert_eq!(inherited.fallback_value.as_deref(), Some("demo/mini"));
        assert_eq!(inherited.failover, ["lab/model-02"]);
        channel.models_delete_role("main".into(), "reviewer".into()).unwrap();
        assert!(channel.models_role_table().unwrap().roles.iter().all(|r| r.name != "reviewer"));
        assert!(err(channel.models_save_role("main".into(), save("9lives", None, &[]))).contains("letter"));
    }

    #[test]
    fn sample_sets_switch_create_rename_and_delete_with_the_hosts_refusals() {
        let channel = channel();
        let sets = channel.models_sets().unwrap();
        assert_eq!(
            sets.sets.iter().map(|s| (s.name.as_str(), s.active)).collect::<Vec<_>>(),
            [("main", true), ("travel", false)]
        );
        assert!(sets.import_offer);
        let switched = channel.models_switch_set("travel".into()).unwrap();
        assert_eq!((switched.default.as_deref(), switched.mode_model), (Some("demo/mini"), None));
        assert_eq!(channel.models_role_table().unwrap().set, "travel");
        assert!(err(channel.models_switch_set("nope".into())).contains("no model set `nope`"));
        assert!(err(channel.models_delete_set("travel".into())).contains("is the active model set"));

        assert_eq!(channel.models_new_set("trip".into()).unwrap().as_deref(), Some("travel"));
        let table = channel.models_role_table().unwrap();
        assert_eq!(table.set, "trip");
        assert_eq!(role(&channel, "default").value.as_deref(), Some("demo/mini"));
        assert!(err(channel.models_new_set("trip".into())).contains("already exists"));
        assert!(err(channel.models_new_set("1bad".into())).contains("invalid set name"));
        assert!(err(channel.models_rename_set("trip".into(), "trip".into())).contains("already has that name"));
        channel.models_rename_set("trip".into(), "holiday".into()).unwrap();
        assert_eq!(channel.models_role_table().unwrap().set, "holiday");
        channel.models_switch_set("main".into()).unwrap();
        channel.models_delete_set("holiday".into()).unwrap();
        let names: Vec<_> = channel.models_sets().unwrap().sets.into_iter().map(|s| s.name).collect();
        assert_eq!(names, ["main", "travel"]);
    }

    #[test]
    fn sample_import_lists_what_would_be_copied_and_runs_once() {
        let mut channel = channel();
        let offers = channel.models_import_offers().unwrap();
        assert_eq!(offers.len(), 1);
        assert_eq!(offers[0].source, "pi");
        assert!(!offers[0].lines.is_empty());
        assert!(err(channel.models_import("zed".into(), None)).contains("unknown import source"));
        assert!(channel.onboarding_import_offers().is_err());
        Arc::get_mut(&mut channel).unwrap().claim_wire(mu_front::host::onboarding::WIRE);
        let shown = channel.onboarding_import_offers().unwrap().remove(0);
        assert!(shown.preview.is_some());
        assert!(err(channel.models_import("pi".into(), Some("stale".into()))).contains("changed since"));
        let original = channel.models_role_table().unwrap();
        let done = channel.models_import(shown.source, shown.preview).unwrap();
        assert!(done.has_default && done.failed.is_empty());
        assert_eq!(done.lines, offers[0].lines);
        assert_eq!(channel.models_role_table().unwrap(), original);
        assert!(channel.models_import_offers().unwrap().is_empty());
        assert!(!channel.models_sets().unwrap().import_offer);
        assert!(err(channel.models_import("pi".into(), None)).contains("nothing to import"));
    }

    #[test]
    fn sample_refresh_reports_failures_in_the_hosts_words() {
        let channel = channel();
        assert!(channel.models_refresh().unwrap().is_empty());
        let down: Option<String> = channel.typed(REFRESH_SOURCE, &"custom:down").unwrap();
        assert!(down.unwrap().contains("not refreshed"));
    }

    #[test]
    fn model_errors_never_echo_what_was_sent() {
        let channel = channel();
        let secret = "9k-fake-0000-not-a-key";
        for failure in [
            err(channel.models_set_threshold(secret.into())),
            err(channel.models_save_role("main".into(), save(secret, Some("demo/mini"), &[]))),
            err(channel.models_save_role("nowhere".into(), save("scout", Some(secret), &[secret]))),
        ] {
            assert!(!failure.contains(secret), "{failure}");
        }
        assert!(!format!("{:?}", channel.models_role_table().unwrap()).contains(secret));
    }
}
