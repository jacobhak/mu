//! The menu bar's contents (the owner's decision: the HIG set plus a Session menu, every action in a menu). macOS
//! shows them as the real menu bar; on Linux a menu button in the tab bar opens the same menus.
//!
//! Keys are Emacs-style, as `views::mac_keys` reads them (`s-` is Command); `""` for none. A key here is the
//! macOS binding; on Linux the platform tier is Ctrl+Shift (gui-wireframes 6b).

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
