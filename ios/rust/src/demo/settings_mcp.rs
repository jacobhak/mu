//! The sample workspace's MCP configuration and sign-in; no plugin or browser is needed.

use std::collections::BTreeMap;

use mu_base::mcp::{Level, check_name};
use mu_front::host::{mcp as m, mcp_login as login};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::host_settings::Answered;

const PROJECT: &str = "/home/demo/code/notes-ios/.mu/mcp.json";
const PROFILE: &str = "/home/demo/.mu/mcp.json";
const PREVIEW: &str = "sample-mcp-preview";

fn file(level: Level) -> &'static str {
    match level {
        Level::Project => PROJECT,
        Level::User => PROFILE,
    }
}

struct Configured {
    name: String,
    level: Option<Level>,
    entry: Value,
    enabled: bool,
    listed: bool,
    needs_login: bool,
}

impl Configured {
    fn new(name: &str, level: Option<Level>, entry: Value) -> Self {
        let needs_login = entry["auth"]["type"] == "oauth";
        Self { name: name.into(), level, entry, enabled: true, listed: false, needs_login }
    }

    fn tools(&self) -> Vec<String> {
        vec![format!("mcp__{}_list", self.name), format!("mcp__{}_search", self.name)]
    }

    fn row(&self) -> m::ServerRow {
        let (kind, target) = match self.entry["url"].as_str() {
            Some(url) => ("http", url.splitn(4, '/').take(3).collect::<Vec<_>>().join("/")),
            None => ("stdio", self.entry["command"].as_str().unwrap_or_default().into()),
        };
        let state = match (self.level, self.enabled, self.needs_login, self.listed) {
            (Some(Level::Project), _, _, _) => "(untrusted)",
            (_, false, _, _) => "disabled",
            (_, _, true, _) => "needs login",
            (_, _, _, true) => "2 tools, running",
            _ => "not connected yet",
        };
        m::ServerRow {
            name: self.name.clone(),
            target,
            kind_label: kind.into(),
            level: match self.level {
                Some(Level::User) => "user",
                Some(Level::Project) => "project (.mu/mcp.json)",
                None => ".pi/mcp.json",
            }
            .into(),
            state: state.into(),
            enabled: self.enabled,
            needs_login: self.needs_login,
            wants_oauth: self.entry["auth"]["type"] == "oauth",
        }
    }
}

pub(super) struct Sample {
    configured: BTreeMap<String, Configured>,
    offered_import: bool,
    next_flow: u64,
    logins: BTreeMap<u64, String>,
}

impl Default for Sample {
    fn default() -> Self {
        let calendar = Configured::new(
            "calendar",
            Some(Level::User),
            json!({
                "url": "https://calendar.example/mcp", "auth": {"type": "oauth"},
            }),
        );
        let mut search = Configured::new("workspace-search", None, json!({"command": "workspace-search"}));
        search.listed = true;
        Self {
            configured: [calendar, search].into_iter().map(|s| (s.name.clone(), s)).collect(),
            offered_import: false,
            next_flow: 0,
            logins: BTreeMap::new(),
        }
    }
}

fn found_entry() -> Value {
    json!({"url": "https://tasks.example/sample-private-path", "headers": {"Example": "sample"}})
}

fn answer<T: DeserializeOwned>(args: &Value, call: impl FnOnce(T) -> Result<Value, String>) -> Answered {
    match serde_json::from_value::<T>(args.clone()).map_err(|_| "Invalid MCP arguments".into()).and_then(call) {
        Ok(data) => Answered::ok(data),
        Err(error) => Answered::err(error),
    }
}

impl Sample {
    pub(super) fn call(&mut self, name: &str, args: &Value) -> Option<Answered> {
        Some(match name {
            m::MCP_SERVERS => answer(args, |with_imports: bool| {
                let found = if with_imports {
                    self.offered_import = !self.configured.contains_key("tasks");
                    if self.offered_import {
                        vec![m::FoundRow {
                            tool: "Claude Code".into(),
                            name: "tasks".into(),
                            kind: "http".into(),
                            target: "https://tasks.example".into(),
                            secrets: 1,
                        }]
                    } else {
                        Vec::new()
                    }
                } else {
                    Vec::new()
                };
                Ok(json!(m::McpServers {
                    found,
                    preview: with_imports.then(|| PREVIEW.into()),
                    servers: self.configured.values().map(Configured::row).collect(),
                    warnings: Vec::new(),
                }))
            }),
            m::MCP_ADD => answer(args, |(level, name, entry): (Level, String, m::NewEntry)| {
                check_name(&name)?;
                if self.configured.contains_key(&name) {
                    return Err(format!("`{name}` is already defined"));
                }
                let entry = match entry {
                    m::NewEntry::Typed(entry) => entry,
                    m::NewEntry::Found(0) if self.offered_import => found_entry(),
                    m::NewEntry::Previewed { preview, row: 0 } if preview == PREVIEW && self.offered_import => {
                        found_entry()
                    }
                    m::NewEntry::Found(_) | m::NewEntry::Previewed { .. } => {
                        return Err("List servers to import again".into());
                    }
                };
                self.configured.insert(name.clone(), Configured::new(&name, Some(level), entry));
                Ok(json!(file(level)))
            }),
            m::MCP_INSPECT => answer(args, |name: String| {
                let s = self.server(&name)?;
                let trusted = s.level != Some(Level::Project);
                Ok(json!(m::Inspection {
                    server: s.row(),
                    trusted,
                    editable_level: s.level,
                    timeout_ms: s.entry["timeout"].as_u64(),
                    instructions: s.entry["instructions"].as_bool().unwrap_or(true),
                    tools: (trusted && s.enabled && s.listed && !s.needs_login).then(|| s.tools()),
                }))
            }),
            m::MCP_EDIT => answer(args, |edit: m::Edit| {
                let s = self.server(&edit.name)?;
                if s.level != Some(edit.level) {
                    return Err("The server's definition is not editable in that scope".into());
                }
                match edit.options {
                    m::Options::Timeout(Some(ms)) => s.entry["timeout"] = json!(ms),
                    m::Options::Timeout(None) => {
                        if let Some(entry) = s.entry.as_object_mut() {
                            entry.remove("timeout");
                        }
                    }
                    m::Options::Instructions(on) => s.entry["instructions"] = json!(on),
                }
                Ok(json!(file(edit.level)))
            }),
            m::MCP_REMOVE => answer(args, |name: String| {
                let level = self.server(&name)?.level.ok_or("This server is defined in a read-only source")?;
                self.configured.remove(&name);
                Ok(json!([file(level)]))
            }),
            m::MCP_SET_ENABLED => answer(args, |(name, on): (String, bool)| {
                let s = self.server(&name)?;
                Ok(json!(std::mem::replace(&mut s.enabled, on) != on))
            }),
            m::MCP_APPLY => answer(args, |_show_warnings: bool| {
                for s in self.configured.values_mut() {
                    if s.level != Some(Level::Project) && s.enabled && !s.needs_login {
                        s.listed = true;
                    }
                }
                Ok(json!(m::Applied { lines: vec!["MCP servers reloaded".into()], refresh: true }))
            }),
            m::MCP_RECONNECT => answer(args, |(name, verbose): (String, bool)| {
                let s = self.server(&name)?;
                if !s.enabled || s.needs_login || s.level == Some(Level::Project) {
                    return Err("This server is not ready to reconnect".into());
                }
                let changed = !std::mem::replace(&mut s.listed, true);
                let listing = if verbose { s.tools().join("\n") } else { String::new() };
                Ok(json!(m::Reconnected { tools: 2, changed, ms: 12, listing }))
            }),
            login::MCP_LOGIN_START => {
                let Ok(login::Start { name }) = serde_json::from_value(args.clone()) else {
                    return Some(Answered::err("Invalid MCP login"));
                };
                if self.server(&name).is_err() {
                    return Some(Answered::err("No such MCP server"));
                }
                self.next_flow += 1;
                let flow = self.next_flow;
                self.logins.insert(flow, name);
                Answered::ok(json!(login::Flow { flow }))
                    .pushing(
                        login::URL,
                        json!(login::Url { flow, url: "https://calendar.example/auth?state=sample".into() }),
                    )
                    .pushing(
                        login::NOTICE,
                        json!(login::Notice { flow, text: "Waiting for the browser redirect.".into() }),
                    )
            }
            login::MCP_LOGIN_PASTE => {
                let Ok(login::Paste { flow, text }) = serde_json::from_value(args.clone()) else {
                    return Some(Answered::err("Invalid MCP login"));
                };
                if !text.contains("code=sample") {
                    Answered::err("Use the sample redirect with code=sample")
                } else if let Some(name) = self.logins.remove(&flow) {
                    if let Ok(server) = self.server(&name) {
                        server.needs_login = false;
                    }
                    Answered::ok(Value::Null).pushing(login::DONE, json!(login::Done { flow, error: None }))
                } else {
                    Answered::err("No such pending MCP login")
                }
            }
            login::MCP_LOGIN_CANCEL => {
                let Ok(login::Flow { flow }) = serde_json::from_value(args.clone()) else {
                    return Some(Answered::err("Invalid MCP login"));
                };
                self.logins.remove(&flow);
                Answered::ok(Value::Null)
                    .pushing(login::DONE, json!(login::Done { flow, error: Some("Cancelled".into()) }))
            }
            login::MCP_AFTER_LOGIN => answer(args, |name: String| {
                let server = self.server(&name)?;
                if server.needs_login {
                    return Err("This server still needs sign-in".into());
                }
                Ok(json!((2usize, !std::mem::replace(&mut server.listed, true))))
            }),
            _ => return None,
        })
    }

    fn server(&mut self, name: &str) -> Result<&mut Configured, String> {
        self.configured.get_mut(name).ok_or_else(|| format!("no MCP server `{name}` is configured"))
    }
}
