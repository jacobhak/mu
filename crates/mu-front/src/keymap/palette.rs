//! Binds for the desktop app's palette, once it is open. Choosing a row is the `select` context's
//! (the palette is a picker); these are the palette's own.

binds! {
    /// Close the palette, as `C-g` does in Emacs.
    PALETTE_CANCEL = "palette", "cancel", ["esc", "ctrl+g"];
    /// Run the highlighted row.
    PALETTE_RUN = "palette", "run", ["enter"];
    PALETTE_NEXT = "palette", "next", ["down", "ctrl+n"];
    PALETTE_PREV = "palette", "prev", ["up", "ctrl+p"];
}
