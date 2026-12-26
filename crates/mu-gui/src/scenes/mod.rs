//! The scenes `mu-gui --shots` renders: one view (or a few side by side) in a fixed state, for review. A scene is a
//! function from the theme to an element, so it exercises the real view code over a state a fixture built from
//! `AgentEvent`s, the way the agent would send them.
//!
//! One file per area (`transcript.rs`, ...); each exports `scenes()` and `all` lists them. A new state of a view is
//! a new `Scene` in its area's file, not a new area.

pub mod agents;
pub mod archive;
pub mod composer;
pub mod dock;
pub mod fixtures;
pub mod floating;
pub mod markdown;
pub mod onboarding;
pub mod palette;
pub mod pr_kit;
pub mod pr_panel;
pub mod pr_review;
pub mod session;
pub mod settings;
pub mod setup;
pub mod shell;
pub mod transcript;
pub mod usage;
pub mod views;

use crate::theme::Theme;
use gpui::{AnyElement, App, Window};

/// The keymap scenes that build a `ViewCtx` by hand draw their shortcut hints from: the defaults, hints on.
pub fn hints() -> Option<&'static mu_front::keymap::Keymap> {
    thread_local! {
        static KEYMAP: &'static mu_front::keymap::Keymap = Box::leak(Box::new(crate::keys::defaults()));
    }
    Some(KEYMAP.with(|k| *k))
}

pub type Build = fn(&Theme, &mut Window, &mut App) -> AnyElement;

pub struct Scene {
    /// The sheet the scene goes on: scenes of one area are packed together.
    pub area: &'static str,
    pub name: &'static str,
    pub width: f32,
    pub height: f32,
    /// Also drawn in a light palette, on the area's `-light` sheet.
    pub light: bool,
    pub build: Build,
}

pub fn all() -> Vec<Scene> {
    let mut all = Vec::new();
    all.extend(fixtures::scenes());
    all.extend(markdown::scenes());
    all.extend(transcript::scenes());
    all.extend(dock::scenes());
    all.extend(pr_panel::scenes());
    all.extend(pr_review::scenes());
    all.extend(composer::scenes());
    all.extend(session::scenes());
    all.extend(shell::scenes());
    all.extend(palette::scenes());
    all.extend(settings::scenes());
    all.extend(views::scenes());
    all.extend(floating::scenes());
    all.extend(agents::scenes());
    all.extend(setup::scenes());
    all.extend(usage::scenes());
    all.extend(archive::scenes());
    all.extend(onboarding::scenes());
    all
}
