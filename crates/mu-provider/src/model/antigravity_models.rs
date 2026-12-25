//! What the local Antigravity CLI advertises over ACP (`availableModels`). Cached per profile in
//! `antigravity-models.json`, keyed by the configured command, `--gemini-dir` and `--app-data-dir`,
//! because another install or profile may offer other models.

use mu_antigravity::ModelInfo;
use mu_base::config::MuAntigravity;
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
    mu_base::jsoncache::JsonCache::new(mu_common::paths::profile_home().join("antigravity-models.json"))
}

fn load() -> File {
    cache().load(|t| serde_json::from_str(t).ok()).unwrap_or_default()
}

fn key(cfg: &MuAntigravity) -> String {
    let dir = cfg.gemini_dir.as_ref().map(|d| d.display().to_string());
    serde_json::to_string(&(cfg.command.as_deref(), dir.as_deref(), cfg.app_data_dir.as_deref())).unwrap_or_default()
}

fn update(cfg: &MuAntigravity, change: impl FnOnce(&mut Entry)) {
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

/// The last model list Antigravity advertised; empty when never fetched.
pub fn models(cfg: &MuAntigravity) -> Vec<ModelInfo> {
    load().remove(&key(cfg)).unwrap_or_default().models
}

/// An empty list never replaces a good one.
pub fn save_models(cfg: &MuAntigravity, models: &[ModelInfo]) {
    if !models.is_empty() {
        update(cfg, |e| e.models = models.to_vec());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn info(id: &str, name: &str) -> ModelInfo {
        ModelInfo { id: id.into(), name: name.into(), description: None }
    }

    #[test]
    fn list_persists_per_install_and_empty_never_clobbers() {
        mu_testutil::home();
        let a = MuAntigravity {
            command: Some("/bin/agy-a".into()),
            gemini_dir: Some(PathBuf::from("/tmp/g-a")),
            app_data_dir: Some("app-a".into()),
            ..Default::default()
        };
        let b = MuAntigravity { command: Some("/bin/agy-b".into()), ..a.clone() };
        let c = MuAntigravity { gemini_dir: Some(PathBuf::from("/tmp/g-c")), ..a.clone() };
        let d = MuAntigravity { app_data_dir: Some("app-d".into()), ..a.clone() };

        assert!(models(&a).is_empty());
        save_models(&a, &[info("gemini-4-neon-low", "Gemini 4 Neon (Low)")]);
        save_models(&a, &[]);
        assert_eq!(models(&a), [info("gemini-4-neon-low", "Gemini 4 Neon (Low)")]);
        assert!(models(&b).is_empty());
        assert!(models(&c).is_empty());
        assert!(models(&d).is_empty());
        assert!(mu_common::paths::profile_home().join("antigravity-models.json").is_file());
    }
}
