//! The custom endpoint panel: the panel's screens are a list (the form's
//! rows, the auth choice, the listing, limits, costs) or one field's text, which the flow's `View` says. The key step
//! is masked. Forms are grouped in the sketch; the flow sends rows, so they draw as list rows here.
use super::{Buttons, Common, Control, Field, Form, FormRow, Group, List, Panel, Row};
#[cfg(feature = "shots")]
use super::{Status, Tone};
use crate::ux::secret::Entry;

/// The endpoint's fields as the sketch's grouped form: a row each (label, value, chevron), then Cancel and Save.
pub fn form(title: &str, context: &str, fields: Vec<(String, String)>, selected: usize, host: Option<String>) -> Panel {
    let rows = fields
        .into_iter()
        .map(|(label, text)| FormRow { label, control: Control::Value { text, chevron: true } })
        .collect();
    Panel::Form(Form {
        common: Common { title: title.into(), host, status: None, notes: context.lines().map(String::from).collect() },
        groups: vec![Group { title: None, rows }],
        selected,
        buttons: Buttons { leading: vec!["Cancel"], primary: Some("Save"), ..Buttons::default() },
    })
}

/// One screen of the panel as a list: its rows, and whether Esc goes back a screen (its hint names the keys).
pub fn list(title: &str, context: &str, rows: Vec<Row>, selected: usize, back: bool, host: Option<String>) -> Panel {
    let mut notes = Vec::new();
    if !context.is_empty() {
        notes.push(context.into());
    }
    Panel::List(List {
        common: Common { title: title.into(), host, status: None, notes },
        rows,
        selected,
        blocks: Vec::new(),
        filter: String::new(),
        hints: vec![("↩", "Choose"), ("Esc", if back { "Back" } else { "Cancel" })],
    })
}

/// One field's text, or the key (a hidden `typed`), with Cancel and Done. Esc goes back and writes nothing.
pub fn text(title: &str, label: &str, typed: &Entry, host: Option<String>) -> Panel {
    Panel::Field(Field {
        common: Common {
            title: title.into(),
            host,
            status: None,
            notes: vec!["Nothing is written until Save.".into()],
        },
        label: label.into(),
        value: typed.clone(),
        placeholder: String::new(),
        buttons: Buttons { leading: vec!["Cancel"], primary: Some("Done"), ..Buttons::default() },
    })
}

/// A listing that failed: the form stays as it was, and says so above the rows.
#[cfg(feature = "shots")]
pub fn listing_failed(title: &str, url: &str, rows: Vec<Row>, host: Option<String>) -> Panel {
    Panel::List(List {
        common: Common {
            title: title.into(),
            host,
            status: Some(Status { tone: Tone::Warn, line: format!("No answer from {url}.").into() }),
            notes: Vec::new(),
        },
        rows,
        selected: 0,
        blocks: Vec::new(),
        filter: String::new(),
        hints: vec![("↩", "Choose"), ("Esc", "Back")],
    })
}
