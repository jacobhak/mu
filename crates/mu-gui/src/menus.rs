//! The menu bar (the owner's decision: the HIG set plus a Session menu). macOS shows it as the real menu bar
//! (`set_menus`); elsewhere there is no menu button until its menu is built (Phase 6).
//!
//! An item fires the keymap action of its `(context, name)` (`keys::Run`), so the key it shows is the keymap's
//! own, with the user's `[keys]` overrides. The Edit items are the text engine's standard actions, and the
//! application and window items are the system's (`System`). An item that nothing handles is not in a menu: the
//! test below holds every one to a handler.

use crate::keys::Run;
use crate::ux::copy::term;
use gpui::{Action, App, Global, Menu as NativeMenu, MenuItem as NativeItem, OsAction};
use gpui_component::input;

#[derive(Clone, Copy, Debug)]
pub enum Target {
    /// A bind of the keymap.
    Key(&'static str, &'static str),
    /// A standard text action, routed to the focused text.
    Text(Text),
    /// An operation of the system's, carried out by the app (`run_system`).
    System(System),
    /// A slash command of the focused session (`/rename`, `/fork`): the shell sends it, or says there is no session.
    Slash(&'static str),
}

/// What a toggle item reflects: the item shows a check mark while it is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check {
    LeftBar,
    RightBar,
    Thinking,
    Expanded,
}

/// The state the check marks show: the active tab's sidebars and the focused session's display switches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Marks {
    pub left_bar: bool,
    pub right_bar: bool,
    pub thinking: bool,
    pub expanded: bool,
}

impl Marks {
    pub fn on(&self, check: Check) -> bool {
        match check {
            Check::LeftBar => self.left_bar,
            Check::RightBar => self.right_bar,
            Check::Thinking => self.thinking,
            Check::Expanded => self.expanded,
        }
    }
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
    Updates,
    Usage,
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
            System::Updates => "updates",
            System::Usage => "usage",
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
        [
            System::Updates,
            System::Usage,
            System::Hide,
            System::HideOthers,
            System::ShowAll,
            System::Minimize,
            System::Zoom,
            System::FullScreen,
        ]
        .into_iter()
        .find(|s| s.name() == name)
    }
}

/// Carries out a system operation: the app's windows and the application itself.
pub fn run_system(op: System, cx: &mut App) {
    match op {
        System::Updates => cx.defer(|cx| {
            if let Some(shell) = crate::windows::active(cx).and_then(|entry| entry.shell()) {
                shell.update(cx, |s, cx| s.software_updates(cx));
            }
        }),
        System::Usage => cx.defer(|cx| {
            if let Some(entry) = crate::windows::active(cx)
                && let Some(shell) = entry.shell()
            {
                crate::ux::gone::window(&entry.handle, cx, |_, window, cx| {
                    shell.update(cx, |shell, cx| shell.show_usage(window, cx));
                });
            }
        }),
        System::Hide => cx.hide(),
        System::HideOthers => cx.hide_other_apps(),
        System::ShowAll => cx.unhide_other_apps(),
        System::Minimize | System::Zoom | System::FullScreen => {
            if let Some(window) = cx.active_window() {
                // gate: allow(swallowed-error) the active window closed under the menu: nothing is left to minimise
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
    /// The switch the item toggles, shown as a check mark while on.
    pub check: Option<Check>,
}

impl Item {
    const fn checked(self, check: Check) -> Self {
        Item { check: Some(check), ..self }
    }

    /// Whether the item shows a check mark with `marks`.
    pub fn is_checked(&self, marks: &Marks) -> bool {
        self.check.is_some_and(|c| marks.on(c))
    }
}

const fn i(label: &'static str, target: Target) -> Item {
    Item { label, target, separator: false, check: None }
}

/// The same item with a separator above it.
const fn s(label: &'static str, target: Target) -> Item {
    Item { label, target, separator: true, check: None }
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
            i("Software Updates…", Target::System(System::Updates)),
            i("Switch Profile…", k("window", "switch_profile")),
            i("Usage", Target::System(System::Usage)),
            s("Hide mu", Target::System(System::Hide)),
            i("Hide Others", Target::System(System::HideOthers)),
            i("Show All", Target::System(System::ShowAll)),
            s("Quit mu", k("window", "quit")),
        ],
    },
    Menu {
        title: "File",
        items: &[
            i("New Window", k("window", "new_window")),
            i("New Window with Profile…", k("window", "new_window_profile")),
            s("New Tab", k("window", "new_tab")),
            s("Close Tile", k("window", "close_tile")),
            i("Close Tab", k("window", "close_tab")),
            i("Close Window", k("window", "close_window")),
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
            i(term::AGENT_PALETTE, k("window", "agent_palette")),
            i(term::PALETTE, k("window", "full_palette")),
            s("Toggle Left Sidebar", k("window", "toggle_left_bar")).checked(Check::LeftBar),
            i("Focus Left Sidebar", k("window", "focus_left_bar")),
            i("Toggle Right Sidebar", k("window", "toggle_right_bar")).checked(Check::RightBar),
            s("Open View…", k("window", "open_view")),
            i("Pin View to Session", k("window", "pin_view")),
            i("Zoom Tile", k("window", "zoom")),
            s("Zoom In", k("window", "zoom_in")),
            i("Zoom Out", k("window", "zoom_out")),
            i("Actual Size", k("window", "zoom_reset")),
            s("Show Thinking", k("chat", "toggle_thinking")).checked(Check::Thinking),
            i("Expand Tool Output", k("chat", "toggle_expanded")).checked(Check::Expanded),
            s("Enter Full Screen", Target::System(System::FullScreen)),
        ],
    },
    Menu {
        title: "Session",
        items: &[
            i("Stop Turn", k("chat", "abort")),
            i("Stop Agent", k("window", "stop_agent")),
            i("Rename Session…", Target::Slash("rename")),
            i("Fork Session", Target::Slash("fork")),
            i("Choose Folder…", k("chat", "folder_picker")),
            i("Choose Host…", k("chat", "host_picker")),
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
            s("Next Window", k("window", "next_window")),
            s("New Session", k("window", "split")),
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

/// Sets the macOS menu bar from `MENUS`, with the check marks `marks` says. Call after `keys::install`: the menu
/// shows the first binding of each action, and GPUI matches an action against the bindings made so far. Call it
/// again when the marks change.
pub fn set_menus(cx: &mut App, marks: Marks) {
    cx.set_global(Shown(marks));
    cx.set_menus(
        MENUS.iter().map(|m| NativeMenu::new(m.title).items(m.items.iter().flat_map(|i| native_item(i, &marks)))),
    );
}

/// Sets the menu bar when it does not show `marks` already: every window says what its menus should show, and the
/// bar is the app's one.
pub fn show(cx: &mut App, marks: Marks) {
    if cx.try_global::<Shown>().is_none_or(|s| s.0 != marks) {
        set_menus(cx, marks);
    }
}

/// The check marks the menu bar shows now.
struct Shown(Marks);

impl Global for Shown {}

#[cfg(test)]
pub fn shown(cx: &App) -> Option<Marks> {
    cx.try_global::<Shown>().map(|s| s.0)
}

/// The slash command a `menu` action named `name` sends, as typed: one that takes an argument ends with a space.
pub fn slash_text(name: &str) -> Option<String> {
    let known = MENUS.iter().flat_map(|m| m.items).any(|i| matches!(i.target, Target::Slash(n) if n == name));
    let cmd = mu_front::commands::find(name).filter(|_| known)?;
    Some(if cmd.needs_arg { format!("/{name} ") } else { format!("/{name}") })
}

fn native_item(item: &Item, marks: &Marks) -> Vec<NativeItem> {
    let mut out = vec![];
    if item.separator {
        out.push(NativeItem::Separator);
    }
    let (action, os_action) = action_of(item.target);
    let checked = item.is_checked(marks);
    out.push(NativeItem::Action { name: item.label.into(), action, os_action, checked, disabled: false });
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
        Target::Slash(name) => (Box::new(Run { ctx: "menu", name }), None),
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
                    Target::Slash(name) => {
                        assert!(slash_text(name).is_some(), "{}: /{name} is not a command", item.label)
                    }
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
