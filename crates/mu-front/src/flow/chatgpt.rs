//! Sign in with ChatGPT in the slot: the browser flow with its pasted-redirect fallback, and the
//! account management that follows it (sign out, forget, revoke), which is plain host calls. The
//! sign-in itself runs on the host; this drives it and says what to show.
//!
//! A call the flow owns comes back to it under its client id. The host mints the sign-in's id and answers
//! the start with it: its pushes and the calls after the start name that id. A call that outlives the flow
//! (the save after it ended, the sign-out and what follows it) is `Tag::unowned`, and `account_reply`
//! answers it.

use super::{Args, Effect, Held, Minted, Tag};
use crate::host::chatgpt::{
    CHATGPT_CANCEL, CHATGPT_FORGET, CHATGPT_PASTE, CHATGPT_REVOKE, CHATGPT_SAVE, CHATGPT_SIGN_OUT, CHATGPT_START,
    Flow as FlowId, Gone, Paste, Revoke, Saved,
};
use crate::host::decode;
use crate::keymap::{Keymap, SUBMIT, WIZARD_CANCEL};
use crate::open::OpenUrl;
use mu_base::chatgpt::{AUTH_BASE, PROVIDER_ID, USAGE_URL};
use serde_json::Value;

const START: u32 = 1;
const PASTE: u32 = 2;

/// The steps of calls no flow owns.
pub const ACCOUNT_STEPS: std::ops::Range<u32> = 10..20;
const SAVE: u32 = 10;
const SIGN_OUT: u32 = 11;
const FORGET: u32 = 12;
const REVOKE: u32 = 13;
const CANCEL: u32 = 14;

/// A sign-in waiting for the browser's callback or for the redirect URL typed into the composer.
/// The composer is locked to that input until the flow ends.
pub struct Flow {
    /// Tells a late reply from the current flow's; the client counts its sign-ins.
    pub id: u64,
    /// The id the host minted for this sign-in, once its start answered.
    minted: Minted,
    /// Esc came before the start answered: the cancel goes out when it does.
    cancelled: bool,
    ended: bool,
}

impl Flow {
    pub fn new(id: u64) -> Self {
        Self { id, minted: Minted::default(), cancelled: false, ended: false }
    }

    pub fn ended(&self) -> bool {
        self.ended
    }

    /// Locks the composer and asks the host to start. The flow is live before the host answers: its URL
    /// can arrive ahead of the reply.
    pub(super) fn start(&self) -> Vec<Effect> {
        vec![
            Effect::Lock,
            Effect::HostCall { tag: Tag::owned(self.id, START), name: CHATGPT_START, args: Args::of(&()) },
        ]
    }

    pub(super) fn reply(&mut self, tag: Tag, r: Result<Value, String>) -> Vec<Effect> {
        if tag.flow != self.id {
            return Vec::new();
        }
        match tag.step {
            START => match decode::<FlowId>(r) {
                Ok(FlowId { flow }) => self.started(flow),
                Err(_) if self.cancelled => {
                    self.ended = true;
                    Vec::new()
                }
                Err(e) => {
                    self.ended = true;
                    vec![Effect::Unlock, Effect::Error(format!("could not start the ChatGPT sign-in: {e}"))]
                }
            },
            PASTE => match decode::<()>(r) {
                Err(e) => vec![Effect::Error(e)],
                Ok(()) => Vec::new(),
            },
            _ => Vec::new(),
        }
    }

    /// The host named the sign-in: a cancel made meanwhile goes now, else what the host pushed meanwhile is shown.
    fn started(&mut self, flow: u64) -> Vec<Effect> {
        let held = self.minted.set(flow);
        if self.cancelled {
            self.ended = true;
            return vec![cancel_call(flow)];
        }
        let mut fx = vec![Effect::Notice("signing in with ChatGPT…".into())];
        for h in held {
            fx.extend(self.take(h));
        }
        fx
    }

    fn take(&mut self, held: Held) -> Vec<Effect> {
        match held {
            Held::Fx(fx) => fx,
            Held::Done(r) => self.done(r),
        }
    }

    fn push(&mut self, host: u64, held: Held) -> Vec<Effect> {
        if self.cancelled {
            return Vec::new();
        }
        match self.minted.arrive(host, held) {
            Some(held) => self.take(held),
            None => Vec::new(),
        }
    }

    /// The authorization link: opened when it is on the sign-in's own host, and shown with how to
    /// finish by hand.
    pub(super) fn url(&mut self, host: u64, url: &str, keys: &Keymap) -> Vec<Effect> {
        let host_name = AUTH_BASE.strip_prefix("https://");
        let fx = vec![
            Effect::OpenUrl {
                url: OpenUrl::new(url, host_name),
                refused: "the sign-in link is not on the ChatGPT sign-in host, so no browser was opened".into(),
            },
            Effect::Notice(format!(
                "A browser should open to sign in with ChatGPT. If it does not, open this link:\n{url}\n\
                 If the browser can't reach this machine, paste the final redirect URL here and press {} ({} cancels).",
                keys.label(&SUBMIT),
                keys.label(&WIZARD_CANCEL)
            )),
        ];
        self.push(host, Held::Fx(fx))
    }

    /// A line the waiting sign-in reports.
    pub(super) fn notice(&mut self, host: u64, text: &str) -> Vec<Effect> {
        self.push(host, Held::Fx(vec![Effect::Notice(text.to_string())]))
    }

    /// The sign-in's end, pushed by the host.
    pub(super) fn finished(&mut self, host: u64, r: Result<(), String>) -> Vec<Effect> {
        self.push(host, Held::Done(r))
    }

    /// Enter in the redirect-URL input: the host takes the text.
    pub(super) fn paste(&self, text: String) -> Vec<Effect> {
        match self.minted.id() {
            Some(flow) if !self.cancelled => vec![
                Effect::HostCall {
                    tag: Tag::owned(self.id, PASTE),
                    name: CHATGPT_PASTE,
                    args: Args::of(&Paste { flow, text }),
                },
                Effect::Notice("checking the redirect URL…".into()),
            ],
            _ => vec![Effect::Notice("the sign-in is still starting; paste the redirect URL again in a moment".into())],
        }
    }

    /// Esc while the sign-in waits: the flow ends, and its late result is ignored.
    pub(super) fn cancel(&mut self) -> Vec<Effect> {
        if self.cancelled {
            return Vec::new();
        }
        let notice = Effect::Notice("sign-in cancelled; nothing changed".into());
        match self.minted.id() {
            Some(flow) => {
                self.ended = true;
                vec![cancel_call(flow), Effect::Unlock, notice]
            }
            None => {
                self.cancelled = true;
                vec![Effect::Unlock, notice]
            }
        }
    }

    /// The sign-in ended: a finished one is saved by the host, by the same rules as `mu auth login`.
    fn done(&mut self, r: Result<(), String>) -> Vec<Effect> {
        self.ended = true;
        let mut fx = vec![Effect::Unlock];
        match (r, self.minted.id()) {
            (Ok(()), Some(flow)) => fx.push(Effect::HostCall {
                tag: Tag::unowned(SAVE),
                name: CHATGPT_SAVE,
                args: Args::of(&FlowId { flow }),
            }),
            (Ok(()), None) => {}
            (Err(e), _) => fx.push(Effect::Error(format!(
                "ChatGPT sign-in did not finish: {e}. Nothing was saved; /login to try again"
            ))),
        }
        fx
    }
}

fn cancel_call(flow: u64) -> Effect {
    Effect::HostCall { tag: Tag::unowned(CANCEL), name: CHATGPT_CANCEL, args: Args::of(&FlowId { flow }) }
}

/// Drops the tokens now; the host keeps them for `revoke`.
pub fn sign_out() -> Vec<Effect> {
    vec![Effect::HostCall { tag: Tag::unowned(SIGN_OUT), name: CHATGPT_SIGN_OUT, args: Args::of(&()) }]
}

/// Forgets the registration, so the sign-in that follows may be another ChatGPT account.
pub fn forget() -> Vec<Effect> {
    vec![Effect::HostCall { tag: Tag::unowned(FORGET), name: CHATGPT_FORGET, args: Args::of(&()) }]
}

/// Revokes a dropped sign-in's refresh token in the background.
pub fn revoke(revoke: Option<u64>) -> Vec<Effect> {
    match revoke {
        Some(revoke) => vec![Effect::HostCall {
            tag: Tag::unowned(REVOKE),
            name: CHATGPT_REVOKE,
            args: Args::of(&Revoke { revoke }),
        }],
        None => Vec::new(),
    }
}

/// The answer to a call no flow owns.
pub(super) fn account_reply(step: u32, r: Result<Value, String>) -> Vec<Effect> {
    match step {
        SAVE => saved(decode(r)),
        SIGN_OUT => match decode::<Option<Gone>>(r) {
            Ok(Some(account)) => {
                let mut fx = vec![
                    Effect::Notice(format!(
                        "signed out of ChatGPT ({}); {PROVIDER_ID}/* models stop running until you sign in again",
                        account.label
                    )),
                    Effect::RefreshModel,
                ];
                fx.extend(revoke(account.revoke));
                fx
            }
            Ok(None) => vec![Effect::Notice("not signed in with ChatGPT".into())],
            Err(e) => vec![Effect::Error(format!("could not sign out of ChatGPT: {e}"))],
        },
        FORGET => match decode::<Option<Gone>>(r) {
            Ok(account) => {
                let mut fx = Vec::new();
                if let Some(account) = account {
                    fx.push(Effect::Notice(format!(
                        "forgot the ChatGPT registration ({}); the next sign-in may use another ChatGPT account. The old app stays listed under your ChatGPT settings, apps, until you disconnect it there",
                        account.label
                    )));
                    fx.push(Effect::RefreshModel);
                    fx.extend(revoke(account.revoke));
                }
                fx.push(Effect::SignIn);
                fx
            }
            Err(e) => vec![Effect::Error(format!("could not forget the ChatGPT registration: {e}"))],
        },
        REVOKE => match decode::<()>(r) {
            Err(m) => vec![Effect::Notice(format!(
                "could not confirm that ChatGPT revoked the sign-in ({m}); disconnect mu under your ChatGPT settings, apps"
            ))],
            Ok(()) => Vec::new(),
        },
        _ => Vec::new(),
    }
}

fn saved(r: Result<Saved, String>) -> Vec<Effect> {
    let saved = match r {
        Ok(s) => s,
        Err(m) => return vec![Effect::Error(m)],
    };
    let mut fx = vec![Effect::RefreshModel];
    if !saved.plan_usage {
        fx.push(Effect::Error(format!(
            "signed in as {}, but plan usage is not enabled for this sign-in, so {PROVIDER_ID}/* models cannot run yet. /login again and approve the plan permission",
            saved.label
        )));
        return fx;
    }
    fx.push(Effect::Notice(format!(
        "signed in as {}; {PROVIDER_ID}/* models now run on your ChatGPT plan",
        saved.label
    )));
    if saved.welcome {
        fx.push(Effect::Notice(format!("You're using your ChatGPT plan. Manage usage: {USAGE_URL}")));
    }
    fx
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::FlowSlot;
    use serde_json::json;

    fn keys() -> Keymap {
        Keymap::defaults()
    }

    fn call(fx: &[Effect], name: &str) -> (Tag, serde_json::Value) {
        fx.iter()
            .find_map(|e| match e {
                Effect::HostCall { tag, name: n, args } if *n == name => Some((tag.clone(), args.0.clone())),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no {name} call in {fx:?}"))
    }

    /// Begins a sign-in whose start the host has not answered.
    fn begun(id: u64) -> (FlowSlot, Tag) {
        let mut slot = FlowSlot::Idle;
        let fx = slot.begin_chatgpt(id);
        assert_eq!(fx[0], Effect::Lock);
        let (tag, args) = call(&fx, CHATGPT_START);
        assert_eq!(args, Value::Null);
        (slot, tag)
    }

    /// A sign-in the host has started; its id is `host`.
    fn started_as(id: u64, host: u64) -> (FlowSlot, Tag) {
        let (mut slot, tag) = begun(id);
        assert_eq!(
            slot.reply(tag.clone(), Ok(json!({ "flow": host }))),
            [Effect::Notice("signing in with ChatGPT…".into())]
        );
        (slot, tag)
    }

    fn started(id: u64) -> (FlowSlot, Tag) {
        started_as(id, id)
    }

    #[test]
    fn a_sign_in_locks_the_composer_and_says_it_started() {
        let (mut slot, tag) = begun(1);
        assert_eq!(slot.reply(tag, Ok(json!({ "flow": 7 }))), [Effect::Notice("signing in with ChatGPT…".into())]);
        assert!(slot.chatgpt().is_some());
    }

    #[test]
    fn a_failed_start_ends_the_flow_and_unlocks() {
        let (mut slot, tag) = begun(1);
        let fx = slot.reply(tag, Err("no port".into()));
        assert_eq!(fx, [Effect::Unlock, Effect::Error("could not start the ChatGPT sign-in: no port".into())]);
        assert!(slot.chatgpt().is_none());
    }

    #[test]
    fn the_link_opens_on_the_sign_in_host_only() {
        let (mut slot, _) = started(1);
        let fx = slot.chatgpt_url(1, "https://auth.openai.com/authorize?x=1", &keys());
        let [Effect::OpenUrl { url, .. }, Effect::Notice(text)] = fx.as_slice() else { panic!("{fx:?}") };
        assert!(url.allowed() && text.contains("https://auth.openai.com/authorize?x=1"));
        let fx = slot.chatgpt_url(1, "https://evil.example/", &keys());
        let [Effect::OpenUrl { url, .. }, _] = fx.as_slice() else { panic!("{fx:?}") };
        assert!(!url.allowed());
    }

    #[test]
    fn a_push_that_comes_before_the_start_answer_is_shown_when_the_answer_names_its_sign_in() {
        let (mut slot, tag) = begun(1);
        assert!(slot.chatgpt_url(5, "https://auth.openai.com/a", &keys()).is_empty(), "held until the answer");
        let fx = slot.reply(tag, Ok(json!({ "flow": 5 })));
        assert_eq!(fx[0], Effect::Notice("signing in with ChatGPT…".into()));
        assert!(matches!(fx[1], Effect::OpenUrl { .. }), "{fx:?}");
    }

    #[test]
    fn a_late_push_of_another_sign_in_is_dropped() {
        let (mut slot, _) = started(2);
        assert!(slot.chatgpt_url(1, "https://auth.openai.com/old", &keys()).is_empty());
        assert!(slot.chatgpt_notice(1, "old").is_empty());
        assert!(slot.chatgpt_done(1, Err("old".into())).is_empty());
        assert_eq!(slot.chatgpt().map(|f| f.id), Some(2));
        assert_eq!(slot.chatgpt_notice(2, "now"), [Effect::Notice("now".into())]);
    }

    #[test]
    fn a_pasted_redirect_goes_to_the_host_under_the_flow() {
        let (mut slot, _) = started(3);
        let fx = slot.chatgpt_paste("http://localhost/cb?code=c".into());
        let (tag, args) = call(&fx, CHATGPT_PASTE);
        assert_eq!(tag.flow, 3);
        assert_eq!(args, json!({ "flow": 3, "text": "http://localhost/cb?code=c" }));
        assert!(!format!("{fx:?}").contains("code=c"), "Debug does not show the redirect");
        assert_eq!(slot.reply(tag, Err("bad".into())), [Effect::Error("bad".into())]);
    }

    #[test]
    fn a_paste_before_the_host_names_the_sign_in_is_refused_not_sent() {
        let (mut slot, _) = begun(4);
        let fx = slot.chatgpt_paste("http://localhost/cb?code=c".into());
        assert!(fx.iter().all(|e| !matches!(e, Effect::HostCall { .. })), "{fx:?}");
    }

    #[test]
    fn cancelling_tells_the_host_and_ignores_its_late_end() {
        let (mut slot, _) = started(1);
        let fx = slot.chatgpt_cancel();
        assert_eq!(call(&fx, CHATGPT_CANCEL).1, json!({ "flow": 1 }));
        assert_eq!(&fx[1..], [Effect::Unlock, Effect::Notice("sign-in cancelled; nothing changed".into())]);
        assert!(slot.chatgpt().is_none());
        assert!(slot.chatgpt_done(1, Err("cancelled".into())).is_empty());
    }

    #[test]
    fn a_cancel_before_the_start_answers_is_sent_when_it_does() {
        let (mut slot, tag) = begun(1);
        let fx = slot.chatgpt_cancel();
        assert_eq!(fx, [Effect::Unlock, Effect::Notice("sign-in cancelled; nothing changed".into())]);
        assert!(slot.chatgpt().is_some(), "the flow waits for the host's answer");
        let fx = slot.reply(tag, Ok(json!({ "flow": 9 })));
        assert_eq!(call(&fx, CHATGPT_CANCEL).1, json!({ "flow": 9 }));
        assert!(slot.chatgpt().is_none());
    }

    #[test]
    fn a_finished_sign_in_unlocks_and_is_saved_after_the_flow_ended() {
        let (mut slot, _) = started(1);
        let fx = slot.chatgpt_done(1, Ok(()));
        assert_eq!(fx[0], Effect::Unlock);
        let (tag, args) = call(&fx, CHATGPT_SAVE);
        assert_eq!(args, json!({ "flow": 1 }));
        assert!(slot.chatgpt().is_none());
        let saved = json!({ "label": "me@example.com", "plan_usage": true, "welcome": true });
        let fx = slot.reply(tag, Ok(saved));
        assert_eq!(fx[0], Effect::RefreshModel);
        assert_eq!(fx.len(), 3, "the notice and the welcome follow");
    }

    #[test]
    fn a_sign_in_without_plan_usage_is_an_error() {
        let saved = json!({ "label": "me@example.com", "plan_usage": false, "welcome": false });
        let fx = account_reply(SAVE, Ok(saved));
        assert!(
            matches!(fx.as_slice(), [Effect::RefreshModel, Effect::Error(m)] if m.contains("plan usage is not enabled"))
        );
    }

    #[test]
    fn a_failed_sign_in_says_nothing_was_saved() {
        let (mut slot, _) = started(1);
        let fx = slot.chatgpt_done(1, Err("denied".into()));
        assert!(matches!(&fx[1], Effect::Error(m) if m.contains("denied") && m.contains("Nothing was saved")));
    }

    #[test]
    fn signing_out_revokes_in_the_background() {
        let (tag, _) = call(&sign_out(), CHATGPT_SIGN_OUT);
        let gone = json!({ "label": "me@example.com", "revoke": 5 });
        let fx = account_reply(tag.step, Ok(gone));
        assert_eq!(fx[1], Effect::RefreshModel);
        assert_eq!(call(&fx, CHATGPT_REVOKE).1, json!({ "revoke": 5 }));
        assert_eq!(account_reply(tag.step, Ok(Value::Null)), [Effect::Notice("not signed in with ChatGPT".into())]);
    }

    #[test]
    fn forgetting_starts_a_sign_in_unless_one_waits() {
        let (tag, _) = call(&forget(), CHATGPT_FORGET);
        assert_eq!(account_reply(tag.step, Ok(Value::Null)), [Effect::SignIn]);
        let gone = json!({ "label": "me@example.com", "revoke": null });
        let fx = account_reply(tag.step, Ok(gone));
        assert!(matches!(fx.last(), Some(Effect::SignIn)) && fx.len() == 3);

        let (mut slot, _) = started(1);
        assert_eq!(slot.chatgpt_forget(), [Effect::SignIn], "a waiting sign-in is shown again");
    }

    #[test]
    fn an_unconfirmed_revoke_is_a_notice() {
        let fx = account_reply(REVOKE, Err("offline".into()));
        assert!(matches!(fx.as_slice(), [Effect::Notice(m)] if m.contains("offline")));
        assert!(account_reply(REVOKE, Ok(Value::Null)).is_empty());
    }

    #[test]
    fn displacing_a_waiting_sign_in_gives_the_composer_back() {
        let (mut slot, _) = started(1);
        assert_eq!(slot.put(FlowSlot::Idle), [Effect::Unlock]);
    }
}
