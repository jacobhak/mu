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

/// One entry of the `/login` picker.
#[derive(Clone, Debug, PartialEq)]
pub enum LoginTarget {
    /// A key target (a chat provider or a search service), by id (`KeyTarget::find`).
    ApiKey(String),
    /// Sign in with ChatGPT (or the sign-in menu when already signed in).
    ChatGpt,
    /// The custom-endpoint panel: a new endpoint, or the existing one with this id to edit.
    CustomProvider(Option<String>),
    /// A sign-in through the gateway plugin, for this provider id (`None`: the plugin's own picker).
    Gateway(Option<String>),
    Setup,
    /// Local Claude Code CLI runtime readiness check.
    ClaudeCode,
    /// Local Antigravity CLI ACP runtime readiness check.
    Antigravity,
    /// Local Codex CLI app-server runtime readiness check.
    Codex,
}

/// A `/login` row: what it shows and what choosing it opens.
#[derive(Clone, Debug, PartialEq)]
pub struct LoginItem {
    pub label: String,
    pub detail: String,
    pub target: LoginTarget,
}

/// The short word for a credential's state ("no auth", "key", "key not for chat", "key missing").
pub fn key_state_word(state: KeyState) -> &'static str {
    match state {
        KeyState::NotNeeded => "no auth",
        KeyState::Saved => "key",
        KeyState::Disabled => "key not for chat",
        KeyState::Missing => "key missing",
    }
}

/// The status of a provider's key in `/login`.
fn key_status(stored: bool, env_set: bool, env_name: &str) -> String {
    if stored {
        "key saved".into()
    } else if env_set {
        format!("${env_name} is set")
    } else {
        "not set".into()
    }
}

fn item(label: impl Into<String>, detail: impl Into<String>, target: LoginTarget) -> LoginItem {
    LoginItem { label: label.into(), detail: detail.into(), target }
}

/// The `/login` rows, in the order the TUI shows them today: ChatGPT, then the gateway's sign-ins
/// (`crate::host::gateway_login::LoginRow`), then the API keys, each custom endpoint (key row, then edit row),
/// Claude Code, Antigravity, and "+ Add a custom endpoint…" last.
pub fn login_items(facts: &KeyFacts, gateway: Vec<crate::host::gateway_login::LoginRow>) -> Vec<LoginItem> {
    let chatgpt = match &facts.chatgpt {
        Some(a) if a.plan_usage => format!("signed in as {} · chat on your plan", a.label),
        Some(a) if a.signed_in => "signed in · plan usage not enabled".into(),
        _ => "not signed in".into(),
    };
    let mut rows = vec![item("Continue with ChatGPT", chatgpt, LoginTarget::ChatGpt)];
    rows.extend(
        gateway.into_iter().map(|r| item(r.label, "signs in here, through the gateway", LoginTarget::Gateway(r.id))),
    );
    for r in &facts.rows {
        let mut detail = key_status(r.stored, r.env_set, &r.env_hint);
        let label = match r.kind {
            TargetKind::Search => format!("API key: {} (web search)", r.label),
            _ => format!("API key: {}", r.label),
        };
        if r.kind == TargetKind::Provider && r.stored {
            detail.push_str(if r.routes_chat { " · chat" } else { " · not for chat" });
        }
        rows.push(item(label, detail, LoginTarget::ApiKey(r.id.clone())));
    }
    for c in &facts.customs {
        let label =
            if c.keyless { format!("Custom endpoint: {}", c.label) } else { format!("API key: {} (custom)", c.label) };
        rows.push(item(label, key_state_word(c.state), LoginTarget::ApiKey(c.id.clone())));
        rows.push(item(
            format!("Edit custom endpoint: {}", c.label),
            "address, key, models, reasoning",
            LoginTarget::CustomProvider(Some(c.id.clone())),
        ));
    }
    rows.push(item("Claude Code", "local Claude Code CLI runtime", LoginTarget::ClaudeCode));
    rows.push(item("Antigravity", "local Antigravity ACP runtime", LoginTarget::Antigravity));
    rows.push(item("Codex", "local Codex app-server runtime", LoginTarget::Codex));
    rows.push(item("Set up an app or gateway…", "installation and sign-in options", LoginTarget::Setup));
    rows.push(item("+ Add a custom endpoint…", "guided: address, key, models", LoginTarget::CustomProvider(None)));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::gateway_login::LoginRow;

    fn key_row(id: &str, label: &str, kind: TargetKind, env_hint: &str, stored: bool, env_set: bool) -> KeyRow {
        KeyRow {
            id: id.into(),
            label: label.into(),
            kind,
            env_hint: env_hint.into(),
            stored,
            env_set,
            routes_chat: false,
        }
    }

    fn account(signed_in: bool, plan: bool) -> Option<ChatgptLabel> {
        Some(ChatgptLabel {
            signed_in,
            plan_usage: signed_in && plan,
            label: "me@example.com".into(),
            added: "2026-01-01T00:00:00Z".into(),
        })
    }

    #[test]
    fn credential_states_have_words() {
        assert_eq!(key_state_word(KeyState::NotNeeded), "no auth");
        assert_eq!(key_state_word(KeyState::Saved), "key");
        assert_eq!(key_state_word(KeyState::Disabled), "key not for chat");
        assert_eq!(key_state_word(KeyState::Missing), "key missing");
    }

    #[test]
    fn the_chatgpt_row_shows_each_status() {
        let detail = |a: Option<ChatgptLabel>| {
            let rows = login_items(&KeyFacts { chatgpt: a, ..Default::default() }, Vec::new());
            rows[0].detail.clone()
        };
        assert_eq!(detail(None), "not signed in");
        assert_eq!(detail(account(false, false)), "not signed in");
        assert_eq!(detail(account(true, true)), "signed in as me@example.com · chat on your plan");
        assert_eq!(detail(account(true, false)), "signed in · plan usage not enabled");
        let rows = login_items(&KeyFacts::default(), Vec::new());
        assert_eq!((rows[0].label.as_str(), &rows[0].target), ("Continue with ChatGPT", &LoginTarget::ChatGpt));
    }

    #[test]
    fn key_rows_show_each_status() {
        let mut rows = vec![
            key_row("anthropic", "Anthropic", TargetKind::Provider, "ANTHROPIC_API_KEY", true, false),
            key_row("openai", "OpenAI", TargetKind::Provider, "OPENAI_API_KEY", false, true),
            key_row("baseten", "Baseten", TargetKind::Provider, "BASETEN_API_KEY", false, false),
            key_row("parallel", "Parallel", TargetKind::Search, "PARALLEL_API_KEY", false, false),
            key_row("exa", "Exa", TargetKind::Search, "EXA_API_KEY", true, false),
        ];
        let items = login_items(&KeyFacts { rows: rows.clone(), ..Default::default() }, Vec::new());
        let details: Vec<&str> = items[1..6].iter().map(|i| i.detail.as_str()).collect();
        assert_eq!(details, ["key saved · not for chat", "$OPENAI_API_KEY is set", "not set", "not set", "key saved"]);
        assert_eq!(items[3].target, LoginTarget::ApiKey("baseten".into()));
        assert_eq!(items[5].target, LoginTarget::ApiKey("exa".into()));
        assert_eq!(items[4].label, "API key: Parallel (web search)");
        rows[0].routes_chat = true;
        let items = login_items(&KeyFacts { rows, ..Default::default() }, Vec::new());
        assert_eq!(items[1].detail, "key saved · chat");
    }

    #[test]
    fn the_rows_come_in_the_order_the_picker_shows() {
        let facts = KeyFacts {
            rows: vec![key_row("anthropic", "Anthropic", TargetKind::Provider, "ANTHROPIC_API_KEY", false, false)],
            customs: vec![
                CustomRow { id: "lab".into(), label: "Lab".into(), keyless: true, state: KeyState::NotNeeded },
                CustomRow { id: "modal".into(), label: "Modal".into(), keyless: false, state: KeyState::Missing },
            ],
            ..Default::default()
        };
        let gateway = vec![
            LoginRow { id: Some("anthropic".into()), label: "Claude Pro/Max (omp)".into() },
            LoginRow { id: None, label: "Another provider (omp)".into() },
        ];
        let got: Vec<(String, String, LoginTarget)> =
            login_items(&facts, gateway).into_iter().map(|i| (i.label, i.detail, i.target)).collect();
        let row = |l: &str, d: &str, t| (l.to_string(), d.to_string(), t);
        assert_eq!(
            got,
            [
                row("Continue with ChatGPT", "not signed in", LoginTarget::ChatGpt),
                row(
                    "Claude Pro/Max (omp)",
                    "signs in here, through the gateway",
                    LoginTarget::Gateway(Some("anthropic".into()))
                ),
                row("Another provider (omp)", "signs in here, through the gateway", LoginTarget::Gateway(None)),
                row("API key: Anthropic", "not set", LoginTarget::ApiKey("anthropic".into())),
                row("Custom endpoint: Lab", "no auth", LoginTarget::ApiKey("lab".into())),
                row(
                    "Edit custom endpoint: Lab",
                    "address, key, models, reasoning",
                    LoginTarget::CustomProvider(Some("lab".into()))
                ),
                row("API key: Modal (custom)", "key missing", LoginTarget::ApiKey("modal".into())),
                row(
                    "Edit custom endpoint: Modal",
                    "address, key, models, reasoning",
                    LoginTarget::CustomProvider(Some("modal".into()))
                ),
                row("Claude Code", "local Claude Code CLI runtime", LoginTarget::ClaudeCode),
                row("Antigravity", "local Antigravity ACP runtime", LoginTarget::Antigravity),
                row("Codex", "local Codex app-server runtime", LoginTarget::Codex),
                row("Set up an app or gateway…", "installation and sign-in options", LoginTarget::Setup),
                row("+ Add a custom endpoint…", "guided: address, key, models", LoginTarget::CustomProvider(None)),
            ]
        );
    }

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
