//! Argument forms of setup commands.
use super::{Act, Pending, Setup, Start, Then, mcp_panel, models_panel};
use mu_front::host::models::{IMPORT_MODELS, IMPORT_OFFERS, NEW_SET, RENAME_SET, Rename, SWITCH_SET};
use mu_front::mcp::cmd::{self, McpCmd};
use serde_json::json;
use std::path::Path;

impl Setup {
    /// Starts an argument-bearing command on the same host as a setup picker.
    pub fn start_command(&mut self, name: &str, arg: &str, host: Option<String>, cwd: &Path) -> Vec<Act> {
        self.aim = None;
        self.host = host;
        self.status = None;
        self.cwd = cwd.to_path_buf();
        match name {
            "theme" => match crate::theme::palette_names().into_iter().find(|n| *n == arg) {
                Some(name) => vec![Act::Theme(name), Act::SaveTheme(name)],
                None => self.fail(format!("Unknown theme: {arg}")),
            },
            "model" => match arg.strip_prefix('@') {
                Some(role)
                    if !role.is_empty()
                        && !role.contains(char::is_whitespace)
                        && !role.contains(':')
                        && !role.starts_with('@') =>
                {
                    self.start_at(Start::Models, self.host.clone(), cwd, Some(arg.to_string()))
                }
                _ => self
                    .fail("Usage: /model [@role]; use /switch <provider/model or @role> to change this session".into()),
            },
            "login" if arg == "chatgpt" => self.begin_chatgpt(),
            "login" => self.target_call(arg.to_string(), Then::CommandLogin(arg.to_string())),
            "logout" => self.logout_pick(arg.to_string()),
            "modelset" => {
                let words: Vec<_> = arg.split_whitespace().collect();
                match words.as_slice() {
                    ["new", name] => {
                        self.ask(Pending::Models(models_panel::Call::NewSet((*name).into())), NEW_SET, json!(name))
                    }
                    ["delete", name] => self.ask_alert(
                        super::Ask::DeleteSet((*name).into()),
                        format!("Delete model set {name}?"),
                        "This permanently deletes the model set.".into(),
                        "Delete",
                    ),
                    ["rename", old, new] => {
                        let args = Rename { old: (*old).into(), new: (*new).into() };
                        self.ask(
                            Pending::Models(models_panel::Call::RenameSet(args.old.clone(), args.new.clone())),
                            RENAME_SET,
                            json!(args),
                        )
                    }
                    ["import"] => {
                        self.ask(Pending::Models(models_panel::Call::ImportOffers), IMPORT_OFFERS, json!(null))
                    }
                    ["import", source @ ("omp" | "pi")] => {
                        self.ask(Pending::Import((*source).into()), IMPORT_MODELS, json!(source))
                    }
                    [name] if !matches!(*name, "new" | "delete" | "rename" | "import") => {
                        let args = json!((name, &self.mode));
                        self.ask(Pending::Models(models_panel::Call::Switch((*name).into())), SWITCH_SET, args)
                    }
                    _ => self.fail(
                        "Usage: /modelset [name | new <name> | delete <name> | rename <old> <new> | import [omp|pi]]"
                            .into(),
                    ),
                }
            }
            "mcp" => {
                use mcp_panel::Action;
                if matches!(arg, "remove" | "rm" | "enable" | "disable" | "reconnect" | "test" | "login") {
                    return self.mcp_servers();
                }
                match cmd::parse(arg) {
                    Ok(McpCmd::Wizard) => self.begin_mcp(false),
                    Ok(McpCmd::Import) => self.begin_mcp(true),
                    Ok(McpCmd::Help) => vec![Act::Say(cmd::USAGE.into())],
                    Ok(McpCmd::List) => self.mcp_list(),
                    Ok(McpCmd::Add(draft)) => {
                        let fx = mu_front::flow::mcp::add(draft);
                        self.apply(fx)
                    }
                    Ok(McpCmd::Reload) => self.mcp_apply("re-reading the MCP config".into(), true),
                    Ok(McpCmd::Trust) => self.mcp_trust(),
                    Ok(McpCmd::Untrust) => self.ask_alert(
                        super::Ask::UntrustMcp,
                        "Stop trusting this project's MCP servers?".into(),
                        "The project's MCP servers will be stopped.".into(),
                        "Stop Trusting",
                    ),
                    Ok(McpCmd::Remove(n)) => self.mcp_act(n, Action::Remove),
                    Ok(McpCmd::Enable(n)) => self.mcp_act(n, Action::Enable),
                    Ok(McpCmd::Disable(n)) => self.mcp_act(n, Action::Disable),
                    Ok(McpCmd::Reconnect(n)) => self.mcp_act(n, Action::Reconnect),
                    Ok(McpCmd::Test(n)) => self.mcp_act(n, Action::Test),
                    Ok(McpCmd::Login(n)) => self.mcp_act(n, Action::Login),
                    Err(e) => self.fail(e),
                }
            }
            _ => self.fail(format!("Unknown setup command /{name}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::setup::tests::{answer, driver, only_call};
    use mu_front::host::{keys::KEY_TARGET, mcp::MCP_SET_ENABLED, models::SWITCH_SET};

    #[test]
    fn argument_commands_target_the_session_host() {
        let mut setup = driver();
        let cwd = Path::new("/w");
        let acts = setup.start_command("login", "openai", Some("remote".into()), cwd);
        assert_eq!(only_call(&acts).1, KEY_TARGET);
        let acts = setup.start_command("modelset", "work", Some("remote".into()), cwd);
        assert_eq!(only_call(&acts).1, SWITCH_SET);
        let acts = setup.start_command("mcp", "enable server", Some("remote".into()), cwd);
        assert_eq!(only_call(&acts).1, MCP_SET_ENABLED);
    }

    #[test]
    fn command_operations_and_replies() {
        use mu_front::host::mcp::{MCP_ADD, MCP_APPLY, MCP_SERVERS, MCP_TRUST, MCP_UNTRUST};
        use mu_front::host::models::{IMPORT_MODELS, IMPORT_OFFERS, RENAME_SET};
        let mut s = driver();
        let cwd = Path::new("/w");
        let acts = s.start_command("modelset", "rename old new", None, cwd);
        assert_eq!(only_call(&acts).1, RENAME_SET);
        assert!(matches!(answer(&mut s, &acts, json!(null)).as_slice(), [Act::Say(_), Act::RefreshCommands]));
        let acts = s.start_command("modelset", "delete old", None, cwd);
        assert!(matches!(acts.as_slice(), [Act::Confirm { .. }]));
        let acts = s.start_command("modelset", "import pi", None, cwd);
        assert_eq!(only_call(&acts).1, IMPORT_MODELS);
        let acts = s.start_command("modelset", "import", None, cwd);
        assert_eq!(only_call(&acts).1, IMPORT_OFFERS);
        assert!(matches!(answer(&mut s, &acts, json!([])).as_slice(), [Act::Fail(_)]));
        let acts = s.start_command("login", "unknown", None, cwd);
        assert!(matches!(answer(&mut s, &acts, json!(null)).as_slice(), [Act::Fail(_)]));
        let acts = s.start_command("mcp", "list", None, cwd);
        assert_eq!(only_call(&acts).1, MCP_SERVERS);
        assert!(matches!(
            answer(&mut s, &acts, json!({"servers": [], "warnings": [], "found": []})).as_slice(),
            [Act::Say(_)]
        ));
        let acts = s.start_command("mcp", "add example -- echo hello", None, cwd);
        assert_eq!(only_call(&acts).1, MCP_ADD);
        let acts = s.start_command("mcp", "reload", None, cwd);
        assert_eq!(only_call(&acts).1, MCP_APPLY);
        let acts = s.start_command("mcp", "trust", None, cwd);
        assert_eq!(only_call(&acts).1, MCP_TRUST);
        assert_eq!(only_call(&answer(&mut s, &acts, json!(1))).1, MCP_APPLY);
        let acts = s.start_command("mcp", "untrust", None, cwd);
        assert!(matches!(acts.as_slice(), [Act::Confirm { .. }]));
        assert!(s.confirmed(None).is_empty());
        let acts = s.start_command("mcp", "untrust", None, cwd);
        assert!(matches!(acts.as_slice(), [Act::Confirm { .. }]));
        let acts = s.confirmed(Some(crate::ux::Confirmed::yes()));
        assert_eq!(only_call(&acts).1, MCP_UNTRUST);
        assert_eq!(only_call(&answer(&mut s, &acts, json!(null))).1, MCP_APPLY);
    }

    #[test]
    fn model_role_command_opens_an_exact_or_new_role() {
        use mu_front::host::models::ROLE_TABLE;
        let mut s = driver();
        let acts = s.start_command("model", "@writer", None, Path::new("/w"));
        assert_eq!(only_call(&acts).1, ROLE_TABLE);
        let table =
            json!({"set": "main", "path": "/models.toml", "roles": [], "failover": {}, "wait_threshold": "30s"});
        assert!(answer(&mut s, &acts, table).is_empty());
        assert!(matches!(s.pick, Some(super::super::Pick::Models(models_panel::Screen::Form(_)))));
    }

    #[test]
    fn theme_is_saved_and_invalid_model_is_rejected() {
        let mut setup = driver();
        let cwd = Path::new("/w");
        let theme = crate::theme::palette_names()[0];
        let acts = setup.start_command("theme", theme, None, cwd);
        assert!(matches!(acts.as_slice(), [Act::Theme(a), Act::SaveTheme(b)] if *a == theme && *b == theme));
        let acts = setup.start_command("model", "provider/model", None, cwd);
        assert!(matches!(acts.as_slice(), [Act::Fail(_)]));
    }
}
