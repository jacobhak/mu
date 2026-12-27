//! MCP settings use the bound host's configuration and plugin runtime.

use mu_base::mcp::{Level, check_name};
use mu_front::host::{mcp as m, mcp_login as login};
use serde_json::json;
use zeroize::Zeroizing;

use crate::settings::HostChannel;
use crate::{MobileError, failed};

pub(crate) const CALLS: &[&str] = &[
    m::MCP_SERVERS,
    m::MCP_ADD,
    m::MCP_EDIT,
    m::MCP_REMOVE,
    m::MCP_SET_ENABLED,
    m::MCP_APPLY,
    m::MCP_INSPECT,
    m::MCP_RECONNECT,
    login::MCP_LOGIN_START,
    login::MCP_LOGIN_PASTE,
    login::MCP_LOGIN_CANCEL,
    login::MCP_AFTER_LOGIN,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum McpLevel {
    Profile,
    Project,
}

impl From<Level> for McpLevel {
    fn from(level: Level) -> Self {
        match level {
            Level::User => Self::Profile,
            Level::Project => Self::Project,
        }
    }
}

impl From<McpLevel> for Level {
    fn from(level: McpLevel) -> Self {
        match level {
            McpLevel::Profile => Self::User,
            McpLevel::Project => Self::Project,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct McpServer {
    pub name: String,
    pub kind: String,
    pub target: String,
    pub source: String,
    pub state: String,
    pub enabled: bool,
    pub needs_login: bool,
    pub wants_oauth: bool,
}

impl From<m::ServerRow> for McpServer {
    fn from(row: m::ServerRow) -> Self {
        Self {
            name: row.name,
            kind: row.kind_label,
            target: row.target,
            source: row.level,
            state: row.state,
            enabled: row.enabled,
            needs_login: row.needs_login,
            wants_oauth: row.wants_oauth,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct McpImport {
    pub index: u64,
    pub tool: String,
    pub name: String,
    pub kind: String,
    pub target: String,
    pub secrets: u64,
    /// Names the listing this row came from; none from an older host.
    pub preview: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct McpFacts {
    pub servers: Vec<McpServer>,
    pub imports: Vec<McpImport>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct McpDetails {
    pub server: McpServer,
    pub trusted: bool,
    pub editable_level: Option<McpLevel>,
    pub timeout_ms: Option<u64>,
    pub instructions: bool,
    pub tools: Option<Vec<String>>,
}

#[derive(uniffi::Enum)]
pub enum McpNewServer {
    Command { command: String, arguments: String },
    Http { url: String, oauth: bool },
}

#[derive(uniffi::Enum)]
pub enum McpLoginStep {
    Link { url: String, authority: String },
    UnsafeLink,
    Notice { text: String },
    Done { error: Option<String> },
}

fn authority(url: &str) -> Option<&str> {
    let authority = url.split_once("://")?.1.split(['/', '?', '#']).next()?;
    (!authority.is_empty() && !authority.contains('@')).then_some(authority)
}

#[uniffi::export]
impl HostChannel {
    pub fn mcp_servers(&self, with_imports: bool) -> Result<McpFacts, MobileError> {
        let m::McpServers { servers, warnings, found, preview } = self.typed(m::MCP_SERVERS, &with_imports)?;
        let imports = found
            .into_iter()
            .enumerate()
            .map(|(index, f)| McpImport {
                index: index as u64,
                tool: f.tool,
                name: f.name,
                kind: f.kind,
                target: f.target,
                secrets: f.secrets as u64,
                preview: preview.clone(),
            })
            .collect();
        Ok(McpFacts { servers: servers.into_iter().map(Into::into).collect(), imports, warnings })
    }

    pub fn mcp_inspect(&self, name: String) -> Result<McpDetails, MobileError> {
        self.require_wire(44, "MCP inspection")?;
        let i: m::Inspection = self.typed(m::MCP_INSPECT, &name)?;
        Ok(McpDetails {
            server: i.server.into(),
            trusted: i.trusted,
            editable_level: i.editable_level.map(Into::into),
            timeout_ms: i.timeout_ms,
            instructions: i.instructions,
            tools: i.tools,
        })
    }

    pub fn mcp_add(&self, level: McpLevel, name: String, server: McpNewServer) -> Result<String, MobileError> {
        let name = name.trim();
        check_name(name).map_err(failed)?;
        let entry = match server {
            McpNewServer::Command { command, arguments } => {
                let command = command.trim();
                if command.is_empty() {
                    return Err(failed("Enter the command to run on the host"));
                }
                let args = mu_front::mcp::cmd::split_words(&arguments).map_err(failed)?;
                json!({"type": "stdio", "command": command, "args": args})
            }
            McpNewServer::Http { url, oauth } => {
                let url = url.trim();
                if !mu_front::open::web_page(url) || authority(url).is_none() {
                    return Err(failed("Enter an HTTP or HTTPS endpoint without embedded credentials"));
                }
                let mut entry = json!({"type": "http", "url": url});
                if oauth {
                    entry["auth"] = json!({"type": "oauth"});
                }
                entry
            }
        };
        self.typed(m::MCP_ADD, &(Level::from(level), name, m::NewEntry::Typed(entry)))
    }

    /// The row is from an import listing of this channel. Only its index, not its entry, crosses back.
    pub fn mcp_import(&self, level: McpLevel, row: McpImport) -> Result<String, MobileError> {
        let index = usize::try_from(row.index).map_err(|_| failed("Invalid import row"))?;
        let entry = match row.preview {
            Some(preview) => m::NewEntry::Previewed { preview, row: index },
            None => m::NewEntry::Found(index),
        };
        self.typed(m::MCP_ADD, &(Level::from(level), row.name, entry))
    }

    pub fn mcp_set_timeout(&self, level: McpLevel, name: String, millis: Option<u64>) -> Result<String, MobileError> {
        self.mcp_edit(level, name, m::Options::Timeout(millis))
    }

    pub fn mcp_set_instructions(&self, level: McpLevel, name: String, on: bool) -> Result<String, MobileError> {
        self.mcp_edit(level, name, m::Options::Instructions(on))
    }

    pub fn mcp_remove(&self, name: String) -> Result<Vec<String>, MobileError> {
        self.typed(m::MCP_REMOVE, &name)
    }

    pub fn mcp_set_enabled(&self, name: String, on: bool) -> Result<bool, MobileError> {
        self.typed(m::MCP_SET_ENABLED, &(name, on))
    }

    pub fn mcp_apply(&self) -> Result<Vec<String>, MobileError> {
        let applied: m::Applied = self.typed(m::MCP_APPLY, &false)?;
        Ok(applied.lines)
    }

    pub fn mcp_reconnect(&self, name: String) -> Result<u64, MobileError> {
        let result: m::Reconnected = self.typed(m::MCP_RECONNECT, &(name, false))?;
        Ok(result.tools as u64)
    }

    pub fn mcp_login_start(&self, name: String) -> Result<u64, MobileError> {
        let started: login::Flow = self.typed(login::MCP_LOGIN_START, &login::Start { name })?;
        Ok(started.flow)
    }

    pub fn mcp_login_poll(&self, flow: u64, millis: u32) -> Result<Vec<McpLoginStep>, MobileError> {
        Ok(self.wait_pushed(millis)?.into_iter().filter_map(|p| login_step(flow, &p.name, &p.data_json)).collect())
    }

    pub fn mcp_login_paste(&self, flow: u64, text: String) -> Result<(), MobileError> {
        let paste = Zeroizing::new(text);
        self.typed(login::MCP_LOGIN_PASTE, &json!({"flow": flow, "text": paste.as_str()}))
    }

    pub fn mcp_login_cancel(&self, flow: u64) -> Result<(), MobileError> {
        self.typed(login::MCP_LOGIN_CANCEL, &login::Flow { flow })
    }

    pub fn mcp_after_login(&self, name: String) -> Result<u64, MobileError> {
        let (tools, _): (usize, bool) = self.typed(login::MCP_AFTER_LOGIN, &name)?;
        Ok(tools as u64)
    }
}

impl HostChannel {
    fn mcp_edit(&self, level: McpLevel, name: String, options: m::Options) -> Result<String, MobileError> {
        self.require_wire(44, "MCP editing")?;
        self.typed(m::MCP_EDIT, &m::Edit { name, level: level.into(), options })
    }
}

fn login_step(expected: u64, kind: &str, data: &str) -> Option<McpLoginStep> {
    match kind {
        login::URL => {
            let login::Url { flow, url } = serde_json::from_str(data).ok()?;
            if flow != expected {
                return None;
            }
            Some(match authority(&url).filter(|_| mu_front::open::openable(&url, None)) {
                Some(authority) => McpLoginStep::Link { authority: authority.to_owned(), url },
                None => McpLoginStep::UnsafeLink,
            })
        }
        login::NOTICE => {
            let login::Notice { flow, text } = serde_json::from_str(data).ok()?;
            (flow == expected).then_some(McpLoginStep::Notice { text })
        }
        login::DONE => {
            let login::Done { flow, error } = serde_json::from_str(data).ok()?;
            (flow == expected).then_some(McpLoginStep::Done { error })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MobileClient;

    #[test]
    fn writes_and_imports_read_back_but_definition_details_stay_on_the_host() {
        let workspace = MobileClient::sample_workspace().unwrap();
        let channel = workspace.open_host_channel("sample".into()).unwrap();
        let command = || McpNewServer::Command { command: "sample-cli".into(), arguments: "--path 'two words'".into() };
        assert!(channel.mcp_add(McpLevel::Profile, "../bad".into(), command()).is_err());
        channel.mcp_add(McpLevel::Profile, "custom".into(), command()).unwrap();
        assert!(channel.mcp_add(McpLevel::Profile, "custom".into(), command()).is_err());
        assert_eq!(channel.mcp_inspect("custom".into()).unwrap().server.target, "sample-cli");
        let row = channel.mcp_servers(true).unwrap().imports.remove(0);
        assert_eq!((&*row.tool, &*row.target, row.secrets), ("Claude Code", "https://tasks.example", 1));
        let name = row.name.clone();
        let stale = McpImport { preview: Some("stale".into()), ..row.clone() };
        assert!(row.preview.is_some() && channel.mcp_import(McpLevel::Profile, stale).is_err());
        assert!(channel.mcp_import(McpLevel::Profile, row).unwrap().ends_with("/mcp.json"));
        channel.mcp_apply().unwrap();
        let loaded = channel.mcp_inspect(name.clone()).unwrap();
        assert_eq!(loaded.server.target, "https://tasks.example");
        assert!(!format!("{loaded:?}").contains("sample-private-path"));
        assert_eq!(loaded.tools.unwrap().len(), 2);
        assert!(channel.mcp_set_timeout(McpLevel::Project, name.clone(), Some(8000)).is_err());
        channel.mcp_set_timeout(McpLevel::Profile, name.clone(), Some(8000)).unwrap();
        assert!(channel.mcp_remove("workspace-search".into()).is_err());
        assert_eq!(channel.mcp_inspect("workspace-search".into()).unwrap().editable_level, None);
        channel.mcp_set_enabled("workspace-search".into(), false).unwrap();
        channel.close();
        let again = workspace.open_host_channel("sample".into()).unwrap();
        assert_eq!(again.mcp_inspect(name.clone()).unwrap().timeout_ms, Some(8000));
        assert!(!again.mcp_inspect("workspace-search".into()).unwrap().server.enabled);
        assert_eq!(again.mcp_reconnect("custom".into()).unwrap(), 2);
        again.mcp_remove(name.clone()).unwrap();
        assert!(again.mcp_inspect(name).is_err());
    }

    #[test]
    fn a_cancelled_login_reports_done_and_leaves_the_server_signed_out() {
        let channel = MobileClient::sample_workspace().unwrap().open_host_channel("sample".into()).unwrap();
        let flow = channel.mcp_login_start("calendar".into()).unwrap();
        channel.mcp_login_cancel(flow).unwrap();
        assert!(
            (0..3)
                .flat_map(|_| channel.mcp_login_poll(flow, 1000).unwrap())
                .any(|e| matches!(e, McpLoginStep::Done { error: Some(_) }))
        );
        assert!(channel.mcp_login_paste(flow, "http://localhost/cb?code=sample".into()).is_err());
        assert!(channel.mcp_inspect("calendar".into()).unwrap().server.needs_login);
    }

    #[test]
    fn login_shows_only_its_own_https_link_and_applies_the_credential_after_done() {
        assert!(login_step(2, login::DONE, r#"{"flow":1,"error":null}"#).is_none());
        for url in ["http://auth.example/", "https://a@auth.example/", "https:///path"] {
            assert!(matches!(
                login_step(1, login::URL, &json!({"flow": 1, "url": url}).to_string()),
                Some(McpLoginStep::UnsafeLink)
            ));
        }
        let channel = MobileClient::sample_workspace().unwrap().open_host_channel("sample".into()).unwrap();
        let flow = channel.mcp_login_start("calendar".into()).unwrap();
        let first = channel.mcp_login_poll(flow, 1000).unwrap();
        assert!(
            first.iter().any(|e| matches!(e, McpLoginStep::Link { authority, .. } if authority == "calendar.example"))
        );
        channel.mcp_login_paste(flow, "http://localhost/cb?code=sample".into()).unwrap();
        assert!(
            (0..3)
                .flat_map(|_| channel.mcp_login_poll(flow, 1000).unwrap())
                .any(|e| matches!(e, McpLoginStep::Done { error: None }))
        );
        assert_eq!(channel.mcp_after_login("calendar".into()).unwrap(), 2);
        let state = channel.mcp_inspect("calendar".into()).unwrap();
        assert!(!state.server.needs_login);
        assert_eq!(state.tools.unwrap().len(), 2);
    }
}
