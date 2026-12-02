//! What a key does in the composer, decided without touching the text: `resolve` reads the key, the
//! cursor and the composer's mode and says which step to take; whoever owns the text applies it.

use mu_base::message::UserInput;

pub mod history;
pub mod route;
mod state;
pub use state::{Composer, Draft, Field, without_image_markers};

use crate::editor::Editor;
use crate::keymap::{self as k, Keymap};
use crate::keys::{Key, KeyCode, Mods};

/// What the app does after a key in the composer.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    None,
    Submit(UserInput),
    QueueFollowUp(UserInput),
    PasteImage,
    Abort,
    CycleThinking,
    ToggleThinking,
    ToggleExpanded,
    ModelPicker,
    EditExternal,
    Reply,
    Jobs,
    /// Move the marker over the running jobs: `1` is down, `-1` up.
    JobFocus(i8),
    /// Cancel the marked job, or the only running one.
    JobCancel,
    PopQueue,
    Redraw,
}

/// Slash-command menu. `items` are completion tokens (command or argument names).
#[derive(Clone, Debug, Default)]
pub struct Menu {
    pub items: Vec<String>,
    pub descs: Vec<String>,
    pub needs_arg: Vec<bool>,
    pub sel: usize,
    /// Completing an argument of `cmd`.
    pub arg: Option<String>,
    /// The typed token already equals an exact command (or argument).
    pub exact: bool,
    /// The arguments are directories (`Entry::paths`).
    pub paths: bool,
    /// The selection was moved by key: Enter then takes it even where the typed text would do.
    pub moved: bool,
}

impl Menu {
    /// The selected completion as buffer text, optionally with a trailing space.
    pub fn text(&self, space: bool) -> String {
        let item = &self.items[self.sel];
        let mut t = match &self.arg {
            Some(cmd) => format!("/{cmd} {item}"),
            None => format!("/{item}"),
        };
        // A directory is gone into, not finished: the next name continues it.
        if space && !(self.paths && item.ends_with('/')) {
            t.push(' ');
        }
        t
    }
}

/// Where the cursor is in the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub row: usize,
    pub col: usize,
    /// Number of lines.
    pub rows: usize,
    /// Chars in the cursor's line.
    pub row_len: usize,
    pub row_ends_space: bool,
    /// The text is empty or only whitespace.
    pub blank: bool,
}

impl Cursor {
    pub fn of(e: &Editor) -> Self {
        Cursor {
            row: e.row,
            col: e.col,
            rows: e.lines.len(),
            row_len: e.cur_len(),
            row_ends_space: e.cur().ends_with(' '),
            blank: e.is_blank(),
        }
    }

    pub fn at_end(&self) -> bool {
        self.row + 1 == self.rows && self.col == self.row_len
    }
}

/// The composer's mode, as far as keys depend on it.
#[derive(Clone, Copy, Debug)]
pub struct Gate<'a> {
    pub menu: Option<&'a Menu>,
    pub ghost: bool,
    /// Tab completion just appended a space after the cursor.
    pub magic_space: bool,
    /// A secret is being typed.
    pub masked: bool,
    /// A key or command is being typed: nothing leaves the composer.
    pub locked: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuStep {
    Prev,
    Next,
    /// Tab: the selection as text, with a space.
    Complete,
    /// Enter: the selection as text (`space` as asked), then submitted or not.
    Accept {
        space: bool,
        submit: bool,
    },
    Close,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PlainStep {
    /// A key that is the app's: it needs nothing from the text.
    Out(Action),
    Newline,
    Submit {
        queue: bool,
    },
    /// Esc in a masked composer: the secret goes.
    ClearMasked,
    /// Up or Down: the history when `walk`, else a cursor move.
    HistoryPrev {
        walk: bool,
    },
    HistoryNext {
        walk: bool,
    },
    /// The editing keys of the text.
    Edit {
        multiline: bool,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// An open menu took the key.
    Menu(MenuStep),
    /// Tab with no menu: take the ghost text and a space, or nothing without one.
    Complete,
    /// The accept-ghost key at the end of the text.
    AcceptGhost,
    /// Anything else; typing the ghost's first char keeps the rest of it.
    Plain(PlainStep),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Resolved {
    /// The space Tab completion appended goes first: punctuation or a submit comes next.
    pub drop_space: bool,
    pub step: Step,
}

/// ASCII punctuation plus the general-punctuation dashes, quotes and ellipsis.
fn is_punctuation(c: char) -> bool {
    c.is_ascii_punctuation() || ('\u{2010}'..='\u{2027}').contains(&c)
}

/// Whether `key` should first remove the space a Tab completion appended: punctuation or a
/// submit/newline, with the cursor still right after that space.
fn takes_magic_space_back(key: &Key, cur: &Cursor, menu_open: bool, km: &Keymap) -> bool {
    let takes = match key.code {
        KeyCode::Char(c) if !key.mods.intersects(Mods::CTRL | Mods::ALT) && is_punctuation(c) => true,
        _ if km.hit(&k::QUEUE, key) => true,
        _ if km.hit(&k::SUBMIT, key) => !menu_open,
        _ => false,
    };
    takes && cur.at_end() && cur.row_ends_space
}

fn menu_step(m: &Menu, key: &Key, km: &Keymap) -> Option<MenuStep> {
    if km.hit(&k::MENU_PREV, key) {
        Some(MenuStep::Prev)
    } else if km.hit(&k::MENU_NEXT, key) {
        Some(MenuStep::Next)
    } else if km.hit(&k::COMPLETE, key) {
        Some(MenuStep::Complete)
    } else if km.hit(&k::SUBMIT, key) {
        if m.exact && !(m.paths && m.moved) {
            None
        } else if m.arg.is_some() {
            Some(MenuStep::Accept { space: false, submit: true })
        } else if m.needs_arg[m.sel] {
            Some(MenuStep::Accept { space: true, submit: false })
        } else {
            Some(MenuStep::Accept { space: false, submit: true })
        }
    } else if km.hit(&k::MENU_CLOSE, key) {
        Some(MenuStep::Close)
    } else {
        None
    }
}

fn plain_step(key: &Key, cur: &Cursor, g: &Gate, running: bool, km: &Keymap) -> PlainStep {
    use Action as A;
    let out = PlainStep::Out;
    let locked = g.locked;
    if km.hit(&k::DELETE, key) && cur.blank {
        out(A::None)
    } else if km.hit(&k::NEWLINE, key) && !g.masked {
        PlainStep::Newline
    } else if km.hit(&k::SUBMIT, key) {
        PlainStep::Submit { queue: false }
    } else if km.hit(&k::QUEUE, key) {
        PlainStep::Submit { queue: running }
    } else if km.hit(&k::POP_QUEUE, key) {
        out(A::PopQueue)
    } else if km.hit(&k::ABORT, key) {
        if g.masked {
            PlainStep::ClearMasked
        } else if running {
            out(A::Abort)
        } else {
            out(A::None)
        }
    } else if km.hit(&k::CYCLE_THINKING, key) {
        out(A::CycleThinking)
    } else if km.hit(&k::TOGGLE_THINKING, key) {
        out(A::ToggleThinking)
    } else if km.hit(&k::TOGGLE_EXPANDED, key) {
        out(A::ToggleExpanded)
    } else if km.hit(&k::MODEL_PICKER, key) {
        out(A::ModelPicker)
    } else if km.hit(&k::EDIT_EXTERNAL, key) && !locked {
        out(A::EditExternal)
    } else if km.hit(&k::REPLY, key) && g.menu.is_none() && !locked {
        out(A::Reply)
    } else if km.hit(&k::JOBS, key) {
        out(A::Jobs)
    } else if km.hit(&k::JOB_CANCEL, key) {
        out(A::JobCancel)
    } else if km.hit(&k::JOB_NEXT, key) {
        out(A::JobFocus(1))
    } else if km.hit(&k::JOB_PREV, key) {
        out(A::JobFocus(-1))
    } else if km.hit(&k::HISTORY_PREV, key) {
        PlainStep::HistoryPrev { walk: cur.row == 0 }
    } else if km.hit(&k::HISTORY_NEXT, key) {
        PlainStep::HistoryNext { walk: cur.row + 1 == cur.rows }
    } else if km.hit(&k::PASTE_IMAGE, key) && !locked {
        out(A::PasteImage)
    } else {
        PlainStep::Edit { multiline: !g.masked }
    }
}

/// What `key` does. The order is the composer's: an open menu, then Tab completion, then taking
/// the ghost text, then the other keys.
pub fn resolve(key: &Key, cur: &Cursor, g: &Gate, running: bool, km: &Keymap) -> Resolved {
    let drop_space = g.magic_space && takes_magic_space_back(key, cur, g.menu.is_some(), km);
    let ghost = g.ghost && !drop_space;
    let step = 'step: {
        if let Some(m) = g.menu {
            if let Some(s) = menu_step(m, key, km) {
                break 'step Step::Menu(s);
            }
        } else if km.hit(&k::COMPLETE, key) {
            break 'step Step::Complete;
        } else if ghost && km.hit(&k::ACCEPT_GHOST, key) && cur.at_end() {
            break 'step Step::AcceptGhost;
        }
        Step::Plain(plain_step(key, cur, g, running, km))
    };
    Resolved { drop_space, step }
}

/// What is left of the ghost text after `key` is typed: its first char typed keeps the rest.
pub fn ghost_after(key: &Key, ghost: &str) -> Option<String> {
    let KeyCode::Char(c) = key.code else { return None };
    if key.mods.intersects(Mods::CTRL | Mods::ALT) {
        return None;
    }
    ghost.strip_prefix(c).filter(|r| !r.is_empty()).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KM: fn() -> Keymap = Keymap::defaults;

    fn at(text: &str) -> Cursor {
        Cursor::of(&Editor::from_text(text))
    }

    fn gate<'a>(menu: Option<&'a Menu>, ghost: bool) -> Gate<'a> {
        Gate { menu, ghost, magic_space: false, masked: false, locked: false }
    }

    fn step(key: Key, cur: &Cursor, g: &Gate) -> Step {
        resolve(&key, cur, g, false, &KM()).step
    }

    fn menu() -> Menu {
        Menu { items: vec!["model".into(), "rename".into()], needs_arg: vec![false, true], ..Menu::default() }
    }

    #[test]
    fn an_open_menu_is_asked_before_the_ghost_and_the_history() {
        let (up, tab) = (Key::plain(KeyCode::Up), Key::plain(KeyCode::Tab));
        let m = menu();
        assert_eq!(step(up, &at("/"), &gate(Some(&m), true)), Step::Menu(MenuStep::Prev));
        assert_eq!(step(tab, &at("/"), &gate(Some(&m), true)), Step::Menu(MenuStep::Complete));
        assert_eq!(step(tab, &at("hi"), &gate(None, true)), Step::Complete);
        assert_eq!(step(up, &at("hi"), &gate(None, false)), Step::Plain(PlainStep::HistoryPrev { walk: true }));
    }

    #[test]
    fn enter_in_a_menu_takes_the_selection_unless_it_is_already_exact() {
        let enter = Key::plain(KeyCode::Enter);
        let mut m = menu();
        assert_eq!(
            step(enter, &at("/m"), &gate(Some(&m), false)),
            Step::Menu(MenuStep::Accept { space: false, submit: true })
        );
        m.sel = 1;
        assert_eq!(
            step(enter, &at("/r"), &gate(Some(&m), false)),
            Step::Menu(MenuStep::Accept { space: true, submit: false })
        );
        m.exact = true;
        assert_eq!(step(enter, &at("/model"), &gate(Some(&m), false)), Step::Plain(PlainStep::Submit { queue: false }));
    }

    #[test]
    fn history_is_walked_only_from_the_first_and_last_row() {
        let (up, down) = (Key::plain(KeyCode::Up), Key::plain(KeyCode::Down));
        let g = gate(None, false);
        assert_eq!(step(up, &at("a\nb"), &g), Step::Plain(PlainStep::HistoryPrev { walk: false }));
        assert_eq!(step(down, &at("a\nb"), &g), Step::Plain(PlainStep::HistoryNext { walk: true }));
    }

    #[test]
    fn a_space_a_tab_added_goes_before_punctuation_and_a_submit_only() {
        let g = Gate { magic_space: true, ..gate(None, false) };
        let r = |c: &Cursor, k: Key| resolve(&k, c, &g, false, &KM()).drop_space;
        assert!(r(&at("a "), Key::plain(KeyCode::Char(','))));
        assert!(r(&at("a "), Key::plain(KeyCode::Enter)));
        assert!(!r(&at("a "), Key::plain(KeyCode::Char('x'))));
        assert!(!r(&at("a b"), Key::plain(KeyCode::Char(','))));
    }

    #[test]
    fn a_locked_composer_leaves_the_keys_that_send_text_elsewhere() {
        let g = Gate { locked: true, ..gate(None, false) };
        let ctrl = |c| Key::new(KeyCode::Char(c), Mods::CTRL);
        assert_eq!(step(ctrl('g'), &at("x"), &g), Step::Plain(PlainStep::Edit { multiline: true }));
        assert_eq!(step(ctrl('g'), &at("x"), &gate(None, false)), Step::Plain(PlainStep::Out(Action::EditExternal)));
    }

    #[test]
    fn typing_the_ghosts_first_char_keeps_the_rest() {
        assert_eq!(ghost_after(&Key::plain(KeyCode::Char('g')), "gfix").as_deref(), Some("fix"));
        assert_eq!(ghost_after(&Key::plain(KeyCode::Char('g')), "g"), None);
        assert_eq!(ghost_after(&Key::new(KeyCode::Char('g'), Mods::CTRL), "gfix"), None);
    }
}
