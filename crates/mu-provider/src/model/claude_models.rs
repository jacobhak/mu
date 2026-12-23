//! What the local Claude Code CLI says about its models: the list it advertises and the context window
//! of each model mu has run. Cached per profile in `claude-models.json`, keyed by the configured command
//! and config directory, because another install or account may offer other models.

use mu_base::config::MuClaude;
use mu_claude::ModelInfo;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Mutex;

#[derive(Default, PartialEq, Clone, Serialize, Deserialize)]
struct Entry {
    #[serde(default)]
    models: Vec<ModelInfo>,
    /// By the selector passed to `--model`, so an alias keeps its own window.
    #[serde(default)]
    windows: BTreeMap<String, u32>,
}

type File = BTreeMap<String, Entry>;

static WRITING: Mutex<()> = Mutex::new(());

fn cache() -> mu_base::jsoncache::JsonCache {
    mu_base::jsoncache::JsonCache::new(mu_common::paths::profile_home().join("claude-models.json"))
}

fn load() -> File {
    cache().load(|t| serde_json::from_str(t).ok()).unwrap_or_default()
}

fn key(cfg: &MuClaude) -> String {
    let dir = cfg.config_dir.as_ref().map(|d| d.display().to_string()).unwrap_or_default();
    format!("{}|{dir}", cfg.command.as_deref().unwrap_or("claude"))
}

fn update(cfg: &MuClaude, change: impl FnOnce(&mut Entry)) {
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

/// The last model list Claude Code advertised; empty when it was never asked.
pub fn models(cfg: &MuClaude) -> Vec<ModelInfo> {
    load().remove(&key(cfg)).unwrap_or_default().models
}

/// An empty list never replaces a good one.
pub fn save_models(cfg: &MuClaude, models: &[ModelInfo]) {
    if !models.is_empty() {
        update(cfg, |e| e.models = models.to_vec());
    }
}

/// The context window Claude Code reported for `selector`, once it has run that model.
pub fn window(cfg: &MuClaude, selector: &str) -> Option<u32> {
    load().get(&key(cfg))?.windows.get(selector).copied()
}

pub fn save_window(cfg: &MuClaude, selector: &str, window: u32) {
    update(cfg, |e| {
        e.windows.insert(selector.into(), window);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::client::{Providers, no_gateway};
    use mu_base::config::Configs;
    use std::rc::Rc;

    fn install(command: &str) -> MuClaude {
        MuClaude { command: Some(command.into()), ..Default::default() }
    }

    fn info(value: &str) -> ModelInfo {
        ModelInfo { value: value.into(), display_name: value.into(), description: String::new(), supports_effort: None }
    }

    #[test]
    fn a_list_and_its_windows_are_kept_per_install() {
        mu_testutil::home();
        let (a, b) = (install("/list/a"), install("/list/b"));
        save_window(&a, "opus", 1_000_000);
        save_models(&a, &[info("opus")]);
        save_models(&a, &[]);
        assert_eq!(models(&a), [info("opus")]);
        assert_eq!(window(&a, "opus"), Some(1_000_000));
        assert!(models(&b).is_empty());
        assert_eq!(window(&b, "opus"), None);
    }

    #[test]
    fn a_reported_window_resolves_and_models_toml_still_wins() {
        mu_testutil::home();
        let resolve = |toml: &str| {
            let mut cfg = Configs::from_models_toml(toml);
            cfg.mu.claude = install("/resolve");
            let p = Providers::for_tests(Rc::new(cfg), no_gateway());
            p.resolve("claude-code/opus").unwrap().0.context_window
        };
        assert_eq!(resolve(""), mu_base::models::DEFAULT_WINDOW);
        save_window(&install("/resolve"), "opus", 1_000_000);
        assert_eq!(resolve(""), 1_000_000);
        assert_eq!(resolve("[models.\"claude-code/opus\"]\ncontext_window = 300000\n"), 300_000);
    }
}
