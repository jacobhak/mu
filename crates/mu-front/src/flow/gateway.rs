//! Signing in to a gateway plugin's provider in the slot. The program runs on the agent's host and its
//! steps come back pushed; this shows them on the ChatGPT sign-in's screen: the link, the prompts, the
//! notices, then the end. Answers and cancel go back as host calls.

use super::{Args, Effect, Tag};
use crate::host::decode;
use crate::host::gateway_login::{GATEWAY_LOGIN, GATEWAY_LOGIN_CANCEL, GATEWAY_LOGIN_INPUT, GatewayStep, Input};
use crate::host::models::REFRESH_SOURCE;
use crate::keymap::{Keymap, SUBMIT, WIZARD_CANCEL};
use crate::open::OpenUrl;
use mu_common::secret::Secret;
use serde_json::Value;

const START: u32 = 1;
const INPUT: u32 = 2;
/// The steps of calls no flow owns.
pub const ACCOUNT_STEPS: std::ops::Range<u32> = 60..70;
const CANCEL: u32 = 60;
const REFRESH: u32 = 61;

/// The answer to a call no flow owns: the gateway's models are read again after a sign-in.
pub(super) fn account_reply(step: u32, r: Result<Value, String>) -> Vec<Effect> {
    match step {
        REFRESH => {
            let said = match decode::<Option<String>>(r)
                .unwrap_or_else(|e| Some(format!("gateway models unavailable: {e}")))
            {
                None => "signed in; /model lists the gateway's models".to_string(),
                Some(why) => format!("signed in, but {why}"),
            };
            vec![Effect::Notice(said), Effect::RefreshCommands, Effect::RefreshModel]
        }
        _ => Vec::new(),
    }
}

/// A sign-in the agent's host runs. The composer is locked to its prompts until it ends.
pub struct Flow {
    /// Tells a late host reply from the current flow's.
    pub id: u64,
    ended: bool,
}

impl Flow {
    pub fn new(id: u64) -> Self {
        Self { id, ended: false }
    }

    pub fn ended(&self) -> bool {
        self.ended
    }

    /// Locks the composer and asks the host to start the program for `provider` (`None`: it asks which).
    pub(super) fn start(&self, provider: Option<String>) -> Vec<Effect> {
        let args = Args::of(&provider);
        vec![Effect::Lock, Effect::HostCall { tag: Tag::owned(self.id, START), name: GATEWAY_LOGIN, args }]
    }

    /// Displaced while it runs: the program is stopped, and the composer comes back.
    pub(super) fn left(&self) -> Vec<Effect> {
        if self.ended {
            return vec![Effect::Unlock];
        }
        vec![
            Effect::Unlock,
            Effect::HostCall { tag: Tag::unowned(CANCEL), name: GATEWAY_LOGIN_CANCEL, args: Args::of(&()) },
        ]
    }

    pub(super) fn reply(&mut self, tag: Tag, r: Result<Value, String>) -> Vec<Effect> {
        if tag.flow != self.id {
            return Vec::new();
        }
        match (tag.step, decode::<()>(r)) {
            (START, Ok(())) => vec![Effect::Notice("signing in…".into())],
            (START, Err(e)) => {
                self.ended = true;
                vec![Effect::Unlock, Effect::Error(format!("cannot start the sign-in: {e}"))]
            }
            (INPUT, Err(e)) => vec![Effect::Error(e)],
            _ => Vec::new(),
        }
    }

    /// One step the program pushed: the screen shows it, and the end releases the composer.
    pub(super) fn step(&mut self, step: GatewayStep, keys: &Keymap) -> Vec<Effect> {
        match step {
            GatewayStep::Url(url) => vec![
                Effect::OpenUrl {
                    url: OpenUrl::new(&url, None),
                    refused: "the sign-in link is not https, so no browser was opened".into(),
                },
                Effect::Notice(format!(
                    "A browser should open to sign in. If it does not, open this link:\n{url}\n\
                     If the program asks for a code, type it here and press {} ({} cancels).",
                    keys.label(&SUBMIT),
                    keys.label(&WIZARD_CANCEL)
                )),
            ],
            GatewayStep::Prompt { label, secret } => {
                let mask = if secret { Effect::Mask } else { Effect::Unmask };
                vec![mask, Effect::Prompt(label)]
            }
            GatewayStep::Notice(text) => vec![Effect::Notice(text)],
            GatewayStep::Done(Ok(())) => {
                self.ended = true;
                vec![
                    Effect::Unlock,
                    Effect::HostCall { tag: Tag::unowned(REFRESH), name: REFRESH_SOURCE, args: Args::of(&"gateway") },
                ]
            }
            GatewayStep::Done(Err(e)) => {
                self.ended = true;
                vec![Effect::Unlock, Effect::Error(e)]
            }
        }
    }

    /// Enter at a prompt: the answer goes to the program on the host.
    pub(super) fn text(&self, text: &str) -> Vec<Effect> {
        let args = Args::of(&Input { text: Secret::new(text.to_string()) });
        vec![Effect::HostCall { tag: Tag::owned(self.id, INPUT), name: GATEWAY_LOGIN_INPUT, args }]
    }

    /// Esc while the program runs: the flow ends, and the host stops it. Its late end is ignored.
    pub(super) fn cancel(&mut self) -> Vec<Effect> {
        self.ended = true;
        vec![
            Effect::HostCall { tag: Tag::unowned(CANCEL), name: GATEWAY_LOGIN_CANCEL, args: Args::of(&()) },
            Effect::Unlock,
            Effect::Notice("sign-in cancelled; nothing changed".into()),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::FlowSlot;
    use serde_json::json;

    fn call(fx: &[Effect], name: &str) -> (Tag, Value) {
        fx.iter()
            .find_map(|e| match e {
                Effect::HostCall { tag, name: n, args } if *n == name => Some((tag.clone(), args.0.clone())),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no {name} call in {fx:?}"))
    }

    fn started(id: u64, provider: Option<&str>) -> (FlowSlot, Tag) {
        let mut slot = FlowSlot::Idle;
        let fx = slot.begin_gateway(id, provider.map(str::to_string));
        assert_eq!(fx[0], Effect::Lock);
        let (tag, args) = call(&fx, GATEWAY_LOGIN);
        assert_eq!(args, json!(provider));
        (slot, tag)
    }

    #[test]
    fn a_start_that_fails_ends_the_flow_and_says_why() {
        let (mut slot, tag) = started(1, Some("anthropic"));
        let fx = slot.reply(tag, Err("no gateway: nothing installed".into()));
        assert_eq!(
            fx,
            [Effect::Unlock, Effect::Error("cannot start the sign-in: no gateway: nothing installed".into())]
        );
        assert!(slot.gateway().is_none());
    }

    #[test]
    fn steps_run_on_the_chatgpt_screen_the_way_its_pushes_do() {
        let (mut slot, tag) = started(1, None);
        assert_eq!(slot.reply(tag, Ok(Value::Null)), [Effect::Notice("signing in…".into())]);
        let fx = slot.gateway_step(GatewayStep::Url("https://auth.example/x".into()), &Keymap::defaults());
        let [Effect::OpenUrl { url, .. }, Effect::Notice(text)] = fx.as_slice() else { panic!("{fx:?}") };
        assert!(url.allowed() && text.contains("https://auth.example/x"));
        let fx = slot.gateway_step(GatewayStep::Prompt { label: "Key:".into(), secret: true }, &Keymap::defaults());
        assert_eq!(fx, [Effect::Mask, Effect::Prompt("Key:".into())]);
        let fx = slot.gateway_step(GatewayStep::Prompt { label: "Code:".into(), secret: false }, &Keymap::defaults());
        assert_eq!(fx, [Effect::Unmask, Effect::Prompt("Code:".into())]);
        assert!(slot.gateway().is_some(), "the program has not ended");
    }

    #[test]
    fn a_typed_answer_goes_to_the_host_under_the_flow_and_stays_out_of_debug() {
        let (mut slot, _) = started(3, None);
        let fx = slot.gateway_text("sk-123");
        let (tag, args) = call(&fx, GATEWAY_LOGIN_INPUT);
        assert_eq!(tag.flow, 3);
        assert_eq!(args, json!({"text": "sk-123"}));
        assert!(!format!("{fx:?}").contains("sk-123"));
        assert_eq!(slot.reply(tag, Err("not waiting".into())), [Effect::Error("not waiting".into())]);
    }

    #[test]
    fn a_finished_sign_in_refreshes_the_gateway_and_releases_the_composer() {
        let (mut slot, _) = started(1, None);
        let fx = slot.gateway_step(GatewayStep::Done(Ok(())), &Keymap::defaults());
        assert_eq!(fx[0], Effect::Unlock);
        let (tag, args) = call(&fx, REFRESH_SOURCE);
        assert_eq!(args, json!("gateway"));
        assert!(slot.gateway().is_none());
        assert_eq!(
            slot.reply(tag.clone(), Ok(Value::Null)),
            [
                Effect::Notice("signed in; /model lists the gateway's models".into()),
                Effect::RefreshCommands,
                Effect::RefreshModel,
            ]
        );
        assert_eq!(
            slot.reply(tag, Ok(json!("no models"))),
            [Effect::Notice("signed in, but no models".into()), Effect::RefreshCommands, Effect::RefreshModel]
        );
    }

    #[test]
    fn a_failed_sign_in_says_so_and_refreshes_nothing() {
        let (mut slot, _) = started(1, None);
        let fx = slot.gateway_step(GatewayStep::Done(Err("Login failed: nope".into())), &Keymap::defaults());
        assert_eq!(fx, [Effect::Unlock, Effect::Error("Login failed: nope".into())]);
        assert!(slot.gateway().is_none());
    }

    #[test]
    fn cancelling_stops_the_program_and_ignores_a_late_end() {
        let (mut slot, _) = started(1, None);
        let fx = slot.gateway_cancel();
        assert_eq!(call(&fx, GATEWAY_LOGIN_CANCEL).0.flow, 0);
        assert_eq!(&fx[1..], [Effect::Unlock, Effect::Notice("sign-in cancelled; nothing changed".into())]);
        assert!(slot.gateway().is_none());
        assert!(slot.gateway_step(GatewayStep::Done(Err("late".into())), &Keymap::defaults()).is_empty());
    }

    #[test]
    fn displacing_a_running_sign_in_stops_it_and_gives_the_composer_back() {
        let (mut slot, _) = started(1, None);
        let fx = slot.put(FlowSlot::Idle);
        assert_eq!(fx[0], Effect::Unlock);
        assert_eq!(call(&fx, GATEWAY_LOGIN_CANCEL).1, json!(null));
    }

    #[test]
    fn a_late_reply_of_another_sign_in_is_dropped() {
        let (mut slot, _) = started(2, None);
        assert!(slot.reply(Tag::owned(1, START), Ok(Value::Null)).is_empty());
        assert!(slot.gateway().is_some_and(|f| f.id == 2));
    }
}
