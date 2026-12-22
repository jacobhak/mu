//! `/memory`: the memory plugin's files, log, commits and reverts (table row "/memory"). Editing a
//! memory file goes through `read_file` and `write_file` (see `plans`).

use super::local::{Local, Registry};
use super::permissions::edit_config;
use super::{Answer, pending, ready};
use mu_common::paths;
use mu_front::host::memory::{MemoryConfigChange, SET_MEMORY_CONFIG};
use serde_json::Value;
use std::rc::Rc;
use std::time::Duration;
use toml_edit::{DocumentMut, Item, Table};

pub use mu_front::host::memory::{PLUGIN_REQUEST, PluginRequest};

/// The only plugin the UI may ask by name.
const PLUGIN: &str = "memory";

pub(super) fn register(r: &mut Registry) {
    r.add(PLUGIN_REQUEST, plugin_request);
    r.add(SET_MEMORY_CONFIG, |_, args| {
        ready(args, |change: MemoryConfigChange| edit_config(&paths::config_path(), |doc| set_config(doc, change)))
    });
}

fn set_config(doc: &mut DocumentMut, change: MemoryConfigChange) -> Result<(), String> {
    change.validate()?;
    let (key, mut value) = match change {
        MemoryConfigChange::Review(on) => ("review", toml_edit::Value::from(on)),
        MemoryConfigChange::UserCap(n) => ("user_cap", n.into()),
        MemoryConfigChange::ProjectCap(n) => ("project_cap", n.into()),
    };
    let section = doc.as_table_mut().entry("memory").or_insert_with(|| Item::Table(Table::new()));
    let section = section.as_table_like_mut().ok_or("[memory] is not a table; edit it by hand")?;
    if let Some(old) = section.get(key).and_then(Item::as_value) {
        *value.decor_mut() = old.decor().clone();
    }
    section.insert(key, Item::Value(value));
    Ok(())
}

fn plugin_request(l: &Rc<Local>, args: Value) -> Answer {
    let l = l.clone();
    pending(args, move |a: PluginRequest| async move {
        if a.plugin != PLUGIN {
            return Err(format!("the host answers requests for the {PLUGIN} plugin only, not {}", a.plugin));
        }
        let reply = l.plugins.request(&a.plugin, &a.method, a.params, Duration::from_secs(a.timeout_secs)).await?;
        if a.method == "memory/files" {
            for key in ["files", "notes"] {
                for f in reply[key].as_array().into_iter().flatten() {
                    if let Some(path) = f["path"].as_str() {
                        l.handed_out.hand_out(std::path::Path::new(path));
                    }
                }
            }
        }
        Ok(reply)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_one_memory_setting_without_changing_other_keys_or_comments() {
        let mut doc = "[memory]\nreview = true # background\nproject_cap = 4000\n\n[theme]\nsource = 'native'\n"
            .parse::<DocumentMut>()
            .unwrap();
        set_config(&mut doc, MemoryConfigChange::Review(false)).unwrap();
        set_config(&mut doc, MemoryConfigChange::UserCap(900)).unwrap();
        let saved = doc.to_string();
        assert!(saved.contains("review = false # background"));
        assert!(saved.contains("user_cap = 900"));
        assert!(saved.contains("project_cap = 4000"));
        assert!(saved.contains("source = 'native'"));
        assert!(set_config(&mut doc, MemoryConfigChange::ProjectCap(0)).is_err());
        assert_eq!(doc.to_string(), saved);
    }
}
