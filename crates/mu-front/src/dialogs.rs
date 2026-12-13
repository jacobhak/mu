//! The dialog on screen and the ones waiting behind it. `T` is the UI's own dialog type; the
//! queue only needs to know which of them hold a reply the agent is waiting on.

use std::collections::VecDeque;

use tokio::sync::oneshot;

use mu_base::permissions::{ApprovalDecision, ApprovalRequest};

pub type Pending = (ApprovalRequest, oneshot::Sender<ApprovalDecision>);

/// What an ask or approval dialog answered, for the transcript line `answered on <host>: <answer>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Said {
    pub approval: bool,
    pub summary: String,
    pub answer: String,
}

pub trait Dialog: Sized {
    /// An approval, ask or plan review: a queued dialog waits behind it instead of replacing it.
    fn holds_screen(&self) -> bool;
    /// Holds a reply of its own, so every one queued is kept; the others are one per kind.
    fn holds_reply(&self) -> bool;
    fn same_kind(&self, other: &Self) -> bool;
    /// Its request is gone: the agent answered it elsewhere or no longer has it.
    fn request_gone(&self) -> bool;
    /// The dialog for a queued approval.
    fn approval(request: ApprovalRequest, reply: oneshot::Sender<ApprovalDecision>) -> Self;
    fn is_approval(&self) -> bool;
    /// The approval and its unanswered reply, if this is one that still has its reply.
    fn into_pending(self) -> Option<Pending>;
}

pub struct Dialogs<T> {
    /// The dialog on screen.
    pub shown: Option<T>,
    parked: VecDeque<T>,
    approvals: VecDeque<Pending>,
}

impl<T> Default for Dialogs<T> {
    fn default() -> Self {
        Dialogs { shown: None, parked: VecDeque::new(), approvals: VecDeque::new() }
    }
}

impl<T: Dialog> Dialogs<T> {
    /// Opens `ov`, or queues it behind a pending approval, ask or plan review so the dialog
    /// on screen is not replaced (and its reply is not dropped). One queued dialog per kind,
    /// except asks and reviews, which each keep a reply.
    pub fn open(&mut self, ov: T) {
        if !self.shown.as_ref().is_some_and(Dialog::holds_screen) {
            self.shown = Some(ov);
            return;
        }
        let replies = ov.holds_reply();
        match self.parked.iter_mut().find(|p| !replies && p.same_kind(&ov)) {
            Some(p) => *p = ov,
            None => self.parked.push_back(ov),
        }
    }

    /// Queues an approval and shows it unless another dialog is up.
    pub fn start_approve(&mut self, request: ApprovalRequest, reply: oneshot::Sender<ApprovalDecision>) {
        self.approvals.push_back((request, reply));
        self.open_next();
    }

    /// Closes the dialogs whose request is gone (answered on another client, or not asked again after a
    /// reconnect).
    pub fn close_stale(&mut self) {
        if self.shown.as_ref().is_some_and(Dialog::request_gone) {
            self.shown = None;
        }
        self.parked.retain(|o| !o.request_gone());
    }

    /// Shows the next queued dialog once none is up: a queued picker, ask or review first, then
    /// the oldest approval (those whose turn is over are dropped).
    pub fn open_next(&mut self) {
        self.approvals.retain(|(_, reply)| !reply.is_closed());
        if self.shown.is_some() {
            return;
        }
        if let Some(ov) = self.parked.pop_front() {
            self.shown = Some(ov);
        } else if let Some((req, reply)) = self.approvals.pop_front() {
            self.shown = Some(T::approval(req, reply));
        }
    }

    /// An approval on screen gives way to another dialog: it goes back to the front of the queue
    /// unanswered, so it reopens when that dialog closes.
    pub fn set_aside_approval(&mut self) {
        if self.shown.as_ref().is_some_and(Dialog::is_approval)
            && let Some(st) = self.shown.take()
            && let Some(pending) = st.into_pending()
        {
            self.approvals.push_front(pending);
        }
    }

    /// The dialogs waiting behind the one on screen.
    pub fn parked(&self) -> impl Iterator<Item = &T> {
        self.parked.iter()
    }

    /// Whether a dialog `is` the one on screen or waits in the queue.
    pub fn holds(&self, is: impl Fn(&T) -> bool) -> bool {
        self.shown.as_ref().is_some_and(&is) || self.parked.iter().any(is)
    }

    pub fn parked_len(&self) -> usize {
        self.parked.len()
    }

    pub fn approvals_len(&self) -> usize {
        self.approvals.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    enum D {
        Pick(u8),
        Other,
        Ask(oneshot::Sender<()>),
        Approve(Option<Box<Pending>>),
    }

    impl Dialog for D {
        fn holds_screen(&self) -> bool {
            matches!(self, D::Ask(_) | D::Approve(_))
        }
        fn holds_reply(&self) -> bool {
            matches!(self, D::Ask(_))
        }
        fn same_kind(&self, other: &Self) -> bool {
            std::mem::discriminant(self) == std::mem::discriminant(other)
        }
        fn request_gone(&self) -> bool {
            match self {
                D::Ask(r) => r.is_closed(),
                D::Approve(Some(p)) => p.1.is_closed(),
                _ => false,
            }
        }
        fn approval(request: ApprovalRequest, reply: oneshot::Sender<ApprovalDecision>) -> Self {
            D::Approve(Some(Box::new((request, reply))))
        }
        fn is_approval(&self) -> bool {
            matches!(self, D::Approve(_))
        }
        fn into_pending(self) -> Option<Pending> {
            match self {
                D::Approve(p) => p.map(|b| *b),
                _ => None,
            }
        }
    }

    fn request() -> ApprovalRequest {
        ApprovalRequest {
            tool: "bash".into(),
            call_id: "c".into(),
            title: "bash: x".into(),
            reason: String::new(),
            body: String::new(),
            from: None,
            grant: None,
            models: Vec::new(),
            secret: None,
        }
    }

    fn pick(d: &Option<D>) -> Option<u8> {
        match d {
            Some(D::Pick(n)) => Some(*n),
            _ => None,
        }
    }

    #[test]
    fn a_dialog_opens_over_nothing_and_queues_behind_an_ask() {
        let mut d = Dialogs::default();
        d.open(D::Pick(1));
        d.open(D::Pick(2));
        assert_eq!(pick(&d.shown), Some(2), "a picker is replaced by the next one");
        let (tx, _rx) = oneshot::channel();
        d.shown = Some(D::Ask(tx));
        d.open(D::Pick(3));
        d.open(D::Pick(4));
        d.open(D::Other);
        assert_eq!(d.parked_len(), 2, "one queued per kind");
        d.shown = None;
        d.open_next();
        assert_eq!(pick(&d.shown), Some(4));
    }

    #[test]
    fn holds_finds_a_dialog_on_screen_or_queued() {
        let mut d = Dialogs::default();
        let is_pick = |o: &D| matches!(o, D::Pick(_));
        assert!(!d.holds(is_pick));
        d.open(D::Pick(1));
        assert!(d.holds(is_pick));
        let (tx, _rx) = oneshot::channel();
        d.shown = Some(D::Ask(tx));
        assert!(!d.holds(is_pick));
        d.open(D::Pick(2));
        assert!(d.holds(is_pick), "queued behind the ask");
    }

    #[test]
    fn queued_asks_each_keep_their_reply() {
        let mut d = Dialogs::default();
        let (a, _ra) = oneshot::channel();
        let (b, _rb) = oneshot::channel();
        let (c, _rc) = oneshot::channel();
        d.shown = Some(D::Ask(a));
        d.open(D::Ask(b));
        d.open(D::Ask(c));
        assert_eq!(d.parked_len(), 2);
    }

    #[test]
    fn approvals_wait_their_turn_and_drop_when_their_turn_is_over() {
        let mut d: Dialogs<D> = Dialogs::default();
        let (t1, _r1) = oneshot::channel();
        let (t2, r2) = oneshot::channel();
        let (t3, _r3) = oneshot::channel();
        d.start_approve(request(), t1);
        d.start_approve(request(), t2);
        d.start_approve(request(), t3);
        assert!(matches!(d.shown, Some(D::Approve(_))));
        assert_eq!(d.approvals_len(), 2);
        drop(r2);
        d.shown = None;
        d.open_next();
        assert_eq!(d.approvals_len(), 0, "the closed one was dropped and the next opened");
        assert!(d.shown.is_some());
    }

    #[test]
    fn an_approval_set_aside_comes_back_first() {
        let mut d: Dialogs<D> = Dialogs::default();
        let (t1, _r1) = oneshot::channel();
        d.start_approve(request(), t1);
        d.set_aside_approval();
        assert!(d.shown.is_none());
        assert_eq!(d.approvals_len(), 1);
        d.open_next();
        assert!(matches!(d.shown, Some(D::Approve(_))));
    }

    #[test]
    fn stale_dialogs_close() {
        let mut d = Dialogs::default();
        let (tx, rx) = oneshot::channel();
        d.shown = Some(D::Ask(tx));
        let (tx2, rx2) = oneshot::channel();
        d.open(D::Ask(tx2));
        drop(rx);
        drop(rx2);
        d.close_stale();
        assert!(d.shown.is_none());
        assert_eq!(d.parked_len(), 0);
    }
}
