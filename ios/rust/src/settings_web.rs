//! Settings: the host's `/web` choice and its shared Accounts credentials.

use mu_base::web_search::{SearchBackend, default_model, key_id, label};
use mu_front::flow::web::wizard::{Answer, Step, Wizard};
use mu_front::host::web::{SET_WEB, WEB_STATE, WebState};

use crate::settings::HostChannel;
use crate::settings_accounts::AccountRow;
use crate::{MobileError, failed};

pub(crate) const CALLS: &[&str] = &[WEB_STATE, SET_WEB];

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct WebSettingsFacts {
    pub provider: String,
    pub approved: Option<String>,
    pub model: Option<String>,
    pub needs_key: bool,
    pub credentials: Vec<AccountRow>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct WebProviderOption {
    pub row: u32,
    pub label: String,
    pub detail: String,
    pub about: String,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum WebProviderSelection {
    Saved,
    NeedsApproval { title: String, message: String },
    NeedsCredential { id: String },
}

fn wizard(state: WebState) -> Wizard {
    Wizard::new(state.current, move |id| state.keys.iter().any(|key| key == id))
}

#[uniffi::export]
impl HostChannel {
    pub fn web_settings(&self) -> Result<WebSettingsFacts, MobileError> {
        let WebState { current, keys } = self.typed(WEB_STATE, &())?;
        let mut facts = WebSettingsFacts {
            provider: "Not configured".into(),
            approved: None,
            model: None,
            needs_key: false,
            credentials: self
                .account_rows()?
                .rows
                .into_iter()
                .filter(|row| {
                    [SearchBackend::Parallel, SearchBackend::Exa, SearchBackend::Anthropic, SearchBackend::Openai]
                        .into_iter()
                        .any(|b| key_id(b) == Some(row.id.as_str()))
                })
                .collect(),
        };
        if let Some(choice) = current {
            facts.provider = label(choice.backend, choice.keyless).into();
            facts.approved = if choice.keyless { choice.approved } else { None };
            facts.model = choice.model.or_else(|| default_model(choice.backend).map(str::to_owned));
            facts.needs_key = !choice.keyless && key_id(choice.backend).is_some_and(|id| !keys.iter().any(|k| k == id));
        }
        Ok(facts)
    }

    pub fn web_providers(&self) -> Result<Vec<WebProviderOption>, MobileError> {
        let Step::Pick { items, .. } = wizard(self.typed(WEB_STATE, &())?).step() else {
            return Err(failed("web search provider choices are unavailable"));
        };
        Ok(items
            .into_iter()
            .enumerate()
            .map(|(index, item)| WebProviderOption {
                row: index as u32,
                label: item.label,
                detail: item.detail,
                about: item.about,
            })
            .collect())
    }

    /// Applies the wizard's next step; a keyless provider is never saved before its terms are approved.
    pub fn select_web_provider(&self, row: u32, approved: bool) -> Result<WebProviderSelection, MobileError> {
        let state: WebState = self.typed(WEB_STATE, &())?;
        let current = state.current.clone();
        let mut wizard = wizard(state);
        let row = row as usize;
        if !matches!(wizard.step(), Step::Pick { items, .. } if row < items.len()) {
            return Err(failed("no such web search provider choice"));
        }
        wizard.answer(Answer::Pick(row));
        if let Step::Pick { title, context, .. } = wizard.step() {
            if !approved {
                return Ok(WebProviderSelection::NeedsApproval { title, message: context });
            }
            wizard.answer(Answer::Pick(0));
        }
        match wizard.step() {
            Step::NeedKey(id) => Ok(WebProviderSelection::NeedsCredential { id: id.into() }),
            Step::Done(mut choice) => {
                if let Some(current) = current.filter(|c| c.backend == choice.backend) {
                    choice.model = current.model;
                }
                let () = self.typed(SET_WEB, &choice)?;
                Ok(WebProviderSelection::Saved)
            }
            _ => Err(failed("web search provider choice was not saved")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MobileClient, settings_accounts::KeyChoiceKind};

    fn option(channel: &HostChannel, label: &str) -> WebProviderOption {
        channel.web_providers().unwrap().into_iter().find(|row| row.label == label).unwrap()
    }

    #[test]
    fn settings_web_requires_explicit_approval_and_off_clears_it() {
        let workspace = MobileClient::sample_workspace().unwrap();
        let channel = workspace.open_host_channel("sample".into()).unwrap();
        let free = option(&channel, "Exa (no key)");
        assert_eq!(channel.web_settings().unwrap().provider, "Not configured");
        assert!(channel.select_web_provider(u32::MAX, false).is_err());
        let WebProviderSelection::NeedsApproval { message, .. } = channel.select_web_provider(free.row, false).unwrap()
        else {
            panic!("a free endpoint must prompt before it is saved");
        };
        assert!(message.contains("mcp.exa.ai") && message.contains("train"));
        assert_eq!(channel.web_settings().unwrap().provider, "Not configured");
        assert_eq!(channel.select_web_provider(free.row, true).unwrap(), WebProviderSelection::Saved);
        channel.close();

        let channel = workspace.open_host_channel("sample".into()).unwrap();
        let configured = channel.web_settings().unwrap();
        assert_eq!(configured.provider, free.label);
        assert!(configured.approved.is_some());
        assert!(!configured.needs_key);
        let off = option(&channel, "Off");
        assert_eq!(channel.select_web_provider(off.row, false).unwrap(), WebProviderSelection::Saved);
        let off = channel.web_settings().unwrap();
        assert_eq!(off.provider, "Off");
        assert_eq!(off.approved, None);
    }

    #[test]
    fn settings_web_uses_the_same_stored_credentials_as_accounts() {
        let workspace = MobileClient::sample_workspace().unwrap();
        let channel = workspace.open_host_channel("sample".into()).unwrap();
        let facts = channel.web_settings().unwrap();
        assert_eq!(facts.credentials.len(), 4);
        let exa = facts.credentials.iter().find(|row| row.id == "exa").unwrap();
        assert!(exa.env_set && !exa.stored, "an environment variable alone does not configure a search key");
        let choice = option(&channel, "Exa (API key)");
        assert_eq!(
            channel.select_web_provider(choice.row, false).unwrap(),
            WebProviderSelection::NeedsCredential { id: "exa".into() }
        );
        channel.save_key("exa".into(), KeyChoiceKind::Env, "EXA_API_KEY".into(), None).unwrap();
        assert_eq!(option(&channel, &choice.label).detail, "key saved");
        assert_eq!(channel.select_web_provider(choice.row, false).unwrap(), WebProviderSelection::Saved);
        let configured = channel.web_settings().unwrap();
        assert_eq!(configured.provider, choice.label);
        assert!(!configured.needs_key);
        assert!(channel.remove_key("exa".into()).unwrap().removed);
        let after = channel.web_settings().unwrap();
        assert_eq!(after.provider, choice.label);
        assert!(after.needs_key);
        assert!(!after.credentials.iter().find(|row| row.id == "exa").unwrap().stored);
    }
}
