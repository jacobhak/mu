//! Signing in to an OAuth MCP server in the slot: the browser flow with its pasted-redirect fallback.
//! The flow runs on the host, in the `mu-mcp-http` bridge; this drives it and says what to show.
//! What follows a finished login (restarting the server and listing its tools) is a call that
//! outlives the flow, answered by `account_reply` with the server's name from the tag's note.

use super::{Args, Effect, Tag};
use crate::host::decode;
use crate::host::mcp_login::{
    Flow as FlowId, MCP_AFTER_LOGIN, MCP_LOGIN_CANCEL, MCP_LOGIN_PASTE, MCP_LOGIN_START, Paste, Start,
};
use crate::keymap::{Keymap, SUBMIT, WIZARD_CANCEL};
use crate::open::OpenUrl;
use serde_json::Value;

const START: u32 = 1;
const PASTE: u32 = 2;

/// The steps of calls no flow owns.
pub const ACCOUNT_STEPS: std::ops::Range<u32> = 20..30;
const CANCEL: u32 = 20;
const AFTER_LOGIN: u32 = 21;

/// A sign-in waiting for the browser's callback or for the redirect URL typed into the composer.
/// The composer is locked to that input until the flow ends.
pub struct Flow {
    /// Tells a late result from the current flow's.
    pub id: u64,
    pub name: String,
    ended: bool,
}

impl Flow {
    pub fn new(id: u64, name: String) -> Self {
        Self { id, name, ended: false }
    }

    pub fn ended(&self) -> bool {
        self.ended
    }

    /// Locks the composer to the redirect URL and asks the host to start. The flow is live before the
    /// host answers: its URL can arrive ahead of the reply.
    pub(super) fn start(&self) -> Vec<Effect> {
        let args = Args::of(&Start { flow: self.id, name: self.name.clone() });
        vec![Effect::Lock, Effect::HostCall { tag: Tag::owned(self.id, START), name: MCP_LOGIN_START, args }]
    }

    pub(super) fn reply(&mut self, tag: Tag, r: Result<Value, String>) -> Vec<Effect> {
        if tag.flow != self.id {
            return Vec::new();
        }
        let name = &self.name;
        match (tag.step, decode::<()>(r)) {
            (START, Ok(())) => vec![Effect::Notice(format!("signing in to mcp:{name}…"))],
            (START, Err(e)) => {
                self.ended = true;
                vec![Effect::Unlock, Effect::Error(format!("mcp:{}: could not start the sign-in: {e}", self.name))]
            }
            (PASTE, Err(e)) => vec![Effect::Error(e)],
            _ => Vec::new(),
        }
    }

    /// The sign-in link: opened when it is https, and shown with how to finish by hand.
    pub(super) fn url(&self, url: &str, keys: &Keymap) -> Vec<Effect> {
        vec![
            Effect::OpenUrl {
                url: OpenUrl::new(url, None),
                refused: "the sign-in link is not https, so no browser was opened".into(),
            },
            Effect::Notice(format!(
                "A browser should open to log in to mcp:{}. If it does not, open this link:\n{url}\n\
                 If the browser can't reach this machine, paste the final redirect URL here and press {} ({} cancels).",
                self.name,
                keys.label(&SUBMIT),
                keys.label(&WIZARD_CANCEL)
            )),
        ]
    }

    /// Enter in the redirect-URL input: the bridge takes the text.
    pub(super) fn paste(&self, text: String) -> Vec<Effect> {
        let args = Args::of(&Paste { flow: self.id, text });
        vec![
            Effect::HostCall { tag: Tag::owned(self.id, PASTE), name: MCP_LOGIN_PASTE, args },
            Effect::Notice("checking the redirect URL…".into()),
        ]
    }

    /// Esc while the sign-in waits: the flow ends, and its late result is ignored.
    pub(super) fn cancel(&mut self) -> Vec<Effect> {
        self.ended = true;
        let args = Args::of(&FlowId { flow: self.id });
        vec![
            Effect::HostCall { tag: Tag::unowned(CANCEL), name: MCP_LOGIN_CANCEL, args },
            Effect::Unlock,
            Effect::Notice("sign-in cancelled; nothing changed".into()),
        ]
    }

    /// The sign-in ended: a finished one makes the server usable in this session.
    pub(super) fn done(&mut self, r: Result<(), String>) -> Vec<Effect> {
        self.ended = true;
        let name = &self.name;
        let mut fx = vec![Effect::Unlock];
        match r {
            Ok(()) => {
                fx.push(Effect::Notice(format!("mcp:{name}: logged in; loading tools…")));
                fx.push(Effect::HostCall {
                    tag: Tag::unowned(AFTER_LOGIN).noted(name),
                    name: MCP_AFTER_LOGIN,
                    args: Args::of(name),
                });
            }
            Err(e) => fx.push(Effect::Error(format!("mcp:{name}: login did not finish: {e}"))),
        }
        fx
    }
}

/// The answer to a call no flow owns; `name` is the server it was made for.
pub(super) fn account_reply(step: u32, name: &str, r: Result<Value, String>) -> Vec<Effect> {
    match step {
        AFTER_LOGIN => match decode::<(usize, bool)>(r) {
            Ok((n, changed)) => {
                let mut fx = vec![Effect::Notice(format!("mcp:{name}: logged in, {n} tools"))];
                if changed {
                    fx.push(Effect::RefreshTools);
                }
                fx
            }
            Err(e) => vec![Effect::Error(format!("mcp:{name}: logged in, but its tools could not be listed: {e}"))],
        },
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::{FlowSlot, Held};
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

    fn call(fx: &[Effect], name: &str) -> (Tag, Value) {
        fx.iter()
            .find_map(|e| match e {
                Effect::HostCall { tag, name: n, args } if *n == name => Some((tag.clone(), args.0.clone())),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no {name} call in {fx:?}"))
    }

    fn started(id: u64) -> (FlowSlot<Nothing>, Tag) {
        let mut slot = FlowSlot::Idle;
        let fx = slot.begin_mcp_login(id, "srv".into());
        assert_eq!(fx[0], Effect::Lock);
        let (tag, args) = call(&fx, MCP_LOGIN_START);
        assert_eq!(args, json!({ "flow": id, "name": "srv" }));
        (slot, tag)
    }

    #[test]
    fn a_sign_in_says_which_server_it_started_for_or_why_it_did_not() {
        let (mut slot, tag) = started(1);
        assert_eq!(slot.reply(tag.clone(), Ok(Value::Null)), [Effect::Notice("signing in to mcp:srv…".into())]);
        let fx = slot.reply(tag, Err("no bridge".into()));
        assert_eq!(fx, [Effect::Unlock, Effect::Error("mcp:srv: could not start the sign-in: no bridge".into())]);
        assert!(slot.mcp_login().is_none());
    }

    #[test]
    fn the_link_opens_when_it_is_https_whatever_the_host() {
        let (mut slot, _) = started(1);
        let fx = slot.mcp_login_url(1, "https://127.0.0.1:8443/a", &Keymap::defaults());
        let [Effect::OpenUrl { url, .. }, Effect::Notice(text)] = fx.as_slice() else { panic!("{fx:?}") };
        assert!(url.allowed() && text.contains("log in to mcp:srv"));
        let fx = slot.mcp_login_url(1, "http://auth.example/a", &Keymap::defaults());
        let [Effect::OpenUrl { url, .. }, _] = fx.as_slice() else { panic!("{fx:?}") };
        assert!(!url.allowed());
    }

    #[test]
    fn a_late_push_of_another_sign_in_is_dropped() {
        let (mut slot, _) = started(2);
        assert!(slot.mcp_login_url(1, "https://auth.example/old", &Keymap::defaults()).is_empty());
        assert!(slot.mcp_login_notice(1, "old").is_empty());
        assert!(slot.mcp_login_done(1, Err("old".into())).is_empty());
        assert_eq!(slot.mcp_login().map(|f| f.id), Some(2));
        assert_eq!(slot.mcp_login_notice(2, "now"), [Effect::Notice("now".into())]);
    }

    #[test]
    fn a_pasted_redirect_goes_to_the_host_and_stays_out_of_debug() {
        let (mut slot, _) = started(3);
        let fx = slot.mcp_login_paste("http://localhost/cb?code=c".into());
        let (tag, args) = call(&fx, MCP_LOGIN_PASTE);
        assert_eq!(tag.flow, 3);
        assert_eq!(args, json!({ "flow": 3, "text": "http://localhost/cb?code=c" }));
        assert!(!format!("{fx:?}").contains("code=c"));
        assert_eq!(slot.reply(tag, Err("bad".into())), [Effect::Error("bad".into())]);
    }

    #[test]
    fn cancelling_tells_the_host_and_ignores_its_late_end() {
        let (mut slot, _) = started(1);
        let fx = slot.mcp_login_cancel();
        assert_eq!(call(&fx, MCP_LOGIN_CANCEL).1, json!({ "flow": 1 }));
        assert_eq!(&fx[1..], [Effect::Unlock, Effect::Notice("sign-in cancelled; nothing changed".into())]);
        assert!(slot.mcp_login().is_none());
        assert!(slot.mcp_login_done(1, Err("cancelled".into())).is_empty());
    }

    #[test]
    fn a_finished_login_lists_the_tools_after_the_flow_ended() {
        let (mut slot, _) = started(1);
        let fx = slot.mcp_login_done(1, Ok(()));
        assert_eq!(fx[0], Effect::Unlock);
        assert_eq!(fx[1], Effect::Notice("mcp:srv: logged in; loading tools…".into()));
        let (tag, args) = call(&fx, MCP_AFTER_LOGIN);
        assert_eq!(args, json!("srv"));
        assert!(slot.mcp_login().is_none());
        let fx = slot.reply(tag.clone(), Ok(json!([4, true])));
        assert_eq!(fx, [Effect::Notice("mcp:srv: logged in, 4 tools".into()), Effect::RefreshTools]);
        let fx = slot.reply(tag.clone(), Ok(json!([0, false])));
        assert_eq!(fx, [Effect::Notice("mcp:srv: logged in, 0 tools".into())]);
        let fx = slot.reply(tag, Err("no tools".into()));
        assert_eq!(fx, [Effect::Error("mcp:srv: logged in, but its tools could not be listed: no tools".into())]);
    }

    #[test]
    fn a_failed_login_says_so_and_lists_nothing() {
        let (mut slot, _) = started(1);
        let fx = slot.mcp_login_done(1, Err("timed out".into()));
        assert_eq!(fx, [Effect::Unlock, Effect::Error("mcp:srv: login did not finish: timed out".into())]);
    }

    #[test]
    fn displacing_a_waiting_sign_in_gives_the_composer_back() {
        let (mut slot, _) = started(1);
        assert_eq!(slot.begin(Nothing), [Effect::Unlock]);
    }
}
