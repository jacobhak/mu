//! The sample host's models state for Settings: the role editor, model sets and import, with the host's own
//! validation. The role table is built by the host's own `roles::views` over a `models.toml` rendered from the
//! state, so what a role resolves to is what mu would say.

use std::collections::{BTreeMap, BTreeSet};

use mu_base::config::{Configs, parse_duration};
use mu_base::model_config::{RoleMeta, concrete_selector, valid_set_name};
use mu_base::models::split_level;
use mu_base::roles;
use mu_front::host::models::{
    DELETE_SET, EDIT_CUSTOM_ROLE_WITH_FAILOVER, EDIT_FAILOVER_THRESHOLD, EDIT_ROLE_WITH_FAILOVER,
    EditCustomRoleWithFailover, EditRoleWithFailover, IMPORT_MODELS, IMPORT_OFFERS, ImportArgs, ImportOffersArgs,
    Imported, NEW_SET, REFRESH_SOURCE, REFRESH_SOURCES, RENAME_SET, ROLE_TABLE, Rename, RoleTable, SET_TABLE,
    SWITCH_SET, SetRow, SetTable, Switched,
};
use mu_front::host::startup::ImportOffer;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::host_settings::Answered;

const MODELS_PATH: &str = "/home/demo/.mu/models.toml";
const MAIN: &str = "main";
const PI_PREVIEW: &str = "sample-pi-preview";

pub(super) struct Sample {
    active: String,
    sets: BTreeMap<String, BTreeMap<String, String>>,
    failover: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    meta: BTreeMap<String, RoleMeta>,
    threshold: String,
    pi_offer: bool,
    excluded: BTreeSet<String>,
}

impl Default for Sample {
    fn default() -> Self {
        let set = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
        Self {
            active: MAIN.into(),
            sets: BTreeMap::from([
                (
                    MAIN.into(),
                    set(&[
                        ("default", "demo/standard:medium"),
                        ("smol", "demo/mini"),
                        ("slow", "lab/model-03:high"),
                        ("plan", "lab/model-01"),
                        ("triage", "demo/mini"),
                    ]),
                ),
                ("travel".into(), set(&[("default", "demo/mini"), ("smol", "demo/mini")])),
            ]),
            failover: BTreeMap::from([(
                MAIN.into(),
                BTreeMap::from([("default".into(), vec!["demo/mini".into(), "lab/model-02".into()])]),
            )]),
            meta: BTreeMap::from([(
                "triage".into(),
                RoleMeta {
                    description: Some("Sorts incoming work before a subagent starts".into()),
                    fallback: vec!["smol".into()],
                    delegate: true,
                },
            )]),
            threshold: "30s".into(),
            pi_offer: true,
            excluded: BTreeSet::new(),
        }
    }
}

fn quoted(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_default()
}

fn body<T: DeserializeOwned>(args: &Value) -> Result<T, String> {
    T::deserialize(args).map_err(|e| format!("bad arguments: {e}"))
}

fn reply<T: Serialize>(value: &T) -> Answered {
    match serde_json::to_value(value) {
        Ok(v) => Answered::ok(v),
        Err(e) => Answered::err(e.to_string()),
    }
}

fn done(result: Result<(), String>) -> Answered {
    match result {
        Ok(()) => Answered::ok(Value::Null),
        Err(e) => Answered::err(e),
    }
}

impl Sample {
    pub(super) fn call(&mut self, name: &str, args: &Value) -> Option<Answered> {
        Some(match name {
            ROLE_TABLE => reply(&self.table()),
            EDIT_ROLE_WITH_FAILOVER => done(
                body(args)
                    .and_then(|a: EditRoleWithFailover| self.assign(&a.set, &a.role, a.model.as_deref(), &a.chain)),
            ),
            EDIT_CUSTOM_ROLE_WITH_FAILOVER => done(body(args).and_then(|a: EditCustomRoleWithFailover| {
                check_chain(&a.chain)?;
                self.check_set(&a.set)?;
                self.write_meta(&a.role, a.meta);
                self.assign(&a.set, &a.role, a.model.as_deref(), &a.chain)
            })),
            EDIT_FAILOVER_THRESHOLD => done(body(args).and_then(|t: String| {
                if parse_duration(&t).is_none() {
                    return Err("invalid wait threshold; use a duration such as 30s".into());
                }
                self.threshold = t;
                Ok(())
            })),
            SET_TABLE => reply(&SetTable {
                sets: self
                    .sets
                    .iter()
                    .map(|(name, roles)| SetRow {
                        name: name.clone(),
                        default: roles.get("default").cloned(),
                        active: *name == self.active,
                    })
                    .collect(),
                import_offer: self.pi_offer,
            }),
            SWITCH_SET => match body::<(String, Option<String>)>(args).and_then(|(set, _)| self.switch(&set)) {
                Ok(s) => reply(&s),
                Err(e) => Answered::err(e),
            },
            NEW_SET => match body::<String>(args).and_then(|set| self.new_set(&set)) {
                Ok(from) => reply(&from),
                Err(e) => Answered::err(e),
            },
            DELETE_SET => done(body(args).and_then(|set: String| self.delete_set(&set))),
            RENAME_SET => done(body(args).and_then(|r: Rename| self.rename_set(&r.old, &r.new))),
            IMPORT_OFFERS => match body::<Option<ImportOffersArgs>>(args) {
                Ok(a) => reply(&self.offers(a.is_some_and(|a| a.include_runtimes))),
                Err(e) => Answered::err(e),
            },
            IMPORT_MODELS => match body::<ImportArgs>(args).and_then(|a| self.import_args(a)) {
                Ok(done) => reply(&done),
                Err(e) => Answered::err(e),
            },
            REFRESH_SOURCES => Answered::ok(json!(["gateway", "custom:lab"])),
            REFRESH_SOURCE => match body::<String>(args).as_deref() {
                Ok("custom:lab") => Answered::ok(Value::Null),
                Ok("custom:down") => Answered::ok(json!("down: its models were not refreshed: connection refused")),
                Ok(_) => Answered::ok(Value::Null),
                Err(e) => Answered::err(e.clone()),
            },
            _ => return None,
        })
    }

    /// `model_rows` around the demo host's concrete `rows`.
    pub(super) fn model_rows(&self, rows: Vec<Value>) -> Value {
        json!({"roles": self.table().roles, "rows": rows, "excluded": self.excluded, "error": null})
    }

    pub(super) fn set_excluded(&mut self, id: String, excluded: bool) {
        if excluded {
            self.excluded.insert(id);
        } else {
            self.excluded.remove(&id);
        }
    }

    /// The model `@name` stands for in the active set, as the host's agent resolves it.
    pub(super) fn role_model(&self, name: &str) -> Option<String> {
        let role = self.table().roles.into_iter().find(|r| r.name == name)?;
        Some(split_level(&role.value.or(role.fallback.map(|(_, value)| value))?).0)
    }

    fn models_toml(&self) -> String {
        let mut text = format!("set = {}\n", quoted(&self.active));
        for (set, roles) in &self.sets {
            text.push_str(&format!("[sets.{}]\n", quoted(set)));
            for (role, model) in roles {
                text.push_str(&format!("{} = {}\n", quoted(role), quoted(model)));
            }
        }
        for (set, chains) in &self.failover {
            text.push_str(&format!("[failover.sets.{}]\n", quoted(set)));
            for (role, chain) in chains {
                let chain: Vec<_> = chain.iter().map(|m| quoted(m)).collect();
                text.push_str(&format!("{} = [{}]\n", quoted(role), chain.join(", ")));
            }
        }
        for (role, meta) in &self.meta {
            text.push_str(&format!("[roles.{}]\n", quoted(role)));
            if let Some(description) = &meta.description {
                text.push_str(&format!("description = {}\n", quoted(description)));
            }
            let fallback: Vec<_> = meta.fallback.iter().map(|f| quoted(f)).collect();
            text.push_str(&format!("fallback = [{}]\ndelegate = {}\n", fallback.join(", "), meta.delegate));
        }
        text
    }

    fn table(&self) -> RoleTable {
        let cfg = Configs::from_models_toml(&self.models_toml());
        let chains = self.failover.get(&self.active);
        let roles = roles::views(&cfg, &[]);
        let failover =
            roles.iter().map(|r| (r.name.clone(), chains.and_then(|c| c.get(&r.name)).cloned().unwrap_or_default()));
        RoleTable {
            set: self.active.clone(),
            path: MODELS_PATH.into(),
            failover: failover.collect(),
            roles,
            wait_threshold: self.threshold.clone(),
            persistent: Vec::new(),
        }
    }

    fn check_set(&self, set: &str) -> Result<(), String> {
        if self.sets.contains_key(set) { Ok(()) } else { Err(format!("no model set `{set}`")) }
    }

    fn write_meta(&mut self, role: &str, meta: RoleMeta) {
        let mut fallback: Vec<String> = Vec::new();
        for f in meta.fallback.iter().map(|f| f.strip_prefix('@').unwrap_or(f)) {
            if f != role && !fallback.iter().any(|r| r == f) {
                fallback.push(f.to_owned());
            }
        }
        let description = meta.description.as_deref().map(str::trim).filter(|d| !d.is_empty()).map(String::from);
        let meta = RoleMeta { description, fallback, delegate: meta.delegate };
        if meta == RoleMeta::default() {
            self.meta.remove(role);
        } else {
            self.meta.insert(role.to_owned(), meta);
        }
    }

    fn assign(&mut self, set: &str, role: &str, model: Option<&str>, chain: &[String]) -> Result<(), String> {
        check_chain(chain)?;
        self.check_set(set)?;
        let roles = self.sets.entry(set.to_owned()).or_default();
        match model {
            Some(model) => {
                roles.insert(role.to_owned(), model.to_owned());
            }
            None => {
                roles.remove(role);
            }
        }
        let chains = self.failover.entry(set.to_owned()).or_default();
        if chain.is_empty() {
            chains.remove(role);
        } else {
            chains.insert(role.to_owned(), chain.to_vec());
        }
        Ok(())
    }

    fn no_such_set(&self, name: &str) -> String {
        let names: Vec<_> = self.sets.keys().cloned().collect();
        format!("no model set `{name}` (sets: {})", names.join(", "))
    }

    fn switch(&mut self, name: &str) -> Result<Switched, String> {
        if !self.sets.contains_key(name) {
            return Err(self.no_such_set(name));
        }
        self.active = name.to_owned();
        Ok(Switched { mode_model: None, default: self.sets[name].get("default").cloned() })
    }

    fn new_set(&mut self, name: &str) -> Result<Option<String>, String> {
        if !valid_set_name(name) {
            return Err(invalid_set_name(name));
        }
        if self.sets.contains_key(name) {
            return Err(format!("model set `{name}` already exists"));
        }
        let from = self.active.clone();
        let roles = self.sets.get(&from).cloned().unwrap_or_default();
        self.sets.insert(name.to_owned(), roles);
        if let Some(chains) = self.failover.get(&from).cloned() {
            self.failover.insert(name.to_owned(), chains);
        }
        self.active = name.to_owned();
        Ok(Some(from))
    }

    fn delete_set(&mut self, name: &str) -> Result<(), String> {
        if !self.sets.contains_key(name) {
            return Err(self.no_such_set(name));
        }
        if self.active == name {
            return Err(format!("`{name}` is the active model set; switch to another first"));
        }
        self.sets.remove(name);
        self.failover.remove(name);
        Ok(())
    }

    fn rename_set(&mut self, old: &str, new: &str) -> Result<(), String> {
        if !self.sets.contains_key(old) {
            return Err(self.no_such_set(old));
        }
        if old == new {
            return Err(format!("model set `{old}` already has that name"));
        }
        if !valid_set_name(new) {
            return Err(invalid_set_name(new));
        }
        if self.sets.contains_key(new) {
            return Err(format!("model set `{new}` already exists"));
        }
        if let Some(roles) = self.sets.remove(old) {
            self.sets.insert(new.to_owned(), roles);
        }
        if let Some(chains) = self.failover.remove(old) {
            self.failover.insert(new.to_owned(), chains);
        }
        if self.active == old {
            self.active = new.to_owned();
        }
        Ok(())
    }

    fn offers(&self, onboarding: bool) -> Vec<ImportOffer> {
        if !self.pi_offer {
            return Vec::new();
        }
        let preview = onboarding.then(|| PI_PREVIEW.into());
        vec![ImportOffer { source: "pi".into(), lines: pi_lines(), models_path: MODELS_PATH.into(), preview }]
    }

    fn import_args(&mut self, args: ImportArgs) -> Result<Imported, String> {
        match args {
            ImportArgs::Source(source) => self.import(source.as_deref()),
            ImportArgs::Previewed { source, preview } if source == "pi" && preview == PI_PREVIEW => {
                self.import(Some(&source))
            }
            ImportArgs::Previewed { .. } => {
                Err("these settings changed since they were shown; look at them again before copying".into())
            }
        }
    }

    fn import(&mut self, source: Option<&str>) -> Result<Imported, String> {
        match source {
            Some("pi") | None if self.pi_offer => {
                self.pi_offer = false;
                Ok(Imported {
                    lines: pi_lines(),
                    path: MODELS_PATH.into(),
                    has_default: self.sets.get(&self.active).is_some_and(|r| r.contains_key("default")),
                    failed: vec![],
                })
            }
            Some("pi") => Err("nothing to import from pi:\nnothing new".into()),
            Some("omp") => Err("nothing to import: omp has no model config in /home/demo/.omp/agent".into()),
            Some(other) => Err(format!("unknown import source `{other}`: omp or pi")),
            None => Err("nothing to import: neither omp nor pi has setup mu can use".into()),
        }
    }
}

fn pi_lines() -> Vec<String> {
    vec![
        "[display] hide_thinking_block = true".into(),
        format!("skipped pi's default model and compaction thresholds: {MODELS_PATH} exists (`--force` replaces it)"),
    ]
}

fn invalid_set_name(name: &str) -> String {
    format!("invalid set name `{name}`: use a letter, then letters, digits, - or _")
}

fn check_chain(chain: &[String]) -> Result<(), String> {
    if chain.iter().any(|s| !concrete_selector(s)) {
        return Err("failover models must be concrete provider/model selectors".into());
    }
    Ok(())
}
