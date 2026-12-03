//! The menu bar (the owner's decision: the HIG set plus a Session menu). macOS shows it as the real menu bar
//! (`set_menus`); elsewhere there is no menu button until its menu is built (Phase 6).
//!
//! An item fires the keymap action of its `(context, name)` (`keys::Run`), so the key it shows is the keymap's
//! own, with the user's `[keys]` overrides. The Edit items are the text engine's standard actions, and the
//! application and window items are the system's (`System`). An item that nothing handles is not in a menu: the
//! test below holds every one to a handler.

use crate::keys::Run;
use gpui::{Action, App, Menu as NativeMenu, MenuItem as NativeItem, OsAction};
use gpui_component::input;

#[derive(Clone, Copy, Debug)]
pub enum Target {
    /// A bind of the keymap.
    Key(&'static str, &'static str),
    /// A standard text action, routed to the focused text.
    Text(Text),
    /// An operation of the system's, carried out by the app (`run_system`).
    System(System),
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

/// What the application and window menus ask of the system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum System {
    Hide,
    HideOthers,
    ShowAll,
    Minimize,
    Zoom,
    FullScreen,
}

impl System {
    /// The name its `Run` carries, in the `menu` context.
    const fn name(self) -> &'static str {
        match self {
            System::Hide => "hide",
            System::HideOthers => "hide_others",
            System::ShowAll => "show_all",
            System::Minimize => "minimize",
            System::Zoom => "zoom_window",
            System::FullScreen => "full_screen",
        }
    }

    /// The operation a `menu` action names.
    pub fn of(name: &str) -> Option<System> {
        [System::Hide, System::HideOthers, System::ShowAll, System::Minimize, System::Zoom, System::FullScreen]
            .into_iter()
            .find(|s| s.name() == name)
    }
}

/// Carries out a system operation: the app's windows and the application itself.
pub fn run_system(op: System, cx: &mut App) {
    match op {
        System::Hide => cx.hide(),
        System::HideOthers => cx.hide_other_apps(),
        System::ShowAll => cx.unhide_other_apps(),
        System::Minimize | System::Zoom | System::FullScreen => {
            if let Some(window) = cx.active_window() {
                let _ = window.update(cx, |_, window, _| match op {
                    System::Minimize => window.minimize_window(),
                    System::Zoom => window.zoom_window(),
                    _ => window.toggle_fullscreen(),
                });
            }
        }
    }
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

pub const MENUS: &[Menu] = &[
    Menu {
        title: "mu",
        items: &[
            i("Settings…", k("window", "settings")),
            i("Switch Profile…", k("window", "switch_profile")),
            s("Hide mu", Target::System(System::Hide)),
            i("Hide Others", Target::System(System::HideOthers)),
            i("Show All", Target::System(System::ShowAll)),
            s("Quit mu", k("window", "quit")),
        ],
    },
    Menu {
        title: "File",
        items: &[
            i("New Tab", k("window", "new_tab")),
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
        ],
    },
    Menu {
        title: "View",
        items: &[
            i("Agent Palette", k("window", "agent_palette")),
            i("Command Palette", k("window", "full_palette")),
            s("Toggle Left Bar", k("window", "toggle_left_bar")),
            i("Focus Left Sidebar", k("window", "focus_left_bar")),
            i("Toggle Right Bar", k("window", "toggle_right_bar")),
            s("Open View…", k("window", "open_view")),
            i("Pin View to Session", k("window", "pin_view")),
            i("Zoom Tile", k("window", "zoom")),
            s("Show Thinking", k("chat", "toggle_thinking")),
            i("Expand Tool Output", k("chat", "toggle_expanded")),
            s("Enter Full Screen", Target::System(System::FullScreen)),
        ],
    },
    Menu {
        title: "Session",
        items: &[
            i("Stop Turn", k("chat", "abort")),
            i("Stop Agent…", k("window", "stop_agent")),
            i("Quote from Transcript", k("chat", "reply")),
            s("Cycle Thinking Level", k("chat", "cycle_thinking")),
            s("Jump to Next Request", k("window", "next_request")),
        ],
    },
    Menu {
        title: "Window",
        items: &[
            i("Minimize", Target::System(System::Minimize)),
            i("Zoom", k("window", "zoom_window")),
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
    out.push(NativeItem::Action { name: item.label.into(), action, os_action, checked: false, disabled: false });
    out
}

/// What an item runs.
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
        Target::System(op) => (Box::new(Run { ctx: "menu", name: op.name() }), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys;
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

    /// No item is a stub: each one's action has a handler (`keys::handled`), and a system item's is `run_system`.
    #[test]
    fn every_menu_item_has_a_handler() {
        for m in MENUS {
            for item in m.items {
                match item.target {
                    Target::Key(ctx, name) => {
                        assert!(keys::handled(ctx, name), "{} / {}: {ctx}.{name} has no handler", m.title, item.label)
                    }
                    Target::System(op) => assert_eq!(System::of(op.name()), Some(op)),
                    Target::Text(_) => {}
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
