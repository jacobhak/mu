//! Presence for push routing: `Command::Presence(true)` while the user is at this terminal, `false`
//! when they leave. A pulse goes out on focus and on an actual interaction (a key press, a paste,
//! the mouse), at most once per `PULSE`; nothing refreshes it passively, so a terminal without focus
//! reporting simply stops pulsing when the user stops typing.

use super::*;

/// The least time between two `true` pulses.
const PULSE: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct Presence {
    /// When the last `true` went out; `None` while absent.
    last: Option<Instant>,
}

impl Presence {
    /// The command to send for an interaction or focus gain at `now`, if one is due.
    fn pulse(&mut self, now: Instant) -> Option<Command> {
        if self.last.is_some_and(|t| now.duration_since(t) < PULSE) {
            return None;
        }
        self.last = Some(now);
        Some(Command::Presence(true))
    }

    /// The command to send when the user leaves, if they were present.
    fn clear(&mut self) -> Option<Command> {
        self.last.take().map(|_| Command::Presence(false))
    }
}

impl App {
    pub(super) fn on_input(&mut self, input: Input) {
        let now = Instant::now();
        let c = match &input {
            Input::Term(Event::FocusLost) => self.presence.clear(),
            Input::Term(Event::FocusGained | Event::Paste(_) | Event::Mouse(_))
            | Input::PasteText(_)
            | Input::PasteImage(_) => self.presence.pulse(now),
            Input::Term(Event::Key(k)) if k.kind != crossterm::event::KeyEventKind::Release => self.presence.pulse(now),
            _ => None,
        };
        if let Some(c) = c {
            self.send(c);
        }
        match input {
            Input::Term(e) => self.on_terminal(e),
            Input::PasteText(s) => self.on_terminal(Event::Paste(s)),
            Input::PasteImage(img) => self.on_ui(UiMsg::ClipboardImage(Ok(Some(img)))),
            Input::Status(s) => self.notice(&s),
            Input::Reply(seq) => term::write_terminal_seq(&seq),
        }
    }

    /// The user is no longer at the terminal (a child program took it, or mu is leaving).
    pub(super) fn clear_presence(&mut self) {
        if let Some(c) = self.presence.clear() {
            self.send(c);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::keys::tests::test_app_with_commands;
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

    fn key(kind: KeyEventKind) -> Event {
        Event::Key(KeyEvent::new_with_kind(KeyCode::Char('a'), KeyModifiers::NONE, kind))
    }

    fn drain(rx: &mut UnboundedReceiver<Command>) -> Vec<bool> {
        let mut out = Vec::new();
        while let Ok(c) = rx.try_recv() {
            if let Command::Presence(p) = c {
                out.push(p);
            }
        }
        out
    }

    fn app() -> (App, UnboundedReceiver<Command>) {
        test_app_with_commands(std::env::temp_dir().join(format!("mu-presence-{}", uuid::Uuid::new_v4())))
    }

    #[test]
    fn pulses_are_throttled_and_blur_clears() {
        let t0 = Instant::now();
        let mut p = Presence::default();
        assert!(matches!(p.pulse(t0), Some(Command::Presence(true))));
        assert!(p.pulse(t0 + Duration::from_millis(900)).is_none());
        assert!(matches!(p.pulse(t0 + PULSE), Some(Command::Presence(true))));
        assert!(matches!(p.clear(), Some(Command::Presence(false))));
        assert!(p.clear().is_none(), "absent stays silent");
        assert!(matches!(p.pulse(t0 + PULSE), Some(Command::Presence(true))), "focus after blur pulses at once");
    }

    #[test]
    fn interaction_pulses_and_blur_clears() {
        let (mut app, mut rx) = app();
        app.on_input(Input::Term(key(KeyEventKind::Press)));
        assert_eq!(drain(&mut rx), [true]);
        app.on_input(Input::Term(Event::FocusLost));
        assert_eq!(drain(&mut rx), [false]);
        app.on_input(Input::Term(Event::FocusLost));
        assert!(drain(&mut rx).is_empty());
        app.on_input(Input::Term(Event::FocusGained));
        assert_eq!(drain(&mut rx), [true]);
    }

    #[test]
    fn releases_and_resizes_are_not_interaction() {
        let (mut app, mut rx) = app();
        app.on_input(Input::Term(key(KeyEventKind::Release)));
        app.on_input(Input::Term(Event::Resize(80, 24)));
        assert!(drain(&mut rx).is_empty());
    }

    #[test]
    fn leaving_clears_presence() {
        let (mut app, mut rx) = app();
        app.on_input(Input::PasteText("x".into()));
        assert_eq!(drain(&mut rx), [true]);
        app.clear_presence();
        assert_eq!(drain(&mut rx), [false]);
        app.clear_presence();
        assert!(drain(&mut rx).is_empty());
    }
}
