//! The composer's text engine: the seam. This is the only file that knows which widget edits the prompt. It is
//! gpui-component's `Textarea` on `TextareaState`. The fallback is our own multi-line field over GPUI's `EntityInputHandler`: to replace the engine, change this file and
//! keep `Input`'s methods and `TextField`'s `Field` impl; the composer does not change.

use crate::theme::Theme;
use gpui::{App, AppContext, ClipboardItem, Context, Div, Entity, EntityInputHandler, Focusable, Styled, Window};
use gpui_component::input::{InlineToken, InlineTokenContext, InputContent, Textarea, TextareaState};
use mu_front::composer::{Cursor, Field};
use mu_front::editor::{Edit, Editor};
use mu_front::keymap::Keymap;
use mu_front::keys::Key;

/// The rows the field grows to before it scrolls, outside the grown composer.
const MAX_ROWS: usize = 10;

/// The engine's entity, and the kill buffer that Ctrl-Y yanks (the engine has none of its own).
pub struct Input {
    state: Entity<TextareaState>,
    kill: String,
}

impl Input {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        let state = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, MAX_ROWS));
        Self { state, kill: String::new() }
    }

    pub fn state(&self) -> &Entity<TextareaState> {
        &self.state
    }

    pub fn text(&self, cx: &App) -> String {
        self.state.read(cx).value().to_string()
    }

    pub fn set_text(&self, text: &str, window: &mut Window, cx: &mut App) {
        self.state.update(cx, |s, cx| s.set_value(text.to_string(), window, cx));
    }

    /// The engine has the keys (its tile is focused and it is not receded).
    pub fn focused(&self, window: &Window, cx: &App) -> bool {
        self.state.read(cx).focus_handle(cx).is_focused(window)
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.state.read(cx).focus_handle(cx).focus(window, cx);
    }

    pub fn focus_handle(&self, cx: &App) -> gpui::FocusHandle {
        self.state.read(cx).focus_handle(cx)
    }

    /// An input method is composing: its keys belong to the method, not the composer.
    pub fn composing(&self, window: &mut Window, cx: &mut App) -> bool {
        self.state.update(cx, |s, cx| s.marked_text_range(window, cx).is_some())
    }

    /// Runs `f` on the engine as a `Field`, which is how `Composer` edits the text.
    pub fn with_field<R>(
        &mut self,
        window: &mut Window,
        cx: &mut App,
        f: impl FnOnce(&mut TextField<'_, '_>) -> R,
    ) -> R {
        let state = self.state.clone();
        let kill = &mut self.kill;
        state.update(cx, |state, cx| f(&mut TextField { state, window, cx, kill, unhandled: false }))
    }

    pub fn set_placeholder(&self, text: &str, window: &mut Window, cx: &mut App) {
        self.state.update(cx, |s, cx| s.set_placeholder(text.to_string(), window, cx));
    }

    /// Gives the paste tokens (the characters `label_of` names) their labels, as inline tokens; the text is
    /// unchanged and the cursor stays where it was.
    pub fn relabel(&self, label_of: impl Fn(char) -> Option<String>, window: &mut Window, cx: &mut App) {
        self.state.update(cx, |state, cx| {
            let text = state.value().to_string();
            let cursor = state.cursor();
            let mut content = InputContent::new(text.clone());
            for (at, c) in text.char_indices() {
                let Some(label) = label_of(c) else { continue };
                let token = InlineToken::new(c.to_string(), c.to_string()).with_label(label);
                match content.with_token(at..at + c.len_utf8(), token) {
                    Ok(next) => content = next,
                    // gate: allow(swallowed-error) the paste stays as its plain characters, unlabelled: the text is the same
                    Err(_) => return,
                }
            }
            state.set_value(content, window, cx);
            state.set_selected_range(cursor..cursor, cx);
        });
    }

    /// The field as an element. `chip` draws an inline token from its label; `on_paste` gets the clipboard
    /// first and returns whether it took the paste. `fill`: the field takes the height its parent gives it and
    /// scrolls inside it, as the grown composer does; otherwise it grows with its text.
    pub fn element(
        &self,
        fill: bool,
        chip: impl Fn(&str) -> Div + 'static,
        on_paste: impl Fn(&ClipboardItem, &mut Window, &mut App) -> bool + 'static,
    ) -> Textarea {
        let field = Textarea::new(&self.state)
            .appearance(false)
            .bordered(false)
            .token(move |ctx: &InlineTokenContext, _: &mut Window, _: &mut App| chip(ctx.token().label().as_ref()))
            .on_paste(on_paste);
        if fill { field.h_full() } else { field }
    }
}

/// The engine's colours, from our palette: gpui-component resolves the colours a text field leaves unset from its
/// global theme, so the palette is written there. The field's background is the card's, so it does not show.
pub fn sync_theme(t: &Theme, cx: &mut App) {
    if !cx.has_global::<gpui_component::Theme>() {
        cx.set_global(gpui_component::Theme::default());
    }
    // Only a change is written: an edit refreshes every window, and a view that calls this while it is drawn
    // would then draw again forever.
    let c = &gpui_component::Theme::global(cx).colors;
    let same = c.foreground == t.text
        && c.muted_foreground == t.tertiary
        && c.background == t.raised
        && c.accent == t.text_selection
        && c.caret == t.accent;
    if same {
        return;
    }
    gpui_component::Theme::update(cx, |theme| {
        let c = &mut theme.colors;
        c.foreground = t.text;
        c.muted_foreground = t.tertiary;
        c.background = t.raised;
        c.accent = t.text_selection;
        // The caret is the accent, as every caret the sketch draws; left unset it is the theme's primary, which
        // is dark on the dark palettes.
        c.caret = t.accent;
    });
}

/// The engine's text as a `Field`, for one edit. `Composer` calls it; it holds no state of its own.
pub struct TextField<'a, 'b> {
    state: &'a mut TextareaState,
    window: &'a mut Window,
    cx: &'a mut Context<'b, TextareaState>,
    kill: &'a mut String,
    /// The last `key` was not an editing key of the engine: the caller may let the engine take it.
    pub unhandled: bool,
}

impl TextField<'_, '_> {
    /// The caret is at the very start of the text with nothing selected.
    pub fn at_start(&self) -> bool {
        self.state.selected_range().is_empty() && self.state.cursor() == 0
    }
}

impl Field for TextField<'_, '_> {
    fn text(&self) -> String {
        self.state.value().to_string()
    }

    fn cursor(&self) -> Cursor {
        cursor_of(&self.text(), self.state.cursor())
    }

    fn set(&mut self, text: &str) {
        self.state.set_value(InputContent::new(text.to_string()), self.window, self.cx);
        let end = text.len();
        self.state.set_selected_range(end..end, self.cx);
    }

    fn set_cursor(&mut self, row: usize, col: usize) {
        let off = offset_of(&self.text(), row, col);
        self.state.set_selected_range(off..off, self.cx);
    }

    fn insert(&mut self, s: &str) {
        self.state.insert(s.to_string(), self.window, self.cx);
    }

    fn newline(&mut self) {
        self.insert("\n");
    }

    /// The engine is not asked to mask: several lines of masked text break its layout (gpui-component 0.11 keeps
    /// the display map of the raw text). The composer draws a secret itself and takes no keys while it is masked.
    fn mask(&mut self, _on: bool) {}

    fn kill(&self) -> String {
        self.kill.clone()
    }

    fn set_kill(&mut self, text: &str) {
        *self.kill = text.to_string();
    }

    /// The editing keys are the TUI's: `Editor` does them on a copy of the text, and the result is written back.
    /// When a text selection is active, Backspace/Delete are left to GPUI's native engine so the whole selection is
    /// removed cleanly without wiping undo history.
    fn key(&mut self, key: &Key, multiline: bool, km: &Keymap) -> Edit {
        if !self.state.selected_range().is_empty()
            && (crate::keys::is(key, crate::keys::Prim::Backspace) || crate::keys::is(key, crate::keys::Prim::Delete))
        {
            self.unhandled = true;
            return Edit::Unhandled;
        }
        let text = self.text();
        let at = self.cursor();
        let mut e = Editor::from_text(&text);
        (e.row, e.col) = (at.row, at.col);
        e.set_kill(self.kill.as_str());
        let edit = e.key(key, multiline, km);
        match edit {
            Edit::Changed => {
                self.set(&e.text());
                self.set_cursor(e.row, e.col);
                *self.kill = e.kill().to_string();
            }
            Edit::Moved => self.set_cursor(e.row, e.col),
            Edit::Unhandled => self.unhandled = true,
        }
        edit
    }
}

/// Where the cursor is in `text`, at byte `off`.
fn cursor_of(text: &str, off: usize) -> Cursor {
    let before = &text[..off];
    let row = before.matches('\n').count();
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    let line = text[line_start..].split('\n').next().unwrap_or("");
    Cursor {
        row,
        col: before[line_start..].chars().count(),
        rows: text.split('\n').count(),
        row_len: line.chars().count(),
        row_ends_space: line.ends_with(' '),
        blank: text.trim().is_empty(),
    }
}

/// The byte offset of char `col` on line `row` of `text` (the end of the text when past it).
fn offset_of(text: &str, row: usize, col: usize) -> usize {
    let mut at = 0;
    for (i, line) in text.split('\n').enumerate() {
        if i == row {
            return at + line.char_indices().nth(col).map_or(line.len(), |(b, _)| b);
        }
        at += line.len() + 1;
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_counts_rows_and_chars_not_bytes() {
        let text = "héllo\nwörld";
        let off = offset_of(text, 1, 2);
        assert_eq!(&text[off..off + 1], "r");
        let c = cursor_of(text, off);
        assert_eq!((c.row, c.col, c.rows, c.row_len), (1, 2, 2, 5));
        assert!(!c.blank && !c.row_ends_space);
    }

    #[test]
    fn an_offset_past_the_line_is_its_end() {
        assert_eq!(offset_of("ab\ncd", 0, 9), 2);
        assert_eq!(offset_of("ab\ncd", 9, 0), 5);
        assert!(cursor_of("  \n ", 0).blank);
    }
}
