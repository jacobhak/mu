//! The bridge between mu's keymap (mu-front) and GPUI: a GPUI keystroke becomes a mu-front `Key`, and
//! every bind of the keymap, with the user's `[keys.<context>]` overrides, becomes GPUI key bindings
//! that run one action, `Run`, carrying the bind's context and name.

use gpui::{Action, App, KeyBinding, KeyBindingContextPredicate, Keystroke};
use mu_base::config::{Keyboard, MuKeys};
use mu_front::keymap::{self, Bind, Chord, Keymap, Seq};
use mu_front::keys::{Key, KeyCode, Mods};
use std::cell::Cell;
use std::rc::Rc;

// GPUI installs bindings for the whole app. Hints on its UI thread must use the same keyboard in every window.
thread_local! {
    static MAC_KEYS: Cell<bool> = const { Cell::new(true) };
}

pub fn set_keyboard(k: Keyboard) {
    MAC_KEYS.set(cfg!(target_os = "macos") || k == Keyboard::Mac);
}

pub fn mac() -> bool {
    MAC_KEYS.get()
}

fn os() -> &'static str {
    if mac() { "macos" } else { "linux" }
}

pub fn defaults() -> Keymap {
    Keymap::defaults_for(os())
}

/// The keymap of `cfg` over the defaults of the app's shortcut set, and its warnings.
pub fn build(cfg: &MuKeys) -> (Keymap, Vec<String>) {
    Keymap::build_for(cfg, os())
}

/// What every key binding runs: the action `name` of the keymap context `ctx`. One action type for all
/// of them, so a rebinding in `[keys]` needs no new type.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = mu, no_json)]
pub struct Run {
    pub ctx: &'static str,
    pub name: &'static str,
}

/// The keymap contexts the app reads. The others are the terminal's: `wizard`, `terminal`, and `app` and
/// `jobs_confirm` (Ctrl-C and the kill-all answer, which the app has the alert for).
pub const CONTEXTS: [&str; 14] = [
    "chat",
    "editor",
    "jobs",
    "jobs_input",
    "reply",
    "review",
    "select",
    "window",
    "palette",
    "pr",
    "pr_diff",
    "pr_write",
    "pr_diff_write",
    "pull_requests",
];

/// The contexts some element sets with `key_context`: GPUI routes their keys as a `Run`. The rest of `CONTEXTS` is
/// read straight off the keystroke (`editor` by the composer's engine, `review` by the dock).
pub const ROUTED: [&str; 12] = [
    "chat",
    "jobs",
    "jobs_input",
    "reply",
    "select",
    "window",
    "palette",
    "pr",
    "pr_diff",
    "pr_write",
    "pr_diff_write",
    "pull_requests",
];

/// Whether the app acts on `b`: its context is read, and it is not a chat bind that only plain letters reach (they
/// are typed into the composer, never bound: the TUI's `k` and `x` on a marked job). A bind with no key left is the
/// user's own choice and stays.
pub fn live(km: &Keymap, b: &Bind) -> bool {
    let seqs = km.seqs(b);
    CONTEXTS.contains(&b.ctx) && (b.ctx != "chat" || seqs.is_empty() || seqs.iter().any(|s| !types_text(b.ctx, s)))
}

/// The `window` actions the app carries out: the shell's `window_action`, and the app's own (`app.rs`: quit,
/// settings, closing the last tile, and the windows' own: `APP_ACTIONS`). A test runs each through the shell.
pub const WINDOW_ACTIONS: &[&str] = &[
    "agent_palette",
    "full_palette",
    "next_request",
    "new_tab",
    "close_tab",
    "next_tab",
    "prev_tab",
    "rename_tab",
    "tab_1",
    "tab_2",
    "tab_3",
    "tab_4",
    "tab_5",
    "tab_6",
    "tab_7",
    "tab_8",
    "tab_9",
    "agent_1",
    "agent_2",
    "agent_3",
    "agent_4",
    "agent_5",
    "agent_6",
    "agent_7",
    "agent_8",
    "agent_9",
    "new_window",
    "new_window_profile",
    "next_window",
    "close_window",
    "split",
    "split_right",
    "split_down",
    "close_tile",
    "stop_agent",
    "focus_next",
    "focus_prev",
    "focus_left",
    "focus_down",
    "focus_up",
    "focus_right",
    "swap_left",
    "swap_down",
    "swap_up",
    "swap_right",
    "taller",
    "shorter",
    "narrower",
    "wider",
    "zoom",
    "zoom_window",
    "zoom_in",
    "zoom_out",
    "zoom_reset",
    "toggle_left_bar",
    "toggle_right_bar",
    "focus_left_bar",
    "focus_right_bar",
    "cycle_agent_scope",
    "cycle_agent_group",
    "open_view",
    "show_pr",
    "show_pull_requests",
    "pin_view",
    "save_layout",
    "switch_layout",
    "switch_profile",
    "settings",
    "quit",
];

/// The `window` actions the app takes itself (`app.rs`), as they are about the windows, not what one shows.
pub const APP_ACTIONS: &[&str] =
    &["quit", "settings", "new_window", "new_window_profile", "next_window", "close_window"];

/// The `chat` actions a session carries out on top of the composer's own keys (`session.rs` `on_run`).
pub const CHAT_ACTIONS: &[&str] = &[
    "abort",
    "cycle_thinking",
    "pop_queue",
    "toggle_thinking",
    "toggle_expanded",
    "model_picker",
    "mode_picker",
    "folder_picker",
    "host_picker",
    "toggle_todo",
    "preview_attachment",
    "toggle_grow",
    "browse_transcript",
    "reply",
    "edit_external",
];

/// Whether the app carries out the bind `ctx`.`name`: what a menu or the palette may offer.
pub fn handled(ctx: &str, name: &str) -> bool {
    match ctx {
        "window" => WINDOW_ACTIONS.contains(&name),
        "chat" => CHAT_ACTIONS.contains(&name),
        "pr" => pr_command(name).is_some(),
        "pr_write" => pr_write_command(name).is_some(),
        "pr_diff" | "pr_diff_write" => mu_front::keymap::Action::from_id(ctx, name).is_some(),
        _ => false,
    }
}

/// The panel command a `pr` action names, whether invoked by a scoped key or a menu item.
pub(crate) fn pr_command(name: &str) -> Option<crate::pr_panel::Command> {
    use crate::pr_panel::Command;
    Some(match name {
        "merge" => Command::Merge,
        "merge_options" => Command::MergeOptions,
        "method_squash" => Command::Method(mu_github::MergeMethod::Squash),
        "method_merge" => Command::Method(mu_github::MergeMethod::Merge),
        "method_rebase" => Command::Method(mu_github::MergeMethod::Rebase),
        "commit_title" => Command::CommitTitle,
        "commit_message" => Command::CommitMessage,
        "auto_merge" => Command::AutoMerge,
        "delete_after" => Command::DeleteAfter,
        "delete_branch" => Command::DeleteBranch,
        "update_branch" => Command::UpdateBranch,
        "reopen" => Command::Reopen,
        "draft" => Command::Draft,
        "edit" => Command::Edit,
        "merge_stack" => Command::MergeStack,
        "close" => Command::Close,
        "ready" => Command::Ready,
        "rerun" => Command::Rerun,
        "send" => Command::Send,
        "open" => Command::Open,
        "refresh" => Command::Refresh,
        "copy_url" => Command::CopyUrl,
        "rebase_stack" => Command::RebaseStack,
        "activate" => Command::Activate,
        "back" => Command::Back,
        "toggle_passing" => Command::TogglePassing,
        "files" => Command::Files,
        "check_log" => Command::CheckLog,
        "conversation" => Command::Conversation,
        "edit_comment" => Command::EditComment,
        "delete_comment" => Command::DeleteComment,
        "reply" => Command::Reply,
        "resolve" => Command::Resolve,
        "send_review" => Command::SendReview,
        "dismiss_review" => Command::DismissReview,
        _ => return None,
    })
}

pub(crate) fn pr_write_command(name: &str) -> Option<crate::pr_panel::Command> {
    use crate::pr_panel::Command;
    match name {
        "post" => Some(Command::WriteReviewText),
        "cancel" => Some(Command::CancelReviewText),
        _ => None,
    }
}

/// The modifiers GPUI reports, as mu-front names them.
pub fn mods_of(m: &gpui::Modifiers) -> Mods {
    let mut mods = Mods::NONE;
    for (on, flag) in [(m.control, Mods::CTRL), (m.alt, Mods::ALT), (m.shift, Mods::SHIFT), (m.platform, Mods::SUPER)] {
        if on {
            mods |= flag;
        }
    }
    mods
}

/// Whether `held` is exactly the modifiers of one of `bind`'s chords: the moment to show what its keys reach.
pub fn holds_modifiers_of(km: &Keymap, bind: &Bind, held: Mods) -> bool {
    held != Mods::NONE && km.chords(bind).iter().any(|c| c.key().mods == held)
}

/// A key as mu-front reads it, from what GPUI reports. `None` for a key mu has no name for.
pub fn key_of(ks: &Keystroke) -> Option<Key> {
    let m = &ks.modifiers;
    let mods = mods_of(m);
    let held = m.control || m.alt || m.platform;
    let code = match ks.key.as_str() {
        "enter" => KeyCode::Enter,
        "escape" => KeyCode::Esc,
        "tab" => KeyCode::Tab,
        "backspace" => KeyCode::Backspace,
        "delete" => KeyCode::Delete,
        "insert" => KeyCode::Insert,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "pageup" => KeyCode::PageUp,
        "pagedown" => KeyCode::PageDown,
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "space" => KeyCode::Char(' '),
        f if f.len() > 1 && f.starts_with('f') && f[1..].bytes().all(|b| b.is_ascii_digit()) => {
            // gate: allow(swallowed-error) a function key out of range is no key: the chord does not parse (None)
            KeyCode::F(f[1..].parse().ok().filter(|n| (1..=24).contains(n))?)
        }
        other => {
            let mut cs = other.chars();
            let c = match (cs.next(), cs.next()) {
                (Some(c), None) => c,
                _ => return None,
            };
            // With no command modifier held, the key is the character it types: Shift+a is `A`, Shift+/ is `?`.
            // GPUI reports no `key_char` for some keystrokes, so a shifted letter is capitalised here as well.
            let typed = ks.key_char.as_deref().and_then(|t| {
                let mut cs = t.chars();
                match (cs.next(), cs.next()) {
                    (Some(c), None) if !held && !c.is_control() => Some(c),
                    _ => None,
                }
            });
            let shifted = || {
                let mut up = c.to_uppercase();
                match (m.shift && !held, up.next(), up.next()) {
                    (true, Some(u), None) => u,
                    _ => c,
                }
            };
            KeyCode::Char(typed.unwrap_or_else(shifted))
        }
    };
    Some(Key::new(code, mods))
}

/// The primitive keys of text fields and lists, which no keymap action names: every view reads them through here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prim {
    Submit,
    Cancel,
    Backspace,
    Delete,
    Tab,
    Space,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
}

impl Prim {
    fn code(self) -> KeyCode {
        match self {
            Prim::Submit => KeyCode::Enter,
            Prim::Cancel => KeyCode::Esc,
            Prim::Backspace => KeyCode::Backspace,
            Prim::Delete => KeyCode::Delete,
            Prim::Tab => KeyCode::Tab,
            Prim::Space => KeyCode::Char(' '),
            Prim::Up => KeyCode::Up,
            Prim::Down => KeyCode::Down,
            Prim::Left => KeyCode::Left,
            Prim::Right => KeyCode::Right,
            Prim::Home => KeyCode::Home,
            Prim::End => KeyCode::End,
            Prim::PageUp => KeyCode::PageUp,
            Prim::PageDown => KeyCode::PageDown,
        }
    }

    /// The key itself, as a press of it is fed to a handler.
    pub fn key(self) -> Key {
        Key::plain(self.code())
    }
}

/// Whether `key` is `p` with no modifier held.
pub fn is(key: &Key, p: Prim) -> bool {
    is_with(key, p, Mods::NONE)
}

/// Whether `key` is `p` with exactly the modifiers `mods` held.
pub fn is_with(key: &Key, p: Prim, mods: Mods) -> bool {
    key.code == p.code() && key.mods == mods
}

/// Whether `key` is `p`, whatever modifiers are held.
pub fn is_any(key: &Key, p: Prim) -> bool {
    key.code == p.code()
}

/// Whether `key` is Shift+Tab, however it is reported: Tab with Shift held, or the terminals' back-tab.
pub fn is_back_tab(key: &Key) -> bool {
    is_with(key, Prim::Tab, Mods::SHIFT)
        || (key.code == KeyCode::BackTab && matches!(key.mods, Mods::NONE | Mods::SHIFT))
}

/// Whether a keystroke is `p` with no modifier held.
pub fn stroke_is(ks: &Keystroke, p: Prim) -> bool {
    key_of(ks).is_some_and(|k| is(&k, p))
}

/// The character `key` types: a printable one with no command modifier held.
pub fn typed(key: &Key) -> Option<char> {
    match key.code {
        KeyCode::Char(c) if !c.is_control() && !key.mods.intersects(Mods::CTRL | Mods::ALT | Mods::SUPER) => Some(c),
        _ => None,
    }
}

/// The key of a typed character.
pub fn char_key(c: char) -> Key {
    Key::plain(KeyCode::Char(c))
}

/// Whether `key` is a character key (with any modifiers).
pub fn is_char(key: &Key) -> bool {
    matches!(key.code, KeyCode::Char(_))
}

/// The digit of a plain `0`-`9`.
pub fn digit(key: &Key) -> Option<u32> {
    match key.code {
        KeyCode::Char(c) if key.mods == Mods::NONE => c.to_digit(10),
        _ => None,
    }
}

/// The digit of a `0`-`9` with any modifiers: the key of a numbered window action.
pub fn digit_any(key: &Key) -> Option<u32> {
    match key.code {
        KeyCode::Char(c) => c.to_digit(10),
        _ => None,
    }
}

/// The key a picker takes for its row `i` (the numbers 1-9).
pub fn pick(i: usize) -> Option<Key> {
    let c = char::from_digit(i as u32 + 1, 10).filter(|_| i < 9)?;
    Some(Key::plain(KeyCode::Char(c)))
}

/// The key a yes-or-no picker takes for its answer.
pub fn answer(yes: bool) -> Key {
    Key::plain(KeyCode::Char(if yes { 'y' } else { 'n' }))
}

/// What a hint shows for a key (`RET`, `Esc`, `y`), in the names `ux::copy::keys` draws for the platform.
pub fn hint(key: &Key) -> String {
    mac_chord(&Chord::of_key(key))
}

/// The binding a hint shows for `b`, as the keymap resolves it (so `[keys]` overrides show): on macOS the first
/// sequence held with Cmd, as glyphs (`⌘T`, `⌃X P`); elsewhere the first one without it, as words (`Ctrl+Shift+T`).
/// A bind with neither takes its first sequence. Empty when unbound.
pub fn primary_label(km: &Keymap, b: &Bind, mac: bool) -> String {
    let seqs = km.seqs(b);
    let own = |s: &&Seq| s.chords().first().is_some_and(|c| c.key().mods.contains(Mods::SUPER) == mac);
    let Some(seq) = seqs.iter().find(own).or(seqs.first()) else { return String::new() };
    if mac {
        let emacs = seq.chords().iter().map(mac_chord).collect::<Vec<_>>().join(" ");
        crate::ux::copy::keys_for(true, &emacs)
    } else {
        seq.label()
    }
}

/// The bind of `tab_N` for the tab at index `n` (the first nine have one).
pub fn tab_bind(n: usize) -> Option<&'static Bind> {
    use keymap::*;
    [
        &WINDOW_TAB_1,
        &WINDOW_TAB_2,
        &WINDOW_TAB_3,
        &WINDOW_TAB_4,
        &WINDOW_TAB_5,
        &WINDOW_TAB_6,
        &WINDOW_TAB_7,
        &WINDOW_TAB_8,
        &WINDOW_TAB_9,
    ]
    .get(n)
    .copied()
}

/// The bind of `agent_N` for the agent row at index `n` (the first nine have one).
pub fn agent_bind(n: usize) -> Option<&'static Bind> {
    use keymap::*;
    [
        &WINDOW_AGENT_1,
        &WINDOW_AGENT_2,
        &WINDOW_AGENT_3,
        &WINDOW_AGENT_4,
        &WINDOW_AGENT_5,
        &WINDOW_AGENT_6,
        &WINDOW_AGENT_7,
        &WINDOW_AGENT_8,
        &WINDOW_AGENT_9,
    ]
    .get(n)
    .copied()
}

/// `primary_label` for the platform the app runs on.
pub fn primary(km: &Keymap, b: &Bind) -> String {
    primary_label(km, b, mac())
}

/// A primitive key spelt for the platform, as a hint shows it (`⎋`, `Esc`, `End`).
pub fn prim_label(p: Prim) -> String {
    crate::ux::copy::keys(&hint(&p.key()))
}

/// What a hint shows for the picker key of row `i`.
pub fn pick_hint(i: usize) -> String {
    // gate: allow(swallowed-error) a row with no picker key shows no hint
    pick(i).map(|k| hint(&k)).unwrap_or_default()
}

/// A text edit the fields share beyond typing and Backspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Text {
    Paste,
    KillLine,
    KillWord,
}

pub fn text_edit(key: &Key) -> Option<Text> {
    let held = key.mods;
    let ctrl_only = held == Mods::CTRL;
    match key.code {
        KeyCode::Char('v' | 'V') if held.intersects(Mods::SUPER | Mods::CTRL) => Some(Text::Paste),
        KeyCode::Insert if held == Mods::SHIFT => Some(Text::Paste),
        KeyCode::Backspace if held.intersects(Mods::SUPER | Mods::CTRL) => Some(Text::KillLine),
        KeyCode::Char('u') if ctrl_only => Some(Text::KillLine),
        KeyCode::Backspace if held.contains(Mods::ALT) => Some(Text::KillWord),
        KeyCode::Char('w') if ctrl_only => Some(Text::KillWord),
        _ => None,
    }
}

/// A motion every list and scrolling view shares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    HalfUp,
    HalfDown,
    Top,
    Bottom,
}

/// The motion a key stands for: the arrows, Ctrl+P and Ctrl+N, the page keys and the ends. With `letters` (a view
/// with no text field) the vi keys as well: `h j k l`, `g` and `G`, Ctrl+U and Ctrl+D.
pub fn motion(key: &Key, letters: bool) -> Option<Move> {
    let ctrl = key.mods == Mods::CTRL;
    let plain = key.mods == Mods::NONE;
    let shifted = key.mods == Mods::NONE || key.mods == Mods::SHIFT;
    Some(match key.code {
        KeyCode::Up if plain => Move::Up,
        KeyCode::Char('p') if ctrl => Move::Up,
        KeyCode::Char('k') if letters && plain => Move::Up,
        KeyCode::Down if plain => Move::Down,
        KeyCode::Char('n') if ctrl => Move::Down,
        KeyCode::Char('j') if letters && plain => Move::Down,
        KeyCode::Left if plain => Move::Left,
        KeyCode::Char('h') if letters && plain => Move::Left,
        KeyCode::Right if plain => Move::Right,
        KeyCode::Char('l') if letters && plain => Move::Right,
        KeyCode::PageUp if plain => Move::PageUp,
        KeyCode::PageDown if plain => Move::PageDown,
        KeyCode::Char('u') if letters && ctrl => Move::HalfUp,
        KeyCode::Char('d') if letters && ctrl => Move::HalfDown,
        KeyCode::Home if plain => Move::Top,
        KeyCode::Char('g') if letters && plain => Move::Top,
        KeyCode::End if plain => Move::Bottom,
        KeyCode::Char('G') if letters && shifted => Move::Bottom,
        _ => return None,
    })
}

#[derive(Clone, Copy)]
pub(crate) enum UsageAction {
    Tab(usize),
    NextTab,
    PrevTab,
    Range(usize),
    Refresh,
}

pub(crate) fn usage_action(key: &Key) -> Option<UsageAction> {
    if is_back_tab(key) {
        return Some(UsageAction::PrevTab);
    }
    if key.mods != Mods::NONE {
        return None;
    }
    Some(match key.code {
        KeyCode::Tab => UsageAction::NextTab,
        KeyCode::Char('l') => UsageAction::Tab(0),
        KeyCode::Char('c') => UsageAction::Tab(1),
        KeyCode::Char('t') => UsageAction::Tab(2),
        KeyCode::Char(n @ '1'..='4') => UsageAction::Range(n as usize - '1' as usize),
        KeyCode::Char('r') => UsageAction::Refresh,
        _ => return None,
    })
}

/// Scrolls a view using the app's standard non-editing motion keys.
pub(crate) fn scroll_handle_key(handle: &gpui::ScrollHandle, ev: &gpui::KeyDownEvent) -> bool {
    let Some(mv) = key_of(&ev.keystroke).and_then(|k| motion(&k, true)) else { return false };
    let cur = handle.offset();
    let max_y = f32::from(handle.max_offset().y).max(0.0);
    let step = 48.0_f32;
    let page = 240.0_f32;
    let next_y: f32 = match mv {
        Move::Down => f32::from(cur.y) - step,
        Move::Up => f32::from(cur.y) + step,
        Move::PageDown | Move::HalfDown => f32::from(cur.y) - page,
        Move::PageUp | Move::HalfUp => f32::from(cur.y) + page,
        Move::Top => 0.0,
        Move::Bottom => -max_y,
        Move::Left | Move::Right => return false,
    };
    let clamped = next_y.clamp(-max_y, 0.0);
    handle.set_offset(gpui::point(cur.x, gpui::px(clamped)));
    true
}

/// A chord in the Emacs-style names `ux::copy::keys` draws for the platform (`s-p` is Cmd+P).
pub fn mac_chord(c: &Chord) -> String {
    let Key { code, mods } = c.key();
    let shift = mods.contains(Mods::SHIFT)
        || code == KeyCode::BackTab
        || matches!(code, KeyCode::Char(ch) if ch.is_uppercase() && mods != Mods::NONE);
    let mut out = String::new();
    for (on, prefix) in [
        (mods.contains(Mods::CTRL), "C-"),
        (mods.contains(Mods::ALT), "M-"),
        (shift, "S-"),
        (mods.contains(Mods::SUPER), "s-"),
    ] {
        if on {
            out.push_str(prefix);
        }
    }
    let name = match code {
        KeyCode::Char(' ') => "Space".to_string(),
        KeyCode::Char(ch) => ch.to_string(),
        KeyCode::Enter => "RET".into(),
        KeyCode::Esc => "Esc".into(),
        KeyCode::Tab | KeyCode::BackTab => "Tab".into(),
        KeyCode::Backspace => "Backspace".into(),
        KeyCode::Delete => "Delete".into(),
        KeyCode::Insert => "Insert".into(),
        KeyCode::Home => "Home".into(),
        KeyCode::End => "End".into(),
        KeyCode::PageUp => "PageUp".into(),
        KeyCode::PageDown => "PageDown".into(),
        KeyCode::Up => "Up".into(),
        KeyCode::Down => "Down".into(),
        KeyCode::Left => "Left".into(),
        KeyCode::Right => "Right".into(),
        KeyCode::F(n) => format!("F{n}"),
    };
    out.push_str(&name);
    out
}

/// One chord in GPUI's binding syntax (`ctrl-shift-h`, `cmd-p`, `escape`).
pub fn chord_string(c: &Chord) -> String {
    let Key { code, mods } = c.key();
    let (mut ctrl, mut alt, mut shift, mut cmd) =
        (mods.contains(Mods::CTRL), mods.contains(Mods::ALT), mods.contains(Mods::SHIFT), mods.contains(Mods::SUPER));
    let key = match code {
        KeyCode::Char(' ') => "space".to_string(),
        KeyCode::Char(ch) if ch.is_uppercase() => {
            // A capital is a shifted letter.
            shift = true;
            ch.to_lowercase().collect()
        }
        KeyCode::Char(ch) => ch.to_string(),
        KeyCode::Enter => "enter".into(),
        KeyCode::Esc => "escape".into(),
        KeyCode::Tab => "tab".into(),
        KeyCode::BackTab => {
            shift = true;
            "tab".into()
        }
        KeyCode::Backspace => "backspace".into(),
        KeyCode::Delete => "delete".into(),
        KeyCode::Insert => "insert".into(),
        KeyCode::Home => "home".into(),
        KeyCode::End => "end".into(),
        KeyCode::PageUp => "pageup".into(),
        KeyCode::PageDown => "pagedown".into(),
        KeyCode::Up => "up".into(),
        KeyCode::Down => "down".into(),
        KeyCode::Left => "left".into(),
        KeyCode::Right => "right".into(),
        KeyCode::F(n) => format!("f{n}"),
    };
    let mut out = String::new();
    for (on, name) in [(&mut ctrl, "ctrl-"), (&mut alt, "alt-"), (&mut shift, "shift-"), (&mut cmd, "cmd-")] {
        if *on {
            out.push_str(name);
        }
    }
    out.push_str(&key);
    out
}

/// A sequence in GPUI's binding syntax: the chords, separated by spaces.
pub fn seq_string(s: &Seq) -> String {
    s.chords().iter().map(chord_string).collect::<Vec<_>>().join(" ")
}

/// The bindings `install` registered last.
struct Installed(Vec<Planned>);

impl gpui::Global for Installed {}

/// A binding to make: `keystrokes` in `ctx` runs `Run { ctx, name }`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Planned {
    pub ctx: &'static str,
    pub name: &'static str,
    pub keystrokes: String,
}

/// Every key sequence of every bind the app reads, as the keymap resolves them (defaults with the
/// `[keys]` overrides).
pub fn plan(km: &Keymap) -> Vec<Planned> {
    keymap::all()
        .filter(|b: &&Bind| ROUTED.contains(&b.ctx))
        .flat_map(|b| {
            km.seqs(b).into_iter().filter(move |s| !types_text(b.ctx, s)).map(move |s| Planned {
                ctx: b.ctx,
                name: b.name,
                keystrokes: seq_string(&s),
            })
        })
        .collect()
}

/// A plain character in a context whose element takes typed text: a binding would swallow the letter. The TUI's
/// `k` and `x` (cancel a marked job) are of this kind; they are gated on a state the app has no part in.
fn types_text(ctx: &str, s: &Seq) -> bool {
    let Key { code, mods } = s.chords()[0].key();
    matches!(ctx, "chat" | "editor" | "pr_write" | "pr_diff_write")
        && matches!(code, KeyCode::Char(_))
        && !(mods.contains(Mods::CTRL) || mods.contains(Mods::ALT) || mods.contains(Mods::SUPER))
}

/// The keymap's warnings with each `context.action` id named as the Keys pane names it (`toggle thinking`).
pub fn plain_warnings(warnings: Vec<String>) -> Vec<String> {
    let mut ids: Vec<(String, String)> =
        keymap::all().map(|b| (format!("{}.{}", b.ctx, b.name), b.name.replace('_', " "))).collect();
    ids.sort_by_key(|(id, _)| std::cmp::Reverse(id.len()));
    warnings.into_iter().map(|w| ids.iter().fold(w, |w, (id, label)| w.replace(id.as_str(), label))).collect()
}

/// Binds the keymap's keys in GPUI. Returns the warnings of the config's `[keys]` (an unknown action,
/// a chord that does not parse, a clash), to show at start-up.
///
/// Called again when Settings changes a key: GPUI has no way to unbind one, so a keystroke the earlier call bound
/// that the new plan no longer has is bound to `NoAction` first (the new bindings come after it and win).
pub fn install(cx: &mut App, cfg: &MuKeys) -> Vec<String> {
    let (km, warnings) = build(cfg);
    bind(cx, &km, plain_warnings(warnings))
}

/// The window the user is in has its own `[keys]` (its profile's): its keymap's bindings are the ones in effect.
/// Binds them only when they differ from the ones in effect; returns whether they did.
pub fn follow(cx: &mut App, km: &Keymap) -> bool {
    let planned = plan(km);
    if cx.try_global::<Installed>().is_some_and(|i| i.0 == planned) {
        return false;
    }
    bind(cx, km, Vec::new());
    true
}

// gpui-component picks its Input shortcuts at compile time, independently of the app keymap.
#[cfg(target_os = "linux")]
fn mac_input_keys() -> Vec<KeyBinding> {
    use gpui_component::input as edit;
    let input = Some("Input");
    vec![
        KeyBinding::new("cmd-a", edit::SelectAll, input),
        KeyBinding::new("cmd-c", edit::Copy, input),
        KeyBinding::new("cmd-c", edit::Copy, Some("Root")),
        KeyBinding::new("cmd-x", edit::Cut, input),
        KeyBinding::new("cmd-v", edit::Paste, input),
        KeyBinding::new("cmd-z", edit::Undo, input),
        KeyBinding::new("cmd-shift-z", edit::Redo, input),
        KeyBinding::new("ctrl-a", edit::MoveHome, input),
        KeyBinding::new("ctrl-e", edit::MoveEnd, input),
        KeyBinding::new("ctrl-shift-a", edit::SelectToStartOfLine, input),
        KeyBinding::new("ctrl-shift-e", edit::SelectToEndOfLine, input),
        KeyBinding::new("ctrl-backspace", edit::Backspace, input),
        KeyBinding::new("cmd-backspace", edit::DeleteToBeginningOfLine, input),
        KeyBinding::new("cmd-delete", edit::DeleteToEndOfLine, input),
        KeyBinding::new("alt-backspace", edit::DeleteToPreviousWordStart, input),
        KeyBinding::new("alt-delete", edit::DeleteToNextWordEnd, input),
        KeyBinding::new("alt-left", edit::MoveToPreviousWord, input),
        KeyBinding::new("alt-right", edit::MoveToNextWord, input),
        KeyBinding::new("cmd-left", edit::MoveHome, input),
        KeyBinding::new("cmd-right", edit::MoveEnd, input),
        KeyBinding::new("cmd-up", edit::MoveToStart, input),
        KeyBinding::new("cmd-down", edit::MoveToEnd, input),
        KeyBinding::new("cmd-shift-left", edit::SelectToStartOfLine, input),
        KeyBinding::new("cmd-shift-right", edit::SelectToEndOfLine, input),
        KeyBinding::new("cmd-shift-up", edit::SelectToStart, input),
        KeyBinding::new("cmd-shift-down", edit::SelectToEnd, input),
        KeyBinding::new("cmd-]", edit::Indent, input),
        KeyBinding::new("cmd-[", edit::Outdent, input),
        KeyBinding::new("cmd-f", edit::Search, input),
        KeyBinding::new("cmd-shift-f", edit::Replace, input),
        KeyBinding::new("cmd-.", edit::ToggleCodeActions, input),
    ]
}

fn bind(cx: &mut App, km: &Keymap, mut warnings: Vec<String>) -> Vec<String> {
    let mut bindings = Vec::new();
    let planned = plan(km);
    // gate: allow(swallowed-error) no earlier install: nothing to unbind
    let before = cx.try_global::<Installed>().map(|i| i.0.clone()).unwrap_or_default();
    let first = before.is_empty();
    for old in &before {
        if !planned.iter().any(|p| p.ctx == old.ctx && p.keystrokes == old.keystrokes) {
            let predicate = match KeyBindingContextPredicate::parse(old.ctx) {
                Ok(p) => Some(Rc::new(p)),
                Err(e) => {
                    warnings.push(format!("{}: `{}` could not be unbound: {e}", old.ctx, old.keystrokes));
                    continue;
                }
            };
            match KeyBinding::load(&old.keystrokes, Box::new(gpui::NoAction {}), predicate, false, None, cx) {
                Ok(b) => bindings.push(b),
                Err(e) => warnings.push(format!("{}: `{}` could not be unbound: {e}", old.ctx, old.keystrokes)),
            }
        }
    }
    cx.set_global(Installed(planned.clone()));
    for p in planned {
        if before.contains(&p) {
            continue;
        }
        let predicate = match KeyBindingContextPredicate::parse(p.ctx) {
            Ok(p) => Some(Rc::new(p)),
            Err(e) => {
                warnings.push(format!("{}.{}: the context is not valid: {e}", p.ctx, p.name));
                continue;
            }
        };
        let action = Box::new(Run { ctx: p.ctx, name: p.name });
        match KeyBinding::load(&p.keystrokes, action, predicate, false, None, cx) {
            Ok(b) => bindings.push(b),
            Err(e) => {
                warnings.push(format!("{}.{}: `{}` is not a key GPUI can bind: {e}", p.ctx, p.name, p.keystrokes))
            }
        }
    }
    if first {
        // gpui-component's `Root` binds Tab and Shift+Tab to its focus traversal, which takes the key before any key
        // handler sees it: the dock's note key (Tab) and its back key (Shift+Tab) never arrived. A `NoAction` in the
        // window's context out-ranks the Root's; the binds of the keymap in deeper contexts (`chat.complete`) still win.
        bindings.push(KeyBinding::new("tab", gpui::NoAction {}, Some("window")));
        bindings.push(KeyBinding::new("shift-tab", gpui::NoAction {}, Some("window")));
        #[cfg(target_os = "linux")]
        if mac() {
            bindings.extend(mac_input_keys());
        }
    }
    if !bindings.is_empty() {
        cx.bind_keys(bindings);
    }
    warnings
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, OperatingSystem};

    fn parsed(s: &str) -> Keystroke {
        Keystroke::parse_with_os(s, OperatingSystem::Mac).expect("a keystroke")
    }

    #[test]
    fn a_keystroke_is_the_key_mu_reads() {
        let k = |s: &str| key_of(&parsed(s)).expect("a key");
        assert_eq!(k("ctrl-a"), Key::new(KeyCode::Char('a'), Mods::CTRL));
        assert_eq!(k("escape"), Key::plain(KeyCode::Esc));
        assert_eq!(k("shift-enter"), Key::new(KeyCode::Enter, Mods::SHIFT));
        assert_eq!(k("cmd-alt-left"), Key::new(KeyCode::Left, Mods::SUPER | Mods::ALT));
        assert_eq!(k("f5"), Key::plain(KeyCode::F(5)));
        assert_eq!(k("space"), Key::plain(KeyCode::Char(' ')));
        let odd = Keystroke { modifiers: Modifiers::none(), key: "f99".into(), key_char: None };
        assert!(key_of(&odd).is_none(), "no such function key");
    }

    #[test]
    fn the_number_keys_go_to_the_agent_list_and_the_tabs_move_aside() {
        let has = |planned: &[Planned], name: &str, keys: &str| {
            planned.iter().any(|p| p.ctx == "window" && p.name == name && p.keystrokes == keys)
        };
        let mac = plan(&Keymap::defaults_for("macos"));
        assert!(has(&mac, "agent_1", "cmd-1") && has(&mac, "tab_1", "ctrl-1"));
        assert!(!mac.iter().any(|p| p.keystrokes == "alt-1"), "Option+1 types a character on macOS");
        let linux = plan(&Keymap::defaults_for("linux"));
        assert!(has(&linux, "agent_1", "ctrl-shift-1") && has(&linux, "tab_1", "alt-1"));
        let held = |m: Mods| holds_modifiers_of(&defaults(), &mu_front::keymap::WINDOW_AGENT_1, m);
        assert!(held(Mods::SUPER) && held(Mods::CTRL | Mods::SHIFT), "both platforms' modifiers show the numbers");
        assert!(!held(Mods::NONE) && !held(Mods::CTRL));
    }

    #[test]
    fn the_mac_keyboard_on_linux_binds_super_and_keeps_ctrl_shift() {
        let planned = plan(&Keymap::defaults_for("macos"));
        let has = |name: &str, keys: &str| planned.iter().any(|p| p.name == name && p.keystrokes == keys);
        assert!(has("new_tab", "cmd-t") && has("new_tab", "ctrl-shift-t"), "Super+T and Ctrl+Shift+T");
        assert!(has("agent_palette", "cmd-p") && has("agent_palette", "ctrl-shift-p"));
        assert!(has("post", "cmd-enter") && has("post", "ctrl-enter"), "the macOS-only Cmd+Enter binds");
        // GPUI's `cmd` is the platform modifier: the Super key on Linux.
        let ks = Keystroke::parse_with_os("cmd-t", OperatingSystem::Linux).expect("parses");
        assert!(ks.modifiers.platform && !ks.modifiers.control);
        assert_eq!(key_of(&ks), Some(Key::new(KeyCode::Char('t'), Mods::SUPER)));
    }

    #[test]
    fn hints_read_as_command_on_the_mac_keyboard_and_as_words_on_native_linux() {
        let new_tab = &mu_front::keymap::WINDOW_NEW_TAB;
        let mac = Keymap::defaults_for("macos");
        let linux = Keymap::defaults_for("linux");
        assert_eq!(primary_label(&mac, new_tab, true), "⌘T");
        assert_eq!(primary_label(&linux, new_tab, false), "Ctrl+Shift+T");
        let tab_1 = &mu_front::keymap::WINDOW_TAB_1;
        assert_eq!(primary_label(&mac, tab_1, true), "⌃1");
        assert_eq!(primary_label(&linux, tab_1, false), "Alt+1");
    }

    #[test]
    fn the_shared_vocabulary_reads_the_keys_views_take() {
        let k = |s: &str| key_of(&parsed(s)).expect("a key");
        assert!(is(&k("enter"), Prim::Submit) && !is(&k("shift-enter"), Prim::Submit));
        assert!(is_any(&k("shift-enter"), Prim::Submit) && is_with(&k("ctrl-tab"), Prim::Tab, Mods::CTRL));
        assert_eq!((typed(&k("a")), typed(&k("shift-a")), typed(&k("ctrl-a"))), (Some('a'), Some('A'), None));
        assert_eq!((digit(&k("7")), digit(&k("cmd-7")), digit_any(&k("cmd-7"))), (Some(7), None, Some(7)));
        assert_eq!(text_edit(&k("cmd-v")), Some(Text::Paste));
        assert_eq!(text_edit(&k("shift-insert")), Some(Text::Paste));
        assert_eq!(
            (text_edit(&k("ctrl-u")), text_edit(&k("cmd-backspace"))),
            (Some(Text::KillLine), Some(Text::KillLine))
        );
        assert_eq!(
            (text_edit(&k("alt-backspace")), text_edit(&k("ctrl-w"))),
            (Some(Text::KillWord), Some(Text::KillWord))
        );
        assert_eq!(text_edit(&k("backspace")), None);
    }

    #[test]
    fn motions_take_the_vi_keys_only_where_no_text_is_typed() {
        let k = |s: &str| key_of(&parsed(s)).expect("a key");
        assert_eq!((motion(&k("k"), true), motion(&k("k"), false)), (Some(Move::Up), None));
        assert_eq!((motion(&k("ctrl-n"), false), motion(&k("down"), false)), (Some(Move::Down), Some(Move::Down)));
        assert_eq!((motion(&k("shift-g"), true), motion(&k("g"), true)), (Some(Move::Bottom), Some(Move::Top)));
        assert_eq!((motion(&k("ctrl-d"), true), motion(&k("ctrl-d"), false)), (Some(Move::HalfDown), None));
    }

    #[test]
    fn the_hints_name_the_keys_the_pickers_take() {
        assert_eq!(
            (hint(&answer(true)), hint(&answer(false)), pick_hint(0), pick_hint(9)),
            ("y".into(), "n".into(), "1".into(), String::new())
        );
        assert_eq!((hint(&Prim::Submit.key()), hint(&Prim::Cancel.key())), ("RET".to_string(), "Esc".to_string()));
    }

    #[test]
    fn the_apps_own_binds_match_the_keys_they_name() {
        let km = Keymap::defaults();
        let k = |s: &str| key_of(&parsed(s)).expect("a key");
        assert!(km.hit(&mu_front::keymap::MODE_PICKER, &k("alt-shift-m")));
        assert!(km.hit(&mu_front::keymap::TOGGLE_GROW, &k("ctrl-shift-g")));
        assert!(km.hit(&mu_front::keymap::REPLY_QUICK_LOOK, &k("i")));
        assert!(km.hit(&mu_front::keymap::REVIEW_OPEN_IN_TILE, &k("o")));
        assert!(
            km.hit(&mu_front::keymap::FLOAT_OPEN_IN_TILE, &k("o")) && km.hit(&mu_front::keymap::VIEW_CLOSE, &k("q"))
        );
        assert!(km.hit(&mu_front::keymap::MEMORY_SAVE, &k("ctrl-s")));
    }

    #[test]
    fn shift_with_a_letter_is_its_capital() {
        // The dock's fields read `Key`s, not GPUI's text input: Shift+a must type `A`, with or without `key_char`.
        let mut ks = parsed("shift-a");
        ks.key_char = None;
        assert_eq!(key_of(&ks), Some(Key::new(KeyCode::Char('A'), Mods::SHIFT)));
        ks.key_char = Some("A".into());
        assert_eq!(key_of(&ks), Some(Key::new(KeyCode::Char('A'), Mods::SHIFT)));
        // A binding of Shift+a still matches it.
        assert_eq!(Chord::of_key(&key_of(&ks).expect("a key")), Chord::parse("A").expect("a chord"));
        // Caps Lock: the typed capital, no Shift.
        let caps = Keystroke { modifiers: Modifiers::none(), key: "a".into(), key_char: Some("A".into()) };
        assert_eq!(key_of(&caps), Some(Key::plain(KeyCode::Char('A'))));
        // With Ctrl held the letter stays the key.
        let ctrl = Keystroke {
            modifiers: Modifiers { control: true, shift: true, ..Modifiers::none() },
            key: "a".into(),
            key_char: None,
        };
        assert_eq!(key_of(&ctrl), Some(Key::new(KeyCode::Char('a'), Mods::CTRL | Mods::SHIFT)));
    }

    #[test]
    fn shift_with_a_symbol_is_the_symbol_typed() {
        let mut ks = parsed("shift-/");
        ks.key_char = Some("?".into());
        assert_eq!(Chord::of_key(&key_of(&ks).expect("a key")), Chord::parse("?").expect("a chord"));
        // With Ctrl held the key stays the key, with its Shift.
        let ks = Keystroke {
            modifiers: Modifiers { control: true, shift: true, ..Modifiers::none() },
            key: "1".into(),
            key_char: None,
        };
        assert_eq!(Chord::of_key(&key_of(&ks).expect("a key")), Chord::parse("ctrl+shift+1").expect("a chord"));
    }

    #[test]
    fn every_default_binding_round_trips_through_gpuis_syntax() {
        let km = Keymap::defaults();
        for p in plan(&km) {
            let seq_of_bind: Vec<Seq> =
                keymap::all().find(|b| b.ctx == p.ctx && b.name == p.name).map(|b| km.seqs(b)).unwrap_or_default();
            let want = seq_of_bind.iter().find(|s| seq_string(s) == p.keystrokes).expect("the planned sequence");
            let got: Vec<Chord> = p
                .keystrokes
                .split_whitespace()
                .map(|one| {
                    let ks = Keystroke::parse_with_os(one, OperatingSystem::Mac)
                        .unwrap_or_else(|e| panic!("{}.{}: {one:?}: {e}", p.ctx, p.name));
                    let mut ks = ks;
                    // GPUI reports the typed character of a plain symbol.
                    if ks.modifiers.shift && ks.key.chars().count() == 1 {
                        ks.key_char = Some(ks.key.clone());
                    }
                    Chord::of_key(&key_of(&ks).unwrap_or_else(|| panic!("{}.{}: {one:?} is no key", p.ctx, p.name)))
                })
                .collect();
            assert_eq!(&got[..], want.chords(), "{}.{}: {}", p.ctx, p.name, p.keystrokes);
        }
    }

    #[test]
    fn no_plain_letter_is_bound_where_text_is_typed() {
        let planned = plan(&Keymap::defaults());
        for p in planned.iter().filter(|p| matches!(p.ctx, "chat" | "editor")) {
            let first = p.keystrokes.split_whitespace().next().unwrap_or("");
            let plain = first.chars().count() == 1 || (first.starts_with("shift-") && first.chars().count() == 7);
            assert!(!plain, "{}.{} binds {} in a text context", p.ctx, p.name, p.keystrokes);
        }
        assert!(!planned.iter().any(|p| p.name == "job_mark_cancel"), "k and x are typed in the composer");
        assert!(planned.iter().any(|p| p.ctx == "jobs" && p.name == "up" && p.keystrokes == "k"), "the lists keep k");
    }

    #[test]
    fn only_the_apps_contexts_are_bound_and_a_rebinding_replaces_the_defaults() {
        let km = Keymap::defaults();
        let planned = plan(&km);
        assert!(planned.iter().all(|p| ROUTED.contains(&p.ctx)));
        assert!(planned.iter().any(|p| p.ctx == "window" && p.name == "focus_next" && p.keystrokes == "ctrl-x o"));
        assert!(!planned.iter().any(|p| p.ctx == "wizard" || p.ctx == "terminal"));
        let km = Keymap::with_overrides(&[("window", "focus_next", &["f6"])]);
        let focus: Vec<String> =
            plan(&km).into_iter().filter(|p| p.name == "focus_next").map(|p| p.keystrokes).collect();
        assert_eq!(focus, ["f6"]);
    }

    #[test]
    fn chords_are_written_in_gpuis_modifier_order_with_capitals_as_shifted_letters() {
        let s = |c: &str| chord_string(&Chord::parse(c).expect("a chord"));
        assert_eq!(s("ctrl+shift+h"), "ctrl-shift-h");
        assert_eq!(s("K"), "shift-k");
        assert_eq!(s("shift+tab"), "shift-tab");
        assert_eq!(s("cmd+alt+up"), "alt-cmd-up");
        assert_eq!(s("esc"), "escape");
        assert_eq!(s("cmd+\\"), "cmd-\\");
    }
}

/// Every default binding of the app's contexts, pressed in a window that has the context: the action that arrives
/// is the one the keymap names. A chord two binds of one context share (`Up` is both the history's and the menu's)
/// reaches the first of them.
#[cfg(test)]
mod pressed {
    use super::*;
    use gpui::prelude::*;
    use gpui::{Context, FocusHandle, TestAppContext, Window, div};
    use std::cell::RefCell;

    struct Probe {
        ctx: &'static str,
        focus: FocusHandle,
        got: Rc<RefCell<Vec<(&'static str, &'static str)>>>,
    }

    impl Render for Probe {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let got = self.got.clone();
            div()
                .id("probe")
                .size_full()
                .track_focus(&self.focus)
                .key_context(self.ctx)
                .on_action(cx.listener(move |_, run: &Run, _, _| got.borrow_mut().push((run.ctx, run.name))))
        }
    }

    /// The golden's `ctx.name` lines of the app's contexts.
    fn golden() -> Vec<(String, String)> {
        let text = include_str!("../../mu-front/golden/keys-defaults.txt");
        text.lines()
            .filter_map(|l| l.split_once(": "))
            .filter(|(_, keys)| !keys.trim().is_empty())
            .filter_map(|(id, _)| id.split_once('.'))
            .filter(|(ctx, _)| ROUTED.contains(ctx))
            .map(|(c, n)| (c.to_string(), n.to_string()))
            .collect()
    }

    #[gpui::test]
    fn every_default_binding_of_the_apps_contexts_reaches_its_action(cx: &mut TestAppContext) {
        cx.update(|cx| {
            install(cx, &MuKeys::default());
        });
        let got = Rc::new(RefCell::new(Vec::new()));
        let sink = got.clone();
        let (probe, vcx) = cx.add_window_view(move |window, cx| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            Probe { ctx: "app", focus, got: sink }
        });
        let planned = plan(&defaults());
        // the golden and the plan agree: a bind of the golden is planned, or is a plain letter that is typed
        for (ctx, name) in golden() {
            let any = planned.iter().any(|p| p.ctx == ctx && p.name == name);
            let typed_only = ctx == "chat" && name == "job_mark_cancel";
            assert!(any || typed_only, "{ctx}.{name} is in the golden but nothing binds it");
        }
        let mut pressed = 0;
        for p in &planned {
            probe.update_in(vcx, |probe, window, cx| {
                probe.ctx = p.ctx;
                window.focus(&probe.focus, cx);
                cx.notify();
            });
            vcx.update(|window, cx| window.draw(cx).clear(cx));
            got.borrow_mut().clear();
            vcx.simulate_keystrokes(&p.keystrokes);
            let named: Vec<&str> =
                planned.iter().filter(|o| o.ctx == p.ctx && o.keystrokes == p.keystrokes).map(|o| o.name).collect();
            let arrived = got.borrow().clone();
            assert!(
                arrived.len() == 1 && arrived[0].0 == p.ctx && named.contains(&arrived[0].1),
                "pressing {} in {} should run one of {named:?}, got {arrived:?}",
                p.keystrokes,
                p.ctx
            );
            pressed += 1;
        }
        assert!(pressed > 100, "the table pressed {pressed} bindings");
    }
}
