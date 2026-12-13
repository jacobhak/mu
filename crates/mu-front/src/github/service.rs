//! The PR service: one worker thread per front-end process that reads pull requests and references from GitHub, and a
//! handle the UI reads without blocking. The worker's pass (`pump`) takes the time as an argument, so tests drive it.
use super::linker::{RefInfo, RefKey, RefKind, RefSource, RefState};
use super::state::{Availability, Core, PrNotice, SessionPrInput, SessionPrs, commit_info};
use crate::limits;
use mu_github::{Client, Error, PrSummary, Repo, Resolved, Token};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::watch;

/// What the worker asks GitHub and git; the real one is `Client`.
pub(crate) trait Backend {
    fn rate_limited_for(&self) -> Option<Duration>;
    async fn prs_for_heads(&self, repo: &Repo, branches: &[String])
    -> mu_github::Result<Vec<(String, Vec<PrSummary>)>>;
    async fn prs(&self, repo: &Repo, numbers: &[u64]) -> mu_github::Result<Vec<Option<PrSummary>>>;
    async fn resolve_refs(&self, refs: &[(Repo, u64)]) -> mu_github::Result<Vec<Resolved>>;
    /// Whether `sha` names a commit in the repository at `dir`; `None` when git could not say.
    async fn commit_exists(&self, dir: &Path, sha: &str) -> Option<bool> {
        let rev = format!("{sha}^{{commit}}");
        match mu_base::git::git(dir, &["cat-file", "-e", &rev], None).await {
            Ok(_) => Some(true),
            Err(mu_base::git::GitError::Failed(_)) => Some(false),
            Err(_) => None,
        }
    }
}

impl Backend for Client {
    fn rate_limited_for(&self) -> Option<Duration> {
        Client::rate_limited_for(self)
    }

    async fn prs_for_heads(
        &self,
        repo: &Repo,
        branches: &[String],
    ) -> mu_github::Result<Vec<(String, Vec<PrSummary>)>> {
        Client::prs_for_heads(self, repo, branches).await
    }

    async fn prs(&self, repo: &Repo, numbers: &[u64]) -> mu_github::Result<Vec<Option<PrSummary>>> {
        Client::prs(self, repo, numbers).await
    }

    async fn resolve_refs(&self, refs: &[(Repo, u64)]) -> mu_github::Result<Vec<Resolved>> {
        Client::resolve_refs(self, refs).await
    }
}

fn lower(r: &Repo) -> Repo {
    Repo { host: r.host.to_ascii_lowercase(), owner: r.owner.to_ascii_lowercase(), name: r.name.to_ascii_lowercase() }
}

fn same_pr(a: &PrSummary, b: &PrSummary) -> bool {
    a.number == b.number && a.repo.same_as(&b.repo)
}

fn push_group<T: PartialEq>(groups: &mut Vec<(Repo, Vec<T>)>, repo: &Repo, item: T) {
    let repo = lower(repo);
    match groups.iter_mut().find(|(r, _)| *r == repo) {
        Some((_, v)) if v.contains(&item) => {}
        Some((_, v)) => v.push(item),
        None => groups.push((repo, vec![item])),
    }
}

/// One pass of the worker: resolves queued references, refreshes the sessions that are due, and says how long until
/// the next thing is due (`None`: nothing is, until something is watched or asked for).
pub(crate) async fn pump<B: Backend>(core: &Core, b: &B, now: Instant) -> Option<Duration> {
    if core.availability() != Availability::Ready {
        return None;
    }
    if let Some(wait) = b.rate_limited_for() {
        return Some(wait);
    }
    let refs = core.take_refs();
    if !refs.is_empty() {
        resolve(core, b, refs, now).await;
    }
    let due = core.take_due(now);
    if !due.is_empty() {
        poll(core, b, due, now).await;
    }
    core.next_wake(now)
}

/// How long to wait before asking again after `e`.
fn wait_after(e: &Error) -> Duration {
    match e {
        Error::RateLimited { retry_after } => *retry_after,
        _ => limits::REF_RETRY,
    }
}

/// A token GitHub refused turns PR features off until a new one is found.
fn note_failure(e: &Error, core: &Core) {
    if matches!(e, Error::Unauthorized) {
        core.set_availability(Availability::NoToken);
    }
}

async fn resolve<B: Backend>(core: &Core, b: &B, keys: Vec<RefKey>, now: Instant) {
    let numbers: Vec<(RefKey, Repo, u64)> = keys
        .iter()
        .filter_map(|k| match k {
            RefKey::Number { repo, n } => Some((k.clone(), repo.clone(), *n)),
            RefKey::Sha { .. } => None,
        })
        .collect();
    if !numbers.is_empty() {
        let asked: Vec<(Repo, u64)> = numbers.iter().map(|(_, r, n)| (r.clone(), *n)).collect();
        match b.resolve_refs(&asked).await {
            Ok(found) if found.len() == numbers.len() => {
                for ((key, ..), r) in numbers.into_iter().zip(found) {
                    let state = match r {
                        Resolved::Pr(p) => {
                            RefState::Resolved(RefInfo { kind: RefKind::Pr(p.state), title: p.title, url: p.url })
                        }
                        Resolved::Issue(i) => {
                            RefState::Resolved(RefInfo { kind: RefKind::Issue(i.state), title: i.title, url: i.url })
                        }
                        Resolved::Missing => RefState::Missing,
                    };
                    core.set_ref(key, state, now);
                }
            }
            Ok(_) => {
                core.fail_refs(&numbers.iter().map(|(k, ..)| k.clone()).collect::<Vec<_>>(), limits::REF_RETRY, now)
            }
            Err(e) => {
                note_failure(&e, core);
                let wait = wait_after(&e);
                core.fail_refs(&numbers.iter().map(|(k, ..)| k.clone()).collect::<Vec<_>>(), wait, now);
            }
        }
    }
    for k in keys {
        let RefKey::Sha { dir, repo, sha } = &k else { continue };
        match b.commit_exists(dir, sha).await {
            Some(true) => core.set_ref(k.clone(), commit_info(repo, sha), now),
            Some(false) => core.set_ref(k.clone(), RefState::Missing, now),
            None => core.fail_refs(std::slice::from_ref(&k), limits::REF_RETRY, now),
        }
    }
}

async fn poll<B: Backend>(core: &Core, b: &B, due: Vec<(String, SessionPrInput)>, now: Instant) {
    let mut heads: Vec<(Repo, Vec<String>)> = Vec::new();
    let mut numbers: Vec<(Repo, Vec<u64>)> = Vec::new();
    let links = |input: &SessionPrInput| -> Vec<(Repo, u64)> {
        input
            .links
            .iter()
            .map(|l| (Repo { host: l.host.clone(), owner: l.owner.clone(), name: l.name.clone() }, l.number))
            .filter(|(r, _)| r.is_github_com())
            .collect()
    };
    let head_of = |input: &SessionPrInput| -> Option<(Repo, String)> {
        Some((input.repo.clone().filter(Repo::is_github_com)?, input.branch.clone()?))
    };
    for (_, input) in &due {
        if let Some((r, br)) = head_of(input) {
            push_group(&mut heads, &r, br);
        }
        for (r, n) in links(input) {
            push_group(&mut numbers, &r, n);
        }
    }
    let mut by_head: HashMap<(Repo, String), Vec<PrSummary>> = HashMap::new();
    let mut by_number: HashMap<(Repo, u64), Option<PrSummary>> = HashMap::new();
    let mut failed_heads: Vec<Repo> = Vec::new();
    let mut failed_numbers: Vec<Repo> = Vec::new();
    for (repo, branches) in &heads {
        match b.prs_for_heads(repo, branches).await {
            Ok(found) => by_head.extend(found.into_iter().map(|(br, p)| ((repo.clone(), br), p))),
            Err(e) => {
                note_failure(&e, core);
                failed_heads.push(repo.clone());
            }
        }
    }
    for (repo, nums) in &numbers {
        match b.prs(repo, nums).await {
            Ok(found) if found.len() == nums.len() => {
                by_number.extend(nums.iter().map(|n| (repo.clone(), *n)).zip(found))
            }
            Ok(_) => failed_numbers.push(repo.clone()),
            Err(e) => {
                note_failure(&e, core);
                failed_numbers.push(repo.clone());
            }
        }
    }
    for (key, input) in due {
        let mut prs: Vec<PrSummary> = Vec::new();
        let mut ok = true;
        for (r, n) in links(&input) {
            let r = lower(&r);
            ok &= !failed_numbers.contains(&r);
            if let Some(Some(p)) = by_number.get(&(r, n)) {
                prs.push(p.clone());
            }
        }
        if let Some((r, br)) = head_of(&input) {
            let r = lower(&r);
            ok &= !failed_heads.contains(&r);
            for p in by_head.get(&(r, br)).into_iter().flatten() {
                if !prs.iter().any(|q| same_pr(p, q)) {
                    prs.push(p.clone());
                }
            }
        }
        core.finish(&key, ok.then_some(prs), now);
    }
}

/// The handle a front end holds. Dropping it stops the worker.
pub struct PrService {
    core: Arc<Core>,
    closed: Arc<AtomicBool>,
    /// The worker's client, once it found a token.
    client: Arc<Mutex<Option<Client>>>,
}

impl PrService {
    /// Starts the worker unless `enabled` is false (`[github] enabled`). The token is looked for on the worker, so
    /// this never blocks; until it is found `available()` is `NoToken`, and it is looked for again (at most once per
    /// `limits::TOKEN_RETRY`) when something asks for work.
    pub fn start(enabled: bool) -> PrService {
        let core = Arc::new(Core::new(if enabled { Availability::NoToken } else { Availability::Disabled }));
        let closed = Arc::new(AtomicBool::new(false));
        let shared: Arc<Mutex<Option<Client>>> = Arc::default();
        if enabled {
            let (c, stop, shared) = (core.clone(), closed.clone(), shared.clone());
            let _ = std::thread::Builder::new().name("mu-github".into()).spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
                rt.block_on(async {
                    while !stop.load(Ordering::Relaxed) {
                        if c.token_due(Instant::now())
                            && let Some(client) = Token::discover().await.and_then(|t| Client::new(t).ok())
                        {
                            *shared.lock().unwrap_or_else(PoisonError::into_inner) = Some(client.clone());
                            c.set_availability(Availability::Ready);
                            serve(&c, &client, &stop).await;
                            *shared.lock().unwrap_or_else(PoisonError::into_inner) = None;
                            c.token_failed(Instant::now());
                        }
                        if stop.load(Ordering::Relaxed) {
                            break;
                        }
                        c.wake.notified().await;
                    }
                });
            });
        }
        PrService { core, closed, client: shared }
    }

    /// A service that does nothing, for tests and front ends that have none.
    pub fn disabled() -> PrService {
        PrService {
            core: Arc::new(Core::new(Availability::Disabled)),
            closed: Arc::new(AtomicBool::new(true)),
            client: Arc::default(),
        }
    }

    /// A service with no worker, `Ready`, whose answers are set by hand (`set_prs`, `set_ref`): the front ends'
    /// tests and scenes drive their views with it.
    pub fn fixed() -> PrService {
        PrService {
            core: Arc::new(Core::new(Availability::Ready)),
            closed: Arc::new(AtomicBool::new(true)),
            client: Arc::default(),
        }
    }

    /// `fixed`, with `client` for the calls a front end makes (`run`).
    pub fn fixed_with(client: Client) -> PrService {
        let s = Self::fixed();
        *s.client.lock().unwrap_or_else(PoisonError::into_inner) = Some(client);
        s
    }

    /// Runs `call` with the service's client on a thread of its own and a runtime of its own, so a front end's UI
    /// thread never waits on GitHub. The receiver gives the result; it errs when the thread could not start. `None`
    /// when there is no client (no token).
    pub fn run<T, F, Fut>(&self, call: F) -> Option<tokio::sync::oneshot::Receiver<T>>
    where
        T: Send + 'static,
        F: FnOnce(Client) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = T>,
    {
        let Some(client) = self.client.lock().unwrap_or_else(PoisonError::into_inner).clone() else {
            self.core.ask_token();
            return None;
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        std::thread::Builder::new()
            .name("mu-github-call".into())
            .spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
                // The receiver is gone when the view that asked was closed: nobody wants the result.
                drop(tx.send(rt.block_on(call(client))));
            })
            .ok()?;
        Some(rx)
    }

    pub fn search_open_prs(&self) -> Option<tokio::sync::oneshot::Receiver<mu_github::Result<[Vec<PrSummary>; 2]>>> {
        self.run(|client| async move { client.search_open_prs(limits::PR_SEARCH_LIMIT).await })
    }

    /// Asks for the session `key`'s PRs again at the next pass, as after an action changed them.
    pub fn refresh(&self, key: &str) {
        self.core.refresh(key, Instant::now());
    }

    /// Makes `prs` the PRs of the session `key` as if `input` had been read from GitHub.
    pub fn set_prs(&self, key: &str, input: SessionPrInput, prs: Vec<PrSummary>) {
        let now = Instant::now();
        self.core.watch(key, input, now);
        self.core.finish(key, Some(prs), now);
    }

    /// Makes `state` what is known of the reference `key`.
    pub fn set_ref(&self, key: RefKey, state: RefState) {
        self.core.set_ref(key, state, Instant::now());
    }

    pub fn available(&self) -> Availability {
        self.core.availability()
    }

    /// Tells the service about a session; call as often as the front end draws, only changes cause work. A focus
    /// gained, a push (`ahead` fell), or a new branch, repo or link has it refreshed at once.
    pub fn watch(&self, key: &str, input: SessionPrInput) {
        self.core.watch(key, input, Instant::now());
    }

    pub fn unwatch(&self, key: &str) {
        self.core.unwatch(key);
    }

    /// `None` until the session's PRs have been read (or when it is not watched); then possibly empty.
    pub fn snapshot(&self, key: &str) -> Option<SessionPrs> {
        self.core.snapshot(key)
    }

    /// Drains pending transitions grouped by session key.
    pub fn take_notices(&self) -> Vec<(String, std::collections::VecDeque<PrNotice>)> {
        self.core.take_notices()
    }

    /// Counts up whenever a snapshot or a reference changed: wait on it to know when to redraw.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.core.changes()
    }

    /// Repositories seen as session remotes, for `repo#12`; watched sessions add theirs.
    pub fn set_known_repos(&self, repos: &[Repo]) {
        self.core.set_known_repos(repos);
    }

    /// A reference source bound to a session's repository and directory, for the linker and for layout.
    pub fn scope(&self, repo: Option<Repo>, dir: Option<PathBuf>) -> Arc<RefScope> {
        Arc::new(RefScope { core: self.core.clone(), session: Mutex::new((repo, dir)) })
    }
}

impl Drop for PrService {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Relaxed);
        self.core.wake.notify_one();
    }
}

async fn serve<B: Backend>(core: &Core, b: &B, closed: &AtomicBool) {
    while !closed.load(Ordering::Relaxed) && core.availability() == Availability::Ready {
        let wait = pump(core, b, Instant::now()).await;
        match wait {
            Some(d) if d.is_zero() => {}
            Some(d) => {
                tokio::select! {
                    () = core.wake.notified() => {}
                    () = tokio::time::sleep(d) => {}
                }
            }
            None => core.wake.notified().await,
        }
    }
}

/// What a front end lays text out against: the session's repo and directory, and the service's references.
pub struct RefScope {
    core: Arc<Core>,
    session: Mutex<(Option<Repo>, Option<PathBuf>)>,
}

impl RefScope {
    /// The scope follows the session in front.
    pub fn set_session(&self, repo: Option<Repo>, dir: Option<PathBuf>) {
        *self.session.lock().unwrap_or_else(PoisonError::into_inner) = (repo, dir);
    }
}

impl RefSource for RefScope {
    fn session_repo(&self) -> Option<Repo> {
        self.session.lock().unwrap_or_else(PoisonError::into_inner).0.clone()
    }

    fn known_repos(&self) -> Vec<Repo> {
        self.core.known_repos()
    }

    fn dir(&self) -> Option<PathBuf> {
        self.session.lock().unwrap_or_else(PoisonError::into_inner).1.clone()
    }

    fn lookup(&self, key: &RefKey) -> RefState {
        self.core.lookup(key, Instant::now())
    }
}
