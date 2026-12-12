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

use crate::pane::Pane;
use crate::pr_act;
use crate::theme::Theme;
use crate::theme::metrics;
use crate::ux::{self, Alert, Confirmed, Note, Outcome, Refusal, copy, note_line};
use crate::views::pr_panel::{Act, Model, Press, StackRow, Status, body, head};
use crate::views::{ViewCtx, dim, separator};
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, Context, EventEmitter, ScrollHandle, StyleRefinement, Task, Window, div};
use mu_front::github::{PrService, PrState, PrSummary, Repo, SessionPrs};
use mu_github::{CheckItem, Comment, Error, MergeMethod, PrDetail, ReviewDecision, StackStep};
use std::rc::Rc;
use std::sync::Arc;
use tokio::sync::oneshot::{Receiver, error::RecvError};

/// Where the panel reads its PR: the service and the key the session's PRs are watched under.
#[derive(Clone)]
pub struct Source {
    pub service: Arc<PrService>,
    pub key: String,
}

/// What the panel asks of the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrEvent {
    /// `prompt` goes to the agent of the session the panel follows.
    Send(String),
    /// `prompt` goes to the agent that owns the stack's lowest open PR (`number` on `head`).
    Rebase { prompt: String, repo: Repo, number: u64, head: String },
}

/// What a merge will do, as the alert says it and the call is made.
struct MergePlan {
    repo: Repo,
    number: u64,
    method: MergeMethod,
    sha: String,
    title: Option<String>,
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
    detail: Option<PrDetail>,
    failed: Option<String>,
    loading: bool,
    /// Counts the reads, so that an answer to an older one is dropped.
    generation: u64,
    passing_open: bool,
    busy: Option<&'static str>,
    note: Option<Note>,
    pane: gpui::Entity<Pane<PrPanel>>,
    _load: Option<Task<()>>,
    _act: Option<Task<()>>,
}

impl EventEmitter<PrEvent> for PrPanel {}

/// The parts of a PR the panel's reading shows: another read is made when one differs.
fn same_view(a: &PrSummary, b: &PrSummary) -> bool {
    (&a.title, &a.state, &a.head_sha, &a.base_ref, a.checks, a.review, a.mergeable)
        == (&b.title, &b.state, &b.head_sha, &b.base_ref, b.checks, b.review, b.mergeable)
}

fn rows_of(s: &SessionPrs) -> (Vec<StackRow>, Vec<PrSummary>) {
    let Some(stack) = s.current_stack() else { return (Vec::new(), Vec::new()) };
    let mut rows = Vec::new();
    let mut prs = Vec::new();
    for e in stack {
        let Some(p) = s.prs.get(e.index) else { continue };
        rows.push(StackRow {
            number: p.number,
            title: p.title.clone(),
            state: p.state,
            mergeable: p.mergeable,
            checks: p.checks,
            review: p.review,
            head: p.head_ref.clone(),
            base: p.base_ref.clone(),
            depth: e.depth,
            current: Some(e.index) == s.current,
        });
        prs.push(p.clone());
    }
    (rows, prs)
}

// ---------------------------------------------------------------- the words of the actions

pub(crate) fn method_word(m: MergeMethod) -> &'static str {
    match m {
        MergeMethod::Squash => "Squash and merge",
        MergeMethod::Merge => "Merge commit",
        MergeMethod::Rebase => "Rebase and merge",
    }
}

/// The commit title a merge by `method` gives the PR; a rebase keeps the commits as they are.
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
    out.push_str("\nPlease look into the failure and fix it.");
    out
}

pub(crate) fn comment_prompt(pr: &PrSummary, c: &Comment) -> String {
    let at = match (&c.path, c.line) {
        (Some(p), Some(l)) => format!(" on {p}:{l}"),
        (Some(p), None) => format!(" on {p}"),
        _ => String::new(),
    };
    format!(
        "{} commented{at} on pull request #{} ({}):\n\n{}\n\nPull request: {}\nPlease address this comment.",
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
        Self {
            t,
            scroll,
            source: None,
            focused: false,
            dimmed: false,
            cur: None,
            stack: Vec::new(),
            stack_prs: Vec::new(),
            detail: None,
            failed: None,
            loading: false,
            generation: 0,
            passing_open: false,
            busy: None,
            note: None,
            pane: Pane::new("pr-panel", &cx.entity(), Self::draw_body, cx),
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
            self.generation += 1;
        }
        self.follow(cx);
    }

    /// The session's PRs changed: the panel shows the PR the snapshot features, and reads it again when what it
    /// shows of it is stale.
    pub fn follow(&mut self, cx: &mut Context<Self>) {
        let snap = self.source.as_ref().and_then(|s| s.service.snapshot(&s.key));
        let cur = snap.as_ref().and_then(|s| s.current()).cloned();
        let (rows, prs) = snap.as_ref().map_or_else(|| (Vec::new(), Vec::new()), rows_of);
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
            self.generation += 1;
        }
        let stale = match (&self.cur, &self.detail) {
            (Some(_), None) => self.failed.is_none() || !same_pr,
            (Some(c), Some(d)) => !same_view(&d.summary, c),
            (None, _) => false,
        };
        if stale && !self.loading {
            self.load(cx);
        } else if shown {
            cx.notify();
        }
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let (Some(src), Some(cur)) = (&self.source, &self.cur) else { return };
        self.generation += 1;
        let generation = self.generation;
        match pr_act::detail(&src.service, cur.repo.clone(), cur.number) {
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
                self.detail = Some(d);
                self.failed = None;
            }
            Ok(Err(e)) => self.failed = Some(copy::sentence(&e.to_string()).into_owned()),
            Err(gone) => self.failed = Some(unanswered(gone).text),
        }
        if let (Some(why), Some(_)) = (&self.failed, &self.detail) {
            self.note = Some(Note::error(format!("The pull request could not be read again: {why}")));
        }
        cx.notify();
    }

    /// An action ended or the PR is known to have changed: the service polls it now and the panel reads it again.
    fn changed(&mut self, cx: &mut Context<Self>) {
        if let Some(src) = &self.source {
            src.service.refresh(&src.key);
        }
        self.load(cx);
    }

    /// What the window did with a `PrEvent`.
    pub fn told(&mut self, note: Note, cx: &mut Context<Self>) {
        self.note = Some(note);
        cx.notify();
    }

    // ------------------------------------------------------------ the actions

    pub(crate) fn press(&mut self, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        self.note = None;
        let done = match act {
            Act::Open(url) => self.open(&url, cx),
            Act::TogglePassing => {
                self.passing_open = !self.passing_open;
                Ok(())
            }
            _ if self.busy.is_some() => Err(Refusal::new("Wait for the action that is running")),
            Act::Merge => self.ask_merge(window, cx),
            Act::Close => self.ask_close(window, cx),
            Act::Ready => self.ready(cx),
            Act::Rerun => self.rerun(cx),
            Act::SendCheck(i) => self.send_check(i, cx),
            Act::SendComment(i) => self.send_comment(i, cx),
            Act::MergeStack => self.ask_merge_stack(window, cx),
            Act::RebaseStack => self.rebase_stack(cx),
        };
        if let Err(why) = done {
            self.note = Some(why.note());
        }
        cx.notify();
    }

    fn open(&mut self, url: &str, cx: &mut Context<Self>) -> Outcome {
        if !url.starts_with("https://") {
            return Err(Refusal::failed("That link is not a web page"));
        }
        cx.open_url(url);
        Ok(())
    }

    fn loaded_detail(&self) -> Outcome<&PrDetail> {
        self.detail.as_ref().ok_or_else(|| Refusal::new("The pull request is still being read from GitHub"))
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

    /// What a merge needs to be refused for now: nothing to merge, a draft, or a branch that moved since the panel
    /// read it.
    fn plan_merge(&self) -> Outcome<(MergePlan, PrSummary)> {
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
        let method = d.default_merge_method().ok_or_else(|| Refusal::new("The repository allows no way to merge"))?;
        let plan = MergePlan {
            repo: s.repo.clone(),
            number: s.number,
            method,
            sha: s.head_sha.clone(),
            title: merge_title(s, method),
        };
        Ok((plan, s.clone()))
    }

    fn ask_merge(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        let (plan, s) = match self.plan_merge() {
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
        let MergePlan { repo, number, method, sha, title } = plan;
        let reply = pr_act::merge(&src.service, repo, number, method, sha, title);
        self.run(
            "merging",
            reply,
            move |_| Note::info(format!("Merged #{number} with {}", method_word(method).to_lowercase())),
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
        let status = match (&self.cur, &self.failed, &self.detail) {
            (None, ..) => Status::NoPr,
            (Some(_), Some(why), None) => Status::Failed(why),
            (Some(_), _, None) => Status::Loading,
            (Some(_), _, Some(_)) => Status::Ready,
        };
        let m = Model {
            status,
            detail: self.detail.as_ref(),
            stack: &self.stack,
            passing_open: self.passing_open,
            busy: self.busy,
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

    /// Shows `d` and `stack` as if they had been read, for the tests and the scenes.
    #[cfg(test)]
    pub(crate) fn show(&mut self, d: PrDetail, stack: Vec<StackRow>, cx: &mut Context<Self>) {
        self.generation += 1;
        self.loading = false;
        self.cur = Some(d.summary.clone());
        self.detail = Some(d);
        self.stack = stack;
        cx.notify();
    }

    /// The PR the panel shows, for the tests.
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
