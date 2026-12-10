//! The terminal's side of GitHub: the PR service, the session it watches and the redraw when it learns something.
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
    pub(super) fn sync(&self, s: &StatusSnapshot, cwd: &Path) {
        let repo = s.repo.as_deref().map(Repo::from);
        self.scope.set_session(repo.clone(), Some(cwd.to_path_buf()));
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

    /// The session's pull requests, once read and while PR features are on.
    pub(super) fn prs(&self) -> Option<SessionPrs> {
        if self.service.available() != Availability::Ready {
            return None;
        }
        self.service.snapshot(KEY)
    }
}
