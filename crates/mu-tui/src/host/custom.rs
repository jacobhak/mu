//! The custom providers panel (table row "Custom providers panel"): the registry and key store it
//! reads and writes, and the one `/models` check it runs.

use super::keys::entry_of;
use super::local::{Local, Registry};
use super::{Answer, pending, ready};
use crate::custom::panel::{Destinations, Fetch, Probe, Saved};
use mu_front::host::credential::KeyChoice;
use mu_front::host::endpoint::{EndpointDef, KeyStatus, ModelDef, OPAQUE_FIELDS};
use mu_provider::auth::store::{Entry, Origin, cmd_label, resolve_entry};
use mu_provider::model::discovery::{DiscoverError, custom_commit, custom_fetch};
use mu_provider::provider::custom::{self, AuthMode, CustomModel, CustomProvider, KeyEdit, SaveError};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::rc::Rc;

pub const CUSTOM_OPEN: &str = "custom_open";
pub const CUSTOM_GET: &str = "custom_get";
pub const CUSTOM_ENV: &str = "custom_env";
pub const CUSTOM_FETCH: &str = "custom_fetch";
pub const CUSTOM_SAVE: &str = "custom_save";

/// What a new endpoint's panel needs: which ids are taken, and the files a save writes.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Open {
    /// Ids of the custom definitions.
    pub names: Vec<String>,
    /// Ids that hold a stored credential.
    pub keys: Vec<String>,
    pub dests: Destinations,
}

/// An existing endpoint, as its panel starts: `def` is `None` when there is none by that id.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Edit {
    pub def: Option<EndpointDef>,
    pub status: KeyStatus,
    pub dests: Destinations,
}

/// What a Save left behind.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Outcome {
    Saved,
    Failed {
        message: String,
        /// The definition is saved though the credential is not.
        written: bool,
    },
}

pub(super) fn register(r: &mut Registry) {
    r.add(CUSTOM_OPEN, open);
    r.add(CUSTOM_GET, get);
    r.add(CUSTOM_ENV, env);
    r.add(CUSTOM_FETCH, fetch);
    r.add(CUSTOM_SAVE, save);
}

fn dests(l: &Local) -> Destinations {
    Destinations {
        providers: l.providers.custom_registry().path().display().to_string(),
        auth: l.providers.store().path().display().to_string(),
    }
}

fn open(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |(): ()| {
        let names = l.providers.custom_registry().snapshot().map_err(|e| format!("{e:#}"))?.into_keys().collect();
        let keys = l.providers.store().list().into_iter().map(|(id, _)| id).collect();
        Ok(Open { names, keys, dests: dests(l) })
    })
}

/// `id`: the definition and how the store's credential for it reads (never the key itself).
fn get(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |id: String| {
        let def = l.providers.custom_registry().get(&id).map_err(|e| format!("{e:#}"))?;
        let status =
            def.as_ref().and_then(|_| l.providers.store().get(&id)).map_or(KeyStatus::None, |e| match e.origin() {
                Some(Origin::Env(name)) => KeyStatus::Env(name),
                Some(Origin::Cmd(cmd)) => KeyStatus::Command { label: cmd_label(&cmd) },
                Some(Origin::Stored) | None => KeyStatus::Stored,
            });
        Ok(Edit { status, def: def.as_ref().map(endpoint_def), dests: dests(l) })
    })
}

/// A model as the panel edits it; what it does not edit rides along in `opaque`.
pub(crate) fn model_def(m: &CustomModel) -> ModelDef {
    let mut all = match serde_json::to_value(m) {
        Ok(Value::Object(o)) => o,
        _ => Map::new(),
    };
    let opaque = OPAQUE_FIELDS.iter().filter_map(|k| all.remove(*k).map(|v| ((*k).to_string(), v))).collect();
    ModelDef {
        context_window: m.context_window,
        max_tokens: m.max_tokens,
        reasoning: m.reasoning,
        efforts: m.efforts.clone(),
        cost: m.cost,
        extra_body_on: m.extra_body_on.clone(),
        extra_body_off: m.extra_body_off.clone(),
        opaque,
    }
}

fn custom_model(d: &ModelDef) -> Result<CustomModel, String> {
    let mut o = d.opaque.clone();
    let mut put = |k: &str, v: Option<Value>| {
        if let Some(v) = v {
            o.insert(k.into(), v);
        }
    };
    put("context_window", d.context_window.map(Value::from));
    put("max_tokens", d.max_tokens.map(Value::from));
    put("reasoning", json(&d.reasoning));
    if !d.efforts.is_empty() {
        put("efforts", json(&d.efforts));
    }
    put("cost", d.cost.as_ref().and_then(json));
    if !d.extra_body_on.is_empty() {
        put("extra_body_on", json(&d.extra_body_on));
    }
    if !d.extra_body_off.is_empty() {
        put("extra_body_off", json(&d.extra_body_off));
    }
    serde_json::from_value(Value::Object(o)).map_err(|e| e.to_string())
}

fn json<T: Serialize>(v: &T) -> Option<Value> {
    serde_json::to_value(v).ok()
}

pub(crate) fn endpoint_def(p: &CustomProvider) -> EndpointDef {
    EndpointDef {
        label: p.label.clone().unwrap_or_default(),
        base_url: p.base_url.clone(),
        keyless: p.auth == AuthMode::None,
        discover: p.discover,
        models: p.models.iter().map(|(id, m)| (id.clone(), model_def(m))).collect(),
    }
}

pub(crate) fn custom_provider(d: EndpointDef) -> Result<CustomProvider, String> {
    let mut p = CustomProvider::new(&d.base_url);
    p.label = Some(d.label).filter(|l| !l.is_empty());
    p.auth = if d.keyless { AuthMode::None } else { AuthMode::Bearer };
    p.discover = d.discover;
    for (id, m) in &d.models {
        p.models.insert(id.clone(), custom_model(m).map_err(|e| format!("models.\"{id}\": {e}"))?);
    }
    Ok(p)
}

/// `name`: whether the environment variable is set to something other than blanks.
fn env(_: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |name: String| Ok(std::env::var(name).is_ok_and(|v| !v.trim().is_empty())))
}

/// The endpoint's `/models` with the draft's credential. Nothing is written.
fn fetch(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    pending(args, |probe: Probe| {
        let probe = pin_probe(l, probe);
        async move {
            let probe = match probe {
                Ok(p) => p,
                Err(f) => return Ok(f),
            };
            if let Some(key) = probe.credential.as_ref().and_then(|e| e.key.as_deref()) {
                mu_base::secrets::register_stored(&custom::env_hint(&probe.id), key);
            }
            Ok(read_listing(&probe).await)
        }
    })
}

/// Keeps a stored key to its stored `base_url`: the client's `base_url` counts only for an
/// endpoint that has no stored key.
pub(super) fn pin_probe(l: &Local, probe: Probe) -> Result<Pinned, Fetch> {
    let stored = l.providers.store().get(&probe.id);
    let credential = match probe.credential {
        Some(KeyChoice::Stored) => match &stored {
            Some(s) => Some(s.clone()),
            None => return Err(Fetch::Credential(format!("no key is stored for {}", probe.id))),
        },
        Some(choice) => Some(entry_of(choice).map_err(Fetch::Credential)?),
        None => None,
    };
    if stored.is_some() {
        let saved = l.providers.custom_registry().get(&probe.id).ok().flatten();
        let trim = |u: &str| u.trim_end_matches('/').to_string();
        match saved {
            Some(def) if trim(&def.base_url) == trim(&probe.base_url) => {}
            Some(def) => {
                return Err(Fetch::Failed(format!(
                    "the stored key for {} goes only to {}; save the endpoint with the new URL first",
                    probe.id, def.base_url
                )));
            }
            None => return Err(Fetch::Failed(format!("the stored key for {} has no saved endpoint", probe.id))),
        }
    }
    Ok(Pinned { id: probe.id, base_url: probe.base_url, credential })
}

/// A probe with its credential resolved to what the store holds or the client chose.
pub(super) struct Pinned {
    pub id: String,
    pub base_url: String,
    pub credential: Option<Entry>,
}

async fn read_listing(probe: &Pinned) -> Fetch {
    let provider = match CustomProvider::new(&probe.base_url).validated(&probe.id) {
        Ok(p) => p,
        Err(e) => return Fetch::Failed(mu_base::secrets::redact_keys(&format!("{e:#}"))),
    };
    let key = match &probe.credential {
        Some(entry) => match resolve_entry(&probe.id, entry).await {
            Ok(r) => Some(r.key),
            Err(e) => return Fetch::Credential(mu_base::secrets::redact_keys(&format!("{e:#}"))),
        },
        None => None,
    };
    match custom_fetch(&provider, key.as_deref()).await {
        Ok(rows) => Fetch::Listed(rows),
        Err(DiscoverError::Rejected(m)) => Fetch::Rejected(m),
        Err(DiscoverError::Failed(m)) => Fetch::Failed(m),
    }
}

/// Writes the definition, then the key, then caches the listing that was read.
fn save(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |saved: Saved| {
        let Saved { id, provider, entry, editing, key_changed, listed } = saved;
        let provider = custom_provider(provider)?;
        if entry == Some(KeyChoice::Stored) && !(editing && !key_changed) {
            return Err("the key shown as stored was not entered; enter the key again".into());
        }
        let (registry, store) = (l.providers.custom_registry(), l.providers.store());
        let written = if editing {
            // An edit only writes the key it was given; otherwise the stored one stays.
            let key = match (key_changed, entry) {
                (true, Some(choice)) => KeyEdit::Set(entry_of(choice)?),
                _ => KeyEdit::Keep,
            };
            custom::update(registry, store, &id, provider, key)
        } else {
            custom::save(registry, store, &id, provider, entry.map(entry_of).transpose()?)
        };
        Ok(match written {
            Ok(p) => {
                if let Some(rows) = listed {
                    custom_commit(&p, rows);
                }
                Outcome::Saved
            }
            Err(e) => Outcome::Failed { written: matches!(e, SaveError::KeyNotSaved { .. }), message: e.to_string() },
        })
    })
}
