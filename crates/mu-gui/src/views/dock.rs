//! The dock's state: the request on screen (a question, an approval, a plan or report, a passphrase) or the
//! connection's state. The mu-front states answer their own keys and hold their own replies; this module adds what
//! the dock shows around them (the connection lines and buttons, the key hints) and the `Dialog` rules the
//! session's queue follows.

use mu_base::events::ActionChoice;
use mu_base::permissions::{ApprovalDecision, ApprovalRequest, SecretRequest};
use mu_base::wire::WireMismatch;
use mu_front::approve::ApproveState;
use mu_front::ask::AskState;
use mu_front::attach::SecretAsk;
use mu_front::dialogs::{Dialog, Dialogs, Pending};
use mu_front::keymap::Keymap;
use mu_front::review::Review;
use mu_front::select::{Hint, HintKey, Select};
use mu_front::text::markdown::Markdown;
use tokio::sync::oneshot;

use crate::ux::Sentence;
use crate::ux::buttons::ButtonFocus;
use crate::ux::copy::keys as chord;
use crate::ux::secret::Secret;

/// What the dock holds. Asks, approvals, reviews and passphrases hold a reply the agent waits for; a connection
/// state holds none.
pub enum Dock {
    /// A question, or the review of the answers after the last one.
    Ask(Box<AskState>),
    /// A tool call waiting for approval.
    Approve(Box<ApproveState>),
    /// A plan, or a `/review` report.
    Review(Box<ReviewDock>),
    /// The passphrase for a locked agent's state.
    Secret(Box<SecretState>),
    /// One-time command secret entry (`bash` with `secret`).
    CommandSecret(Box<CommandSecretState>),
    /// The connection's state, in the dock's place, and which of its buttons is active.
    Connection(ConnState, ButtonFocus),
}

/// A one-time credential requested alongside a `bash` command. `text` is drawn as bullets only.
pub struct CommandSecretState {
    pub req: ApprovalRequest,
    pub secret: SecretRequest,
    pub text: Secret,
    pub buttons: ButtonFocus,
    pub reply: Option<oneshot::Sender<ApprovalDecision>>,
}

impl CommandSecretState {
    pub fn new(req: ApprovalRequest, secret: SecretRequest, reply: oneshot::Sender<ApprovalDecision>) -> Self {
        Self { req, secret, text: Secret::default(), buttons: ButtonFocus::default(), reply: Some(reply) }
    }
}

/// A document review: the review, its document parsed once, and the reply that its choice answers.
pub struct ReviewDock {
    pub review: Review,
    /// `review.content`, parsed.
    pub doc: Markdown,
    pub reply: Option<oneshot::Sender<ActionChoice>>,
    /// The document has a tile of its own (`o`): the dock keeps the actions and the note.
    pub in_tile: bool,
}

impl ReviewDock {
    pub fn new(review: Review, reply: oneshot::Sender<ActionChoice>, in_tile: bool) -> Self {
        let doc = Markdown::new(review.content.clone());
        Self { review, doc, reply: Some(reply), in_tile }
    }
}

/// The passphrase as the unlock flow asks it. `text` is what is typed: never drawn.
pub struct SecretState {
    pub ask: SecretAsk,
    pub text: Secret,
    pub status: SecretStatus,
    pub buttons: ButtonFocus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecretStatus {
    First,
    /// The host refused more passphrases after too many wrong keys.
    Refused,
}

/// The connection's state while a session is not being driven. `secs` counts down while reconnecting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnState {
    /// Connecting and catching up on the agent's history: `messages` once the count is known.
    Attaching {
        host: String,
        messages: Option<usize>,
    },
    Reconnecting {
        host: String,
        secs: u64,
        can_restart: bool,
    },
    Exited {
        host: String,
        can_restart: bool,
    },
    /// The client let go; the agent keeps running on `host`.
    Detached {
        host: String,
    },
    /// A draft tile's first message was sent: an agent is being started on `host`.
    Starting {
        host: String,
    },
    /// A dead or exited agent is being restarted on `host`, resuming its session.
    Restarting {
        host: String,
    },
    Moving {
        destination: String,
    },
    /// The agent did not start; the message is back in the composer.
    StartFailed {
        host: String,
        why: String,
    },
    /// The agent and this app share no wire. `can_update`: the agent is the one behind and its remote offers an
    /// update from here.
    WireMismatch {
        host: String,
        mismatch: WireMismatch,
        can_update: bool,
    },
}

/// A wire range as the banner says it: `26–27`, or `26`.
fn wires((min, max): (u32, u32)) -> String {
    if min == max { min.to_string() } else { format!("{min}–{max}") }
}

impl ConnState {
    /// What a wire mismatch with `host` says, as one sentence, and what to do about it.
    pub fn mismatch_line(host: &str, m: &WireMismatch, can_update: bool) -> String {
        let facts = format!("wire {}; this mu speaks {}", wires(m.agent), wires(m.client));
        match (m.agent_behind(), can_update) {
            (true, true) => format!("{host} is behind ({facts})"),
            (true, false) => format!("{host} is behind ({facts}). Update mu on {host}, then retry."),
            (false, _) => format!("This mu is behind {host} ({facts}). Update this mu, then retry."),
        }
    }

    /// The line in the dock's place.
    pub fn line(&self) -> Sentence {
        let line = match self {
            ConnState::Attaching { host, messages: Some(n) } => {
                format!("Attaching to {host} and catching up on {}", crate::ux::copy::count(*n, "message", "messages"))
            }
            ConnState::Attaching { host, messages: None } => format!("Attaching to {host}"),
            ConnState::Reconnecting { host, secs: 0, .. } => format!("Connection to {host} lost · reconnecting…"),
            ConnState::Reconnecting { host, secs, .. } => {
                format!("Connection to {host} lost · reconnecting in {secs}s")
            }
            ConnState::Exited { host, .. } => format!("The agent on {host} exited"),
            ConnState::Detached { host } => format!("Detached · the agent on {host} keeps running"),
            ConnState::Starting { host } => format!("Starting an agent on {host}…"),
            ConnState::Restarting { host } => format!("Restarting the agent on {host}…"),
            ConnState::Moving { destination } => format!("Moving the session to {destination}…"),
            ConnState::StartFailed { host, why } => format!("The agent did not start on {host}: {why}"),
            ConnState::WireMismatch { host, mismatch, can_update } => Self::mismatch_line(host, mismatch, *can_update),
        };
        line.into()
    }

    /// The leading buttons, then the primary one (Return), if any.
    pub fn buttons(&self) -> (&'static [&'static str], Option<&'static str>) {
        match self {
            ConnState::Attaching { .. } => (&["Cancel"], None),
            ConnState::Reconnecting { can_restart: true, .. } => (&["Cancel"], Some("Restart")),
            ConnState::Reconnecting { can_restart: false, .. } => (&["Cancel"], None),
            ConnState::Exited { can_restart: true, .. } => (&["Close Tile", "New Agent"], Some("Restart")),
            ConnState::Exited { can_restart: false, .. } => (&["Close Tile"], Some("New Agent")),
            ConnState::Detached { .. } => (&["Close Tile"], Some("Attach")),
            ConnState::Starting { .. } | ConnState::Restarting { .. } => (&["Cancel"], None),
            ConnState::Moving { .. } => (&[], None),
            ConnState::StartFailed { .. } => (&["Close Tile"], Some("Try Again")),
            ConnState::WireMismatch { can_update: true, .. } => (&["Retry"], Some("Update")),
            ConnState::WireMismatch { can_update: false, .. } => (&[], Some("Retry")),
        }
    }
}

impl Dialog for Dock {
    fn holds_screen(&self) -> bool {
        !matches!(self, Dock::Connection(..))
    }

    fn holds_reply(&self) -> bool {
        matches!(self, Dock::Ask(_) | Dock::Review(_) | Dock::Secret(_))
    }

    fn same_kind(&self, other: &Self) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }

    fn request_gone(&self) -> bool {
        match self {
            Dock::Ask(a) => a.reply_closed(),
            Dock::Approve(a) => a.reply_closed(),
            Dock::Review(r) => r.reply.as_ref().is_some_and(|r| r.is_closed()),
            Dock::Secret(s) => s.ask.reply.is_closed(),
            Dock::CommandSecret(s) => s.reply.as_ref().is_none_or(oneshot::Sender::is_closed),
            Dock::Connection(..) => false,
        }
    }

    fn approval(request: ApprovalRequest, reply: oneshot::Sender<ApprovalDecision>) -> Self {
        if let Some(secret) = request.secret.as_deref().cloned() {
            Dock::CommandSecret(Box::new(CommandSecretState::new(request, secret, reply)))
        } else {
            Dock::Approve(Box::new(ApproveState::new(request, reply)))
        }
    }

    fn is_approval(&self) -> bool {
        matches!(self, Dock::Approve(_) | Dock::CommandSecret(_))
    }

    fn into_pending(self) -> Option<Pending> {
        match self {
            Dock::Approve(a) => a.into_pending(),
            Dock::CommandSecret(mut s) => s.reply.take().map(|r| (s.req, r)),
            _ => None,
        }
    }
}

/// The queue's place for the dock's top line: `(1, n)` when `total` requests wait, `None` for one.
pub fn queue_place(total: usize) -> Option<(usize, usize)> {
    (total > 1).then_some((1, total))
}

/// The shown request's place among those waiting in the session (the shown one is first).
pub fn place(d: &Dialogs<Dock>) -> Option<(usize, usize)> {
    queue_place(usize::from(d.shown.is_some()) + d.parked_len() + d.approvals_len())
}

/// A field takes the keys (a note, a typed answer, a passphrase), so the dock's own focus ring waits.
pub fn typing(d: &Dock) -> bool {
    match d {
        Dock::Ask(a) => a.select().is_typing(),
        Dock::Approve(a) => a.select().is_typing(),
        Dock::Review(r) => r.review.editing,
        Dock::Secret(_) | Dock::CommandSecret(_) => true,
        Dock::Connection(..) => false,
    }
}

/// The question's place (`k/n`) in its picker's title, when the ask has several questions.
pub fn ask_place(a: &AskState) -> Option<(usize, usize)> {
    let (pos, _) = a.select().title.split_once(" · ")?;
    let (k, n) = pos.split_once('/')?;
    // gate: allow(swallowed-error) a title that is no `k/n` position has none (None), which the dock does not show
    Some((k.parse().ok()?, n.parse().ok()?))
}

/// The steps of an approval: how much to allow, the pattern typed by hand, and where to remember a width. The
/// picker of each step is what `ApproveState::select` shows; its items tell the steps apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApproveStep {
    Width,
    Pattern,
    Scope,
}

pub fn approve_step(a: &ApproveState) -> ApproveStep {
    let sel = a.select();
    if sel.items.is_empty() {
        ApproveStep::Pattern
    } else if sel.items.first().is_some_and(|i| i.label == "This session") {
        ApproveStep::Scope
    } else {
        ApproveStep::Width
    }
}

/// The tool's name in a `tool: summary` title.
pub fn verb(title: &str) -> &str {
    title.split_once(':').map_or(title, |(verb, _)| verb)
}

/// What an approval's context says, as `ApproveState` joins it: `from <name>` then the reason, a blank line, then
/// the body.
#[derive(Debug, PartialEq, Eq)]
pub struct ApprovalParts<'a> {
    pub from: Option<&'a str>,
    pub why: &'a str,
    pub body: &'a str,
}

pub fn approval_parts(context: &str) -> ApprovalParts<'_> {
    let (head, body) = context.split_once("\n\n").unwrap_or((context, ""));
    let body = body.trim_start_matches('\n');
    let (first, rest) = head.split_once('\n').unwrap_or((head, ""));
    match first.strip_prefix("from ") {
        Some(from) => ApprovalParts { from: Some(from), why: rest, body },
        None => ApprovalParts { from: None, why: head, body },
    }
}

/// The key hints of the shown request, as `(key glyph, what it does)`. Keys named by an action are read through the
/// keymap, so a rebound key shows its new glyph.
pub fn hints(d: &Dock, km: &Keymap) -> Vec<(String, String)> {
    match d {
        Dock::Ask(a) => select_hints(a.select(), km),
        Dock::Approve(a) => select_hints(a.select(), km),
        Dock::Review(r) => resolve(&r.review.help(), km),
        Dock::Secret(_) => button_hints(&["Leave Locked"], Some("Unlock")),
        Dock::CommandSecret(_) => button_hints(&["Cancel"], Some("Run Once")),
        Dock::Connection(s @ ConnState::WireMismatch { can_update, .. }, _) => {
            let (_, primary) = s.buttons();
            let retry = (chord("R"), "Retry".to_string());
            let enter = primary.map(|p| (chord("Enter"), p.to_string()));
            if *can_update { enter.into_iter().chain([retry]).collect() } else { enter.into_iter().collect() }
        }
        Dock::Connection(s @ ConnState::Exited { can_restart: true, .. }, _) => {
            let (leading, primary) = s.buttons();
            let mut out = button_hints(leading, primary);
            out.insert(1, (chord("N"), "New Agent".to_string()));
            out
        }
        Dock::Connection(s, _) => {
            let (leading, primary) = s.buttons();
            button_hints(leading, primary)
        }
    }
}

fn select_hints(sel: &Select, km: &Keymap) -> Vec<(String, String)> {
    // gate: allow(swallowed-error) a select without a hint has no key hints: an empty list
    sel.hint.as_ref().map(|h| resolve(h, km)).unwrap_or_default()
}

fn resolve(h: &Hint, km: &Keymap) -> Vec<(String, String)> {
    h.0.iter()
        .map(|(key, label)| {
            let keys = match key {
                HintKey::Text(t) => t.clone(),
                HintKey::Action(b) => km.label(b),
            };
            (chord(&keys), label.clone())
        })
        .collect()
}

/// A button row's keys: Return for the primary, Escape for the leading one.
fn button_hints(leading: &[&str], primary: Option<&str>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Some(p) = primary {
        out.push((chord("Enter"), p.to_string()));
    }
    if let Some(l) = leading.first() {
        out.push((chord("Esc"), l.to_string()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_base::events::{AskOption, AskQuestion};
    use mu_base::permissions::{Grant, GrantWidth, ModelChoice};
    use mu_front::keys::{Key, KeyCode};

    fn question(text: &str) -> AskQuestion {
        AskQuestion {
            question: text.into(),
            context: None,
            header: Some("Header".into()),
            options: ["one", "two"]
                .iter()
                .map(|l| AskOption { label: (*l).into(), description: None, preview: None, kind: None, artifact: None })
                .collect(),
            multi: false,
            recommended: None,
            confirm: false,
            skippable: false,
        }
    }

    fn request(models: Vec<ModelChoice>) -> ApprovalRequest {
        ApprovalRequest {
            tool: "bash".into(),
            call_id: "c1".into(),
            title: "bash: git push origin HEAD".into(),
            reason: "not covered by your rules (mode: ask)".into(),
            body: "git push origin HEAD".into(),
            from: Some("CheckMacOS".into()),
            grant: Some(Grant {
                tool: "bash".into(),
                patterns: vec!["git push origin HEAD".into()],
                wider: vec![GrantWidth { label: "git push".into(), patterns: vec!["git push *".into()] }],
            }),
            models,
            secret: None,
        }
    }

    fn press(a: ApproveState, codes: &[KeyCode]) -> ApproveState {
        let km = Keymap::defaults();
        codes.iter().fold(a, |a, c| a.key(Key::plain(*c), &km).0.expect("the dialog stays open"))
    }

    #[test]
    fn connection_lines_and_buttons() {
        let reconnecting = ConnState::Reconnecting { host: "test-cluster".into(), secs: 4, can_restart: false };
        assert_eq!(reconnecting.line().as_str(), "Connection to test-cluster lost · reconnecting in 4s");
        assert_eq!(reconnecting.buttons(), (&["Cancel"][..], None));
        let reconnecting_restart = ConnState::Reconnecting { host: "test-cluster".into(), secs: 4, can_restart: true };
        assert_eq!(reconnecting_restart.buttons(), (&["Cancel"][..], Some("Restart")));
        let exited_restart = ConnState::Exited { host: "devbox".into(), can_restart: true };
        assert_eq!(exited_restart.buttons(), (&["Close Tile", "New Agent"][..], Some("Restart")));
        let exited_plain = ConnState::Exited { host: "devbox".into(), can_restart: false };
        assert_eq!(exited_plain.buttons(), (&["Close Tile"][..], Some("New Agent")));
        let restarting = ConnState::Restarting { host: "devbox".into() };
        assert_eq!(restarting.line().as_str(), "Restarting the agent on devbox…");
        assert_eq!(restarting.buttons(), (&["Cancel"][..], None));
        let attaching = |messages| ConnState::Attaching { host: "devbox".into(), messages };
        assert_eq!(attaching(Some(214)).line().as_str(), "Attaching to devbox and catching up on 214 messages");
        assert_eq!(attaching(None).line().as_str(), "Attaching to devbox");
        let detached = ConnState::Detached { host: "laptop".into() };
        assert_eq!(detached.line().as_str(), "Detached · the agent on laptop keeps running");
        assert_eq!(detached.buttons(), (&["Close Tile"][..], Some("Attach")));
    }

    #[test]
    fn queue_place_counts_the_shown_request_first() {
        assert_eq!(queue_place(1), None);
        assert_eq!(queue_place(3), Some((1, 3)));
        let mut d: Dialogs<Dock> = Dialogs::default();
        // The receivers stay alive: a dropped one closes its approval, which the queue then discards.
        let mut replies = Vec::new();
        for _ in 0..3 {
            let (tx, rx) = oneshot::channel();
            replies.push(rx);
            d.start_approve(request(Vec::new()), tx);
        }
        assert_eq!(place(&d), Some((1, 3)));
    }

    #[test]
    fn ask_place_reads_the_picker_title() {
        let (tx, _rx) = oneshot::channel();
        let several = AskState::new(vec![question("a?"), question("b?")], tx);
        assert_eq!(ask_place(&several), Some((1, 2)));
        let (tx, _rx) = oneshot::channel();
        let single = AskState::new(vec![question("a?")], tx);
        assert_eq!(ask_place(&single), None);
    }

    #[test]
    fn approval_context_splits_into_its_lines() {
        assert_eq!(
            approval_parts("from FixClippy\nnot covered\n\nedit: x"),
            ApprovalParts { from: Some("FixClippy"), why: "not covered", body: "edit: x" }
        );
        assert_eq!(
            approval_parts("not covered\nand more\n\nbody\nlines"),
            ApprovalParts { from: None, why: "not covered\nand more", body: "body\nlines" }
        );
    }

    #[test]
    fn approval_steps_follow_the_keys() {
        let (tx, _rx) = oneshot::channel();
        let a = ApproveState::new(request(Vec::new()), tx);
        assert_eq!(approve_step(&a), ApproveStep::Width);
        let a = press(a, &[KeyCode::Char('e')]);
        assert_eq!(approve_step(&a), ApproveStep::Pattern);
        let (tx, _rx) = oneshot::channel();
        let a = press(ApproveState::new(request(Vec::new()), tx), &[KeyCode::Down, KeyCode::Down, KeyCode::Enter]);
        assert_eq!(approve_step(&a), ApproveStep::Scope);
    }

    #[test]
    fn typing_and_hints_follow_the_request() {
        let km = Keymap::defaults();
        let (tx, _rx) = oneshot::channel();
        let ask = Dock::Ask(Box::new(AskState::new(vec![question("a?")], tx)));
        assert!(!typing(&ask));
        let ask_hints = hints(&ask, &km);
        assert!(ask_hints.contains(&("↑↓".into(), "move".into())), "{ask_hints:?}");
        assert!(ask_hints.contains(&(crate::ux::copy::keys("Esc"), "cancel".into())), "{ask_hints:?}");
        let (tx, _rx) = oneshot::channel();
        let typed = AskState::new(vec![question("a?")], tx);
        let (typed, _) = typed.key(Key::plain(KeyCode::Tab), &km);
        let typed = Dock::Ask(Box::new(typed.expect("open")));
        assert!(typing(&typed));
    }

    #[test]
    fn a_wire_mismatch_says_which_end_is_behind_and_offers_what_can_be_done() {
        let behind = WireMismatch { agent: (25, 25), client: (26, 27) };
        let ahead = WireMismatch { agent: (28, 29), client: (26, 27) };
        let state = |mismatch, can_update| ConnState::WireMismatch { host: "devbox".into(), mismatch, can_update };
        let ConnState::WireMismatch { host, mismatch, can_update } = state(behind, true) else { unreachable!() };
        assert_eq!(
            ConnState::mismatch_line(&host, &mismatch, can_update),
            "devbox is behind (wire 25; this mu speaks 26–27)"
        );
        assert_eq!(state(behind, true).buttons(), (&["Retry"][..], Some("Update")));
        assert!(state(behind, false).line().as_str().contains("Update mu on devbox, then retry"));
        assert_eq!(state(behind, false).buttons(), (&[][..], Some("Retry")));
        assert!(state(ahead, true).line().as_str().starts_with("This mu is behind devbox (wire 28–29;"));
        assert!(state(ahead, true).line().as_str().ends_with("Update this mu, then retry."));
    }

    #[test]
    fn connection_hints_read_its_buttons() {
        let d = Dock::Connection(
            ConnState::Reconnecting { host: "h".into(), secs: 1, can_restart: false },
            ButtonFocus::default(),
        );
        let km = Keymap::defaults();
        assert_eq!(hints(&d, &km), [(crate::ux::copy::keys("Esc"), "Cancel".to_string())]);
        let d = Dock::Connection(ConnState::Exited { host: "h".into(), can_restart: true }, ButtonFocus::default());
        assert_eq!(
            hints(&d, &km),
            [
                (crate::ux::copy::keys("Enter"), "Restart".to_string()),
                (crate::ux::copy::keys("N"), "New Agent".to_string()),
                (crate::ux::copy::keys("Esc"), "Close Tile".to_string()),
            ]
        );
        let d = Dock::Connection(
            ConnState::Reconnecting { host: "h".into(), secs: 1, can_restart: true },
            ButtonFocus::default(),
        );
        assert_eq!(
            hints(&d, &km),
            [
                (crate::ux::copy::keys("Enter"), "Restart".to_string()),
                (crate::ux::copy::keys("Esc"), "Cancel".to_string()),
            ]
        );
    }
}
