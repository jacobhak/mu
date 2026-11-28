//! A typed credential: zeroized when dropped, and never printed by `Debug`.

use zeroize::Zeroizing;

#[derive(Default)]
pub struct Secret(Zeroizing<String>);

impl Secret {
    pub fn new(text: String) -> Self {
        Self(Zeroizing::new(text))
    }

    /// The text, for the one place that sends or checks it.
    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(…)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_never_shows_the_text() {
        let s = Secret::new("sk-live-0123456789".into());
        assert_eq!(s.expose(), "sk-live-0123456789");
        assert!(!format!("{s:?} {:?}", Some(&s)).contains("0123"));
    }
}
