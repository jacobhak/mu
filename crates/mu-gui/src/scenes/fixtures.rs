//! Session states for scenes and tests, built the way a real one is: `AgentEvent`s through `AgentView::on_event`.

use super::Scene;
use crate::theme::Theme;
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, App, Window, div};
use mu_base::events::AgentEvent;
use mu_front::agent_view::AgentView;

/// The host's home directory in fixtures, so paths under it show as `~`.
pub const HOME: &str = "/Users/me";

/// A view that has been shown `events`, with thinking shown and smooth streaming off.
pub fn view(events: impl IntoIterator<Item = AgentEvent>) -> AgentView {
    let mut v = AgentView::new(true, false).with_home(Some(HOME.into()));
    for e in events {
        v.on_event(e);
    }
    v
}

pub fn scenes() -> Vec<Scene> {
    vec![Scene { area: "Fixtures", name: "empty view", width: 320.0, height: 80.0, light: false, build: empty }]
}

fn empty(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let v = view([AgentEvent::Notice("hello".into())]);
    div()
        .p(pt(12.0))
        .text_color(t.label)
        .child(crate::ux::copy::count(v.entries().len(), "entry", "entries"))
        .into_any_element()
}
