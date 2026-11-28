//! MCP servers and plugin status (table row "MCP"): the configured servers and their state, changes to
//! the config files, trust, and bringing the running servers in line. The sign-in is `mcp_login`.

use mu_base::mcp::Found;
use serde::{Deserialize, Serialize};

/// `with_found` -> `McpServers`.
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
/// `(level, name, entry)` -> the file written.
pub const MCP_ADD: &str = "mcp_add";
/// `name` -> the files it was removed from.
pub const MCP_REMOVE: &str = "mcp_remove";
/// `(name, on)` -> whether anything changed.
pub const MCP_SET_ENABLED: &str = "mcp_set_enabled";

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

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct McpServers {
    pub servers: Vec<ServerRow>,
    pub warnings: Vec<String>,
    /// Servers other tools have configured; empty unless asked for.
    pub found: Vec<Found>,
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
