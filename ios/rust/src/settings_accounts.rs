//! Settings: accounts, over the host channel (`HostChannel`). The host decides every outcome; this wraps its calls
//! in typed records. A key travels only in the arguments of a request: nothing here returns one, and no error or
//! `Debug` output carries one.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

use mu_base::auth::Check;
use mu_base::chatgpt::{AUTH_BASE, PROVIDER_ID};
use mu_base::custom::{self, CustomRow as Listed, DEFAULT_CONTEXT, DEFAULT_OUTPUT, Rates, Reasoning};
use mu_common::secret::Secret;
use mu_front::host::chatgpt as gpt;
use mu_front::host::credential::KeyChoice;
use mu_front::host::custom as hc;
use mu_front::host::endpoint::{EndpointDef, KeyStatus, ModelDef};
use mu_front::host::gateway_login as gateway;
use mu_front::host::keys as hk;
use mu_front::host::models::REFRESH_SOURCE;
use mu_front::open::openable;
use zeroize::{Zeroize, Zeroizing};

use crate::settings::HostChannel;
use crate::{MobileError, failed};

/// The host calls this screen group makes; `settings::check_call` refuses any other name.
pub(crate) const CALLS: &[&str] = &[
    hk::KEY_ROWS,
    hk::KEY_TARGET,
    hk::CHECK_KEY,
    hk::SAVE_KEY,
    hk::SET_CHAT,
    hk::REMOVE_KEY,
    hk::LOGOUT_LIST,
    hc::CUSTOM_OPEN,
    hc::CUSTOM_GET,
    hc::CUSTOM_ENV,
    hc::CUSTOM_FETCH,
    hc::CUSTOM_SAVE,
    gpt::CHATGPT_STATUS,
    gpt::CHATGPT_START,
    gpt::CHATGPT_PASTE,
    gpt::CHATGPT_CANCEL,
    gpt::CHATGPT_SAVE,
    gpt::CHATGPT_SIGN_OUT,
    gpt::CHATGPT_FORGET,
    gpt::CHATGPT_REVOKE,
    gateway::GATEWAY_LOGINS,
    gateway::GATEWAY_LOGIN,
    gateway::GATEWAY_LOGIN_INPUT,
    gateway::GATEWAY_LOGIN_CANCEL,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum AccountKind {
    /// A chat provider.
    Provider,
    /// A search-only service.
    Search,
    Custom,
}

impl From<hk::TargetKind> for AccountKind {
    fn from(kind: hk::TargetKind) -> Self {
        match kind {
            hk::TargetKind::Provider => Self::Provider,
            hk::TargetKind::Search => Self::Search,
            hk::TargetKind::Custom => Self::Custom,
        }
    }
}

/// One key row of `/login`; `detail` is the host's own wording of its state.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct AccountRow {
    pub id: String,
    pub label: String,
    pub kind: AccountKind,
    pub detail: String,
    pub env_hint: String,
    pub stored: bool,
    pub env_set: bool,
    pub routes_chat: bool,
    pub keyless: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ChatgptFacts {
    pub signed_in: bool,
    pub plan_usage: bool,
    pub label: String,
    /// The `/login` row's wording ("not signed in", "signed in as … · chat on your plan").
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct AccountsFacts {
    pub rows: Vec<AccountRow>,
    pub chatgpt: ChatgptFacts,
    /// `providers.toml` did not read: the custom endpoints are missing.
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct KeyTargetFacts {
    pub id: String,
    pub label: String,
    pub kind: AccountKind,
    pub env_hint: String,
    pub key_url: String,
    pub keyless: bool,
    /// The key can serve chat or only other uses, so the user must say which.
    pub asks_chat: bool,
    pub env_set: bool,
    pub stored_chat: Option<bool>,
    pub providers_path: String,
    /// What a saved chat provider's key means, worded by the host.
    pub saved_chat: String,
    pub saved_gateway: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum KeyChoiceKind {
    /// A key as typed.
    Literal,
    /// The name of an environment variable the host reads.
    Env,
    /// A command the host runs for the key.
    Command,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum CheckOutcome {
    Valid,
    Rejected,
    Unreachable,
    /// The service has no free way to test a key.
    Unchecked,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct KeyCheck {
    pub outcome: CheckOutcome,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct SavedKey {
    /// What the save means for routing and billing, in the host's words.
    pub notice: String,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct RemovedKey {
    pub removed: bool,
    pub notice: String,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct LogoutRowFacts {
    pub id: String,
    pub label: String,
    /// The ChatGPT sign-in, which signs out instead of removing a key.
    pub chatgpt: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct LogoutFacts {
    pub rows: Vec<LogoutRowFacts>,
    pub error: Option<String>,
}

/// A secret argument that is zeroized when it goes out of scope.
fn choice(kind: KeyChoiceKind, text: Zeroizing<String>) -> Result<KeyChoice, MobileError> {
    match kind {
        KeyChoiceKind::Literal => {
            if text.trim().is_empty() {
                return Err(failed("the key is empty"));
            }
            if text.contains('\n') {
                return Err(failed("a key is one line"));
            }
            Ok(KeyChoice::literal(&text))
        }
        KeyChoiceKind::Env => KeyChoice::env(&text).map_err(failed),
        KeyChoiceKind::Command => KeyChoice::command(&text).map_err(failed),
    }
}

fn account_facts(facts: hk::KeyFacts) -> AccountsFacts {
    let items = hk::login_items(&facts, Vec::new());
    let detail = |target: hk::LoginTarget| {
        items.iter().find(|i| i.target == target).map(|i| i.detail.clone()).unwrap_or_default()
    };
    let mut rows: Vec<AccountRow> = facts
        .rows
        .iter()
        .map(|r| AccountRow {
            id: r.id.clone(),
            label: r.label.clone(),
            kind: r.kind.into(),
            detail: detail(hk::LoginTarget::ApiKey(r.id.clone())),
            env_hint: r.env_hint.clone(),
            stored: r.stored,
            env_set: r.env_set,
            routes_chat: r.routes_chat,
            keyless: false,
        })
        .collect();
    rows.extend(facts.customs.iter().map(|c| {
        use mu_base::custom::KeyState;
        AccountRow {
            id: c.id.clone(),
            label: c.label.clone(),
            kind: AccountKind::Custom,
            detail: detail(hk::LoginTarget::ApiKey(c.id.clone())),
            env_hint: String::new(),
            stored: matches!(c.state, KeyState::Saved | KeyState::Disabled),
            env_set: false,
            routes_chat: c.state == KeyState::Saved,
            keyless: c.keyless,
        }
    }));
    let chatgpt = facts.chatgpt.as_ref().map_or(
        ChatgptFacts { signed_in: false, plan_usage: false, label: String::new(), detail: String::new() },
        |a| ChatgptFacts {
            signed_in: a.signed_in,
            plan_usage: a.plan_usage,
            label: a.label.clone(),
            detail: String::new(),
        },
    );
    AccountsFacts {
        rows,
        chatgpt: ChatgptFacts { detail: detail(hk::LoginTarget::ChatGpt), ..chatgpt },
        error: facts.error,
    }
}

fn target_facts(info: hk::KeyInfo) -> KeyTargetFacts {
    let saved = info.saved.unwrap_or(hk::SavedNotice { chat: String::new(), gateway: String::new() });
    KeyTargetFacts {
        id: info.id,
        label: info.label,
        kind: info.kind.into(),
        env_hint: info.env_hint,
        key_url: info.key_url,
        keyless: info.keyless,
        asks_chat: info.asks_chat,
        env_set: info.env_set,
        stored_chat: info.stored_chat,
        providers_path: info.providers_path.display().to_string(),
        saved_chat: saved.chat,
        saved_gateway: saved.gateway,
    }
}

fn without_secret(text: String, secret: &str) -> String {
    if secret.is_empty() { text } else { text.replace(secret, "[redacted]") }
}

fn hide_input(error: MobileError, secret: &str) -> MobileError {
    let MobileError::Failed { message } = error;
    failed(without_secret(message, secret))
}

fn key_secret(choice: &KeyChoice) -> &str {
    match choice {
        KeyChoice::Literal(key) => key.expose(),
        KeyChoice::Command(command) => command,
        _ => "",
    }
}

impl HostChannel {
    fn key_info(&self, id: &str) -> Result<hk::KeyInfo, MobileError> {
        let found: Option<hk::KeyInfo> = self.typed(hk::KEY_TARGET, &id)?;
        found.ok_or_else(|| failed(format!("no API key support for `{id}`")))
    }
}

#[uniffi::export]
impl HostChannel {
    /// The key rows `/login` shows: providers, search services, custom endpoints and the ChatGPT sign-in.
    pub fn account_rows(&self) -> Result<AccountsFacts, MobileError> {
        Ok(account_facts(self.typed(hk::KEY_ROWS, &())?))
    }

    /// What the host knows of the key target `id`; `None` when it is none.
    pub fn key_target(&self, id: String) -> Result<Option<KeyTargetFacts>, MobileError> {
        let found: Option<hk::KeyInfo> = self.typed(hk::KEY_TARGET, &id)?;
        Ok(found.map(target_facts))
    }

    /// Asks the provider whether the key works. Nothing is saved.
    pub fn check_key(&self, id: String, kind: KeyChoiceKind, text: String) -> Result<KeyCheck, MobileError> {
        let choice = choice(kind, Zeroizing::new(text))?;
        let secret = key_secret(&choice);
        let outcome: Check = self.typed(hk::CHECK_KEY, &(id, &choice)).map_err(|e| hide_input(e, secret))?;
        Ok(match outcome {
            Check::Valid => KeyCheck { outcome: CheckOutcome::Valid, message: String::new() },
            Check::Rejected(m) => KeyCheck { outcome: CheckOutcome::Rejected, message: without_secret(m, secret) },
            Check::Unreachable(m) => {
                KeyCheck { outcome: CheckOutcome::Unreachable, message: without_secret(m, secret) }
            }
            Check::Unchecked => KeyCheck { outcome: CheckOutcome::Unchecked, message: String::new() },
        })
    }

    /// Stores the key. `chat` is the user's answer to "do chat models use this key" and is required when the target
    /// asks it (`asks_chat`); the routing every other target gets is the host flow's.
    pub fn save_key(
        &self,
        id: String,
        kind: KeyChoiceKind,
        text: String,
        chat: Option<bool>,
    ) -> Result<SavedKey, MobileError> {
        let choice = choice(kind, Zeroizing::new(text))?;
        let target = self.key_info(&id)?;
        if target.keyless {
            return Err(failed(format!(
                "{} takes no key, so there is none to save; its definition is in {}",
                target.label,
                target.providers_path.display()
            )));
        }
        if target.asks_chat && chat.is_none() {
            return Err(failed(format!("say whether chat models use this {} key", target.label)));
        }
        let routes = match target.kind {
            hk::TargetKind::Search => None,
            hk::TargetKind::Custom => Some(true),
            hk::TargetKind::Provider if !target.asks_chat => Some(true),
            hk::TargetKind::Provider => Some(chat.unwrap_or(false)),
        };
        let () = self.typed(hk::SAVE_KEY, &(&id, &choice, routes)).map_err(|e| hide_input(e, key_secret(&choice)))?;
        let notice = match (target.kind, &target.saved) {
            (hk::TargetKind::Provider, Some(s)) => {
                let text = if routes == Some(true) { &s.chat } else { &s.gateway };
                text.clone()
            }
            (hk::TargetKind::Custom, _) => {
                format!("saved the {} key; {}/* models use it.", target.label, target.id)
            }
            _ => format!("saved the {} key", target.label),
        };
        Ok(SavedKey { notice })
    }

    /// Whether chat models use the key already stored for `id`; false when none was found.
    pub fn set_chat(&self, id: String, chat: bool) -> Result<bool, MobileError> {
        self.typed(hk::SET_CHAT, &(id, chat))
    }

    /// The stored keys `/logout` can remove, and the ChatGPT sign-in when signed in.
    pub fn logout_list(&self) -> Result<LogoutFacts, MobileError> {
        let list: hk::LogoutList = self.typed(hk::LOGOUT_LIST, &())?;
        Ok(LogoutFacts {
            rows: list
                .rows
                .into_iter()
                .map(|r| {
                    let chatgpt = r.id == PROVIDER_ID;
                    LogoutRowFacts {
                        label: if chatgpt { "ChatGPT sign-in".into() } else { r.label },
                        id: r.id,
                        chatgpt,
                    }
                })
                .collect(),
            error: list.error,
        })
    }

    /// Removes the stored key for `id`, with the consequence the host flow tells.
    pub fn remove_key(&self, id: String) -> Result<RemovedKey, MobileError> {
        let target = self.key_info(&id)?;
        if target.keyless {
            return Err(failed(format!(
                "{} takes no key, so there is none to remove; remove its definition with `mu providers rm {}`",
                target.label, target.id
            )));
        }
        let was_chat = target.kind == hk::TargetKind::Provider && target.stored_chat == Some(true);
        let removed: bool = self.typed(hk::REMOVE_KEY, &id)?;
        let notice = match (removed, target.kind) {
            (false, _) => format!("no {} key is stored", target.label),
            (true, hk::TargetKind::Custom) => {
                format!("removed the {} key; {}/* models now need a key", target.label, target.id)
            }
            (true, _) if was_chat => {
                format!("removed the {} key; {}/* models now require a configured gateway", target.label, target.id)
            }
            (true, _) => format!("removed the {} key", target.label),
        };
        Ok(RemovedKey { removed, notice })
    }

    pub fn gateway_logins(&self) -> Result<Vec<GatewayLoginRow>, MobileError> {
        let rows: Vec<gateway::LoginRow> = self.typed(gateway::GATEWAY_LOGINS, &())?;
        Ok(rows.into_iter().map(|r| GatewayLoginRow { provider: r.id, label: r.label }).collect())
    }

    /// Starts the plugin's sign-in on this channel. `None` lets the plugin ask which provider to use.
    pub fn gateway_login_start(&self, provider: Option<String>) -> Result<(), MobileError> {
        self.typed(gateway::GATEWAY_LOGIN, &provider)
    }

    /// Reads steps in order from the same channel that started the sign-in.
    pub fn gateway_login_poll(&self, millis: u32) -> Result<Vec<GatewayLoginStep>, MobileError> {
        self.wait_pushed(millis)?
            .into_iter()
            .filter(|p| p.name == gateway::GATEWAY_STEP)
            .map(|p| {
                let step = serde_json::from_str(&p.data_json).map_err(|_| failed("unexpected gateway sign-in step"))?;
                Ok(match step {
                    gateway::GatewayStep::Url(url) => GatewayLoginStep::Url { link: gateway_link(url) },
                    gateway::GatewayStep::Prompt { label, secret } => GatewayLoginStep::Prompt { label, secret },
                    gateway::GatewayStep::Notice(text) => GatewayLoginStep::Notice { text },
                    gateway::GatewayStep::Done(outcome) => GatewayLoginStep::Done { error: outcome.err() },
                })
            })
            .collect()
    }

    pub fn gateway_login_input(&self, text: String) -> Result<(), MobileError> {
        let input = gateway::Input { text: Secret::new(text) };
        if input.text.expose().chars().any(char::is_control) {
            return Err(failed("the answer must be one line of text"));
        }
        self.typed(gateway::GATEWAY_LOGIN_INPUT, &input).map_err(|e| hide_input(e, input.text.expose()))
    }

    pub fn gateway_login_cancel(&self) -> Result<(), MobileError> {
        self.typed(gateway::GATEWAY_LOGIN_CANCEL, &())
    }

    pub fn gateway_login_refresh_models(&self) -> Result<Option<String>, MobileError> {
        self.typed(REFRESH_SOURCE, &"gateway")
    }

    pub fn chatgpt_status(&self) -> Result<Option<bool>, MobileError> {
        self.typed(gpt::CHATGPT_STATUS, &())
    }

    /// Starts the browser sign-in on the host; the id names it in every later call.
    pub fn chatgpt_start(&self) -> Result<u64, MobileError> {
        let flow: gpt::Flow = self.typed(gpt::CHATGPT_START, &())?;
        Ok(flow.flow)
    }

    /// Waits up to `millis` for what sign-in `flow` pushed: its link, its notices, its end.
    pub fn chatgpt_poll(&self, flow: u64, millis: u32) -> Result<ChatgptProgress, MobileError> {
        let mut progress = ChatgptProgress { link: None, notices: Vec::new(), done: None };
        for pushed in self.wait_pushed(millis)? {
            match pushed.name.as_str() {
                gpt::URL => {
                    if let Ok(u) = serde_json::from_str::<gpt::Url>(&pushed.data_json)
                        && u.flow == flow
                    {
                        progress.link = Some(link(u.url));
                    }
                }
                gpt::NOTICE => {
                    if let Ok(n) = serde_json::from_str::<gpt::Notice>(&pushed.data_json)
                        && n.flow == flow
                    {
                        progress.notices.push(n.text);
                    }
                }
                gpt::DONE => {
                    if let Ok(d) = serde_json::from_str::<gpt::Done>(&pushed.data_json)
                        && d.flow == flow
                    {
                        progress.done = Some(ChatgptEnd { error: d.error });
                    }
                }
                _ => {}
            }
        }
        Ok(progress)
    }

    /// The redirect URL typed by the user, for a browser that cannot reach the host. It is a credential: sent, never
    /// kept or shown again.
    pub fn chatgpt_paste(&self, flow: u64, text: String) -> Result<(), MobileError> {
        let mut paste = gpt::Paste { flow, text };
        let answer = self.typed(gpt::CHATGPT_PASTE, &paste).map_err(|e| hide_input(e, &paste.text));
        paste.text.zeroize();
        answer
    }

    pub fn chatgpt_cancel(&self, flow: u64) -> Result<(), MobileError> {
        self.typed(gpt::CHATGPT_CANCEL, &gpt::Flow { flow })
    }

    /// Saves a finished sign-in, by the same rules as `mu auth login`.
    pub fn chatgpt_save(&self, flow: u64) -> Result<ChatgptSaved, MobileError> {
        let saved: gpt::Saved = self.typed(gpt::CHATGPT_SAVE, &gpt::Flow { flow })?;
        let notice = if saved.plan_usage {
            format!("signed in as {}; {PROVIDER_ID}/* models run on your plan", saved.label)
        } else {
            format!("signed in as {}; plan usage is not enabled for this account", saved.label)
        };
        Ok(ChatgptSaved { label: saved.label, plan_usage: saved.plan_usage, notice })
    }

    /// Drops the tokens; `None` when not signed in. The host keeps them for `chatgpt_revoke`.
    pub fn chatgpt_sign_out(&self) -> Result<Option<ChatgptGone>, MobileError> {
        let gone: Option<gpt::Gone> = self.typed(gpt::CHATGPT_SIGN_OUT, &())?;
        Ok(gone.map(|g| ChatgptGone {
            notice: format!(
                "signed out of ChatGPT ({}); {PROVIDER_ID}/* models stop running until you sign in again",
                g.label
            ),
            label: g.label,
            revoke: g.revoke,
        }))
    }

    /// Forgets the registration, so the next sign-in may use another ChatGPT account.
    pub fn chatgpt_forget(&self) -> Result<Option<ChatgptGone>, MobileError> {
        let gone: Option<gpt::Gone> = self.typed(gpt::CHATGPT_FORGET, &())?;
        Ok(gone.map(|g| ChatgptGone {
            notice: format!(
                "forgot the ChatGPT registration ({}); the next sign-in may use another ChatGPT account. The old app stays listed under your ChatGPT settings, apps, until you disconnect it there",
                g.label
            ),
            label: g.label,
            revoke: g.revoke,
        }))
    }

    /// Revokes a dropped sign-in's refresh token at the issuer.
    pub fn chatgpt_revoke(&self, revoke: u64) -> Result<(), MobileError> {
        self.typed(gpt::CHATGPT_REVOKE, &gpt::Revoke { revoke })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct GatewayLoginRow {
    pub provider: Option<String>,
    pub label: String,
}

#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct GatewayLoginLink {
    pub url: String,
    pub authority: String,
}

impl std::fmt::Debug for GatewayLoginLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GatewayLoginLink").field("authority", &self.authority).finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum GatewayLoginStep {
    Url { link: Option<GatewayLoginLink> },
    Prompt { label: String, secret: bool },
    Notice { text: String },
    Done { error: Option<String> },
}

fn gateway_link(url: String) -> Option<GatewayLoginLink> {
    let authority = url.strip_prefix("https://")?.split(['/', '?', '#']).next()?;
    if !openable(&url, None)
        || authority.is_empty()
        || !authority.bytes().all(|b| b.is_ascii_alphanumeric() || b".-_:[]".contains(&b))
    {
        return None;
    }
    Some(GatewayLoginLink { authority: authority.to_owned(), url })
}

/// The sign-in link as the app may use it: opened only when it is on the ChatGPT sign-in host.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct ChatgptLink {
    pub url: String,
    /// The host the link goes to, to show before it opens.
    pub host: String,
    pub openable: bool,
}

impl std::fmt::Debug for ChatgptLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChatgptLink").field("host", &self.host).field("openable", &self.openable).finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ChatgptEnd {
    /// Why the sign-in did not finish; none when it did and waits for `chatgpt_save`.
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ChatgptProgress {
    pub link: Option<ChatgptLink>,
    pub notices: Vec<String>,
    pub done: Option<ChatgptEnd>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ChatgptSaved {
    pub label: String,
    pub plan_usage: bool,
    pub notice: String,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ChatgptGone {
    pub label: String,
    pub notice: String,
    /// Names the dropped tokens for `chatgpt_revoke`.
    pub revoke: Option<u64>,
}

fn link(url: String) -> ChatgptLink {
    let sign_in_host = AUTH_BASE.strip_prefix("https://");
    let host = url
        .strip_prefix("https://")
        .map(|rest| rest.split(['/', '?', '#']).next().unwrap_or_default().to_owned())
        .unwrap_or_default();
    ChatgptLink { openable: openable(&url, sign_in_host), host, url }
}

// Custom endpoints.

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum CustomKeyKind {
    Literal,
    Env,
    Command,
    /// The endpoint takes no key at all.
    Keyless,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ListingState {
    /// Not read for the current URL and key.
    Unread,
    Read,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ListedModel {
    pub id: String,
    pub context: Option<u32>,
    pub output: Option<u32>,
    /// The endpoint's definition already has this model.
    pub configured: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ConfiguredModel {
    pub id: String,
    pub context: Option<u32>,
    pub output: Option<u32>,
    /// `none`, `effort` or `template`; edited on the host.
    pub reasoning: String,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct CustomModelRates {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
}

#[derive(Clone, PartialEq, uniffi::Record)]
pub struct CustomModelOptions {
    pub reasoning: String,
    pub efforts: Vec<String>,
    pub thinking_on: String,
    pub thinking_off: String,
    pub rates: Option<CustomModelRates>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct CustomView {
    pub id: String,
    pub label: String,
    pub base_url: String,
    /// How the endpoint takes its key, never the key itself; empty when not chosen.
    pub key_source: String,
    pub keyless: bool,
    pub discover: bool,
    pub editing: bool,
    pub models: Vec<ConfiguredModel>,
    pub listing: ListingState,
    pub listing_message: String,
    pub listed: Vec<ListedModel>,
    pub providers_path: String,
    pub auth_path: String,
    /// Why Save cannot write yet; none when it can.
    pub missing: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum CustomCheckKind {
    Listed,
    /// The credential could not be resolved: the key choice was dropped.
    Credential,
    /// The endpoint refused the key: the key choice was dropped.
    Rejected,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct CustomCheck {
    pub kind: CustomCheckKind,
    pub message: String,
    pub listed: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct CustomSaved {
    pub saved: bool,
    /// The definition is saved though the key is not.
    pub written: bool,
    pub message: String,
}

enum Auth {
    /// `Stored` keeps what the host holds.
    Bearer {
        choice: KeyChoice,
        source: String,
    },
    Keyless,
}

enum Listing {
    Unread,
    Read(Vec<Listed>),
    Failed(String),
}

struct Draft {
    dests: hc::Destinations,
    taken: Vec<String>,
    id: String,
    label: String,
    base_url: String,
    auth: Option<Auth>,
    auth_changed: bool,
    discover: bool,
    editing: bool,
    listing: Listing,
    models: BTreeMap<String, ModelDef>,
}

/// A custom endpoint being added or edited. It lives on the device until `custom_save` writes it on the host; a typed
/// key stays in this draft, zeroized when it is dropped.
#[derive(uniffi::Object)]
pub struct CustomEndpoint {
    draft: Mutex<Draft>,
}

impl CustomEndpoint {
    fn draft(&self) -> MutexGuard<'_, Draft> {
        self.draft.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl Draft {
    fn missing(&self) -> Option<String> {
        if self.id.is_empty() {
            return Some("give the endpoint an id first".into());
        }
        if self.base_url.is_empty() {
            return Some("give the endpoint its base URL first".into());
        }
        if self.auth.is_none() {
            return Some("choose how the endpoint takes its key first".into());
        }
        None
    }

    fn set_auth(&mut self, auth: Auth) {
        self.auth = Some(auth);
        self.auth_changed = true;
        self.listing = Listing::Unread;
    }

    fn model_limits(&self, id: &str) -> (ModelDef, u32, u32) {
        let listed = match &self.listing {
            Listing::Read(rows) => rows.iter().find(|r| r.id == id),
            _ => None,
        };
        let configured = self.models.get(id).cloned();
        let ctx = configured
            .as_ref()
            .and_then(|m| m.context_window)
            .or(listed.and_then(|r| r.context_length))
            .unwrap_or(DEFAULT_CONTEXT);
        let out = configured
            .as_ref()
            .and_then(|m| m.max_tokens)
            .or(listed.and_then(|r| r.max_completion_tokens))
            .unwrap_or(DEFAULT_OUTPUT.min(ctx))
            .min(ctx);
        (configured.unwrap_or_else(ModelDef::with_effort_defaults), ctx, out)
    }
}

fn token_count(value: u32, what: &str) -> Result<u32, MobileError> {
    if value == 0 { Err(failed(format!("{what} is a positive number of tokens"))) } else { Ok(value) }
}

#[uniffi::export]
impl CustomEndpoint {
    pub fn view(&self) -> CustomView {
        let d = self.draft();
        let (listing, listing_message, listed) = match &d.listing {
            Listing::Unread => (ListingState::Unread, String::new(), Vec::new()),
            Listing::Failed(m) => (ListingState::Failed, m.clone(), Vec::new()),
            Listing::Read(rows) => (
                ListingState::Read,
                String::new(),
                rows.iter()
                    .map(|r| ListedModel {
                        id: r.id.clone(),
                        context: r.context_length,
                        output: r.max_completion_tokens,
                        configured: d.models.contains_key(&r.id),
                    })
                    .collect(),
            ),
        };
        CustomView {
            id: d.id.clone(),
            label: d.label.clone(),
            base_url: d.base_url.clone(),
            key_source: match &d.auth {
                Some(Auth::Bearer { source, .. }) => source.clone(),
                Some(Auth::Keyless) => "no key".into(),
                None => String::new(),
            },
            keyless: matches!(d.auth, Some(Auth::Keyless)),
            discover: d.discover,
            editing: d.editing,
            models: d
                .models
                .iter()
                .map(|(id, m)| ConfiguredModel {
                    id: id.clone(),
                    context: m.context_window,
                    output: m.max_tokens,
                    reasoning: m.reasoning.as_str().into(),
                })
                .collect(),
            listing,
            listing_message,
            listed,
            providers_path: d.dests.providers.clone(),
            auth_path: d.dests.auth.clone(),
            missing: d.missing(),
        }
    }

    /// The id of a new endpoint: the host's rules, and not one already in use.
    pub fn set_id(&self, id: String) -> Result<(), MobileError> {
        let mut d = self.draft();
        if d.editing {
            return Err(failed("an existing endpoint keeps its id"));
        }
        custom::check_id(&id).map_err(|e| failed(format!("{e:#}")))?;
        if d.taken.contains(&id) {
            return Err(failed(format!(
                "`{id}` is already in use by a custom endpoint or a stored key; pick another id"
            )));
        }
        d.id = id;
        Ok(())
    }

    pub fn set_label(&self, label: String) {
        self.draft().label = label;
    }

    pub fn set_discover(&self, on: bool) {
        self.draft().discover = on;
    }

    /// The endpoint's base URL, checked by the host's rules; a listing read for another URL is dropped.
    pub fn set_base_url(&self, url: String) -> Result<(), MobileError> {
        let checked = custom::check_base_url(&url).map_err(|e| failed(format!("{e:#}")))?;
        let mut d = self.draft();
        d.base_url = checked;
        d.listing = Listing::Unread;
        Ok(())
    }

    /// How the endpoint takes its key. A literal is held until saved and is never shown again.
    pub fn set_key(&self, kind: CustomKeyKind, text: String) -> Result<(), MobileError> {
        let text = Zeroizing::new(text);
        let (choice, source) = match kind {
            CustomKeyKind::Keyless => {
                self.draft().set_auth(Auth::Keyless);
                return Ok(());
            }
            CustomKeyKind::Literal => (choice(KeyChoiceKind::Literal, text)?, "pasted key (not shown)".to_owned()),
            CustomKeyKind::Env => {
                let name = text.trim_start_matches('$').to_owned();
                let c = KeyChoice::env(&name).map_err(|_| {
                    failed("name the variable that holds the key, e.g. MODAL_API_KEY (letters, digits and `_`)")
                })?;
                (c, format!("${name}"))
            }
            CustomKeyKind::Command => {
                let c = KeyChoice::command(&text).map_err(failed)?;
                (c, custom::cmd_label(text.trim().trim_start_matches('!')))
            }
        };
        self.draft().set_auth(Auth::Bearer { choice, source });
        Ok(())
    }

    /// Adds or updates a model with the limits it has, else the listing's, else the defaults (the effort ladder starts
    /// the reasoning of a new one). `None` keeps a limit as it is.
    pub fn save_model(&self, id: String, context: Option<u32>, output: Option<u32>) -> Result<(), MobileError> {
        let id = id.trim().to_owned();
        if id.is_empty() {
            return Err(failed("a model id is needed: the one the endpoint names, e.g. org/model"));
        }
        let mut d = self.draft();
        let (mut model, ctx, out) = d.model_limits(&id);
        let ctx = token_count(context.unwrap_or(ctx), "the context window")?;
        let out = token_count(output.unwrap_or(out.min(ctx)), "the output limit")?;
        if out > ctx {
            return Err(failed(format!("the output limit ({out}) must not exceed the context window ({ctx})")));
        }
        model.context_window = Some(ctx);
        model.max_tokens = Some(out);
        model.validate().map_err(failed)?;
        d.models.insert(id, model);
        Ok(())
    }

    pub fn model_options(&self, id: String) -> Result<CustomModelOptions, MobileError> {
        let d = self.draft();
        let model = d.models.get(&id).ok_or_else(|| failed("the model is not configured"))?;
        Ok(CustomModelOptions {
            reasoning: model.reasoning.as_str().into(),
            efforts: model.efforts.clone(),
            thinking_on: custom::switches_text(&model.extra_body_on),
            thinking_off: custom::switches_text(&model.extra_body_off),
            rates: model.cost.map(|rates| CustomModelRates {
                input: rates.input,
                output: rates.output,
                cache_read: rates.cache_read,
                cache_write: rates.cache_write,
            }),
        })
    }

    pub fn set_model_options(&self, id: String, options: CustomModelOptions) -> Result<(), MobileError> {
        let mut d = self.draft();
        let mut model = d.models.get(&id).cloned().ok_or_else(|| failed("the model is not configured"))?;
        model.reasoning = Reasoning::parse(&options.reasoning).ok_or_else(|| failed("unknown reasoning mode"))?;
        model.cost = options.rates.map(|rates| Rates {
            input: rates.input,
            output: rates.output,
            cache_read: rates.cache_read,
            cache_write: rates.cache_write,
        });
        model.efforts = if model.reasoning == Reasoning::Effort { options.efforts } else { Vec::new() };
        if model.reasoning == Reasoning::None {
            model.extra_body_on.clear();
            model.extra_body_off.clear();
        } else {
            model.extra_body_on = custom::parse_switches(&options.thinking_on).map_err(failed)?;
            model.extra_body_off = custom::parse_switches(&options.thinking_off).map_err(failed)?;
        }
        model.validate().map_err(failed)?;
        d.models.insert(id, model);
        Ok(())
    }

    pub fn remove_model(&self, id: String) {
        self.draft().models.remove(&id);
    }
}

fn definition(d: &Draft) -> EndpointDef {
    EndpointDef {
        label: d.label.trim().to_owned(),
        base_url: d.base_url.clone(),
        keyless: matches!(d.auth, Some(Auth::Keyless)),
        discover: d.discover,
        models: d.models.clone(),
    }
}

#[uniffi::export]
impl HostChannel {
    /// A new endpoint: the ids that are taken and the files a save writes.
    pub fn custom_new(&self) -> Result<Arc<CustomEndpoint>, MobileError> {
        let open: hc::Open = self.typed(hc::CUSTOM_OPEN, &())?;
        let draft = Draft {
            dests: open.dests,
            taken: open.names.into_iter().chain(open.keys).collect(),
            id: String::new(),
            label: String::new(),
            base_url: String::new(),
            auth: None,
            auth_changed: false,
            discover: true,
            editing: false,
            listing: Listing::Unread,
            models: BTreeMap::new(),
        };
        Ok(Arc::new(CustomEndpoint { draft: Mutex::new(draft) }))
    }

    /// An existing endpoint as the host holds it; a key it has is kept unless one is chosen again.
    pub fn custom_edit(&self, id: String) -> Result<Arc<CustomEndpoint>, MobileError> {
        let edit: hc::Edit = self.typed(hc::CUSTOM_GET, &id)?;
        let Some(def) = edit.def else {
            return Err(failed(format!(
                "no custom endpoint `{id}` in {}; add a new one instead",
                edit.dests.providers
            )));
        };
        let kept = |source: String| Some(Auth::Bearer { choice: KeyChoice::Stored, source });
        let auth = match (def.keyless, edit.status) {
            (true, _) => Some(Auth::Keyless),
            (false, KeyStatus::None) => None,
            (false, KeyStatus::Stored) => kept("the stored key (not shown)".into()),
            (false, KeyStatus::Env(name)) => kept(format!("${name}")),
            (false, KeyStatus::Command { label }) => kept(label),
        };
        let draft = Draft {
            dests: edit.dests,
            taken: Vec::new(),
            id,
            label: def.label,
            base_url: def.base_url,
            auth,
            auth_changed: false,
            discover: def.discover,
            editing: true,
            listing: Listing::Unread,
            models: def.models,
        };
        Ok(Arc::new(CustomEndpoint { draft: Mutex::new(draft) }))
    }

    /// Whether the environment variable is set on the host to something other than blanks.
    pub fn custom_env_set(&self, name: String) -> Result<bool, MobileError> {
        self.typed(hc::CUSTOM_ENV, &name)
    }

    /// Reads the endpoint's `/models` with the draft's key. A key the host cannot resolve or the endpoint refuses is
    /// dropped from the draft, as the panel does, so another is chosen.
    pub fn custom_check(&self, endpoint: Arc<CustomEndpoint>) -> Result<CustomCheck, MobileError> {
        let probe = {
            let d = endpoint.draft();
            let base_url = custom::check_base_url(&d.base_url).map_err(|e| failed(format!("{e:#}")))?;
            if d.id.is_empty() {
                return Err(failed("give the endpoint an id first"));
            }
            let credential = match d.auth.as_ref() {
                Some(Auth::Bearer { choice, .. }) => Some(choice.clone()),
                Some(Auth::Keyless) => None,
                None => return Err(failed("choose how the endpoint takes its key first")),
            };
            hc::Probe { id: d.id.clone(), base_url, credential }
        };
        let secret = probe.credential.as_ref().map_or("", key_secret);
        let fetched: hc::Fetch = self.typed(hc::CUSTOM_FETCH, &probe).map_err(|e| hide_input(e, secret))?;
        let mut d = endpoint.draft();
        Ok(match fetched {
            hc::Fetch::Listed(rows) => {
                let listed = rows.len() as u32;
                d.listing = Listing::Read(rows);
                CustomCheck { kind: CustomCheckKind::Listed, message: String::new(), listed }
            }
            hc::Fetch::Failed(m) => {
                let m = without_secret(m, secret);
                d.listing = Listing::Failed(m.clone());
                CustomCheck { kind: CustomCheckKind::Failed, message: m, listed: 0 }
            }
            hc::Fetch::Credential(m) => {
                d.auth = None;
                d.listing = Listing::Unread;
                CustomCheck { kind: CustomCheckKind::Credential, message: without_secret(m, secret), listed: 0 }
            }
            hc::Fetch::Rejected(m) => {
                d.auth = None;
                d.listing = Listing::Unread;
                CustomCheck { kind: CustomCheckKind::Rejected, message: without_secret(m, secret), listed: 0 }
            }
        })
    }

    /// Writes the definition, then the key. A refusal by the host is an error; a save that wrote the definition and
    /// not the key is `saved: false, written: true`.
    pub fn custom_save(&self, endpoint: Arc<CustomEndpoint>) -> Result<CustomSaved, MobileError> {
        let saved = {
            let d = endpoint.draft();
            if let Some(m) = d.missing() {
                return Err(failed(m));
            }
            hc::Saved {
                id: d.id.clone(),
                provider: definition(&d),
                entry: match &d.auth {
                    Some(Auth::Bearer { choice, .. }) => Some(choice.clone()),
                    _ => None,
                },
                editing: d.editing,
                key_changed: d.auth_changed && !matches!(d.auth, Some(Auth::Keyless)),
                listed: match &d.listing {
                    Listing::Read(rows) => Some(rows.clone()),
                    _ => None,
                },
            }
        };
        let secret = saved.entry.as_ref().map_or("", key_secret);
        let outcome: hc::Outcome = self.typed(hc::CUSTOM_SAVE, &saved).map_err(|e| hide_input(e, secret))?;
        if matches!(outcome, hc::Outcome::Saved | hc::Outcome::Failed { written: true, .. }) {
            let mut d = endpoint.draft();
            if matches!(d.auth, Some(Auth::Bearer { choice: KeyChoice::Literal(_), .. })) {
                d.auth = None;
                d.listing = Listing::Unread;
            }
        }
        Ok(match outcome {
            hc::Outcome::Saved => CustomSaved { saved: true, written: true, message: String::new() },
            hc::Outcome::Failed { message, written } => {
                CustomSaved { saved: false, written, message: without_secret(message, secret) }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MobileClient;

    /// A fake key; it must never come back in any reply, error or `Debug` output.
    const FAKE: &str = "sk-fake-0123456789-abcdef";

    fn open() -> (MobileClient, Arc<HostChannel>) {
        let client = MobileClient::sample_workspace().unwrap();
        let channel = client.open_host_channel("sample".into()).unwrap();
        (client, channel)
    }

    fn row(facts: &AccountsFacts, id: &str) -> AccountRow {
        facts.rows.iter().find(|r| r.id == id).unwrap_or_else(|| panic!("no row {id}")).clone()
    }

    fn pushed_until(channel: &HostChannel, flow: u64, done: impl Fn(&ChatgptProgress) -> bool) -> ChatgptProgress {
        let mut all = ChatgptProgress { link: None, notices: Vec::new(), done: None };
        for _ in 0..20 {
            let step = channel.chatgpt_poll(flow, 500).unwrap();
            all.link = step.link.or(all.link);
            all.notices.extend(step.notices);
            all.done = step.done.or(all.done);
            if done(&all) {
                return all;
            }
        }
        panic!("the sample host never pushed what the sign-in waits for: {all:?}");
    }

    fn gateway_steps(channel: &HostChannel, count: usize) -> Vec<GatewayLoginStep> {
        let mut steps = Vec::new();
        for _ in 0..20 {
            steps.extend(channel.gateway_login_poll(500).unwrap());
            if steps.len() >= count {
                return steps;
            }
        }
        panic!("expected {count} gateway sign-in steps, got {steps:?}");
    }

    #[test]
    fn the_sample_gateway_lists_providers_and_pushes_link_prompts_and_completion() {
        let (_client, channel) = open();
        let rows = channel.gateway_logins().unwrap();
        assert_eq!(
            rows,
            [
                GatewayLoginRow { provider: Some("sample-provider".into()), label: "Sample provider".into() },
                GatewayLoginRow { provider: None, label: "Another sample provider".into() },
            ]
        );
        channel.gateway_login_start(rows[0].provider.clone()).unwrap();
        let steps = gateway_steps(&channel, 3);
        assert!(matches!(&steps[0], GatewayLoginStep::Notice { text } if text == "Open this URL in your browser:"));
        let GatewayLoginStep::Url { link: Some(link) } = &steps[1] else { panic!("expected a link: {steps:?}") };
        assert_eq!(link.authority, "gateway.example");
        assert_eq!(link.url, "https://gateway.example/sign-in?state=sample");
        assert!(!format!("{link:?}").contains("state=sample"));
        assert_eq!(steps[2], GatewayLoginStep::Prompt { label: "Paste the authorization code:".into(), secret: false });

        assert!(channel.gateway_login_input("sample-code\n2".into()).is_err());
        channel.gateway_login_input("sample-code".into()).unwrap();
        assert_eq!(
            gateway_steps(&channel, 1),
            [GatewayLoginStep::Prompt { label: "Enter your API key:".into(), secret: true }]
        );
        channel.gateway_login_input("sample-key".into()).unwrap();
        assert_eq!(gateway_steps(&channel, 1), [GatewayLoginStep::Done { error: None }]);
        assert_eq!(channel.gateway_login_refresh_models().unwrap(), None);
        let error = channel.gateway_login_input("sample-key".into()).unwrap_err().to_string();
        assert!(error.contains("no sign-in is waiting") && !error.contains("sample-key"));
    }

    #[test]
    fn cancelling_the_sample_gateway_picker_finishes_before_the_next_sign_in() {
        let (_client, channel) = open();
        channel.gateway_login_start(None).unwrap();
        assert_eq!(
            gateway_steps(&channel, 2),
            [
                GatewayLoginStep::Notice { text: "1. Sample provider".into() },
                GatewayLoginStep::Prompt { label: "Enter number:".into(), secret: false },
            ]
        );
        channel.gateway_login_cancel().unwrap();
        assert_eq!(
            gateway_steps(&channel, 1),
            [GatewayLoginStep::Done { error: Some("the sign-in was cancelled".into()) }]
        );
        channel.gateway_login_start(None).unwrap();
        assert_eq!(gateway_steps(&channel, 2).len(), 2);
        channel.gateway_login_input("missing-provider".into()).unwrap();
        assert_eq!(
            gateway_steps(&channel, 1),
            [GatewayLoginStep::Done { error: Some("the sample gateway rejected the answer".into()) }]
        );
    }

    #[test]
    fn the_gateway_never_offers_to_open_an_insecure_or_disguised_link() {
        for url in [
            "http://gateway.example/sign-in",
            "https://",
            "https://gateway.example@different.example/sign-in",
            "https://gateway%2eexample/sign-in",
            "https://gateway.example/a b",
        ] {
            assert_eq!(gateway_link(url.into()), None, "{url}");
        }
    }

    #[test]
    fn the_key_list_reads_providers_search_services_endpoints_and_the_sign_in() {
        let (_client, channel) = open();
        let facts = channel.account_rows().unwrap();
        assert_eq!(facts.error, None);
        let anthropic = row(&facts, "anthropic");
        assert_eq!((anthropic.stored, anthropic.routes_chat, anthropic.kind), (true, true, AccountKind::Provider));
        assert_eq!(anthropic.detail, "key saved · chat");
        let openai = row(&facts, "openai");
        assert_eq!(
            (openai.stored, openai.detail.as_str(), openai.env_hint.as_str()),
            (false, "not set", "OPENAI_API_KEY")
        );
        let exa = row(&facts, "exa");
        assert_eq!((exa.kind, exa.env_set, exa.detail.as_str()), (AccountKind::Search, true, "$EXA_API_KEY is set"));
        let lab = row(&facts, "lab");
        assert_eq!((lab.kind, lab.label.as_str(), lab.detail.as_str()), (AccountKind::Custom, "Sample Lab", "key"));
        assert_eq!(facts.chatgpt.detail, "not signed in");
        assert!(!facts.chatgpt.signed_in);
        assert_eq!(channel.chatgpt_status().unwrap(), None);
        let target = channel.key_target("openai".into()).unwrap().unwrap();
        assert!(target.asks_chat && !target.keyless && target.saved_chat.contains("openai/*"));
        assert!(target.key_url.starts_with("https://"));
        assert_eq!(channel.key_target("nope".into()).unwrap(), None);
    }

    #[test]
    fn a_key_is_checked_then_saved_and_reads_back_with_the_hosts_wording() {
        let (_client, channel) = open();
        let rejected = channel.check_key("openai".into(), KeyChoiceKind::Literal, "bad-key".into()).unwrap();
        assert_eq!(rejected.outcome, CheckOutcome::Rejected);
        assert!(rejected.message.contains("rejected the key"));
        let offline = channel.check_key("openai".into(), KeyChoiceKind::Literal, "offline-key".into()).unwrap();
        assert_eq!(offline.outcome, CheckOutcome::Unreachable);
        assert_eq!(
            channel.check_key("exa".into(), KeyChoiceKind::Literal, FAKE.into()).unwrap().outcome,
            CheckOutcome::Unchecked
        );
        let valid = channel.check_key("openai".into(), KeyChoiceKind::Literal, FAKE.into()).unwrap();
        assert_eq!((valid.outcome, valid.message.as_str()), (CheckOutcome::Valid, ""));
        assert_eq!(
            channel.account_rows().unwrap().rows.iter().filter(|r| r.stored).count(),
            2,
            "a check saves nothing"
        );

        let refused = channel.save_key("openai".into(), KeyChoiceKind::Literal, FAKE.into(), None).unwrap_err();
        assert!(refused.to_string().contains("whether chat models use"));
        let saved = channel.save_key("openai".into(), KeyChoiceKind::Literal, FAKE.into(), Some(false)).unwrap();
        assert!(saved.notice.contains("still go through the gateway"));
        let facts = channel.account_rows().unwrap();
        let openai = row(&facts, "openai");
        assert_eq!(
            (openai.stored, openai.routes_chat, openai.detail.as_str()),
            (true, false, "key saved · not for chat")
        );
        assert!(channel.set_chat("openai".into(), true).unwrap());
        assert_eq!(row(&channel.account_rows().unwrap(), "openai").detail, "key saved · chat");
        assert!(!channel.set_chat("exa".into(), true).unwrap(), "no stored key to change");

        let search = channel.save_key("exa".into(), KeyChoiceKind::Command, "!pass show exa".into(), None).unwrap();
        assert_eq!(search.notice, "saved the Exa key");
        assert!(row(&channel.account_rows().unwrap(), "exa").stored);
        let unset = channel.check_key("exa".into(), KeyChoiceKind::Env, "$NOT_SET".into()).unwrap_err();
        assert!(unset.to_string().contains("NOT_SET"));
        assert!(channel.save_key("exa".into(), KeyChoiceKind::Env, "1bad".into(), None).is_err());
        assert!(channel.save_key("exa".into(), KeyChoiceKind::Command, "  ".into(), None).is_err());
        assert!(channel.save_key("exa".into(), KeyChoiceKind::Literal, "a\nb".into(), None).is_err());
        assert!(
            channel
                .save_key("nope".into(), KeyChoiceKind::Literal, FAKE.into(), None)
                .unwrap_err()
                .to_string()
                .contains("no API key support")
        );
    }

    #[test]
    fn a_stored_key_is_removed_with_the_consequence_and_reads_back() {
        let (_client, channel) = open();
        let list = channel.logout_list().unwrap();
        let ids: Vec<&str> = list.rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["anthropic", "lab"]);
        let removed = channel.remove_key("anthropic".into()).unwrap();
        assert!(removed.removed);
        assert_eq!(removed.notice, "removed the Anthropic key; anthropic/* models now require a configured gateway");
        assert!(!row(&channel.account_rows().unwrap(), "anthropic").stored);
        assert!(!channel.logout_list().unwrap().rows.iter().any(|r| r.id == "anthropic"));
        let again = channel.remove_key("anthropic".into()).unwrap();
        assert_eq!((again.removed, again.notice.as_str()), (false, "no Anthropic key is stored"));
        let custom = channel.remove_key("lab".into()).unwrap();
        assert!(custom.notice.contains("lab/* models now need a key"));
        assert_eq!(row(&channel.account_rows().unwrap(), "lab").detail, "key missing");
    }

    #[test]
    fn a_saved_key_never_appears_in_any_reply_error_or_debug_output() {
        let (_client, channel) = open();
        let mut seen = String::new();
        let mut note = |text: String| seen.push_str(&text);
        note(format!("{:?}", channel.check_key("openai".into(), KeyChoiceKind::Literal, FAKE.into()).unwrap()));
        note(format!(
            "{:?}",
            channel.save_key("openai".into(), KeyChoiceKind::Literal, FAKE.into(), Some(true)).unwrap()
        ));
        note(format!("{:?}", channel.save_key("nope".into(), KeyChoiceKind::Literal, FAKE.into(), None).unwrap_err()));
        note(format!(
            "{:?}",
            channel.save_key("openai".into(), KeyChoiceKind::Literal, FAKE.into(), None).unwrap_err()
        ));
        note(format!("{:?}", channel.account_rows().unwrap()));
        note(format!("{:?}", channel.key_target("openai".into()).unwrap()));
        note(format!("{:?}", channel.logout_list().unwrap()));
        note(format!("{:?}", channel.remove_key("openai".into()).unwrap()));
        let bad = format!("bad-{FAKE}");
        note(format!("{:?}", channel.check_key("openai".into(), KeyChoiceKind::Literal, bad).unwrap()));
        let endpoint = channel.custom_new().unwrap();
        endpoint.set_id("fresh".into()).unwrap();
        endpoint.set_base_url("https://fresh.example/v1".into()).unwrap();
        endpoint.set_key(CustomKeyKind::Literal, FAKE.into()).unwrap();
        note(format!("{:?}", endpoint.view()));
        note(format!("{:?}", channel.custom_check(endpoint.clone()).unwrap()));
        note(format!("{:?}", channel.custom_save(endpoint.clone()).unwrap()));
        note(format!("{:?}", channel.custom_edit("fresh".into()).unwrap().view()));
        note(format!("{:?}", channel.account_rows().unwrap()));
        let flow = channel.chatgpt_start().unwrap();
        let redirect = format!("http://127.0.0.1:1455/auth/callback?code={FAKE}");
        channel.chatgpt_paste(flow, redirect).unwrap();
        note(format!("{:?}", pushed_until(&channel, flow, |p| p.done.is_some())));
        note(format!("{:?}", channel.chatgpt_save(flow).unwrap()));
        note(format!("{:?}", channel.chatgpt_save(flow).unwrap_err()));
        for (call, args) in [(hk::KEY_ROWS, "null"), (hk::LOGOUT_LIST, "null"), (hc::CUSTOM_GET, "\"fresh\"")] {
            note(channel.call(call.into(), args.into()).unwrap());
        }
        assert!(!seen.contains(FAKE), "a credential came back from the host");
    }

    #[test]
    fn a_custom_endpoint_is_added_checked_and_saved_with_the_hosts_answers() {
        let (_client, channel) = open();
        let endpoint = channel.custom_new().unwrap();
        let view = endpoint.view();
        assert_eq!((view.editing, view.discover, view.listing), (false, true, ListingState::Unread));
        assert_eq!(view.missing.as_deref(), Some("give the endpoint an id first"));
        assert_eq!(view.providers_path, "/home/demo/.mu/providers.toml");

        assert!(endpoint.set_id("Upper".into()).is_err());
        assert!(endpoint.set_id("openai".into()).unwrap_err().to_string().contains("already uses"));
        assert!(endpoint.set_id("lab".into()).unwrap_err().to_string().contains("already in use"));
        assert!(endpoint.set_id("anthropic".into()).is_err());
        assert!(endpoint.set_base_url("http://remote.example/v1".into()).unwrap_err().to_string().contains("http"));
        assert!(endpoint.set_base_url("https://x.example/v1?a=b".into()).is_err());
        assert!(endpoint.set_key(CustomKeyKind::Env, "1bad".into()).is_err());
        assert!(endpoint.set_key(CustomKeyKind::Literal, "   ".into()).is_err());
        endpoint.set_id("fresh".into()).unwrap();
        endpoint.set_label("Fresh".into());
        endpoint.set_base_url("https://fresh.example/v1/".into()).unwrap();
        assert_eq!(endpoint.view().base_url, "https://fresh.example/v1");
        assert_eq!(endpoint.view().missing.as_deref(), Some("choose how the endpoint takes its key first"));
        assert!(channel.custom_check(endpoint.clone()).unwrap_err().to_string().contains("key"));

        assert!(!channel.custom_env_set("NOT_SET".into()).unwrap());
        assert!(channel.custom_env_set("SAMPLE_KEY".into()).unwrap());
        endpoint.set_key(CustomKeyKind::Env, "$SAMPLE_KEY".into()).unwrap();
        assert_eq!(endpoint.view().key_source, "$SAMPLE_KEY");
        let check = channel.custom_check(endpoint.clone()).unwrap();
        assert_eq!((check.kind, check.listed), (CustomCheckKind::Listed, 2));
        let view = endpoint.view();
        assert_eq!(view.listing, ListingState::Read);
        assert_eq!(view.listed[0].context, Some(128_000));

        endpoint.save_model("org/model-a".into(), None, None).unwrap();
        endpoint.save_model("org/model-b".into(), Some(16_000), None).unwrap();
        let models = endpoint.view().models;
        assert_eq!(
            models.iter().map(|m| (m.id.as_str(), m.context, m.output, m.reasoning.as_str())).collect::<Vec<_>>(),
            [
                ("org/model-a", Some(128_000), Some(8_192), "effort"),
                ("org/model-b", Some(16_000), Some(4_096), "effort")
            ]
        );
        assert!(
            endpoint
                .save_model("org/model-b".into(), Some(1_000), Some(2_000))
                .unwrap_err()
                .to_string()
                .contains("must not exceed")
        );
        assert!(endpoint.save_model("x".into(), Some(0), None).is_err());
        assert!(endpoint.save_model(" ".into(), None, None).is_err());
        endpoint.remove_model("org/model-b".into());
        assert_eq!(endpoint.view().models.len(), 1);
        let mut options = endpoint.model_options("org/model-a".into()).unwrap();
        options.reasoning = "template".into();
        options.thinking_on = "chat_template_kwargs.enable_thinking = true".into();
        assert!(endpoint.set_model_options("org/model-a".into(), options.clone()).is_err());
        options.thinking_off = "chat_template_kwargs.enable_thinking = false".into();
        options.rates = Some(CustomModelRates { input: 1.0, output: 2.0, cache_read: 0.1, cache_write: 0.0 });
        endpoint.set_model_options("org/model-a".into(), options).unwrap();

        let saved = channel.custom_save(endpoint.clone()).unwrap();
        assert_eq!((saved.saved, saved.written), (true, true));
        let facts = channel.account_rows().unwrap();
        let fresh = row(&facts, "fresh");
        assert_eq!((fresh.label.as_str(), fresh.detail.as_str()), ("Fresh", "key"));
        let fresh = channel.custom_edit("fresh".into()).unwrap();
        let again = fresh.view();
        assert_eq!((again.editing, again.key_source.as_str(), again.models.len()), (true, "$SAMPLE_KEY", 1));
        let options = fresh.model_options("org/model-a".into()).unwrap();
        assert_eq!(options.reasoning, "template");
        assert!(options.efforts.is_empty());
        assert_eq!(options.thinking_on, "chat_template_kwargs.enable_thinking = true");
        assert_eq!(options.rates.unwrap().cache_read, 0.1);
        assert!(channel.custom_new().unwrap().set_id("fresh".into()).is_err(), "the id is taken now");
        assert!(channel.custom_edit("missing".into()).err().unwrap().to_string().contains("no custom endpoint"));
    }

    #[test]
    fn a_checked_endpoint_reports_each_failure_and_drops_a_refused_key() {
        let (_client, channel) = open();
        let endpoint = channel.custom_new().unwrap();
        endpoint.set_id("probe".into()).unwrap();
        endpoint.set_base_url("https://down.example/v1".into()).unwrap();
        endpoint.set_key(CustomKeyKind::Literal, "bad-key".into()).unwrap();
        let down = channel.custom_check(endpoint.clone()).unwrap();
        assert_eq!(down.kind, CustomCheckKind::Rejected);
        assert_eq!(endpoint.view().key_source, "", "a refused key is dropped");
        assert!(endpoint.view().missing.is_some());
        endpoint.set_key(CustomKeyKind::Env, "UNSET_VARIABLE".into()).unwrap();
        let unresolved = channel.custom_check(endpoint.clone()).unwrap();
        assert_eq!(unresolved.kind, CustomCheckKind::Credential);
        assert!(unresolved.message.contains("UNSET_VARIABLE"));
        endpoint.set_key(CustomKeyKind::Keyless, String::new()).unwrap();
        let failed = channel.custom_check(endpoint.clone()).unwrap();
        assert_eq!(failed.kind, CustomCheckKind::Failed);
        let view = endpoint.view();
        assert_eq!((view.listing, view.keyless), (ListingState::Failed, true));
        assert!(view.listing_message.contains("connection refused"));
        endpoint.set_base_url("https://probe.example/v1".into()).unwrap();
        assert_eq!(endpoint.view().listing, ListingState::Unread, "a listing belongs to one URL");
        channel.custom_save(endpoint.clone()).unwrap();
        let keyless = channel.remove_key("probe".into()).unwrap_err();
        assert!(keyless.to_string().contains("takes no key"));
        assert!(
            channel
                .save_key("probe".into(), KeyChoiceKind::Literal, FAKE.into(), None)
                .unwrap_err()
                .to_string()
                .contains("takes no key")
        );
    }

    #[test]
    fn an_edit_keeps_the_stored_key_and_a_half_written_save_is_reported_honestly() {
        let (_client, channel) = open();
        let edit = channel.custom_edit("lab".into()).unwrap();
        let view = edit.view();
        assert_eq!(
            (view.editing, view.key_source.as_str(), view.missing.clone()),
            (true, "the stored key (not shown)", None)
        );
        assert!(edit.set_id("other".into()).is_err());
        edit.set_label("Renamed Lab".into());
        edit.set_discover(false);
        edit.remove_model("org/model-a".into());
        let saved = channel.custom_save(edit).unwrap();
        assert!(saved.saved);
        let facts = channel.account_rows().unwrap();
        assert_eq!(row(&facts, "lab").label, "Renamed Lab");
        assert_eq!(row(&facts, "lab").detail, "key", "the stored key stays when none is chosen again");
        let again = channel.custom_edit("lab".into()).unwrap().view();
        assert!(!again.discover && again.models.is_empty());

        let partial = channel.custom_new().unwrap();
        partial.set_id("partial".into()).unwrap();
        partial.set_base_url("https://partial.example/v1".into()).unwrap();
        partial.set_key(CustomKeyKind::Literal, FAKE.into()).unwrap();
        let outcome = channel.custom_save(partial).unwrap();
        assert_eq!((outcome.saved, outcome.written), (false, true));
        assert!(outcome.message.contains("key was not"));
        assert_eq!(row(&channel.account_rows().unwrap(), "partial").detail, "key missing");
        let unfinished = channel.custom_new().unwrap();
        assert!(channel.custom_save(unfinished).unwrap_err().to_string().contains("id"));
    }

    #[test]
    fn the_chatgpt_sign_in_pushes_its_steps_then_saves_and_signs_out_with_consequences() {
        let (_client, channel) = open();
        let flow = channel.chatgpt_start().unwrap();
        let steps = pushed_until(&channel, flow, |p| p.link.is_some() && !p.notices.is_empty());
        let link = steps.link.unwrap();
        assert_eq!((link.host.as_str(), link.openable), ("auth.openai.com", true));
        assert_eq!(steps.done, None, "the sign-in waits for the browser or a pasted redirect");

        assert!(channel.chatgpt_save(flow).unwrap_err().to_string().contains("no finished"));
        channel.chatgpt_paste(flow, "http://127.0.0.1:1455/auth/callback?error=x".into()).unwrap();
        let end = pushed_until(&channel, flow, |p| p.done.is_some()).done.unwrap();
        assert_eq!(end.error.as_deref(), Some("ChatGPT sign-in failed; the provider reported an error."));
        assert!(!channel.account_rows().unwrap().chatgpt.signed_in);

        let flow = channel.chatgpt_start().unwrap();
        pushed_until(&channel, flow, |p| p.link.is_some());
        channel.chatgpt_paste(flow, "http://127.0.0.1:1455/auth/callback?code=sample".into()).unwrap();
        assert_eq!(pushed_until(&channel, flow, |p| p.done.is_some()).done.unwrap().error, None);
        let saved = channel.chatgpt_save(flow).unwrap();
        assert!(saved.plan_usage && saved.notice.contains("sample@example.com"));
        let facts = channel.account_rows().unwrap().chatgpt;
        assert_eq!(facts.detail, "signed in as sample@example.com · chat on your plan");
        assert!(channel.logout_list().unwrap().rows.iter().any(|r| r.chatgpt));
        assert_eq!(channel.chatgpt_status().unwrap(), Some(true));

        let gone = channel.chatgpt_sign_out().unwrap().unwrap();
        assert!(gone.notice.contains("openai-chatgpt/* models stop running"));
        let revoke = gone.revoke.unwrap();
        assert_eq!(channel.account_rows().unwrap().chatgpt.detail, "not signed in");
        assert_eq!(channel.chatgpt_status().unwrap(), Some(false));
        channel.chatgpt_revoke(revoke).unwrap();
        assert!(channel.chatgpt_revoke(revoke).unwrap_err().to_string().contains("no ChatGPT sign-in to revoke"));
        assert_eq!(channel.chatgpt_sign_out().unwrap(), None);
        let forgot = channel.chatgpt_forget().unwrap().unwrap();
        assert_eq!(forgot.revoke, None, "the account was already signed out");
        assert!(forgot.notice.contains("another ChatGPT account"));
        assert_eq!(channel.chatgpt_forget().unwrap(), None);
        assert_eq!(channel.chatgpt_status().unwrap(), None);
    }

    #[test]
    fn a_cancelled_sign_in_leaves_nothing_to_save_and_a_foreign_link_is_not_openable() {
        let (_client, channel) = open();
        let flow = channel.chatgpt_start().unwrap();
        channel.chatgpt_cancel(flow).unwrap();
        assert!(channel.chatgpt_save(flow).is_err());
        // Pushes of another flow are ignored.
        let other = channel.chatgpt_start().unwrap();
        let steps = pushed_until(&channel, other, |p| p.link.is_some());
        assert!(steps.done.is_none());
        for url in [
            "https://evil.example/a",
            "http://auth.openai.com/a",
            "https://auth.openai.com:444/a",
            "https://auth.openai.com@evil.example/",
        ] {
            assert!(!link(url.into()).openable, "{url}");
        }
        assert!(link("https://auth.openai.com/oauth?x=1".into()).openable);
        assert_eq!(link("http://auth.openai.com/a".into()).host, "");
    }
}
