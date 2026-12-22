//! The interactive terminal UI of mu: the session view, its panels, widgets and rendering.

pub mod app;
pub(crate) mod chat;
pub(crate) mod custom;
#[cfg(test)]
pub(crate) mod golden;
pub mod host;
pub(crate) mod keymap;
pub mod labels;
#[cfg(test)]
pub(crate) mod layout_check;
pub(crate) mod panels;
pub(crate) mod render;
pub(crate) mod status;
pub(crate) mod term;
pub(crate) mod text;
pub(crate) mod theme;
pub(crate) mod widgets;
