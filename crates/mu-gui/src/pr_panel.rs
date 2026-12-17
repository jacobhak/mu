//! The PR detail panel: the pull request of the session the focus follows, read from GitHub when the panel opens and
//! again when the PR service learns the PR changed or an action ran. It owns the loads and the actions (merge, close,
//! ready for review, re-run, merge and rebase a stack, send a check or a comment to the agent); `views/pr_panel.rs`
//! draws it. What needs the window (a prompt for a session's agent) leaves as a `PrEvent`.
//!
//! The column is a `Pane`: it is built when the panel changes, not on every frame the window draws.
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) mod tests_github;
#[cfg(any(test, feature = "shots"))]
pub(crate) mod tests_kit;

mod actions;
mod edit;
#[cfg(feature = "shots")]
pub(crate) use edit::edit_scene;

pub(crate) use actions::{ReviewTarget, dismissible, unresolved};

use crate::keys::Move;
use crate::pane::Pane;
use crate::pr_act;
use crate::theme::Theme;
use crate::theme::metrics;
use crate::ux::{self, Alert, Confirmed, Note, Outcome, Refusal, copy, note_line};
use crate::views::pr_panel::{
    Act, Item, List, Model, Press, Reveal, StackRow, Status, body, head, header_actions, is_passing,
};
use crate::views::{ViewCtx, dim, separator};
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{
    AnyElement, AnyWindowHandle, ClipboardItem, Context, EventEmitter, ScrollHandle, StyleRefinement, Task, Window, div,
};
use mu_front::github::{PrService, PrState, PrSummary, Repo, SessionPrs};
use mu_github::{CheckItem, Comment, Error, MergeMethod, PrDetail, ReviewDecision, StackStep};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::SystemTime;
use tokio::sync::oneshot::{Receiver, error::RecvError};

/// Where the panel reads its PR: the service and the key the session's PRs are watched under.
#[derive(Clone)]
pub struct Source {
    pub service: Arc<PrService>,
    pub key: Option<String>,
}

/// Optional file and line to jump to when opening Files Changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileTarget {
    pub path: String,
    pub line: Option<usize>,
    pub side: Option<mu_github::DiffSide>,
}

/// Inline check log state for a GitHub Actions job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckLogState {
    Loading,
    Loaded(String),
    Failed(String),
}

/// What the panel asks of the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrEvent {
    MergeOptionsChanged,
    PinChanged(bool),
    /// `prompt` goes to the agent of the session the panel follows.
    Send(String),
    Files {
        repo: Repo,
        detail: std::sync::Arc<PrDetail>,
        target: Option<FileTarget>,
    },
    /// `prompt` goes to the agent that owns the stack's lowest open PR (`number` on `head`).
    Rebase {
        prompt: String,
        repo: Repo,
        number: u64,
        head: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Command {
    Merge,
    MergeOptions,
    Method(MergeMethod),
    CommitTitle,
    CommitMessage,
    AutoMerge,
    DeleteAfter,
    DeleteBranch,
    UpdateBranch,
    Reopen,
    Draft,
    Edit,
    MergeStack,
    Close,
    Ready,
    Rerun,
    Send,
    Open,
    Refresh,
    CopyUrl,
    RebaseStack,
    Activate,
    TogglePassing,
    Files,
    CheckLog,
    Conversation,
    EditComment,
    DeleteComment,
    Reply,
    Resolve,
    SendReview,
    DismissReview,
    WriteReviewText,
    CancelReviewText,
    Back,
}

/// What a merge will do, as the alert says it and the call is made.
pub(crate) struct MergePlan {
    pub(crate) repo: Repo,
    pub(crate) number: u64,
    pub(crate) method: MergeMethod,
    pub(crate) sha: String,
    pub(crate) title: Option<String>,
    pub(crate) message: Option<String>,
    pub(crate) delete: Option<String>,
}

struct StackPlan {
    repo: Repo,
    base: String,
    method: MergeMethod,
    steps: Vec<StackStep>,
}

pub struct PrPanel {
    t: Theme,
    scroll: ScrollHandle,
    source: Option<Source>,
    focused: bool,
    dimmed: bool,
    /// The PR the session's snapshot features, and the stack it is in.
    cur: Option<PrSummary>,
    stack: Vec<StackRow>,
    /// The stack's PRs as the snapshot has them, aligned with `stack`.
    stack_prs: Vec<PrSummary>,
    pin: Option<(Repo, u64)>,
    detail: Option<PrDetail>,
    failed: Option<String>,
    loading: bool,
    /// Counts the reads, so that an answer to an older one is dropped.
    generation: u64,
    /// Changes only when the panel starts following a different pull request or source.
    followed: u64,
    passing_open: bool,
    description_open: bool,
    open_threads: HashSet<String>,
    open_logs: HashSet<u64>,
    check_logs: HashMap<u64, CheckLogState>,
    log_tasks: HashMap<u64, Task<()>>,
    selected: Option<Item>,
    reveal: bool,
    pending: Option<(Command, AnyWindowHandle)>,
    busy: Option<&'static str>,
    note: Option<Note>,
    pane: gpui::Entity<Pane<PrPanel>>,
    actions: actions::State,
    _load: Option<Task<()>>,
    _act: Option<Task<()>>,
}

impl EventEmitter<PrEvent> for PrPanel {}

/// Whether the snapshot `snap` says more than the panel's read `shown`. A read newer than the snapshot is not stale:
/// reading again would only find it again until the next poll.
fn stale_read(shown: &PrSummary, snap: &PrSummary) -> bool {
    // ISO-8601 UTC timestamps order as strings.
    match snap.updated_at.cmp(&shown.updated_at) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => shown != snap,
    }
}

fn rows_of(s: &SessionPrs, active: Option<usize>) -> (Vec<StackRow>, Vec<PrSummary>) {
    if s.prs.len() <= 1 {
        return (Vec::new(), Vec::new());
    }
    let mut chains = mu_github::derive_stacks(&s.prs);
    chains.sort_by(|a, b| {
        let key = |c: &[mu_github::StackEntry]| {
            let live = c.iter().any(|e| s.prs[e.index].state.is_live());
            let updated = c.iter().map(|e| s.prs[e.index].updated_at.as_str()).max().unwrap_or("");
            (live, updated)
        };
        key(b).cmp(&key(a)).then_with(|| {
            let pa = &s.prs[a[0].index];
            let pb = &s.prs[b[0].index];
            (&pa.repo.name, pa.number).cmp(&(&pb.repo.name, pb.number))
        })
    });
    let show_repo = s.prs.iter().any(|p| !p.repo.same_as(&s.prs[0].repo));
    let mut rows = Vec::with_capacity(s.prs.len());
    for chain in chains {
        for e in chain {
            let Some(p) = s.prs.get(e.index) else { continue };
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
        .and_then(|i| s.stack_of(i))
        .map_or_else(Vec::new, |stack| stack.iter().filter_map(|e| s.prs.get(e.index)).cloned().collect());
    (rows, stack_prs)
}

// ---------------------------------------------------------------- the words of the actions

pub(crate) fn method_word(m: MergeMethod) -> &'static str {
    match m {
        MergeMethod::Squash => "Squash and merge",
        MergeMethod::Merge => "Merge commit",
        MergeMethod::Rebase => "Rebase and merge",
    }
}

pub(crate) fn merge_title(s: &PrSummary, method: MergeMethod) -> Option<String> {
    match method {
        MergeMethod::Squash => Some(format!("{} (#{})", s.title, s.number)),
        MergeMethod::Merge => Some(format!("Merge pull request #{} from {}/{}", s.number, s.repo.owner, s.head_ref)),
        MergeMethod::Rebase => None,
    }
}

/// What to warn of before a merge: failing checks and requested changes.
pub(crate) fn warning(checks: &[CheckItem], review: ReviewDecision) -> Option<String> {
    let failing = checks.iter().filter(|c| c.conclusion.is_failure()).count();
    let mut parts = Vec::new();
    if failing > 0 {
        parts.push(format!("{} failing", copy::count(failing, "check", "checks")));
    }
    if review == ReviewDecision::ChangesRequested {
        parts.push("changes are requested".to_string());
    }
    (!parts.is_empty()).then(|| format!("Careful: {}.", parts.join(" and ")))
}

pub(crate) fn check_prompt(pr: &PrSummary, c: &CheckItem) -> String {
    let name = match &c.workflow {
        Some(w) => format!("{w} / {}", c.name),
        None => c.name.clone(),
    };
    let mut out = format!("The check \"{name}\" is failing on pull request #{} ({}).", pr.number, pr.title);
    if !c.summary.is_empty() {
        out.push_str(&format!("\nWhat it says: {}", c.summary));
    }
    if let Some(url) = &c.url {
        out.push_str(&format!("\nLog: {url}"));
    }
    if !c.annotations.is_empty() {
        out.push_str("\nAnnotations:");
        for annotation in &c.annotations {
            out.push_str(&format!("\n- {}", annotation.label()));
        }
    }
    out.push_str("\nPlease look into the failure and fix it.");
    out
}

pub(crate) fn comment_prompt(pr: &PrSummary, c: &Comment) -> String {
    let at = match (&c.path, c.line) {
        (Some(p), Some(l)) => format!(" on {p}:{l}"),
        (Some(p), None) => format!(" on {p}"),
        _ => String::new(),
    };
    let outdated = if c.is_outdated { " (outdated)" } else { "" };
    format!(
        "{} commented{at}{outdated} on pull request #{} ({}):\n\n{}\n\nPull request: {}\nPlease address this comment.",
        c.author, pr.number, pr.title, c.body, pr.url
    )
}

/// The ask for the agent that owns the stack's lowest open PR: `live` are the open PRs bottom first, `merged` those
/// of the chain already merged, `base` where the chain lands.
pub(crate) fn rebase_prompt(live: &[PrSummary], merged: &[u64], base: &str) -> String {
    let chain: Vec<String> = live.iter().map(|p| format!("#{}", p.number)).collect();
    let after = match merged {
        [] => String::new(),
        m => format!(" after {} merged", m.iter().map(|n| format!("#{n}")).collect::<Vec<_>>().join(", ")),
    };
    let branches: Vec<&str> = live.iter().map(|p| p.head_ref.as_str()).collect();
    format!(
        "Rebase the stack {} onto {base}{after}, force-push with lease each branch, and report. \
         Branches, bottom first: {}.",
        chain.join(" › "),
        branches.join(", ")
    )
}

fn error_note(e: &Error) -> Note {
    match e {
        Error::HeadMoved { .. } => Note::error("The branch changed since the panel read it. Nothing was merged."),
        other => Note::error(copy::sentence(&other.to_string()).into_owned()),
    }
}

fn unanswered(_: RecvError) -> Note {
    Note::error("GitHub did not answer")
}

// ---------------------------------------------------------------- the entity

impl PrPanel {
    pub fn new(t: Theme, scroll: ScrollHandle, cx: &mut Context<Self>) -> Self {
        if cx.try_global::<actions::Methods>().is_none() {
            cx.set_global(actions::Methods::default());
        }
        cx.observe_global::<actions::Methods>(|_, cx| cx.notify()).detach();
        Self {
            t,
            scroll,
            source: None,
            focused: false,
            dimmed: false,
            cur: None,
            stack: Vec::new(),
            stack_prs: Vec::new(),
            pin: None,
            detail: None,
            failed: None,
            loading: false,
            generation: 0,
            followed: 0,
            passing_open: false,
            description_open: false,
            open_threads: HashSet::new(),
            open_logs: HashSet::new(),
            check_logs: HashMap::new(),
            log_tasks: HashMap::new(),
            selected: None,
            reveal: false,
            pending: None,
            busy: None,
            note: None,
            pane: Pane::new("pr-panel", &cx.entity(), Self::draw_body, cx),
            actions: actions::State::default(),
            _load: None,
            _act: None,
        }
    }

    pub fn set_theme(&mut self, t: Theme, cx: &mut Context<Self>) {
        self.t = t;
        cx.notify();
    }

    pub fn set_tile(&mut self, focused: bool, dimmed: bool, cx: &mut Context<Self>) {
        if (self.focused, self.dimmed) != (focused, dimmed) {
            (self.focused, self.dimmed) = (focused, dimmed);
            cx.notify();
        }
    }

    /// The session's PRs come from `source` (`None`: there is nothing to show). Cheap to call again.
    pub fn set_source(&mut self, source: Option<Source>, cx: &mut Context<Self>) {
        let same = match (&self.source, &source) {
            (Some(a), Some(b)) => Arc::ptr_eq(&a.service, &b.service) && a.key == b.key,
            (None, None) => true,
            _ => false,
        };
        self.source = source;
        if !same {
            self.cur = None;
            self.stack.clear();
            self.stack_prs.clear();
            self.detail = None;
            self.failed = None;
            self.note = None;
            self.loading = false;
            self.reset_cursor();
            self.generation += 1;
        }
        self.follow(cx);
    }

    pub(crate) fn pin(&mut self, pin: Option<(Repo, u64)>, cx: &mut Context<Self>) {
        if self.pin == pin {
            return;
        }
        self.pin = pin;
        cx.emit(PrEvent::PinChanged(self.pin.is_some()));
        self.cur = None;
        self.detail = None;
        self.failed = None;
        self.note = None;
        self.loading = false;
        self.generation += 1;
        self.reset_cursor();
        self.follow(cx);
        cx.emit(PrEvent::MergeOptionsChanged);
        cx.notify();
    }

    pub fn follow(&mut self, cx: &mut Context<Self>) {
        let snap = self.source.as_ref().and_then(|s| s.service.snapshot(s.key.as_deref()?));
        let (cur, rows, prs) = if let Some((repo, number)) = &self.pin {
            let matches = |p: &PrSummary| p.number == *number && p.repo.same_as(repo);
            let active = snap.as_ref().and_then(|s| s.prs.iter().position(matches));
            match (snap.as_ref(), active) {
                (Some(s), Some(idx)) => {
                    let (rows, prs) = rows_of(s, Some(idx));
                    (s.prs.get(idx).cloned(), rows, prs)
                }
                _ => (self.detail.as_ref().map(|d| d.summary.clone()).filter(matches), Vec::new(), Vec::new()),
            }
        } else {
            let (rows, prs) = snap.as_ref().map_or_else(|| (Vec::new(), Vec::new()), |s| rows_of(s, s.current));
            (snap.as_ref().and_then(|s| s.current()).cloned(), rows, prs)
        };
        let same_pr = match (&self.cur, &cur) {
            (Some(a), Some(b)) => a.number == b.number && a.repo.same_as(&b.repo),
            (None, None) => true,
            _ => false,
        };
        let shown = self.cur != cur || self.stack != rows;
        self.cur = cur;
        self.stack = rows;
        self.stack_prs = prs;
        if !same_pr {
            self.detail = None;
            self.failed = None;
            self.note = None;
            self.loading = false;
            self.reset_cursor();
            self.generation += 1;
        } else if shown {
            self.keep_selection();
        }
        let stale = match (&self.cur, &self.detail) {
            (Some(_), None) => self.failed.is_none() || !same_pr,
            (Some(c), Some(d)) => stale_read(&d.summary, c),
            (None, _) => self.pin.is_some() && self.failed.is_none(),
        };
        if stale && !self.loading {
            self.load(cx);
        } else if shown {
            cx.notify();
        }
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(src) = &self.source else { return };
        let Some((repo, number)) = self.pin.clone().or_else(|| self.cur.as_ref().map(|p| (p.repo.clone(), p.number)))
        else {
            return;
        };
        self.generation += 1;
        let generation = self.generation;
        match pr_act::detail(&src.service, repo, number) {
            None => {
                self.failed = Some("GitHub cannot be reached: there is no token".into());
                cx.notify();
            }
            Some(rx) => {
                self.loading = true;
                self._load = Some(cx.spawn(async move |this, cx| {
                    let got = rx.await;
                    ux::gone::update(&this, cx, move |this, cx| this.loaded(generation, got, cx));
                }));
                cx.notify();
            }
        }
    }

    fn loaded(&mut self, generation: u64, got: Result<mu_github::Result<PrDetail>, RecvError>, cx: &mut Context<Self>) {
        if generation != self.generation {
            return;
        }
        self.loading = false;
        match got {
            Ok(Ok(d)) => {
                if self.pin.is_some() && self.cur.is_none() {
                    self.cur = Some(d.summary.clone());
                }
                self.set_detail(d);
                cx.emit(PrEvent::MergeOptionsChanged);
                self.failed = None;
                self.keep_selection();
                self.reveal = self.selected.is_some();
            }
            Ok(Err(e)) => self.failed = Some(copy::sentence(&e.to_string()).into_owned()),
            Err(gone) => self.failed = Some(unanswered(gone).text),
        }
        if let (Some(why), Some(_)) = (&self.failed, &self.detail) {
            self.note = Some(Note::error(format!("The pull request could not be read again: {why}")));
        }
        if let Some((cmd, window)) = self.pending.take().filter(|_| self.failed.is_none()) {
            let weak = cx.weak_entity();
            cx.defer(move |cx| {
                ux::gone::any_window(window, cx, |_, window, cx| {
                    ux::gone::update(&weak, cx, |p, cx| {
                        if p.generation == generation {
                            p.command(cmd, window, cx);
                        }
                    });
                });
            });
        }
        cx.notify();
    }

    /// An action ended or the PR is known to have changed: the service polls it now and the panel reads it again.
    fn changed(&mut self, cx: &mut Context<Self>) {
        if let Some((src, key)) = self.source.as_ref().and_then(|src| Some((src, src.key.as_deref()?))) {
            src.service.refresh(key);
        }
        self.load(cx);
    }

    /// What the window did with a `PrEvent`.
    pub fn told(&mut self, note: Note, cx: &mut Context<Self>) {
        self.note = Some(note);
        cx.notify();
    }

    pub(crate) fn review_updated(&mut self, detail: &PrDetail, cx: &mut Context<Self>) {
        if self.busy.is_none() && self.detail.as_ref().is_some_and(|d| d.id == detail.id && d != detail) {
            self.set_detail(detail.clone());
            self.changed(cx);
        }
    }

    fn set_detail(&mut self, d: PrDetail) {
        self.open_threads.retain(|id| d.threads.iter().any(|thread| &thread.id == id));
        for thread in &d.threads {
            let known = self.detail.as_ref().is_some_and(|old| old.threads.iter().any(|t| t.id == thread.id));
            if !known && !thread.is_resolved {
                self.open_threads.insert(thread.id.clone());
            }
        }
        self.actions.sync(self.detail.as_ref(), &d);
        self.detail = Some(d);
    }

    fn reset_cursor(&mut self) {
        self.followed += 1;
        self.selected = None;
        self.reveal = false;
        self.passing_open = false;
        self.description_open = false;
        self.open_threads.clear();
        self.open_logs.clear();
        self.check_logs.clear();
        self.log_tasks.clear();
        self.actions.reset();
        self.pending = None;
        self.scroll.set_offset(gpui::Point::default());
    }

    fn items(&self) -> Vec<Item> {
        let Some(d) = &self.detail else { return Vec::new() };
        let mut items: Vec<_> = header_actions(d).map(|(command, ..)| Item::Action(command)).collect();
        items.push(Item::Action(Command::Files));
        items.extend(d.closing_issues.iter().map(|issue| Item::Issue(issue.url.clone())));
        if !d.body.trim().is_empty() {
            items.push(Item::Description);
        }
        let (passing, other): (Vec<_>, Vec<_>) = d.checks.iter().partition(|c| is_passing(c.conclusion));
        for c in other {
            items.push(Item::check(c));
            if c.conclusion.is_failure() {
                items.extend((0..c.annotations.len()).map(|i| Item::annotation(c, i)));
            }
        }
        if !passing.is_empty() {
            items.push(Item::Passing);
            if self.passing_open {
                items.extend(passing.into_iter().map(Item::check));
            }
        }
        let more = |list: List| (list.omitted(d) > 0).then_some(Item::More(list));
        items.extend(more(List::Checks));
        items.extend(d.reviews.iter().filter_map(dismissible).map(Item::Review));
        items.extend(more(List::Reviews));
        items.extend(d.comments.iter().map(Item::comment));
        items.extend(more(List::Comments));
        items.push(Item::Action(Command::Conversation));
        for thread in &d.threads {
            items.push(Item::Thread(thread.id.clone()));
            if thread.omitted_comments > 0 && self.open_threads.contains(&thread.id) {
                items.push(Item::MoreReplies(thread.id.clone()));
            }
        }
        items.extend(more(List::Threads));
        if d.threads.iter().any(unresolved) {
            items.push(Item::Action(Command::SendReview));
        }
        items.extend(d.commits.iter().map(|c| Item::Commit(c.sha.clone())));
        items.extend(more(List::Commits));
        if self.stack.len() > 1 {
            items.extend(self.stack.iter().map(|r| Item::Stack(r.repo.clone(), r.number)));
            if self.stack_prs.len() > 1 {
                items.extend([Item::Action(Command::MergeStack), Item::Action(Command::RebaseStack)]);
            }
        }
        items
    }

    fn keep_selection(&mut self) {
        if self.selected.as_ref().is_some_and(|item| !self.items().contains(item)) {
            self.selected = None;
        }
    }

    pub(crate) fn move_cursor(&mut self, motion: Move, cx: &mut Context<Self>) -> bool {
        let down = match motion {
            Move::Down => true,
            Move::Up => false,
            _ => return false,
        };
        let items = self.items();
        let Some(last) = items.len().checked_sub(1) else { return false };
        let index = self.selected.as_ref().and_then(|item| items.iter().position(|i| i == item));
        let next = match (index, down) {
            (None, true) => 0,
            (None, false) => last,
            (Some(i), true) => (i + 1).min(last),
            (Some(i), false) => i.saturating_sub(1),
        };
        self.selected = items.into_iter().nth(next);
        self.reveal = true;
        cx.notify();
        true
    }

    fn selected_check(&self) -> Option<(usize, &CheckItem)> {
        let selected @ Item::Check(..) = self.selected.as_ref()? else { return None };
        self.detail.as_ref()?.checks.iter().enumerate().find(|(_, c)| Item::check(c) == *selected)
    }

    pub(crate) fn menu_methods(&self, cx: &gpui::App) -> Option<crate::menus::Methods> {
        let d = self.detail.as_ref()?;
        let methods = [MergeMethod::Squash, MergeMethod::Merge, MergeMethod::Rebase];
        Some(crate::menus::Methods {
            selected: actions::State::method(d, cx),
            allowed: methods.map(|m| d.allowed_merge_methods.contains(&m)),
        })
    }

    pub(crate) fn pr_text_focused(&self, window: &Window, cx: &gpui::App) -> bool {
        self.actions.editor.is_some()
            || self.actions.merge_focused(window, cx)
            || self.actions.review_focused(window, cx)
    }

    pub(crate) fn merge_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.actions.review_focused(window, cx) {
            self.press(Act::Review(Command::CancelReviewText), window, cx);
            true
        } else if self.actions.merge_focused(window, cx) {
            self.done_typing_merge(window, cx);
            true
        } else {
            false
        }
    }

    pub(crate) fn on_command(&mut self, cmd: Command, window: &mut Window, cx: &mut Context<Self>) {
        self.command(cmd, window, cx);
    }

    pub(crate) fn command(&mut self, mut cmd: Command, window: &mut Window, cx: &mut Context<Self>) {
        if cmd == Command::Back {
            self.press(Act::Back, window, cx);
            return;
        }
        if cmd == Command::Activate {
            if let Some(Item::Stack(repo, number)) = &self.selected {
                self.press(Act::Pin(repo.clone(), *number), window, cx);
                return;
            }
            cmd = match &self.selected {
                Some(Item::Action(cmd)) => *cmd,
                Some(Item::Check(..) | Item::Issue(_) | Item::More(_) | Item::MoreReplies(_)) => Command::Open,
                Some(Item::Annotation(..)) => Command::Open,
                Some(Item::Comment(..)) => Command::Send,
                Some(Item::Review(_)) => Command::DismissReview,
                Some(Item::Passing | Item::Description | Item::Thread(_)) => Command::TogglePassing,
                _ => return,
            };
        }
        if self.detail.is_none() && self.loading && !matches!(cmd, Command::Refresh | Command::CopyUrl | Command::Open)
        {
            self.pending = Some((cmd, window.window_handle()));
            return;
        }
        let act = match cmd {
            Command::Merge => Some(Act::Merge),
            Command::MergeStack => Some(Act::MergeStack),
            Command::Close => Some(Act::Close),
            Command::Ready => Some(Act::Ready),
            Command::Rerun => Some(Act::Rerun),
            Command::Refresh => Some(Act::Refresh),
            Command::CopyUrl => Some(Act::CopyUrl),
            Command::RebaseStack => Some(Act::RebaseStack),
            Command::Files => Some(self.selected_file_target().map_or(Act::Files, Act::OpenFile)),
            Command::CheckLog => self
                .selected_check()
                .filter(|(_, c)| c.conclusion.is_failure())
                .and_then(|(_, c)| c.actions_job_id())
                .map(Act::ToggleCheckLog),
            Command::EditComment => self.selected_editable_comment().map(|(id, body)| Act::EditComment(id, body)),
            Command::DeleteComment => self.selected_deletable_comment().map(Act::DeleteComment),
            cmd @ (Command::Conversation
            | Command::Reply
            | Command::Resolve
            | Command::SendReview
            | Command::DismissReview
            | Command::WriteReviewText
            | Command::CancelReviewText) => Some(Act::Review(cmd)),
            cmd @ (Command::MergeOptions
            | Command::Method(_)
            | Command::CommitTitle
            | Command::CommitMessage
            | Command::AutoMerge
            | Command::DeleteAfter
            | Command::DeleteBranch
            | Command::UpdateBranch
            | Command::Reopen
            | Command::Draft
            | Command::Edit) => Some(Act::Extra(cmd)),
            Command::TogglePassing => match &self.selected {
                Some(Item::Passing) => Some(Act::TogglePassing),
                Some(Item::Description) => Some(Act::ToggleDescription),
                Some(Item::Thread(id)) => Some(Act::ToggleThread(id.clone())),
                _ => return,
            },
            Command::Activate | Command::Back => None,
            Command::Open => self.selected_url().map(Act::Open),
            Command::Send => self
                .selected_check()
                .filter(|(_, c)| c.conclusion.is_failure())
                .map(|(i, _)| Act::SendCheck(i))
                .or_else(|| {
                    let d = self.detail.as_ref()?;
                    match self.selected.as_ref()? {
                        Item::Thread(id) => Some(Act::SendThread(id.clone())),
                        item @ Item::Comment(..) => {
                            d.comments.iter().position(|c| Item::comment(c) == *item).map(Act::SendComment)
                        }
                        _ => None,
                    }
                }),
        };
        if let Some(act) = act {
            self.press(act, window, cx);
        } else {
            let why = if cmd == Command::Send {
                "Select a failing check, comment, or review thread first"
            } else {
                "There is no link to open"
            };
            self.refused(Err(Refusal::new(why)), cx);
        }
    }

    fn selected_url(&self) -> Option<String> {
        match &self.selected {
            Some(Item::Issue(url)) => Some(url.clone()),
            Some(Item::Annotation(.., url)) => Some(url.clone()),
            Some(Item::More(list)) => self.detail.as_ref().map(|d| list.url(d)),
            Some(Item::MoreReplies(_)) => self.detail.as_ref().map(|d| List::Threads.url(d)),
            Some(Item::Check(..)) => self.selected_check()?.1.url.clone(),
            _ => self.cur.as_ref().map(|c| c.url.clone()),
        }
    }

    // ------------------------------------------------------------ the actions

    pub(crate) fn press(&mut self, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        self.note = None;
        let done = match act {
            Act::Back => {
                self.pin(None, cx);
                return;
            }
            Act::Pin(repo, number) => {
                let is_featured = self
                    .source
                    .as_ref()
                    .and_then(|s| s.service.snapshot(s.key.as_deref()?))
                    .and_then(|s| s.current().cloned())
                    .is_some_and(|p| p.number == number && p.repo.same_as(&repo));
                self.pin((!is_featured).then_some((repo, number)), cx);
                return;
            }
            Act::Open(url) => self.open(&url, cx),
            Act::TogglePassing => self.toggle_passing(),
            Act::ToggleDescription => {
                self.description_open = !self.description_open;
                Ok(())
            }
            Act::ToggleThread(id) => {
                if self.open_threads.remove(&id) {
                    if self.selected.as_ref() == Some(&Item::MoreReplies(id.clone())) {
                        self.selected = Some(Item::Thread(id));
                        self.reveal = true;
                    }
                } else {
                    self.open_threads.insert(id);
                }
                Ok(())
            }
            Act::Refresh => self.refresh(cx),
            Act::CopyUrl => self.copy_url(cx),
            Act::Files => self.open_files(None, cx),
            Act::OpenFile(target) => self.open_files(Some(target), cx),
            Act::ToggleCheckLog(job_id) => self.toggle_check_log(job_id, cx),
            Act::EditComment(id, body) => self.open_edit_comment(id, &body, window, cx),
            Act::DeleteComment(id) => self.ask_delete_comment(id, window, cx),
            _ if self.busy.is_some() => Err(Refusal::new("Wait for the action that is running")),
            Act::Merge if self.detail.as_ref().is_some_and(|d| d.merge_options.requires_queue) => self.queue(cx),
            Act::Merge => self.ask_merge(window, cx),
            Act::Extra(cmd) => self.extra(cmd, window, cx),
            Act::Close => self.ask_close(window, cx),
            Act::Ready => self.ready(cx),
            Act::Rerun => self.rerun(cx),
            Act::SendCheck(i) => self.send_check(i, cx),
            Act::SendComment(i) => self.send_comment(i, cx),
            Act::SendThread(id) => self.send_thread(&id, cx),
            Act::Review(cmd) => self.review_command(cmd, window, cx),
            Act::Reply(id) => self.open_review_text(actions::ReviewTarget::Reply(id), window, cx),
            Act::Resolve(id) => self.resolve_thread(&id, window, cx),
            Act::Dismiss(id) => self.open_review_text(actions::ReviewTarget::Dismiss(id), window, cx),
            Act::MergeStack => self.ask_merge_stack(window, cx),
            Act::RebaseStack => self.rebase_stack(cx),
        };
        if let Err(why) = done {
            self.note = Some(why.note());
        }
        cx.notify();
    }

    fn open_files(&self, target: Option<FileTarget>, cx: &mut Context<Self>) -> Outcome {
        let d = self.loaded_detail()?;
        cx.emit(PrEvent::Files { repo: d.summary.repo.clone(), detail: std::sync::Arc::new(d.clone()), target });
        Ok(())
    }

    fn selected_file_target(&self) -> Option<FileTarget> {
        let d = self.detail.as_ref()?;
        match self.selected.as_ref()? {
            Item::Thread(id) => d.threads.iter().find(|th| th.id == *id).map(|th| FileTarget {
                path: th.path.clone(),
                line: th.line.or(th.original_line).map(|l| l as usize),
                side: Some(th.side),
            }),
            Item::Annotation(workflow, name, index, _) => d
                .checks
                .iter()
                .find(|c| c.workflow == *workflow && c.name == *name)
                .and_then(|c| c.annotations.get(*index))
                .map(|a| FileTarget {
                    path: a.path.clone(),
                    line: Some(a.line as usize),
                    side: Some(mu_github::DiffSide::Right),
                }),
            _ => None,
        }
    }

    fn selected_editable_comment(&self) -> Option<(u64, String)> {
        let d = self.detail.as_ref()?;
        let item = self.selected.as_ref()?;
        d.comments
            .iter()
            .find(|c| Item::comment(c) == *item && c.viewer_can_update)
            .and_then(|c| c.database_id.map(|id| (id, c.body.clone())))
    }

    fn selected_deletable_comment(&self) -> Option<u64> {
        let d = self.detail.as_ref()?;
        let item = self.selected.as_ref()?;
        d.comments.iter().find(|c| Item::comment(c) == *item && c.viewer_can_delete).and_then(|c| c.database_id)
    }

    fn toggle_check_log(&mut self, job_id: u64, cx: &mut Context<Self>) -> Outcome {
        if !self.open_logs.insert(job_id) {
            self.open_logs.remove(&job_id);
            return Ok(());
        }
        if matches!(self.check_logs.get(&job_id), Some(CheckLogState::Loading | CheckLogState::Loaded(_))) {
            return Ok(());
        }
        let d = self.loaded_detail()?;
        let src = self.source.as_ref().ok_or_else(|| Refusal::new("There is no pull request"))?;
        let rx = pr_act::check_run_log(&src.service, d.summary.repo.clone(), job_id)
            .ok_or_else(|| Refusal::failed("GitHub cannot be reached: there is no token"))?;
        let followed = self.followed;
        self.check_logs.insert(job_id, CheckLogState::Loading);
        let task = cx.spawn(async move |this, cx| {
            let got = rx.await;
            ux::gone::update(&this, cx, |this, cx| {
                this.log_tasks.remove(&job_id);
                if this.followed != followed {
                    return;
                }
                let state = match got {
                    Ok(Ok(log)) => CheckLogState::Loaded(log),
                    Ok(Err(err)) => CheckLogState::Failed(copy::sentence(&err.to_string()).into_owned()),
                    Err(err) => CheckLogState::Failed(format!("GitHub did not answer: {err}")),
                };
                this.check_logs.insert(job_id, state);
                cx.notify();
            });
        });
        self.log_tasks.insert(job_id, task);
        Ok(())
    }

    fn toggle_passing(&mut self) -> Outcome {
        if !self.loaded_detail()?.checks.iter().any(|c| is_passing(c.conclusion)) {
            return Err(Refusal::new("There are no passing checks"));
        }
        if self.passing_open && self.selected_check().is_some_and(|(_, c)| is_passing(c.conclusion)) {
            self.selected = Some(Item::Passing);
            self.reveal = true;
        }
        self.passing_open = !self.passing_open;
        Ok(())
    }

    fn refresh(&mut self, cx: &mut Context<Self>) -> Outcome {
        if self.loading {
            return Err(Refusal::new("The pull request is already being read"));
        }
        let src = self.source.as_ref().ok_or_else(|| Refusal::new("There is no pull request to refresh"))?;
        if let Some(key) = &src.key {
            src.service.refresh(key);
        }
        self.load(cx);
        Ok(())
    }

    fn copy_url(&mut self, cx: &mut Context<Self>) -> Outcome {
        let cur = self.cur.as_ref().ok_or_else(|| Refusal::new("There is no pull request URL to copy"))?;
        cx.write_to_clipboard(ClipboardItem::new_string(cur.url.clone()));
        self.note = Some(Note::info("Copied the pull request URL"));
        Ok(())
    }

    fn open(&mut self, url: &str, cx: &mut Context<Self>) -> Outcome {
        if !url.starts_with("https://") {
            return Err(Refusal::failed("That link is not a web page"));
        }
        cx.open_url(url);
        Ok(())
    }

    fn loaded_detail(&self) -> Outcome<&PrDetail> {
        self.detail.as_ref().ok_or_else(|| match &self.failed {
            Some(why) => Refusal::failed(why.clone()),
            None if self.loading => Refusal::new("The pull request is still being read from GitHub"),
            None => Refusal::new("There is no pull request"),
        })
    }

    /// Runs `reply` as an action: the buttons wait while it is out, and its end shows `done`'s note or the error.
    fn run<T: 'static>(
        &mut self,
        busy: &'static str,
        reply: Option<Receiver<mu_github::Result<T>>>,
        done: impl FnOnce(T) -> Note + 'static,
        cx: &mut Context<Self>,
    ) -> Outcome {
        let Some(rx) = reply else { return Err(Refusal::failed("GitHub cannot be reached: there is no token")) };
        self.busy = Some(busy);
        self._act = Some(cx.spawn(async move |this, cx| {
            let got = rx.await;
            ux::gone::update(&this, cx, move |this, cx| {
                this.busy = None;
                this.note = Some(match got {
                    Ok(Ok(v)) => done(v),
                    Ok(Err(e)) => error_note(&e),
                    Err(gone) => unanswered(gone),
                });
                this.changed(cx);
            });
        }));
        Ok(())
    }

    fn ready(&mut self, cx: &mut Context<Self>) -> Outcome {
        let (Some(src), Some(cur)) = (&self.source, &self.cur) else {
            return Err(Refusal::new("There is no pull request"));
        };
        if cur.state != PrState::Draft {
            return Err(Refusal::new("The pull request is not a draft"));
        }
        let (reply, number) = (pr_act::ready(&src.service, cur.repo.clone(), cur.number), cur.number);
        self.run("marking it ready", reply, move |()| Note::info(format!("#{number} is ready for review")), cx)
    }

    fn rerun(&mut self, cx: &mut Context<Self>) -> Outcome {
        let d = self.loaded_detail()?;
        if !d.checks.iter().any(|c| c.conclusion.is_failure()) {
            return Err(Refusal::new("No check has failed"));
        }
        let (repo, sha) = (d.summary.repo.clone(), d.summary.head_sha.clone());
        let Some(src) = &self.source else { return Err(Refusal::new("There is no pull request")) };
        let reply = pr_act::rerun(&src.service, repo, sha);
        self.run(
            "re-running checks",
            reply,
            |n| {
                Note::info(match n {
                    0 => "No failed run to start again".to_string(),
                    n => format!("Started {} again", copy::count(n, "failed run", "failed runs")),
                })
            },
            cx,
        )
    }

    fn send_check(&mut self, i: usize, cx: &mut Context<Self>) -> Outcome {
        let d = self.loaded_detail()?;
        let c = d.checks.get(i).ok_or_else(|| Refusal::new("That check is gone"))?;
        cx.emit(PrEvent::Send(check_prompt(&d.summary, c)));
        Ok(())
    }

    fn send_comment(&mut self, i: usize, cx: &mut Context<Self>) -> Outcome {
        let d = self.loaded_detail()?;
        let c = d.comments.get(i).ok_or_else(|| Refusal::new("That comment is gone"))?;
        cx.emit(PrEvent::Send(comment_prompt(&d.summary, c)));
        Ok(())
    }

    fn send_thread(&self, id: &str, cx: &mut Context<Self>) -> Outcome {
        let d = self.loaded_detail()?;
        let thread = d
            .threads
            .iter()
            .find(|t| t.id == id && !t.comments.is_empty())
            .ok_or_else(|| Refusal::new("That thread has no comments"))?;
        let location = match thread.line.or(thread.original_line) {
            Some(line) => format!("{}:{line}", thread.path),
            None => thread.path.clone(),
        };
        let outdated = if thread.is_outdated { " (outdated)" } else { "" };
        let comments =
            thread.comments.iter().map(|c| format!("{}:\n\n{}", c.author, c.body)).collect::<Vec<_>>().join("\n\n");
        cx.emit(PrEvent::Send(format!(
            "Review thread on {location}{outdated} on pull request #{} ({}):\n\n{comments}\n\nPull request: {}\nPlease address this thread.",
            d.summary.number, d.summary.title, d.summary.url,
        )));
        Ok(())
    }

    /// What a merge needs to be refused for now: nothing to merge, a draft, or a branch that moved since the panel
    /// read it.
    fn plan_merge(&self, cx: &gpui::App) -> Outcome<(MergePlan, PrSummary)> {
        let d = self.loaded_detail()?;
        let s = &d.summary;
        match s.state {
            PrState::Open => {}
            PrState::Draft => return Err(Refusal::new("A draft cannot be merged: mark it ready for review first")),
            PrState::Merged => return Err(Refusal::new("The pull request is already merged")),
            PrState::Closed => return Err(Refusal::new("The pull request is closed")),
        }
        if self.cur.as_ref().is_some_and(|c| c.number == s.number && c.head_sha != s.head_sha) {
            return Err(Refusal::failed(
                "The branch changed since the panel read it: reading it again, then ask again",
            ));
        }
        let method =
            actions::State::method(d, cx).ok_or_else(|| Refusal::new("The repository allows no way to merge"))?;
        let (title, message) = self.actions.message(d, method, cx);
        let plan = MergePlan {
            repo: s.repo.clone(),
            number: s.number,
            method,
            sha: s.head_sha.clone(),
            title,
            message,
            delete: self.actions.delete_after(d).then(|| s.head_ref.clone()),
        };
        Ok((plan, s.clone()))
    }

    fn ask_merge(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        let (plan, s) = match self.plan_merge(cx) {
            Ok(p) => p,
            Err(why) => {
                if why.reason().starts_with("The branch changed") {
                    self.load(cx);
                }
                return Err(why);
            }
        };
        let d = self.loaded_detail()?;
        let mut detail = format!("Method: {}.", method_word(plan.method));
        if let Some(t) = &plan.title {
            detail.push_str(&format!("\nCommit title: {t}"));
        }
        if let Some(w) = warning(&d.checks, s.review) {
            detail.push_str(&format!("\n{w}"));
        }
        let alert =
            Alert::new(format!("{} #{}?", method_word(plan.method), plan.number), detail, method_button(plan.method));
        ux::confirm(window, cx, alert, move |this, yes, _, cx| {
            let done = this.merge(plan, yes, cx);
            this.refused(done, cx);
        });
        Ok(())
    }

    /// Merges after the alert said yes. A head that moved since the panel read it is refused by the call.
    fn merge(&mut self, plan: MergePlan, _: Confirmed, cx: &mut Context<Self>) -> Outcome {
        let Some(src) = &self.source else { return Err(Refusal::new("There is no pull request")) };
        let method = plan.method;
        let number = plan.number;
        let reply = pr_act::merge(&src.service, plan);
        self.run(
            "merging",
            reply,
            move |deletion| match deletion {
                None => Note::info(format!("Merged #{number} with {}", method_word(method).to_lowercase())),
                Some(e) => Note::error(format!("Merged #{number}, but could not delete the branch: {e}")),
            },
            cx,
        )
    }

    fn ask_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        let d = self.loaded_detail()?;
        if !d.summary.state.is_live() {
            return Err(Refusal::new("The pull request is not open"));
        }
        let number = d.summary.number;
        let alert = Alert::new(
            format!("Close #{number}?"),
            format!("{}\nIt is closed without merging; it can be reopened on GitHub.", d.summary.title),
            "Close Pull Request",
        );
        ux::confirm(window, cx, alert, move |this, yes, _, cx| {
            let done = this.close(yes, cx);
            this.refused(done, cx);
        });
        Ok(())
    }

    fn close(&mut self, _: Confirmed, cx: &mut Context<Self>) -> Outcome {
        let (Some(src), Some(cur)) = (&self.source, &self.cur) else {
            return Err(Refusal::new("There is no pull request"));
        };
        let number = cur.number;
        let reply = pr_act::close(&src.service, cur.repo.clone(), number);
        self.run("closing", reply, move |()| Note::info(format!("Closed #{number}")), cx)
    }

    /// An outcome that was refused shows its reason where the action's result would have been.
    fn refused(&mut self, done: Outcome, cx: &mut Context<Self>) {
        if let Err(why) = done {
            self.note = Some(why.note());
            cx.notify();
        }
    }

    /// The stack's open PRs, bottom first.
    fn live(&self) -> Vec<&PrSummary> {
        self.stack_prs.iter().filter(|p| p.state.is_live()).collect()
    }

    fn plan_stack(&self) -> Outcome<StackPlan> {
        let d = self.loaded_detail()?;
        let live = self.live();
        let (Some(first), Some(root)) = (live.first(), self.stack.first()) else {
            return Err(Refusal::new("The stack has no open pull request"));
        };
        if let Some(draft) = live.iter().find(|p| p.state == PrState::Draft) {
            return Err(Refusal::new(format!("#{} is a draft: mark it ready for review first", draft.number)));
        }
        let method = d.default_merge_method().ok_or_else(|| Refusal::new("The repository allows no way to merge"))?;
        let steps = live
            .iter()
            .map(|p| StackStep {
                number: p.number,
                expected_head_sha: p.head_sha.clone(),
                title: merge_title(p, method),
            })
            .collect();
        Ok(StackPlan { repo: first.repo.clone(), base: root.base.clone(), method, steps })
    }

    fn ask_merge_stack(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        if self.stack.len() < 2 {
            return Err(Refusal::new("The pull request is not in a stack"));
        }
        let plan = self.plan_stack()?;
        let mut detail = format!("{}, bottom first:", method_word(plan.method));
        for p in self.live() {
            detail.push_str(&format!("\n#{} {}", p.number, p.title));
        }
        detail.push_str(&format!(
            "\nEach is pointed at {} first when GitHub has not done it. It stops at the first one that fails.",
            plan.base
        ));
        let failing: Vec<String> = self
            .live()
            .iter()
            .filter(|p| {
                p.checks == mu_front::github::ChecksRollup::Failing || p.review == ReviewDecision::ChangesRequested
            })
            .map(|p| format!("#{}", p.number))
            .collect();
        if !failing.is_empty() {
            detail.push_str(&format!("\nCareful: checks or reviews of {} are not green.", failing.join(", ")));
        }
        let alert = Alert::new(
            format!("Merge {}?", copy::count(plan.steps.len(), "pull request", "pull requests")),
            detail,
            "Merge Stack",
        );
        ux::confirm(window, cx, alert, move |this, yes, _, cx| {
            let done = this.merge_stack(plan, yes, cx);
            this.refused(done, cx);
        });
        Ok(())
    }

    fn merge_stack(&mut self, plan: StackPlan, _: Confirmed, cx: &mut Context<Self>) -> Outcome {
        let Some(src) = &self.source else { return Err(Refusal::new("There is no pull request")) };
        let StackPlan { repo, base, method, steps } = plan;
        let Some(rx) = pr_act::merge_stack(&src.service, repo, steps, method, base) else {
            return Err(Refusal::failed("GitHub cannot be reached: there is no token"));
        };
        self.busy = Some("merging the stack");
        self._act = Some(cx.spawn(async move |this, cx| {
            let got = rx.await;
            ux::gone::update(&this, cx, move |this, cx| {
                this.busy = None;
                this.note = Some(match got {
                    Ok(done) => stack_note(&done.merged, done.failed.as_ref()),
                    Err(gone) => unanswered(gone),
                });
                this.changed(cx);
            });
        }));
        Ok(())
    }

    fn rebase_stack(&mut self, cx: &mut Context<Self>) -> Outcome {
        self.loaded_detail()?;
        if self.stack.len() < 2 {
            return Err(Refusal::new("The pull request is not in a stack"));
        }
        let live = self.live();
        let (Some(lowest), Some(root)) = (live.first(), self.stack.first()) else {
            return Err(Refusal::new("The stack has no open pull request"));
        };
        let merged: Vec<u64> = self.stack.iter().filter(|r| r.state == PrState::Merged).map(|r| r.number).collect();
        let live_owned: Vec<PrSummary> = live.iter().map(|p| (*p).clone()).collect();
        let ev = PrEvent::Rebase {
            prompt: rebase_prompt(&live_owned, &merged, &root.base),
            repo: lowest.repo.clone(),
            number: lowest.number,
            head: lowest.head_ref.clone(),
        };
        cx.emit(ev);
        Ok(())
    }

    // ------------------------------------------------------------ drawing

    fn draw_body(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if let Some(editor) = &self.actions.editor {
            return editor.clone().into_any_element();
        }
        let status = match (&self.cur, &self.failed, &self.detail) {
            (_, Some(why), None) => Status::Failed(why),
            (None, ..) if self.pin.is_none() => Status::NoPr,
            (None, ..) if self.source.is_none() => Status::Failed("GitHub integration is not available"),
            (_, _, None) => Status::Loading,
            (_, _, Some(_)) => Status::Ready,
        };
        let reveal: Reveal = Rc::new({
            let weak = cx.weak_entity();
            move |row, window, cx| {
                let weak = weak.clone();
                window.defer(cx, move |_, cx| ux::gone::update(&weak, cx, |this, cx| this.reveal_row(row, cx)));
            }
        });
        let m = Model {
            status,
            detail: self.detail.as_ref(),
            stack: &self.stack,
            has_stack: self.stack_prs.len() > 1,
            pinned: self.pin.is_some(),
            passing_open: self.passing_open,
            description_open: self.description_open,
            open_threads: &self.open_threads,
            open_logs: &self.open_logs,
            check_logs: &self.check_logs,
            now: SystemTime::now(),
            busy: self.busy,
            selected: self.selected.as_ref(),
            focused: self.focused,
            reveal: self.reveal.then_some(&reveal),
            merge: self.detail.as_ref().map(|d| self.actions.view(d, cx)),
            review: self.actions.review_view(),
        };
        let weak = cx.weak_entity();
        let press: Press = Rc::new(move |act, window, cx| {
            ux::gone::update(&weak, cx, |this, cx| this.press(act, window, cx));
        });
        div()
            .id("pr-scroll")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(body(&self.t, &m, Some(&press)))
            .into_any_element()
    }

    fn reveal_row(&mut self, row: gpui::Bounds<gpui::Pixels>, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.reveal) {
            return;
        }
        let view = self.scroll.bounds();
        let delta = if row.top() < view.top() || row.size.height > view.size.height {
            view.top() - row.top()
        } else if row.bottom() > view.bottom() {
            view.bottom() - row.bottom()
        } else {
            return;
        };
        let offset = self.scroll.offset();
        let y = (offset.y + delta).clamp(-self.scroll.max_offset().y, gpui::Pixels::ZERO);
        if y != offset.y {
            self.scroll.set_offset(gpui::point(offset.x, y));
            cx.notify();
        }
    }

    /// Shows `d` and `stack` as if they had been read, for the tests and the scenes.
    #[cfg(test)]
    pub(crate) fn show(&mut self, d: PrDetail, stack: Vec<StackRow>, cx: &mut Context<Self>) {
        self.generation += 1;
        self.loading = false;
        self.cur = Some(d.summary.clone());
        self.set_detail(d);
        self.stack_prs = if stack.iter().any(|r| r.depth > 0) {
            stack
                .iter()
                .map(|r| PrSummary {
                    repo: r.repo.clone(),
                    number: r.number,
                    title: r.title.clone(),
                    url: String::new(),
                    state: r.state,
                    head_ref: r.head.clone(),
                    base_ref: r.base.clone(),
                    head_sha: String::new(),
                    checks: r.checks,
                    review: r.review,
                    mergeable: r.mergeable,
                    updated_at: String::new(),
                })
                .collect()
        } else {
            Vec::new()
        };
        self.stack = stack;
        self.keep_selection();
        cx.notify();
    }

    /// The PR the panel is pinned to, for the tests.
    #[cfg(test)]
    pub(crate) fn pinned(&self) -> Option<&(Repo, u64)> {
        self.pin.as_ref()
    }

    #[cfg(test)]
    pub(crate) fn number(&self) -> Option<u64> {
        self.cur.as_ref().map(|c| c.number)
    }

    /// The note under the heading, for the tests.
    #[cfg(test)]
    pub(crate) fn note(&self) -> Option<&Note> {
        self.note.as_ref()
    }

    /// Whether an action or a read is out, for the tests.
    #[cfg(test)]
    pub(crate) fn waiting(&self) -> bool {
        self.busy.is_some() || self.loading
    }

    #[cfg(test)]
    pub(crate) fn detail(&self) -> Option<&PrDetail> {
        self.detail.as_ref()
    }
}

/// The alert's confirming button: the method as a title.
fn method_button(m: MergeMethod) -> &'static str {
    match m {
        MergeMethod::Squash => "Squash and Merge",
        MergeMethod::Merge => "Merge Commit",
        MergeMethod::Rebase => "Rebase and Merge",
    }
}

/// What a stack merge says: the PRs it merged, and where it stopped.
pub(crate) fn stack_note(merged: &[u64], failed: Option<&(u64, Error)>) -> Note {
    let list = merged.iter().map(|n| format!("#{n}")).collect::<Vec<_>>().join(", ");
    match failed {
        None => Note::info(format!("Merged {list}")),
        Some((n, e)) => {
            let why = copy::sentence(&e.to_string()).into_owned();
            let before = if merged.is_empty() { "Nothing was merged".to_string() } else { format!("Merged {list}") };
            Note::error(format!("{before}. Stopped at #{n}: {why}"))
        }
    }
}

impl Render for PrPanel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let t = &self.t;
        let c = ViewCtx { t, focused: self.focused, dimmed: self.dimmed, hints: None };
        dim(
            &c,
            div()
                .flex()
                .flex_col()
                .size_full()
                .child(head(t))
                .child(separator(t))
                .children(self.note.as_ref().map(|n| note_line(t, n).py(pt(metrics::GRID))))
                .child(Pane::element(&self.pane, StyleRefinement::default().flex_1().min_h_0().w_full())),
        )
    }
}
