//! The sample host's accounts state for Settings: keys, custom endpoints and the ChatGPT sign-in, answered with the
//! real wire types. A key is kept only as the fact that one is stored, never as text, and no reply carries one.

use std::collections::BTreeMap;

use mu_base::auth::Check;
use mu_base::custom::{CustomRow as Listed, KeyState, cmd_label, env_hint};
use mu_front::host::chatgpt::{
    CHATGPT_CANCEL, CHATGPT_FORGET, CHATGPT_PASTE, CHATGPT_REVOKE, CHATGPT_SAVE, CHATGPT_SIGN_OUT, CHATGPT_START,
    CHATGPT_STATUS, DONE, Done, Flow, Gone, NOTICE, Notice, Paste, Revoke, Saved as ChatgptSaved, URL, Url,
};
use mu_front::host::credential::KeyChoice;
use mu_front::host::custom::{
    CUSTOM_ENV, CUSTOM_FETCH, CUSTOM_GET, CUSTOM_OPEN, CUSTOM_SAVE, Destinations, Edit, Fetch, Open, Outcome, Probe,
    Saved,
};
use mu_front::host::endpoint::{EndpointDef, KeyStatus, ModelDef};
use mu_front::host::gateway_login::{
    GATEWAY_LOGIN, GATEWAY_LOGIN_CANCEL, GATEWAY_LOGIN_INPUT, GATEWAY_LOGINS, GATEWAY_STEP, GatewayStep, Input,
    LoginRow,
};
use mu_front::host::keys::{
    CHECK_KEY, ChatgptLabel, CustomRow, KEY_ROWS, KEY_TARGET, KeyFacts, KeyInfo, KeyRow, LOGOUT_LIST, LogoutList,
    LogoutRow, REMOVE_KEY, SAVE_KEY, SET_CHAT, SavedNotice, TargetKind,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::host_settings::Answered;

const PROVIDERS_PATH: &str = "/home/demo/.mu/providers.toml";
const AUTH_PATH: &str = "/home/demo/.mu/auth.json";
const SIGN_IN_URL: &str = "https://auth.openai.com/oauth/authorize?client=sample";
const CALLBACK: &str = "http://127.0.0.1:1455/auth/callback";
const ACCOUNT: &str = "sample@example.com";
const SET_VARIABLE: &str = "SAMPLE_KEY";
const GATEWAY_PROVIDER: &str = "sample-provider";
const GATEWAY_URL: &str = "https://gateway.example/sign-in?state=sample";

fn env_set(name: &str) -> bool {
    matches!(name, SET_VARIABLE | "EXA_API_KEY")
}

struct Target {
    id: &'static str,
    label: &'static str,
    kind: TargetKind,
    env_hint: &'static str,
    key_url: &'static str,
    asks_chat: bool,
}

const TARGETS: [Target; 4] = [
    Target {
        id: "anthropic",
        label: "Anthropic",
        kind: TargetKind::Provider,
        env_hint: "ANTHROPIC_API_KEY",
        key_url: "https://console.anthropic.com/settings/keys",
        asks_chat: true,
    },
    Target {
        id: "openai",
        label: "OpenAI",
        kind: TargetKind::Provider,
        env_hint: "OPENAI_API_KEY",
        key_url: "https://platform.openai.com/api-keys",
        asks_chat: true,
    },
    Target {
        id: "parallel",
        label: "Parallel",
        kind: TargetKind::Search,
        env_hint: "PARALLEL_API_KEY",
        key_url: "https://platform.parallel.ai",
        asks_chat: false,
    },
    Target {
        id: "exa",
        label: "Exa",
        kind: TargetKind::Search,
        env_hint: "EXA_API_KEY",
        key_url: "https://dashboard.exa.ai/api-keys",
        asks_chat: false,
    },
];

/// What the host holds for a key: whether one is stored and whether chat models use it.
#[derive(Clone, Copy)]
struct Held {
    chat: bool,
}

struct Custom {
    def: EndpointDef,
    key: KeyStatus,
}

struct Account {
    label: String,
    signed_in: bool,
}

enum GatewayWait {
    Provider,
    Code,
    Key,
}

pub(super) struct Sample {
    keys: BTreeMap<String, Held>,
    customs: BTreeMap<String, Custom>,
    account: Option<Account>,
    next_flow: u64,
    running: Option<u64>,
    finished: Option<u64>,
    next_revoke: u64,
    dropped: Vec<u64>,
    gateway_wait: Option<GatewayWait>,
}

impl Default for Sample {
    fn default() -> Self {
        let lab = EndpointDef {
            label: "Sample Lab".into(),
            base_url: "https://lab.example/v1".into(),
            keyless: false,
            discover: true,
            models: BTreeMap::from([(
                "org/model-a".to_owned(),
                ModelDef { context_window: Some(128_000), max_tokens: Some(8_192), ..ModelDef::with_effort_defaults() },
            )]),
        };
        Self {
            keys: BTreeMap::from([
                ("anthropic".to_owned(), Held { chat: true }),
                ("lab".to_owned(), Held { chat: true }),
            ]),
            customs: BTreeMap::from([("lab".to_owned(), Custom { def: lab, key: KeyStatus::Stored })]),
            account: None,
            next_flow: 0,
            running: None,
            finished: None,
            next_revoke: 0,
            dropped: Vec::new(),
            gateway_wait: None,
        }
    }
}

fn body<T: DeserializeOwned>(args: &Value) -> Result<T, String> {
    T::deserialize(args).map_err(|e| format!("bad arguments: {e}"))
}

fn reply<T: Serialize>(value: &T) -> Answered {
    match serde_json::to_value(value) {
        Ok(v) => Answered::ok(v),
        Err(e) => Answered::err(e.to_string()),
    }
}

fn answer<T: Serialize>(result: Result<T, String>) -> Answered {
    match result {
        Ok(v) => reply(&v),
        Err(e) => Answered::err(e),
    }
}

fn push<T: Serialize>(answered: Answered, name: &str, data: &T) -> Answered {
    answered.pushing(name, serde_json::to_value(data).unwrap_or(Value::Null))
}

fn gateway_steps(steps: impl IntoIterator<Item = GatewayStep>) -> Answered {
    steps.into_iter().fold(reply(&()), |answered, step| push(answered, GATEWAY_STEP, &step))
}

fn gateway_prompt(label: &str, secret: bool) -> GatewayStep {
    GatewayStep::Prompt { label: label.into(), secret }
}

fn dests() -> Destinations {
    Destinations { providers: PROVIDERS_PATH.into(), auth: AUTH_PATH.into() }
}

fn listing() -> Vec<Listed> {
    vec![
        Listed { id: "org/model-a".into(), context_length: Some(128_000), max_completion_tokens: Some(8_192) },
        Listed { id: "org/model-b".into(), context_length: Some(32_768), max_completion_tokens: None },
    ]
}

impl Sample {
    pub(super) fn stored_key_ids(&self) -> Vec<String> {
        self.keys.keys().cloned().collect()
    }

    pub(super) fn call(&mut self, name: &str, args: &Value) -> Option<Answered> {
        Some(match name {
            KEY_ROWS => reply(&self.facts()),
            KEY_TARGET => answer(body(args).map(|id: String| self.info(&id))),
            CHECK_KEY => answer(body(args).and_then(|(id, choice): (String, KeyChoice)| self.check(&id, &choice))),
            SAVE_KEY => answer(
                body(args)
                    .and_then(|(id, choice, chat): (String, KeyChoice, Option<bool>)| self.save(&id, choice, chat)),
            ),
            SET_CHAT => answer(body(args).map(|(id, chat): (String, bool)| match self.keys.get_mut(&id) {
                Some(held) => {
                    held.chat = chat;
                    true
                }
                None => false,
            })),
            REMOVE_KEY => answer(body(args).map(|id: String| self.remove(&id))),
            LOGOUT_LIST => reply(&self.logout()),
            CUSTOM_OPEN => reply(&Open {
                names: self.customs.keys().cloned().collect(),
                keys: self.keys.keys().cloned().collect(),
                dests: dests(),
            }),
            CUSTOM_GET => answer(body(args).map(|id: String| match self.customs.get(&id) {
                Some(c) => Edit { def: Some(c.def.clone()), status: c.key.clone(), dests: dests() },
                None => Edit { def: None, status: KeyStatus::None, dests: dests() },
            })),
            CUSTOM_ENV => answer(body(args).map(|n: String| env_set(&n))),
            CUSTOM_FETCH => answer(body(args).map(|p: Probe| self.fetch(&p))),
            CUSTOM_SAVE => answer(body(args).map(|s: Saved| self.save_endpoint(s))),
            GATEWAY_LOGINS => reply(&[
                LoginRow { id: Some(GATEWAY_PROVIDER.into()), label: "Sample provider".into() },
                LoginRow { id: None, label: "Another sample provider".into() },
            ]),
            GATEWAY_LOGIN => match body(args) {
                Ok(provider) => self.start_gateway(provider),
                Err(e) => Answered::err(e),
            },
            GATEWAY_LOGIN_INPUT => match body(args) {
                Ok(input) => self.gateway_input(input),
                Err(e) => Answered::err(e),
            },
            GATEWAY_LOGIN_CANCEL => match body::<()>(args) {
                Ok(()) if self.gateway_wait.take().is_some() => {
                    gateway_steps([GatewayStep::Done(Err("the sign-in was cancelled".into()))])
                }
                Ok(()) => reply(&()),
                Err(e) => Answered::err(e),
            },
            CHATGPT_STATUS => reply(&self.account.as_ref().map(|account| account.signed_in)),
            CHATGPT_START => self.start(),
            CHATGPT_PASTE => match body::<Paste>(args) {
                Ok(p) => self.paste(p),
                Err(e) => Answered::err(e),
            },
            CHATGPT_CANCEL => answer(body(args).map(|f: Flow| {
                if self.running == Some(f.flow) {
                    self.running = None;
                }
                if self.finished == Some(f.flow) {
                    self.finished = None;
                }
            })),
            CHATGPT_SAVE => answer(body(args).and_then(|f: Flow| self.save_account(f.flow))),
            CHATGPT_SIGN_OUT => answer(Ok(self.sign_out())),
            CHATGPT_FORGET => answer(Ok(self.forget())),
            CHATGPT_REVOKE => {
                answer(body(args).and_then(|r: Revoke| match self.dropped.iter().position(|d| *d == r.revoke) {
                    Some(at) => {
                        self.dropped.remove(at);
                        Ok(())
                    }
                    None => Err("no ChatGPT sign-in to revoke".to_string()),
                }))
            }
            _ => return None,
        })
    }

    fn start_gateway(&mut self, provider: Option<String>) -> Answered {
        if self.gateway_wait.is_some() {
            return Answered::err("a sign-in is already running");
        }
        match provider.as_deref() {
            Some(GATEWAY_PROVIDER) => self.gateway_code(),
            None => {
                self.gateway_wait = Some(GatewayWait::Provider);
                gateway_steps([
                    GatewayStep::Notice("1. Sample provider".into()),
                    gateway_prompt("Enter number:", false),
                ])
            }
            Some(_) => Answered::err("unknown sample gateway provider"),
        }
    }

    fn gateway_code(&mut self) -> Answered {
        self.gateway_wait = Some(GatewayWait::Code);
        gateway_steps([
            GatewayStep::Notice("Open this URL in your browser:".into()),
            GatewayStep::Url(GATEWAY_URL.into()),
            gateway_prompt("Paste the authorization code:", false),
        ])
    }

    fn gateway_input(&mut self, input: Input) -> Answered {
        match (self.gateway_wait.take(), input.text.expose()) {
            (Some(GatewayWait::Provider), "1") => self.gateway_code(),
            (Some(GatewayWait::Code), "sample-code") => {
                self.gateway_wait = Some(GatewayWait::Key);
                gateway_steps([gateway_prompt("Enter your API key:", true)])
            }
            (Some(GatewayWait::Key), "sample-key") => gateway_steps([GatewayStep::Done(Ok(()))]),
            (Some(_), _) => gateway_steps([GatewayStep::Done(Err("the sample gateway rejected the answer".into()))]),
            (None, _) => Answered::err("no sign-in is waiting for an answer"),
        }
    }

    fn facts(&self) -> KeyFacts {
        KeyFacts {
            rows: TARGETS
                .iter()
                .map(|t| KeyRow {
                    id: t.id.into(),
                    label: t.label.into(),
                    kind: t.kind,
                    env_hint: t.env_hint.into(),
                    stored: self.keys.contains_key(t.id),
                    env_set: env_set(t.env_hint),
                    routes_chat: self.keys.get(t.id).is_some_and(|h| h.chat),
                })
                .collect(),
            chatgpt: self.account.as_ref().map(|a| ChatgptLabel {
                signed_in: a.signed_in,
                plan_usage: a.signed_in,
                label: a.label.clone(),
                added: "2026-12-01T09:00:00Z".into(),
            }),
            customs: self
                .customs
                .iter()
                .map(|(id, c)| CustomRow {
                    id: id.clone(),
                    label: if c.def.label.is_empty() { id.clone() } else { c.def.label.clone() },
                    keyless: c.def.keyless,
                    state: match (c.def.keyless, self.keys.get(id)) {
                        (true, _) => KeyState::NotNeeded,
                        (false, Some(h)) if h.chat => KeyState::Saved,
                        (false, Some(_)) => KeyState::Disabled,
                        (false, None) => KeyState::Missing,
                    },
                })
                .collect(),
            error: None,
        }
    }

    fn info(&self, id: &str) -> Option<KeyInfo> {
        let held = self.keys.get(id);
        if let Some(t) = TARGETS.iter().find(|t| t.id == id) {
            return Some(KeyInfo {
                id: t.id.into(),
                label: t.label.into(),
                env_hint: t.env_hint.into(),
                key_url: t.key_url.into(),
                kind: t.kind,
                keyless: false,
                asks_chat: t.asks_chat,
                env_set: env_set(t.env_hint),
                stored_chat: held.map(|h| h.chat),
                providers_path: PROVIDERS_PATH.into(),
                saved: (t.kind == TargetKind::Provider).then(|| SavedNotice {
                    chat: format!("{id}/* models now use your API key (billed per token) instead of the gateway."),
                    gateway: format!(
                        "saved the {} key; {id}/* chat models still go through the gateway. The key is used only where you choose it, such as /web.",
                        t.label
                    ),
                }),
            });
        }
        self.customs.get(id).map(|c| KeyInfo {
            id: id.into(),
            label: if c.def.label.is_empty() { id.into() } else { c.def.label.clone() },
            env_hint: env_hint(id),
            key_url: String::new(),
            kind: TargetKind::Custom,
            keyless: c.def.keyless,
            asks_chat: false,
            env_set: false,
            stored_chat: held.map(|h| h.chat),
            providers_path: PROVIDERS_PATH.into(),
            saved: None,
        })
    }

    /// What the provider says of a key. A sample key is judged by its text alone: `bad…` is refused and `offline…`
    /// gets no answer; the search service has no way to test one.
    fn check(&self, id: &str, choice: &KeyChoice) -> Result<Check, String> {
        let info = self.info(id).ok_or_else(|| format!("no API key support for `{id}`"))?;
        match choice {
            KeyChoice::Stored => return Err("no key was given".into()),
            KeyChoice::Env(name) if !env_set(name) => return Err(format!("${name} is not set on this host")),
            KeyChoice::Literal(key) if key.expose().starts_with("bad") => {
                return Ok(Check::Rejected(format!("{} rejected the key (HTTP 401)", info.label)));
            }
            KeyChoice::Literal(key) if key.expose().starts_with("offline") => {
                return Ok(Check::Unreachable(format!("cannot reach {}", info.label.to_lowercase())));
            }
            _ => {}
        }
        Ok(if info.kind == TargetKind::Search { Check::Unchecked } else { Check::Valid })
    }

    fn save(&mut self, id: &str, choice: KeyChoice, chat: Option<bool>) -> Result<(), String> {
        let info = self.info(id).ok_or_else(|| format!("no API key support for `{id}`"))?;
        if choice == KeyChoice::Stored {
            return Err("no key was given".into());
        }
        if let Some(c) = self.customs.get_mut(id) {
            c.key = key_status(&choice);
        }
        self.keys.insert(info.id, Held { chat: chat.unwrap_or(true) });
        Ok(())
    }

    fn remove(&mut self, id: &str) -> bool {
        if let Some(c) = self.customs.get_mut(id) {
            c.key = KeyStatus::None;
        }
        self.keys.remove(id).is_some()
    }

    fn logout(&self) -> LogoutList {
        let mut rows: Vec<LogoutRow> =
            self.keys.keys().filter_map(|id| self.info(id)).map(|i| LogoutRow { id: i.id, label: i.label }).collect();
        if self.account.as_ref().is_some_and(|a| a.signed_in) {
            rows.push(LogoutRow { id: "openai-chatgpt".into(), label: String::new() });
        }
        LogoutList { rows, error: None }
    }

    fn fetch(&self, probe: &Probe) -> Fetch {
        let stored = self.keys.contains_key(&probe.id);
        if matches!(probe.credential, Some(KeyChoice::Stored)) && !stored {
            return Fetch::Credential(format!("no key is stored for {}", probe.id));
        }
        if stored {
            match self.customs.get(&probe.id) {
                Some(c) if c.def.base_url != probe.base_url => {
                    return Fetch::Failed(format!(
                        "the stored key for {} goes only to {}; save the endpoint with the new URL first",
                        probe.id, c.def.base_url
                    ));
                }
                None => return Fetch::Failed(format!("the stored key for {} has no saved endpoint", probe.id)),
                _ => {}
            }
        }
        fetch(probe)
    }

    fn save_endpoint(&mut self, saved: Saved) -> Outcome {
        let Saved { id, provider, entry, editing, key_changed, .. } = saved;
        if !editing && self.customs.contains_key(&id) {
            return Outcome::Failed { message: format!("provider `{id}` already exists"), written: false };
        }
        let key = match (editing && !key_changed, entry) {
            (true, _) => self.customs.get(&id).map_or(KeyStatus::None, |c| c.key.clone()),
            (false, Some(choice)) => key_status(&choice),
            (false, None) => KeyStatus::None,
        };
        let keyed = !matches!(key, KeyStatus::None);
        let fresh = key_changed || !editing;
        self.customs.insert(id.clone(), Custom { def: provider, key });
        // The id `partial` saves its definition and then fails to write the key.
        if fresh && keyed && id == "partial" {
            self.customs.entry(id).and_modify(|c| c.key = KeyStatus::None);
            return Outcome::Failed {
                message: "the endpoint was saved but its key was not: the auth store is read-only".into(),
                written: true,
            };
        }
        if fresh && keyed {
            self.keys.insert(id, Held { chat: true });
        }
        Outcome::Saved
    }

    fn start(&mut self) -> Answered {
        self.next_flow += 1;
        let flow = self.next_flow;
        self.running = Some(flow);
        self.finished = None;
        let started = reply(&Flow { flow });
        let started = push(started, URL, &Url { flow, url: SIGN_IN_URL.into() });
        push(started, NOTICE, &Notice { flow, text: "Waiting for the browser to finish signing in…".into() })
    }

    fn paste(&mut self, paste: Paste) -> Answered {
        let flow = paste.flow;
        let answer = Answered::ok(Value::Null);
        if self.running != Some(flow) {
            return answer;
        }
        let Some((_, query)) = paste.text.trim().split_once('?').filter(|(base, _)| *base == CALLBACK) else {
            return push(
                answer,
                NOTICE,
                &Notice { flow, text: format!("Paste the full address from the browser, starting with {CALLBACK}.") },
            );
        };
        let param =
            |name| query.split('&').filter_map(|p| p.split_once('=')).find(|(k, v)| *k == name && !v.is_empty());
        let error = if param("error").is_some() {
            Some("ChatGPT sign-in failed; the provider reported an error.".into())
        } else if param("code").is_some() {
            self.finished = Some(flow);
            None
        } else {
            return push(answer, NOTICE, &Notice { flow, text: "The callback has no authorization code.".into() });
        };
        self.running = None;
        push(answer, DONE, &Done { flow, error })
    }

    fn save_account(&mut self, flow: u64) -> Result<ChatgptSaved, String> {
        if self.finished != Some(flow) {
            return Err("no finished ChatGPT sign-in to save".into());
        }
        self.finished = None;
        self.account = Some(Account { label: ACCOUNT.into(), signed_in: true });
        Ok(ChatgptSaved { label: ACCOUNT.into(), plan_usage: true, welcome: true })
    }

    fn gone(&mut self, label: String, signed_in: bool) -> Gone {
        let revoke = signed_in.then(|| {
            self.next_revoke += 1;
            self.dropped.push(self.next_revoke);
            self.next_revoke
        });
        Gone { label, revoke }
    }

    fn sign_out(&mut self) -> Option<Gone> {
        let account = self.account.as_mut().filter(|a| a.signed_in)?;
        let label = account.label.clone();
        account.signed_in = false;
        Some(self.gone(label, true))
    }

    fn forget(&mut self) -> Option<Gone> {
        let account = self.account.take()?;
        Some(self.gone(account.label, account.signed_in))
    }
}

fn key_status(choice: &KeyChoice) -> KeyStatus {
    match choice {
        KeyChoice::Env(name) => KeyStatus::Env(name.clone()),
        KeyChoice::Command(cmd) => KeyStatus::Command { label: cmd_label(cmd) },
        KeyChoice::Literal(_) | KeyChoice::Stored => KeyStatus::Stored,
    }
}

/// The endpoint's `/models`: `down` in the URL cannot be reached, a literal key starting `bad` is refused and a
/// variable that is not set cannot be resolved.
fn fetch(probe: &Probe) -> Fetch {
    match &probe.credential {
        Some(KeyChoice::Env(name)) if !env_set(name) => {
            return Fetch::Credential(format!("${name} is not set on this host"));
        }
        Some(KeyChoice::Literal(key)) if key.expose().starts_with("bad") => {
            return Fetch::Rejected("the endpoint rejected the key (HTTP 401)".into());
        }
        _ => {}
    }
    if probe.base_url.contains("down") {
        return Fetch::Failed(format!("cannot reach {}: connection refused", probe.base_url));
    }
    Fetch::Listed(listing())
}
