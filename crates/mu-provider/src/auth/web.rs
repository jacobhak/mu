//! The user's web search choice, stored next to the keys in `auth.json`. Exactly one backend is
//! used at a time and nothing is contacted until the user has chosen one.

use super::store::Store;
pub use mu_base::web_search::{SearchBackend, WebSearch, about, default_model, key_id, label, parse_backend};

#[derive(Clone, Debug, PartialEq)]
pub enum WebStatus {
    Ready(WebSearch),
    Off,
    NotSetUp,
}

pub fn status(store: &Store) -> WebStatus {
    let Some(w) = store.web() else { return WebStatus::NotSetUp };
    match w.backend {
        SearchBackend::Off => WebStatus::Off,
        b if w.keyless => {
            if w.approved.is_some() && matches!(b, SearchBackend::Parallel | SearchBackend::Exa) {
                WebStatus::Ready(w)
            } else {
                WebStatus::NotSetUp
            }
        }
        SearchBackend::ClaudeCode => WebStatus::Ready(w),
        b => match key_id(b) {
            Some(id) if store.has(id) => WebStatus::Ready(w),
            _ => WebStatus::NotSetUp,
        },
    }
}

/// `core/webSearch` supplies only the chosen backend's credentials or CLI settings.
/// Errors must not include key text.
pub async fn plugin_config(
    store: &Store,
    cfg: Option<&mu_base::config::MuConfig>,
) -> Result<serde_json::Value, String> {
    use serde_json::json;
    let WebStatus::Ready(w) = status(store) else { return Ok(json!({ "backend": null })) };
    if w.backend == SearchBackend::ClaudeCode {
        let claude = &cfg.ok_or("Claude Code settings unavailable")?.claude;
        if !claude.enabled {
            return Err("Claude Code is disabled in config.toml".into());
        }
        let home = store.path().parent().ok_or("Missing profile directory")?;
        let command = mu_claude::resolve_command(claude.command.as_deref(), home)
            .ok_or("Claude Code not found. Install claude or set [claude] command in config.toml.")?;
        return Ok(json!({"backend": w.backend, "command": command, "configDir": claude.config_dir}));
    }
    let (mut key, mut base_url) = (None, None);
    if !w.keyless {
        let id = key_id(w.backend).ok_or("web search has no key to resolve")?;
        let r = store.resolve(id).await.map_err(|e| e.to_string())?;
        (key, base_url) = (Some(r.key), r.base_url);
    }
    let backend = serde_json::to_value(w.backend).map_err(|e| e.to_string())?;
    let model = w.model.clone().or_else(|| default_model(w.backend).map(String::from));
    Ok(json!({ "backend": backend, "keyless": w.keyless, "key": key, "baseUrl": base_url, "model": model }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::store::Entry;
    use std::path::PathBuf;

    fn store(tag: &str) -> (Store, PathBuf) {
        let d = std::env::temp_dir().join(format!("mu-web-{tag}-{}", uuid::Uuid::new_v4()));
        (Store::at(d.join("auth.json")), d)
    }

    #[test]
    fn status_covers_every_case() {
        let (s, d) = store("status");
        assert_eq!(status(&s), WebStatus::NotSetUp);
        s.set_web(Some(WebSearch::off())).unwrap();
        assert_eq!(status(&s), WebStatus::Off);
        // A hand-edited keyless entry without approval is not set up.
        let unapproved = WebSearch { approved: None, ..WebSearch::keyless(SearchBackend::Exa, String::new()) };
        s.set_web(Some(unapproved)).unwrap();
        assert_eq!(status(&s), WebStatus::NotSetUp);
        // Keyless is only for Parallel and Exa.
        s.set_web(Some(WebSearch::keyless(SearchBackend::Openai, "2026-01-01T00:00:00Z".into()))).unwrap();
        assert_eq!(status(&s), WebStatus::NotSetUp);
        let ok = WebSearch::keyless(SearchBackend::Parallel, "2026-01-01T00:00:00Z".into());
        s.set_web(Some(ok.clone())).unwrap();
        assert_eq!(status(&s), WebStatus::Ready(ok));
        let keyed = WebSearch::selected(SearchBackend::Openai);
        s.set_web(Some(keyed.clone())).unwrap();
        assert_eq!(status(&s), WebStatus::NotSetUp);
        s.set("openai", Entry::literal("sk-test-0123456789")).unwrap();
        assert_eq!(status(&s), WebStatus::Ready(keyed));
        s.remove("openai").unwrap();
        assert_eq!(status(&s), WebStatus::NotSetUp);
        s.set_web(None).unwrap();
        assert_eq!(s.web(), None);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn settings_round_trip_and_survive_key_writes() {
        let (s, d) = store("roundtrip");
        let w = WebSearch::keyless(SearchBackend::Exa, "2026-01-01T00:00:00Z".into());
        s.set_web(Some(w.clone())).unwrap();
        s.set("openai", Entry::literal("sk-test-0123456789")).unwrap();
        assert_eq!(s.web(), Some(w));
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(s.path()).unwrap()).unwrap();
        assert_eq!(v["web"]["backend"], "exa");
        assert_eq!(v["web"]["keyless"], true);
        assert_eq!(v["web"]["approved"], "2026-01-01T00:00:00Z");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn cli_search_respects_runtime_settings_and_never_resolves_a_key() {
        use mu_testutil::block_on as rt;
        let (s, d) = store("cli");
        let mut cfg = mu_base::config::MuConfig::default();
        s.set_web(Some(WebSearch::selected(SearchBackend::ClaudeCode))).unwrap();
        cfg.claude.command = Some("./test-claude".into());
        cfg.claude.config_dir = Some(d.join("account"));
        std::fs::write(d.join("test-claude"), "").unwrap();
        let c = rt(plugin_config(&s, Some(&cfg))).unwrap();
        assert_eq!(c["backend"], "claude-code");
        assert_eq!(c["command"], d.join("./test-claude").to_str().unwrap());
        assert_eq!(c["configDir"], d.join("account").to_str().unwrap());
        assert!(c.get("key").is_none());
        cfg.claude.enabled = false;
        assert!(rt(plugin_config(&s, Some(&cfg))).unwrap_err().contains("disabled"));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn plugin_config_carries_the_resolved_key_and_model() {
        use mu_testutil::block_on as rt;
        let (s, d) = store("config");
        assert_eq!(rt(plugin_config(&s, None)).unwrap()["backend"], serde_json::Value::Null);
        s.set_web(Some(WebSearch::keyless(SearchBackend::Exa, "2026-01-01T00:00:00Z".into()))).unwrap();
        let c = rt(plugin_config(&s, None)).unwrap();
        assert_eq!(
            (c["backend"].as_str(), c["keyless"].as_bool(), c["key"].is_null()),
            (Some("exa"), Some(true), true)
        );
        s.set_web(Some(WebSearch::selected(SearchBackend::Openai))).unwrap();
        s.set("openai", Entry::literal("sk-test-0123456789")).unwrap();
        let c = rt(plugin_config(&s, None)).unwrap();
        assert_eq!(c["key"], "sk-test-0123456789");
        assert_eq!(c["model"], "gpt-5.5");
        s.set("openai", Entry::reference("$MU_TEST_SURELY_UNSET_VAR").unwrap()).unwrap();
        assert!(rt(plugin_config(&s, None)).unwrap_err().contains("not set"));
        let _ = std::fs::remove_dir_all(d);
    }
}
