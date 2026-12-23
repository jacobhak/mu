//! The terminal's side of GitHub: the PR service, the session it watches and the redraw when it learns something.
use mu_base::config::MuNotify;
use mu_base::events::StatusSnapshot;
use mu_front::github::{Availability, PrService, RefScope, Repo, SessionPrInput, SessionPrs};
use std::path::Path;
use std::sync::Arc;
use tokio::sync::watch;

/// The one session this terminal shows.
const KEY: &str = "tui";

pub(super) struct Github {
    service: PrService,
    scope: Arc<RefScope>,
    changes: watch::Receiver<u64>,
}

impl Github {
    /// With `enabled` false (`[github] enabled`) nothing is read and nothing shows. Layout resolves references through
    /// the service from here on.
    pub(super) fn new(enabled: bool) -> Self {
        Self::with(PrService::start(enabled), true)
    }

    /// A service that never has anything, for tests.
    #[cfg(test)]
    pub(super) fn off() -> Self {
        Self::with(PrService::disabled(), false)
    }

    fn with(service: PrService, global: bool) -> Self {
        let scope = service.scope(None, None);
        if global {
            crate::chat::blocks::set_refs(scope.clone());
        }
        let changes = service.changes();
        Self { service, scope, changes }
    }

    /// Moves on when the service has learnt something a redraw would show.
    pub(super) fn subscribe(&self) -> watch::Receiver<u64> {
        self.changes.clone()
    }

    /// Tells the service about the session on screen; cheap to call every frame.
    pub(super) fn sync(&self, s: &StatusSnapshot, local_cwd: Option<&Path>) {
        let repo = s.repo.as_deref().map(Repo::from);
        self.scope.set_session(repo.clone(), local_cwd.map(Path::to_path_buf));
        let git = s.git.as_ref();
        self.service.watch(
            KEY,
            SessionPrInput {
                repo,
                branch: git.and_then(|g| g.branch.clone()),
                ahead: git.map(|g| g.ahead),
                links: s.pr_links.clone(),
                focused: true,
            },
        );
    }

    pub(super) fn take_bell(&self, switches: &MuNotify, catching_up: bool) -> bool {
        let pending = self.service.take_notices();
        self.service.available() == Availability::Ready
            && pending
                .into_iter()
                .flat_map(|(_, notices)| notices)
                .any(|notice| mu_front::bell::gate(notice.kind, switches, catching_up).is_some())
    }

    /// The session's pull requests, once read and while PR features are on.
    pub(super) fn prs(&self) -> Option<SessionPrs> {
        if self.service.available() != Availability::Ready {
            return None;
        }
        self.service.snapshot(KEY)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_front::github::{ChecksRollup, Mergeable, PrState, PrSummary, ReviewDecision};

    #[test]
    fn remote_sessions_do_not_resolve_citations_on_the_terminal_machine() {
        use mu_front::github::RefSource;
        let github = Github::off();
        let status = StatusSnapshot::default();
        let path = Path::new("/repo");
        github.sync(&status, Some(path));
        assert_eq!(github.scope.dir().as_deref(), Some(path));
        github.sync(&status, None);
        assert_eq!(github.scope.dir(), None);
    }

    #[test]
    fn pr_changes_ring_once_with_the_switch_on_and_are_not_replayed() {
        let github = Github::with(PrService::fixed(), false);
        let mut pr = PrSummary {
            repo: Repo::github("acme", "mu"),
            number: 1,
            title: "A PR".into(),
            url: String::new(),
            state: PrState::Open,
            head_ref: "work".into(),
            base_ref: "main".into(),
            head_sha: String::new(),
            checks: ChecksRollup::Passing,
            review: ReviewDecision::None,
            mergeable: Mergeable::Clean,
            updated_at: String::new(),
        };
        let poll = |pr: &PrSummary| github.service.set_prs(KEY, SessionPrInput::default(), vec![pr.clone()]);
        let switches = MuNotify::default();
        poll(&pr);
        assert!(!github.take_bell(&switches, false));
        pr.checks = ChecksRollup::Failing;
        poll(&pr);
        assert!(github.take_bell(&switches, false));
        assert!(!github.take_bell(&switches, false));
        pr.review = ReviewDecision::Approved;
        poll(&pr);
        assert!(!github.take_bell(&switches, true));
        assert!(!github.take_bell(&switches, false));
        pr.state = PrState::Merged;
        poll(&pr);
        assert!(!github.take_bell(&switches, false));
    }
}
