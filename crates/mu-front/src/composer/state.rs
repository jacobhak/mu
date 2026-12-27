//! The composer's state: history, the `/` menu, ghost text, pastes and images, and the locks. It
//! owns no text: whatever edits the text (a [`Field`]) is passed in, and text goes back to it.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use mu_base::image;
use mu_base::message::{Image, UserInput};
use mu_common::paths::Home;
use mu_common::secret::Secret;

use super::history::{self, HISTORY_MAX, slash_usage, withheld};
use super::{Action, Cursor, Gate, Menu, MenuStep, PlainStep, Resolved, Step, ghost_after, resolve};
use crate::editor::{Edit, Editor, normalize_paste};
use crate::host::complete::{self, Entry};
use crate::keymap::Keymap;
use crate::keys::{Key, KeyCode};

const PASTE_MAX_CHARS: usize = 1000;
/// First of the private-use chars that stand for pasted blocks in the text, so a block is one
/// char: the cursor cannot enter it and one delete removes it (review B7).
const TOKEN_BASE: u32 = 0xF0000;

/// What edits the composer's text: the TUI's [`Editor`], or a text input of another UI. Text with
/// paste tokens in it goes in and comes out as is.
pub trait Field {
    fn text(&self) -> String;
    fn cursor(&self) -> Cursor;
    /// Replaces the text and puts the cursor at its end. A masked field overwrites what it held.
    fn set(&mut self, text: &str);
    fn set_cursor(&mut self, row: usize, col: usize);
    fn insert(&mut self, s: &str);
    fn newline(&mut self);
    /// A secret is being typed: the field draws it as bullets.
    fn mask(&mut self, on: bool);
    /// What the field's yank key inserts, when it keeps a kill buffer; browsing the history carries it
    /// across.
    fn kill(&self) -> String {
        String::new()
    }
    fn set_kill(&mut self, _text: &str) {}
    /// An editing key; a field whose widget edits by itself says what it did.
    fn key(&mut self, key: &Key, multiline: bool, km: &Keymap) -> Edit;
}

impl Field for Editor {
    fn text(&self) -> String {
        Editor::text(self)
    }

    fn cursor(&self) -> Cursor {
        Cursor::of(self)
    }

    fn set(&mut self, text: &str) {
        let masked = self.masked;
        if masked {
            self.wipe();
        }
        *self = Editor::from_text(text);
        self.masked = masked;
    }

    fn set_cursor(&mut self, row: usize, col: usize) {
        self.row = row;
        self.col = col;
    }

    fn insert(&mut self, s: &str) {
        self.insert_str(s);
    }

    fn newline(&mut self) {
        Editor::newline(self);
    }

    fn mask(&mut self, on: bool) {
        self.masked = on;
    }

    fn kill(&self) -> String {
        Editor::kill(self).to_owned()
    }

    fn set_kill(&mut self, text: &str) {
        Editor::set_kill(self, text);
    }

    fn key(&mut self, key: &Key, multiline: bool, km: &Keymap) -> Edit {
        Editor::key(self, key, multiline, km)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Paste {
    token: char,
    marker: String,
    content: String,
}

/// The text typed before history browsing began, to come back to.
#[derive(Clone, Debug)]
pub struct Draft {
    text: String,
    row: usize,
    col: usize,
    kill: String,
    pastes: Vec<Paste>,
    images: Vec<(String, Image)>,
    held: Vec<Image>,
}

pub struct Composer {
    pub history: Vec<String>,
    /// How often each slash command appears in `history`; rebuilt only when history changes.
    slash_usage: HashMap<String, u32>,
    history_path: Option<PathBuf>,
    /// The prompts submitted since `take_fresh`, with the directory each was written in, when there is no file to
    /// append them to (a front end that keeps the history itself).
    fresh: Vec<(String, String)>,
    /// History index being browsed, and the draft it replaces.
    pub browse: Option<(usize, Draft)>,
    pastes: Vec<Paste>,
    /// `(marker, image)` for each `[Image #n]` marker inserted.
    images: Vec<(String, Image)>,
    /// Images held beside the text, with no marker in it (see `hold_images`).
    held: Vec<Image>,
    detached: bool,
    paste_count: usize,
    image_count: usize,
    cwd: String,
    pub ghost: Option<String>,
    /// Tab completion just appended a space after the cursor; punctuation or Enter typed next removes it.
    magic_space: bool,
    pub menu: Option<Menu>,
    /// Text for which the user dismissed the menu with Esc.
    menu_closed_for: Option<String>,
    /// Nothing submitted is recorded in the history (the `/mcp add` wizard is collecting answers).
    private: bool,
    /// A command is being typed (see `set_closed`).
    closed: bool,
    /// A secret is being typed (see `set_masked`).
    masked: bool,
    /// Whose blob store a pasted image file is kept in.
    blobs: Home,
    /// The model takes `persistent`, so `/thinking` completes it.
    pub persistent_thinking: bool,
}

impl Composer {
    /// Keeps pasted image files in `home`'s profile's blob store (the process's own, without this).
    pub fn set_blobs(&mut self, home: Home) {
        self.blobs = home;
    }

    pub fn new(history_path: Option<PathBuf>) -> Self {
        let history = history::read(history_path.as_deref());
        Self::with_history(history, history_path)
    }

    /// A composer over `history` (the prompts, oldest first), which reads no file. With a `history_path` each prompt
    /// submitted is appended to it; without, `take_fresh` hands them to whoever keeps the history.
    pub fn with_history(history: Vec<String>, history_path: Option<PathBuf>) -> Self {
        Self {
            slash_usage: slash_usage(&history),
            history,
            history_path,
            fresh: Vec::new(),
            browse: None,
            pastes: vec![],
            images: vec![],
            held: vec![],
            detached: false,
            paste_count: 0,
            image_count: 0,
            cwd: String::new(),
            ghost: None,
            magic_space: false,
            menu: None,
            menu_closed_for: None,
            private: false,
            closed: false,
            masked: false,
            blobs: Home::from_env(),
            persistent_thinking: false,
        }
    }

    /// Records `cwd` with each prompt written to the history file.
    pub fn set_cwd(&mut self, cwd: &Path) {
        self.cwd = cwd.to_string_lossy().into_owned();
    }

    /// While on, submitted text stays out of the history, in memory and on disk.
    pub fn set_private(&mut self, on: bool) {
        self.private = on;
    }

    /// A command is being typed: its text stays out of history and prediction (see `set_private`), and
    /// the keys that send it elsewhere (external editor, clipboard, reply search, completion) are off.
    pub fn set_closed(&mut self, on: bool, f: &mut impl Field) {
        self.clear(f);
        self.closed = on;
        self.menu = None;
        self.menu_closed_for = None;
    }

    /// A secret is being typed: the buffer is drawn as bullets and nothing typed leaves the composer
    /// (no history, prediction, completion, external editor, clipboard or image paste).
    pub fn set_masked(&mut self, on: bool, f: &mut impl Field) {
        self.clear(f);
        self.masked = on;
        f.mask(on);
        self.menu = None;
        self.menu_closed_for = None;
    }

    pub fn masked(&self) -> bool {
        self.masked
    }

    /// A key or command is being typed: the buffer must not take text from elsewhere.
    pub fn locked(&self) -> bool {
        self.masked || self.closed
    }

    /// `s` with each paste token swapped for its marker (`content` false) or its pasted text.
    pub fn swap_tokens(&self, s: &str, content: bool) -> String {
        s.chars().fold(String::with_capacity(s.len()), |mut out, c| {
            match self.pastes.iter().find(|p| p.token == c) {
                Some(p) => out.push_str(if content { &p.content } else { &p.marker }),
                None => out.push(c),
            }
            out
        })
    }

    /// The text with paste markers in place of the tokens.
    pub fn text(&self, f: &impl Field) -> String {
        self.swap_tokens(&f.text(), false)
    }

    /// The text with pasted blocks expanded.
    fn expanded_text(&self, f: &impl Field) -> String {
        self.swap_tokens(&f.text(), true)
    }

    /// Draft text and the provenance of each still-present paste token, without recording history.
    pub fn draft_input(&self, raw: &str) -> UserInput {
        let mut input = UserInput::default();
        for c in raw.chars() {
            if let Some(paste) = self.pastes.iter().find(|p| p.token == c) {
                let start = input.text.len();
                input.text.push_str(&paste.content);
                input.pasted.push(start..input.text.len());
            } else {
                input.text.push(c);
            }
        }
        input
    }

    /// The typed text with paste markers expanded (a secret is never a marker; a command may be).
    pub fn secret_text(&self, f: &impl Field) -> Secret {
        Secret::new(self.expanded_text(f))
    }

    /// The typed text, cleared from the buffer without going to the history.
    pub fn take_secret(&mut self, f: &mut impl Field) -> Secret {
        let text = self.secret_text(f);
        self.clear(f);
        text
    }

    pub fn is_empty(&self, f: &impl Field) -> bool {
        f.cursor().blank
    }

    /// A front end that shows attached images itself asks for them to be held beside the text rather than as
    /// `[Image #n]` markers in it.
    pub fn hold_images(&mut self) {
        self.detached = true;
    }

    /// The images held beside the text, in attach order.
    pub fn held_images(&self) -> &[Image] {
        &self.held
    }

    /// Drops the held image at `index`; false when there is none.
    pub fn remove_held_image(&mut self, index: usize) -> bool {
        if index >= self.held.len() {
            return false;
        }
        self.held.remove(index);
        true
    }

    pub fn on_key(&mut self, key: &Key, running: bool, commands: &[Entry], f: &mut impl Field, km: &Keymap) -> Action {
        let gate = Gate {
            menu: self.menu.as_ref(),
            ghost: self.ghost.is_some(),
            magic_space: self.magic_space,
            masked: self.masked,
            locked: self.locked(),
        };
        let resolved = resolve(key, &f.cursor(), &gate, running, km);
        let action = self.apply(resolved, key, f, km);
        self.refresh_menu(commands, f);
        action
    }

    fn apply(&mut self, r: Resolved, key: &Key, f: &mut impl Field, km: &Keymap) -> Action {
        let mut ghost = self.ghost.take();
        self.magic_space = false;
        if r.drop_space {
            f.key(&Key::plain(KeyCode::Backspace), true, km);
            ghost = None;
        }
        match r.step {
            Step::Menu(s) => self.apply_menu(s, f),
            Step::Complete => match ghost {
                Some(g) => {
                    let a = self.accept_ghost(&g, f);
                    if !g.ends_with(char::is_whitespace) {
                        f.insert(" ");
                        self.magic_space = true;
                    }
                    a
                }
                None => Action::None,
            },
            Step::AcceptGhost => ghost.map_or(Action::None, |g| self.accept_ghost(&g, f)),
            Step::Plain(p) => {
                let a = self.apply_plain(p, key, f, km);
                self.ghost = ghost.as_deref().and_then(|g| ghost_after(key, g));
                a
            }
        }
    }

    fn apply_menu(&mut self, s: MenuStep, f: &mut impl Field) -> Action {
        let Some(m) = self.menu.as_mut() else { return Action::None };
        let n = m.items.len();
        match s {
            MenuStep::Prev => {
                m.sel = (m.sel + n - 1) % n;
                m.moved = true;
            }
            MenuStep::Next => {
                m.sel = (m.sel + 1) % n;
                m.moved = true;
            }
            MenuStep::Complete => {
                let text = m.text(true);
                self.set_text(&text, f);
                self.magic_space = text.ends_with(' ');
            }
            MenuStep::Accept { space, submit } => {
                let text = m.text(space);
                self.set_text(&text, f);
                return if submit { self.submit(false, f) } else { Action::Redraw };
            }
            MenuStep::Close => {
                self.menu_closed_for = Some(self.text(f));
                self.menu = None;
            }
        }
        Action::Redraw
    }

    fn apply_plain(&mut self, p: PlainStep, key: &Key, f: &mut impl Field, km: &Keymap) -> Action {
        match p {
            PlainStep::Out(a) => a,
            PlainStep::Newline => {
                f.newline();
                self.edited()
            }
            PlainStep::Submit { queue } => self.submit(queue, f),
            PlainStep::ClearMasked => {
                self.clear(f);
                Action::Redraw
            }
            PlainStep::HistoryPrev { walk } => {
                if walk {
                    self.history_prev(f);
                } else {
                    f.key(key, true, km);
                }
                Action::Redraw
            }
            PlainStep::HistoryNext { walk } => {
                if walk {
                    self.history_next(f);
                } else {
                    f.key(key, true, km);
                }
                Action::Redraw
            }
            PlainStep::Edit { multiline } => match f.key(key, multiline, km) {
                Edit::Changed => self.edited(),
                Edit::Moved => Action::Redraw,
                Edit::Unhandled => Action::None,
            },
        }
    }

    /// An edit leaves history browsing.
    fn edited(&mut self) -> Action {
        self.browse = None;
        Action::Redraw
    }

    fn accept_ghost(&mut self, g: &str, f: &mut impl Field) -> Action {
        f.insert(g);
        self.edited()
    }

    /// Stores a prediction for `text_for` if the buffer still holds exactly that with the cursor at its end.
    pub fn set_ghost(&mut self, text_for: &str, g: String, f: &impl Field) {
        if !g.is_empty() && self.menu.is_none() && !self.locked() && f.cursor().at_end() && self.text(f) == text_for {
            self.ghost = Some(g);
        }
    }

    /// The buffer text worth predicting a continuation for, if any.
    pub fn predict_query(&self, f: &impl Field) -> Option<String> {
        let t = self.text(f);
        let cur = f.cursor();
        let ok = cur.at_end()
            && !cur.blank
            && !t.starts_with('/')
            && !t.starts_with('!')
            && self.browse.is_none()
            && self.menu.is_none()
            && !self.locked();
        ok.then_some(t)
    }

    pub fn has_ghost(&self) -> bool {
        self.ghost.is_some()
    }

    /// Rebuilds the menu after the text or `commands` changed under it.
    pub fn refresh(&mut self, commands: &[Entry], f: &impl Field) {
        self.refresh_menu(commands, f);
    }

    fn refresh_menu(&mut self, commands: &[Entry], f: &impl Field) {
        let text = self.text(f);
        if self.menu_closed_for.as_ref().is_some_and(|c| *c != text) {
            self.menu_closed_for = None;
        }
        let new = self.build_menu(&text, commands, f.cursor().rows);
        self.menu = match (new, self.menu.take()) {
            (Some(mut n), Some(old)) if old.items == n.items && old.arg == n.arg => {
                n.sel = old.sel.min(n.items.len() - 1);
                n.moved = old.moved;
                Some(n)
            }
            (n, _) => n,
        };
    }

    fn build_menu(&self, text: &str, commands: &[Entry], rows: usize) -> Option<Menu> {
        if rows != 1 || self.browse.is_some() || self.locked() || self.menu_closed_for.as_deref() == Some(text) {
            return None;
        }
        let body = text.strip_prefix('/')?;
        let (items, descs, needs_arg, arg, exact, paths) = match body.split_once(char::is_whitespace) {
            None => {
                let idx = complete::rank(commands, body, &self.slash_usage);
                let pick = |f: fn(&Entry) -> String| idx.iter().map(|&i| f(&commands[i])).collect::<Vec<_>>();
                let exact = commands.iter().any(|c| c.name == body);
                (
                    pick(|e| e.name.clone()),
                    pick(|e| e.desc.clone()),
                    idx.iter().map(|&i| commands[i].needs_arg).collect::<Vec<_>>(),
                    None,
                    exact,
                    false,
                )
            }
            Some((name, partial)) => {
                // The second word completes from what the first one allows (`/remote stop <id>`); a third has none.
                let (cmd, first, partial) = match partial.split_once(char::is_whitespace) {
                    Some((first, rest)) if !rest.contains(char::is_whitespace) => (name, Some(first), rest),
                    Some(_) => return None,
                    None => (name, None, partial),
                };
                let e = commands.iter().find(|c| c.name == cmd)?;
                let (args, arg_descs, paths, owner) = match first {
                    None if !e.args.is_empty() => (&e.args, &e.arg_descs, e.paths, name.to_owned()),
                    Some(first) => {
                        let s = e.sub.iter().find(|s| s.arg == first)?;
                        (&s.items, &s.descs, false, format!("{name} {first}"))
                    }
                    None => return None,
                };
                let lower = partial.to_lowercase();
                let offered = |a: &str| cmd != "thinking" || a != "persistent" || self.persistent_thinking;
                let hits: Vec<usize> = (0..args.len())
                    .filter(|&i| args[i].to_lowercase().starts_with(&lower) && offered(&args[i]))
                    .collect();
                let items: Vec<String> = hits.iter().map(|&i| args[i].clone()).collect();
                let descs: Vec<String> = hits.iter().map(|&i| arg_descs.get(i).cloned().unwrap_or_default()).collect();
                let n = items.len();
                // A directory typed out (or nothing yet) is the argument; its entries are what could follow.
                let exact =
                    args.iter().any(|a| a == partial) || (paths && (partial.is_empty() || partial.ends_with('/')));
                (items, descs, vec![false; n], Some(owner), exact, paths)
            }
        };
        (!items.is_empty()).then_some(Menu { items, descs, needs_arg, sel: 0, arg, exact, paths, moved: false })
    }

    /// Pasted text. A paste made only of image-file paths attaches those images instead.
    pub fn on_paste(&mut self, s: &str, commands: &[Entry], f: &mut impl Field) -> Result<(), String> {
        let r = self.paste_inner(s, f);
        self.refresh_menu(commands, f);
        r
    }

    fn paste_inner(&mut self, s: &str, f: &mut impl Field) -> Result<(), String> {
        self.ghost = None;
        self.magic_space = false;
        self.browse = None;
        if self.locked() {
            f.insert(&normalize_paste(s));
            return Ok(());
        }
        if let Some(paths) = image::paths_in_paste(s) {
            // Load everything first: a failure part-way must not leave some of the paste attached.
            let imgs = paths.iter().map(|p| image::load_in(&self.blobs, p)).collect::<Result<Vec<_>, _>>()?;
            for img in imgs {
                self.attach_image(img, f);
                if !self.detached {
                    f.insert(" ");
                }
            }
            return Ok(());
        }
        let text = normalize_paste(s);
        if text.contains('\n') || text.trim_start().starts_with('!') || text.chars().count() > PASTE_MAX_CHARS {
            let token = self.register_paste(text);
            f.insert(&token.to_string());
        } else {
            f.insert(&text);
        }
        Ok(())
    }

    fn register_paste(&mut self, text: String) -> char {
        self.paste_count += 1;
        let n = self.paste_count;
        let token = char::from_u32(TOKEN_BASE + n as u32).unwrap_or(char::REPLACEMENT_CHARACTER);
        let breaks = text.matches('\n').count();
        let marker = if breaks > 0 {
            format!("[Paste #{n}, +{breaks} lines]")
        } else {
            format!("[Paste #{n}, {} chars]", text.chars().count())
        };
        self.pastes.push(Paste { token, marker, content: text });
        token
    }

    fn restore_pastes(&mut self, input: &UserInput) -> String {
        if !input.valid_paste_ranges() || input.pasted.is_empty() {
            return input.text.clone();
        }
        let mut text = String::new();
        let mut at = 0;
        for span in &input.pasted {
            text.push_str(&input.text[at..span.start]);
            text.push(self.register_paste(input.text[span.clone()].to_owned()));
            at = span.end;
        }
        text.push_str(&input.text[at..]);
        text
    }

    /// Replaces the buffer and keeps the cursor at the end. Paste and image markers still in the
    /// buffer remain expandable.
    pub fn set_text(&mut self, s: &str, f: &mut impl Field) {
        self.browse = None;
        self.ghost = None;
        self.magic_space = false;
        let s = self.pastes.iter().fold(s.to_owned(), |s, p| s.replace(&p.marker, &p.token.to_string()));
        f.set(&s);
    }

    /// Appends quote blocks after the text (a blank line apart) and puts the cursor on the row
    /// right under the first one, ready for the comment. The transcript ends a quote at the first
    /// line without `>` (see `block::end_quotes`), so the comment is not part of it.
    pub fn append_quotes(&mut self, quotes: &[String], f: &mut impl Field) {
        let old = self.text(f);
        let mut text = if old.trim().is_empty() { String::new() } else { format!("{}\n\n", old.trim_end()) };
        let base = text.matches('\n').count();
        let first = quotes.first().map_or(0, |q| q.matches('\n').count() + 1);
        for q in quotes {
            text.push_str(q);
            text.push_str("\n\n");
        }
        self.set_text(&text, f);
        self.menu = None;
        f.set_cursor(base + first, 0);
    }

    /// Returns the buffer with paste markers expanded and the images whose markers survive, in
    /// order of first appearance; records the text in history and clears the composer.
    pub fn take_for_submit(&mut self, f: &mut impl Field) -> UserInput {
        let raw = f.text();
        let mut input = self.draft_input(&raw);
        let mut found: Vec<(usize, Image)> = std::mem::take(&mut self.images)
            .into_iter()
            .filter_map(|(m, img)| raw.find(&m).map(|at| (at, img)))
            .collect();
        found.sort_by_key(|(at, _)| *at);
        input.images = found.into_iter().map(|(_, img)| img).collect();
        input.images.append(&mut self.held);
        if input.pasted.is_empty() {
            self.push_history(&input.text);
        }
        self.clear(f);
        input
    }

    /// Keeps the image for submission: held beside the text when `hold_images` was asked for, else as an
    /// `[Image #n]` marker inserted at the cursor.
    pub fn attach_image(&mut self, img: Image, f: &mut impl Field) {
        self.browse = None;
        if self.detached {
            self.held.push(img);
            return;
        }
        self.image_count += 1;
        let marker = format!("[Image #{}]", self.image_count);
        f.insert(&marker);
        self.images.push((marker, img));
    }

    /// Appends queued inputs back into the buffer (blank-line separated), re-attaching their images
    /// under fresh markers. Images pair with the markers in each item's text in order, as
    /// `take_for_submit` produced them. Handed back, untouched, while the buffer is locked.
    pub fn restore(&mut self, items: Vec<UserInput>, f: &mut impl Field) -> Result<(), Vec<UserInput>> {
        if self.locked() {
            return Err(items);
        }
        let mut text = f.text();
        let mut attached = Vec::new();
        for item in items {
            let restored = self.restore_pastes(&item);
            if self.detached {
                let t = without_image_markers(&restored);
                self.held.extend(item.images);
                if text.trim().is_empty() {
                    text = t;
                } else if !t.trim().is_empty() {
                    text = format!("{text}\n\n{t}");
                }
                continue;
            }
            let mut t = String::new();
            let mut at = 0;
            let mut images = item.images.into_iter();
            for span in image_marker_spans(&restored) {
                let Some(img) = images.next() else { break };
                self.image_count += 1;
                let marker = format!("[Image #{}]", self.image_count);
                t.push_str(&restored[at..span.start]);
                t.push_str(&marker);
                at = span.end;
                attached.push((marker, img));
            }
            t.push_str(&restored[at..]);
            if text.trim().is_empty() {
                text = t;
            } else if !t.trim().is_empty() {
                text = format!("{text}\n\n{t}");
            }
        }
        self.browse = None;
        self.ghost = None;
        self.magic_space = false;
        f.set(&text);
        self.images.extend(attached);
        Ok(())
    }

    fn clear(&mut self, f: &mut impl Field) {
        self.ghost = None;
        self.magic_space = false;
        f.set("");
        self.pastes.clear();
        self.images.clear();
        self.held.clear();
        self.browse = None;
        self.image_count = 0;
    }

    fn submit(&mut self, queue: bool, f: &mut impl Field) -> Action {
        if self.locked() || (self.is_empty(f) && self.held.is_empty()) {
            return Action::None;
        }
        let text = self.take_for_submit(f);
        if queue { Action::QueueFollowUp(text) } else { Action::Submit(text) }
    }

    /// The history replaced by `history` (the prompts, oldest first): another composer submitted something, or the
    /// file was read after this one began.
    pub fn replace_history(&mut self, history: Vec<String>) {
        self.slash_usage = slash_usage(&history);
        self.history = history;
        self.browse = None;
    }

    /// The prompts submitted since the last call, with the directory each was written in. Only a composer with no
    /// history file has any.
    pub fn take_fresh(&mut self) -> Vec<(String, String)> {
        std::mem::take(&mut self.fresh)
    }

    pub fn push_history(&mut self, text: &str) {
        if self.private || withheld(text) || text.trim().is_empty() || self.history.last().is_some_and(|h| h == text) {
            return;
        }
        if self.history_path.is_none() {
            self.fresh.push((text.to_owned(), self.cwd.clone()));
        }
        if let Some(path) = &self.history_path {
            // Best effort: history persistence must not block the prompt. Prompts are private text.
            if let Ok(mut file) = mu_common::fs::open_private_append(path) {
                let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
                let row = serde_json::json!({ "text": text, "cwd": self.cwd, "ts": ts });
                let _ = writeln!(file, "{row}");
            }
        }
        self.history.push(text.to_owned());
        if self.history.len() > HISTORY_MAX {
            self.history.remove(0);
        }
        self.slash_usage = slash_usage(&self.history);
    }

    fn history_prev(&mut self, f: &mut impl Field) {
        if self.locked() {
            return;
        }
        self.ghost = None;
        match self.browse.take() {
            None => {
                if self.history.is_empty() {
                    return;
                }
                let cur = f.cursor();
                let draft = Draft {
                    text: f.text(),
                    row: cur.row,
                    col: cur.col,
                    kill: f.kill(),
                    pastes: std::mem::take(&mut self.pastes),
                    images: std::mem::take(&mut self.images),
                    held: std::mem::take(&mut self.held),
                };
                self.browse = Some((self.history.len() - 1, draft));
            }
            Some((i, draft)) => {
                self.browse = Some((i.saturating_sub(1), draft));
            }
        }
        self.load_browsed(f);
    }

    fn history_next(&mut self, f: &mut impl Field) {
        if self.locked() {
            return;
        }
        let Some((i, draft)) = self.browse.take() else { return };
        if i + 1 < self.history.len() {
            self.browse = Some((i + 1, draft));
            self.load_browsed(f);
        } else {
            f.set(&draft.text);
            f.set_cursor(draft.row, draft.col);
            f.set_kill(&draft.kill);
            self.pastes = draft.pastes;
            self.images = draft.images;
            self.held = draft.held;
        }
    }

    fn load_browsed(&mut self, f: &mut impl Field) {
        if let Some((i, _)) = &self.browse {
            f.set(&self.history[*i]);
            self.pastes.clear();
            self.images.clear();
        }
    }
}

/// `text` without its `[Image #n]` markers, for a UI that shows the images themselves. A marker between two spaces
/// leaves one, and the blank lines a marker leaves behind close up.
pub fn without_image_markers(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for r in image_marker_spans(text) {
        out.push_str(&text[at..r.start]);
        at = r.end;
        if out.ends_with(' ') && text[at..].starts_with(' ') {
            at += 1;
        }
    }
    out.push_str(&text[at..]);
    let mut tidy = String::with_capacity(out.len());
    let mut newlines = 0;
    for c in out.trim().chars() {
        newlines = if c == '\n' { newlines + 1 } else { 0 };
        if newlines <= 2 {
            tidy.push(c);
        }
    }
    tidy
}

/// Byte ranges of every `[Image #n]` marker in `text`.
fn image_marker_spans(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(i) = text[at..].find("[Image #") {
        let start = at + i;
        let digits = &text[start + 8..];
        let n = digits.bytes().take_while(u8::is_ascii_digit).count();
        if n > 0 && digits.as_bytes().get(n) == Some(&b']') {
            let end = start + 8 + n + 1;
            out.push(start..end);
            at = end;
        } else {
            at = start + 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::history::{HISTORY_COMPACT_AT, count_lines, tail_lines};
    use super::*;
    use crate::keys::Mods;

    fn png() -> Image {
        Image { data: "QUJD".into(), mime_type: "image/png".into(), ..Default::default() }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mu-front-composer-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn quotes_go_after_the_text_with_the_cursor_right_under_the_first() {
        let (mut c, mut f) = (Composer::new(None), Editor::default());
        c.set_text("hi", &mut f);
        c.append_quotes(&["> a".to_string(), "> b\n> c".to_string()], &mut f);
        assert_eq!(c.text(&f), "hi\n\n> a\n\n> b\n> c\n\n");
        assert_eq!((f.row, f.col), (3, 0));
        let (mut c, mut f) = (Composer::new(None), Editor::default());
        c.append_quotes(&["> x".to_string()], &mut f);
        assert_eq!(c.text(&f), "> x\n\n");
        assert_eq!((f.row, f.col), (1, 0));
    }

    #[test]
    fn history_loads_both_formats() {
        let path = temp_dir("formats").join("history.jsonl");
        std::fs::write(&path, "\"legacy\"\n{\"text\":\"new\",\"cwd\":\"/x\",\"ts\":5}\n").unwrap();
        let mut c = Composer::new(Some(path.clone()));
        assert_eq!(c.history, ["legacy", "new"]);
        c.set_cwd(Path::new("/w"));
        c.push_history("third");
        let last = std::fs::read_to_string(&path).unwrap().lines().last().unwrap().to_owned();
        let v: serde_json::Value = serde_json::from_str(&last).unwrap();
        assert_eq!((v["text"].as_str(), v["cwd"].as_str()), (Some("third"), Some("/w")));
        assert!(v["ts"].as_u64().unwrap() > 0);
    }

    #[test]
    fn history_reads_only_the_tail_and_compacts() {
        let p = temp_dir("tail").join("h.jsonl");
        let body: String = (0..HISTORY_COMPACT_AT + 500)
            .map(|i| format!("{{\"text\":\"prompt number {i} padded padded\"}}\n"))
            .collect();
        std::fs::write(&p, body).unwrap();
        let c = Composer::new(Some(p.clone()));
        assert_eq!(c.history.len(), HISTORY_MAX);
        assert!(c.history.last().unwrap().contains(&format!("{}", HISTORY_COMPACT_AT + 499)));
        assert_eq!(count_lines(&p), HISTORY_MAX, "file rewritten to the tail");
        assert_eq!(tail_lines(&p, 3).len(), 3);
    }

    #[test]
    fn yank_after_browsing_history_gives_back_the_kill_from_before() {
        let km = Keymap::defaults();
        let (mut c, mut f) = (Composer::new(None), Editor::default());
        c.push_history("older prompt");
        c.set_text("keep this", &mut f);
        f.set_cursor(0, 5);
        let key = |code, mods| Key::new(code, mods);
        c.on_key(&key(KeyCode::Char('k'), Mods::CTRL), false, &[], &mut f, &km);
        assert_eq!(c.text(&f), "keep ");
        c.on_key(&Key::plain(KeyCode::Up), false, &[], &mut f, &km);
        assert_eq!(c.text(&f), "older prompt", "the history entry is on show");
        c.on_key(&Key::plain(KeyCode::Down), false, &[], &mut f, &km);
        assert_eq!(c.text(&f), "keep ", "the draft is back");
        c.on_key(&key(KeyCode::Char('y'), Mods::CTRL), false, &[], &mut f, &km);
        assert_eq!(c.text(&f), "keep this", "Ctrl-Y yanks what was killed before browsing");
    }

    #[test]
    fn restore_renumbers_images_against_existing_buffer() {
        let (mut c, mut f) = (Composer::new(None), Editor::default());
        c.attach_image(png(), &mut f);
        let mut other = png();
        other.data = "REVG".into();
        let queued = UserInput {
            text: "see [Image #1] and [Image #2]".into(),
            images: vec![other.clone(), other.clone()],
            ..Default::default()
        };
        c.restore(vec![queued], &mut f).unwrap();
        assert_eq!(c.text(&f), "[Image #1]\n\nsee [Image #2] and [Image #3]");
        let input = c.take_for_submit(&mut f);
        assert_eq!(input.images, vec![png(), other.clone(), other]);
    }

    fn other_png() -> Image {
        Image { data: "REVG".into(), ..png() }
    }

    #[test]
    fn held_images_leave_the_text_alone_and_go_out_in_attach_order() {
        let (mut c, mut f) = (Composer::new(None), Editor::default());
        c.hold_images();
        c.set_text("look", &mut f);
        c.attach_image(png(), &mut f);
        c.attach_image(other_png(), &mut f);
        assert_eq!(c.text(&f), "look");
        assert_eq!(c.held_images(), [png(), other_png()]);
        let input = c.take_for_submit(&mut f);
        assert_eq!(input.text, "look");
        assert_eq!(input.images, vec![png(), other_png()]);
        assert!(c.held_images().is_empty(), "submitting clears them");
    }

    #[test]
    fn a_held_image_can_be_removed_by_index() {
        let (mut c, mut f) = (Composer::new(None), Editor::default());
        c.hold_images();
        c.attach_image(png(), &mut f);
        c.attach_image(other_png(), &mut f);
        assert!(c.remove_held_image(0));
        assert!(!c.remove_held_image(1));
        assert_eq!(c.take_for_submit(&mut f).images, vec![other_png()]);
    }

    #[test]
    fn held_images_alone_can_be_submitted() {
        let (mut c, mut f) = (Composer::new(None), Editor::default());
        c.hold_images();
        c.attach_image(png(), &mut f);
        let km = Keymap::defaults();
        match c.on_key(&Key::plain(KeyCode::Enter), false, &[], &mut f, &km) {
            Action::Submit(input) => assert_eq!(input.images, vec![png()]),
            _ => panic!("expected a submit"),
        }
    }

    #[test]
    fn held_images_survive_browsing_history() {
        let km = Keymap::defaults();
        let (mut c, mut f) = (Composer::new(None), Editor::default());
        c.hold_images();
        c.push_history("older");
        c.set_text("draft", &mut f);
        c.attach_image(png(), &mut f);
        c.on_key(&Key::plain(KeyCode::Up), false, &[], &mut f, &km);
        assert_eq!(c.text(&f), "older");
        assert!(c.held_images().is_empty());
        c.on_key(&Key::plain(KeyCode::Down), false, &[], &mut f, &km);
        assert_eq!(c.text(&f), "draft");
        assert_eq!(c.held_images(), [png()]);
    }

    #[test]
    fn restore_holds_the_images_and_strips_their_markers() {
        let (mut c, mut f) = (Composer::new(None), Editor::default());
        c.hold_images();
        c.attach_image(png(), &mut f);
        let queued = UserInput {
            text: "see [Image #1] and [Image #2]".into(),
            images: vec![other_png(), other_png()],
            ..Default::default()
        };
        c.restore(vec![queued], &mut f).unwrap();
        assert_eq!(c.text(&f), "see and");
        assert_eq!(c.held_images(), [png(), other_png(), other_png()]);
    }

    #[test]
    fn markers_come_out_and_leave_tidy_text() {
        assert_eq!(without_image_markers("[Image #1]\n\nsee [Image #2] and [Image #3]"), "see and");
        assert_eq!(without_image_markers("a\n\n[Image #1]\n\nb"), "a\n\nb");
        assert_eq!(without_image_markers("[Image #1]"), "");
        assert_eq!(without_image_markers("keep [Image #x] and [Image 2]"), "keep [Image #x] and [Image 2]");
    }

    #[test]
    fn restore_is_refused_while_a_key_or_command_is_typed() {
        let (mut c, mut f) = (Composer::new(None), Editor::default());
        c.set_masked(true, &mut f);
        f.insert_str("sk-1");
        let back = c.restore(vec![UserInput::from("queued prompt")], &mut f).unwrap_err();
        assert_eq!(back[0].text, "queued prompt");
        assert_eq!(c.text(&f), "sk-1", "the typed key is untouched");
        c.set_masked(false, &mut f);
        c.restore(back, &mut f).unwrap();
        assert_eq!(c.text(&f), "queued prompt");
    }

    #[test]
    fn a_secret_is_wiped_from_the_field_when_taken() {
        let (mut c, mut f) = (Composer::new(None), Editor::default());
        c.set_masked(true, &mut f);
        f.insert_str("k2");
        assert_eq!(c.take_secret(&mut f).expose(), "k2");
        assert!(c.is_empty(&f) && f.masked);
    }
}
