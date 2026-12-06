//! A secret the user types or the app holds. Nothing here lets the text reach an element: the only renderers draw
//! bullets, and the text leaves by `expose_for_send` alone, which `gates/` allows in a listed set of functions.

use zeroize::Zeroizing;

/// One bullet per character: the only way a secret is drawn.
pub fn bullets(chars: usize) -> String {
    "•".repeat(chars)
}

/// Text that is zeroized when dropped and never printed. No `Display`, `Deref` or `as_str`.
#[derive(Clone, Default, PartialEq)]
pub struct Secret(Zeroizing<String>);

impl Secret {
    pub fn new(text: &str) -> Self {
        Self(Zeroizing::new(text.to_string()))
    }

    pub fn push_str(&mut self, text: &str) {
        self.0.push_str(text);
    }

    pub fn pop(&mut self) {
        self.0.pop();
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// Deletes the last word with its trailing space.
    pub fn delete_word(&mut self) {
        let kept = self.0.trim_end().len();
        let cut =
            self.0[..kept].char_indices().rev().find(|(_, c)| c.is_whitespace()).map_or(0, |(i, c)| i + c.len_utf8());
        self.0.truncate(cut);
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.chars().count()
    }

    /// What a field draws for it.
    pub fn bullets(&self) -> String {
        bullets(self.len())
    }

    /// The text, for the one function that hands it to the agent or the host.
    pub fn expose_for_send(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(…)")
    }
}

/// A line the user types: plain, or hidden (a secret). Whether it is hidden is fixed when it is made, so a hidden
/// line cannot be drawn as typed.
#[derive(Clone, Default, PartialEq)]
pub struct Entry {
    text: Secret,
    hidden: bool,
}

impl Entry {
    pub fn plain(text: &str) -> Self {
        Self { text: Secret::new(text), hidden: false }
    }

    #[cfg(any(test, feature = "shots"))]
    pub fn hidden(text: &str) -> Self {
        Self { text: Secret::new(text), hidden: true }
    }

    /// An empty line, hidden or not.
    pub fn blank(hidden: bool) -> Self {
        Self { text: Secret::default(), hidden }
    }

    /// The same text, hidden.
    pub fn hide(&self) -> Self {
        Self { text: self.text.clone(), hidden: true }
    }

    pub fn is_hidden(&self) -> bool {
        self.hidden
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn push_str(&mut self, text: &str) {
        self.text.push_str(text);
    }

    pub fn pop(&mut self) {
        self.text.pop();
    }

    pub fn clear(&mut self) {
        self.text.clear();
    }

    pub fn delete_word(&mut self) {
        self.text.delete_word();
    }

    /// Replaces the text; the line stays as hidden as it was.
    pub fn set(&mut self, text: &str) {
        self.text = Secret::new(text);
    }

    /// What a field draws: the text as typed, or its bullets.
    pub fn shown(&self) -> String {
        if self.hidden { self.text.bullets() } else { self.text.0.to_string() }
    }

    /// The text of a plain line; `None` for a hidden one.
    pub fn plain_text(&self) -> Option<&str> {
        (!self.hidden).then(|| self.text.expose_for_send())
    }

    /// The text, for the one function that hands it to the flow.
    pub fn expose_for_send(&self) -> &str {
        self.text.expose_for_send()
    }
}

impl std::fmt::Debug for Entry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.plain_text() {
            Some(text) => write!(f, "Entry({text:?})"),
            None => f.write_str("Entry(•••)"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_draws_bullets_and_prints_nothing() {
        let s = Secret::new("sk-live-0123");
        assert_eq!(s.bullets(), "••••••••••••");
        assert!(!format!("{s:?}").contains("0123"));
    }

    #[test]
    fn a_hidden_entry_never_shows_its_text_and_stays_hidden() {
        let mut e = Entry::hidden("tok-abc");
        e.push_str("def");
        assert_eq!(e.shown(), "••••••••••");
        assert_eq!(e.plain_text(), None);
        assert!(!format!("{e:?}").contains("abc"));
        e.set("x");
        assert!(e.is_hidden());
        assert_eq!(e.shown(), "•");
        let p = Entry::plain("one two");
        assert_eq!(p.shown(), "one two");
        assert_eq!(p.plain_text(), Some("one two"));
    }

    #[test]
    fn a_word_is_deleted_with_its_space() {
        let mut e = Entry::plain("one two ");
        e.delete_word();
        assert_eq!(e.expose_for_send(), "one ");
        e.delete_word();
        assert!(e.is_empty());
    }
}
