//! The theme picker (gui-wireframes 7c, "Theme"). It opens with no scrim, so the preview behind it is true: the
//! highlighted row is applied live to the window behind the panel.
use super::{body, choice, client_panel, hints, list};
use crate::views::ViewCtx;
use gpui::AnyElement;
use gpui::prelude::*;

/// Each theme's origin and tone, and the current one marked, as the TUI's picker shows them. The terminal's and
/// omarchy's origins are not listed in the app.
pub fn picker(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    client_panel(
        c,
        "Theme",
        body()
            .child(list(vec![
                choice(t, true, true, "catppuccin", "dark · bundled · current"),
                choice(t, false, false, "tokyo-night", "dark · bundled"),
                choice(t, false, false, "catppuccin-latte", "light · bundled"),
                choice(t, false, false, "flexoki-light", "light · bundled"),
                choice(t, false, false, "solarized-dark", "dark · ~/.mu/themes"),
            ]))
            .child(hints(t, &[("↑↓", "Preview"), ("↩", "Apply and save"), ("Esc", "Cancel")])),
    )
}
