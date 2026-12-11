//! The Settings window's frame: a HIG toolbar of
//! icon-and-label panes over the pane's form. The window's title is the pane's name. A pane that stores data on a
//! host shows the host picker at its top. The pane contents are in `panes.rs`.
pub mod panes;

use crate::settings::keys::Table as Keys;
use crate::settings::model::{Editing, Facts, Msg, Prefs};
use crate::theme::{Theme, metrics, ty};
use crate::views::{Icon, ViewCtx, icon, separator, small};
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{App, Div, MouseDownEvent, Window, div};
use std::rc::Rc;

/// What a click asks the window to do (`settings.rs` runs it).
pub type Ask = Rc<dyn Fn(Msg, &mut Window, &mut App)>;

/// The window's size: the floating panel's, the largest surface the window has.
pub const WIDTH: f32 = metrics::FLOAT_W;
pub const HEIGHT: f32 = metrics::FLOAT_H;

/// The panes, in toolbar order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pane {
    Accounts,
    Models,
    WebSearch,
    Mcp,
    Memory,
    Appearance,
    Transcript,
    Notifications,
    Keys,
    Status,
}

impl Pane {
    pub const ALL: [Pane; 10] = [
        Pane::Accounts,
        Pane::Models,
        Pane::WebSearch,
        Pane::Mcp,
        Pane::Memory,
        Pane::Appearance,
        Pane::Transcript,
        Pane::Notifications,
        Pane::Keys,
        Pane::Status,
    ];

    /// The toolbar's label, which is also the window's title.
    pub fn title(self) -> &'static str {
        match self {
            Pane::Accounts => "Accounts",
            Pane::Models => "Models",
            Pane::WebSearch => "Web Search",
            Pane::Mcp => "MCP Servers",
            Pane::Memory => "Memory",
            Pane::Appearance => "Appearance",
            Pane::Transcript => "Transcript",
            Pane::Notifications => "Notifications",
            Pane::Keys => "Keys",
            Pane::Status => "Status",
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Pane::Accounts => Icon::UserRound,
            Pane::Models => Icon::Cpu,
            Pane::WebSearch => Icon::Globe,
            Pane::Mcp => Icon::Plug,
            Pane::Memory => Icon::NotebookPen,
            Pane::Appearance => Icon::Palette,
            Pane::Transcript => Icon::ScrollText,
            Pane::Notifications => Icon::Bell,
            Pane::Keys => Icon::Keyboard,
            Pane::Status => Icon::Gauge,
        }
    }

    /// Whether the pane's data lives on a host, so it shows the host picker.
    pub fn stores_on_host(self) -> bool {
        matches!(self, Pane::Accounts | Pane::Models | Pane::WebSearch | Pane::Mcp | Pane::Memory)
    }
}

/// Everything a pane draws, as the window holds it.
pub struct Model<'a> {
    pub pane: Pane,
    /// The hosts the host picker lists, by name.
    pub hosts: Vec<String>,
    /// The host the pane edits, an index into `hosts`.
    pub host: usize,
    pub prefs: &'a Prefs,
    pub facts: &'a Facts,
    pub keys: &'a Keys,
    pub editing: Option<&'a Editing>,
    /// The keys search has the keyboard.
    pub searching: bool,
    /// The last write's outcome, or what a refusal said.
    pub note: Option<&'a crate::settings::model::Note>,
    /// The themes the Appearance pane lists, in palette order.
    pub themes: Vec<&'static str>,
    /// The keyboard-highlighted control index on non-Keys panes.
    pub selected: Option<usize>,
    /// Scroll handle for the pane container.
    pub scroll: Option<&'a gpui::ScrollHandle>,
}

/// The window's content: the toolbar, a hairline, then the pane's form, scrolling.
pub fn window(c: &ViewCtx, m: &Model, ask: &Ask) -> Div {
    let t = c.t;
    div().size_full().flex().flex_col().child(toolbar(t, m.pane, ask)).child(separator(t)).child(
        div()
            .id("settings-pane")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .when_some(m.scroll, |d, h| d.track_scroll(h))
            .child(panes::view(c, m, ask)),
    )
}

/// A press handler that asks the window for `msg`.
pub fn press(ask: &Ask, msg: Msg) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
    let ask = ask.clone();
    move |_, window, cx| ask(msg.clone(), window, cx)
}

/// `el` as a control that asks the window for `msg` when pressed.
pub fn pressed(el: Div, ask: &Ask, msg: Msg) -> Div {
    crate::ux::press::pressable_down(
        el,
        None,
        crate::ux::press::KeyRoute::Nav("Tab / digits / arrows / Enter / Esc"),
        press(ask, msg),
    )
}

/// The toolbar: one pane per item, icon above its label, the selected one on `fill`.
fn toolbar(t: &Theme, selected: Pane, ask: &Ask) -> Div {
    div().flex().flex_none().items_center().gap(pt(metrics::GRID)).px(pt(metrics::PAD)).py(pt(metrics::GRID)).children(
        Pane::ALL.into_iter().map(|p| {
            let on = p == selected;
            pressed(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .flex_col()
                    .items_center()
                    .gap(pt(metrics::GRID))
                    .py(pt(metrics::GRID))
                    .rounded(pt(metrics::RADIUS))
                    .when(on, |d| d.bg(t.fill))
                    .child(icon(p.icon(), ty::TITLE2, if on { t.accent } else { t.secondary }))
                    .child(
                        small(t)
                            .whitespace_nowrap()
                            .text_color(if on { t.label } else { t.secondary })
                            .child(p.title()),
                    ),
                ask,
                Msg::Pane(p),
            )
        }),
    )
}
