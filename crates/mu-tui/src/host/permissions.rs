//! Permission defaults (table row "/permissions"): what `config.toml` `[permissions]` and a project's stored
//! grants say, and the edits to them. A session keeps the mode it was toggled to unless its configured mode
//! changes (`Gate::reload`).

use super::local::Registry;
use super::{Answer, pending, ready};
use mu_base::config::Configs;
use mu_base::permissions::{Grant, RuleSet};
use mu_common::fs::{self, FileLock};
use mu_common::paths;
use mu_tools::permissions::{GrantOutcome, add_global, add_project, load_project, project_file};
use std::path::{Path, PathBuf};
use toml_edit::{DocumentMut, InlineTable, Item, Table, Value};

pub use mu_front::host::permissions::{
    PERMISSIONS_ADD_RULE, PERMISSIONS_REMOVE_GRANT, PERMISSIONS_REMOVE_RULE, PERMISSIONS_SET_MODE,
    PERMISSIONS_SET_READONLY_BASH, PERMISSIONS_STATE, PermissionsState, ProjectGrants, RemoveGrant, RemoveRule,
    RuleEntry, SetMode, SetReadonlyBash, StateArgs, modes,
};

use mu_front::host::permissions::{AddGrant, PERMISSIONS_ADD_GRANT, validate_rule_pattern};

pub(super) fn register(r: &mut Registry) {
    r.add(PERMISSIONS_STATE, |_, args| pending(args, |a: StateArgs| async move { read_state(a.dir).await }));
    r.add(PERMISSIONS_SET_MODE, |_, args| {
        ready(args, |a: SetMode| {
            edit_config(&paths::config_path(), |doc| set_value(doc, "mode", a.mode.as_str().into()))
        })
    });
    r.add(PERMISSIONS_SET_READONLY_BASH, |_, args| {
        ready(args, |a: SetReadonlyBash| {
            edit_config(&paths::config_path(), |doc| set_value(doc, "readonly_bash", a.on.into()))
        })
    });
    r.add(PERMISSIONS_ADD_RULE, add_rule_call);
    r.add(PERMISSIONS_ADD_GRANT, add_grant_call);
    r.add(PERMISSIONS_REMOVE_RULE, |_, args| {
        ready(args, |a: RemoveRule| {
            let path = paths::config_path();
            edit_config(&path, |doc| {
                remove_rule(doc, &["permissions", "rules"], &a.tool, &a.pattern)
                    .map_err(|e| format!("{e}; if it comes from the shared config.toml, remove it from that file"))
            })
        })
    });
    r.add(PERMISSIONS_REMOVE_GRANT, |_, args| {
        pending(args, |a: RemoveGrant| async move {
            let key = project_key(&a.dir).await?;
            let file = project_file(&key);
            edit_config(&file, |doc| {
                if let Some(stored) = doc.get("root").and_then(Item::as_str)
                    && Path::new(stored) != key
                {
                    return Err(format!("{}: holds grants for {stored}, not {}", file.display(), key.display()));
                }
                remove_rule(doc, &["rules"], &a.tool, &a.pattern)
            })
        })
    });
}

fn add_rule_call(l: &std::rc::Rc<super::local::Local>, args: serde_json::Value) -> Answer {
    ready(args, |a: RuleEntry| {
        validate(l, &a.tool, &a.pattern)?;
        edit_config(&paths::config_path(), |doc| add_rule(doc, &["permissions", "rules"], &a))
    })
}

fn add_grant_call(l: &std::rc::Rc<super::local::Local>, args: serde_json::Value) -> Answer {
    let l = l.clone();
    pending(args, |a: AddGrant| async move {
        validate(&l, &a.tool, &a.pattern)?;
        let grant = Grant { tool: a.tool, patterns: vec![a.pattern], wider: Vec::new() };
        let outcome = match a.dir {
            Some(dir) => add_project(&project_key(&dir).await?, &grant),
            None => add_global(&grant),
        }
        .map_err(|error| {
            if error.contains("fix it by hand") {
                "The grants file contains invalid TOML; fix it by hand".into()
            } else {
                error
            }
        })?;
        match outcome {
            GrantOutcome::Written => Ok(()),
            GrantOutcome::AlreadyCovered(_) => Err("The grant is already covered by a stored rule".into()),
        }
    })
}

async fn project_key(dir: &str) -> Result<PathBuf, String> {
    let dir = Path::new(dir);
    if !dir.is_absolute() {
        return Err(format!("{}: the directory must be an absolute path", dir.display()));
    }
    Ok(mu_base::git::main_checkout(dir).await)
}

fn entries(rules: &RuleSet) -> Vec<RuleEntry> {
    rules
        .0
        .iter()
        .map(|(tool, r)| RuleEntry { tool: tool.clone(), pattern: r.pattern.clone(), action: r.action })
        .collect()
}

async fn read_state(dir: Option<String>) -> Result<PermissionsState, String> {
    let config = Configs::load();
    let p = &config.mu.permissions;
    let mut warnings = Vec::new();
    if config.warnings.iter().any(|w| w.contains("[permissions")) {
        warnings.push("Check [permissions] in config.toml: some settings are invalid or were ignored.".into());
    }
    let project = match dir {
        None => None,
        Some(dir) => {
            let key = project_key(&dir).await?;
            let mut project_warnings = Vec::new();
            let rules = load_project(&key, &mut project_warnings);
            if !project_warnings.is_empty() {
                warnings.push("Check the project's grants file: some rules could not be loaded.".into());
            }
            Some(ProjectGrants {
                root: key.to_string_lossy().into_owned(),
                file: project_file(&key).to_string_lossy().into_owned(),
                rules: entries(&rules),
            })
        }
    };
    Ok(PermissionsState {
        mode: p.mode,
        readonly_bash: p.readonly_bash,
        rules: entries(&p.rules),
        modes: modes(),
        project,
        warnings,
    })
}

fn validate(l: &super::local::Local, tool: &str, pattern: &str) -> Result<(), String> {
    validate_rule_pattern(tool, pattern)?;
    if !tool.contains(['*', '?'])
        && !mu_tools::tools::is_builtin(tool)
        && !l.plugins.tool_defs().iter().any(|d| d.name == tool)
    {
        return Err("Unknown tool".into());
    }
    Ok(())
}

/// Changes `path` under its lock, keeping comments and everything else, and writes it atomically.
pub(super) fn edit_config(path: &Path, f: impl FnOnce(&mut DocumentMut) -> Result<(), String>) -> Result<(), String> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let lock_path = path.with_file_name(format!("{name}.lock"));
    let _lock = FileLock::exclusive(&lock_path).map_err(|e| format!("{}: {e}", lock_path.display()))?;
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let mut doc: DocumentMut =
        text.parse().map_err(|_: toml_edit::TomlError| format!("{}: invalid TOML; fix it by hand", path.display()))?;
    f(&mut doc)?;
    fs::write_atomic(path, doc.to_string().as_bytes()).map_err(|e| format!("{}: {e}", path.display()))
}

fn table_at<'a>(doc: &'a mut DocumentMut, section: &[&str], create: bool) -> Result<Option<&'a mut Table>, String> {
    let mut table = doc.as_table_mut();
    for (i, key) in section.iter().enumerate() {
        if !create && !table.contains_key(key) {
            return Ok(None);
        }
        let item = table.entry(key).or_insert_with(|| {
            let mut t = Table::new();
            t.set_implicit(true);
            Item::Table(t)
        });
        table = item
            .as_table_mut()
            .ok_or_else(|| format!("[{}] is not a table; edit it by hand", section[..=i].join(".")))?;
    }
    Ok(Some(table))
}

fn set_value(doc: &mut DocumentMut, key: &str, mut v: Value) -> Result<(), String> {
    let table = table_at(doc, &["permissions"], true)?.ok_or("no [permissions] table")?;
    if let Some(old) = table.get(key).and_then(Item::as_value) {
        *v.decor_mut() = old.decor().clone();
    }
    table.insert(key, Item::Value(v));
    Ok(())
}

fn action_value(a: mu_base::permissions::Action) -> Value {
    Value::from(a.as_str())
}

/// Sets `tool`/`pattern` to the action, replacing what the file said for exactly that pair.
fn add_rule(doc: &mut DocumentMut, section: &[&str], r: &RuleEntry) -> Result<(), String> {
    let table = table_at(doc, section, true)?.ok_or("no rules table")?;
    let whole = r.pattern == "*";
    match table.get_mut(&r.tool) {
        None => {
            let item = if whole {
                action_value(r.action)
            } else {
                let mut t = InlineTable::new();
                t.insert(&r.pattern, action_value(r.action));
                Value::InlineTable(t)
            };
            table.insert(&r.tool, Item::Value(item));
        }
        Some(Item::Value(Value::String(old))) => {
            if whole {
                let mut next = toml_edit::Formatted::new(r.action.as_str().to_owned());
                *next.decor_mut() = old.decor().clone();
                *old = next;
            } else {
                let mut t = InlineTable::new();
                t.insert("*", Value::from(old.value().as_str()));
                t.insert(&r.pattern, action_value(r.action));
                table.insert(&r.tool, Item::Value(Value::InlineTable(t)));
            }
        }
        Some(Item::Value(Value::InlineTable(t))) => {
            t.insert(&r.pattern, action_value(r.action));
        }
        Some(Item::Table(t)) => {
            t.insert(&r.pattern, Item::Value(action_value(r.action)));
        }
        Some(_) => return Err(format!("{} is not an action or a table; edit it by hand", r.tool)),
    }
    Ok(())
}

/// Removes exactly one stored rule; a rule the file does not hold is an error, never a silent success.
fn remove_rule(doc: &mut DocumentMut, section: &[&str], tool: &str, pattern: &str) -> Result<(), String> {
    let missing = || format!("no rule for {tool} \"{pattern}\" is stored in this file");
    let table = table_at(doc, section, false)?.ok_or_else(missing)?;
    let emptied = match table.get_mut(tool) {
        Some(Item::Value(Value::String(_))) if pattern == "*" => true,
        Some(Item::Value(Value::InlineTable(t))) => t.remove(pattern).map(|_| t.is_empty()).ok_or_else(missing)?,
        Some(Item::Table(t)) => t.remove(pattern).map(|_| t.is_empty()).ok_or_else(missing)?,
        _ => return Err(missing()),
    };
    if emptied {
        table.remove(tool);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_base::permissions::{Action, PermissionMode};

    fn doc(text: &str) -> DocumentMut {
        text.parse().unwrap()
    }

    fn rule(tool: &str, pattern: &str, action: Action) -> RuleEntry {
        RuleEntry { tool: tool.into(), pattern: pattern.into(), action }
    }

    #[test]
    fn rules_are_added_replaced_and_removed_keeping_the_rest() {
        let mut d = doc("# keep\n[theme]\nname = \"x\"\n\n[permissions]\nmode = \"ask\"\n");
        let s = ["permissions", "rules"];
        add_rule(&mut d, &s, &rule("bash", "git push *", Action::Deny)).unwrap();
        add_rule(&mut d, &s, &rule("bash", "rm *", Action::Ask)).unwrap();
        add_rule(&mut d, &s, &rule("bash", "git push *", Action::Ask)).unwrap();
        add_rule(&mut d, &s, &rule("mcp__gh_*", "*", Action::Allow)).unwrap();
        let t: toml::Table = d.to_string().parse().unwrap();
        assert_eq!(t["permissions"]["mode"].as_str(), Some("ask"));
        assert_eq!(t["permissions"]["rules"]["bash"]["git push *"].as_str(), Some("ask"));
        assert_eq!(t["permissions"]["rules"]["bash"]["rm *"].as_str(), Some("ask"));
        assert_eq!(t["permissions"]["rules"]["mcp__gh_*"].as_str(), Some("allow"));
        assert!(d.to_string().contains("# keep"));

        remove_rule(&mut d, &s, "bash", "git push *").unwrap();
        remove_rule(&mut d, &s, "bash", "rm *").unwrap();
        remove_rule(&mut d, &s, "mcp__gh_*", "*").unwrap();
        let t: toml::Table = d.to_string().parse().unwrap();
        assert!(
            t["permissions"].as_table().unwrap().get("rules").is_none_or(|r| r.as_table().unwrap().is_empty()),
            "{t:?}"
        );
        assert_eq!(t["theme"]["name"].as_str(), Some("x"));
        assert!(remove_rule(&mut d, &s, "bash", "rm *").unwrap_err().contains("no rule"));
    }

    #[test]
    fn a_whole_tool_rule_stays_when_a_pattern_is_added_beside_it() {
        let mut d = doc("[permissions.rules]\nfetch = \"allow\"\n");
        add_rule(&mut d, &["permissions", "rules"], &rule("fetch", "https://x/*", Action::Deny)).unwrap();
        let t: toml::Table = d.to_string().parse().unwrap();
        assert_eq!(t["permissions"]["rules"]["fetch"]["*"].as_str(), Some("allow"));
        assert_eq!(t["permissions"]["rules"]["fetch"]["https://x/*"].as_str(), Some("deny"));
    }

    #[test]
    fn bad_rules_are_refused_with_a_reason() {
        assert!(validate_rule_pattern("", "*").is_err());
        assert!(validate_rule_pattern("ba sh", "*").is_err());
        assert!(validate_rule_pattern("bash", "").unwrap_err().contains("empty"));
        assert!(validate_rule_pattern("bash", "  ").is_err());
        assert!(validate_rule_pattern("todo", "x *").unwrap_err().contains("whole calls"));
        assert!(validate_rule_pattern("todo", "*").is_ok());
        assert!(validate_rule_pattern("bash", "cargo test *").is_ok());
        let bad: Result<RuleEntry, _> =
            serde_json::from_value(serde_json::json!({"tool": "bash", "pattern": "*", "action": "yes"}));
        assert!(bad.is_err(), "an unknown action never becomes allow");
        let mut d = doc("[permissions]\nrules = 3\n");
        assert!(
            add_rule(&mut d, &["permissions", "rules"], &rule("bash", "*", Action::Allow))
                .unwrap_err()
                .contains("not a table")
        );
    }

    #[tokio::test]
    async fn the_state_reads_back_every_change_and_the_project_grants() {
        mu_testutil::home();
        let config = paths::config_path();
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        let _ = std::fs::remove_file(&config);
        let state = read_state(None).await.unwrap();
        assert_eq!(state.mode, PermissionMode::Yolo);
        assert!(state.readonly_bash && state.rules.is_empty() && state.project.is_none());
        assert_eq!(state.modes.len(), 3);

        edit_config(&config, |d| set_value(d, "mode", "edits".into())).unwrap();
        edit_config(&config, |d| set_value(d, "readonly_bash", false.into())).unwrap();
        edit_config(&config, |d| add_rule(d, &["permissions", "rules"], &rule("bash", "rm *", Action::Deny))).unwrap();
        let state = read_state(Some("/tmp/mu-permissions-host-test".into())).await.unwrap();
        assert_eq!(state.mode, PermissionMode::Edits);
        assert!(!state.readonly_bash);
        assert_eq!(state.rules, [rule("bash", "rm *", Action::Deny)]);
        let project = state.project.unwrap();
        assert_eq!(project.root, "/tmp/mu-permissions-host-test");
        assert!(project.rules.is_empty());

        let key = Path::new("/tmp/mu-permissions-host-test");
        mu_tools::permissions::add_project(
            key,
            &mu_base::permissions::Grant { tool: "write".into(), patterns: vec!["src/*".into()], wider: Vec::new() },
        )
        .unwrap();
        let state = read_state(Some(key.to_string_lossy().into())).await.unwrap();
        let grants = state.project.unwrap().rules;
        assert!(grants.contains(&rule("edit", "src/*", Action::Allow)), "{grants:?}");
        let file = project_file(key);
        edit_config(&file, |d| remove_rule(d, &["rules"], "edit", "src/*")).unwrap();
        let state = read_state(Some(key.to_string_lossy().into())).await.unwrap();
        assert!(!state.project.unwrap().rules.contains(&rule("edit", "src/*", Action::Allow)));
        assert!(std::fs::read_to_string(&file).unwrap().contains("root = "), "the file keeps its root");

        assert!(read_state(Some("relative/dir".into())).await.unwrap_err().contains("absolute"));
        assert!(project_key("src").await.is_err());
    }
}
