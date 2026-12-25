//! A `Select` whose rows each carry a value, so a choice comes back as the value and not as an
//! index into a list that has to be kept in step with the rows.

use crossterm::event::KeyEvent;

use crate::keymap::Keymap;
use crate::widgets::select::{Item, Select, SelectResult, SelectView};

/// Something that has a `Select` to draw and type into.
pub trait HasSelect {
    fn sel(&self) -> &Select;
    fn sel_mut(&mut self) -> &mut Select;
}

impl HasSelect for Select {
    fn sel(&self) -> &Select {
        self
    }

    fn sel_mut(&mut self) -> &mut Select {
        self
    }
}

impl<T> HasSelect for Picker<T> {
    fn sel(&self) -> &Select {
        &self.sel
    }

    fn sel_mut(&mut self) -> &mut Select {
        &mut self.sel
    }
}

pub struct Picker<T> {
    pub sel: Select,
    values: Vec<T>,
}

/// What a key did to a picker.
#[derive(Debug, PartialEq)]
pub enum Pick<T> {
    /// Still open.
    Pending,
    /// A row was chosen: its value, or `None` for a row that carries none (a loading placeholder).
    Chosen(Option<T>),
    /// Closed without a choice.
    Dismissed,
}

impl<T> Picker<T> {
    /// The rows with their values; `select` builds the `Select` over the rows' items.
    pub fn from_rows(rows: Vec<(Item, T)>, select: impl FnOnce(Vec<Item>) -> Select) -> Self {
        let (items, values): (Vec<_>, Vec<_>) = rows.into_iter().unzip();
        Picker { sel: select(items), values }
    }

    /// A picker with no values yet, which shows `items` (a loading row) until it is replaced.
    pub fn placeholder(items: Vec<Item>, select: impl FnOnce(Vec<Item>) -> Select) -> Self {
        Picker { sel: select(items), values: Vec::new() }
    }

    /// Whether this is a placeholder, or an empty list.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    #[cfg(test)]
    pub fn values(&self) -> &[T] {
        &self.values
    }

    /// The item of the row whose value `is` picks.
    pub fn item_mut(&mut self, is: impl Fn(&T) -> bool) -> Option<&mut Item> {
        let i = self.values.iter().position(is)?;
        self.sel.items.get_mut(i)
    }

    /// The value of the highlighted row.
    pub fn highlighted(&self) -> Option<&T> {
        self.sel.highlighted().and_then(|i| self.values.get(i))
    }
}

impl<T: Clone> Picker<T> {
    pub fn on_key(&mut self, k: KeyEvent, km: &Keymap) -> Pick<T> {
        match self.sel.on_term_key(k, km) {
            SelectResult::Pending => Pick::Pending,
            SelectResult::Chosen(rows) => Pick::Chosen(rows.first().and_then(|&i| self.values.get(i)).cloned()),
            _ => Pick::Dismissed,
        }
    }
}
