//! The menu bar's contents (the owner's decision: the HIG set plus a Session menu, every action in a menu). macOS
//! shows them as the real menu bar (`set_menus`); on Linux a menu button in the tab bar opens the same menus.
//!
//! Keys are Emacs-style, as `views::mac_keys` reads them (`s-` is Command); `""` for none. A key here is the
//! macOS binding; on Linux the platform tier is Ctrl+Shift (gui-wireframes 6b).
use gpui::{
    Action, App, KeyBinding, KeyBindingContextPredicate, Menu as NativeMenu, MenuItem as NativeItem, OsAction, actions,
};
use std::rc::Rc;

#[derive(Clone, Copy, Debug)]
pub struct Item {
    pub label: &'static str,
    pub key: &'static str,
    /// A hairline above the item.
    pub separator: bool,
}

const fn i(label: &'static str, key: &'static str) -> Item {
    Item { label, key, separator: false }
}

/// The same item with a separator above it.
const fn s(label: &'static str, key: &'static str) -> Item {
    Item { label, key, separator: true }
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
            i("About mu", ""),
            s("Settings…", "s-,"),
            s("Hide mu", "s-h"),
            i("Hide Others", "M-s-h"),
            i("Show All", ""),
            s("Quit mu", "s-q"),
        ],
    },
    Menu {
        title: "File",
        items: &[
            i("New Session", "s-n"),
            i("New Tab", "s-t"),
            s("Upload Files…", ""),
            s("Close Tile", "s-w"),
            i("Close Tab", "C-x t 0"),
        ],
    },
    Menu {
        title: "Edit",
        items: &[
            i("Undo", "s-z"),
            i("Redo", "S-s-z"),
            s("Cut", "s-x"),
            i("Copy", "s-c"),
            i("Paste", "s-v"),
            i("Select All", "s-a"),
            s("Find…", "s-f"),
        ],
    },
    Menu {
        title: "View",
        items: &[
            i("Agent Palette", "s-p"),
            i("Command Palette", "s-k"),
            s("Toggle Left Bar", "s-b"),
            i("Toggle Right Bar", "C-x ]"),
            s("Open View…", "C-x v"),
            i("Pin View to Session", "C-x p"),
            i("Zoom Tile", "C-x 1"),
            s("Show Thinking", "C-t"),
            i("Expand Tool Output", "C-o"),
            s("Enter Full Screen", "C-s-f"),
        ],
    },
    Menu {
        title: "Session",
        items: &[
            i("Stop Turn", "Esc"),
            i("Quote from Transcript", "C-r"),
            s("Model…", ""),
            i("Thinking Level…", "S-Tab"),
            i("Permission Mode…", ""),
            s("Compact", ""),
            i("Fork", ""),
            i("Rewind…", ""),
            i("Rename…", ""),
            s("Jump to Next Request", "C-x a"),
            s("Detach and Close Tile", ""),
            i("Stop Agent…", ""),
        ],
    },
    Menu {
        title: "Window",
        items: &[
            i("Minimize", "s-m"),
            i("Zoom", ""),
            s("Split", "C-x RET"),
            i("Split Right", "C-x 3"),
            i("Split Down", "C-x 2"),
            s("Focus Next Tile", "C-x o"),
            i("Focus Previous Tile", "C-x O"),
            s("Next Tab", "S-s-]"),
            i("Previous Tab", "S-s-["),
            i("Rename Tab…", "C-x t r"),
            s("Save Layout…", "C-x r w"),
            i("Switch Layout…", "C-x r j"),
        ],
    },
    Menu { title: "Help", items: &[i("mu Help", ""), i("Keyboard Shortcuts", "")] },
];

actions!(
    menus,
    [
        // The sketch does not implement these yet: the menu item and its key show, and nothing happens.
        Unbound,
        MenuSettings,
        MenuHide,
        MenuHideOthers,
        MenuNewSession,
        MenuUndo,
        MenuRedo,
        MenuCut,
        MenuCopy,
        MenuPaste,
        MenuSelectAll,
        MenuFind,
        MenuMinimize,
        MenuShowThinking,
        MenuExpandToolOutput,
        MenuFullScreen,
        MenuStopTurn,
        MenuQuoteFromTranscript,
        MenuThinkingLevel,
        // Bare `/upload`: the OS file chooser.
        UploadFiles,
    ]
);

/// Registers the menus' keys. Called before the window's own bindings: GPUI's menu shows the first binding of an
/// action, and only a single keystroke, so these come first. A key of a real action binds as the window does; a
/// key of a no-op binds in a context no element sets, so it shows in the menu and never fires.
pub fn bind_keys(cx: &mut App) {
    let mut bindings = vec![KeyBinding::new("ctrl-x u", UploadFiles, None)];
    for m in MENUS {
        for item in m.items {
            let Some(keys) = keystroke(item.key) else { continue };
            let (action, noop) = action_for(item.label);
            let context = noop.then(|| Rc::new(KeyBindingContextPredicate::parse("MenuOnly").expect("a context")));
            bindings.push(KeyBinding::load(&keys, action, context, false, None, cx).expect("a menu key"));
        }
    }
    cx.bind_keys(bindings);
}

/// Sets the macOS menu bar from `MENUS`. Call after `bind_keys`.
pub fn set_menus(cx: &mut App) {
    cx.set_menus(MENUS.iter().map(|m| NativeMenu::new(m.title).items(m.items.iter().flat_map(native_item))));
}

fn native_item(item: &Item) -> Vec<NativeItem> {
    let mut out = vec![];
    if item.separator {
        out.push(NativeItem::Separator);
    }
    out.push(NativeItem::Action {
        name: item.label.into(),
        action: action_for(item.label).0,
        os_action: os_action_for(item.label),
        checked: false,
        disabled: false,
    });
    out
}

/// The action a menu item runs, and whether it is a no-op (the sketch's own actions are real).
fn action_for(label: &str) -> (Box<dyn Action>, bool) {
    use crate::shell::*;
    let real = |a: Box<dyn Action>| (a, false);
    let noop = |a: Box<dyn Action>| (a, true);
    match label {
        "Quit mu" => real(Box::new(Quit)),
        "New Tab" => real(Box::new(NewTab)),
        "Upload Files…" => real(Box::new(UploadFiles)),
        "Close Tile" => real(Box::new(CloseTile)),
        "Close Tab" => real(Box::new(CloseTab)),
        "Agent Palette" => real(Box::new(AgentPalette)),
        "Command Palette" => real(Box::new(FullPalette)),
        "Toggle Left Bar" => real(Box::new(ToggleLeftBar)),
        "Toggle Right Bar" => real(Box::new(ToggleRightBar)),
        "Open View…" => real(Box::new(OpenView)),
        "Pin View to Session" => real(Box::new(Pin)),
        "Zoom Tile" => real(Box::new(Zoom)),
        "Jump to Next Request" => real(Box::new(JumpRequest)),
        "Split" => real(Box::new(Split)),
        "Split Right" => real(Box::new(SplitRight)),
        "Split Down" => real(Box::new(SplitDown)),
        "Focus Next Tile" => real(Box::new(FocusNext)),
        "Focus Previous Tile" => real(Box::new(FocusPrev)),
        "Next Tab" => real(Box::new(NextTab)),
        "Previous Tab" => real(Box::new(PrevTab)),
        "Rename Tab…" => real(Box::new(RenameTab)),
        "Save Layout…" => real(Box::new(SaveLayout)),
        "Switch Layout…" => real(Box::new(SwitchLayout)),
        "Settings…" => real(Box::new(crate::views::settings::OpenSettings)),
        "Hide mu" => noop(Box::new(MenuHide)),
        "Hide Others" => noop(Box::new(MenuHideOthers)),
        "New Session" => noop(Box::new(MenuNewSession)),
        "Undo" => noop(Box::new(MenuUndo)),
        "Redo" => noop(Box::new(MenuRedo)),
        "Cut" => noop(Box::new(MenuCut)),
        "Copy" => noop(Box::new(MenuCopy)),
        "Paste" => noop(Box::new(MenuPaste)),
        "Select All" => noop(Box::new(MenuSelectAll)),
        "Find…" => noop(Box::new(MenuFind)),
        "Minimize" => noop(Box::new(MenuMinimize)),
        "Show Thinking" => noop(Box::new(MenuShowThinking)),
        "Expand Tool Output" => noop(Box::new(MenuExpandToolOutput)),
        "Enter Full Screen" => noop(Box::new(MenuFullScreen)),
        "Stop Turn" => noop(Box::new(MenuStopTurn)),
        "Quote from Transcript" => noop(Box::new(MenuQuoteFromTranscript)),
        "Thinking Level…" => noop(Box::new(MenuThinkingLevel)),
        _ => noop(Box::new(Unbound)),
    }
}

/// The edit items the system routes to the focused text, as the macOS Edit menu does.
fn os_action_for(label: &str) -> Option<OsAction> {
    Some(match label {
        "Undo" => OsAction::Undo,
        "Redo" => OsAction::Redo,
        "Cut" => OsAction::Cut,
        "Copy" => OsAction::Copy,
        "Paste" => OsAction::Paste,
        "Select All" => OsAction::SelectAll,
        _ => return None,
    })
}

/// GPUI's keystroke for a menu key (`s-q` is Command+Q), or `None` for a key of several strokes (`C-x 3`), which a
/// menu cannot show.
fn keystroke(key: &str) -> Option<String> {
    if key.is_empty() || key.contains(' ') {
        return None;
    }
    let mut rest = key;
    let mut out = String::new();
    loop {
        if let Some(r) = rest.strip_prefix("C-") {
            out += "ctrl-";
            rest = r;
        } else if let Some(r) = rest.strip_prefix("M-") {
            out += "alt-";
            rest = r;
        } else if let Some(r) = rest.strip_prefix("S-") {
            out += "shift-";
            rest = r;
        } else if let Some(r) = rest.strip_prefix("s-") {
            out += "cmd-";
            rest = r;
        } else {
            break;
        }
    }
    let lower = rest.to_lowercase();
    out += match rest {
        "Esc" => "escape",
        "RET" => "enter",
        "Tab" => "tab",
        _ => &lower,
    };
    Some(out)
}
