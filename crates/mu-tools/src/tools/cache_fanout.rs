//! Coalesces writes to a shared prompt-cache prefix. A sibling cannot read a write in progress,
//! so its first request waits for the leader's first output.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

/// Treat a write as fresh for less than OpenAI's 30-minute default retention.
const HEAD_FRESH: Duration = Duration::from_secs(25 * 60);

struct Head {
    sent: Instant,
    /// Cancelled at the leader's first output or failure; `None` once written.
    pending: Option<CancellationToken>,
}

/// The heads being written by the subagents of one session.
#[derive(Default)]
pub struct PromptCacheFanout {
    heads: RefCell<HashMap<String, Head>>,
}

/// One subagent's place in a [`PromptCacheFanout`]. Dropped with a write unsettled, it counts as
/// failed, so a waiting sibling leads.
pub struct Member {
    fanout: Rc<PromptCacheFanout>,
    leading: RefCell<Option<(String, CancellationToken)>>,
}

impl Member {
    pub fn new(fanout: Rc<PromptCacheFanout>) -> Self {
        Self { fanout, leading: Default::default() }
    }

    /// Returns when the request writing or reading the head `key` names may be sent.
    pub async fn claim(&self, key: &str) {
        loop {
            let wait = {
                let mut heads = self.fanout.heads.borrow_mut();
                heads.retain(|_, h| h.sent.elapsed() < HEAD_FRESH);
                match heads.get(key) {
                    Some(h) => h.pending.clone(),
                    None => {
                        let token = CancellationToken::new();
                        heads.insert(key.to_string(), Head { sent: Instant::now(), pending: Some(token.clone()) });
                        *self.leading.borrow_mut() = Some((key.to_string(), token));
                        None
                    }
                }
            };
            match wait {
                Some(settled) => settled.cancelled().await,
                None => return,
            }
        }
    }

    /// Reports the leader's outcome; nothing to do for a member that does not lead.
    pub fn settle(&self, written: bool) {
        let Some((key, token)) = self.leading.borrow_mut().take() else { return };
        let mut heads = self.fanout.heads.borrow_mut();
        // A stale entry may have been replaced by another leader's.
        if let Some(head) = heads.get_mut(&key).filter(|h| h.pending.as_ref() == Some(&token)) {
            if written {
                head.pending = None;
            } else {
                heads.remove(&key);
            }
        }
        token.cancel();
    }
}

impl Drop for Member {
    fn drop(&mut self) {
        self.settle(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt;

    fn members<const N: usize>() -> [Member; N] {
        let fanout = Rc::new(PromptCacheFanout::default());
        std::array::from_fn(|_| Member::new(fanout.clone()))
    }

    #[test]
    fn siblings_wait_for_the_leaders_output() {
        let [a, b, c] = members();
        assert!(a.claim("k").now_or_never().is_some(), "the first leads");
        let mut waiting = Box::pin(b.claim("k"));
        assert!((&mut waiting).now_or_never().is_none());
        assert!(c.claim("other").now_or_never().is_some(), "another head is not held");
        a.settle(true);
        assert!(waiting.now_or_never().is_some());
        assert!(c.claim("k").now_or_never().is_some(), "a written head is read at once");
    }

    #[test]
    fn a_leader_that_ends_without_output_hands_over() {
        let [a, b, c] = members();
        a.claim("k").now_or_never();
        let mut second = Box::pin(b.claim("k"));
        let mut third = Box::pin(c.claim("k"));
        assert!((&mut second).now_or_never().is_none());
        assert!((&mut third).now_or_never().is_none());
        drop(a);
        assert!(second.now_or_never().is_some(), "the next sibling leads");
        assert!((&mut third).now_or_never().is_none(), "and the rest wait for it");
        b.settle(true);
        assert!(third.now_or_never().is_some());
    }
}
