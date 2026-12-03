//! The bridge between mu's keymap (mu-front) and GPUI: a GPUI keystroke becomes a mu-front `Key`, and
//! every bind of the keymap, with the user's `[keys.<context>]` overrides, becomes GPUI key bindings
//! that run one action, `Run`, carrying the bind's context and name.

use gpui::{Action, App, KeyBinding, KeyBindingContextPredicate, Keystroke};
use mu_base::config::MuKeys;
use mu_front::keymap::{self, Bind, Chord, Keymap, Seq};
use mu_front::keys::{Key, KeyCode, Mods};
use std::rc::Rc;

/// What every key binding runs: the action `name` of the keymap context `ctx`. One action type for all
/// of them, so a rebinding in `[keys]` needs no new type.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = mu, no_json)]
pub struct Run {
    pub ctx: &'static str,
    pub name: &'static str,
}

/// The keymap contexts the app binds. The others (`wizard`, `terminal`, ...) are the terminal's.
pub const CONTEXTS: [&str; 11] =
    ["app", "chat", "editor", "jobs", "jobs_input", "jobs_confirm", "reply", "review", "select", "window", "palette"];

/// The `window` actions the app carries out: the shell's `window_action`, and the app's own (`app.rs`: quit,
/// settings, closing the last tile). A test runs each through the shell.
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
    "toggle_left_bar",
    "toggle_right_bar",
    "focus_left_bar",
    "cycle_agent_scope",
    "cycle_agent_group",
    "open_view",
    "pin_view",
    "save_layout",
    "switch_layout",
    "switch_profile",
    "settings",
    "quit",
];

/// The `chat` actions a session carries out on top of the composer's own keys (`session.rs` `on_run`).
pub const CHAT_ACTIONS: &[&str] =
    &["abort", "cycle_thinking", "pop_queue", "toggle_thinking", "toggle_expanded", "reply", "edit_external"];

/// Whether the app carries out the bind `ctx`.`name`: what a menu or the palette may offer.
pub fn handled(ctx: &str, name: &str) -> bool {
    match ctx {
        "window" => WINDOW_ACTIONS.contains(&name),
        "chat" => CHAT_ACTIONS.contains(&name),
        _ => false,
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

/// The (context, keystrokes) pairs `install` bound last.
struct Installed(Vec<(&'static str, String)>);

impl gpui::Global for Installed {}

/// A binding to make: `keystrokes` in `ctx` runs `Run { ctx, name }`.
#[derive(Debug, PartialEq, Eq)]
pub struct Planned {
    pub ctx: &'static str,
    pub name: &'static str,
    pub keystrokes: String,
}

/// Every key sequence of every bind the app reads, as the keymap resolves them (defaults with the
/// `[keys]` overrides).
pub fn plan(km: &Keymap) -> Vec<Planned> {
    keymap::all()
        .filter(|b: &&Bind| CONTEXTS.contains(&b.ctx))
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
    matches!(ctx, "chat" | "editor")
        && matches!(code, KeyCode::Char(_))
        && !(mods.contains(Mods::CTRL) || mods.contains(Mods::ALT) || mods.contains(Mods::SUPER))
}

/// Binds the keymap's keys in GPUI. Returns the warnings of the config's `[keys]` (an unknown action,
/// a chord that does not parse, a clash), to show at start-up.
///
/// Called again when Settings changes a key: GPUI has no way to unbind one, so a keystroke the earlier call bound
/// that the new plan no longer has is bound to `NoAction` first (the new bindings come after it and win).
pub fn install(cx: &mut App, cfg: &MuKeys) -> Vec<String> {
    let (km, mut warnings) = Keymap::build(cfg);
    let mut bindings = Vec::new();
    let planned = plan(&km);
    let before = cx.try_global::<Installed>().map(|i| i.0.clone()).unwrap_or_default();
    for old in &before {
        if !planned.iter().any(|p| p.ctx == old.0 && p.keystrokes == old.1) {
            let predicate = KeyBindingContextPredicate::parse(old.0).ok().map(Rc::new);
            if let Ok(b) = KeyBinding::load(&old.1, Box::new(gpui::NoAction {}), predicate, false, None, cx) {
                bindings.push(b);
            }
        }
    }
    cx.set_global(Installed(planned.iter().map(|p| (p.ctx, p.keystrokes.clone())).collect()));
    for p in planned {
        let predicate = KeyBindingContextPredicate::parse(p.ctx).ok().map(Rc::new);
        let action = Box::new(Run { ctx: p.ctx, name: p.name });
        match KeyBinding::load(&p.keystrokes, action, predicate, false, None, cx) {
            Ok(b) => bindings.push(b),
            Err(e) => {
                warnings.push(format!("{}.{}: `{}` is not a key GPUI can bind: {e}", p.ctx, p.name, p.keystrokes))
            }
        }
    }
    // gpui-component's `Root` binds Tab and Shift+Tab to its focus traversal, which takes the key before any key
    // handler sees it: the dock's note key (Tab) and its back key (Shift+Tab) never arrived. A `NoAction` in the
    // window's context out-ranks the Root's; the binds of the keymap in deeper contexts (`chat.complete`) still win.
    bindings.push(KeyBinding::new("tab", gpui::NoAction {}, Some("window")));
    bindings.push(KeyBinding::new("shift-tab", gpui::NoAction {}, Some("window")));
    cx.bind_keys(bindings);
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
        let planned = plan(&Keymap::defaults());
        let has = |name: &str, keys: &str| {
            planned.iter().any(|p| p.ctx == "window" && p.name == name && p.keystrokes == keys)
        };
        if cfg!(target_os = "macos") {
            assert!(has("agent_1", "cmd-1") && has("tab_1", "ctrl-1"));
            assert!(!planned.iter().any(|p| p.keystrokes == "alt-1"), "Option+1 types a character on macOS");
        } else {
            assert!(has("agent_1", "ctrl-shift-1") && has("tab_1", "alt-1"));
        }
        let held = |m: Mods| holds_modifiers_of(&Keymap::defaults(), &mu_front::keymap::WINDOW_AGENT_1, m);
        assert!(held(Mods::SUPER) && held(Mods::CTRL | Mods::SHIFT), "both platforms' modifiers show the numbers");
        assert!(!held(Mods::NONE) && !held(Mods::CTRL));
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
        assert!(planned.iter().all(|p| CONTEXTS.contains(&p.ctx)));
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
            .filter_map(|l| l.split_once(": ").map(|(id, _)| id))
            .filter_map(|id| id.split_once('.'))
            .filter(|(ctx, _)| CONTEXTS.contains(ctx))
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
        let planned = plan(&Keymap::defaults());
        // the golden and the plan agree: a bind of the golden is planned, or is a plain letter that is typed
        for (ctx, name) in golden() {
            let any = planned.iter().any(|p| p.ctx == ctx && p.name == name);
            let typed_only = matches!(ctx.as_str(), "chat" | "editor") && name == "job_mark_cancel";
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
