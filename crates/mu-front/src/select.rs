//! Filterable list dialog: its state and keys. A UI draws it from the public fields.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::rc::Rc;

use crate::editor::{self, Editor};
use crate::keymap::{self, Bind, Keymap};
use crate::keys::{Key, KeyCode, Mods};
use mu_base::events::PreviewKind;

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub label: String,
    pub detail: String,
}

/// The key half of a footer entry: literal text, or an action the UI names by its own keymap.
#[derive(Clone, Debug, PartialEq)]
pub enum HintKey {
    Text(String),
    Action(&'static Bind),
}

/// A footer naming keys: each key with what it does, in order. The UI writes it as
/// `key label · key label`, resolving actions through its keymap.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hint(pub Vec<(HintKey, String)>);

impl Hint {
    /// Entries whose keys are literal text.
    pub fn of(parts: &[(&str, &str)]) -> Self {
        Hint(parts.iter().map(|(k, l)| (HintKey::Text((*k).into()), (*l).into())).collect())
    }

    pub fn then(mut self, key: &str, label: &str) -> Self {
        self.0.push((HintKey::Text(key.into()), label.into()));
        self
    }

    pub fn then_action(mut self, bind: &'static Bind, label: &str) -> Self {
        self.0.push((HintKey::Action(bind), label.into()));
        self
    }
}

pub enum SelectResult {
    Pending,
    Cancelled,
    /// Left (with the filter empty) or Shift-Tab, when `back_keys` is on.
    Back,
    /// Indices into the original items, ascending.
    Chosen(Vec<usize>),
    /// Like `Chosen`, with the note (only when the note is non-empty).
    Noted(Vec<usize>, String),
    Text(String),
    /// The skip row was chosen (see `skip_row`).
    Skipped,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Row {
    Item(usize),
    Free,
    Skip,
}

/// What the keys go to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    /// The filter and the list.
    List,
    /// The free-text answer.
    Text,
    /// The note on the highlighted row.
    Note,
}

pub struct Select {
    pub title: String,
    /// Paragraph above the title: what the question is about.
    pub context: String,
    /// How far the UI has scrolled the context, and the most it can; the UI sets both as it draws.
    pub context_scroll: Cell<usize>,
    pub context_scroll_max: Cell<usize>,
    pub items: Vec<Item>,
    pub multi: bool,
    pub free: Option<String>,
    /// Label of the last row, which declines the question: Enter on it returns `SelectResult::Skipped`.
    pub skip: Option<String>,
    /// The filter line. Single line: Enter and newlines are the caller's.
    pub filter: Editor,
    /// Whether typing filters the list. Off, the filter line is not drawn and typed text is ignored.
    pub filterable: bool,
    /// Highlighted row position in the filtered row list.
    pub sel: usize,
    /// Original indices toggled (multi) or preselected.
    pub checked: BTreeSet<usize>,
    pub mode: Mode,
    /// The free-text answer. Kept after Esc, so the row shows it and Enter edits it again.
    pub text: Editor,
    /// Lowercased `label detail` of each item, built once.
    haystacks: Vec<String>,
    /// The filtered rows for the filter they were computed with; reused until the filter changes.
    rows_cache: RefCell<Option<(String, Rc<Vec<Row>>)>>,
    /// Note key enabled: Tab, or Right (with the filter empty), edits a note.
    pub notes: bool,
    pub note: Editor,
    /// The note before the edit, restored by Esc.
    note_before: String,
    /// Keys that pick an item at once while the filter is empty (single-select): `(key, item index)`.
    pub quick: Vec<(char, usize)>,
    /// A dim line at the bottom naming the keys.
    pub hint: Option<Hint>,
    /// One entry per item (by item index): a monospace block shown in a box under the item.
    pub previews: Vec<Option<String>>,
    /// The content kind the model declared for each preview; `None` is guessed from the text.
    pub kinds: Vec<Option<PreviewKind>>,
    /// One entry per item: dim lines under the list while that item is highlighted (compact layout).
    pub details: Vec<Option<String>>,
    /// Ask layout: each option's description under its label, then its note and preview box. Otherwise a description sits inline after its label.
    pub described: bool,
    /// Left (with the filter empty) and Shift-Tab return `SelectResult::Back`.
    pub back: bool,
    /// Left and Right (with the filter empty) move the highlight, as Up and Down do, for options laid out in a row:
    /// Tab alone takes a note, and Shift-Tab goes back.
    pub horizontal: bool,
}

impl Select {
    pub fn new(title: &str, items: Vec<Item>) -> Self {
        let haystacks = items.iter().map(|it| format!("{} {}", it.label, it.detail).to_lowercase()).collect();
        Select {
            haystacks,
            rows_cache: Default::default(),
            title: title.to_string(),
            context: String::new(),
            context_scroll: Cell::new(0),
            context_scroll_max: Cell::new(0),
            items,
            multi: false,
            free: None,
            skip: None,
            filter: Editor::default(),
            filterable: true,
            sel: 0,
            checked: BTreeSet::new(),
            mode: Mode::List,
            text: Editor::default(),
            notes: false,
            note: Editor::default(),
            note_before: String::new(),
            quick: Vec::new(),
            hint: None,
            previews: Vec::new(),
            kinds: Vec::new(),
            details: Vec::new(),
            described: false,
            back: false,
            horizontal: false,
        }
    }

    /// Left and Right move the highlight (see `horizontal`).
    pub fn horizontal(mut self) -> Self {
        self.horizontal = true;
        self
    }

    pub fn multi(mut self) -> Self {
        self.multi = true;
        self
    }

    /// No filter: the list is not narrowed by typing, so letters, and Space in multi-select, are the caller's keys.
    pub fn unfiltered(mut self) -> Self {
        self.filterable = false;
        self
    }

    /// The ask layout (see `described`).
    pub fn described(mut self) -> Self {
        self.described = true;
        self
    }

    /// A paragraph above the title that says what the question is about.
    pub fn context(mut self, text: &str) -> Self {
        self.context = text.trim().to_string();
        self
    }

    /// Left (with the filter empty) and Shift-Tab go back.
    pub fn back_keys(mut self, on: bool) -> Self {
        self.back = on;
        self
    }

    pub fn free_text(mut self, label: &str) -> Self {
        self.free = Some(label.to_string());
        *self.rows_cache.borrow_mut() = None;
        self
    }

    /// Adds a last row that declines the question.
    pub fn skip_row(mut self, label: &str) -> Self {
        self.skip = Some(label.to_string());
        *self.rows_cache.borrow_mut() = None;
        self
    }

    /// Highlights `idx`. In multi mode it is also checked.
    pub fn preselect(mut self, idx: usize) -> Self {
        if idx < self.items.len() {
            self.sel = idx;
            self.checked.insert(idx);
        }
        self
    }

    /// Checks every index in `idxs` and highlights the first.
    pub fn preselect_all(mut self, idxs: &[usize]) -> Self {
        if let Some(&first) = idxs.iter().find(|&&i| i < self.items.len()) {
            self.sel = first;
        }
        self.checked.extend(idxs.iter().copied().filter(|&i| i < self.items.len()));
        self
    }

    /// Fills the free-text answer and highlights the free-text row.
    pub fn prefill_text(mut self, s: &str) -> Self {
        if self.free.is_some() {
            self.text = Editor::from_text(s);
            self.sel = self.items.len();
        }
        self
    }

    /// Masks the free-text input with bullets so typed secrets are never shown.
    pub fn masked(mut self) -> Self {
        self.text.masked = true;
        self
    }

    /// Opens the free-text row for editing with `s` already typed, and its cursor at the end. Unlike
    /// `prefill_text` the row is live, so Enter submits and Esc returns to the list.
    pub fn edit_text(mut self, s: &str) -> Self {
        if self.free.is_some() {
            let masked = self.text.masked;
            self.text = Editor::from_text(s);
            self.text.masked = masked;
            self.sel = self.items.len();
            self.mode = Mode::Text;
        }
        self
    }

    /// Highlights the skip row.
    pub fn prefill_skip(mut self) -> Self {
        if self.skip.is_some() {
            self.sel = self.items.len() + usize::from(self.free.is_some());
        }
        self
    }

    /// Sets the note that the next submit carries.
    pub fn note_text(mut self, s: &str) -> Self {
        self.note = Editor::from_text(s);
        self
    }

    /// Enables the note key (see `notes`).
    pub fn notes(mut self) -> Self {
        self.notes = true;
        self
    }

    pub fn quick_keys(mut self, keys: Vec<(char, usize)>) -> Self {
        self.quick = keys;
        self
    }

    pub fn hint(mut self, hint: Hint) -> Self {
        self.hint = Some(hint);
        self
    }

    pub fn previews(mut self, previews: Vec<Option<String>>) -> Self {
        self.previews = previews;
        self
    }

    /// Text shown under the list while the item at the same index is highlighted.
    pub fn details(mut self, details: Vec<Option<String>>) -> Self {
        self.details = details;
        self
    }

    pub fn preview_kinds(mut self, kinds: Vec<Option<PreviewKind>>) -> Self {
        self.kinds = kinds;
        self
    }

    /// The original index of the highlighted item, or `None` when the highlight is on the free-text row.
    pub fn highlighted(&self) -> Option<usize> {
        match self.rows().get(self.sel) {
            Some(Row::Item(i)) => Some(*i),
            _ => None,
        }
    }

    /// Whether the filter holds text, so that typed keys are the filter's rather than the caller's.
    pub fn is_filtering(&self) -> bool {
        !self.filter.is_empty()
    }

    /// Whether the free-text row is open for typing.
    pub fn is_editing(&self) -> bool {
        self.mode == Mode::Text
    }

    /// The note or the free-text row takes keystrokes, so they are not shortcuts.
    pub fn is_typing(&self) -> bool {
        self.mode != Mode::List
    }

    /// Moves the highlight to item `idx`; dialogs that use it keep the filter empty.
    pub fn select_row(&mut self, idx: usize) {
        self.sel = idx.min(self.items.len().saturating_sub(1));
    }

    pub fn on_key(&mut self, key: Key, km: &Keymap) -> SelectResult {
        if !self.context.is_empty() {
            if km.hit(&keymap::SELECT_CONTEXT_UP, &key) {
                self.context_scroll.set(self.context_scroll.get().saturating_sub(1));
                return SelectResult::Pending;
            }
            if km.hit(&keymap::SELECT_CONTEXT_DOWN, &key) {
                self.context_scroll.set(self.context_scroll.get().saturating_add(1).min(self.context_scroll_max.get()));
                return SelectResult::Pending;
            }
        }
        match self.mode {
            Mode::Text => return self.text_key(key, km),
            Mode::Note => return self.note_key(key, km),
            Mode::List => {}
        }
        let rows = self.rows();
        let n = rows.len();
        self.sel = self.sel.min(n.saturating_sub(1));
        if let KeyCode::Char(c) = key.code
            && !key.mods.intersects(Mods::CTRL | Mods::ALT)
            && self.filter.is_empty()
            && !self.multi
            && let Some(i) = self.quick_item(c)
        {
            return self.finish(vec![i]);
        }
        if km.hit(&keymap::SELECT_CANCEL, &key) {
            SelectResult::Cancelled
        } else if self.horizontal && self.filter.is_empty() && km.hit(&keymap::SELECT_BACK_EMPTY, &key) {
            self.step(-1, n);
            SelectResult::Pending
        } else if self.horizontal && self.filter.is_empty() && km.hit(&keymap::SELECT_NOTE_EMPTY, &key) {
            self.step(1, n);
            SelectResult::Pending
        } else if self.back && km.hit(&keymap::SELECT_BACK, &key)
            || self.back && self.filter.is_empty() && km.hit(&keymap::SELECT_BACK_EMPTY, &key)
        {
            SelectResult::Back
        } else if km.hit(&keymap::SELECT_UP, &key) {
            self.step(-1, n);
            SelectResult::Pending
        } else if km.hit(&keymap::SELECT_DOWN, &key) {
            self.step(1, n);
            SelectResult::Pending
        } else if km.hit(&keymap::SELECT_CHOOSE, &key) {
            self.choose(&rows)
        } else if self.notes && self.filter.is_empty() && km.hit(&keymap::SELECT_NOTE_EMPTY, &key)
            || self.notes && km.hit(&keymap::SELECT_NOTE, &key)
        {
            self.start_note(&rows)
        } else if self.multi && self.filter.is_empty() && km.hit(&keymap::SELECT_TOGGLE, &key) {
            // Space toggles only while the filter is empty (always, when unfiltered); with text in
            // it, Space is part of the filter.
            if let Some(Row::Item(i)) = rows.get(self.sel)
                && !self.checked.remove(i)
            {
                self.checked.insert(*i);
            }
            SelectResult::Pending
        } else {
            if self.filterable && self.filter.key(&key, false, km) == editor::Edit::Changed {
                self.sel = 0;
            }
            SelectResult::Pending
        }
    }

    /// Typing the free-text answer: Enter submits it, Esc goes back to the list.
    fn text_key(&mut self, key: Key, km: &Keymap) -> SelectResult {
        if km.hit(&keymap::SELECT_CANCEL, &key) {
            self.mode = Mode::List;
            SelectResult::Pending
        } else if self.back && km.hit(&keymap::SELECT_BACK, &key) {
            SelectResult::Back
        } else if km.hit(&keymap::SUBMIT, &key) {
            if self.text.is_blank() {
                SelectResult::Pending
            } else if self.multi && !self.checked.is_empty() {
                SelectResult::Noted(self.checked.iter().copied().collect(), self.text.text())
            } else {
                SelectResult::Text(self.text.text())
            }
        } else {
            self.text.key(&key, true, km);
            SelectResult::Pending
        }
    }

    /// Typing the note on the highlighted row: Enter submits it with the picks, Esc restores the
    /// note as it was and goes back to the list.
    fn note_key(&mut self, key: Key, km: &Keymap) -> SelectResult {
        if km.hit(&keymap::SELECT_CANCEL, &key) {
            self.mode = Mode::List;
            self.note = Editor::from_text(&self.note_before);
            SelectResult::Pending
        } else if km.hit(&keymap::SUBMIT, &key) {
            self.mode = Mode::List;
            let rows = self.rows();
            self.choose(&rows)
        } else {
            self.note.key(&key, true, km);
            SelectResult::Pending
        }
    }

    fn start_note(&mut self, rows: &[Row]) -> SelectResult {
        if matches!(rows.get(self.sel), Some(Row::Item(_))) {
            self.mode = Mode::Note;
            self.note_before = self.note.text();
        }
        SelectResult::Pending
    }

    fn quick_item(&self, c: char) -> Option<usize> {
        let c = c.to_ascii_lowercase();
        self.quick.iter().find(|(k, _)| *k == c).map(|(_, i)| *i)
    }

    /// Pasted text. The free-text answer and the note keep line breaks; the filter takes spaces.
    pub fn on_paste(&mut self, s: &str) {
        let text = editor::normalize_paste(s);
        match self.mode {
            Mode::Text => {
                if self.text.masked {
                    let single: String = text.chars().filter(|c| !matches!(c, '\r' | '\n')).collect();
                    self.text.insert_str(&single);
                } else {
                    self.text.insert_str(&text);
                }
            }
            Mode::Note => self.note.insert_str(&text),
            Mode::List if self.filterable => {
                self.filter.insert_str(&text.replace('\n', " "));
                self.sel = 0;
            }
            Mode::List => {}
        }
    }

    /// The rows for the current filter, recomputed only when the filter changed.
    pub fn rows(&self) -> Rc<Vec<Row>> {
        let filter = self.filter.text();
        let mut cache = self.rows_cache.borrow_mut();
        if let Some((f, rows)) = cache.as_ref()
            && *f == filter
        {
            return rows.clone();
        }
        let q = filter.to_lowercase();
        let mut rows: Vec<Row> =
            (0..self.items.len()).filter(|&i| q.is_empty() || self.haystacks[i].contains(&q)).map(Row::Item).collect();
        if self.free.is_some() {
            rows.push(Row::Free);
        }
        if self.skip.is_some() {
            rows.push(Row::Skip);
        }
        let rows = Rc::new(rows);
        *cache = Some((filter, rows.clone()));
        rows
    }

    fn step(&mut self, delta: isize, n: usize) {
        if n > 0 {
            self.sel = (self.sel as isize + delta).rem_euclid(n as isize) as usize;
        }
    }

    /// Picks the highlighted row, or the checked rows in multi mode. The free-text row opens its
    /// editor, even with rows checked: they are then submitted with the typed text as its note.
    fn choose(&mut self, rows: &[Row]) -> SelectResult {
        if rows.get(self.sel) == Some(&Row::Skip) {
            return SelectResult::Skipped;
        }
        if self.multi && !self.checked.is_empty() && rows.get(self.sel) != Some(&Row::Free) {
            return self.finish(self.checked.iter().copied().collect());
        }
        match rows.get(self.sel) {
            Some(Row::Item(i)) => self.finish(vec![*i]),
            Some(Row::Free) => {
                self.mode = Mode::Text;
                SelectResult::Pending
            }
            Some(Row::Skip) | None => SelectResult::Pending,
        }
    }

    /// The picks, with the note when there is one.
    fn finish(&self, picks: Vec<usize>) -> SelectResult {
        let note = self.note.text().trim().to_string();
        if self.notes && !note.is_empty() { SelectResult::Noted(picks, note) } else { SelectResult::Chosen(picks) }
    }
}

pub fn clean_paste(s: &str) -> String {
    s.chars()
        .filter_map(|c| match c {
            '\r' | '\n' | '\t' => Some(' '),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> Key {
        Key::plain(code)
    }

    fn items(labels: &[&str]) -> Vec<Item> {
        labels.iter().map(|l| Item { label: l.to_string(), detail: String::new() }).collect()
    }

    fn type_str(s: &mut Select, t: &str, km: &Keymap) {
        for c in t.chars() {
            s.on_key(key(KeyCode::Char(c)), km);
        }
    }

    fn chosen(r: SelectResult) -> Option<Vec<usize>> {
        match r {
            SelectResult::Chosen(v) => Some(v),
            _ => None,
        }
    }

    #[test]
    fn rebinding_select_keys_replaces_the_defaults() {
        let km = Keymap::with_overrides(&[
            ("select", "move_down", &["f5"]),
            ("select", "choose", &["f6"]),
            ("select", "cancel", &["f7"]),
        ]);
        let mut s = Select::new("t", items(&["a", "b", "c"]));
        s.on_key(key(KeyCode::Down), &km);
        assert_eq!(chosen(s.on_key(key(KeyCode::Enter), &km)), None, "Enter no longer chooses");
        s.on_key(key(KeyCode::F(5)), &km);
        assert_eq!(chosen(s.on_key(key(KeyCode::F(6)), &km)), Some(vec![1]));
        assert!(matches!(s.on_key(key(KeyCode::Esc), &km), SelectResult::Pending));
        assert!(matches!(s.on_key(key(KeyCode::F(7)), &km), SelectResult::Cancelled));
    }

    #[test]
    fn filter_maps_back_to_original_indices() {
        let km = Keymap::defaults();
        let mut s = Select::new("t", items(&["apple", "banana", "Cherry"]));
        type_str(&mut s, "AN", &km);
        assert_eq!(chosen(s.on_key(key(KeyCode::Enter), &km)), Some(vec![1]));
    }

    #[test]
    fn wrap_around_and_cancel() {
        let km = Keymap::defaults();
        let mut s = Select::new("t", items(&["a", "b", "c"]));
        s.on_key(key(KeyCode::Up), &km);
        assert_eq!(chosen(s.on_key(key(KeyCode::Enter), &km)), Some(vec![2]));
        let mut s = Select::new("t", items(&["a"]));
        assert!(matches!(s.on_key(key(KeyCode::Esc), &km), SelectResult::Cancelled));
    }

    #[test]
    fn multi_other_with_rows_checked_opens_the_editor_and_keeps_the_picks() {
        let km = Keymap::defaults();
        let mut s = Select::new("t", items(&["a", "b"])).multi().free_text("Other");
        s.on_key(key(KeyCode::Char(' ')), &km);
        s.on_key(key(KeyCode::Down), &km);
        s.on_key(key(KeyCode::Down), &km);
        assert!(matches!(s.on_key(key(KeyCode::Enter), &km), SelectResult::Pending));
        type_str(&mut s, "hi", &km);
        match s.on_key(key(KeyCode::Enter), &km) {
            SelectResult::Noted(picks, t) => assert_eq!((picks, t.as_str()), (vec![0], "hi")),
            _ => panic!("expected the picks with the text"),
        }
    }

    #[test]
    fn space_toggles_only_while_the_filter_is_empty() {
        let km = Keymap::defaults();
        let mut s = Select::new("t", items(&["new york", "newark"])).multi();
        s.on_key(key(KeyCode::Char(' ')), &km);
        s.on_key(key(KeyCode::Down), &km);
        assert_eq!(chosen(s.on_key(key(KeyCode::Enter), &km)), Some(vec![0]), "empty filter: space toggles");
        let mut s = Select::new("t", items(&["new york", "newark"])).multi();
        type_str(&mut s, "new y", &km);
        s.on_key(key(KeyCode::Char(' ')), &km);
        s.on_key(key(KeyCode::Backspace), &km);
        assert_eq!(chosen(s.on_key(key(KeyCode::Enter), &km)), Some(vec![0]), "the space went into the filter");
    }

    #[test]
    fn left_and_shift_tab_go_back_only_with_the_back_keys_and_an_empty_filter() {
        let km = Keymap::defaults();
        let mut s = Select::new("t", items(&["a", "b"]));
        assert!(matches!(s.on_key(key(KeyCode::Left), &km), SelectResult::Pending), "off by default");
        let mut s = Select::new("t", items(&["a", "b"])).back_keys(true);
        assert!(matches!(s.on_key(key(KeyCode::Left), &km), SelectResult::Back));
        assert!(matches!(s.on_key(Key::new(KeyCode::BackTab, Mods::SHIFT), &km), SelectResult::Back));
        type_str(&mut s, "b", &km);
        assert!(matches!(s.on_key(key(KeyCode::Left), &km), SelectResult::Pending), "with a filter, Left moves");
    }

    #[test]
    fn a_row_of_options_moves_on_left_and_right_and_takes_its_note_on_tab() {
        let km = Keymap::defaults();
        let mut s = Select::new("t", items(&["a", "b", "c"])).notes().back_keys(true).horizontal();
        s.on_key(key(KeyCode::Right), &km);
        s.on_key(key(KeyCode::Right), &km);
        s.on_key(key(KeyCode::Left), &km);
        assert_eq!(s.highlighted(), Some(1), "left and right move, where right alone would start a note");
        assert!(!s.is_typing());
        s.on_key(key(KeyCode::Tab), &km);
        assert!(s.is_typing(), "tab starts the note");
        type_str(&mut s, "x", &km);
        assert!(matches!(s.on_key(key(KeyCode::Enter), &km), SelectResult::Noted(p, n) if p == vec![1] && n == "x"));
        let mut s = Select::new("t", items(&["a", "b"])).back_keys(true).horizontal();
        assert!(matches!(s.on_key(Key::new(KeyCode::BackTab, Mods::SHIFT), &km), SelectResult::Back));
    }

    #[test]
    fn note_submits_the_highlighted_pick_with_the_text() {
        let km = Keymap::defaults();
        let mut s = Select::new("t", items(&["a", "b", "c"])).notes();
        s.on_key(key(KeyCode::Down), &km);
        s.on_key(key(KeyCode::Right), &km);
        type_str(&mut s, " later ", &km);
        assert!(
            matches!(s.on_key(key(KeyCode::Enter), &km), SelectResult::Noted(p, n) if p == vec![1] && n == "later")
        );
    }

    #[test]
    fn esc_in_the_note_restores_the_earlier_note() {
        let km = Keymap::defaults();
        let mut s = Select::new("t", items(&["a", "b", "c"])).notes().note_text("first");
        s.on_key(key(KeyCode::Right), &km);
        type_str(&mut s, " second", &km);
        assert!(matches!(s.on_key(key(KeyCode::Esc), &km), SelectResult::Pending));
        assert!(
            matches!(s.on_key(key(KeyCode::Enter), &km), SelectResult::Noted(p, n) if p == vec![0] && n == "first")
        );
    }

    #[test]
    fn quick_keys_pick_at_once_while_the_filter_is_empty() {
        let km = Keymap::defaults();
        let mut s = Select::new("t", items(&["a", "b", "c"])).quick_keys(vec![('y', 0), ('n', 2)]);
        assert_eq!(chosen(s.on_key(key(KeyCode::Char('N')), &km)), Some(vec![2]));
        let mut s = Select::new("t", items(&["a", "b", "c"])).quick_keys(vec![('y', 0)]);
        type_str(&mut s, "a", &km);
        assert_eq!(chosen(s.on_key(key(KeyCode::Char('y')), &km)), None, "with a filter, y types");
    }

    #[test]
    fn free_text_takes_the_word_jumps_and_kill_keys() {
        let km = Keymap::defaults();
        let mut s = Select::new("t", items(&["a"])).free_text("Other");
        s.on_key(key(KeyCode::Down), &km);
        s.on_key(key(KeyCode::Enter), &km);
        type_str(&mut s, "alpha beta gamma", &km);
        s.on_key(Key::new(KeyCode::Char('b'), Mods::ALT), &km);
        s.on_key(Key::new(KeyCode::Char('w'), Mods::CTRL), &km);
        type_str(&mut s, "X", &km);
        match s.on_key(key(KeyCode::Enter), &km) {
            SelectResult::Text(text) => assert_eq!(text, "alpha Xgamma"),
            _ => panic!("expected text"),
        }
    }

    #[test]
    fn paste_in_the_filter_becomes_one_line() {
        let km = Keymap::defaults();
        let mut s = Select::new("t", items(&["new york", "newark"]));
        s.on_paste("new\nyork");
        assert_eq!(chosen(s.on_key(key(KeyCode::Enter), &km)), Some(vec![0]));
    }
}
