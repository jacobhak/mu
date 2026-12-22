//! The scheduled prompts of the attached agent. No path or session selector is accepted.

use serde::{Deserialize, Serialize};

pub const CALL: &str = "schedule";
pub const WIRE: u32 = 46;
pub const OBSERVER_ERROR: &str = "Only an interactive connection can change scheduled prompts";

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    List {},
    Create { delay: String, prompt: String },
    Edit { id: String, delay: String, prompt: String },
    SetPaused { id: String, paused: bool },
    Remove { id: String },
}

impl Request {
    pub fn mutates(&self) -> bool {
        !matches!(self, Self::List {})
    }

    pub fn from_call(args: serde_json::Value, wire: u32, control: bool) -> Result<Self, String> {
        if wire < WIRE {
            return Err("Update and restart the host agent to manage scheduled prompts".into());
        }
        let request: Self = serde_json::from_value(args).map_err(|_| "Invalid schedule request".to_owned())?;
        if request.mutates() && !control {
            return Err(OBSERVER_ERROR.into());
        }
        Ok(request)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Scheduled,
    Waiting,
    Paused,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct Row {
    pub id: String,
    pub prompt: String,
    pub delay: String,
    pub remaining: String,
    pub status: Status,
}

/// Host-side validation used by both the live and sample hosts.
pub fn validate(delay: &str, prompt: &str) -> Result<std::time::Duration, String> {
    let delay = delay.trim();
    let duration =
        (delay.len() <= 64).then(|| mu_base::config::parse_duration(delay)).flatten().filter(|d| !d.is_zero());
    let duration = duration.ok_or("Enter a positive delay such as 30m or 1h30m")?;
    if prompt.trim().is_empty() {
        return Err("Enter a prompt to send".into());
    }
    if prompt.len() > 64 << 10 {
        return Err("The prompt exceeds 64 KiB".into());
    }
    Ok(duration)
}
