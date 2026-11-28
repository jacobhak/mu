//! `/login` and `/logout` (table rows "/login, /logout, keys"): the key list, which key a provider id
//! stands for, checking a key against its provider. A key travels only in a request's `KeyChoice`; no
//! type here can hold one.

use mu_base::custom::KeyState;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const KEY_ROWS: &str = "key_rows";
pub const KEY_TARGET: &str = "key_target";
pub const CHECK_KEY: &str = "check_key";
pub const SAVE_KEY: &str = "save_key";
pub const SET_CHAT: &str = "set_chat";
pub const REMOVE_KEY: &str = "remove_key";
pub const LOGOUT_LIST: &str = "logout_list";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TargetKind {
    /// A chat provider.
    Provider,
    /// A search-only service.
    Search,
    /// A custom endpoint.
    Custom,
}

/// What the user is told after a chat provider's key is saved: the routing and billing consequence,
/// worded by the host, which knows the provider.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedNotice {
    /// The key serves chat models.
    pub chat: String,
    /// The key is kept for other uses; chat still goes through the gateway.
    pub gateway: String,
}

/// What a front end needs of a key target: the host resolves an id and sends this.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KeyInfo {
    pub id: String,
    pub label: String,
    pub env_hint: String,
    /// Empty for a custom endpoint.
    pub key_url: String,
    pub kind: TargetKind,
    /// A custom endpoint that takes no key at all.
    pub keyless: bool,
    /// anthropic and openai: the key can serve chat or only web search, so the user must say which.
    pub asks_chat: bool,
    /// `env_hint` is set to a value other than blanks on the host.
    pub env_set: bool,
    /// Whether the stored key's chat models use it; `None` when no key is stored.
    pub stored_chat: Option<bool>,
    /// The custom-endpoint file on the host, named when a keyless endpoint is asked for a key.
    pub providers_path: PathBuf,
    /// Set for a chat provider.
    pub saved: Option<SavedNotice>,
}

/// One row of the key list: a chat provider or a search service, and what is known of its key.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KeyRow {
    pub id: String,
    pub label: String,
    /// `Provider` or `Search`.
    pub kind: TargetKind,
    pub env_hint: String,
    pub stored: bool,
    /// `env_hint` is set on the host.
    pub env_set: bool,
    /// The stored key's chat models use it.
    pub routes_chat: bool,
}

/// A custom endpoint's row of the key list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CustomRow {
    pub id: String,
    pub label: String,
    /// Takes no key (`auth = "none"`).
    pub keyless: bool,
    pub state: KeyState,
}

/// The ChatGPT sign-in as a row shows it. The account's tokens never leave the host.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChatgptLabel {
    pub signed_in: bool,
    /// The grant includes plan usage.
    pub plan_usage: bool,
    /// The email, or the account's subject when there is none.
    pub label: String,
    pub added: String,
}

/// What the `/login` key rows show.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct KeyFacts {
    /// The chat providers, then the search services.
    pub rows: Vec<KeyRow>,
    pub chatgpt: Option<ChatgptLabel>,
    pub customs: Vec<CustomRow>,
    /// `providers.toml` did not read: the custom endpoints are missing from the list.
    pub error: Option<String>,
}

/// A stored key `/logout` can remove.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LogoutRow {
    /// The provider id; the ChatGPT sign-in is `openai-chatgpt`.
    pub id: String,
    pub label: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LogoutList {
    pub rows: Vec<LogoutRow>,
    pub error: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_list_survives_the_wire() {
        let facts = KeyFacts {
            rows: vec![KeyRow {
                id: "anthropic".into(),
                label: "Anthropic".into(),
                kind: TargetKind::Provider,
                env_hint: "ANTHROPIC_API_KEY".into(),
                stored: true,
                env_set: false,
                routes_chat: true,
            }],
            chatgpt: None,
            customs: vec![CustomRow {
                id: "lab".into(),
                label: "Lab".into(),
                keyless: true,
                state: KeyState::NotNeeded,
            }],
            error: Some("bad file".into()),
        };
        let back: KeyFacts = serde_json::from_value(serde_json::to_value(&facts).unwrap()).unwrap();
        assert_eq!(back, facts);
    }
}
