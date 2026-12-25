//! What the local Codex CLI (`codex app-server`) advertises via `model/list`. Cached per profile in
//! `codex-models.json`, keyed by the configured command, because another install may offer other models.

use mu_base::config::MuCodex;
use mu_codex::protocol::ModelInfo;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Mutex;

#[derive(Default, PartialEq, Clone, Serialize, Deserialize)]
struct Entry {
    #[serde(default)]
    models: Vec<ModelInfo>,
}

type File = BTreeMap<String, Entry>;

static WRITING: Mutex<()> = Mutex::new(());

fn cache() -> mu_base::jsoncache::JsonCache {
    mu_base::jsoncache::JsonCache::new(mu_common::paths::profile_home().join("codex-models.json"))
}

fn load() -> File {
    cache().load(|t| serde_json::from_str(t).ok()).unwrap_or_default()
}

fn key(cfg: &MuCodex) -> String {
    cfg.command.as_deref().unwrap_or("codex").to_string()
}

fn update(cfg: &MuCodex, change: impl FnOnce(&mut Entry)) {
    let _guard = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let mut file = load();
    let entry = file.entry(key(cfg)).or_default();
    let before = entry.clone();
    change(entry);
    if *entry != before
        && let Ok(text) = serde_json::to_string(&file)
    {
        cache().save(&text);
    }
}

/// The last model list Codex advertised; empty when never fetched.
pub fn models(cfg: &MuCodex) -> Vec<ModelInfo> {
    load().remove(&key(cfg)).unwrap_or_default().models
}

/// An empty list never replaces a good one.
pub fn save_models(cfg: &MuCodex, models: &[ModelInfo]) {
    if !models.is_empty() {
        update(cfg, |e| e.models = models.to_vec());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(id: &str) -> ModelInfo {
        ModelInfo {
            id: id.into(),
            model: id.into(),
            display_name: id.into(),
            description: String::new(),
            hidden: false,
            supported_reasoning_efforts: Vec::new(),
            default_reasoning_effort: None,
            input_modalities: Vec::new(),
        }
    }

    #[test]
    fn list_persists_per_install_and_empty_never_clobbers() {
        mu_testutil::home();
        let a = MuCodex { command: Some("/bin/codex-a".into()), ..Default::default() };
        let b = MuCodex { command: Some("/bin/codex-b".into()), ..Default::default() };

        assert!(models(&a).is_empty());
        save_models(&a, &[info("gpt-6.3-astra")]);
        save_models(&a, &[]);
        assert_eq!(models(&a), [info("gpt-6.3-astra")]);
        assert!(models(&b).is_empty());
        assert!(mu_common::paths::profile_home().join("codex-models.json").is_file());
    }
}
