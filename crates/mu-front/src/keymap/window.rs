//! Binds for the desktop app's window: tabs, tiles, bars, views, layouts and the palettes. Two
//! tiers: the frequent actions on Cmd or Ctrl+Shift, and the rest
//! after the leader key `ctrl+x`. The terminal never sees these chords.

binds! {
    // Palettes.
    /// The palette narrowed to agents and sessions.
    WINDOW_AGENT_PALETTE = "window", "agent_palette", ["cmd+p", "ctrl+shift+p", "ctrl+x b"];
    /// The palette over everything: actions, slash commands, agents, layouts, views.
    WINDOW_FULL_PALETTE = "window", "full_palette", ["cmd+k", "ctrl+shift+k", "alt+x"];
    /// Jump to the oldest request waiting on you.
    WINDOW_NEXT_REQUEST = "window", "next_request", ["cmd+shift+enter", "ctrl+shift+enter", "ctrl+x a"];

    // Tabs.
    WINDOW_NEW_TAB = "window", "new_tab", ["cmd+t", "ctrl+shift+t", "ctrl+x t 2"];
    WINDOW_CLOSE_TAB = "window", "close_tab", ["ctrl+x t 0"];
    WINDOW_NEXT_TAB = "window", "next_tab", ["cmd+shift+]", "ctrl+pagedown", "ctrl+x t o"];
    WINDOW_PREV_TAB = "window", "prev_tab", ["cmd+shift+[", "ctrl+pageup", "ctrl+x t O"];
    WINDOW_RENAME_TAB = "window", "rename_tab", ["ctrl+x t r"];
    /// Tab N: Ctrl+N in Mac mode, Alt+N in native Linux mode. The primary modifier goes to the
    /// agent list (`agent_N`).
    WINDOW_TAB_1 = "window", "tab_1", ["macos:ctrl+1", "linux:alt+1", "ctrl+x t 1"];
    WINDOW_TAB_2 = "window", "tab_2", ["macos:ctrl+2", "linux:alt+2"];
    WINDOW_TAB_3 = "window", "tab_3", ["macos:ctrl+3", "linux:alt+3", "ctrl+x t 3"];
    WINDOW_TAB_4 = "window", "tab_4", ["macos:ctrl+4", "linux:alt+4", "ctrl+x t 4"];
    WINDOW_TAB_5 = "window", "tab_5", ["macos:ctrl+5", "linux:alt+5", "ctrl+x t 5"];
    WINDOW_TAB_6 = "window", "tab_6", ["macos:ctrl+6", "linux:alt+6", "ctrl+x t 6"];
    WINDOW_TAB_7 = "window", "tab_7", ["macos:ctrl+7", "linux:alt+7", "ctrl+x t 7"];
    WINDOW_TAB_8 = "window", "tab_8", ["macos:ctrl+8", "linux:alt+8", "ctrl+x t 8"];
    WINDOW_TAB_9 = "window", "tab_9", ["macos:ctrl+9", "linux:alt+9", "ctrl+x t 9"];

    // The agent list.
    /// The Nth agent the left bar's agent list shows (`[gui] jump_counts` says which count).
    WINDOW_AGENT_1 = "window", "agent_1", ["cmd+1", "ctrl+shift+1"];
    WINDOW_AGENT_2 = "window", "agent_2", ["cmd+2", "ctrl+shift+2"];
    WINDOW_AGENT_3 = "window", "agent_3", ["cmd+3", "ctrl+shift+3"];
    WINDOW_AGENT_4 = "window", "agent_4", ["cmd+4", "ctrl+shift+4"];
    WINDOW_AGENT_5 = "window", "agent_5", ["cmd+5", "ctrl+shift+5"];
    WINDOW_AGENT_6 = "window", "agent_6", ["cmd+6", "ctrl+shift+6"];
    WINDOW_AGENT_7 = "window", "agent_7", ["cmd+7", "ctrl+shift+7"];
    WINDOW_AGENT_8 = "window", "agent_8", ["cmd+8", "ctrl+shift+8"];
    WINDOW_AGENT_9 = "window", "agent_9", ["cmd+9", "ctrl+shift+9"];

    // Windows.
    /// A new window on the focused window's profile.
    WINDOW_NEW_WINDOW = "window", "new_window", ["cmd+n", "ctrl+shift+n", "ctrl+x 5 2"];
    /// A new window on a profile you pick.
    WINDOW_NEW_WINDOW_PROFILE = "window", "new_window_profile", [];
    /// The next window, wrapping.
    WINDOW_NEXT_WINDOW = "window", "next_window", ["ctrl+x 5 o"];
    /// Close the window (its agents keep running).
    WINDOW_CLOSE_WINDOW = "window", "close_window", ["ctrl+x 5 0"];

    // Tiles.
    /// Split in the spiral order.
    WINDOW_SPLIT = "window", "split", ["cmd+d", "ctrl+shift+d", "ctrl+x enter"];
    WINDOW_SPLIT_RIGHT = "window", "split_right", ["cmd+shift+\\", "ctrl+x 3"];
    WINDOW_SPLIT_DOWN = "window", "split_down", ["cmd+shift+-", "ctrl+x 2"];
    WINDOW_CLOSE_TILE = "window", "close_tile", ["cmd+w", "ctrl+shift+w", "ctrl+x 0"];
    /// Stop the focused tile's agent (asks first; its conversation stays on disk).
    WINDOW_STOP_AGENT = "window", "stop_agent", ["cmd+shift+w", "ctrl+x S"];
    /// The focused tile's session: archive it, or when it finishes if working; unarchive an archived one.
    WINDOW_ARCHIVE_SESSION = "window", "archive_session", ["cmd+shift+a", "ctrl+shift+a"];
    /// The next tile, wrapping; bars are reached by direction.
    WINDOW_FOCUS_NEXT = "window", "focus_next", ["ctrl+x o"];
    WINDOW_FOCUS_PREV = "window", "focus_prev", ["ctrl+x O"];
    WINDOW_FOCUS_LEFT = "window", "focus_left", ["cmd+alt+left", "ctrl+shift+h", "ctrl+x left"];
    WINDOW_FOCUS_DOWN = "window", "focus_down", ["cmd+alt+down", "ctrl+shift+j", "ctrl+x down"];
    /// Ctrl+Shift+Up, not Ctrl+Shift+K, which is the full palette.
    WINDOW_FOCUS_UP = "window", "focus_up", ["cmd+alt+up", "ctrl+shift+up", "ctrl+x up"];
    WINDOW_FOCUS_RIGHT = "window", "focus_right", ["cmd+alt+right", "ctrl+shift+l", "ctrl+x right"];
    WINDOW_SWAP_LEFT = "window", "swap_left", ["ctrl+x shift+left"];
    WINDOW_SWAP_DOWN = "window", "swap_down", ["ctrl+x shift+down"];
    WINDOW_SWAP_UP = "window", "swap_up", ["ctrl+x shift+up"];
    WINDOW_SWAP_RIGHT = "window", "swap_right", ["ctrl+x shift+right"];
    WINDOW_TALLER = "window", "taller", ["ctrl+x ^"];
    WINDOW_SHORTER = "window", "shorter", ["ctrl+x -"];
    WINDOW_NARROWER = "window", "narrower", ["ctrl+x {"];
    WINDOW_WIDER = "window", "wider", ["ctrl+x }"];
    /// Zoom the tile, or zoom back.
    WINDOW_ZOOM = "window", "zoom", ["ctrl+x 1"];
    /// Maximize the window, or restore it.
    WINDOW_ZOOM_WINDOW = "window", "zoom_window", ["cmd+ctrl+m", "ctrl+shift+m", "ctrl+x z"];
    /// Make everything in the app bigger (`[gui] zoom`). A shifted `=` arrives as `=` or `+` by platform.
    WINDOW_ZOOM_IN = "window", "zoom_in", ["cmd+=", "cmd++", "ctrl+shift+=", "ctrl+shift++"];
    /// Make everything in the app smaller.
    WINDOW_ZOOM_OUT = "window", "zoom_out", ["cmd+-", "ctrl+shift+-", "ctrl+shift+_"];
    /// Back to the app's natural size.
    WINDOW_ZOOM_RESET = "window", "zoom_reset", ["ctrl+x ="];

    // Bars.
    WINDOW_TOGGLE_LEFT_BAR = "window", "toggle_left_bar", ["cmd+b", "ctrl+shift+b", "ctrl+x ["];
    WINDOW_TOGGLE_RIGHT_BAR = "window", "toggle_right_bar", ["cmd+alt+b", "ctrl+shift+alt+b", "ctrl+x ]"];
    /// Open (if hidden) and focus the left sidebar directly.
    WINDOW_FOCUS_LEFT_BAR = "window", "focus_left_bar", ["cmd+0", "ctrl+shift+0", "ctrl+x s"];
    /// Open (if hidden) and focus the right sidebar directly.
    WINDOW_FOCUS_RIGHT_BAR = "window", "focus_right_bar", ["cmd+alt+0", "ctrl+shift+alt+0", "ctrl+x ctrl+s"];
    /// Cycle the agent list scope filter (All / Live / Tab / Project).
    WINDOW_CYCLE_AGENT_SCOPE = "window", "cycle_agent_scope", ["ctrl+x f"];
    /// Cycle the agent list grouping (State / Project / Flat).
    WINDOW_CYCLE_AGENT_GROUP = "window", "cycle_agent_group", ["ctrl+x g"];

    // Views and layouts.
    /// Open a view (agent list, review, jobs, plan, files) in the focused tile.
    WINDOW_OPEN_VIEW = "window", "open_view", ["ctrl+x v"];
    /// Show the focused session's pull request panel.
    WINDOW_SHOW_PR = "window", "show_pr", ["ctrl+x ctrl+p"];
    WINDOW_SHOW_PULL_REQUESTS = "window", "show_pull_requests", ["ctrl+x ctrl+r"];
    /// Pin the view to its session, or unpin it.
    WINDOW_PIN_VIEW = "window", "pin_view", ["ctrl+x p"];
    WINDOW_SAVE_LAYOUT = "window", "save_layout", ["ctrl+x r w"];
    WINDOW_SWITCH_LAYOUT = "window", "switch_layout", ["ctrl+x r j"];
    /// Switch to another profile (or create one).
    WINDOW_SWITCH_PROFILE = "window", "switch_profile", ["ctrl+x P"];

    /// Opens the Settings window (the App menu's Settings item).
    WINDOW_SETTINGS = "window", "settings", ["cmd+,", "ctrl+shift+,"];

    /// Ends the app, after the alert when agents are busy.
    WINDOW_QUIT = "window", "quit", ["cmd+q", "ctrl+x ctrl+c"];
}
