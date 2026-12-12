//! The pull requests of the sessions the window shows. Each window's PR service follows its current profile:
//! its config enables the worker, and its roster and tiles supply the inputs.
use super::*;
use crate::pr_panel::{PrEvent, Source};
use crate::ux::Note;
use crate::views::pr::PrMark;
use gpui::Task;
use mu_front::github::{Availability, PrService, RefScope, RefSource, Repo, SessionPrInput};
use std::sync::Arc;

/// Who owns a PR: a session a tile shows, or an agent only the list has.
enum Owner {
    Tile(SessionKey),
    Row(String),
}

fn link_repo(l: &mu_base::prlink::PrLink) -> Repo {
    Repo { host: l.host.clone(), owner: l.owner.clone(), name: l.name.clone() }
}

/// The service, and what the shell remembers of what it told it.
pub(super) struct Prs {
    service: Arc<PrService>,
    /// The keys (agent ids, or `host/id` of a remote row) the service watches.
    told: BTreeSet<String>,
    /// Each session's reference scope: its repository and directory, which its transcript links against.
    scopes: BTreeMap<SessionKey, Arc<RefScope>>,
    _task: Option<Task<()>>,
}

impl Prs {
    pub(super) fn off() -> Self {
        Self { service: Arc::new(PrService::disabled()), told: BTreeSet::new(), scopes: BTreeMap::new(), _task: None }
    }
}

impl Shell {
    /// Applies this profile's `[github] enabled` without restarting an unchanged worker.
    pub fn start_prs(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if enabled != (self.prs.service.available() != Availability::Disabled) {
            self.use_prs(PrService::start(enabled), cx);
        }
    }

    /// Takes `service` as the PR service, and redraws what it changes as it learns.
    pub(crate) fn use_prs(&mut self, service: PrService, cx: &mut Context<Self>) {
        self.clear_pr_sessions(cx);
        let service = Arc::new(service);
        // A service that is off never changes: there is nothing to wait for.
        let task = (service.available() != Availability::Disabled).then(|| {
            let mut changes = service.changes();
            cx.spawn(async move |this, cx| {
                while changes.changed().await.is_ok() {
                    if this.update(cx, |this, cx| this.prs_changed(cx)).is_err() {
                        break;
                    }
                }
            })
        });
        self.prs = Prs { service, told: BTreeSet::new(), scopes: BTreeMap::new(), _task: task };
        self.sync_prs(cx);
    }

    pub(super) fn prs_ready(&self) -> bool {
        self.prs.service.available() == Availability::Ready
    }

    /// The service learnt something: the views that show it follow, and the replies that had a reference waiting
    /// are drawn again (and only those).
    fn prs_changed(&mut self, cx: &mut Context<Self>) {
        self.sync_prs(cx);
        self.push_listing(cx);
        for view in self.sessions.values() {
            view.update(cx, |v, cx| v.refs_changed(cx));
        }
    }

    /// The key the service knows a session's agent by: the same as its list row's.
    fn pr_key(&self, key: SessionKey, cx: &App) -> Option<String> {
        let view = self.sessions.get(&key)?;
        view.read(cx).agent_id().map(str::to_string).or_else(|| self.opened.get(&key).cloned())
    }

    /// The session's PR as the list says it, once PR features are on and it has one.
    pub(super) fn pr_mark(&self, key: &str) -> Option<PrMark> {
        if !self.prs_ready() {
            return None;
        }
        self.prs.service.snapshot(key).as_ref().and_then(PrMark::of)
    }

    /// Each PR panel reads the PR of the session it follows.
    fn sync_pr_panels(&self, cx: &mut Context<Self>) {
        for h in &self.views {
            let ViewKind::Pr { session } = h.kind else { continue };
            let source = self
                .pr_key(session, cx)
                .filter(|_| self.prs_ready())
                .map(|key| Source { service: self.prs.service.clone(), key });
            h.view.update(cx, |v, cx| v.set_pr_source(source, cx));
        }
    }

    /// What the PR panel of `session` asked for: a prompt for an agent. The panel is told who got it.
    pub(super) fn pr_event(&mut self, session: SessionKey, ev: PrEvent, window: &mut Window, cx: &mut Context<Self>) {
        let note = match ev {
            PrEvent::Send(prompt) => self.tell_session(session, &prompt, window, cx),
            PrEvent::Rebase { prompt, repo, number, head } => match self.pr_owner(&repo, number, &head, cx) {
                Some(Owner::Tile(key)) => self.tell_session(key, &prompt, window, cx),
                Some(Owner::Row(id)) => {
                    let title = self.row_title(&id);
                    self.open_agent(&id, false, Some(prompt), window, cx);
                    Note::info(format!("Opened {title} with the message in its composer, unsent"))
                }
                None => self.tell_session(session, &prompt, window, cx),
            },
        };
        for h in self.views.iter().filter(|h| h.kind == (ViewKind::Pr { session })) {
            h.view.update(cx, |v, cx| v.pr_told(note.clone(), cx));
        }
    }

    /// Sends `text` to the session's agent; one that cannot take it now gets it as a draft in its composer.
    fn tell_session(&mut self, key: SessionKey, text: &str, window: &mut Window, cx: &mut Context<Self>) -> Note {
        let Some(view) = self.sessions.get(&key).cloned() else { return Note::error("That session is closed") };
        let title = view.read(cx).title();
        match view.update(cx, |v, _| v.send_prompt(text)) {
            Ok(()) => Note::info(format!("Sent to {title}")),
            Err(why) => {
                view.update(cx, |v, cx| v.draft(text, window, cx));
                Note::info(format!("The message is in the composer of {title}, unsent: {}", why.reason()))
            }
        }
    }

    fn row_title(&self, id: &str) -> String {
        let title = self.roster.local.iter().find(|r| r.id == id).and_then(|r| r.title.clone());
        title.unwrap_or_else(|| "the agent".to_string())
    }

    /// The session that owns the PR `number` of `repo` (head branch `head`): one a tile shows, else one the list has,
    /// told apart by its linked PRs, then by its branch.
    fn pr_owner(&self, repo: &Repo, number: u64, head: &str, cx: &App) -> Option<Owner> {
        let owns = |repo_of: Option<Repo>, links: &[mu_base::prlink::PrLink], branch: Option<&str>| {
            let linked = links.iter().any(|l| l.number == number && link_repo(l).same_as(repo));
            let on_branch = branch == Some(head) && repo_of.is_some_and(|r| r.same_as(repo));
            (linked, on_branch)
        };
        let mut by_branch: Option<Owner> = None;
        for (&key, view) in &self.sessions {
            let st = &view.read(cx).agent().status;
            let repo_of = st.repo.as_deref().map(Repo::from);
            let branch = st.git.as_ref().and_then(|g| g.branch.as_deref());
            match owns(repo_of, &st.pr_links, branch) {
                (true, _) => return Some(Owner::Tile(key)),
                (_, true) => by_branch = by_branch.or(Some(Owner::Tile(key))),
                _ => {}
            }
        }
        if by_branch.is_some() {
            return by_branch;
        }
        let observers = self.hub.read(cx).watch().read(cx);
        for r in &self.roster.local {
            if self.session_of_row(&r.id, cx).is_some() {
                continue;
            }
            let facts = observers.status(&r.id);
            let branch = facts.as_ref().and_then(|f| f.branch.clone());
            let repo_of = r.repo.as_ref().map(Repo::from);
            match owns(repo_of, &r.prs, branch.as_deref()) {
                (true, _) => return Some(Owner::Row(r.id.clone())),
                (_, true) => by_branch = by_branch.or(Some(Owner::Row(r.id.clone()))),
                _ => {}
            }
        }
        by_branch
    }

    fn clear_pr_sessions(&mut self, cx: &mut Context<Self>) {
        for (key, _) in std::mem::take(&mut self.prs.scopes) {
            if let Some(view) = self.sessions.get(&key) {
                view.update(cx, |v, cx| {
                    v.set_pr(None, cx);
                    v.set_refs(None, cx);
                });
            }
        }
    }

    /// Tells the service about every agent the window knows (its tile's status when it has one, else its list row and
    /// the follower's status), lets go of those that left, and gives each session its PR for the bar and its scope
    /// for the references. Cheap: the service does work only for what changed.
    pub(super) fn sync_prs(&mut self, cx: &mut Context<Self>) {
        self.sync_pr_panels(cx);
        if !self.prs_ready() {
            self.prs.told.clear();
            self.clear_pr_sessions(cx);
            return;
        }
        let focused = self.shown_session().or(self.tabs.get(self.active).and_then(|t| t.last_session));
        let service = self.prs.service.clone();
        let mut told = BTreeSet::new();
        let mut repos: Vec<Repo> = Vec::new();
        let mut marks: Vec<(SessionKey, Option<PrMark>)> = Vec::new();
        let mut places: BTreeMap<SessionKey, (Option<Repo>, PathBuf)> = BTreeMap::new();
        for (&key, view) in &self.sessions {
            let s = view.read(cx);
            let Some(pk) = self.pr_key(key, cx) else {
                marks.push((key, None));
                continue;
            };
            let st = &s.agent().status;
            let row = self.roster.local.iter().find(|r| r.id == pk);
            let repo = st.repo.as_deref().or(row.and_then(|r| r.repo.as_ref())).map(Repo::from);
            let links = match row {
                Some(r) if st.pr_links.is_empty() => r.prs.clone(),
                _ => st.pr_links.clone(),
            };
            let git = st.git.as_ref();
            let input = SessionPrInput {
                repo: repo.clone(),
                branch: git.and_then(|g| g.branch.clone()),
                ahead: git.map(|g| g.ahead),
                links,
                focused: Some(key) == focused,
            };
            service.watch(&pk, input);
            repos.extend(repo.clone());
            places.insert(key, (repo, s.cwd().to_path_buf()));
            marks.push((key, service.snapshot(&pk).as_ref().and_then(PrMark::of)));
            told.insert(pk);
        }
        // The agents no tile shows: what the list and the profile's follower know of them.
        let observers = self.hub.read(cx).watch().read(cx);
        for r in &self.roster.local {
            if told.contains(&r.id) {
                continue;
            }
            let facts = observers.status(&r.id);
            let repo = facts.as_ref().and_then(|f| f.repo.as_deref()).or(r.repo.as_ref()).map(Repo::from);
            let links = match &facts {
                Some(f) if !f.pr_links.is_empty() => f.pr_links.clone(),
                _ => r.prs.clone(),
            };
            let input = SessionPrInput {
                repo: repo.clone(),
                branch: facts.as_ref().and_then(|f| f.branch.clone()),
                ahead: facts.as_ref().and_then(|f| f.ahead),
                links,
                focused: false,
            };
            service.watch(&r.id, input);
            repos.extend(repo);
            told.insert(r.id.clone());
        }
        for gone in self.prs.told.difference(&told) {
            service.unwatch(gone);
        }
        self.prs.told = told;
        service.set_known_repos(&repos);
        self.prs.scopes.retain(|k, _| {
            if places.contains_key(k) {
                return true;
            }
            if let Some(view) = self.sessions.get(k) {
                view.update(cx, |v, cx| v.set_refs(None, cx));
            }
            false
        });
        for (key, (repo, dir)) in places {
            let Some(view) = self.sessions.get(&key).cloned() else { continue };
            match self.prs.scopes.get(&key) {
                Some(scope) => {
                    if scope.session_repo() != repo || scope.dir().as_deref() != Some(dir.as_path()) {
                        scope.set_session(repo, Some(dir));
                        view.update(cx, |v, cx| v.rescoped(cx));
                    }
                }
                None => {
                    let scope = service.scope(repo, Some(dir));
                    self.prs.scopes.insert(key, scope.clone());
                    let source: Arc<dyn RefSource> = scope;
                    view.update(cx, |v, cx| v.set_refs(Some(source), cx));
                }
            }
        }
        for (key, mark) in marks {
            if let Some(view) = self.sessions.get(&key) {
                view.update(cx, |v, cx| v.set_pr(mark, cx));
            }
        }
    }
}
