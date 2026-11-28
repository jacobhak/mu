//! The flow that owns input, if any. A flow is a state machine the front end feeds answers; what it
//! wants done comes back as `Effect`s the front end carries out, and host replies come back to the
//! slot tagged with the flow's id and step, so a reply for a flow that is gone is dropped. Starting a
//! flow displaces the last, and the slot hands back the effects that undo what the displaced one had
//! set up, so no caller cleans up after it.
//!
//! A flow that has not moved into this crate yet sits in the slot as a `Held` variant of the front
//! end's own type.

pub mod web;

use crate::host::web::WebState;
use serde_json::Value;

/// A host call's owner: the flow that made it, and which of its calls this was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tag {
    pub flow: u64,
    pub step: u32,
}

/// Something a flow asks the front end to do.
#[derive(Debug, PartialEq)]
pub enum Effect {
    /// Call the host; its answer goes to `FlowSlot::reply` with the same tag.
    HostCall {
        tag: Tag,
        name: &'static str,
        args: Value,
    },
    Notice(String),
    Error(String),
    Screen(Screen),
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
            FlowSlot::Held(h) => h.displaced(),
        }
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
        self.web_do(|w| w.reply(tag, r))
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
        let tag = *tag;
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
        let tag = *tag;
        let fx = slot.reply(tag, Ok(Value::Null));
        assert_eq!(fx.last(), Some(&Effect::WebSetupDone(false)));
        assert!(slot.web().is_none(), "the slot is idle again");
    }
}
