//! `/mcp`: the server list, a server's actions and the OAuth sign-in, as the TUI's `/mcp` does them (its calls, its
//! lines). The wizard (`/mcp add`, import) is the flow's, started from the list's rows.
use super::{Act, Ask, Pending, Pick, Setup, login, mcp};
use crate::ux::Confirmed;
use crate::ux::copy::mcp_server;
use mu_front::flow::mcp as flow;
use mu_front::host::mcp::{
    MCP_NAMES, MCP_RECONNECT, MCP_REMOVE, MCP_SERVERS, MCP_SET_ENABLED, McpServers, Reconnected, ServerRow,
};
use mu_front::host::mcp_login::{DONE, Done, NOTICE, Notice, URL, Url};
use mu_front::host::{Pushed, decode};
use serde_json::{Value, json};
use std::path::PathBuf;

/// A row of the server list.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Row {
    Server(String),
    Add,
    Import,
}

/// A row of a server's actions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Enable,
    Disable,
    Reconnect,
    Test,
    Login,
    Remove,
}

/// What a call the `/mcp` panel made is for.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Call {
    List,
    TextList,
    Trust,
    Untrust,
    Actions(String),
    Switch {
        name: String,
        on: bool,
    },
    /// The loaded servers' names, read before `then` starts for `name`.
    Names {
        name: String,
        then: Then,
    },
    Reconnect(String),
    Remove(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Then {
    Login,
    Reconnect { verbose: bool },
}

impl Setup {
    /// `/mcp`: the configured servers, then the add and import rows.
    pub(super) fn mcp_servers(&mut self) -> Vec<Act> {
        self.ask(Pending::Mcp(Call::List), MCP_SERVERS, Value::Bool(true))
    }

    pub(super) fn mcp_list(&mut self) -> Vec<Act> {
        self.ask(Pending::Mcp(Call::TextList), MCP_SERVERS, Value::Bool(false))
    }

    pub(super) fn mcp_trust(&mut self) -> Vec<Act> {
        self.ask(Pending::Mcp(Call::Trust), mu_front::host::mcp::MCP_TRUST, Value::Null)
    }

    pub(super) fn mcp_untrust(&mut self, _: Confirmed) -> Vec<Act> {
        self.ask(Pending::Mcp(Call::Untrust), mu_front::host::mcp::MCP_UNTRUST, Value::Null)
    }

    pub(super) fn mcp_reply(&mut self, call: Call, r: Result<Value, String>) -> Vec<Act> {
        match call {
            Call::List => match decode::<McpServers>(r) {
                Ok(list) => self.show_servers(list),
                Err(e) => self.fail(e),
            },
            Call::TextList => match decode::<McpServers>(r) {
                Ok(list) => {
                    let mut rows: Vec<String> = list
                        .servers
                        .iter()
                        .map(|s| {
                            format!(
                                "{} · {} · {} · {} · {}",
                                mcp_server(&s.name),
                                s.kind_label,
                                s.level,
                                s.target,
                                s.state
                            )
                        })
                        .collect();
                    rows.extend(list.warnings.into_iter().map(|w| format!("warning: {w}")));
                    vec![Act::Say(if rows.is_empty() {
                        "No MCP servers configured; /mcp add adds one.".into()
                    } else {
                        rows.join("\n")
                    })]
                }
                Err(e) => self.fail(e),
            },
            Call::Trust => match decode::<usize>(r) {
                Ok(0) => vec![Act::Say("no project MCP servers are waiting for trust".into())],
                Ok(_) => self.mcp_apply("trusted the project's MCP servers".into(), true),
                Err(e) => self.fail(e),
            },
            Call::Untrust => match decode::<()>(r) {
                Ok(()) => self.mcp_apply("untrusted the project's MCP servers".into(), true),
                Err(e) => self.fail(e),
            },
            Call::Actions(name) => match decode::<McpServers>(r) {
                Ok(list) => match list.servers.into_iter().find(|s| s.name == name) {
                    Some(entry) => {
                        self.show_actions(name, entry);
                        Vec::new()
                    }
                    None => self.fail(format!("{} is not configured any more", mcp_server(&name))),
                },
                Err(e) => self.fail(e),
            },
            Call::Switch { name, on } => {
                let verb = if on { "enabled" } else { "disabled" };
                match decode::<bool>(r) {
                    Ok(true) => self
                        .mcp_apply(format!("{} {}", if on { "Enabled" } else { "Disabled" }, mcp_server(&name)), false),
                    Ok(false) => vec![Act::Say(format!("{} is already {verb}", mcp_server(&name)))],
                    Err(e) => self.fail(e),
                }
            }
            Call::Names { name, then } => {
                let names = match decode::<Vec<String>>(r) {
                    Ok(names) => names,
                    Err(e) => return self.fail(e),
                };
                if !names.contains(&name) {
                    return self.fail(match then {
                        Then::Login => format!("no MCP server `{name}` is configured"),
                        Then::Reconnect { .. } => format!("no enabled MCP server `{name}` is loaded; see /mcp"),
                    });
                }
                match then {
                    Then::Login => self.start_mcp_login(name),
                    Then::Reconnect { verbose } => {
                        let mut acts = vec![Act::Say(format!("Connecting {}…", mcp_server(&name)))];
                        acts.extend(self.ask(
                            Pending::Mcp(Call::Reconnect(name.clone())),
                            MCP_RECONNECT,
                            json!((name, verbose)),
                        ));
                        acts
                    }
                }
            }
            Call::Reconnect(name) => match decode::<Reconnected>(r) {
                Ok(Reconnected { tools, changed, ms, listing }) => {
                    let tools = crate::ux::copy::count(tools, "tool", "tools");
                    let mut acts =
                        vec![Act::Say(format!("{}: connected, {tools} ({ms} ms){listing}", mcp_server(&name)))];
                    if changed {
                        acts.push(Act::RefreshTools);
                    }
                    acts
                }
                Err(e) => self.fail(format!("{}: {e}", mcp_server(&name))),
            },
            Call::Remove(name) => match decode::<Vec<PathBuf>>(r) {
                Ok(files) => {
                    let at: Vec<String> = files.iter().map(|f| f.display().to_string()).collect();
                    self.mcp_apply(format!("Removed {} from {}", mcp_server(&name), at.join(", ")), false)
                }
                Err(e) => self.fail(e),
            },
        }
    }

    fn show_servers(&mut self, list: McpServers) -> Vec<Act> {
        let (mut rows, mut picks) = (Vec::new(), Vec::new());
        for s in &list.servers {
            rows.push(login::row(&s.name, &format!("{} · {} · {}", s.kind_label, s.level, s.state), false));
            picks.push(Row::Server(s.name.clone()));
        }
        rows.push(login::row("Add a server…", "guided: discovered, popular or custom", false));
        picks.push(Row::Add);
        if !list.found.is_empty() {
            let mut tools: Vec<&str> = list.found.iter().map(|f| f.tool.as_str()).collect();
            tools.dedup();
            let detail = format!("{} found: {}", list.found.len(), tools.join(", "));
            rows.push(login::row("Import from other tools…", &detail, false));
            picks.push(Row::Import);
        }
        self.show(mcp::servers(rows, None), Pick::McpServers(picks));
        if list.warnings.is_empty() {
            return Vec::new();
        }
        vec![Act::Say(list.warnings.iter().map(|w| format!("warning: {w}")).collect::<Vec<_>>().join("\n"))]
    }

    fn show_actions(&mut self, name: String, entry: ServerRow) {
        let (mut rows, mut acts) = (Vec::new(), Vec::new());
        let mut add = |label: &str, detail: &str, a: Action| {
            rows.push(login::row(label, detail, false));
            acts.push(a);
        };
        if !entry.enabled {
            add("Enable", "turn it on and connect", Action::Enable);
        } else {
            if entry.needs_login || entry.wants_oauth {
                add("Log in", "OAuth sign-in", Action::Login);
            }
            add("Test", "reconnect and list its tools", Action::Test);
            add("Reconnect", "restart the server and refresh its tools", Action::Reconnect);
            add("Disable", "turn it off; keeps the config", Action::Disable);
        }
        add("Remove…", "delete it from the config", Action::Remove);
        let title = format!("{name} · {}", entry.state);
        self.show(mcp::actions(&title, rows, None), Pick::McpActions { name, acts });
    }

    pub(super) fn mcp_choose(&mut self, row: Row) -> Vec<Act> {
        match row {
            Row::Server(name) => self.ask(Pending::Mcp(Call::Actions(name)), MCP_SERVERS, Value::Bool(false)),
            Row::Add => self.begin_mcp(false),
            Row::Import => self.begin_mcp(true),
        }
    }

    pub(super) fn mcp_act(&mut self, name: String, action: Action) -> Vec<Act> {
        let names = |name: String, then| Call::Names { name, then };
        match action {
            Action::Enable | Action::Disable => {
                let on = action == Action::Enable;
                self.ask(Pending::Mcp(Call::Switch { name: name.clone(), on }), MCP_SET_ENABLED, json!((name, on)))
            }
            Action::Reconnect | Action::Test => {
                let verbose = action == Action::Test;
                self.ask(Pending::Mcp(names(name, Then::Reconnect { verbose })), MCP_NAMES, Value::Null)
            }
            Action::Login => self.ask(Pending::Mcp(names(name, Then::Login)), MCP_NAMES, Value::Null),
            Action::Remove => {
                let detail = "Deletes the definition and its on/off switches.".to_string();
                self.asking = Some(Ask::RemoveServer(name.clone()));
                vec![Act::Confirm { title: format!("Remove {}?", mcp_server(&name)), detail, ok: "Remove" }]
            }
        }
    }

    /// The alert's answer for a server removal.
    pub(super) fn mcp_remove(&mut self, name: String, _: Confirmed) -> Vec<Act> {
        self.ask(Pending::Mcp(Call::Remove(name.clone())), MCP_REMOVE, json!(name))
    }

    /// The config re-read and the running servers brought in line with it, as the TUI's `mcp_apply`.
    pub(super) fn mcp_apply(&mut self, headline: String, warnings: bool) -> Vec<Act> {
        let fx = flow::apply(headline, warnings);
        self.apply(fx)
    }

    pub(super) fn begin_mcp(&mut self, import: bool) -> Vec<Act> {
        let id = self.next();
        let fx = self.slot.begin_mcp(id, import, &self.cwd.clone());
        self.apply(fx)
    }

    /// The sign-in of a configured server, unless one is waiting already.
    fn start_mcp_login(&mut self, name: String) -> Vec<Act> {
        if let Some(f) = self.slot.mcp_login() {
            let waiting = f.name.clone();
            return vec![Act::Say(format!(
                "A sign-in to {} is already waiting: paste its redirect URL, or press Esc",
                mcp_server(&waiting)
            ))];
        }
        self.link = None;
        let id = self.next();
        let fx = self.slot.begin_mcp_login(id, name);
        self.apply(fx)
    }

    /// A value the host pushed for a waiting sign-in: its link, a line it reports, or its end.
    pub(super) fn mcp_pushed(&mut self, p: Pushed) -> Vec<Act> {
        let unreadable = |what: &str, e: serde_json::Error| format!("Unreadable {what} from the host: {e}");
        let fx = match p.name.as_str() {
            URL => match serde_json::from_value::<Url>(p.data) {
                Ok(u) => self.slot.mcp_login_url(u.flow, &u.url, &self.keys),
                Err(e) => return self.fail(unreadable("sign-in link", e)),
            },
            NOTICE => match serde_json::from_value::<Notice>(p.data) {
                Ok(n) => self.slot.mcp_login_notice(n.flow, &n.text),
                Err(e) => return self.fail(unreadable("sign-in message", e)),
            },
            DONE => match serde_json::from_value::<Done>(p.data) {
                Ok(d) => self.slot.mcp_login_done(d.flow, d.error.map_or(Ok(()), Err)),
                Err(e) => return self.fail(unreadable("sign-in result", e)),
            },
            _ => return Vec::new(),
        };
        self.apply(fx)
    }
}
