use mu_front::host::agent_defaults::{AGENT_DEFAULTS, AgentDefaults, Change, SET_AGENT_DEFAULT};

use crate::MobileError;
use crate::settings::HostChannel;

pub(crate) const CALLS: &[&str] = &[AGENT_DEFAULTS, SET_AGENT_DEFAULT];

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct AgentDefaultsFacts {
    pub idle_stop: Option<String>,
    pub approval_timeout: u64,
    pub compact_after_idle: Option<String>,
    pub compact_min_tokens: u64,
    pub warnings: Vec<String>,
}

#[derive(uniffi::Enum)]
pub enum AgentDefaultEdit {
    IdleStop { duration: String },
    ApprovalTimeout { seconds: u64 },
    CompactAfterIdle { duration: String },
    CompactMinTokens { tokens: u64 },
}

#[uniffi::export]
impl HostChannel {
    pub fn agent_defaults(&self) -> Result<AgentDefaultsFacts, MobileError> {
        self.require_wire(44, "Agent Defaults")?;
        let f: AgentDefaults = self.typed(AGENT_DEFAULTS, &())?;
        Ok(AgentDefaultsFacts {
            idle_stop: f.idle_stop,
            approval_timeout: f.approval_timeout,
            compact_after_idle: f.compact_after_idle,
            compact_min_tokens: f.compact_min_tokens,
            warnings: f.warnings,
        })
    }

    pub fn set_agent_default(&self, edit: AgentDefaultEdit) -> Result<(), MobileError> {
        self.require_wire(44, "Agent Defaults")?;
        let change = match edit {
            AgentDefaultEdit::IdleStop { duration } => Change::IdleStop(duration),
            AgentDefaultEdit::ApprovalTimeout { seconds } => Change::ApprovalTimeout(seconds),
            AgentDefaultEdit::CompactAfterIdle { duration } => Change::CompactAfterIdle(duration),
            AgentDefaultEdit::CompactMinTokens { tokens } => Change::CompactMinTokens(tokens),
        };
        self.typed(SET_AGENT_DEFAULT, &change)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MobileClient;

    #[test]
    fn agent_defaults_follow_the_opened_scope_and_survive_reopening() {
        let root = MobileClient::sample_workspace().unwrap();
        assert!(root.open_host_channel("another-profile".into()).is_err());
        let host = root.open_host_channel("sample".into()).unwrap();
        assert!(host.set_agent_default(AgentDefaultEdit::IdleStop { duration: "0s".into() }).is_err());
        host.set_agent_default(AgentDefaultEdit::IdleStop { duration: "20m".into() }).unwrap();
        host.set_agent_default(AgentDefaultEdit::CompactAfterIdle { duration: "off".into() }).unwrap();
        host.set_agent_default(AgentDefaultEdit::ApprovalTimeout { seconds: 45 }).unwrap();
        host.close();
        let reopened = root.open_host_channel("sample".into()).unwrap().agent_defaults().unwrap();
        assert_eq!(reopened.idle_stop.as_deref(), Some("20m"));
        assert_eq!(reopened.compact_after_idle, None);
        assert_eq!(reopened.approval_timeout, 45);
        assert_eq!(reopened.compact_min_tokens, 200_000);
    }
}
