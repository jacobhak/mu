//! The composer's completion list, skills and user commands, and the plugin list: what comes from the
//! host's context and plugins.

use super::complete::Entry;
use serde::{Deserialize, Serialize};

pub const COMPLETIONS: &str = "completions";
pub const EXPAND: &str = "expand";
pub const SKILLS: &str = "skills";
pub const PLUGINS: &str = "plugins";
pub const OBSERVE: &str = "observe";
pub const GHOST: &str = "ghost";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Completions {
    pub entries: Vec<Entry>,
    /// `providers.toml` did not read: the custom endpoint names are missing from the list.
    pub error: Option<String>,
}

/// What `/name arg` stands for when it is not a built-in command.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Expanded {
    Prompt(String),
    Mode { name: String, prompt: Option<String> },
    UnknownSkill,
    UnknownCommand,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SkillRow {
    pub name: String,
    pub hidden: bool,
    pub description: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PluginRow {
    pub name: String,
    pub label: String,
    pub running: bool,
    pub extra: String,
}
