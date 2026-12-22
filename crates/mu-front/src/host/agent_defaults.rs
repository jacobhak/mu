//! Agent settings do not include executable hooks or state-key configuration.
use serde::{Deserialize, Serialize};

pub const AGENT_DEFAULTS: &str = "agent_defaults";
pub const SET_AGENT_DEFAULT: &str = "set_agent_default";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentDefaults {
    pub idle_stop: Option<String>,
    pub approval_timeout: u64,
    pub compact_after_idle: Option<String>,
    pub compact_min_tokens: u64,
    pub warnings: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    IdleStop(String),
    ApprovalTimeout(u64),
    CompactAfterIdle(String),
    CompactMinTokens(u64),
}

impl Change {
    pub fn validated(self) -> Result<Self, String> {
        fn duration(s: &str) -> Result<String, String> {
            let s = s.trim();
            if s.is_empty() || s.eq_ignore_ascii_case("off") {
                return Ok("off".into());
            }
            mu_base::config::parse_duration(s)
                .filter(|d| !d.is_zero())
                .map(|_| s.to_owned())
                .ok_or_else(|| "Enter a positive duration such as 30s or 10m, or off".into())
        }
        Ok(match self {
            Self::IdleStop(s) => Self::IdleStop(duration(&s)?),
            Self::CompactAfterIdle(s) => Self::CompactAfterIdle(duration(&s)?),
            Self::ApprovalTimeout(n) | Self::CompactMinTokens(n) if i64::try_from(n).is_err() => {
                return Err("The number is too large for config.toml".into());
            }
            _ => self,
        })
    }
}
