//! First-task setup on the SSH host, over the Settings host channel: readiness, the default model and the
//! imports a new profile may take. The host owns the rules; this file only reshapes its replies.

use mu_front::host::models::{IMPORT_OFFERS, ImportOffersArgs};
use mu_front::host::onboarding::{Check, ModelReadiness, READINESS, Readiness, SET_DEFAULT, SetDefault, WIRE};
use mu_front::host::startup::ImportOffer;

use crate::live_host::AttachedCall;
use crate::settings::HostChannel;
use crate::settings_models::ModelsImportOffer;
use crate::{MobileClient, MobileError};

pub(crate) const CALLS: &[&str] = &[READINESS, SET_DEFAULT];

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct OnboardingState {
    pub new_profile: bool,
    pub permission_required: bool,
    pub saved_permission: Option<String>,
    /// The running agent's `--permissions` override, which a saved choice must not replace.
    pub permissions_flag: Option<String>,
    pub default_model: Option<String>,
    /// The model that was checked, when it can serve a first task.
    pub ready_model: Option<String>,
    /// Why the model cannot serve, in the host's words; none when it can or when none is chosen.
    pub problem: Option<String>,
    pub can_send: bool,
}

impl From<Readiness> for OnboardingState {
    fn from(r: Readiness) -> Self {
        let can_send = r.can_send();
        let mode = |m| serde_json::to_value(m).ok().and_then(|v| v.as_str().map(str::to_owned));
        let (ready_model, problem) = match r.model {
            ModelReadiness::NoModel => (None, None),
            ModelReadiness::Ready { selector } => (Some(selector), None),
            ModelReadiness::Blocked { message, .. } => (None, Some(message)),
        };
        Self {
            new_profile: r.new_profile,
            permission_required: r.permission_required,
            saved_permission: r.saved_permission.and_then(mode),
            permissions_flag: r.permissions_flag.and_then(mode),
            default_model: r.default_model,
            ready_model,
            problem,
            can_send,
        }
    }
}

#[uniffi::export]
impl MobileClient {
    /// A separate settings connection cannot see the running agent's permission override.
    pub fn session_readiness(&self, selector: Option<String>) -> Result<Option<OnboardingState>, MobileError> {
        let args = serde_json::json!(Check { selector });
        let answer: Option<Readiness> = self.attached_call(|reply| AttachedCall::Readiness { args, reply })?;
        Ok(answer.map(Into::into))
    }
}

#[uniffi::export]
impl HostChannel {
    /// None from a host older than this check, which keeps its existing behaviour.
    pub fn onboarding_readiness(&self, selector: Option<String>) -> Result<Option<OnboardingState>, MobileError> {
        if self.facts().wire < WIRE {
            return Ok(None);
        }
        let selector = selector.filter(|s| !s.is_empty());
        let answer: Readiness = self.typed(READINESS, &Check { selector })?;
        Ok(Some(answer.into()))
    }

    /// Saves `selector` (`provider/model`) as the profile's default model.
    pub fn onboarding_set_default(&self, selector: String) -> Result<(), MobileError> {
        self.require_wire(WIRE, "Saving the first model")?;
        self.typed(SET_DEFAULT, &SetDefault { selector })
    }

    /// Model settings that can be copied from omp, pi, Claude Code or Codex. Logins are never copied.
    pub fn onboarding_import_offers(&self) -> Result<Vec<ModelsImportOffer>, MobileError> {
        self.require_wire(WIRE, "Importing")?;
        let offers: Vec<ImportOffer> = self.typed(IMPORT_OFFERS, &ImportOffersArgs { include_runtimes: true })?;
        Ok(offers.into_iter().map(Into::into).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MobileClient;
    use mu_base::permissions::PermissionMode;

    #[test]
    fn readiness_keeps_the_hosts_reason_and_only_a_ready_model_with_a_permission_choice_can_send() {
        let readiness = |permission_required, model| {
            OnboardingState::from(Readiness {
                new_profile: true,
                permission_required,
                permissions_flag: None,
                saved_permission: Some(PermissionMode::Ask),
                default_model: None,
                model,
            })
        };
        let blocked = readiness(
            false,
            ModelReadiness::Blocked {
                issue: mu_front::host::onboarding::Issue::SignIn,
                provider: Some("anthropic".into()),
                message: "Sign in to anthropic".into(),
            },
        );
        assert_eq!((blocked.can_send, blocked.problem.as_deref()), (false, Some("Sign in to anthropic")));
        assert_eq!(blocked.saved_permission.as_deref(), Some("ask"));
        let ready = ModelReadiness::Ready { selector: "anthropic/m".into() };
        assert!(!readiness(true, ready.clone()).can_send);
        let ready = readiness(false, ready);
        assert_eq!((ready.can_send, ready.ready_model.as_deref()), (true, Some("anthropic/m")));
    }

    #[test]
    fn attached_readiness_checks_the_agents_wire_and_control() {
        use crate::live_host::AttachedRequests;
        use mu_base::wire::ClientLine;
        let mut requests = AttachedRequests::default();
        for (wire, control) in [(WIRE - 1, true), (WIRE, false), (WIRE, true)] {
            let (reply, mut result) = tokio::sync::oneshot::channel();
            let args = serde_json::json!({"selector":"provider/model"});
            let request = AttachedCall::Readiness { args: args.clone(), reply };
            let line = requests.request(request, true, control, wire, &mut 0);
            if wire < WIRE {
                assert!(line.is_none());
                assert!(result.try_recv().unwrap().unwrap().is_null());
            } else if !control {
                assert!(line.is_none());
                assert!(result.try_recv().unwrap().is_err());
            } else {
                assert!(
                    matches!(line, Some(ClientLine::Host { call, args: sent, .. }) if call == READINESS && sent == args)
                );
            }
        }
    }

    #[test]
    fn a_host_older_than_the_check_is_never_asked() {
        let client = MobileClient::sample_workspace().unwrap();
        let channel = client.open_host_channel("sample".into()).unwrap();
        let mut channel = std::sync::Arc::into_inner(channel).unwrap();
        channel.claim_wire(WIRE - 1);
        assert_eq!(channel.onboarding_readiness(None).unwrap(), None);
        assert!(channel.onboarding_set_default("anthropic/m".into()).is_err());
    }
}
