//! A key sequence: one chord, or several pressed one after the other (`ctrl+x o`, the leader key
//! then `o`). A bind's default or a `[keys]` entry is a sequence; most are one chord long.

use super::Chord;
use crate::keys::Key;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Seq(Vec<Chord>);

impl Seq {
    /// Chords separated by spaces, each in the chord syntax: `ctrl+x`, `ctrl+x t 2`, `ctrl+x shift+left`.
    pub fn parse(s: &str) -> Result<Seq, String> {
        let chords: Result<Vec<Chord>, String> = s.split_whitespace().map(Chord::parse).collect();
        let chords = chords?;
        if chords.is_empty() {
            return Err(format!("`{s}` names no key"));
        }
        Ok(Seq(chords))
    }

    pub fn of(c: Chord) -> Seq {
        Seq(vec![c])
    }

    pub fn chords(&self) -> &[Chord] {
        &self.0
    }

    /// The chord, when the sequence is one.
    pub fn single(&self) -> Option<Chord> {
        match self.0.as_slice() {
            [c] => Some(*c),
            _ => None,
        }
    }

    /// Whether `other` is this sequence or its beginning: pressing `other` could be the start of it.
    pub fn starts_with(&self, other: &Seq) -> bool {
        self.0.starts_with(&other.0)
    }

    /// The keys `k` as chords, as a sequence.
    pub fn of_keys(keys: &[Key]) -> Seq {
        Seq(keys.iter().map(Chord::of_key).collect())
    }

    /// As shown in a hint: `Ctrl+X O`, `Cmd+P`.
    pub fn label(&self) -> String {
        self.0.iter().map(Chord::label).collect::<Vec<_>>().join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sequence_is_chords_in_order() {
        let s = Seq::parse("ctrl+x t 2").unwrap();
        assert_eq!(s.chords().len(), 3);
        assert_eq!(s.label(), "Ctrl+X t 2");
        assert_eq!(s.single(), None);
        assert_eq!(Seq::parse("ctrl+t").unwrap().single(), Some(Chord::parse("ctrl+t").unwrap()));
        assert_eq!(Seq::parse("  alt+x ").unwrap(), Seq::of(Chord::parse("alt+x").unwrap()));
    }

    #[test]
    fn a_sequence_begins_with_its_prefixes() {
        let long = Seq::parse("ctrl+x t o").unwrap();
        assert!(long.starts_with(&Seq::parse("ctrl+x").unwrap()));
        assert!(long.starts_with(&Seq::parse("ctrl+x t").unwrap()));
        assert!(long.starts_with(&long));
        assert!(!long.starts_with(&Seq::parse("ctrl+x o").unwrap()));
        assert!(!Seq::parse("ctrl+x").unwrap().starts_with(&long));
    }

    #[test]
    fn nothing_and_bad_chords_are_refused() {
        for bad in ["", "   ", "ctrl+x bogus", "ctrl+x ab"] {
            assert!(Seq::parse(bad).is_err(), "{bad:?}");
        }
    }
}
