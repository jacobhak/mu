//! MCP servers and plugin status (table row "MCP"): the configured servers and their state, changes to
//! the config files, trust, and bringing the running servers in line. The sign-in is `mcp_login`.

use mu_base::mcp::Level;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// `with_found` -> `McpServers`. The host keeps the entries it found for that listing, which `MCP_ADD`
/// names by row, of that listing (`NewEntry::Previewed`) or of the last one (`NewEntry::Found`).
pub const MCP_SERVERS: &str = "mcp_servers";
/// `show_warnings` -> `Applied` (pending).
pub const MCP_APPLY: &str = "mcp_apply";
/// `(name, verbose)` -> `Reconnected` (pending).
pub const MCP_RECONNECT: &str = "mcp_reconnect";
/// `files`, or `None` for every file waiting for trust -> how many were trusted.
pub const MCP_TRUST: &str = "mcp_trust";
pub const MCP_UNTRUST: &str = "mcp_untrust";
/// The names of the loaded servers.
pub const MCP_NAMES: &str = "mcp_names";
/// Names of environment variables -> those that are set and non-empty.
pub const MCP_ENV_SET: &str = "mcp_env_set";
/// `(level, name, NewEntry)` -> the file written.
pub const MCP_ADD: &str = "mcp_add";
/// `name` -> the files it was removed from.
pub const MCP_REMOVE: &str = "mcp_remove";
/// `(name, on)` -> whether anything changed.
pub const MCP_SET_ENABLED: &str = "mcp_set_enabled";
/// Server name -> configuration and cached tools, without connecting.
pub const MCP_INSPECT: &str = "mcp_inspect";
pub const MCP_EDIT: &str = "mcp_edit";

/// One configured server, as the lists show it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ServerRow {
    pub name: String,
    pub kind_label: String,
    /// The command, or `scheme://host` of the url.
    pub target: String,
    /// `user`, `project` or the file.
    pub level: String,
    pub state: String,
    pub enabled: bool,
    pub needs_login: bool,
    pub wants_oauth: bool,
}

/// A server other tools have configured, as the import list shows it. Its entry, with any literal tokens,
/// stays on the host: importing names the row (`NewEntry::Found`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FoundRow {
    /// Human label of the source: `Claude Code`, `omp (profile work)`, `Codex`, ...
    pub tool: String,
    pub name: String,
    /// `stdio` or `http`.
    pub kind: String,
    /// The command, or `scheme://host` of the url.
    pub target: String,
    /// How many of its env and header values are literal, which may be tokens.
    pub secrets: usize,
}

/// Where a new server's entry comes from: a row of the last import listing, or an entry typed by the user.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum NewEntry {
    Found(usize),
    /// A row of the listing that returned this `McpServers::preview`.
    Previewed {
        preview: String,
        row: usize,
    },
    Typed(Value),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Inspection {
    pub server: ServerRow,
    pub trusted: bool,
    pub editable_level: Option<Level>,
    pub timeout_ms: Option<u64>,
    pub instructions: bool,
    /// `None` when tools have not been listed; an empty list is a known result.
    pub tools: Option<Vec<String>>,
}

/// Changes only non-credential fields, in the same file the inspected server came from.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Edit {
    pub name: String,
    pub level: Level,
    pub options: Options,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Options {
    /// `None` restores the default; `Some(0)` disables the timeout.
    Timeout(Option<u64>),
    Instructions(bool),
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct McpServers {
    pub servers: Vec<ServerRow>,
    pub warnings: Vec<String>,
    /// Servers other tools have configured; empty unless asked for.
    pub found: Vec<FoundRow>,
    /// Names this `found` listing in `NewEntry::Previewed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Applied {
    pub lines: Vec<String>,
    /// The tool list changed.
    pub refresh: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Reconnected {
    pub tools: usize,
    pub changed: bool,
    pub ms: u64,
    /// The tool names under the status line, when `verbose`.
    pub listing: String,
}
