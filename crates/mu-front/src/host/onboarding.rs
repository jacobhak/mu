//! Interactive first-task preflight. Noninteractive runs do not call this surface.

use mu_base::permissions::PermissionMode;
use serde::{Deserialize, Serialize};

pub const WIRE: u32 = 57;
pub const READINESS: &str = "onboarding_readiness";
pub const SET_DEFAULT: &str = "onboarding_set_default";

pub fn call_error(call: &str, wire: u32, controlling: bool) -> Option<String> {
    if !matches!(call, READINESS | SET_DEFAULT) {
        None
    } else if wire < WIRE {
        Some(format!("interactive onboarding requires wire {WIRE}"))
    } else if !controlling {
        Some("interactive onboarding requires a controlling connection".into())
    } else {
        None
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Check {
    /// Effective session/CLI selection, if any; otherwise check the profile's default.
    #[serde(default)]
    pub selector: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Readiness {
    pub new_profile: bool,
    pub permission_required: bool,
    #[serde(default)]
    pub permissions_flag: Option<PermissionMode>,
    /// A valid explicit choice in this profile, not an inherited mode or an implicit default.
    pub saved_permission: Option<PermissionMode>,
    pub default_model: Option<String>,
    pub model: ModelReadiness,
}

impl Readiness {
    pub fn can_send(&self) -> bool {
        !self.permission_required && matches!(self.model, ModelReadiness::Ready { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ModelReadiness {
    NoModel,
    Ready { selector: String },
    Blocked { issue: Issue, provider: Option<String>, message: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Issue {
    Configuration,
    Model,
    Unlock,
    SignIn,
    Gateway,
    Runtime,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SetDefault {
    /// Concrete provider/model, optionally with an effort suffix; never a role alias.
    pub selector: String,
}
