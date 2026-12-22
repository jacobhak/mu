//! The sample host's permissions state for Settings: the default mode, read-only bash, the global rules and each
//! project's stored grants. Replies are the host's own wire types; the validation matches the real handlers.

use std::collections::BTreeMap;

use mu_base::permissions::{Action, PermissionMode};
use mu_front::host::permissions::{
    AddGrant, PERMISSIONS_ADD_GRANT, PERMISSIONS_ADD_RULE, PERMISSIONS_REMOVE_GRANT, PERMISSIONS_REMOVE_RULE,
    PERMISSIONS_SET_MODE, PERMISSIONS_SET_READONLY_BASH, PERMISSIONS_STATE, PermissionsState, ProjectGrants,
    RemoveGrant, RemoveRule, RuleEntry, SetMode, SetReadonlyBash, StateArgs, modes, validate_rule_pattern,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::host_settings::Answered;

const PROFILE: &str = "/home/demo/.mu";

pub(super) struct Sample {
    mode: PermissionMode,
    readonly_bash: bool,
    rules: Vec<RuleEntry>,
    grants: BTreeMap<String, Vec<RuleEntry>>,
}

fn entry(tool: &str, pattern: &str, action: Action) -> RuleEntry {
    RuleEntry { tool: tool.into(), pattern: pattern.into(), action }
}

impl Default for Sample {
    fn default() -> Self {
        Self {
            mode: PermissionMode::Yolo,
            readonly_bash: true,
            rules: vec![entry("bash", "git push *", Action::Deny)],
            grants: BTreeMap::new(),
        }
    }
}

fn args<T: DeserializeOwned>(args: &Value) -> Result<T, Answered> {
    serde_json::from_value(args.clone()).map_err(|e| Answered::err(format!("bad arguments: {e}")))
}

fn done() -> Answered {
    Answered::ok(Value::Null)
}

fn absolute(dir: &str) -> Result<(), Answered> {
    if dir.starts_with('/') {
        Ok(())
    } else {
        Err(Answered::err(format!("{dir}: the directory must be an absolute path")))
    }
}

fn validate(tool: &str, pattern: &str) -> Result<(), String> {
    validate_rule_pattern(tool, pattern)?;
    if !tool.contains(['*', '?'])
        && !["bash", "write", "edit", "read", "grep", "glob", "fetch", "set_cwd", "todo"].contains(&tool)
    {
        return Err("Unknown tool".into());
    }
    Ok(())
}

fn remove(rules: &mut Vec<RuleEntry>, tool: &str, pattern: &str) -> Answered {
    match rules.iter().position(|r| r.tool == tool && r.pattern == pattern) {
        Some(i) => {
            rules.remove(i);
            done()
        }
        None => Answered::err(format!("no rule for {tool} \"{pattern}\" is stored in this file")),
    }
}

impl Sample {
    pub(super) fn call(&mut self, name: &str, value: &Value) -> Option<Answered> {
        Some(match name {
            PERMISSIONS_STATE => self.state(value).unwrap_or_else(|e| e),
            PERMISSIONS_SET_MODE => args::<SetMode>(value).map(|a| self.mode = a.mode).map_or_else(|e| e, |()| done()),
            PERMISSIONS_SET_READONLY_BASH => {
                args::<SetReadonlyBash>(value).map(|a| self.readonly_bash = a.on).map_or_else(|e| e, |()| done())
            }
            PERMISSIONS_ADD_RULE => self.add(value).unwrap_or_else(|e| e),
            PERMISSIONS_ADD_GRANT => self.add_grant(value).unwrap_or_else(|e| e),
            PERMISSIONS_REMOVE_RULE => match args::<RemoveRule>(value) {
                Ok(a) => remove(&mut self.rules, &a.tool, &a.pattern),
                Err(e) => e,
            },
            PERMISSIONS_REMOVE_GRANT => match args::<RemoveGrant>(value) {
                Ok(a) => match absolute(&a.dir) {
                    Ok(()) => remove(self.project(&a.dir), &a.tool, &a.pattern),
                    Err(e) => e,
                },
                Err(e) => e,
            },
            _ => return None,
        })
    }

    /// A project's grants, with one the first time it is read.
    fn project(&mut self, dir: &str) -> &mut Vec<RuleEntry> {
        self.grants.entry(dir.to_owned()).or_insert_with(|| vec![entry("edit", "src/*", Action::Allow)])
    }

    fn state(&mut self, value: &Value) -> Result<Answered, Answered> {
        let a: StateArgs = args(value)?;
        let project = match a.dir {
            Some(dir) => {
                absolute(&dir)?;
                let rules = self.project(&dir).clone();
                Some(ProjectGrants {
                    file: format!("{PROFILE}/permissions/{}.toml", dir.replace('/', "-")),
                    root: dir,
                    rules,
                })
            }
            None => None,
        };
        let state = PermissionsState {
            mode: self.mode,
            readonly_bash: self.readonly_bash,
            rules: self.rules.clone(),
            modes: modes(),
            project,
            warnings: Vec::new(),
        };
        Ok(Answered::ok(json!(state)))
    }

    fn add_grant(&mut self, value: &Value) -> Result<Answered, Answered> {
        let a: AddGrant = args(value)?;
        validate(&a.tool, &a.pattern).map_err(Answered::err)?;
        let rules = match a.dir {
            Some(dir) => {
                absolute(&dir)?;
                self.project(&dir)
            }
            None => &mut self.rules,
        };
        let tools: &[&str] = match a.tool.as_str() {
            "read" | "grep" | "glob" => &["glob", "grep", "read"],
            "write" | "edit" => &["edit", "write"],
            _ => &[a.tool.as_str()],
        };
        let mut wrote = false;
        for tool in tools {
            let head = a.pattern.strip_suffix("/*").filter(|p| !p.is_empty());
            for pattern in head.into_iter().chain(std::iter::once(a.pattern.as_str())) {
                if !rules.iter().any(|r| r.tool == *tool && (r.pattern == "*" || r.pattern == pattern)) {
                    rules.push(entry(tool, pattern, Action::Allow));
                    wrote = true;
                }
            }
        }
        if wrote { Ok(done()) } else { Err(Answered::err("The grant is already covered by a stored rule")) }
    }

    fn add(&mut self, value: &Value) -> Result<Answered, Answered> {
        let rule: RuleEntry = args(value)?;
        validate(&rule.tool, &rule.pattern).map_err(Answered::err)?;
        match self.rules.iter_mut().find(|r| r.tool == rule.tool && r.pattern == rule.pattern) {
            Some(r) => r.action = rule.action,
            None => self.rules.push(rule),
        }
        Ok(done())
    }
}
