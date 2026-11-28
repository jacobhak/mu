//! Adding an API key in the slot: the ways to give one (paste, a variable, a command), the check against
//! the provider, the question whether chat uses the key, and the save. Every row and notice comes from
//! the `KeyInfo` the host sent, so a remote host's providers are the ones shown.
//!
//! A typed key travels only in the arguments of the check and the save, and is zeroized when dropped. A
//! `/web` setup that asked for the key waits inside the flow and resumes when it ends.

use super::{Args, Effect, Screen, Tag, web};
use crate::host::credential::KeyChoice;
use crate::host::decode;
use crate::host::keys::{CHECK_KEY, KeyInfo, SAVE_KEY, SET_CHAT, TargetKind};
use crate::keymap::{Keymap, SUBMIT, WIZARD_CANCEL};
use mu_base::auth::Check;
use serde::{Deserialize, Serialize};
use serde_json::Value;

const CHECK: u32 = 1;

/// The steps of calls no flow owns.
pub const ACCOUNT_STEPS: std::ops::Range<u32> = 40..50;
const SAVE: u32 = 40;
const CHAT: u32 = 41;

/// What the user does next in the API-key picker.
#[derive(Clone, Debug, PartialEq)]
pub enum KeyOption {
    /// Type or paste the key (masked).
    Paste,
    /// Use `$NAME`, the variable the user already has set.
    Env(String),
    /// Type a `!command` that prints the key.
    Command,
    /// Validation could not reach the provider: keep the key anyway.
    SaveAnyway,
    /// Whether the provider's chat models use this key.
    Chat(bool),
    /// Start the key flow over for a provider that already has a key.
    Replace,
    /// Sign in with ChatGPT again (the ChatGPT menu, which shares this picker).
    SignIn,
    /// Sign out of ChatGPT and revoke the sign-in (the ChatGPT menu).
    SignOut,
    /// Forget the ChatGPT registration and sign in again, possibly as another account (the ChatGPT menu).
    Forget,
    Cancel,
}

/// A row of the API-key picker.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub label: String,
    pub detail: String,
    pub option: KeyOption,
}

fn row(label: impl Into<String>, detail: impl Into<String>, option: KeyOption) -> Row {
    Row { label: label.into(), detail: detail.into(), option }
}

/// What the composer holds while the flow waits for text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Typing {
    /// A key, drawn as bullets.
    Key,
    /// A `!command` that prints the key, drawn as typed (no history, no prediction).
    Command,
}

/// What a save's answer says, carried in the call's tag because the flow has ended by then.
#[derive(Serialize, Deserialize)]
struct Saved {
    label: String,
    /// Said when the key was saved.
    done: String,
    /// The agent's model reloads.
    refresh: bool,
    /// A `/web` setup waits to hear how it went.
    web: bool,
}

#[derive(Serialize, Deserialize)]
struct Chat {
    id: String,
    label: String,
    on: bool,
}

pub struct Flow {
    /// Tells a late check result from the current flow's.
    pub id: u64,
    target: KeyInfo,
    /// Whether the provider's chat models use the key, when already decided (anthropic and openai ask).
    chat: Option<bool>,
    /// The `/web` setup that asked for this key; it is the flow again when this ends.
    pub(super) web: Option<web::Flow>,
    typing: Option<Typing>,
    /// The key a check could not confirm, or one waiting for the answer on chat use.
    pending: Option<KeyChoice>,
    /// The key being checked.
    checking: Option<KeyChoice>,
    ended: bool,
    /// How the `/web` setup resumes when the flow ended: now with this result, or not yet (a save is out).
    pub(super) resume: Option<bool>,
}

/// What `begin_key` found out about a target before any flow starts.
pub enum Offer {
    /// Say or show this, and no flow starts.
    Show(Vec<Effect>),
    /// Start the flow.
    Start,
}

/// `/login <id>`: a key already stored for a provider that asks about chat opens a menu; a keyless
/// endpoint takes none; anything else starts the flow.
pub fn offer(target: &KeyInfo) -> Offer {
    if target.keyless {
        return Offer::Show(vec![Effect::Notice(format!(
            "{} takes no key (auth = \"none\" in {}); `Edit custom endpoint: {}` changes that",
            target.label,
            target.providers_path.display(),
            target.label
        ))]);
    }
    let Some(chat) = target.stored_chat.filter(|_| target.asks_chat) else { return Offer::Start };
    let mut rows = chat_rows(target, Some(chat));
    rows.push(row("Replace the key", "paste, use a variable or a command", KeyOption::Replace));
    rows.push(row("Cancel", "nothing changes", KeyOption::Cancel));
    Offer::Show(vec![Effect::Screen(Screen::KeyChoice {
        title: format!("{} API key", target.label),
        provider: target.id.clone(),
        rows,
    })])
}

/// The two answers to "does chat use this key?"; `current` marks the stored choice.
fn chat_rows(target: &KeyInfo, current: Option<bool>) -> Vec<Row> {
    let id = &target.id;
    let one = |label: String, detail: &str, on: bool| {
        row(label, if current == Some(on) { "current".to_string() } else { detail.to_string() }, KeyOption::Chat(on))
    };
    vec![
        one(format!("Yes: {id}/* chat models use this key"), "billed per token instead of your gateway login", true),
        one(
            "No: web search and other chosen uses only".into(),
            &format!("{id}/* chat keeps going through the gateway"),
            false,
        ),
    ]
}

impl Flow {
    pub(super) fn new(id: u64, target: KeyInfo, chat: Option<bool>, web: Option<web::Flow>) -> Self {
        Self { id, target, chat, web, typing: None, pending: None, checking: None, ended: false, resume: None }
    }

    pub fn ended(&self) -> bool {
        self.ended
    }

    pub fn target(&self) -> &KeyInfo {
        &self.target
    }

    pub fn chat(&self) -> Option<bool> {
        self.chat
    }

    pub fn typing(&self) -> Option<Typing> {
        self.typing
    }

    /// A key waits for a choice (save anyway, or whether chat uses it).
    pub fn has_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// A check is in flight.
    pub fn checking(&self) -> bool {
        self.checking.is_some()
    }

    /// A `/web` setup waits inside the flow.
    pub fn holds_web(&self) -> bool {
        self.web.is_some()
    }

    /// What the flow leaves when another displaces it: the setup that waits in it is told no.
    pub(super) fn left(self) -> Vec<Effect> {
        self.web.map_or_else(Vec::new, web::Flow::left)
    }

    /// Says where to get a key, then offers the ways to give one.
    pub(super) fn start(&self) -> Vec<Effect> {
        let t = &self.target;
        let mut fx = Vec::new();
        if !t.key_url.is_empty() {
            fx.push(Effect::Notice(format!("{} API keys: create one at {}", t.label, t.key_url)));
        }
        let mut rows = vec![row("Paste a key", "shown as bullets", KeyOption::Paste)];
        if t.env_set {
            rows.push(row(format!("Use ${}", t.env_hint), "already set", KeyOption::Env(t.env_hint.clone())));
        }
        rows.push(row("Use a command", "a command that prints the key", KeyOption::Command));
        fx.push(Effect::Screen(Screen::KeyChoice {
            title: format!("{} API key", t.label),
            provider: t.id.clone(),
            rows,
        }));
        fx
    }

    /// What the picker chose.
    pub(super) fn choice(&mut self, choice: KeyOption, keys: &Keymap) -> Vec<Effect> {
        let label = &self.target.label;
        match choice {
            KeyOption::Paste => {
                self.typing = Some(Typing::Key);
                vec![
                    Effect::Mask,
                    Effect::Notice(format!(
                        "paste the {label} key and press {} ({} cancels)",
                        keys.label(&SUBMIT),
                        keys.label(&WIZARD_CANCEL)
                    )),
                ]
            }
            KeyOption::Command => {
                self.typing = Some(Typing::Command);
                vec![
                    Effect::Lock,
                    Effect::Notice(format!(
                        "type the command that prints the key and press {} ({} cancels)",
                        keys.label(&SUBMIT),
                        keys.label(&WIZARD_CANCEL)
                    )),
                ]
            }
            KeyOption::Env(name) => match KeyChoice::env(&name) {
                Ok(choice) => self.check(choice),
                Err(e) => vec![Effect::Error(e)],
            },
            KeyOption::SaveAnyway => match self.pending.take() {
                Some(held) => self.confirm(held),
                None => self.cancel(),
            },
            KeyOption::Chat(on) => match self.pending.take() {
                Some(held) => self.save(held, Some(on)),
                None => set_chat(&self.target, on),
            },
            KeyOption::Cancel => self.cancel(),
            KeyOption::Replace | KeyOption::SignIn | KeyOption::SignOut | KeyOption::Forget => Vec::new(),
        }
    }

    /// Enter in the masked or command input: the text becomes a choice and is checked.
    pub(super) fn text(&mut self, text: &str) -> Vec<Effect> {
        let text = text.trim();
        let Some(typing) = self.typing.filter(|_| !text.is_empty()) else { return Vec::new() };
        let choice = match typing {
            Typing::Command => KeyChoice::command(text),
            Typing::Key => Ok(KeyChoice::literal(text)),
        };
        match choice {
            Ok(choice) => {
                self.typing = None;
                let mut fx = vec![Effect::Unlock];
                fx.extend(self.check(choice));
                fx
            }
            Err(e) => vec![Effect::Error(e)],
        }
    }

    /// Asks the provider whether the key works. Nothing is saved yet.
    fn check(&mut self, choice: KeyChoice) -> Vec<Effect> {
        self.checking = Some(choice.clone());
        let args = Args::of(&(self.target.id.clone(), choice));
        vec![
            Effect::Notice(format!("checking the key with {}…", self.target.label)),
            Effect::HostCall { tag: Tag::owned(self.id, CHECK), name: CHECK_KEY, args },
        ]
    }

    pub(super) fn reply(&mut self, tag: Tag, r: Result<Value, String>) -> Vec<Effect> {
        if tag.flow != self.id || tag.step != CHECK {
            return Vec::new();
        }
        let Some(entry) = self.checking.take() else { return Vec::new() };
        let label = self.target.label.clone();
        match decode::<Check>(r) {
            Ok(Check::Valid) => self.confirm(entry),
            Ok(Check::Unchecked) => {
                let mut fx = vec![Effect::Notice(format!(
                    "saved without checking: {label} has no free way to test a key; a bad key shows on the first search"
                ))];
                fx.extend(self.confirm(entry));
                fx
            }
            Ok(Check::Rejected(m)) => {
                self.end(Some(false));
                vec![Effect::Error(format!("{m}. Nothing was saved; /login to try another key"))]
            }
            Ok(Check::Unreachable(m)) => {
                self.pending = Some(entry);
                vec![
                    Effect::Notice(format!("{m}; the key is not confirmed")),
                    Effect::Screen(Screen::KeyChoice {
                        title: format!("{label} did not answer"),
                        provider: self.target.id.clone(),
                        rows: vec![
                            row("Save anyway", "use the key without checking it", KeyOption::SaveAnyway),
                            row("Cancel", "nothing is saved", KeyOption::Cancel),
                        ],
                    }),
                ]
            }
            Err(e) => {
                self.end(Some(false));
                vec![Effect::Error(e)]
            }
        }
    }

    /// A key that works is saved, after asking whether chat uses it when the user has not said.
    fn confirm(&mut self, entry: KeyChoice) -> Vec<Effect> {
        if !(self.target.asks_chat && self.chat.is_none()) {
            return self.save(entry, None);
        }
        self.pending = Some(entry);
        vec![Effect::Screen(Screen::KeyChoice {
            title: format!("Use this {} key for chat models?", self.target.label),
            provider: self.target.id.clone(),
            rows: chat_rows(&self.target, None),
        })]
    }

    /// `chat` is what the user just chose, if anything; the flow's earlier choice stands otherwise. The
    /// flow ends here: the answer of the call outlives it.
    fn save(&mut self, choice: KeyChoice, chat: Option<bool>) -> Vec<Effect> {
        let t = &self.target;
        let routes = match t.kind {
            // A search-only key has no chat flag; Baseten's only use is chat.
            TargetKind::Search => None,
            // A custom endpoint's key is for chat and nothing else.
            TargetKind::Custom => Some(true),
            TargetKind::Provider if !t.asks_chat => Some(true),
            // Never left unset: an unset flag would route chat.
            TargetKind::Provider => Some(chat.or(self.chat).unwrap_or(false)),
        };
        let (done, refresh) = match t.kind {
            TargetKind::Provider => {
                let notice = t.saved.as_ref().map(|s| if routes == Some(true) { &s.chat } else { &s.gateway });
                (notice.cloned().unwrap_or_default(), true)
            }
            TargetKind::Search => (format!("saved the {} key", t.label), false),
            TargetKind::Custom => (format!("saved the {} key; {}/* models use it.", t.label, t.id), true),
        };
        let note = Saved { label: t.label.clone(), done, refresh, web: self.web.is_some() };
        let args = Args::of(&(t.id.clone(), choice, routes));
        self.end(None);
        vec![Effect::HostCall {
            tag: Tag::unowned(SAVE).noted(&serde_json::to_string(&note).unwrap_or_default()),
            name: SAVE_KEY,
            args,
        }]
    }

    /// Ends the flow without saving. A setup that waits in it resumes.
    pub(super) fn cancel(&mut self) -> Vec<Effect> {
        let mut fx = Vec::new();
        if self.typing.is_some() {
            fx.push(Effect::Unlock);
        }
        fx.push(Effect::Notice("cancelled; no key was saved".into()));
        self.end(Some(false));
        fx
    }

    /// The picker the flow showed is gone and nothing else holds it: the flow ends, unless it is typing
    /// or checking.
    pub(super) fn sync(&mut self, picker_open: bool) {
        if self.typing.is_none() && self.checking.is_none() && !picker_open {
            self.end(Some(false));
        }
    }

    fn end(&mut self, resume: Option<bool>) {
        self.ended = true;
        self.resume = resume;
        self.pending = None;
        self.checking = None;
    }
}

/// Whether chat models use the stored key: a call that needs no flow.
pub(super) fn set_chat(target: &KeyInfo, on: bool) -> Vec<Effect> {
    let note = Chat { id: target.id.clone(), label: target.label.clone(), on };
    vec![Effect::HostCall {
        tag: Tag::unowned(CHAT).noted(&serde_json::to_string(&note).unwrap_or_default()),
        name: SET_CHAT,
        args: Args::of(&(target.id.clone(), on)),
    }]
}

/// The answer to a call no flow owns, and how a `/web` setup that waited on a save resumes.
pub(super) fn account_reply(step: u32, note: &str, r: Result<Value, String>) -> (Vec<Effect>, Option<bool>) {
    match step {
        SAVE => {
            let Ok(n) = serde_json::from_str::<Saved>(note) else { return (Vec::new(), None) };
            match decode::<()>(r) {
                Ok(()) => {
                    let mut fx = Vec::new();
                    if !n.done.is_empty() {
                        fx.push(Effect::Notice(n.done));
                    }
                    if n.refresh {
                        fx.push(Effect::RefreshModel);
                    }
                    (fx, n.web.then_some(true))
                }
                Err(e) => {
                    (vec![Effect::Error(format!("could not save the {} key: {e}", n.label))], n.web.then_some(false))
                }
            }
        }
        CHAT => {
            let Ok(Chat { id, label, on }) = serde_json::from_str::<Chat>(note) else { return (Vec::new(), None) };
            let fx = match decode::<bool>(r) {
                Ok(true) => {
                    let msg = if on {
                        format!("{id}/* models now use your API key (billed per token) instead of the gateway.")
                    } else {
                        format!("{id}/* chat models go through the gateway again; the key stays for web search")
                    };
                    vec![Effect::Notice(msg), Effect::RefreshModel]
                }
                Ok(false) => vec![Effect::Notice(format!("no {label} key is stored"))],
                Err(e) => vec![Effect::Error(format!("could not update the {label} key: {e}"))],
            };
            (fx, None)
        }
        _ => (Vec::new(), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::{FlowSlot, Held};
    use crate::host::keys::SavedNotice;
    use serde_json::json;

    struct Nothing;

    impl Held for Nothing {
        fn displaced(self) -> Vec<Effect> {
            Vec::new()
        }

        fn owns_screen(&self) -> bool {
            false
        }
    }

    fn info(id: &str, kind: TargetKind) -> KeyInfo {
        KeyInfo {
            id: id.into(),
            label: id.to_uppercase(),
            env_hint: format!("{}_KEY", id.to_uppercase()),
            key_url: "https://keys.example".into(),
            kind,
            keyless: false,
            asks_chat: false,
            env_set: false,
            stored_chat: None,
            providers_path: "/p/providers.toml".into(),
            saved: (kind == TargetKind::Provider)
                .then(|| SavedNotice { chat: format!("{id} chat notice"), gateway: format!("{id} gateway notice") }),
        }
    }

    fn call(fx: &[Effect], name: &str) -> (Tag, Value) {
        fx.iter()
            .find_map(|e| match e {
                Effect::HostCall { tag, name: n, args } if *n == name => Some((tag.clone(), args.0.clone())),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no {name} call in {fx:?}"))
    }

    fn rows(fx: &[Effect]) -> Vec<KeyOption> {
        fx.iter()
            .find_map(|e| match e {
                Effect::Screen(Screen::KeyChoice { rows, .. }) => Some(rows.iter().map(|r| r.option.clone()).collect()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no picker in {fx:?}"))
    }

    fn started(t: KeyInfo) -> (FlowSlot<Nothing>, Vec<Effect>) {
        let mut slot = FlowSlot::Idle;
        let fx = slot.begin_key(1, t, None, false);
        (slot, fx)
    }

    /// Pastes `key` and answers the check with `check`.
    fn typed(slot: &mut FlowSlot<Nothing>, key: &str, check: Check) -> Vec<Effect> {
        slot.key_choice(info("x", TargetKind::Search), KeyOption::Paste, &Keymap::defaults());
        let fx = slot.key_text(key);
        let (tag, args) = call(&fx, CHECK_KEY);
        assert_eq!(fx[0], Effect::Unlock);
        assert_eq!(args[1], serde_json::to_value(KeyChoice::literal(key)).unwrap());
        slot.reply(tag, Ok(serde_json::to_value(check).unwrap()))
    }

    #[test]
    fn the_flow_says_where_to_get_a_key_and_offers_the_ways_to_give_one() {
        let (_, fx) = started(info("exa", TargetKind::Search));
        assert_eq!(fx[0], Effect::Notice("EXA API keys: create one at https://keys.example".into()));
        assert_eq!(rows(&fx), [KeyOption::Paste, KeyOption::Command]);
        let mut t = info("exa", TargetKind::Search);
        t.env_set = true;
        let (_, fx) = started(t);
        assert_eq!(rows(&fx), [KeyOption::Paste, KeyOption::Env("EXA_KEY".into()), KeyOption::Command]);
    }

    #[test]
    fn a_pasted_key_is_checked_and_saved_and_the_flow_ends_with_the_notice() {
        let (mut slot, _) = started(info("exa", TargetKind::Search));
        let fx = slot.key_choice(info("exa", TargetKind::Search), KeyOption::Paste, &Keymap::defaults());
        assert_eq!(fx[0], Effect::Mask);
        assert_eq!(slot.key().and_then(Flow::typing), Some(Typing::Key));
        let fx = slot.key_text("  secret-1  ");
        assert_eq!(&fx[..2], [Effect::Unlock, Effect::Notice("checking the key with EXA…".into())]);
        let (tag, args) = call(&fx, CHECK_KEY);
        assert_eq!(args, json!(["exa", serde_json::to_value(KeyChoice::literal("secret-1")).unwrap()]));
        assert!(!format!("{fx:?}").contains("secret-1"), "Debug shows no key");
        assert!(slot.key().is_some_and(Flow::checking));
        let fx = slot.reply(tag, Ok(json!("Valid")));
        let (tag, args) = call(&fx, SAVE_KEY);
        assert_eq!(args[0], json!("exa"));
        assert_eq!(args[2], Value::Null, "a search key has no chat flag");
        assert!(slot.key().is_none(), "the flow ended with the save");
        let fx = slot.reply(tag, Ok(Value::Null));
        assert_eq!(fx, [Effect::Notice("saved the EXA key".into())]);
    }

    #[test]
    fn an_empty_line_is_not_taken_and_a_bad_command_keeps_the_input_open() {
        let (mut slot, _) = started(info("exa", TargetKind::Search));
        slot.key_choice(info("exa", TargetKind::Search), KeyOption::Command, &Keymap::defaults());
        assert!(slot.key_text("   ").is_empty());
        let fx = slot.key_text("!");
        assert_eq!(fx, [Effect::Error("a reference is `$ENV_NAME` or `!command`".into())]);
        assert_eq!(slot.key().and_then(Flow::typing), Some(Typing::Command), "still typing");
        let fx = slot.key_text("pass show exa");
        assert_eq!(call(&fx, CHECK_KEY).1[1], json!({ "Command": "pass show exa" }));
    }

    #[test]
    fn a_rejected_key_ends_the_flow_and_is_never_saved() {
        let (mut slot, _) = started(info("exa", TargetKind::Search));
        let fx = typed(&mut slot, "k", Check::Rejected("refused".into()));
        assert_eq!(fx, [Effect::Error("refused. Nothing was saved; /login to try another key".into())]);
        assert!(slot.key().is_none());
    }

    #[test]
    fn an_unreachable_provider_offers_save_anyway_and_holds_the_key() {
        let (mut slot, _) = started(info("exa", TargetKind::Search));
        let fx = typed(&mut slot, "k", Check::Unreachable("down".into()));
        assert_eq!(fx[0], Effect::Notice("down; the key is not confirmed".into()));
        assert_eq!(rows(&fx), [KeyOption::SaveAnyway, KeyOption::Cancel]);
        assert!(slot.key().is_some_and(Flow::has_pending));
        let fx = slot.key_choice(info("exa", TargetKind::Search), KeyOption::SaveAnyway, &Keymap::defaults());
        assert_eq!(call(&fx, SAVE_KEY).1[1], serde_json::to_value(KeyChoice::literal("k")).unwrap());
        assert!(slot.key().is_none());
    }

    #[test]
    fn an_unchecked_key_says_so_and_is_saved() {
        let (mut slot, _) = started(info("exa", TargetKind::Search));
        let fx = typed(&mut slot, "k", Check::Unchecked);
        assert!(matches!(&fx[0], Effect::Notice(t) if t.starts_with("saved without checking: EXA")));
        call(&fx, SAVE_KEY);
    }

    #[test]
    fn a_provider_that_asks_about_chat_asks_before_it_saves() {
        let mut t = info("anthropic", TargetKind::Provider);
        t.asks_chat = true;
        let (mut slot, _) = started(t.clone());
        let fx = typed(&mut slot, "k", Check::Valid);
        assert_eq!(rows(&fx), [KeyOption::Chat(true), KeyOption::Chat(false)]);
        let fx = slot.key_choice(t.clone(), KeyOption::Chat(true), &Keymap::defaults());
        let (tag, args) = call(&fx, SAVE_KEY);
        assert_eq!(args[2], json!(true));
        let fx = slot.reply(tag, Ok(Value::Null));
        assert_eq!(fx, [Effect::Notice("anthropic chat notice".into()), Effect::RefreshModel]);

        let (mut slot, _) = started(t.clone());
        typed(&mut slot, "k", Check::Valid);
        let fx = slot.key_choice(t, KeyOption::Chat(false), &Keymap::defaults());
        let (tag, args) = call(&fx, SAVE_KEY);
        assert_eq!(args[2], json!(false));
        assert_eq!(slot.reply(tag, Ok(Value::Null))[0], Effect::Notice("anthropic gateway notice".into()));
    }

    #[test]
    fn a_provider_that_does_not_ask_routes_chat_and_a_custom_endpoint_says_its_models_use_it() {
        let (mut slot, _) = started(info("baseten", TargetKind::Provider));
        let fx = typed(&mut slot, "k", Check::Valid);
        let (tag, args) = call(&fx, SAVE_KEY);
        assert_eq!(args[2], json!(true));
        assert_eq!(slot.reply(tag, Ok(Value::Null))[0], Effect::Notice("baseten chat notice".into()));

        let (mut slot, _) = started(info("lab", TargetKind::Custom));
        let fx = typed(&mut slot, "k", Check::Valid);
        let (tag, _) = call(&fx, SAVE_KEY);
        let fx = slot.reply(tag, Ok(Value::Null));
        assert_eq!(fx, [Effect::Notice("saved the LAB key; lab/* models use it.".into()), Effect::RefreshModel]);
    }

    #[test]
    fn a_failed_save_is_an_error() {
        let (mut slot, _) = started(info("exa", TargetKind::Search));
        let fx = typed(&mut slot, "k", Check::Valid);
        let (tag, _) = call(&fx, SAVE_KEY);
        let fx = slot.reply(tag, Err("disk full".into()));
        assert_eq!(fx, [Effect::Error("could not save the EXA key: disk full".into())]);
    }

    #[test]
    fn a_late_check_of_another_flow_is_dropped() {
        let (mut slot, _) = started(info("exa", TargetKind::Search));
        slot.key_choice(info("exa", TargetKind::Search), KeyOption::Paste, &Keymap::defaults());
        let fx = slot.key_text("k");
        let (tag, _) = call(&fx, CHECK_KEY);
        slot.begin(Nothing);
        assert!(slot.reply(tag, Ok(json!("Valid"))).is_empty());
        assert!(slot.key().is_none());
    }

    #[test]
    fn escape_while_typing_unlocks_and_says_nothing_was_saved() {
        let (mut slot, _) = started(info("exa", TargetKind::Search));
        slot.key_choice(info("exa", TargetKind::Search), KeyOption::Paste, &Keymap::defaults());
        let fx = slot.key_cancel();
        assert_eq!(fx, [Effect::Unlock, Effect::Notice("cancelled; no key was saved".into())]);
        assert!(slot.key().is_none());
        assert_eq!(slot.key_cancel(), [Effect::Notice("cancelled".into())], "no flow: only a word");
    }

    #[test]
    fn the_flow_ends_when_its_picker_is_gone_unless_it_is_typing_or_checking() {
        let (mut slot, _) = started(info("exa", TargetKind::Search));
        assert!(slot.key_sync(true).is_empty() && slot.key().is_some(), "the picker is still open");
        slot.key_choice(info("exa", TargetKind::Search), KeyOption::Paste, &Keymap::defaults());
        slot.key_sync(false);
        assert!(slot.key().is_some(), "typing keeps it");
        slot.key_text("k");
        slot.key_sync(false);
        assert!(slot.key().is_some(), "a check in flight keeps it");
        let (mut slot, _) = started(info("exa", TargetKind::Search));
        slot.key_sync(false);
        assert!(slot.key().is_none());
    }

    #[test]
    fn a_web_setup_waits_inside_and_resumes_with_how_the_key_went() {
        use crate::host::web::WebState;
        let begin = || {
            let mut slot: FlowSlot<Nothing> = FlowSlot::Idle;
            slot.begin_web(5, WebState::default());
            slot.web_show();
            let fx = slot.begin_key(1, info("exa", TargetKind::Search), Some(false), true);
            assert!(fx.iter().all(|e| *e != Effect::WebSetupDone(false)), "the setup is kept, not released");
            assert!(slot.web().is_none() && slot.key().is_some_and(Flow::holds_web));
            slot
        };
        let mut slot = begin();
        let fx = slot.key_cancel();
        assert!(slot.key().is_none() && slot.web().is_some(), "the setup is the flow again");
        assert_eq!(fx[0], Effect::Notice("cancelled; no key was saved".into()));

        let mut slot = begin();
        let fx = typed(&mut slot, "k", Check::Valid);
        let (tag, _) = call(&fx, SAVE_KEY);
        assert!(slot.web().is_some(), "the setup waits for the save's answer");
        let fx = slot.reply(tag, Ok(Value::Null));
        assert_eq!(fx[0], Effect::Notice("saved the EXA key".into()));
        assert!(fx.len() > 1, "the setup moves on: {fx:?}");

        let mut slot = begin();
        assert_eq!(slot.begin(Nothing), [Effect::WebSetupDone(false)], "displacing the key flow releases the setup");
    }

    #[test]
    fn a_stored_chat_key_offers_a_menu_and_a_keyless_endpoint_takes_none() {
        let mut t = info("openai", TargetKind::Provider);
        t.asks_chat = true;
        t.stored_chat = Some(true);
        let Offer::Show(fx) = offer(&t) else { panic!("no menu") };
        assert_eq!(rows(&fx), [KeyOption::Chat(true), KeyOption::Chat(false), KeyOption::Replace, KeyOption::Cancel]);
        let Effect::Screen(Screen::KeyChoice { rows: r, .. }) = &fx[0] else { panic!() };
        assert_eq!(r[0].detail, "current");
        t.stored_chat = None;
        assert!(matches!(offer(&t), Offer::Start));
        let mut k = info("lab", TargetKind::Custom);
        k.keyless = true;
        let Offer::Show(fx) = offer(&k) else { panic!("no notice") };
        assert!(matches!(&fx[0], Effect::Notice(t) if t.contains("takes no key") && t.contains("/p/providers.toml")));
    }

    #[test]
    fn choosing_chat_use_with_no_key_pending_updates_the_stored_one() {
        let mut slot: FlowSlot<Nothing> = FlowSlot::Idle;
        let mut t = info("openai", TargetKind::Provider);
        t.asks_chat = true;
        let fx = slot.key_choice(t, KeyOption::Chat(true), &Keymap::defaults());
        let (tag, args) = call(&fx, SET_CHAT);
        assert_eq!(args, json!(["openai", true]));
        let fx = slot.reply(tag.clone(), Ok(json!(true)));
        assert_eq!(
            fx,
            [
                Effect::Notice(
                    "openai/* models now use your API key (billed per token) instead of the gateway.".into()
                ),
                Effect::RefreshModel
            ]
        );
        assert_eq!(slot.reply(tag.clone(), Ok(json!(false))), [Effect::Notice("no OPENAI key is stored".into())]);
        assert_eq!(
            slot.reply(tag, Err("locked".into())),
            [Effect::Error("could not update the OPENAI key: locked".into())]
        );
        assert_eq!(
            slot.key_choice(info("x", TargetKind::Search), KeyOption::Cancel, &Keymap::defaults()),
            [Effect::Notice("cancelled".into())]
        );
    }
}
