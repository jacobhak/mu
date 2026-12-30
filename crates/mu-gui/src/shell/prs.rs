//! The pull requests of the sessions the window shows. Each window's PR service follows its current profile:
//! its config enables the worker, and its roster and tiles supply the inputs.
use super::*;
use crate::pr_panel::{Command as PrCommand, PrEvent, Source};
use crate::ux::Note;
use crate::views::pr::{PrMark, pulls};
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
    pub fn start_prs(&mut self, enabled: bool, window: &mut Window, cx: &mut Context<Self>) {
        if enabled != (self.prs.service.available() != Availability::Disabled) {
            self.use_prs(PrService::start(enabled), window, cx);
        }
    }

    /// Takes `service` as the PR service, and redraws what it changes as it learns.
    pub(crate) fn use_prs(&mut self, service: PrService, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_pr_sessions(cx);
        let service = Arc::new(service);
        // A service that is off never changes: there is nothing to wait for.
        let task = (service.available() != Availability::Disabled).then(|| {
            let mut changes = service.changes();
            cx.spawn_in(window, async move |this, cx| {
                while changes.changed().await.is_ok() {
                    if this.update_in(cx, |this, window, cx| this.prs_changed(window, cx)).is_err() {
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
    fn prs_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.post_pr_notices(window, cx);
        self.sync_prs(cx);
        self.push_listing(cx);
        for view in self.sessions.values() {
            view.update(cx, |v, cx| v.refs_changed(cx));
        }
    }

    fn post_pr_notices(&self, window: &mut Window, cx: &Context<Self>) {
        let pending = self.prs.service.take_notices();
        if pending.is_empty() || !self.prs_ready() {
            return;
        }
        let focused = window.is_window_active();
        let visible = self.visible_sessions();
        for (row, notices) in pending {
            let (title, host, visible, catching_up) = if let Some(key) = self.session_of_row(&row, cx) {
                let session = self.sessions[&key].read(cx);
                (session.title(), session.host_name().to_string(), visible.contains(&key), session.catching_up())
            } else {
                if !self.roster.local.iter().any(|r| r.id == row)
                    || crate::windows::showing(cx, &self.home, &row, cx.entity_id()).is_some()
                    || crate::windows::last_on(cx, &self.home)
                        .is_some_and(|entry| entry.shell().is_some_and(|shell| shell.entity_id() != cx.entity_id()))
                {
                    continue;
                }
                (self.row_title(&row), "local".into(), false, false)
            };
            let seen = Seen { focused, visible, catching_up };
            for notice in notices {
                let click = notify::Click::Pr {
                    row: row.clone(),
                    pr: (notice.repo, notice.number),
                    profile_generation: self.profile_generation,
                };
                let event =
                    Event { kind: notice.kind, title: title.clone(), host: host.clone(), detail: notice.detail };
                self.notifier.handle_target(click, &event, seen);
            }
        }
    }

    pub(super) fn open_notified_pr(&mut self, row: &str, pr: (Repo, u64), window: &mut Window, cx: &mut Context<Self>) {
        let session = match self.session_of_row(row, cx) {
            Some(session) => session,
            None => {
                if let Some((entry, _)) = crate::windows::showing(cx, &self.home, row, cx.entity_id())
                    && let Some(shell) = entry.shell()
                {
                    ux::gone::window(&entry.handle, cx, |_, window, cx| {
                        shell.update(cx, |s, cx| s.open_notified_pr(row, pr, window, cx));
                    });
                    return;
                }
                let Some(session) = self.attach_row(row, window, cx) else { return };
                session
            }
        };
        window.activate_window();
        self.open_session(session, Some(OpenSession::Tab), window, cx);
        self.float = None;
        self.float_saw_request = false;
        let tab = self.tab_mut();
        tab.zoom = None;
        tab.last_session = Some(session);
        let (repo, number) = pr;
        let target = mu_base::prlink::PrTarget { host: repo.host, owner: repo.owner, name: repo.name, number };
        self.open_pinned_pr(session, target, window, cx);
    }

    /// The key the service knows a session's agent by: the same as its list row's.
    fn pr_key(&self, key: SessionKey, cx: &App) -> Option<String> {
        let view = self.sessions.get(&key)?;
        view.read(cx).row_key().or_else(|| self.opened.get(&key).cloned())
    }

    /// The session's PR as the list says it, once PR features are on and it has one.
    pub(super) fn pr_mark(&self, key: &str) -> Option<PrMark> {
        if !self.prs_ready() {
            return None;
        }
        self.prs.service.snapshot(key).as_ref().and_then(PrMark::of)
    }

    /// Targets the focused PR view, or reveals the panel for the session shown by the focused tile.
    pub(super) fn show_pr(&mut self) -> Result<ViewKind, Refusal> {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return Err(Refusal::new("Open a session tile first to show its pull request."));
        };
        if let Some(kind @ ViewKind::Pr { .. }) = tab.focused_view() {
            return Ok(kind.clone());
        }
        let session = tab
            .focused_tile()
            .and_then(|i| tab.tiles.get(&i))
            .and_then(ViewKind::session)
            .or(tab.last_session)
            .ok_or_else(|| Refusal::new("Focus a session tile first to show its pull request."))?;
        tab.show_pr(session);
        Ok(ViewKind::Pr { session })
    }

    pub(super) fn open_pinned_pr(
        &mut self,
        session: SessionKey,
        pr: mu_base::prlink::PrTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let repo = Repo { host: pr.host, owner: pr.owner, name: pr.name };
        self.tab_mut().show_pr(session);
        self.tab_mut().pr_pin = Some(session);
        self.tab_mut().set_focus(Focus::Bar(Side::Right));
        self.float = None;
        self.float_saw_request = false;
        self.after_change(window, cx);
        if let Some(panel) =
            self.views.iter().find(|h| h.kind == (ViewKind::Pr { session })).and_then(|h| h.view.read(cx).pr_panel())
        {
            panel.update(cx, |p, cx| p.pin(Some((repo, pr.number)), cx));
        }
    }

    pub(super) fn run_pr_action(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(cmd) = keys::pr_command(name).or_else(|| keys::pr_write_command(name)) else { return false };
        // Activation is local to the panel's keyboard cursor; it must not open another panel.
        if matches!(cmd, PrCommand::Activate)
            || (keys::pr_write_command(name).is_none()
                && self
                    .views
                    .iter()
                    .any(|held| held.view.read(cx).pr_panel().is_some_and(|p| p.read(cx).pr_text_focused(window, cx))))
        {
            return false;
        }
        self.note = None;
        match self.show_pr() {
            Ok(kind) => {
                self.after_change(window, cx);
                let panel = self.views.iter().find(|h| h.kind == kind).and_then(|h| h.view.read(cx).pr_panel());
                if let Some(panel) = panel {
                    panel.update(cx, |p, cx| {
                        p.command(cmd, window, cx);
                    });
                } else {
                    self.note = Some("The pull request panel could not be opened.".into());
                    cx.notify();
                }
            }
            Err(why) => {
                self.note = Some(why.to_string().into());
                cx.notify();
            }
        }
        true
    }

    /// Each PR panel reads the PR of the session it follows.
    fn sync_pr_panels(&self, cx: &mut Context<Self>) {
        for h in &self.views {
            let ViewKind::Pr { session } = h.kind else { continue };
            let source =
                self.prs_ready().then(|| Source { service: self.prs.service.clone(), key: self.pr_key(session, cx) });
            h.view.update(cx, |v, cx| v.set_pr_source(source, cx));
        }
    }

    pub(super) fn pr_review_updated(&self, session: SessionKey, detail: &mu_github::PrDetail, cx: &mut Context<Self>) {
        for h in self.views.iter().filter(|h| h.kind == (ViewKind::Pr { session })) {
            if let Some(panel) = h.view.read(cx).pr_panel() {
                panel.update(cx, |p, cx| p.review_updated(detail, cx));
            }
        }
    }

    /// Updates the menu or routes a prompt to an agent and tells the panel who got it.
    pub(super) fn pr_event(&mut self, session: SessionKey, ev: PrEvent, window: &mut Window, cx: &mut Context<Self>) {
        let note = match ev {
            PrEvent::DismissPanel => {
                self.tab_mut().toggle_pr(session);
                self.after_change(window, cx);
                return;
            }
            PrEvent::Files { repo, detail, target } => {
                self.open_pr_diff(session, repo, detail, target, window, cx);
                return;
            }
            PrEvent::PinChanged(pinned) => {
                for tab in &mut self.tabs {
                    if tab.views().any(|k| *k == (ViewKind::Pr { session })) {
                        tab.pr_pin = if pinned { Some(session) } else { None };
                    }
                }
                return;
            }
            PrEvent::MergeOptionsChanged => {
                self.sync_menus(window, cx);
                return;
            }
            PrEvent::Send(prompt) => self.tell_session(session, &prompt, window, cx),
            PrEvent::Rebase { prompt, repo, number, head } => match self.pr_owner(&repo, number, &head, cx) {
                Some(Owner::Tile(key)) => self.tell_session(key, &prompt, window, cx),
                Some(Owner::Row(id)) => {
                    let title = self.row_title(&id);
                    self.open_agent(&id, Some(prompt), window, cx);
                    Note::info(format!("Opened {title} with the message in its composer, unsent"))
                }
                None => self.tell_session(session, &prompt, window, cx),
            },
        };
        for h in self.views.iter().filter(|h| h.kind == (ViewKind::Pr { session })) {
            h.view.update(cx, |v, cx| v.pr_told(note.clone(), cx));
        }
        self.after_change(window, cx);
    }

    fn open_pr_diff(
        &mut self,
        session: SessionKey,
        repo: Repo,
        detail: Arc<mu_github::PrDetail>,
        target: Option<crate::pr_panel::FileTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let kind = ViewKind::PrDiff { session };
        let tab = self.tab_mut();
        tab.show_pr(session);
        let existing = tab.tiles.iter().find_map(|(&id, view)| (*view == kind).then_some(id));
        if let Some(id) = existing {
            tab.set_focus(Focus::Tile(id));
            tab.zoom = Some(id);
        } else {
            tab.zoom = tab.split(Some(Axis::Col), kind.clone());
        }
        self.ensure_views(window, cx);
        if let Some(held) = self.views.iter().find(|h| h.kind == kind) {
            let reuse = held.view.read(cx).pr_diff().filter(|diff| {
                let d = diff.read(cx);
                d.is_same_pr(&repo, detail.summary.number)
            });
            if let Some(diff) = reuse {
                if let Some(target) = target {
                    diff.update(cx, |d, cx| d.focus_target(target, cx));
                }
            } else {
                let (service, theme) = (self.prs.service.clone(), self.theme.clone());
                let diff = cx.new(|cx| {
                    let mut diff = crate::pr_diff::PrDiff::new(service, repo, Arc::unwrap_or_clone(detail), theme, cx);
                    if let Some(target) = target {
                        diff.focus_target(target, cx);
                    }
                    diff
                });
                held.view.update(cx, |v, cx| v.set_pr_diff(diff, cx));
            }
        }
        self.after_change(window, cx);
    }

    pub(super) fn run_pr_diff_action(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        use mu_front::keymap::Action;
        let Some(action) = Action::from_id("pr_diff", name).or_else(|| Action::from_id("pr_diff_write", name)) else {
            return false;
        };
        let Some(kind @ ViewKind::PrDiff { .. }) = self.tab().focused_view() else {
            self.note = Some("Focus the PR diff tile first.".into());
            cx.notify();
            return true;
        };
        if let Some(diff) = self.views.iter().find(|h| &h.kind == kind).and_then(|h| h.view.read(cx).pr_diff()) {
            if action.bind().ctx == "pr_diff" && diff.read(cx).writing_focused(window, cx) {
                return false;
            }
            if action == Action::PrDiffClose {
                self.note = self.close_focused().err().map(|why| why.to_string().into());
                self.after_change(window, cx);
            } else {
                diff.update(cx, |diff, cx| diff.action(action, window, cx));
            }
        }
        true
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

    pub(super) fn pulls_view(&self, cx: &App) -> Option<Entity<pulls::Pulls>> {
        self.views.iter().find(|h| h.kind == ViewKind::PullRequests)?.view.read(cx).pulls()
    }

    fn sync_pr_search(&self, cx: &mut Context<Self>) {
        let Some(view) = self.pulls_view(cx) else { return };
        let visible = self
            .tabs
            .get(self.active)
            .is_some_and(|tab| tab.rects().iter().any(|(id, _)| tab.kind(*id) == Some(&ViewKind::PullRequests)));
        view.update(cx, |p, cx| p.source(self.prs.service.clone(), visible, cx));
        if visible {
            self.sync_pull_owners(&view, cx);
        }
    }

    fn sync_pull_owners(&self, view: &Entity<pulls::Pulls>, cx: &mut Context<Self>) {
        let names = view.read(cx).rows().each_ref().map(|group| {
            group
                .iter()
                .map(|row| {
                    let p = &row.pr;
                    match self.pr_owner(&p.repo, p.number, &p.head_ref, cx)? {
                        Owner::Tile(key) => self.sessions.get(&key).map(|v| v.read(cx).title().to_string()),
                        Owner::Row(id) => Some(self.row_title(&id)),
                    }
                })
                .collect()
        });
        view.update(cx, |p, cx| p.owners(names, cx));
    }

    pub(super) fn pulls_event(&mut self, ev: &pulls::Event, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            pulls::Event::Results => {
                if let Some(view) = self.pulls_view(cx) {
                    self.sync_pull_owners(&view, cx);
                }
            }
            pulls::Event::Files(p) => {
                let session = match self.pr_owner(&p.repo, p.number, &p.head_ref, cx) {
                    Some(Owner::Tile(key)) => key,
                    _ => super::UNOWNED_PR,
                };
                let repo = p.repo.clone();
                let number = p.number;
                if let Some(rx) = crate::pr_act::detail(&self.prs.service, repo.clone(), number) {
                    cx.spawn_in(window, async move |this, cx| {
                        let got = rx.await;
                        crate::ux::gone::update_in(&this, cx, |this, window, cx| match got {
                            Ok(Ok(detail)) => {
                                this.open_pr_diff(session, repo, Arc::new(detail), None, window, cx);
                            }
                            Ok(Err(err)) => {
                                if let Some(view) = this.pulls_view(cx) {
                                    let note = Note::error(crate::ux::copy::sentence(&err.to_string()).into_owned());
                                    view.update(cx, |p, cx| p.set_note(note, cx));
                                }
                            }
                            Err(err) => {
                                if let Some(view) = this.pulls_view(cx) {
                                    view.update(cx, |p, cx| {
                                        p.set_note(Note::error(format!("GitHub did not answer: {err}")), cx)
                                    });
                                }
                            }
                        });
                    })
                    .detach();
                }
            }
            pulls::Event::Open(p) => match self.pr_owner(&p.repo, p.number, &p.head_ref, cx) {
                Some(Owner::Tile(key)) => {
                    self.open_session(key, Some(OpenSession::Tab), window, cx);
                    self.after_change(window, cx);
                }
                Some(Owner::Row(id)) => self.open_agent_as(&id, None, Some(OpenSession::Tab), window, cx),
                None => {
                    let target = mu_base::prlink::PrTarget {
                        host: p.repo.host.clone(),
                        owner: p.repo.owner.clone(),
                        name: p.repo.name.clone(),
                        number: p.number,
                    };
                    self.open_pinned_pr(super::UNOWNED_PR, target, window, cx);
                }
            },
        }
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
        self.sync_pr_search(cx);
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
