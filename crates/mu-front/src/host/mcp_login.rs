//! Signing in to an OAuth MCP server (table row "MCP"): the flow runs on the host, in the `mu-mcp-http`
//! bridge; the sign-in URL and the pasted redirect cross the wire, the tokens never do.

use serde::{Deserialize, Serialize};

pub const MCP_LOGIN_START: &str = "mcp_login_start";
pub const MCP_LOGIN_PASTE: &str = "mcp_login_paste";
pub const MCP_LOGIN_CANCEL: &str = "mcp_login_cancel";
/// `name` -> tool count and whether the tool set changed (pending): restarts the server on its new
/// credential and lists its tools.
pub const MCP_AFTER_LOGIN: &str = "mcp_after_login";

/// Pushed: the sign-in link of a waiting login (`Url`).
pub const URL: &str = "mcp_login_url";
/// Pushed: a line the waiting login reports (`Notice`).
pub const NOTICE: &str = "mcp_login_notice";
/// Pushed: the login ended (`Done`).
pub const DONE: &str = "mcp_login_done";

/// Starts a login for a server (`Start` -> `Flow`): the answer names the id the host keys the login by.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Start {
    pub name: String,
}

/// Names one login by the id the host minted for it at `MCP_LOGIN_START`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Flow {
    pub flow: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Url {
    pub flow: u64,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Notice {
    pub flow: u64,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Done {
    pub flow: u64,
    /// Why the login did not finish; none when it did.
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Paste {
    pub flow: u64,
    pub text: String,
}
