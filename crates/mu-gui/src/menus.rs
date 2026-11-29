//! The menu bar (the owner's decision: the HIG set plus a Session menu, every action in a menu). macOS shows it
//! as the real menu bar (`set_menus`); on Linux a menu button in the tab bar opens the same menus (Phase 4).
//!
//! An item fires the keymap action of its `(context, name)` (`keys::Run`), so the key it shows is the keymap's
//! own, with the user's `[keys]` overrides. The Edit items are the text engine's standard actions. An item whose
//! action has no handler yet is drawn disabled: nothing is shown as working that does not.

use crate::keys::Run;
use gpui::{Action, App, Menu as NativeMenu, MenuItem as NativeItem, OsAction};
use gpui_component::input;

#[derive(Clone, Copy, Debug)]
pub enum Target {
    /// A bind of the keymap.
    Key(&'static str, &'static str),
    /// A standard text action, routed to the focused text.
    Text(Text),
    /// Nothing handles it yet.
    None,
}

#[derive(Clone, Copy, Debug)]
pub enum Text {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
}

#[derive(Clone, Copy, Debug)]
pub struct Item {
    pub label: &'static str,
    pub target: Target,
    /// A hairline above the item.
    pub separator: bool,
}

const fn i(label: &'static str, target: Target) -> Item {
    Item { label, target, separator: false }
}

/// The same item with a separator above it.
const fn s(label: &'static str, target: Target) -> Item {
    Item { label, target, separator: true }
}

const fn k(ctx: &'static str, name: &'static str) -> Target {
    Target::Key(ctx, name)
}

#[derive(Clone, Copy, Debug)]
pub struct Menu {
    pub title: &'static str,
    pub items: &'static [Item],
}

const N: Target = Target::None;

pub const MENUS: &[Menu] = &[
    Menu {
        title: "mu",
        items: &[
            i("About mu", N),
            s("Settings…", k("window", "settings")),
            s("Hide mu", N),
            i("Hide Others", N),
            i("Show All", N),
            s("Quit mu", k("window", "quit")),
        ],
    },
    Menu {
        title: "File",
        items: &[
            i("New Session", N),
            i("New Tab", k("window", "new_tab")),
            s("Upload Files…", N),
            s("Close Tile", k("window", "close_tile")),
            i("Close Tab", k("window", "close_tab")),
        ],
    },
    Menu {
        title: "Edit",
        items: &[
            i("Undo", Target::Text(Text::Undo)),
            i("Redo", Target::Text(Text::Redo)),
            s("Cut", Target::Text(Text::Cut)),
            i("Copy", Target::Text(Text::Copy)),
            i("Paste", Target::Text(Text::Paste)),
            i("Select All", Target::Text(Text::SelectAll)),
            s("Find…", N),
        ],
    },
    Menu {
        title: "View",
        items: &[
            i("Agent Palette", k("window", "agent_palette")),
            i("Command Palette", k("window", "full_palette")),
            s("Toggle Left Bar", k("window", "toggle_left_bar")),
            i("Toggle Right Bar", k("window", "toggle_right_bar")),
            s("Open View…", k("window", "open_view")),
            i("Pin View to Session", k("window", "pin_view")),
            i("Zoom Tile", k("window", "zoom")),
            s("Show Thinking", k("chat", "toggle_thinking")),
            i("Expand Tool Output", k("chat", "toggle_expanded")),
            s("Enter Full Screen", N),
        ],
    },
    Menu {
        title: "Session",
        items: &[
            i("Stop Turn", k("chat", "abort")),
            i("Quote from Transcript", k("chat", "reply")),
            s("Model…", k("chat", "model_picker")),
            i("Thinking Level…", k("chat", "cycle_thinking")),
            i("Permission Mode…", N),
            s("Compact", N),
            i("Fork", N),
            i("Rewind…", N),
            i("Rename…", N),
            s("Jump to Next Request", k("window", "next_request")),
            s("Detach and Close Tile", N),
            i("Stop Agent…", N),
        ],
    },
    Menu {
        title: "Window",
        items: &[
            i("Minimize", N),
            i("Zoom", N),
            s("Split", k("window", "split")),
            i("Split Right", k("window", "split_right")),
            i("Split Down", k("window", "split_down")),
            s("Focus Next Tile", k("window", "focus_next")),
            i("Focus Previous Tile", k("window", "focus_prev")),
            s("Next Tab", k("window", "next_tab")),
            i("Previous Tab", k("window", "prev_tab")),
            i("Rename Tab…", k("window", "rename_tab")),
            s("Save Layout…", k("window", "save_layout")),
            i("Switch Layout…", k("window", "switch_layout")),
        ],
    },
    Menu { title: "Help", items: &[i("mu Help", N), i("Keyboard Shortcuts", N)] },
];

/// Sets the macOS menu bar from `MENUS`. Call after `keys::install`: the menu shows the first binding of each
/// action, and GPUI matches an action against the bindings made so far.
pub fn set_menus(cx: &mut App) {
    cx.set_menus(MENUS.iter().map(|m| NativeMenu::new(m.title).items(m.items.iter().flat_map(native_item))));
}

fn native_item(item: &Item) -> Vec<NativeItem> {
    let mut out = vec![];
    if item.separator {
        out.push(NativeItem::Separator);
    }
    let (action, os_action) = action_of(item.target);
    out.push(NativeItem::Action {
        name: item.label.into(),
        action,
        os_action,
        checked: false,
        disabled: matches!(item.target, Target::None),
    });
    out
}

/// What an item runs. A disabled item still needs an action to carry: one no binding or handler has.
fn action_of(target: Target) -> (Box<dyn Action>, Option<OsAction>) {
    match target {
        Target::Key(ctx, name) => (Box::new(Run { ctx, name }), None),
        Target::Text(t) => match t {
            Text::Undo => (Box::new(input::Undo), Some(OsAction::Undo)),
            Text::Redo => (Box::new(input::Redo), Some(OsAction::Redo)),
            Text::Cut => (Box::new(input::Cut), Some(OsAction::Cut)),
            Text::Copy => (Box::new(input::Copy), Some(OsAction::Copy)),
            Text::Paste => (Box::new(input::Paste), Some(OsAction::Paste)),
            Text::SelectAll => (Box::new(input::SelectAll), Some(OsAction::SelectAll)),
        },
        Target::None => (Box::new(Run { ctx: "menu", name: "none" }), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_front::keymap;

    #[test]
    fn every_keymap_item_is_a_bind_of_the_keymap() {
        let binds: Vec<(&str, &str)> = keymap::all().map(|b| (b.ctx, b.name)).collect();
        for m in MENUS {
            for item in m.items {
                if let Target::Key(ctx, name) = item.target {
                    assert!(binds.contains(&(ctx, name)), "{} runs {ctx}/{name}, which the keymap lacks", item.label);
                }
            }
        }
    }

    #[test]
    fn a_menu_runs_each_action_once_and_labels_are_unique_per_menu() {
        for m in MENUS {
            let mut seen = std::collections::HashSet::new();
            for item in m.items {
                assert!(seen.insert(item.label), "{} twice in {}", item.label, m.title);
            }
        }
        let keyed: Vec<_> = MENUS
            .iter()
            .flat_map(|m| m.items)
            .filter_map(|i| if let Target::Key(c, n) = i.target { Some((c, n)) } else { None })
            .collect();
        let unique: std::collections::HashSet<_> = keyed.iter().collect();
        assert_eq!(keyed.len(), unique.len(), "an action is in two menus");
    }
}
