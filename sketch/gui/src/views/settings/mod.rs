//! The Settings window (gui-wireframes 7f; the owner's decisions in gui-decisions.md, "Setup and settings"): a second
//! window, opened by Cmd+, (Ctrl+Shift+, on Linux), with a HIG toolbar of icon and label panes. The window's title is
//! the pane's name. Panes that store data on a host show a host picker at their top. A flow a row opens draws in the
//! same floating panel, over this window.
//!
//! The sketch opens it at a pane with `MU_SKETCH_SETTINGS=<pane>` (its name or index, see `Pane::parse`), and with
//! `MU_SKETCH_SETTINGS_FLOW=<scene name>` over one of the setup scenes' floating panel.
pub mod panes;

use crate::data::{self, Data};
use crate::scenes::setup::BASE;
use crate::shell::{Place, SceneOverlay};
use crate::theme::{Theme, metrics, ty};
use crate::views::{Icon, ViewCtx, icon, separator, small};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, Context, FocusHandle, Focusable, KeyBinding, Render, TitlebarOptions, Window,
    WindowBounds, WindowOptions, actions, div, px, size,
};

actions!(settings, [OpenSettings, CloseSettingsOverlay]);

/// The panes, in toolbar order (default 12 of gui-sketch.md, "Engineering defaults").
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

    /// A pane by the start of its title (any case, spaces dropped), or its toolbar index.
    pub fn parse(s: &str) -> Option<Pane> {
        if let Ok(i) = s.parse::<usize>() {
            return Pane::ALL.get(i).copied();
        }
        let want: String = s.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_lowercase();
        Pane::ALL.into_iter().find(|p| p.title().replace(' ', "").to_lowercase().starts_with(&want))
    }
}

/// The window's size: the floating panel's size, the largest surface the sketch has.
pub const WIDTH: f32 = metrics::FLOAT_W;
pub const HEIGHT: f32 = metrics::FLOAT_H;

pub struct Settings {
    data: Data,
    theme: Theme,
    pane: Pane,
    flow: Option<SceneOverlay>,
    flow_closed: bool,
    focus: FocusHandle,
}

impl Focusable for Settings {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Settings {
    fn new(pane: Pane, flow: Option<SceneOverlay>, cx: &mut Context<Self>) -> Self {
        let palette = std::env::var("MU_SKETCH_PALETTE").ok().and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
        Self::with_palette(pane, flow, palette, cx)
    }

    pub fn with_palette(pane: Pane, flow: Option<SceneOverlay>, palette: usize, cx: &mut Context<Self>) -> Self {
        Self {
            data: data::build(),
            theme: Theme::build(palette),
            pane,
            flow,
            flow_closed: false,
            focus: cx.focus_handle(),
        }
    }
}

/// The toolbar: one pane per item, icon above its label, the selected one on `fill`.
fn toolbar(t: &Theme, selected: Pane) -> gpui::Div {
    div().flex().flex_none().items_center().gap(px(metrics::GRID)).px(px(metrics::PAD)).py(px(metrics::GRID)).children(
        Pane::ALL.into_iter().map(|p| {
            let on = p == selected;
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .flex_col()
                .items_center()
                .gap(px(metrics::GRID))
                .py(px(metrics::GRID))
                .rounded(px(metrics::RADIUS))
                .when(on, |d| d.bg(t.fill))
                .child(icon(p.icon(), ty::TITLE2, if on { t.accent } else { t.secondary }))
                .child(small(t).whitespace_nowrap().text_color(if on { t.label } else { t.secondary }).child(p.title()))
        }),
    )
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focus.is_focused(window) {
            window.focus(&self.focus, cx);
        }
        window.set_window_title(self.pane.title());
        let t = self.theme.clone();
        let c = ViewCtx {
            t: &t,
            data: &self.data,
            session: BASE,
            focused: true,
            wide: false,
            pinned: false,
            dimmed: false,
        };
        let pane = panes::view(&c, self.pane);
        let flow = self.flow.filter(|_| !self.flow_closed).map(|o| {
            let fc = ViewCtx { session: o.session, ..c };
            ((o.render)(&fc), o.place)
        });
        let root = div()
            .key_context("settings")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(t.window)
            .text_color(t.text)
            .child(toolbar(&t, self.pane))
            .child(separator(&t))
            .child(div().id("settings-pane").flex_1().min_h_0().overflow_y_scroll().child(pane))
            .when_some(flow, |d, (o, place)| d.child(layer(&t, o, place)));
        root.on_action(cx.listener(|this, _: &CloseSettingsOverlay, _, cx| {
            this.flow_closed = true;
            cx.notify();
        }))
    }
}

/// A flow over the window: the panel centred, over the scrim unless it is `CentreClear` (the theme picker).
fn layer(t: &Theme, o: AnyElement, place: Place) -> gpui::Div {
    let layer = div().absolute().inset_0().flex().justify_center().items_center();
    let layer = if place == Place::CentreClear { layer } else { layer.bg(t.scrim) };
    layer.child(o)
}

/// Opens the window on `pane`, with `flow` over it when given.
pub fn open(cx: &mut App, pane: Pane, flow: Option<SceneOverlay>) {
    let bounds = Bounds::centered(None, size(px(WIDTH), px(HEIGHT)), cx);
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions { title: Some(pane.title().into()), ..Default::default() }),
            ..Default::default()
        },
        |window, cx| {
            let view = cx.new(|cx| Settings::new(pane, flow, cx));
            let focus = view.read(cx).focus.clone();
            window.focus(&focus, cx);
            view
        },
    );
    opened.expect("open the settings window");
}

/// The sketch's environment: opens the Settings window alone when `MU_SKETCH_SETTINGS` names a pane. Returns whether
/// it did, so the caller opens no other window.
pub fn open_from_env(cx: &mut App) -> bool {
    let Some(name) = std::env::var("MU_SKETCH_SETTINGS").ok().filter(|v| !v.is_empty()) else { return false };
    let pane = Pane::parse(&name).unwrap_or(Pane::Accounts);
    // A setup step by its tab's title ("API key paste"); a scene's name gives its first step.
    let flow = std::env::var("MU_SKETCH_SETTINGS_FLOW").ok().filter(|f| !f.is_empty()).and_then(|f| {
        let scenes = crate::scenes::scenes();
        let by_tab =
            scenes.iter().flat_map(|s| &s.tabs).find(|t| t.title.eq_ignore_ascii_case(&f)).and_then(|t| t.overlay);
        by_tab.or_else(|| {
            let s = scenes.iter().find(|s| s.name.eq_ignore_ascii_case(&f))?;
            s.tabs.first().and_then(|t| t.overlay)
        })
    });
    open(cx, pane, flow);
    true
}

/// Cmd+, (Ctrl+Shift+, on Linux) opens the window on its last pane; Esc closes a flow over it.
pub fn bind(cx: &mut App) {
    #[cfg(target_os = "macos")]
    cx.bind_keys([KeyBinding::new("cmd-,", OpenSettings, None)]);
    #[cfg(not(target_os = "macos"))]
    cx.bind_keys([KeyBinding::new("ctrl-shift-,", OpenSettings, None)]);
    cx.bind_keys([KeyBinding::new("escape", CloseSettingsOverlay, Some("settings"))]);
    cx.on_action(|_: &OpenSettings, cx| open(cx, Pane::Accounts, None));
}
