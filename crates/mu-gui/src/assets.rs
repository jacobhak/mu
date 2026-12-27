//! `assets/` next to this crate: the Lucide icons (`assets/icons/LICENSE`), compiled into the binary, so that drawing
//! an icon never reads a file and the app needs no directory beside it.

use gpui::{AssetSource, SharedString};
use std::borrow::Cow;

pub struct Assets;

macro_rules! icons {
    ($($name:literal),* $(,)?) => {
        /// Every icon by its path under the asset root, with its bytes.
        const ICONS: &[(&str, &[u8])] = &[
            $((concat!("icons/", $name, ".svg"), include_bytes!(concat!("../assets/icons/", $name, ".svg"))),)*
        ];
    };
}

icons![
    "arrow-down",
    "arrow-right",
    "arrow-up",
    "at-sign",
    "bell",
    "bot",
    "brain",
    "check",
    "chevron-down",
    "chevron-right",
    "chevron-up",
    "circle-alert",
    "circle-check",
    "circle-dashed",
    "circle-dot",
    "circle-slash",
    "circle-stop",
    "circle-x",
    "circle",
    "clipboard-list",
    "clock",
    "copy",
    "cpu",
    "download",
    "ellipsis",
    "external-link",
    "eye",
    "file-plus",
    "file-text",
    "file",
    "flag",
    "fold-vertical",
    "folder",
    "gauge",
    "git-branch",
    "git-commit-horizontal",
    "git-fork",
    "git-merge",
    "git-pull-request-arrow",
    "git-pull-request-closed",
    "git-pull-request-draft",
    "globe",
    "history",
    "hourglass",
    "image",
    "info",
    "key-round",
    "keyboard",
    "layout-grid",
    "link",
    "list-todo",
    "loader-circle",
    "lock",
    "log-in",
    "log-out",
    "menu",
    "minus",
    "notebook-pen",
    "palette",
    "panel-left",
    "pencil",
    "pin",
    "play",
    "plug",
    "plus",
    "power",
    "refresh-cw",
    "rotate-cw",
    "save",
    "scroll-text",
    "search",
    "server",
    "settings",
    "sparkles",
    "square-check",
    "square-pen",
    "square-terminal",
    "square",
    "text-cursor-input",
    "trash-2",
    "triangle-alert",
    "undo-2",
    "unplug",
    "upload",
    "user-round",
    "wifi-off",
    "x",
];

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(ICONS.iter().find(|(p, _)| *p == path).map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(ICONS
            .iter()
            .filter_map(|(p, _)| p.strip_prefix(path)?.strip_prefix('/'))
            .map(|n| n.to_string().into())
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file added to `assets/icons` is in the table, and every table entry is a file.
    #[test]
    fn every_icon_file_is_compiled_in() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/icons");
        let mut on_disk: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.ends_with(".svg"))
            .map(|n| format!("icons/{n}"))
            .collect();
        let mut compiled: Vec<String> = ICONS.iter().map(|(p, _)| p.to_string()).collect();
        on_disk.sort();
        compiled.sort();
        assert_eq!(compiled, on_disk);
        assert!(Assets.load("icons/check.svg").unwrap().is_some_and(|b| b.windows(4).any(|w| w == b"<svg")));
        assert!(Assets.load("icons/nope.svg").unwrap().is_none());
    }
}
