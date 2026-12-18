//! Reach: every key of the window and chat contexts is in a menu, in the palette, or is the composer's own; every
//! context the app routes keys through is set by an element; a toggle's menu item shows the switch.

use crate::gates;
use crate::keys::{self, CONTEXTS, ROUTED};
use crate::menus::{Check, MENUS, Marks, Target};
use crate::palette::{self, Item};
use mu_front::keymap::{self, Keymap};
use std::collections::BTreeSet;

type Id = (&'static str, &'static str);

/// Window actions only the palette offers, each group with its reason.
const PALETTE_ONLY: &[(&[Id], &str)] = &[
    (
        &[
            ("window", "agent_1"),
            ("window", "agent_2"),
            ("window", "agent_3"),
            ("window", "agent_4"),
            ("window", "agent_5"),
            ("window", "agent_6"),
            ("window", "agent_7"),
            ("window", "agent_8"),
            ("window", "agent_9"),
        ],
        "a number key per row of the agent list; nine items would repeat the list",
    ),
    (
        &[
            ("window", "tab_1"),
            ("window", "tab_2"),
            ("window", "tab_3"),
            ("window", "tab_4"),
            ("window", "tab_5"),
            ("window", "tab_6"),
            ("window", "tab_7"),
            ("window", "tab_8"),
            ("window", "tab_9"),
        ],
        "a number key per tab; the tab bar lists them",
    ),
    (
        &[("window", "focus_left"), ("window", "focus_right"), ("window", "focus_up"), ("window", "focus_down")],
        "directional focus is a key chord; the menu has Focus Next and Previous Tile",
    ),
    (
        &[("window", "swap_left"), ("window", "swap_right"), ("window", "swap_up"), ("window", "swap_down")],
        "tile arrangement is by key chord",
    ),
    (
        &[("window", "taller"), ("window", "shorter"), ("window", "wider"), ("window", "narrower")],
        "resizing is by key chord or by dragging a divider",
    ),
    (
        &[("window", "cycle_agent_scope"), ("window", "cycle_agent_group")],
        "the agent list's own keys and header buttons",
    ),
    (
        &[
            ("chat", "pop_queue"),
            ("chat", "edit_external"),
            ("chat", "toggle_todo"),
            ("chat", "preview_attachment"),
            ("chat", "toggle_grow"),
        ],
        "composer and overlay actions, on the session's keys",
    ),
    (&[("chat", "browse_transcript")], "keyboard navigation of the session transcript"),
];

/// Chat binds that are the composer engine's own keys (`mu-front` `composer.rs`): the field reads them, no action
/// stands behind them.
const COMPOSER_KEYS: &[&str] = &[
    "queue",
    "jobs",
    "job_cancel",
    "job_next",
    "job_prev",
    "job_unmark",
    "history_prev",
    "history_next",
    "paste_image",
    "complete",
    "accept_ghost",
    "menu_prev",
    "menu_next",
    "menu_close",
];

fn in_menu(ctx: &str, name: &str) -> bool {
    MENUS.iter().flat_map(|m| m.items).any(|i| matches!(i.target, Target::Key(c, n) if c == ctx && n == name))
}

#[test]
fn every_window_and_chat_bind_is_in_a_menu_or_the_palette_or_is_a_composer_key() {
    let km = Keymap::defaults();
    let in_palette: BTreeSet<Id> = palette::actions(&km, false)
        .into_iter()
        .filter_map(|i| if let Item::Action { ctx, name, .. } = i { Some((ctx, name)) } else { None })
        .collect();
    let (mut palette_only, mut composer) = (BTreeSet::new(), BTreeSet::new());
    for b in keymap::all().filter(|b| matches!(b.ctx, "window" | "chat") && keys::live(&km, b)) {
        let id = (b.ctx, b.name);
        match (in_menu(b.ctx, b.name), in_palette.contains(&id)) {
            (true, _) => {}
            (false, true) => {
                palette_only.insert(id);
            }
            (false, false) => {
                composer.insert(id);
            }
        }
    }
    let listed: BTreeSet<Id> = PALETTE_ONLY.iter().flat_map(|(ids, _)| ids.iter().copied()).collect();
    assert_eq!(palette_only, listed, "a bind the palette alone offers is listed in PALETTE_ONLY with its reason");
    let keys: BTreeSet<Id> = COMPOSER_KEYS.iter().map(|n| ("chat", *n)).collect();
    assert_eq!(composer, keys, "a bind no menu or palette row offers is a composer key, listed in COMPOSER_KEYS");
}

#[test]
fn the_session_menu_offers_rename_and_fork() {
    let session = MENUS.iter().find(|m| m.title == "Session").expect("a Session menu");
    for name in ["rename", "fork"] {
        assert!(
            session.items.iter().any(|i| matches!(i.target, Target::Slash(n) if n == name)),
            "/{name} is in the Session menu"
        );
    }
}

/// The contexts an element sets with `key_context`: its literal, or the literals of the functions that choose it.
fn set_contexts() -> BTreeSet<String> {
    const CHOOSERS: &[&str] = &["key_mode", "agents_context"];
    let mut out = BTreeSet::new();
    for src in gates::sources() {
        for off in src.find_all(".key_context(", false) {
            let at = off + ".key_context(".len();
            if let Some(s) = src.strings.iter().find(|s| s.offset >= at && s.offset <= at + 1) {
                out.extend(s.text.split_whitespace().map(str::to_string));
            }
        }
        for (name, open, close) in src.fns() {
            if CHOOSERS.contains(&name.as_str()) {
                for s in src.strings.iter().filter(|s| s.offset > open && s.offset < close) {
                    out.insert(s.text.clone());
                }
            }
        }
    }
    out
}

#[test]
fn every_context_the_app_routes_keys_through_is_set_by_an_element() {
    let set = set_contexts();
    for ctx in ROUTED {
        assert!(set.contains(ctx), "no element has key_context {ctx:?}: its binds never arrive");
        assert!(keymap::all().any(|b| b.ctx == ctx), "{ctx:?} has no binds");
    }
    for ctx in CONTEXTS.iter().filter(|c| !ROUTED.contains(c)) {
        assert!(
            matches!(*ctx, "editor" | "review"),
            "{ctx:?} is read but not routed: only the composer engine's and the dock's contexts are"
        );
        assert!(!set.contains(*ctx), "{ctx:?} is set by an element, so it is routed");
    }
}

#[test]
fn toggle_items_show_their_state() {
    let toggles: Vec<_> = MENUS
        .iter()
        .flat_map(|m| m.items)
        // Passing checks are a panel-local disclosure, not a window or session display switch.
        .filter(
            |i| matches!(i.target, Target::Key(c, n) if n.starts_with("toggle_") && (c, n) != ("pr", "toggle_passing")),
        )
        .collect();
    assert!(toggles.len() >= 4, "the sidebars and the two display switches toggle");
    for item in &toggles {
        assert!(item.check.is_some(), "{} toggles a switch but shows no state", item.label);
    }
    let off = Marks::default();
    for (check, on) in [
        (Check::LeftBar, Marks { left_bar: true, ..off }),
        (Check::RightBar, Marks { right_bar: true, ..off }),
        (Check::Thinking, Marks { thinking: true, ..off }),
        (Check::Expanded, Marks { expanded: true, ..off }),
    ] {
        let items: Vec<_> = MENUS.iter().flat_map(|m| m.items).filter(|i| i.check == Some(check)).collect();
        assert_eq!(items.len(), 1, "{check:?} is shown by one item");
        assert!(!items[0].is_checked(&off) && items[0].is_checked(&on), "{}", items[0].label);
        for other in MENUS.iter().flat_map(|m| m.items).filter(|i| i.check != Some(check)) {
            assert!(!other.is_checked(&on), "{} does not follow {check:?}", other.label);
        }
    }
}
