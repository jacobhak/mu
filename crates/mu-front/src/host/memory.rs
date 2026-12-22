//! `/memory`: the memory plugin's files, log, commits and reverts (table row "/memory"). Editing a
//! memory file goes through `read_file` and `write_file` (see `plans`).

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const PLUGIN_REQUEST: &str = "plugin_request";
pub const SET_MEMORY_CONFIG: &str = "set_memory_config";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PluginRequest {
    pub plugin: String,
    pub method: String,
    pub params: Value,
    pub timeout_secs: u64,
}

/// Changes one `[memory]` setting in the host profile, without overriding its other settings.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(tag = "field", content = "value", rename_all = "snake_case")]
pub enum MemoryConfigChange {
    Review(bool),
    UserCap(i64),
    ProjectCap(i64),
}

impl MemoryConfigChange {
    pub fn validate(self) -> Result<(), String> {
        match self {
            Self::UserCap(n) | Self::ProjectCap(n) if n <= 0 || usize::try_from(n).is_err() => {
                Err("A character limit must be a positive whole number".into())
            }
            _ => Ok(()),
        }
    }
}
