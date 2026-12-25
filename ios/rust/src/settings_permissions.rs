//! Settings: permissions, over the host channel (`HostChannel`). The host's defaults (`[permissions]` in
//! `config.toml`), its global rules and one project's stored grants, with the host's own validation. A running
//! session's own mode is a session command (`MobileClient::set_permissions`), not a call here.

use mu_base::permissions::{Action, PermissionMode};
use mu_front::host::permissions::{
    AddGrant, PERMISSIONS_ADD_GRANT, PERMISSIONS_ADD_RULE, PERMISSIONS_REMOVE_GRANT, PERMISSIONS_REMOVE_RULE,
    PERMISSIONS_SET_MODE, PERMISSIONS_SET_READONLY_BASH, PERMISSIONS_STATE, PermissionsState, RemoveGrant, RemoveRule,
    RuleEntry, SetMode, SetReadonlyBash, StateArgs,
};

use crate::settings::HostChannel;
use crate::{MobileError, failed};

/// The host calls this screen group makes; `settings::check_call` refuses any other name.
pub(crate) const CALLS: &[&str] = &[
    PERMISSIONS_STATE,
    PERMISSIONS_SET_MODE,
    PERMISSIONS_SET_READONLY_BASH,
    PERMISSIONS_ADD_RULE,
    PERMISSIONS_ADD_GRANT,
    PERMISSIONS_REMOVE_RULE,
    PERMISSIONS_REMOVE_GRANT,
];

/// A mode and what it runs without asking.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PermissionModeInfo {
    /// `ask`, `edits` or `yolo`.
    pub mode: String,
    pub runs: Vec<String>,
    /// Runs everything unasked: shown as a warning.
    pub unrestricted: bool,
}

/// One rule; `pattern` is `*` for a whole-tool rule.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PermissionRule {
    pub tool: String,
    pub pattern: String,
    /// `allow`, `ask` or `deny`.
    pub action: String,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PermissionsFacts {
    pub mode: String,
    pub readonly_bash: bool,
    pub modes: Vec<PermissionModeInfo>,
    pub rules: Vec<PermissionRule>,
    /// The project the asked directory belongs to (its main checkout); empty when no directory was asked.
    pub project_root: String,
    pub project_file: String,
    pub grants: Vec<PermissionRule>,
    pub warnings: Vec<String>,
}

fn rule(r: RuleEntry) -> PermissionRule {
    PermissionRule { tool: r.tool, pattern: r.pattern, action: r.action.as_str().to_owned() }
}

fn facts(s: PermissionsState) -> PermissionsFacts {
    let (project_root, project_file, grants) = match s.project {
        Some(p) => (p.root, p.file, p.rules.into_iter().map(rule).collect()),
        None => (String::new(), String::new(), Vec::new()),
    };
    PermissionsFacts {
        mode: s.mode.as_str().to_owned(),
        readonly_bash: s.readonly_bash,
        modes: s
            .modes
            .into_iter()
            .map(|m| PermissionModeInfo {
                unrestricted: m.mode == PermissionMode::Yolo,
                mode: m.mode.as_str().to_owned(),
                runs: m.runs,
            })
            .collect(),
        rules: s.rules.into_iter().map(rule).collect(),
        project_root,
        project_file,
        grants,
        warnings: s.warnings,
    }
}

fn mode_of(mode: &str) -> Result<PermissionMode, MobileError> {
    PermissionMode::parse(mode.trim()).ok_or_else(|| failed("A mode is one of ask, edits or yolo"))
}

#[uniffi::export]
impl HostChannel {
    /// The defaults, the global rules and, for an absolute `dir` (empty for none), that project's stored grants.
    pub fn permissions_state(&self, dir: String) -> Result<PermissionsFacts, MobileError> {
        let dir = Some(dir.trim().to_owned()).filter(|d| !d.is_empty());
        self.typed::<_, PermissionsState>(PERMISSIONS_STATE, &StateArgs { dir }).map(facts)
    }

    /// The mode sessions start in; a running session keeps the mode it was set to.
    pub fn set_default_permission_mode(&self, mode: String) -> Result<(), MobileError> {
        self.typed::<_, ()>(PERMISSIONS_SET_MODE, &SetMode { mode: mode_of(&mode)? })
    }

    pub fn set_readonly_bash(&self, on: bool) -> Result<(), MobileError> {
        self.typed::<_, ()>(PERMISSIONS_SET_READONLY_BASH, &SetReadonlyBash { on })
    }

    /// Adds or replaces the global rule for `tool` and `pattern` (`*` for every call); `action` is `allow`, `ask`
    /// or `deny`. A word that is none of them is refused here, never read as an allow.
    pub fn add_permission_rule(&self, tool: String, pattern: String, action: String) -> Result<(), MobileError> {
        let action = Action::parse(action.trim()).ok_or_else(|| failed("An action is one of allow, ask or deny"))?;
        let entry = RuleEntry { tool: tool.trim().to_owned(), pattern: pattern.trim().to_owned(), action };
        self.typed::<_, ()>(PERMISSIONS_ADD_RULE, &entry)
    }

    /// Adds a stored allow grant with the same scope and widening as an approval prompt. An empty `dir` grants globally.
    pub fn add_permission_grant(&self, dir: String, tool: String, pattern: String) -> Result<(), MobileError> {
        let dir = Some(dir.trim().to_owned()).filter(|d| !d.is_empty());
        let args = AddGrant { dir, tool: tool.trim().to_owned(), pattern: pattern.trim().to_owned() };
        self.typed::<_, ()>(PERMISSIONS_ADD_GRANT, &args)
    }

    pub fn remove_permission_rule(&self, tool: String, pattern: String) -> Result<(), MobileError> {
        self.typed::<_, ()>(PERMISSIONS_REMOVE_RULE, &RemoveRule { tool, pattern })
    }

    /// Removes one stored grant of the project `dir` belongs to.
    pub fn remove_project_grant(&self, dir: String, tool: String, pattern: String) -> Result<(), MobileError> {
        self.typed::<_, ()>(PERMISSIONS_REMOVE_GRANT, &RemoveGrant { dir, tool, pattern })
    }
}

#[cfg(test)]
mod tests {
    use crate::MobileClient;

    fn channel() -> std::sync::Arc<crate::settings::HostChannel> {
        MobileClient::sample_workspace().unwrap().open_host_channel("sample".into()).unwrap()
    }

    const DIR: &str = "/home/demo/code/notes-ios";

    #[test]
    fn settings_permissions_slash_uses_the_live_mode_not_the_default() {
        let root = MobileClient::sample_workspace().unwrap();
        let session = root.session_client().unwrap();
        session.attach("release-docs".into(), false).unwrap();
        let mut view = session.state.lock().unwrap().session.as_ref().unwrap().view.clone();
        let mut until = |predicate: fn(&crate::Snapshot) -> bool| {
            session.runtime.block_on(async {
                drop(
                    tokio::time::timeout(std::time::Duration::from_secs(20), view.wait_for(predicate))
                        .await
                        .unwrap()
                        .unwrap(),
                );
            });
        };
        until(|s| s.ready && s.permissions == "yolo");
        session.run_slash("/permissions edits".into(), String::new()).unwrap();
        until(|s| s.permissions == "edits");
        session.run_slash("/permissions".into(), String::new()).unwrap();
        until(|s| s.status.ends_with("permissions: edits (ask | edits | yolo)"));
        let error = session.run_slash("/permissions loud".into(), String::new()).unwrap_err().to_string();
        assert!(error.contains("usage: /permissions ask|edits|yolo"));
        assert_eq!(session.snapshot().permissions, "edits");
        let facts = root.open_host_channel("sample".into()).unwrap().permissions_state(String::new()).unwrap();
        assert_eq!(facts.mode, "yolo");
        session.set_permissions("ask".into()).unwrap();
        until(|s| s.permissions == "ask");
        let facts = root.open_host_channel("sample".into()).unwrap().permissions_state(String::new()).unwrap();
        assert_eq!(facts.mode, "yolo");
    }

    #[test]
    fn the_defaults_rules_and_grants_read_back_after_each_write() {
        let workspace = MobileClient::sample_workspace().unwrap();
        let c = workspace.open_host_channel("sample".into()).unwrap();
        let s = c.permissions_state(String::new()).unwrap();
        assert_eq!((s.mode.as_str(), s.readonly_bash), ("yolo", true));
        assert_eq!(s.modes.iter().map(|m| m.mode.as_str()).collect::<Vec<_>>(), ["ask", "edits", "yolo"]);
        assert!(s.modes[2].unrestricted && !s.modes[0].unrestricted && s.modes[2].runs.len() > s.modes[0].runs.len());
        assert_eq!(s.rules.len(), 1);
        assert!(s.project_root.is_empty() && s.grants.is_empty());

        c.set_default_permission_mode("edits".into()).unwrap();
        assert_eq!(c.permissions_state(String::new()).unwrap().mode, "edits");
        c.set_readonly_bash(false).unwrap();
        assert!(!c.permissions_state(String::new()).unwrap().readonly_bash);
        c.add_permission_rule("bash".into(), "rm *".into(), "ask".into()).unwrap();
        assert!(
            c.permissions_state(String::new()).unwrap().rules.iter().any(|r| r.pattern == "rm *" && r.action == "ask")
        );
        c.add_permission_rule("bash".into(), "git push *".into(), "allow".into()).unwrap();
        let s = c.permissions_state(DIR.into()).unwrap();
        assert_eq!((s.mode.as_str(), s.readonly_bash), ("edits", false));
        let rules: Vec<_> = s.rules.iter().map(|r| (r.tool.as_str(), r.pattern.as_str(), r.action.as_str())).collect();
        assert_eq!(rules, [("bash", "git push *", "allow"), ("bash", "rm *", "ask")]);
        assert_eq!(s.project_root, DIR);
        assert_eq!(s.grants.len(), 1);

        c.remove_permission_rule("bash".into(), "rm *".into()).unwrap();
        assert_eq!(c.permissions_state(String::new()).unwrap().rules.len(), 1);
        let grant = &s.grants[0];
        c.remove_project_grant(DIR.into(), grant.tool.clone(), grant.pattern.clone()).unwrap();
        assert!(c.permissions_state(DIR.into()).unwrap().grants.is_empty());
        c.add_permission_grant(DIR.into(), "write".into(), "out/*".into()).unwrap();
        let s = c.permissions_state(DIR.into()).unwrap();
        assert!(s.grants.iter().any(|r| r.tool == "edit" && r.pattern == "out" && r.action == "allow"));
        c.add_permission_grant(String::new(), "fetch".into(), "*".into()).unwrap();
        c.close();
        let again = workspace.open_host_channel("sample".into()).unwrap().permissions_state(String::new()).unwrap();
        assert_eq!((again.mode.as_str(), again.rules.len()), ("edits", 2));
        assert!(again.rules.iter().any(|r| r.tool == "fetch" && r.action == "allow"));
    }

    #[test]
    fn the_host_refuses_what_it_cannot_store_and_nothing_turns_into_an_allow() {
        let c = channel();
        let refused = |r: Result<(), crate::MobileError>| r.unwrap_err().to_string();
        assert!(refused(c.set_default_permission_mode("loud".into())).contains("ask, edits or yolo"));
        let marker = "refused-pattern-marker";
        let bad_action = refused(c.add_permission_rule("bash".into(), marker.into(), "yes".into()));
        assert!(bad_action.contains("allow, ask or deny") && !bad_action.contains(marker), "{bad_action}");
        assert!(refused(c.add_permission_rule(String::new(), "*".into(), "deny".into())).contains("Not a tool name"));
        assert!(
            refused(c.add_permission_rule("not_a_tool".into(), "*".into(), "deny".into())).contains("Unknown tool")
        );
        assert!(refused(c.add_permission_rule("bash".into(), "  ".into(), "deny".into())).contains("pattern"));
        assert!(refused(c.add_permission_rule("todo".into(), "x *".into(), "deny".into())).contains("whole calls"));
        assert!(refused(c.remove_permission_rule("bash".into(), "nope *".into())).contains("no rule"));
        assert!(refused(c.remove_project_grant(DIR.into(), "bash".into(), "nope".into())).contains("no rule"));
        assert!(c.permissions_state("relative".into()).unwrap_err().to_string().contains("absolute"));
        assert!(c.remove_project_grant("relative".into(), "edit".into(), "x".into()).is_err());
        let s = c.permissions_state(String::new()).unwrap();
        assert_eq!((s.mode.as_str(), s.rules.len()), ("yolo", 1), "a refused write changes nothing");
        assert!(!format!("{s:?}").contains(marker));
        assert!(
            c.call("session_move".into(), "null".into()).unwrap_err().to_string().contains("not a settings call"),
            "unrelated host calls are refused"
        );
    }
}
