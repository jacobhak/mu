//! Binds for the wizards (ChatGPT login, custom providers, MCP add and login, API-key entry).

binds! {
    /// Give up on the running wizard or sign-in.
    WIZARD_CANCEL = "wizard", "cancel", ["esc"];
    /// The desktop app's floating panel: close it.
    FLOAT_CLOSE = "float", "close", ["esc"];
    /// The desktop app's floating panel: promote it into a tile.
    FLOAT_OPEN_IN_TILE = "float", "open_in_tile", ["o"];
    /// The desktop app's read-only views (review, plan, files, output): close the tile.
    VIEW_CLOSE = "view", "close", ["q"];
    /// The desktop app's memory view: save the file.
    MEMORY_SAVE = "memory", "save", ["macos:super+s", "ctrl+s"];
    /// The desktop app's tab name being typed: keep it.
    RENAME_KEEP = "rename", "keep", ["enter"];
    /// The desktop app's tab name being typed: revert it.
    RENAME_CANCEL = "rename", "cancel", ["esc"];
}
