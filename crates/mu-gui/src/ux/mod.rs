//! The types that keep a usability defect from compiling: a message that carries its tone (`Note`), a refused action
//! that says why (`Refusal`), a destructive step that cannot run without the user's yes (`Confirmed`), and the one way
//! to make an element clickable (`press`). `copy` holds the wording and formats every surface shares. `gates/` scans
//! the rest of the crate for what the types cannot express.

pub mod buttons;
pub mod copy;
pub mod gone;
pub mod press;
pub mod secret;

pub use copy::Sentence;

use crate::theme::{Theme, metrics};
use crate::views::meta;
use crate::zoom::pt;
use gpui::{App, Context, Div, Hsla, ParentElement, PromptButton, PromptLevel, Styled, Task, Window};
use std::fmt;
use std::future::Future;

/// A side effect whose failure changes nothing the user relies on (a cache or history write, removing a leftover
/// file, killing a process that may have exited). Not for results the user asked for: those are shown.
pub fn best_effort<T, E>(done: Result<T, E>) {
    drop(done);
}

/// How a message reads: information, or something that did not work.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Severity {
    #[default]
    Info,
    Error,
}

/// A line shown to the user, with its tone. A failure built with `Note::error` cannot be drawn as information. Text
/// from a shared crate goes in as a `Sentence`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub severity: Severity,
    pub text: String,
}

impl Note {
    pub fn info(text: impl Into<String>) -> Self {
        Self { severity: Severity::Info, text: text.into() }
    }

    pub fn error(text: impl Into<String>) -> Self {
        Self { severity: Severity::Error, text: text.into() }
    }

    pub fn is_error(&self) -> bool {
        self.severity == Severity::Error
    }

    /// The text colour for the tone.
    pub fn color(&self, t: &Theme) -> Hsla {
        match self.severity {
            Severity::Info => t.secondary,
            Severity::Error => t.err,
        }
    }
}

/// The note line: the note's text in its tone, inset like a form row.
pub fn note_line(t: &Theme, note: &Note) -> Div {
    meta(t).px(pt(metrics::PAD)).text_color(note.color(t)).child(note.text.clone())
}

/// Why an action did nothing. A handler whose precondition fails returns this (`Outcome`) instead of returning
/// quietly; the caller shows it where the action's result would have been (a note line, the status bar).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal(Note);

impl Refusal {
    /// A precondition the user can meet: "No agent is selected."
    pub fn new(reason: impl Into<String>) -> Self {
        Self(Note::info(reason))
    }

    /// An attempt that failed: shown as an error.
    pub fn failed(reason: impl Into<String>) -> Self {
        Self(Note::error(reason))
    }

    pub fn reason(&self) -> &str {
        &self.0.text
    }

    pub fn note(self) -> Note {
        self.0
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.reason())
    }
}

impl From<Refusal> for Note {
    fn from(r: Refusal) -> Self {
        r.0
    }
}

/// What an action that may be refused returns.
pub type Outcome<T = ()> = Result<T, Refusal>;

/// The user's yes to a destructive step. Only `confirm` and `ask` make one (the field is private), so a function that
/// takes `Confirmed` cannot be reached without the native alert.
#[derive(Debug)]
pub struct Confirmed(());

#[cfg(test)]
impl Confirmed {
    /// A yes for tests, which have no window to ask.
    pub fn yes() -> Self {
        Self(())
    }
}

/// A native alert: a title, a detail, the confirming button (the default) and the button that backs out.
pub struct Alert {
    title: String,
    detail: String,
    ok: String,
    cancel: String,
}

impl Alert {
    pub fn new(title: impl Into<String>, detail: impl Into<String>, ok: impl Into<String>) -> Self {
        Self { title: title.into(), detail: detail.into(), ok: ok.into(), cancel: "Cancel".into() }
    }

    /// The backing-out button's label, when "Cancel" would be unclear.
    pub fn cancel(mut self, label: impl Into<String>) -> Self {
        self.cancel = label.into();
        self
    }

    fn prompt(self, window: &mut Window, cx: &mut App) -> impl Future<Output = bool> + use<> {
        let buttons = [PromptButton::ok(self.ok), PromptButton::cancel(self.cancel)];
        let answer = window.prompt(PromptLevel::Warning, &self.title, Some(&self.detail), &buttons, cx);
        async move { matches!(answer.await, Ok(0)) }
    }
}

/// Asks, and resolves to `Some(Confirmed)` when the user chose the confirming button, `None` otherwise (Cancel, or the
/// window closing).
pub fn ask(window: &mut Window, cx: &mut App, alert: Alert) -> Task<Option<Confirmed>> {
    let answer = alert.prompt(window, cx);
    cx.spawn(async move |_| answer.await.then_some(Confirmed(())))
}

/// Asks, and runs `then` with the token on the view `V` when the user confirms.
pub fn confirm<V: 'static>(
    window: &mut Window,
    cx: &mut Context<V>,
    alert: Alert,
    then: impl FnOnce(&mut V, Confirmed, &mut Window, &mut Context<V>) + 'static,
) {
    let answer = alert.prompt(window, cx);
    cx.spawn_in(window, async move |this, cx| {
        if answer.await {
            gone::update_in(&this, cx, |this, window, cx| then(this, Confirmed(()), window, cx));
        }
    })
    .detach();
}
