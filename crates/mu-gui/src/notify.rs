//! OS notifications (gui.md, Notifications): one per `[notify]` event the user is not looking at, titled with the
//! session, subtitled with its host, and saying what happened. A click sends the session back to the shell, which
//! focuses it. The OS sits behind `Poster`, so the rules and the wording are tested without it.

use crate::shell::SessionKey;
use mu_base::config::{MuNotify, NotifyKind};
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

/// What happened: the kind, the session's title and host, and the kind's detail (a request's text, a turn's run time,
/// a failure's first line, a job's name). The detail is empty when there is none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub kind: NotifyKind,
    pub title: String,
    pub host: String,
    pub detail: String,
}

/// The notification as it is described: the title, the subtitle (the host) and the body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification {
    pub title: String,
    pub subtitle: String,
    pub body: String,
}

/// What the window knows when an event happens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seen {
    /// The app has the focus.
    pub focused: bool,
    /// The session is shown in a tile or in the floating panel.
    pub visible: bool,
    /// The session's view is catching up on what it missed: nothing notifies.
    pub catching_up: bool,
}

/// The mark on a session's row or tab. A request waiting on the user is `Waiting`; an event the window did not show
/// is `Unread`. Only the tests read it: no unread mark is drawn.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Badge {
    None,
    Unread,
    Waiting,
}

/// Whether an event posts an OS notification: its switch is on, the view is not catching up, and the user is not
/// looking at the session (the app is not focused, or the session is not visible).
pub fn wanted(switches: &MuNotify, kind: NotifyKind, seen: Seen) -> bool {
    switches.wants(kind) && !seen.catching_up && !(seen.focused && seen.visible)
}

/// The notification for `event`.
pub fn describe(event: &Event) -> Notification {
    let detail = event.detail.as_str();
    let body = match event.kind {
        NotifyKind::Request if detail.is_empty() => "Waiting for you".into(),
        NotifyKind::Request => detail.into(),
        NotifyKind::TurnEnd if detail.is_empty() => "Finished".into(),
        NotifyKind::TurnEnd => format!("Finished in {detail}"),
        NotifyKind::TurnFailed if detail.is_empty() => "Failed".into(),
        NotifyKind::TurnFailed => format!("Failed: {detail}"),
        NotifyKind::JobDone if detail.is_empty() => "A background job finished".into(),
        NotifyKind::JobDone => format!("Job {detail} finished"),
        NotifyKind::Locked => "State locked: unlock to continue".into(),
    };
    let title = if event.title.is_empty() { "mu" } else { event.title.as_str() };
    Notification { title: title.into(), subtitle: event.host.clone(), body }
}

/// A run time as the notification shows it: `38s`, `4m 12s`, `1h 2m`.
pub fn elapsed(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..=59 => format!("{s}s"),
        60..=3599 => format!("{}m {}s", s / 60, s % 60),
        _ => format!("{}h {}m", s / 3600, s % 3600 / 60),
    }
}

/// The mark for a session: `Waiting` while a request waits on the user, else `Unread` when it has an event the window
/// did not show.
#[cfg(test)]
pub fn badge(needs_you: bool, unread: bool) -> Badge {
    match (needs_you, unread) {
        (true, _) => Badge::Waiting,
        (false, true) => Badge::Unread,
        (false, false) => Badge::None,
    }
}

/// Shows a notification. `on_click` runs when the user clicks it; `post` returns at once.
pub trait Poster {
    fn post(&self, n: &Notification, on_click: Box<dyn FnOnce() + Send>);
}

/// The OS's notification centre: `notify-rust` (D-Bus on Linux, NSUserNotificationCenter on macOS). Each one waits for
/// its click on a thread of its own.
pub struct Os;

impl Poster for Os {
    fn post(&self, n: &Notification, on_click: Box<dyn FnOnce() + Send>) {
        let n = n.clone();
        std::thread::spawn(move || {
            #[cfg(target_os = "macos")]
            deliver_as_app();
            let mut shown = notify_rust::Notification::new();
            shown.appname("mu").summary(&n.title).subtitle(&n.subtitle);
            // Linux has no subtitle: the host leads the body. The "default" action is the click.
            #[cfg(target_os = "macos")]
            shown.body(&n.body);
            #[cfg(not(target_os = "macos"))]
            shown.body(&format!("{}\n{}", n.subtitle, n.body)).action("default", "Open");
            match shown.show() {
                // macOS delivers the notification inside `wait_for_action`, which returns on the click or the close.
                Ok(handle) => handle.wait_for_action(|action| {
                    if action == "default" {
                        on_click();
                    }
                }),
                Err(e) => eprintln!("mu-gui: cannot show a notification: {e}"),
            }
        });
    }
}

/// The app a macOS notification is delivered as, set once. Left to the library it looks the placeholder name
/// "use_default" up with AppleScript, which opens a "Choose Application" dialog on the first notification. The
/// bundle's own id when run from `mu.app`, else Finder, which is the library's own fallback.
#[cfg(target_os = "macos")]
fn deliver_as_app() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let bundled = std::env::current_exe().is_ok_and(|e| e.components().any(|c| c.as_os_str() == "mu.app"));
        let id = if bundled { "dev.mu.app" } else { "com.apple.Finder" };
        if let Err(e) = notify_rust::set_application(id) {
            eprintln!("mu-gui: cannot deliver notifications as {id}: {e}");
        }
    });
}

/// A poster that shows nothing: the scenes and the tests that build a shell without the OS.
pub struct Quiet;

impl Poster for Quiet {
    fn post(&self, _: &Notification, _: Box<dyn FnOnce() + Send>) {}
}

/// Posts the events the rules allow. A click sends the session to `clicks`; the shell reads them.
pub struct Notifier {
    switches: MuNotify,
    poster: Box<dyn Poster>,
    clicks: UnboundedSender<SessionKey>,
}

impl Notifier {
    pub fn new(switches: MuNotify, poster: Box<dyn Poster>, clicks: UnboundedSender<SessionKey>) -> Self {
        Self { switches, poster, clicks }
    }

    /// A notifier that posts nothing and whose clicks go nowhere.
    pub fn quiet() -> Self {
        let (clicks, _) = unbounded_channel();
        Self::new(MuNotify::default(), Box::new(Quiet), clicks)
    }

    /// The entry point for every source of notifications (the session's events, and the watchers that follow other
    /// agents). Posts `event` for `session` when `wanted` says so, and returns whether it did.
    pub fn handle(&self, session: SessionKey, event: &Event, seen: Seen) -> bool {
        if !wanted(&self.switches, event.kind, seen) {
            return false;
        }
        let clicks = self.clicks.clone();
        self.poster.post(
            &describe(event),
            Box::new(move || {
                let _ = clicks.send(session);
            }),
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    type Clicks = Box<dyn FnOnce() + Send>;

    /// Records what it was asked to post, and keeps each click so a test can make it.
    #[derive(Default, Clone)]
    struct Fake {
        posted: Arc<Mutex<Vec<Notification>>>,
        clicks: Arc<Mutex<Vec<Clicks>>>,
    }

    impl Poster for Fake {
        fn post(&self, n: &Notification, on_click: Clicks) {
            self.posted.lock().unwrap().push(n.clone());
            self.clicks.lock().unwrap().push(on_click);
        }
    }

    fn event(kind: NotifyKind, detail: &str) -> Event {
        Event { kind, title: "Fix the parser".into(), host: "laptop".into(), detail: detail.into() }
    }

    fn seen(focused: bool, visible: bool, catching_up: bool) -> Seen {
        Seen { focused, visible, catching_up }
    }

    fn body(kind: NotifyKind, detail: &str) -> String {
        describe(&event(kind, detail)).body
    }

    #[test]
    fn the_session_leads_and_the_host_is_the_subtitle() {
        let n = describe(&event(NotifyKind::TurnEnd, "4m 12s"));
        assert_eq!((n.title.as_str(), n.subtitle.as_str()), ("Fix the parser", "laptop"));
        let untitled = describe(&Event { title: String::new(), ..event(NotifyKind::TurnEnd, "") });
        assert_eq!(untitled.title, "mu");
    }

    #[test]
    fn each_kind_says_what_happened() {
        assert_eq!(body(NotifyKind::Request, "Approve bash: rm -rf build"), "Approve bash: rm -rf build");
        assert_eq!(body(NotifyKind::Request, ""), "Waiting for you");
        assert_eq!(body(NotifyKind::TurnEnd, "4m 12s"), "Finished in 4m 12s");
        assert_eq!(body(NotifyKind::TurnEnd, ""), "Finished");
        assert_eq!(body(NotifyKind::TurnFailed, "rate limited"), "Failed: rate limited");
        assert_eq!(body(NotifyKind::TurnFailed, ""), "Failed");
        assert_eq!(body(NotifyKind::JobDone, "lint"), "Job lint finished");
        assert_eq!(body(NotifyKind::JobDone, ""), "A background job finished");
        assert_eq!(body(NotifyKind::Locked, ""), "State locked: unlock to continue");
    }

    #[test]
    fn run_times_read_in_the_largest_two_units() {
        let at = |s| elapsed(Duration::from_secs(s));
        assert_eq!(at(0), "0s");
        assert_eq!(at(59), "59s");
        assert_eq!(at(252), "4m 12s");
        assert_eq!(at(3725), "1h 2m");
    }

    #[test]
    fn the_decision_table() {
        let on = MuNotify::default();
        // (focused, visible, catching up) -> posted for a request and a turn end, which are on by default.
        let cases = [
            ((false, false, false), true),
            ((false, true, false), true),
            ((true, false, false), true),
            ((true, true, false), false),
            ((true, true, true), false),
            ((false, false, true), false),
        ];
        for ((focused, visible, catching_up), want) in cases {
            let s = seen(focused, visible, catching_up);
            assert_eq!(wanted(&on, NotifyKind::Request, s), want, "request, {s:?}");
            assert_eq!(wanted(&on, NotifyKind::TurnEnd, s), want, "turn end, {s:?}");
        }
    }

    #[test]
    fn a_switch_that_is_off_posts_nothing() {
        let away = seen(false, false, false);
        // Off by default: a failed turn, a finished job and a locked agent.
        let defaults = MuNotify::default();
        assert!(!wanted(&defaults, NotifyKind::TurnFailed, away));
        assert!(!wanted(&defaults, NotifyKind::JobDone, away));
        assert!(!wanted(&defaults, NotifyKind::Locked, away));
        let all = MuNotify { turn_failed: true, job_done: true, locked: true, ..defaults };
        assert!(wanted(&all, NotifyKind::TurnFailed, away));
        assert!(wanted(&all, NotifyKind::JobDone, away));
        assert!(wanted(&all, NotifyKind::Locked, away));
    }

    #[test]
    fn a_handled_event_posts_once_and_a_click_sends_its_session() {
        let fake = Fake::default();
        let (tx, mut rx) = unbounded_channel();
        let n = Notifier::new(MuNotify::default(), Box::new(fake.clone()), tx);
        let key = SessionKey(7);
        assert!(n.handle(key, &event(NotifyKind::Request, "Question: which branch?"), seen(false, false, false)));
        assert_eq!(fake.posted.lock().unwrap().len(), 1);
        assert_eq!(fake.posted.lock().unwrap()[0].body, "Question: which branch?");
        assert!(rx.try_recv().is_err(), "nothing is clicked yet");
        let click = fake.clicks.lock().unwrap().pop().unwrap();
        click();
        assert_eq!(rx.try_recv().ok(), Some(key));
    }

    #[test]
    fn a_handled_event_the_rules_refuse_posts_nothing() {
        let fake = Fake::default();
        let (tx, _rx) = unbounded_channel();
        let n = Notifier::new(MuNotify::default(), Box::new(fake.clone()), tx);
        assert!(!n.handle(SessionKey(1), &event(NotifyKind::TurnEnd, ""), seen(true, true, false)));
        assert!(!n.handle(SessionKey(1), &event(NotifyKind::TurnEnd, ""), seen(false, false, true)));
        assert!(!n.handle(SessionKey(1), &event(NotifyKind::TurnFailed, ""), seen(false, false, false)));
        assert!(fake.posted.lock().unwrap().is_empty());
    }

    #[test]
    fn badges_show_a_waiting_request_first() {
        assert_eq!(badge(true, true), Badge::Waiting);
        assert_eq!(badge(true, false), Badge::Waiting);
        assert_eq!(badge(false, true), Badge::Unread);
        assert_eq!(badge(false, false), Badge::None);
    }
}
