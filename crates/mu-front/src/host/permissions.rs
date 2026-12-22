//! `/permissions` defaults (table row "/permissions"): the stored mode, the read-only bash switch, the global
//! rules and one project's stored grants. A live session keeps its own mode (`Command::SetPermissionMode`).

use mu_base::permissions::{Action, Capability, PermissionMode};
use serde::{Deserialize, Serialize};

pub const PERMISSIONS_STATE: &str = "permissions_state";
pub const PERMISSIONS_SET_MODE: &str = "permissions_set_mode";
pub const PERMISSIONS_SET_READONLY_BASH: &str = "permissions_set_readonly_bash";
pub const PERMISSIONS_ADD_RULE: &str = "permissions_add_rule";
pub const PERMISSIONS_ADD_GRANT: &str = "permissions_add_grant";
pub const PERMISSIONS_REMOVE_RULE: &str = "permissions_remove_rule";
pub const PERMISSIONS_REMOVE_GRANT: &str = "permissions_remove_grant";

/// What a mode runs without asking, in the words a prompt uses.
pub fn capability_text(c: Capability) -> &'static str {
    match c {
        Capability::ReadProject => "Read files inside the project",
        Capability::WriteProject => "Change files inside the project",
        Capability::Network => "Fetch pages from the network",
        Capability::ReadOutside => "Read anything outside the project",
        Capability::Exec => "Run commands and write outside the project",
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StateArgs {
    /// An absolute directory; its project's stored grants come back in `project`.
    #[serde(default)]
    pub dir: Option<String>,
}

/// One rule: `pattern` is `*` for a whole-tool rule.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleEntry {
    pub tool: String,
    pub pattern: String,
    pub action: Action,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModeInfo {
    pub mode: PermissionMode,
    pub runs: Vec<String>,
}

/// The stored grants of the project a directory belongs to (its main checkout).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectGrants {
    pub root: String,
    pub file: String,
    pub rules: Vec<RuleEntry>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PermissionsState {
    pub mode: PermissionMode,
    pub readonly_bash: bool,
    pub rules: Vec<RuleEntry>,
    pub modes: Vec<ModeInfo>,
    pub project: Option<ProjectGrants>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetMode {
    pub mode: PermissionMode,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetReadonlyBash {
    pub on: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveRule {
    pub tool: String,
    pub pattern: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddGrant {
    /// No directory means a global grant; otherwise grant to the main checkout for this directory.
    pub dir: Option<String>,
    pub tool: String,
    pub pattern: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveGrant {
    pub dir: String,
    pub tool: String,
    pub pattern: String,
}

/// Validates the parts common to global rules and stored grants without quoting user input in refusals.
pub fn validate_rule_pattern(tool: &str, pattern: &str) -> Result<(), String> {
    if tool.is_empty() || !tool.chars().all(|c| c.is_ascii_alphanumeric() || "_-.*?".contains(c)) {
        return Err("Not a tool name or glob (use letters, digits, _ - . * ?)".into());
    }
    if pattern.trim().is_empty() || pattern.chars().any(char::is_control) {
        return Err("the pattern is empty or has control characters; use `*` for every call".into());
    }
    if pattern != "*" && !["bash", "write", "edit", "read", "grep", "glob", "fetch", "set_cwd"].contains(&tool) {
        return Err("This tool's rules decide whole calls only: the pattern must be `*`".into());
    }
    Ok(())
}

/// The three modes with what each runs unasked.
pub fn modes() -> Vec<ModeInfo> {
    [PermissionMode::Ask, PermissionMode::Edits, PermissionMode::Yolo]
        .into_iter()
        .map(|mode| ModeInfo {
            mode,
            runs: mode.capabilities().iter().map(|c| capability_text(*c).to_owned()).collect(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_modes_list_what_each_runs_and_survive_the_wire() {
        let modes = modes();
        assert_eq!(modes.len(), 3);
        assert_eq!(modes[0].runs, ["Read files inside the project"]);
        assert!(modes[2].runs.len() > modes[1].runs.len());
        let back: Vec<ModeInfo> = serde_json::from_value(serde_json::to_value(&modes).unwrap()).unwrap();
        assert_eq!(back, modes);
        let rule =
            serde_json::to_value(RuleEntry { tool: "bash".into(), pattern: "*".into(), action: Action::Deny }).unwrap();
        assert_eq!(rule["action"], "deny");
    }
}
