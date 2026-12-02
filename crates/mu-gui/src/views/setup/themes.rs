//! The theme picker (gui-wireframes 7c, "Theme"). It opens with no scrim, so the preview behind it is true: the
//! highlighted row is applied live to the window behind the panel. Client-only: no host is named in its header.
use super::{Common, List, Panel, Row};

/// Each theme's origin and tone, and the current one marked, as the TUI's picker shows them. The terminal's and
/// omarchy's origins are not listed in the app.
pub fn picker(rows: Vec<Row>, selected: usize) -> Panel {
    Panel::List(List {
        common: Common { title: "Theme".into(), host: None, status: None, notes: Vec::new() },
        rows,
        selected,
        blocks: Vec::new(),
        filter: String::new(),
        hints: vec![("↑↓", "Preview"), ("↩", "Apply and save"), ("Esc", "Cancel")],
    })
}
