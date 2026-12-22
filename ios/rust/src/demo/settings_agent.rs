use mu_front::host::agent_defaults::{AGENT_DEFAULTS, AgentDefaults, Change, SET_AGENT_DEFAULT};
use serde_json::{Value, json};

use super::host_settings::Answered;

pub(super) struct Sample(AgentDefaults);

impl Default for Sample {
    fn default() -> Self {
        Self(AgentDefaults {
            idle_stop: Some("10m".into()),
            approval_timeout: 0,
            compact_after_idle: Some("4m".into()),
            compact_min_tokens: 200_000,
            warnings: Vec::new(),
        })
    }
}

impl Sample {
    pub(super) fn call(&mut self, name: &str, args: &Value) -> Option<Answered> {
        Some(match name {
            AGENT_DEFAULTS => Answered::ok(json!(self.0)),
            SET_AGENT_DEFAULT => {
                let change = serde_json::from_value::<Change>(args.clone())
                    .map_err(|e| e.to_string())
                    .and_then(Change::validated);
                match change {
                    Ok(change) => {
                        match change {
                            Change::IdleStop(s) => self.0.idle_stop = (s != "off").then_some(s),
                            Change::ApprovalTimeout(n) => self.0.approval_timeout = n,
                            Change::CompactAfterIdle(s) => self.0.compact_after_idle = (s != "off").then_some(s),
                            Change::CompactMinTokens(n) => self.0.compact_min_tokens = n,
                        }
                        Answered::ok(Value::Null)
                    }
                    Err(error) => Answered::err(error),
                }
            }
            _ => return None,
        })
    }
}
