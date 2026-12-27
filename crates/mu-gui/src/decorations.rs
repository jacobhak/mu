//! The window controls where the compositor leaves decorations to the app (client-side decorations, as GNOME on
//! Wayland does). gpui-component's `Root` draws the frame, shadow and resize edges; the tab bar draws these controls.
//! With server-side decorations and on macOS the system draws them.
use crate::theme::{Theme, metrics};
use crate::ux::press;
use crate::views::{Icon, icon};
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, App, Decorations, Div, Window, WindowButton, WindowButtonLayout, WindowControls, div};

/// What the app draws of a client-decorated window, read from the window as it draws.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Csd {
    pub maximized: bool,
    pub resizable: bool,
    /// Which buttons go on which side, from the desktop's setting (GNOME's `button-layout`).
    pub layout: WindowButtonLayout,
    pub controls: WindowControls,
}

impl Csd {
    /// A floating window with GNOME's default layout, for scenes.
    #[cfg(any(test, feature = "shots"))]
    pub fn floating() -> Self {
        Csd { maximized: false, resizable: true, layout: right_layout(), controls: WindowControls::default() }
    }
}

/// Minimize, maximize and close on the right, as GNOME and most desktops default to.
fn right_layout() -> WindowButtonLayout {
    let right = [Some(WindowButton::Minimize), Some(WindowButton::Maximize), Some(WindowButton::Close)];
    WindowButtonLayout { left: [None; 3], right }
}

/// The window's client-side decorations, or `None` when the system draws them.
pub fn of(window: &Window, cx: &App) -> Option<Csd> {
    if cfg!(target_os = "macos") {
        return None;
    }
    match window.window_decorations() {
        Decorations::Server => None,
        Decorations::Client { .. } => Some(Csd {
            maximized: window.is_maximized(),
            resizable: window.is_resizable(),
            layout: cx.button_layout().unwrap_or_else(right_layout),
            controls: window.window_controls(),
        }),
    }
}

/// The window controls `csd` puts on one side of the tab bar, in the desktop's order; `None` when that side has
/// none.
pub fn controls(t: &Theme, csd: Csd, left: bool) -> Option<Div> {
    let side = if left { csd.layout.left } else { csd.layout.right };
    let buttons: Vec<_> = side
        .into_iter()
        .flatten()
        .filter(|b| match b {
            WindowButton::Minimize => csd.controls.minimize,
            WindowButton::Maximize => csd.controls.maximize && csd.resizable,
            WindowButton::Close => true,
        })
        .map(|b| control(t, b, csd.maximized))
        .collect();
    if buttons.is_empty() {
        return None;
    }
    Some(press::swallow_down(div().flex().flex_none().items_center().gap(pt(metrics::GRID)).children(buttons)))
}

fn control(t: &Theme, b: WindowButton, maximized: bool) -> AnyElement {
    let zoom = press::KeyRoute::Bind(&mu_front::keymap::WINDOW_ZOOM_WINDOW);
    let (glyph, tip, key) = match b {
        WindowButton::Minimize => (Icon::Minus, "Minimize", press::KeyRoute::Nav("Window: minimize, in the palette")),
        WindowButton::Maximize if maximized => (Icon::Restore, "Restore", zoom),
        WindowButton::Maximize => (Icon::Square, "Maximize", zoom),
        WindowButton::Close => (Icon::X, "Close Window", press::KeyRoute::Bind(&mu_front::keymap::WINDOW_CLOSE_WINDOW)),
    };
    let el = div()
        .flex()
        .items_center()
        .justify_center()
        .size(pt(metrics::CONTROL_H_SM))
        .rounded_full()
        .bg(t.fill)
        .child(icon(glyph, crate::theme::ty::SUBHEADLINE, t.secondary));
    let button = press::pressable_fill(b.id(), el, Some(t.fill_faint), key, move |_, window, cx| {
        cx.stop_propagation();
        match b {
            WindowButton::Minimize => window.minimize_window(),
            WindowButton::Maximize => window.zoom_window(),
            // This window, not the one with the keyboard focus; the last one quits as closing it from the desktop does.
            WindowButton::Close => {
                if crate::app::may_close(cx) {
                    window.remove_window();
                }
            }
        }
    });
    press::tip(button, tip).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_desktops_button_layout_decides_the_sides() {
        let t = Theme::build(0);
        let mut c = Csd::floating();
        assert!(controls(&t, c, true).is_none(), "the default puts nothing on the left");
        assert!(controls(&t, c, false).is_some());
        c.layout = WindowButtonLayout { left: [Some(WindowButton::Close), None, None], right: [None; 3] };
        assert!(controls(&t, c, true).is_some());
        assert!(controls(&t, c, false).is_none());
    }

    #[test]
    fn a_window_that_cannot_resize_has_no_maximize_button() {
        let t = Theme::build(0);
        let only_max = WindowButtonLayout { left: [None; 3], right: [Some(WindowButton::Maximize), None, None] };
        let c = Csd { resizable: false, layout: only_max, ..Csd::floating() };
        assert!(controls(&t, c, false).is_none());
    }
}
