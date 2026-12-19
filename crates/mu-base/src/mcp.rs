//! MCP configuration types the client needs: where a server is configured, what name it may have
//! and what an import scan found.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Level {
    /// `<profileHome>/mcp.json`
    User,
    /// `<cwd>/.mu/mcp.json`
    Project,
}

/// Names become part of tool names (`mcp__<server>_<tool>`), so keep them plain.
pub fn check_name(name: &str) -> Result<(), String> {
    let ok =
        !name.is_empty() && name.len() <= 48 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if ok {
        Ok(())
    } else {
        Err(format!("`{name}` is not a valid server name (letters, digits, `_` and `-`, up to 48)"))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Found {
    /// Human label of the source: `Claude Code`, `omp (profile work)`, `Codex`, ...
    pub tool: String,
    pub file: PathBuf,
    pub name: String,
    /// Converted to omp's format, with an explicit `type` (`stdio` or `http`).
    pub entry: Value,
    /// `stdio` or `http`.
    pub kind: String,
    /// What it runs or talks to, safe to display: the command, or `scheme://host` of the url.
    pub target: String,
}
