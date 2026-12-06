//! A region of a window that is drawn again only when its owner changed.
//!
//! GPUI draws a view's whole subtree again on every frame the window draws, and a frame is drawn whenever any entity
//! anywhere notifies (a caret blink, a poll that found nothing new, a clock tick). Only a *cached* view is skipped:
//! its last frame is replayed unless it was itself notified. A region that costs more than a millisecond to build (the
//! transcript's units) is therefore a `Pane`: its own entity, cached, notified exactly when its owner is. What the
//! owner changes for the region goes through the owner's `cx.notify()`; what does not (the composer's caret, the
//! window's other regions) cannot reach it.
//!
//! The pane does not decide anything: its owner draws the region (`Draw`), with the owner's state, and the pane only
//! says when. Every build of a pane is counted (`draws`), so a test can say "while nothing changes, nothing is built"
//! (`session/tests.rs`).
use gpui::prelude::*;
use gpui::{AnyElement, App, Context, Entity, StyleRefinement, Subscription, WeakEntity, Window, div};
use std::cell::RefCell;
use std::collections::HashMap;

/// Builds the region from its owner's state.
pub type Draw<V> = fn(&mut V, &mut Window, &mut Context<V>) -> AnyElement;

thread_local! {
    static DRAWS: RefCell<HashMap<&'static str, u64>> = RefCell::new(HashMap::new());
}

/// How many times the pane `name` was built, on this thread.
#[cfg(test)]
pub fn draws(name: &str) -> u64 {
    DRAWS.with(|d| d.borrow().get(name).copied().unwrap_or(0))
}

pub struct Pane<V: 'static> {
    name: &'static str,
    owner: WeakEntity<V>,
    draw: Draw<V>,
    _follows: Subscription,
}

impl<V: 'static> Pane<V> {
    /// A pane of `owner` (which draws it with `draw`); `name` is what the tests count its builds by.
    pub fn new(name: &'static str, owner: &Entity<V>, draw: Draw<V>, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| Self { name, owner: owner.downgrade(), draw, _follows: cx.observe(owner, |_, _, cx| cx.notify()) })
    }

    /// The pane as an element laid out by `style` (a cached view is not measured from its contents, so it needs a
    /// definite size: a flexible one is a size too).
    pub fn element(pane: &Entity<Self>, style: StyleRefinement) -> impl IntoElement {
        pane.clone().cached(style)
    }
}

impl<V: 'static> Render for Pane<V> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _frame = crate::guard::Render::begin();
        DRAWS.with(|d| *d.borrow_mut().entry(self.name).or_default() += 1);
        let draw = self.draw;
        // The owner is gone: the pane goes with it, and shows nothing for the frame in between.
        self.owner.update(cx, |owner, cx| draw(owner, window, cx)).unwrap_or_else(|_| div().into_any_element())
    }
}
