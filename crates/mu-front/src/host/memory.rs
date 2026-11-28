//! `/memory`: the memory plugin's files, log, commits and reverts (table row "/memory"). Editing a
//! memory file goes through `read_file` and `write_file` (see `plans`).

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const PLUGIN_REQUEST: &str = "plugin_request";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PluginRequest {
    pub plugin: String,
    pub method: String,
    pub params: Value,
    pub timeout_secs: u64,
}
