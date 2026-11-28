//! The flow that owns input, if any. A flow is a state machine the front end feeds answers; what it
//! wants done comes back as `Effect`s the front end carries out. Starting a flow displaces the last,
//! and the slot hands back the effects that undo what the displaced one had set up, so no caller
//! cleans up after it.
//!
//! A flow that has not moved into this crate yet sits in the slot as a `Held` variant of the front
//! end's own type.

/// Something a flow asks the front end to do.
#[derive(Debug, PartialEq, Eq)]
pub enum Effect {
    Screen(Screen),
    /// Clear the composer's typed text and masks, and restore what was held back while it was locked.
    Unlock,
    /// Put the text the flow took aside back in front of what the composer holds now.
    RestoreDraft(String),
    /// The waiting `web_search` call is told whether web search is ready.
    WebSetupDone(bool),
}

/// What a flow shows.
#[derive(Debug, PartialEq, Eq)]
pub enum Screen {
    /// Drop the flow's own screen if it is on display.
    Close,
}

/// A flow the front end still holds in its own type.
pub trait Held {
    /// The effects of the flow leaving, whether it was displaced or ended without a result.
    fn displaced(self) -> Vec<Effect>;

    /// Whether the flow's screen takes the place of the next picker, so opening one ends it.
    fn owns_screen(&self) -> bool;
}

#[derive(Debug, Default)]
pub enum FlowSlot<H> {
    #[default]
    Idle,
    Held(H),
}

impl<H: Held> FlowSlot<H> {
    /// Makes `next` the flow, and returns the effects of the one it displaced.
    pub fn begin(&mut self, next: H) -> Vec<Effect> {
        match std::mem::replace(self, FlowSlot::Held(next)) {
            FlowSlot::Idle => Vec::new(),
            FlowSlot::Held(old) => old.displaced(),
        }
    }

    /// Ends a flow that holds the screen, before a picker opens over it.
    pub fn yield_screen(&mut self) -> Vec<Effect> {
        match self.take_if(H::owns_screen) {
            Some(old) => old.displaced(),
            None => Vec::new(),
        }
    }

    pub fn held(&self) -> Option<&H> {
        match self {
            FlowSlot::Held(h) => Some(h),
            FlowSlot::Idle => None,
        }
    }

    pub fn held_mut(&mut self) -> Option<&mut H> {
        match self {
            FlowSlot::Held(h) => Some(h),
            FlowSlot::Idle => None,
        }
    }

    /// Takes the flow out when `pick` says it is the one wanted; the slot is idle after.
    pub fn take_if(&mut self, pick: impl FnOnce(&H) -> bool) -> Option<H> {
        match self {
            FlowSlot::Held(h) if pick(h) => match std::mem::take(self) {
                FlowSlot::Held(h) => Some(h),
                FlowSlot::Idle => None,
            },
            _ => None,
        }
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
        let mut slot = FlowSlot::default();
        assert!(slot.begin(Toy::Panel("draft".into())).is_empty(), "nothing was displaced");
        let fx = slot.begin(Toy::Waiting);
        assert_eq!(fx, [Effect::Screen(Screen::Close), Effect::Unlock, Effect::RestoreDraft("draft".into())]);
        assert_eq!(slot.begin(Toy::Plain), [Effect::WebSetupDone(false)]);
        assert!(slot.begin(Toy::Plain).is_empty());
        assert_eq!(slot.held(), Some(&Toy::Plain));
    }

    #[test]
    fn a_picker_ends_only_a_flow_that_holds_the_screen() {
        let mut slot = FlowSlot::default();
        slot.begin(Toy::Waiting);
        assert!(slot.yield_screen().is_empty());
        assert_eq!(slot.held(), Some(&Toy::Waiting), "a flow without a screen stays");
        slot.begin(Toy::Panel(String::new()));
        assert_eq!(slot.yield_screen().len(), 3);
        assert!(slot.held().is_none());
    }

    #[test]
    fn take_if_leaves_another_flow_alone() {
        let mut slot = FlowSlot::default();
        slot.begin(Toy::Waiting);
        assert_eq!(slot.take_if(|t| *t == Toy::Plain), None);
        assert_eq!(slot.take_if(|t| *t == Toy::Waiting), Some(Toy::Waiting));
        assert!(slot.held().is_none());
    }
}
