//! What the PR service knows and when it next needs to ask: watched sessions, their pull requests, and the
//! references that were looked at. A plain state machine behind a lock; every time-dependent step takes `now`.
use super::linker::{RefInfo, RefKey, RefKind, RefState};
use crate::limits;
use mu_base::config::NotifyKind;
use mu_base::prlink::PrLink;
use mu_github::{
    ChecksRollup, Mergeable, PrState, PrSummary, Repo, ReviewDecision, StackEntry, badge_state, current_pr,
    derive_stacks,
};
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::sync::{Notify, watch};

/// Whether PR features show at all. `NoToken` is also what it is until a token has been looked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Availability {
    Ready,
    NoToken,
    /// `[github] enabled = false`.
    Disabled,
}

/// What the front end knows about a session that decides which PRs are its own.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionPrInput {
    /// The session's origin repository.
    pub repo: Option<Repo>,
    pub branch: Option<String>,
    /// Commits ahead of the upstream: a drop means a push.
    pub ahead: Option<u32>,
    /// PRs the session is linked to.
    pub links: Vec<PrLink>,
    /// Whether the session is the one in front of the user.
    pub focused: bool,
}

/// A PR in the session's pull request list (stacked PRs are indented by `depth`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StackRow {
    pub repo: Repo,
    pub number: u64,
    pub show_repo: bool,
    pub title: String,
    pub state: PrState,
    pub mergeable: Mergeable,
    pub checks: ChecksRollup,
    pub review: ReviewDecision,
    pub head: String,
    pub base: String,
    pub depth: usize,
    pub current: bool,
}

/// A session's pull requests: the linked ones and the open ones of its branch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionPrs {
    pub prs: Vec<PrSummary>,
    /// Index into `prs` of the one to feature.
    pub current: Option<usize>,
    /// The one state the set shows.
    pub badge: Option<PrState>,
    /// Chains of more than one PR (a stack), root first.
    pub stacks: Vec<Vec<StackEntry>>,
}

impl SessionPrs {
    pub fn new(prs: Vec<PrSummary>) -> Self {
        let current = current_pr(&prs);
        let badge = badge_state(&prs);
        let stacks = derive_stacks(&prs).into_iter().filter(|c| c.len() > 1).collect();
        Self { prs, current, badge, stacks }
    }

    pub fn current(&self) -> Option<&PrSummary> {
        self.current.and_then(|i| self.prs.get(i))
    }

    /// The stack `prs[index]` belongs to, if it is in a chain of more than one PR.
    pub fn stack_of(&self, index: usize) -> Option<&[StackEntry]> {
        self.stacks.iter().find(|s| s.iter().any(|e| e.index == index)).map(Vec::as_slice)
    }

    /// Rows for all PRs when there is more than one, and the active PR's stack, root first.
    pub fn stack_rows(&self, active: Option<usize>) -> (Vec<StackRow>, Vec<PrSummary>) {
        if self.prs.len() <= 1 {
            return (Vec::new(), Vec::new());
        }
        let mut chains = derive_stacks(&self.prs);
        chains.sort_by(|a, b| {
            let key = |c: &[StackEntry]| {
                let live = c.iter().any(|e| self.prs[e.index].state.is_live());
                let updated = c.iter().map(|e| self.prs[e.index].updated_at.as_str()).max().unwrap_or("");
                (live, updated)
            };
            key(b).cmp(&key(a)).then_with(|| {
                let pa = &self.prs[a[0].index];
                let pb = &self.prs[b[0].index];
                (&pa.repo.name, pa.number).cmp(&(&pb.repo.name, pb.number))
            })
        });
        let show_repo = self.prs.iter().any(|p| !p.repo.same_as(&self.prs[0].repo));
        let mut rows = Vec::with_capacity(self.prs.len());
        for chain in chains {
            for e in chain {
                let Some(p) = self.prs.get(e.index) else { continue };
                rows.push(StackRow {
                    repo: p.repo.clone(),
                    number: p.number,
                    show_repo,
                    title: p.title.clone(),
                    state: p.state,
                    mergeable: p.mergeable,
                    checks: p.checks,
                    review: p.review,
                    head: p.head_ref.clone(),
                    base: p.base_ref.clone(),
                    depth: e.depth,
                    current: active == Some(e.index),
                });
            }
        }
        let stack_prs = active
            .and_then(|i| self.stack_of(i))
            .map_or_else(Vec::new, |stack| stack.iter().filter_map(|e| self.prs.get(e.index)).cloned().collect());
        (rows, stack_prs)
    }

    /// The stack the current PR belongs to.
    pub fn current_stack(&self) -> Option<&[StackEntry]> {
        self.current.and_then(|c| self.stack_of(c))
    }

    /// How many other PRs the current one is stacked with; 0 when it is not in a stack.
    pub fn stack_extra(&self) -> usize {
        self.current_stack().map_or(0, |s| s.len() - 1)
    }

    /// Other PRs outside `current_stack()`: live ones when any PR is live, else all others.
    pub fn unstacked_extra(&self) -> usize {
        let Some(c) = self.current else { return 0 };
        let stack = self.current_stack();
        let any_live = self.prs.iter().any(|p| p.state.is_live());
        self.prs
            .iter()
            .enumerate()
            .filter(|(i, p)| {
                *i != c && stack.is_none_or(|s| !s.iter().any(|e| e.index == *i)) && (!any_live || p.state.is_live())
            })
            .count()
    }

    /// Total extra PRs for compact `+N` indicators: the current stack's other PRs plus `unstacked_extra()`.
    pub fn extra(&self) -> usize {
        self.stack_extra() + self.unstacked_extra()
    }

    /// Nothing can change any more: there are PRs and none is open or a draft.
    fn settled(&self) -> bool {
        !self.prs.is_empty() && self.prs.iter().all(|p| !p.state.is_live())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct PrNotice {
    pub kind: NotifyKind,
    pub detail: String,
    pub repo: Repo,
    pub number: u64,
}

fn pr_notices<'a>(old: &'a SessionPrs, new: &'a SessionPrs) -> impl Iterator<Item = PrNotice> + 'a {
    new.prs
        .iter()
        .flat_map(move |pr| {
            let before = old.prs.iter().find(|p| p.number == pr.number && p.repo.same_as(&pr.repo));
            let Some(before) = before else { return [None, None, None] };
            let checks = pr.state.is_live() && pr.checks == ChecksRollup::Failing && before.checks != pr.checks;
            let review = match pr.review {
                ReviewDecision::Approved => Some("approved"),
                ReviewDecision::ChangesRequested => Some("changes requested"),
                _ => None,
            };
            let detail = || format!("{}#{}", pr.repo.name, pr.number);
            let notice = |kind, detail| PrNotice { kind, detail, repo: pr.repo.clone(), number: pr.number };
            [
                checks.then(|| notice(NotifyKind::PrChecksFailed, detail())),
                review
                    .filter(|_| pr.state.is_live() && before.review != pr.review)
                    .map(|decision| notice(NotifyKind::PrReview, format!("{}: {decision}", detail()))),
                (pr.state == PrState::Merged && before.state != PrState::Merged)
                    .then(|| notice(NotifyKind::PrMerged, detail())),
            ]
        })
        .flatten()
}

struct Entry {
    input: SessionPrInput,
    prs: Option<SessionPrs>,
    notices: VecDeque<PrNotice>,
    /// When it is next asked for; `None` while a fetch is out or when it never is.
    next_due: Option<Instant>,
}

enum Slot {
    Pending,
    Retry(Instant),
    Done { state: RefState, at: Instant, refreshing: bool },
}

/// A map that forgets the least recently used entries past `cap`.
struct Lru<K, V> {
    map: HashMap<K, (V, u64)>,
    tick: u64,
    cap: usize,
}

impl<K: std::hash::Hash + Eq + Clone, V> Lru<K, V> {
    fn new(cap: usize) -> Self {
        Self { map: HashMap::new(), tick: 0, cap }
    }

    fn get_mut(&mut self, k: &K) -> Option<&mut V> {
        self.tick += 1;
        let t = self.tick;
        self.map.get_mut(k).map(|(v, at)| {
            *at = t;
            v
        })
    }

    fn insert(&mut self, k: K, v: V) {
        self.tick += 1;
        self.map.insert(k, (v, self.tick));
        if self.map.len() > self.cap {
            let mut ages: Vec<u64> = self.map.values().map(|(_, t)| *t).collect();
            ages.sort_unstable();
            let cut = ages[(self.cap / 4).max(1).min(ages.len() - 1)];
            self.map.retain(|_, (_, t)| *t >= cut);
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.map.len()
    }
}

struct Inner {
    avail: Availability,
    /// When the worker last looked for a token.
    token_tried: Option<Instant>,
    sessions: HashMap<String, Entry>,
    refs: Lru<RefKey, Slot>,
    queue: Vec<RefKey>,
    known: Vec<Repo>,
}

pub struct Core {
    inner: Mutex<Inner>,
    /// Wakes the worker: something is due now.
    pub(super) wake: Notify,
    gen_tx: watch::Sender<u64>,
}

fn same_links(a: &[PrLink], b: &[PrLink]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.same_pr(y))
}

impl Core {
    pub fn new(avail: Availability) -> Self {
        Self::with_cache(avail, limits::REF_CACHE)
    }

    pub(super) fn with_cache(avail: Availability, cache: usize) -> Self {
        let inner = Inner {
            avail,
            token_tried: None,
            sessions: HashMap::new(),
            refs: Lru::new(cache),
            queue: Vec::new(),
            known: Vec::new(),
        };
        Self { inner: Mutex::new(inner), wake: Notify::new(), gen_tx: watch::channel(0).0 }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn bump(&self) {
        self.gen_tx.send_modify(|g| *g += 1);
    }

    /// Changes whenever something a front end shows has changed.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.gen_tx.subscribe()
    }

    pub fn availability(&self) -> Availability {
        self.lock().avail
    }

    /// Whether the worker should look for a token now: there is none, and the last look was `TOKEN_RETRY` ago or
    /// never. Says yes at most once per that time.
    pub(super) fn token_due(&self, now: Instant) -> bool {
        let mut g = self.lock();
        let due = g.avail == Availability::NoToken
            && g.token_tried.is_none_or(|t| now.saturating_duration_since(t) >= limits::TOKEN_RETRY);
        if due {
            g.token_tried = Some(now);
        }
        due
    }

    /// The worker found its token unusable: the next look is `TOKEN_RETRY` from `now`.
    pub(super) fn token_failed(&self, now: Instant) {
        self.lock().token_tried = Some(now);
    }

    /// Someone asked for work while there is no token: wakes the worker to see whether it may look again.
    pub(super) fn ask_token(&self) {
        if self.lock().avail == Availability::NoToken {
            self.wake.notify_one();
        }
    }

    pub(super) fn set_availability(&self, a: Availability) {
        let changed = std::mem::replace(&mut self.lock().avail, a) != a;
        if changed {
            self.bump();
            self.wake.notify_one();
        }
    }

    pub fn watch(&self, key: &str, input: SessionPrInput, now: Instant) {
        let mut g = self.lock();
        if g.avail == Availability::NoToken {
            self.wake.notify_one();
        }
        if let Some(r) = input.repo.as_ref().filter(|r| r.is_github_com()) {
            add_known(&mut g.known, r);
        }
        let Some(e) = g.sessions.get_mut(key) else {
            if g.sessions.len() < limits::PR_WATCHED_MAX {
                g.sessions
                    .insert(key.to_string(), Entry { input, prs: None, notices: VecDeque::new(), next_due: Some(now) });
                drop(g);
                self.wake.notify_one();
            }
            return;
        };
        let old = &e.input;
        let place_changed = old.repo != input.repo || old.branch != input.branch;
        let links_changed = !same_links(&old.links, &input.links);
        let pushed = matches!((old.ahead, input.ahead), (Some(a), Some(b)) if b < a);
        let focus_gained = input.focused && !old.focused;
        let settled = e.prs.as_ref().is_some_and(SessionPrs::settled);
        if place_changed {
            e.prs = None;
            e.notices.clear();
        }
        let now_due = place_changed || links_changed || pushed || (focus_gained && !settled);
        e.input = input;
        if now_due {
            e.next_due = Some(now);
            drop(g);
            self.wake.notify_one();
        }
    }

    /// Makes the session due now, unless a fetch of it is out (that one's answer comes soon).
    pub fn refresh(&self, key: &str, now: Instant) {
        let mut g = self.lock();
        let Some(e) = g.sessions.get_mut(key) else { return };
        if e.next_due.is_some() {
            e.next_due = Some(now);
            drop(g);
            self.wake.notify_one();
        }
    }

    pub fn unwatch(&self, key: &str) {
        self.lock().sessions.remove(key);
    }

    pub fn snapshot(&self, key: &str) -> Option<SessionPrs> {
        self.lock().sessions.get(key)?.prs.clone()
    }

    pub(super) fn take_notices(&self) -> Vec<(String, VecDeque<PrNotice>)> {
        let mut g = self.lock();
        let mut notices: Vec<_> = g
            .sessions
            .iter_mut()
            .filter(|(_, e)| !e.notices.is_empty())
            .map(|(key, e)| (key.clone(), std::mem::take(&mut e.notices)))
            .collect();
        notices.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        notices
    }

    pub fn set_known_repos(&self, repos: &[Repo]) {
        let mut g = self.lock();
        for r in repos.iter().filter(|r| r.is_github_com()) {
            add_known(&mut g.known, r);
        }
    }

    pub fn known_repos(&self) -> Vec<Repo> {
        self.lock().known.clone()
    }

    /// Sessions that are due, with what to ask about them. They are not due again until `finish`.
    pub(super) fn take_due(&self, now: Instant) -> Vec<(String, SessionPrInput)> {
        let mut g = self.lock();
        let mut out = Vec::new();
        for (k, e) in g.sessions.iter_mut() {
            if e.next_due.is_some_and(|d| d <= now) {
                e.next_due = None;
                out.push((k.clone(), e.input.clone()));
            }
        }
        out
    }

    /// A fetch ended: `Some` is the session's PRs, `None` that it failed (what was known stays).
    pub(super) fn finish(&self, key: &str, prs: Option<Vec<PrSummary>>, now: Instant) {
        let mut g = self.lock();
        let Some(e) = g.sessions.get_mut(key) else { return };
        let mut changed = false;
        if let Some(prs) = prs {
            let new = SessionPrs::new(prs);
            changed = e.prs.as_ref() != Some(&new);
            if changed && let Some(old) = &e.prs {
                for notice in pr_notices(old, &new) {
                    if e.notices.len() == limits::PR_NOTICE_MAX {
                        drop(e.notices.pop_front());
                    }
                    e.notices.push_back(notice);
                }
            }
            e.prs = Some(new);
        }
        if e.next_due.is_none() {
            let settled = e.prs.as_ref().is_some_and(SessionPrs::settled);
            let every = if e.input.focused { limits::PR_POLL_FOCUSED } else { limits::PR_POLL_OTHER };
            e.next_due = (!settled).then_some(now + every);
        }
        drop(g);
        if changed {
            self.bump();
        }
    }

    /// How long until something needs doing; `None` when nothing ever will.
    pub(super) fn next_wake(&self, now: Instant) -> Option<Duration> {
        let g = self.lock();
        if !g.queue.is_empty() {
            return Some(Duration::ZERO);
        }
        g.sessions.values().filter_map(|e| e.next_due).min().map(|d| d.saturating_duration_since(now))
    }

    /// What is known of a reference. One never seen is queued to be resolved, and a resolved one older than the
    /// limit is asked for again while its old state is still shown.
    pub fn lookup(&self, key: &RefKey, now: Instant) -> RefState {
        let mut g = self.lock();
        let g = &mut *g;
        if g.avail != Availability::Ready {
            if g.avail == Availability::NoToken {
                self.wake.notify_one();
            }
            return RefState::Unknown;
        }
        let queue_full = g.queue.len() >= limits::REF_QUEUE;
        let (state, enqueue) = match g.refs.get_mut(key) {
            None if queue_full => return RefState::Unknown,
            None => (RefState::Pending, true),
            Some(slot) => match slot {
                Slot::Pending => (RefState::Pending, false),
                Slot::Retry(until) if now < *until => (RefState::Pending, false),
                Slot::Retry(_) => {
                    *slot = Slot::Pending;
                    (RefState::Pending, !queue_full)
                }
                Slot::Done { state, at, refreshing } => {
                    let stale = now.saturating_duration_since(*at) >= limits::REF_TTL;
                    let again = stale && !*refreshing && !queue_full;
                    *refreshing |= again;
                    (state.clone(), again)
                }
            },
        };
        if enqueue {
            if matches!(state, RefState::Pending) {
                g.refs.insert(key.clone(), Slot::Pending);
            }
            g.queue.push(key.clone());
            self.wake.notify_one();
        }
        state
    }

    pub(super) fn take_refs(&self) -> Vec<RefKey> {
        let mut g = self.lock();
        let n = g.queue.len().min(limits::REF_BATCH);
        g.queue.drain(..n).collect()
    }

    pub(super) fn set_ref(&self, key: RefKey, state: RefState, now: Instant) {
        let mut g = self.lock();
        let changed = match g.refs.get_mut(&key) {
            Some(Slot::Done { state: old, .. }) => *old != state,
            _ => true,
        };
        g.refs.insert(key, Slot::Done { state, at: now, refreshing: false });
        drop(g);
        if changed {
            self.bump();
        }
    }

    pub(super) fn fail_refs(&self, keys: &[RefKey], wait: Duration, now: Instant) {
        let mut g = self.lock();
        for k in keys {
            match g.refs.get_mut(k) {
                // A refresh that failed keeps showing what it showed, and tries again later.
                Some(Slot::Done { at, refreshing, .. }) => {
                    *at = now;
                    *refreshing = false;
                }
                _ => g.refs.insert(k.clone(), Slot::Retry(now + wait)),
            }
        }
    }

    #[cfg(test)]
    pub(super) fn cached_refs(&self) -> usize {
        self.lock().refs.len()
    }
}

fn add_known(known: &mut Vec<Repo>, r: &Repo) {
    if known.iter().any(|k| k.same_as(r)) {
        return;
    }
    if known.len() >= limits::KNOWN_REPOS_MAX {
        known.remove(0);
    }
    known.push(r.clone());
}

/// A commit that exists locally, as a resolved reference.
pub(super) fn commit_info(repo: &Repo, sha: &str) -> RefState {
    RefState::Resolved(RefInfo {
        kind: RefKind::Commit,
        title: String::new(),
        url: format!("https://{}/{}/{}/commit/{sha}", repo.host, repo.owner, repo.name),
    })
}
