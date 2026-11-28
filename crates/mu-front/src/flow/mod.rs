//! The flow that owns input, if any. A flow is a state machine the front end feeds answers; what it
//! wants done comes back as `Effect`s the front end carries out, and host replies come back to the
//! slot tagged with the flow's id and step, so a reply for a flow that is gone is dropped. Starting a
//! flow displaces the last, and the slot hands back the effects that undo what the displaced one had
//! set up, so no caller cleans up after it.
//!
//! A flow that has not moved into this crate yet sits in the slot as a `Held` variant of the front
//! end's own type.

pub mod chatgpt;
pub mod key;
pub mod mcp;
pub mod mcp_login;
pub mod web;

use crate::host::keys::KeyInfo;
use crate::host::web::WebState;
use crate::keymap::Keymap;
use crate::open::OpenUrl;
use serde::Serialize;
use serde_json::Value;

/// A host call's owner: the flow that made it, and which of its calls this was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    pub flow: u64,
    pub step: u32,
    /// What an unowned call's answer needs to say that the answer itself does not.
    pub note: String,
}

impl Tag {
    pub fn owned(flow: u64, step: u32) -> Self {
        Self { flow, step, note: String::new() }
    }

    /// A call that outlives the flow that made it; its step says what to do with the answer.
    pub fn unowned(step: u32) -> Self {
        Self::owned(0, step)
    }

    pub fn noted(mut self, note: &str) -> Self {
        self.note = note.to_string();
        self
    }
}

/// A call's arguments. They may hold what the user typed, so `Debug` shows none of it.
#[derive(PartialEq)]
pub struct Args(pub Value);

impl Args {
    pub fn of<A: Serialize>(args: &A) -> Self {
        Self(crate::host::encode(args))
    }
}

impl std::fmt::Debug for Args {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Args(..)")
    }
}

/// Something a flow asks the front end to do.
#[derive(Debug, PartialEq)]
pub enum Effect {
    /// Call the host; its answer goes to `FlowSlot::reply` with the same tag.
    HostCall {
        tag: Tag,
        name: &'static str,
        args: Args,
    },
    Notice(String),
    Error(String),
    Screen(Screen),
    /// Lock the composer to the flow's input: nothing typed is kept or sent anywhere else.
    Lock,
    /// Keep what is typed out of the history and the prediction; the lines still go to the flow.
    Private,
    /// Draw the composer's text as bullets; the lines still go to the flow.
    Mask,
    /// Ask for a line of text; the front end says how to cancel.
    Prompt(String),
    /// Open a link in the browser when `url` allows it, and say `refused` when it does not.
    OpenUrl {
        url: OpenUrl,
        refused: String,
    },
    /// The agent's model changed under it (a sign-in, a sign-out): it reloads.
    RefreshModel,
    /// An MCP server's tools changed: the agent lists them again.
    RefreshTools,
    /// Start the ChatGPT sign-in.
    SignIn,
    /// Clear the composer's typed text and masks, and restore what was held back while it was locked.
    Unlock,
    /// Put the text the flow took aside back in front of what the composer holds now.
    RestoreDraft(String),
    /// Start the API-key flow for this key-store id, for web search only; its end is reported with
    /// `FlowSlot::web_key_done`.
    AddKey(String),
    /// The waiting `web_search` call is told whether web search is ready.
    WebSetupDone(bool),
}

/// What a flow shows.
#[derive(Debug, PartialEq)]
pub enum Screen {
    /// Drop the flow's own screen if it is on display.
    Close,
    /// A choice among rows; the answer goes to `FlowSlot::web_pick`.
    WebPick { title: String, context: String, items: Vec<web::wizard::PickItem> },
    /// A choice among rows; the answer goes to `FlowSlot::mcp_pick`.
    McpPick { title: String, items: Vec<crate::mcp::wizard::PickItem> },
    /// A choice among the ways to give or keep an API key, for the provider `provider`; the answer
    /// goes to `FlowSlot::key_choice`. A dismissed picker is `KeyOption::Cancel`.
    KeyChoice { title: String, provider: String, rows: Vec<key::Row> },
}

/// A flow the front end still holds in its own type.
pub trait Held {
    /// The effects of the flow leaving, whether it was displaced or ended without a result.
    fn displaced(self) -> Vec<Effect>;

    /// Whether the flow's screen takes the place of the next picker, so opening one ends it.
    fn owns_screen(&self) -> bool;
}

pub enum FlowSlot<H> {
    Idle,
    Web(Box<web::Flow>),
    Chatgpt(chatgpt::Flow),
    McpLogin(mcp_login::Flow),
    Mcp(Box<mcp::Flow>),
    Key(Box<key::Flow>),
    Held(H),
}

impl<H: Held> FlowSlot<H> {
    /// Makes `next` the flow, and returns the effects of the one it displaced.
    pub fn begin(&mut self, next: H) -> Vec<Effect> {
        self.put(FlowSlot::Held(next))
    }

    /// Starts `/web` setup from the state the host read, and returns the effects of the flow it
    /// displaced. The setup shows nothing until `web_show`.
    pub fn begin_web(&mut self, id: u64, state: WebState) -> Vec<Effect> {
        self.put(FlowSlot::Web(Box::new(web::Flow::new(id, state))))
    }

    /// The effects of the `/web` setup's current step.
    pub fn web_show(&mut self) -> Vec<Effect> {
        self.web_do(web::Flow::show)
    }

    fn put(&mut self, next: FlowSlot<H>) -> Vec<Effect> {
        match std::mem::replace(self, next) {
            FlowSlot::Idle => Vec::new(),
            FlowSlot::Web(w) => w.left(),
            FlowSlot::Chatgpt(_) | FlowSlot::McpLogin(_) => vec![Effect::Unlock],
            FlowSlot::Mcp(f) => f.left(),
            FlowSlot::Key(f) => (*f).left(),
            FlowSlot::Held(h) => h.displaced(),
        }
    }

    /// Starts the API-key flow for `target`: what the displaced flow leaves, then where to get a key and
    /// the ways to give one. `web` takes the waiting `/web` setup into the flow, to resume when it ends.
    pub fn begin_key(&mut self, id: u64, target: KeyInfo, chat: Option<bool>, web: bool) -> Vec<Effect> {
        let web = if web { self.take_web() } else { None };
        let flow = key::Flow::new(id, target, chat, web);
        let mut fx = self.put(FlowSlot::Idle);
        fx.extend(flow.start());
        *self = FlowSlot::Key(Box::new(flow));
        fx
    }

    pub fn key(&self) -> Option<&key::Flow> {
        match self {
            FlowSlot::Key(f) => Some(f),
            _ => None,
        }
    }

    /// What the picker chose. `target` is what the host says the picker was for; the flow's own is used
    /// while it runs.
    pub fn key_choice(&mut self, target: KeyInfo, choice: key::KeyOption, keys: &Keymap) -> Vec<Effect> {
        if self.key().is_some() {
            return self.key_do(|f| f.choice(choice, keys));
        }
        match choice {
            key::KeyOption::Chat(on) => key::set_chat(&target, on),
            key::KeyOption::Cancel | key::KeyOption::SaveAnyway => vec![Effect::Notice("cancelled".into())],
            _ => Vec::new(),
        }
    }

    /// Enter in the masked or command input.
    pub fn key_text(&mut self, text: &str) -> Vec<Effect> {
        self.key_do(|f| f.text(text))
    }

    /// Esc while the key is typed, or a picker's Cancel.
    pub fn key_cancel(&mut self) -> Vec<Effect> {
        if self.key().is_none() {
            return vec![Effect::Notice("cancelled".into())];
        }
        self.key_do(key::Flow::cancel)
    }

    /// Ends the flow when its picker is gone: `picker_open` is whether a picker it showed is still shown
    /// or waits in the queue. A flow that is typing or checking stays.
    pub fn key_sync(&mut self, picker_open: bool) -> Vec<Effect> {
        self.key_do(|f| {
            f.sync(picker_open);
            Vec::new()
        })
    }

    fn key_do(&mut self, f: impl FnOnce(&mut key::Flow) -> Vec<Effect>) -> Vec<Effect> {
        let FlowSlot::Key(c) = self else { return Vec::new() };
        let mut fx = f(c);
        if c.ended() {
            fx.extend(self.end_key());
        }
        fx
    }

    /// The key flow ended: the setup that waited in it is the flow again, and hears how it went unless a
    /// save is still out.
    fn end_key(&mut self) -> Vec<Effect> {
        let FlowSlot::Key(mut c) = std::mem::replace(self, FlowSlot::Idle) else { return Vec::new() };
        let Some(w) = c.web.take() else { return Vec::new() };
        self.restore_web(w);
        match c.resume {
            Some(saved) => self.web_key_done(saved),
            None => Vec::new(),
        }
    }

    /// Starts `/mcp add` (or `/mcp import`): what the displaced flow leaves, then the question to the host.
    pub fn begin_mcp(&mut self, id: u64, import: bool, cwd: &std::path::Path) -> Vec<Effect> {
        let flow = mcp::Flow::new(id, import, cwd);
        let mut fx = self.put(FlowSlot::Idle);
        fx.extend(flow.start());
        *self = FlowSlot::Mcp(Box::new(flow));
        fx
    }

    /// The `/mcp add` flow, including while it waits for the host.
    pub fn mcp(&self) -> Option<&mcp::Flow> {
        match self {
            FlowSlot::Mcp(f) => Some(f),
            _ => None,
        }
    }

    /// The wizard, once it runs: the composer's lines are its answers.
    pub fn mcp_wizard(&self) -> Option<&crate::mcp::wizard::Wizard> {
        self.mcp().and_then(mcp::Flow::wizard)
    }

    /// The row chosen on the wizard's picker, or `None` when it was dismissed.
    pub fn mcp_pick(&mut self, row: Option<usize>) -> Vec<Effect> {
        self.mcp_do(None, |f| f.pick(row))
    }

    /// A line typed for the wizard.
    pub fn mcp_line(&mut self, text: &str) -> Vec<Effect> {
        self.mcp_do(None, |f| f.line(text))
    }

    /// Esc in the wizard.
    pub fn mcp_cancel(&mut self) -> Vec<Effect> {
        self.mcp_do(None, mcp::Flow::cancel)
    }

    fn mcp_do(&mut self, flow: Option<u64>, f: impl FnOnce(&mut mcp::Flow) -> Vec<Effect>) -> Vec<Effect> {
        let FlowSlot::Mcp(c) = self else { return Vec::new() };
        if flow.is_some_and(|id| id != c.id) || (flow.is_none() && c.wizard().is_none()) {
            return Vec::new();
        }
        let fx = f(c);
        if c.ended() {
            *self = FlowSlot::Idle;
        }
        fx
    }

    /// Starts the ChatGPT sign-in: what the displaced flow leaves, then the lock and the start call.
    pub fn begin_chatgpt(&mut self, id: u64) -> Vec<Effect> {
        let flow = chatgpt::Flow::new(id);
        let mut fx = self.put(FlowSlot::Idle);
        fx.extend(flow.start());
        *self = FlowSlot::Chatgpt(flow);
        fx
    }

    pub fn chatgpt(&self) -> Option<&chatgpt::Flow> {
        match self {
            FlowSlot::Chatgpt(f) => Some(f),
            _ => None,
        }
    }

    /// The link a waiting sign-in pushed.
    pub fn chatgpt_url(&mut self, flow: u64, url: &str, keys: &Keymap) -> Vec<Effect> {
        self.chatgpt_do(Some(flow), |f| f.url(url, keys))
    }

    /// A line a waiting sign-in reports.
    pub fn chatgpt_notice(&mut self, flow: u64, text: &str) -> Vec<Effect> {
        self.chatgpt_do(Some(flow), |_| vec![Effect::Notice(text.to_string())])
    }

    /// The sign-in's end, pushed by the host.
    pub fn chatgpt_done(&mut self, flow: u64, r: Result<(), String>) -> Vec<Effect> {
        self.chatgpt_do(Some(flow), |f| f.done(r))
    }

    /// The redirect URL typed into the composer.
    pub fn chatgpt_paste(&mut self, text: String) -> Vec<Effect> {
        self.chatgpt_do(None, |f| f.paste(text))
    }

    /// Esc while a sign-in waits.
    pub fn chatgpt_cancel(&mut self) -> Vec<Effect> {
        self.chatgpt_do(None, chatgpt::Flow::cancel)
    }

    /// "Use a different account": forgets the registration, then signs in; a waiting sign-in is shown again.
    pub fn chatgpt_forget(&mut self) -> Vec<Effect> {
        match self {
            FlowSlot::Chatgpt(_) => vec![Effect::SignIn],
            _ => chatgpt::forget(),
        }
    }

    /// Starts an MCP server's sign-in: what the displaced flow leaves, then the lock and the start call.
    pub fn begin_mcp_login(&mut self, id: u64, name: String) -> Vec<Effect> {
        let flow = mcp_login::Flow::new(id, name);
        let mut fx = self.put(FlowSlot::Idle);
        fx.extend(flow.start());
        *self = FlowSlot::McpLogin(flow);
        fx
    }

    pub fn mcp_login(&self) -> Option<&mcp_login::Flow> {
        match self {
            FlowSlot::McpLogin(f) => Some(f),
            _ => None,
        }
    }

    /// The link a waiting login pushed.
    pub fn mcp_login_url(&mut self, flow: u64, url: &str, keys: &Keymap) -> Vec<Effect> {
        self.mcp_login_do(Some(flow), |f| f.url(url, keys))
    }

    /// A line a waiting login reports.
    pub fn mcp_login_notice(&mut self, flow: u64, text: &str) -> Vec<Effect> {
        self.mcp_login_do(Some(flow), |_| vec![Effect::Notice(text.to_string())])
    }

    /// The login's end, pushed by the host.
    pub fn mcp_login_done(&mut self, flow: u64, r: Result<(), String>) -> Vec<Effect> {
        self.mcp_login_do(Some(flow), |f| f.done(r))
    }

    /// The redirect URL typed into the composer.
    pub fn mcp_login_paste(&mut self, text: String) -> Vec<Effect> {
        self.mcp_login_do(None, |f| f.paste(text))
    }

    /// Esc while a login waits.
    pub fn mcp_login_cancel(&mut self) -> Vec<Effect> {
        self.mcp_login_do(None, mcp_login::Flow::cancel)
    }

    fn mcp_login_do(&mut self, flow: Option<u64>, f: impl FnOnce(&mut mcp_login::Flow) -> Vec<Effect>) -> Vec<Effect> {
        let FlowSlot::McpLogin(c) = self else { return Vec::new() };
        if flow.is_some_and(|id| id != c.id) {
            return Vec::new();
        }
        let fx = f(c);
        if c.ended() {
            *self = FlowSlot::Idle;
        }
        fx
    }

    fn chatgpt_do(&mut self, flow: Option<u64>, f: impl FnOnce(&mut chatgpt::Flow) -> Vec<Effect>) -> Vec<Effect> {
        let FlowSlot::Chatgpt(c) = self else { return Vec::new() };
        if flow.is_some_and(|id| id != c.id) {
            return Vec::new();
        }
        let fx = f(c);
        if c.ended() {
            *self = FlowSlot::Idle;
        }
        fx
    }

    /// Ends a flow that holds the screen, before a picker opens over it.
    pub fn yield_screen(&mut self) -> Vec<Effect> {
        match self.take_if(H::owns_screen) {
            Some(old) => old.displaced(),
            None => Vec::new(),
        }
    }

    /// The host's answer to a call a flow made.
    pub fn reply(&mut self, tag: Tag, r: Result<Value, String>) -> Vec<Effect> {
        if tag.flow == 0 {
            if chatgpt::ACCOUNT_STEPS.contains(&tag.step) {
                return chatgpt::account_reply(tag.step, r);
            }
            if mcp_login::ACCOUNT_STEPS.contains(&tag.step) {
                return mcp_login::account_reply(tag.step, &tag.note, r);
            }
            if mcp::ACCOUNT_STEPS.contains(&tag.step) {
                return mcp::account_reply(tag.step, &tag.note, r);
            }
            if key::ACCOUNT_STEPS.contains(&tag.step) {
                let (mut fx, resume) = key::account_reply(tag.step, &tag.note, r);
                if let Some(saved) = resume {
                    fx.extend(self.web_key_done(saved));
                }
                return fx;
            }
            return Vec::new();
        }
        match &*self {
            FlowSlot::Chatgpt(_) => self.chatgpt_do(Some(tag.flow), |c| c.reply(tag, r)),
            FlowSlot::McpLogin(_) => self.mcp_login_do(Some(tag.flow), |c| c.reply(tag, r)),
            FlowSlot::Mcp(_) => self.mcp_do(Some(tag.flow), |c| c.reply(tag, r)),
            FlowSlot::Key(c) if c.id == tag.flow => self.key_do(|c| c.reply(tag, r)),
            FlowSlot::Key(_) => Vec::new(),
            _ => self.web_do(|w| w.reply(tag, r)),
        }
    }

    /// The row chosen on `/web`'s picker, or `None` when it was dismissed.
    pub fn web_pick(&mut self, row: Option<usize>) -> Vec<Effect> {
        self.web_do(|w| w.pick(row))
    }

    /// The key flow `/web` asked for ended.
    pub fn web_key_done(&mut self, saved: bool) -> Vec<Effect> {
        self.web_do(|w| w.key_done(saved))
    }

    fn web_do(&mut self, f: impl FnOnce(&mut web::Flow) -> Vec<Effect>) -> Vec<Effect> {
        let FlowSlot::Web(w) = self else { return Vec::new() };
        let fx = f(w);
        if w.ended() {
            *self = FlowSlot::Idle;
        }
        fx
    }

    pub fn web(&self) -> Option<&web::Flow> {
        match self {
            FlowSlot::Web(w) => Some(w),
            _ => None,
        }
    }

    /// Takes the `/web` flow out, to wait inside the flow that starts for its key.
    pub fn take_web(&mut self) -> Option<web::Flow> {
        match std::mem::replace(self, FlowSlot::Idle) {
            FlowSlot::Web(w) => Some(*w),
            other => {
                *self = other;
                None
            }
        }
    }

    pub fn held(&self) -> Option<&H> {
        match self {
            FlowSlot::Held(h) => Some(h),
            _ => None,
        }
    }

    pub fn held_mut(&mut self) -> Option<&mut H> {
        match self {
            FlowSlot::Held(h) => Some(h),
            _ => None,
        }
    }

    /// Takes the flow out when `pick` says it is the one wanted; the slot is idle after.
    pub fn take_if(&mut self, pick: impl FnOnce(&H) -> bool) -> Option<H> {
        match self {
            FlowSlot::Held(h) if pick(h) => match std::mem::replace(self, FlowSlot::Idle) {
                FlowSlot::Held(h) => Some(h),
                _ => None,
            },
            _ => None,
        }
    }

    /// Puts a flow taken out back, without displacing anything.
    pub fn restore_web(&mut self, w: web::Flow) {
        *self = FlowSlot::Web(Box::new(w));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq)]
    enum Toy {
        Plain,
        Panel(String),
        Waiting,
    }

    impl Held for Toy {
        fn displaced(self) -> Vec<Effect> {
            match self {
                Toy::Plain => Vec::new(),
                Toy::Panel(draft) => vec![Effect::Screen(Screen::Close), Effect::Unlock, Effect::RestoreDraft(draft)],
                Toy::Waiting => vec![Effect::WebSetupDone(false)],
            }
        }

        fn owns_screen(&self) -> bool {
            matches!(self, Toy::Panel(_))
        }
    }

    #[test]
    fn beginning_a_flow_returns_what_the_displaced_one_leaves_behind() {
        let mut slot = FlowSlot::Idle;
        assert!(slot.begin(Toy::Panel("draft".into())).is_empty(), "nothing was displaced");
        let fx = slot.begin(Toy::Waiting);
        assert_eq!(fx, [Effect::Screen(Screen::Close), Effect::Unlock, Effect::RestoreDraft("draft".into())]);
        assert_eq!(slot.begin(Toy::Plain), [Effect::WebSetupDone(false)]);
        assert!(slot.begin(Toy::Plain).is_empty());
        assert_eq!(slot.held(), Some(&Toy::Plain));
    }

    #[test]
    fn a_picker_ends_only_a_flow_that_holds_the_screen() {
        let mut slot = FlowSlot::Idle;
        slot.begin(Toy::Waiting);
        assert!(slot.yield_screen().is_empty());
        assert_eq!(slot.held(), Some(&Toy::Waiting), "a flow without a screen stays");
        slot.begin(Toy::Panel(String::new()));
        assert_eq!(slot.yield_screen().len(), 3);
        assert!(slot.held().is_none());
    }

    #[test]
    fn take_if_leaves_another_flow_alone() {
        let mut slot = FlowSlot::Idle;
        slot.begin(Toy::Waiting);
        assert_eq!(slot.take_if(|t| *t == Toy::Plain), None);
        assert_eq!(slot.take_if(|t| *t == Toy::Waiting), Some(Toy::Waiting));
        assert!(slot.held().is_none());
    }

    #[test]
    fn a_web_setup_is_released_with_no_when_another_flow_starts_and_its_late_reply_is_dropped() {
        let mut slot: FlowSlot<Toy> = FlowSlot::Idle;
        assert!(slot.begin_web(3, WebState::default()).is_empty());
        let fx = slot.web_show();
        assert!(matches!(fx.as_slice(), [Effect::Screen(Screen::WebPick { .. })]));
        let fx = slot.web_pick(Some(6));
        let [Effect::HostCall { tag, .. }] = fx.as_slice() else { panic!("no save") };
        let tag = tag.clone();
        assert!(slot.web().is_some(), "the flow waits for the host");
        assert_eq!(slot.begin(Toy::Plain), [Effect::WebSetupDone(false)]);
        assert!(slot.reply(tag, Ok(Value::Null)).is_empty(), "the flow is gone");
        assert_eq!(slot.held(), Some(&Toy::Plain));
    }

    #[test]
    fn the_web_flow_ends_with_its_reply_and_can_wait_inside_another() {
        let mut slot: FlowSlot<Toy> = FlowSlot::Idle;
        slot.begin_web(1, WebState::default());
        slot.web_show();
        let w = slot.take_web().expect("the web flow");
        assert!(slot.web().is_none());
        slot.restore_web(w);
        let fx = slot.web_pick(Some(6));
        let [Effect::HostCall { tag, .. }] = fx.as_slice() else { panic!("no save") };
        let tag = tag.clone();
        let fx = slot.reply(tag, Ok(Value::Null));
        assert_eq!(fx.last(), Some(&Effect::WebSetupDone(false)));
        assert!(slot.web().is_none(), "the slot is idle again");
    }
}
