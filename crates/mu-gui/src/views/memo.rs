//! Bounded memos for what a frame would otherwise compute again: highlighted code, a diff's rows, a parsed prompt.
//! Each is keyed by a hash of its inputs, so an entry is right whatever block asked for it, and it is dropped when
//! the memo is over its budget, least recently used first. A memo lives on the UI thread, with the window.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

/// The most source bytes one memo holds (the weights its entries were made with).
const BUDGET: usize = 2 * 1024 * 1024;

pub struct Memo<V> {
    entries: RefCell<HashMap<u64, Entry<V>>>,
    clock: Cell<u64>,
    held: Cell<usize>,
    made: Cell<usize>,
}

struct Entry<V> {
    value: Rc<V>,
    weight: usize,
    used: u64,
}

impl<V> Default for Memo<V> {
    fn default() -> Self {
        Self { entries: RefCell::default(), clock: Cell::new(0), held: Cell::new(0), made: Cell::new(0) }
    }
}

impl<V> Memo<V> {
    /// The value for `key`, made by `make` the first time. `weight` is what it costs to hold (its source's bytes).
    pub fn get(&self, key: u64, weight: usize, make: impl FnOnce() -> V) -> Rc<V> {
        let now = self.clock.get() + 1;
        self.clock.set(now);
        if let Some(e) = self.entries.borrow_mut().get_mut(&key) {
            e.used = now;
            return e.value.clone();
        }
        let value = Rc::new(make());
        self.made.set(self.made.get() + 1);
        let mut entries = self.entries.borrow_mut();
        self.held.set(self.held.get() + weight);
        entries.insert(key, Entry { value: value.clone(), weight, used: now });
        // Over budget: the least recently used go, but never the one just made.
        while self.held.get() > BUDGET && entries.len() > 1 {
            let Some(oldest) = entries.iter().filter(|(k, _)| **k != key).min_by_key(|(_, e)| e.used).map(|(k, _)| *k)
            else {
                break;
            };
            if let Some(e) = entries.remove(&oldest) {
                self.held.set(self.held.get().saturating_sub(e.weight));
            }
        }
        value
    }

    /// How many values were made, as opposed to found: a test's way to see that a frame did not compute again.
    #[cfg(test)]
    pub fn made(&self) -> usize {
        self.made.get()
    }
}

/// A key from the parts a value is made of.
pub fn key(parts: &[&dyn HashDyn]) -> u64 {
    let mut h = DefaultHasher::new();
    for p in parts {
        p.hash_dyn(&mut h);
    }
    h.finish()
}

/// `Hash` for a trait object, so `key` takes a mix of strings, numbers and flags.
pub trait HashDyn {
    fn hash_dyn(&self, h: &mut DefaultHasher);
}

impl<T: Hash + ?Sized> HashDyn for T {
    fn hash_dyn(&self, h: &mut DefaultHasher) {
        self.hash(h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_is_made_once_and_the_least_recently_used_go_over_budget() {
        let memo: Memo<String> = Memo::default();
        let a = memo.get(1, 10, || "a".into());
        assert_eq!(memo.get(1, 10, || unreachable!("found")), a);
        assert_eq!(memo.made(), 1);
        memo.get(2, BUDGET, || "b".into());
        memo.get(3, 10, || "c".into());
        assert_eq!(memo.made(), 3);
        memo.get(1, 10, || "a again".into());
        assert_eq!(memo.made(), 4, "the oldest was let go for the budget");
        assert_eq!(key(&[&"x", &1u32]), key(&[&"x", &1u32]));
        assert_ne!(key(&[&"x", &1u32]), key(&[&"x", &2u32]));
    }
}
