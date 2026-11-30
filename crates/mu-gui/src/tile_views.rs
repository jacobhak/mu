//! The views a tile or a bar shows besides a session: jobs, review, plan, files, a subagent's transcript, a tool's
//! output and the memory editor. Each is an entity with its own state (the jobs selection, the loaded documents, the
//! editor's text), its loads over the session's host, and its keys. The drawing is in `views/`; the shell owns which
//! view a tile holds (`ViewKind`) and carries out what a view asks through `TileEvent`.
//!
//! `let _ = this.update(..)` in a task: the error is the view or its window having closed while the load waited, and
//! then there is nothing left to show it in.

use crate::bridge::HostProxy;
use crate::keys::Run;
use crate::session::SessionView;
use crate::shell::ViewKind;
use crate::theme::{Theme, ty};
use crate::views::agents::{self, Listing, Outcome as AgentOutcome};
use crate::views::composer::input::Input;
use crate::views::document::Doc;
use crate::views::files::{self, Files};
use crate::views::jobs::{self, Job, Outcome as JobOutcome};
use crate::views::line::{Line, LineEvent};
use crate::views::memory::{self, MemoryFile, Outcome as MemoryOutcome};
use crate::views::output::{self, Output};
use crate::views::plan::{self, Scope};
use crate::views::review::{self, Branch, FileDiff};
use crate::views::subagent::{self, Sub};
use crate::views::transcript::{Toggle, TranscriptState};
use crate::views::{ViewCtx, dim, text};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, KeyDownEvent, PromptButton, PromptLevel, Render,
    Subscription, Task, WeakEntity, Window, div,
};
use mu_base::events::Command;
use mu_front::block::{Block, BlockId};
use mu_front::child::ChildThen;
use mu_front::composer::Field;
use mu_front::host::results::{Applied, ResultArgs};
use mu_front::host::review::{Changes, DiffArgs, FILES_OUTLINE, OutlineArgs, OutlineLine, REVIEW_DIFF};
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::SystemTime;

/// What a tile view asks of the window.
pub enum TileEvent {
    /// The tile closes (the jobs view's `q`).
    Close,
    /// A view opens beside this one, in a tile of its own.
    Beside(ViewKind),
    /// The agent list asks the window to act on a row (open it, take it over, stop it, send it a message).
    Agents(AgentOutcome),
}

impl EventEmitter<TileEvent> for TileView {}

/// The memory editor's file: the text is in `input`, the heading in `doc`.
struct MemoryState {
    doc: memory::Doc,
    input: Input,
    path: PathBuf,
}

pub struct TileView {
    /// The view this entity draws; its session is `kind.session()`.
    kind: ViewKind,
    t: Theme,
    /// The jobs view takes the keys while its tile has the focus.
    pub(crate) focus: FocusHandle,
    /// The session the view reads, as of the last sync.
    session: Option<Entity<SessionView>>,
    focused: bool,
    dimmed: bool,
    /// The jobs view is drawn as a table (a tile) or as a list (a bar).
    wide: bool,
    jobs: jobs::State,
    /// The plan the view has asked for, and its document once it came.
    plan_path: Option<PathBuf>,
    plan: Option<Doc>,
    /// The branch's changes (review) or the directory's outline (files) the host last sent, for the directory and
    /// turn count they were read at; the files of the review shown unfolded.
    changes: Option<Result<Changes, String>>,
    outline: Option<Result<Vec<OutlineLine>, String>>,
    unfolded: HashSet<String>,
    read_at: Option<(PathBuf, bool)>,
    /// The subagent's transcript, and what its job row said when it was read.
    sub: Option<Sub>,
    sub_stamp: Option<String>,
    sub_transcript: TranscriptState,
    memory: Option<MemoryState>,
    memory_started: bool,
    /// The agent list: its selection and fields, and the rows the shell gave it.
    agents: agents::State,
    listing: Listing,
    /// A key's action changed the list's mode (`/`, `n`, `S`): GPUI runs the action before the key-down handler, so
    /// the same key must not then be typed into the field or cancel the confirmation it opened.
    mode_key: bool,
    /// The agent list's Find or Message field while `/` or `n` is on: it edits the text, and the mode keeps a copy.
    pub(crate) line: Option<Entity<Line>>,
    _line_sub: Option<Subscription>,
    tasks: Vec<Task<()>>,
}

impl TileView {
    /// The agent list's selection and mode, for the tests.
    #[cfg(test)]
    pub(crate) fn agents_state(&self) -> &agents::State {
        &self.agents
    }

    /// The rows the agent list shows now, with its filter applied (the tests).
    #[cfg(test)]
    pub(crate) fn agents_shown(&self) -> Vec<String> {
        let query = match &self.agents.mode {
            agents::Mode::Find(q) => q.as_str(),
            _ => "",
        };
        self.listing.shown(query).into_iter().map(|r| r.key.clone()).collect()
    }

    /// The agent list's field exists and holds the focus (the tests).
    #[cfg(test)]
    pub(crate) fn line_focused(&self, window: &Window, cx: &App) -> Option<bool> {
        self.line.as_ref().map(|l| l.read(cx).focused(window, cx))
    }

    /// The view's key handler holds the focus (the tests).
    #[cfg(test)]
    pub(crate) fn has_focus(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    /// The app's theme changed (`/theme`): the view draws with it from the next frame.
    pub fn set_theme(&mut self, t: Theme, cx: &mut Context<Self>) {
        if let Some(line) = &self.line {
            line.update(cx, |l, cx| l.set_theme(t.clone(), cx));
        }
        self.t = t;
        cx.notify();
    }

    /// A view of `kind`, drawn in `t`. The shell's `sync` gives it its session and focus.
    pub fn new(kind: ViewKind, t: Theme, cx: &mut Context<Self>) -> Self {
        Self {
            kind,
            t,
            focus: cx.focus_handle(),
            session: None,
            focused: false,
            dimmed: false,
            wide: true,
            jobs: jobs::State::default(),
            plan_path: None,
            plan: None,
            changes: None,
            outline: None,
            unfolded: HashSet::new(),
            read_at: None,
            sub: None,
            sub_stamp: None,
            sub_transcript: TranscriptState::default(),
            memory: None,
            memory_started: false,
            agents: agents::State::default(),
            listing: Listing::default(),
            mode_key: false,
            line: None,
            _line_sub: None,
            tasks: Vec::new(),
        }
    }

    /// The agent list's field follows its mode: made (and focused) when `/` or `n` opens one, dropped when the mode
    /// ends, which gives the list its keys back.
    fn sync_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A list with no agents draws no field, so none is made.
        let wanted = match &self.agents.mode {
            _ if self.listing.is_empty() => None,
            agents::Mode::Find(_) => Some("Find".to_string()),
            agents::Mode::Message { key, .. } => {
                let title = self.listing.shown("").into_iter().find(|r| r.key == *key).map(|r| r.title.clone());
                Some(format!("Message {}…", title.unwrap_or_default()))
            }
            _ => None,
        };
        match (wanted, self.line.is_some()) {
            (Some(placeholder), false) => {
                let t = self.t.clone();
                let line = cx.new(|cx| Line::new(&t, &placeholder, "", window, cx));
                self._line_sub = Some(cx.subscribe_in(&line, window, |this, _, ev: &LineEvent, _, cx| match ev {
                    LineEvent::Changed(text) => {
                        agents::set_text(&mut this.agents, text);
                        cx.notify();
                    }
                    LineEvent::Enter => {
                        let outcome = agents::on_enter(&mut this.agents, &this.listing);
                        this.agents_outcome(outcome, cx);
                        cx.notify();
                    }
                }));
                line.update(cx, |l, cx| l.focus(window, cx));
                self.line = Some(line);
            }
            (None, true) => {
                self.line = None;
                self._line_sub = None;
                self.focus.focus(window, cx);
            }
            _ => {}
        }
    }

    /// The rows the agent list shows now (the shell's, after a poll or a change of an agent).
    pub fn set_listing(&mut self, listing: Listing, cx: &mut Context<Self>) {
        if self.listing != listing {
            self.listing = listing;
            cx.notify();
        }
    }

    /// The shell's state for this view, after anything changed: the session it reads, whether its tile has the
    /// focus and is dimmed, and whether it is a tile (not a bar's list). Loads what the view now needs.
    pub fn sync(
        &mut self,
        session: Option<Entity<SessionView>>,
        focused: bool,
        dimmed: bool,
        wide: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.session = session;
        self.focused = focused;
        self.dimmed = dimmed;
        self.wide = wide;
        match self.kind {
            ViewKind::Plan { .. } => self.sync_plan(cx),
            ViewKind::Review { .. } | ViewKind::Files { .. } => self.sync_tree(cx),
            ViewKind::SubagentTranscript { .. } => self.sync_subagent(cx),
            ViewKind::Memory { .. } => self.sync_memory(window, cx),
            _ => {}
        }
        cx.notify();
    }

    fn host(&self, cx: &App) -> Option<HostProxy> {
        self.session.as_ref().and_then(|s| s.read(cx).host())
    }

    /// The plan document is the session's last parked plan, which the host handed out.
    fn sync_plan(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.session.clone() else { return };
        let want = session.read(cx).agent().entries().iter().rev().find_map(|e| match &e.block {
            Block::ParkedPlan { path, .. } => Some(path.clone()),
            _ => None,
        });
        if want == self.plan_path {
            return;
        }
        self.plan_path = want.clone();
        self.plan = None;
        let (Some(path), Some(host)) = (want, self.host(cx)) else { return };
        let task = cx.spawn(async move |this, cx| {
            let doc = plan::load(&host, &path).await;
            let _ = this.update(cx, |this, cx| {
                this.plan = doc.ok();
                cx.notify();
            });
        });
        self.tasks.push(task);
    }

    /// A subagent's transcript: the tail of its session file, read from the host. It is read again when the job's
    /// row changes (a tool ran, it finished).
    fn sync_subagent(&mut self, cx: &mut Context<Self>) {
        let ViewKind::SubagentTranscript { job, .. } = self.kind.clone() else { return };
        let Some(session) = self.session.clone() else { return };
        let s = session.read(cx);
        let Some(row) = s.agent().jobs.iter().find(|j| j.name == job) else { return };
        let Some(path) = row.session.clone() else { return };
        let stamp = format!("{}|{:?}|{}", row.tools, row.state, row.last);
        if self.sub_stamp.as_deref() == Some(&stamp) {
            return;
        }
        self.sub_stamp = Some(stamp);
        let host_name = s.host_name().to_string();
        let title = if job.is_empty() { subagent::title_of(&path) } else { job };
        let Some(host) = s.host() else { return };
        let task = cx.spawn(async move |this, cx| {
            let events = subagent::load(&host, path).await;
            let _ = this.update(cx, |this, cx| {
                this.sub = events.ok().map(|e| Sub::from_events(&title, &host_name, e, true));
                cx.notify();
            });
        });
        self.tasks.push(task);
    }

    /// The memory editor opens the file it was asked for, or the first memory file the plugin lists, once the host
    /// is there.
    fn sync_memory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.memory_started {
            return;
        }
        let (Some(session), Some(host)) = (self.session.clone(), self.host(cx)) else { return };
        self.memory_started = true;
        let cwd = session.read(cx).cwd().to_path_buf();
        let asked = match &self.kind {
            ViewKind::Memory { file, .. } => file.clone(),
            _ => None,
        };
        let task = cx.spawn_in(window, async move |this, cx| {
            let files: Vec<MemoryFile> = memory::files(&host, &cwd).await.unwrap_or_default();
            let Some(path) = asked.or_else(|| files.first().map(|f| f.path.clone())) else { return };
            let body = memory::load(&host, &path).await.unwrap_or_default();
            let _ = this.update_in(cx, |this, window, cx| {
                let mut input = Input::new(window, cx);
                input.with_field(window, cx, |f| f.set(&body));
                let doc = memory::Doc::of(&path, &files);
                this.memory = Some(MemoryState { doc, input, path });
                cx.notify();
            });
        });
        self.tasks.push(task);
    }

    /// The review's changes and the files' outline are read from the host when the view opens, when the session's
    /// directory changes and each time a turn ends (what the agent did is what changed).
    fn sync_tree(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.session.clone() else { return };
        let (cwd, running) = {
            let s = session.read(cx);
            (s.cwd().to_path_buf(), s.agent().running)
        };
        let key = (cwd.clone(), running);
        // A turn that began changes nothing; the read is for its end, and for the first sight of the directory.
        let stale = match &self.read_at {
            None => true,
            Some((was, was_running)) => *was != cwd || (*was_running && !running),
        };
        self.read_at = Some(key);
        if !stale {
            return;
        }
        let Some(host) = self.host(cx) else {
            self.read_at = None;
            return;
        };
        let review = matches!(self.kind, ViewKind::Review { .. });
        let task = cx.spawn(async move |this, cx| {
            if review {
                let read = crate::views::plan::call::<_, Changes>(&host, REVIEW_DIFF, &DiffArgs { cwd }).await;
                let _ = this.update(cx, |this, cx| {
                    this.changes = Some(read);
                    cx.notify();
                });
            } else {
                let args = OutlineArgs { cwd, depth: 3 };
                let read = crate::views::plan::call::<_, Vec<OutlineLine>>(&host, FILES_OUTLINE, &args).await;
                let _ = this.update(cx, |this, cx| {
                    this.outline = Some(read);
                    cx.notify();
                });
            }
        });
        self.tasks.push(task);
    }

    /// A click on a file of the review: its diff unfolds, or folds again.
    fn toggle_file(&mut self, path: String, cx: &mut Context<Self>) {
        if !self.unfolded.remove(&path) {
            self.unfolded.insert(path);
        }
        cx.notify();
    }

    /// A file of the host was written (an external edit ended): the memory editor on it reads it again.
    pub fn file_written(&mut self, path: &std::path::Path, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.memory.as_ref().filter(|m| m.path == path) else { return };
        let Some(host) = self.host(cx) else { return };
        let path = m.path.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let Ok(body) = memory::load(&host, &path).await else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(m) = this.memory.as_mut() {
                    m.input.with_field(window, cx, |f| f.set(&body));
                }
                cx.notify();
            });
        });
        self.tasks.push(task);
    }

    /// The jobs of the session, as the jobs view shows them now.
    fn job_rows(&self, cx: &App) -> Vec<Job> {
        self.session.as_ref().map(|s| jobs::rows(s.read(cx).agent(), SystemTime::now())).unwrap_or_default()
    }

    /// Says `line` in the session's transcript.
    fn say(&self, line: &str, cx: &mut Context<Self>) {
        if let Some(s) = &self.session {
            s.update(cx, |s, _| s.say(line));
        }
    }

    /// Sends `c` to the session's agent.
    fn command(&self, c: Command, cx: &mut Context<Self>) {
        if let Some(s) = &self.session {
            s.update(cx, |s, _| {
                s.command(c);
            });
        }
    }

    /// The scope a document view names: the session it is pinned to, or the session it follows.
    fn scope(&self, cx: &App) -> Scope {
        let pinned = matches!(
            self.kind,
            ViewKind::Review { pinned: true, .. }
                | ViewKind::Plan { pinned: true, .. }
                | ViewKind::Files { pinned: true, .. }
        );
        match (&self.session, pinned) {
            (Some(s), true) => Scope::Pinned(s.read(cx).title()),
            _ => Scope::Following,
        }
    }

    /// A key of the agent list's contexts (`jobs`, or `jobs_input` and `jobs_confirm` while a field or a
    /// confirmation takes them). The window's actions pass through.
    fn on_agents_run(&mut self, run: &Run, window: &mut Window, cx: &mut Context<Self>) {
        cx.propagate();
        let before = self.agents.mode.clone();
        let outcome = agents::on_action(&mut self.agents, &self.listing, run.ctx, run.name);
        self.mode_key = self.agents.mode != before;
        self.agents_outcome(outcome, cx);
        self.sync_line(window, cx);
        cx.notify();
    }

    /// Any key but `y` cancels a confirmation (`y` is the `jobs_confirm` action's, so it is left to it). The
    /// fields take their own keys.
    fn on_agents_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.mode_key) {
            return;
        }
        if !matches!(self.agents.mode, agents::Mode::Confirm(_)) || ev.keystroke.key == "y" {
            return;
        }
        agents::cancel_confirm(&mut self.agents);
        cx.stop_propagation();
        cx.notify();
    }

    /// A click on row `at` of the agent list: it opens (in the focused tile, or in the tile that already shows it).
    /// A click ends a message or a confirmation that was waiting.
    fn pick_agent(&mut self, at: usize, cx: &mut Context<Self>) {
        agents::cancel_confirm(&mut self.agents);
        if matches!(self.agents.mode, agents::Mode::Message { .. }) {
            self.agents.mode = agents::Mode::Plain;
        }
        self.agents.at = at;
        let outcome = agents::on_enter(&mut self.agents, &self.listing);
        self.agents_outcome(outcome, cx);
        cx.notify();
    }

    fn agents_outcome(&mut self, outcome: Option<AgentOutcome>, cx: &mut Context<Self>) {
        match outcome {
            None => {}
            Some(AgentOutcome::Close) => cx.emit(TileEvent::Close),
            Some(o) => cx.emit(TileEvent::Agents(o)),
        }
    }

    /// A key of the `jobs` context, carried out here or by the session.
    fn on_run(&mut self, run: &Run, window: &mut Window, cx: &mut Context<Self>) {
        // The window's actions pass through to the shell.
        cx.propagate();
        let rows = self.job_rows(cx);
        if let Some(outcome) = jobs::on_action(&mut self.jobs, &rows, run.ctx, run.name) {
            self.jobs_outcome(outcome, rows, window, cx);
        }
        cx.notify();
    }

    fn jobs_outcome(&mut self, outcome: JobOutcome, rows: Vec<Job>, window: &mut Window, cx: &mut Context<Self>) {
        match outcome {
            JobOutcome::Close => cx.emit(TileEvent::Close),
            JobOutcome::Open(i) => {
                let (Some(job), Some(session)) = (rows.get(i), self.kind.session()) else { return };
                if job.has_session {
                    cx.emit(TileEvent::Beside(ViewKind::SubagentTranscript { session, job: job.name.clone() }));
                } else {
                    self.say("a bash job's output is in its row below the table", cx);
                }
            }
            JobOutcome::Kill(name) => self.command(Command::KillJobs(Some(name)), cx),
            JobOutcome::KillAll { running } => self.confirm_kill_all(running, window, cx),
            JobOutcome::Diff { result, .. } => self.load_diff(result, cx),
            JobOutcome::Apply { result, .. } => self.apply(result, cx),
            JobOutcome::OpenPorts { ports, .. } => {
                let Some(lowest) = ports.iter().copied().min() else { return };
                cx.open_url(&format!("http://localhost:{lowest}"));
                self.jobs.forwarded();
            }
        }
    }

    /// `X`: cancels every running job once a native alert says so.
    fn confirm_kill_all(&mut self, running: usize, window: &mut Window, cx: &mut Context<Self>) {
        let answers = [PromptButton::ok("Cancel Jobs"), PromptButton::cancel("Keep Running")];
        let title =
            if running == 1 { "Cancel 1 running job?".to_string() } else { format!("Cancel {running} running jobs?") };
        let answer = window.prompt(
            PromptLevel::Warning,
            &title,
            Some("The jobs stop where they are. Their results are kept."),
            &answers,
            cx,
        );
        let task = cx.spawn(async move |this, cx| {
            if matches!(answer.await, Ok(0)) {
                let _ = this.update(cx, |this, cx| this.command(Command::KillJobs(None), cx));
            }
        });
        self.tasks.push(task);
    }

    /// `d`: the finished job's diff, read from the host, is what the jobs view shows below its table.
    fn load_diff(&mut self, result: ResultArgs, cx: &mut Context<Self>) {
        let Some(host) = self.host(cx) else { return };
        let task = cx.spawn(async move |this, cx| {
            let diff = jobs::load_diff(&host, &result).await;
            let _ = this.update(cx, |this, cx| {
                match diff {
                    Ok(d) => this.jobs.show_diff(d),
                    Err(e) => this.say(&e, cx),
                }
                cx.notify();
            });
        });
        self.tasks.push(task);
    }

    /// `a`: the finished job's result is applied to the branch on the host, with a three-way merge.
    fn apply(&mut self, result: ResultArgs, cx: &mut Context<Self>) {
        let Some(host) = self.host(cx) else { return };
        let task = cx.spawn(async move |this, cx| {
            let applied: Result<Applied, String> = jobs::apply(&host, &result).await;
            let _ = this.update(cx, |this, cx| {
                let line = match applied {
                    Ok(a) if a.conflicts.is_empty() => format!("applied {} files", a.files),
                    Ok(a) => format!("applied {} files; conflicts in {}", a.files, a.conflicts.join(", ")),
                    Err(e) => format!("cannot apply the result: {e}"),
                };
                this.say(&line, cx);
            });
        });
        self.tasks.push(task);
    }

    /// The memory editor's buttons: Save writes the text to the host; Open in External Editor runs the editor.
    fn memory_press(&mut self, outcome: MemoryOutcome, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = &self.memory else { return };
        let (text, path) = (m.input.text(cx), m.path.clone());
        match outcome {
            MemoryOutcome::Save => {
                let Some(host) = self.host(cx) else { return };
                let task = cx.spawn(async move |this, cx| {
                    let saved = memory::save(&host, &path, text).await;
                    let _ = this.update(cx, |this, cx| {
                        let line = match saved {
                            Ok(()) => "memory saved".to_string(),
                            Err(e) => format!("cannot save the memory file: {e}"),
                        };
                        this.say(&line, cx);
                    });
                });
                self.tasks.push(task);
            }
            MemoryOutcome::OpenExternal => {
                if let Some(s) = self.session.clone() {
                    s.update(cx, |s, cx| {
                        s.edit_host_file(path, true, "memory file", ChildThen::MemoryEdit, window, cx)
                    });
                }
            }
        }
    }

    /// What a view shows while it has nothing to show yet, in its tile's chrome.
    fn empty(&self, what: &str) -> AnyElement {
        let c = ViewCtx { t: &self.t, focused: self.focused, dimmed: self.dimmed };
        dim(
            &c,
            div()
                .flex()
                .size_full()
                .items_center()
                .justify_center()
                .child(text(&self.t, ty::BODY).child(what.to_string())),
        )
        .into_any_element()
    }
}

impl Render for TileView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.kind == ViewKind::Agents {
            self.sync_line(window, cx);
        }
        let session = self.session.clone();
        let agent = session.as_ref().map(|s| s.read(cx).agent());
        let c = ViewCtx { t: &self.t, focused: self.focused, dimmed: self.dimmed };
        match &self.kind {
            ViewKind::Jobs { .. } => {
                let rows = self.job_rows(cx);
                div()
                    .size_full()
                    .min_h_0()
                    .track_focus(&self.focus)
                    .key_context("jobs")
                    .on_action(cx.listener(|this, run: &Run, window, cx| this.on_run(run, window, cx)))
                    .child(jobs::view(&c, self.wide, &rows, &self.jobs))
                    .into_any_element()
            }
            ViewKind::Review { .. } => match &self.changes {
                Some(Ok(changes)) => {
                    let files: Vec<FileDiff> = changes
                        .files
                        .iter()
                        .map(|f| FileDiff {
                            path: f.path.clone(),
                            plus: f.plus,
                            minus: f.minus,
                            diff: f.diff.clone(),
                            expanded: self.unfolded.contains(&f.path),
                        })
                        .collect();
                    let branch = Branch {
                        scope: changes.scope.clone(),
                        plus: files.iter().map(|f| f.plus).sum(),
                        minus: files.iter().map(|f| f.minus).sum(),
                        files,
                    };
                    let weak: WeakEntity<Self> = cx.weak_entity();
                    let toggle: review::Toggle = Rc::new(move |path, _, cx: &mut App| {
                        let _ = weak.update(cx, |this, cx| this.toggle_file(path, cx));
                    });
                    review::view(&c, &self.scope(cx), &branch, Some(&toggle))
                }
                Some(Err(why)) => self.empty(&format!("The changes cannot be read: {why}")),
                None => self.empty("Reading the changes from the host"),
            },
            // The plan under review is the current document; without one, the last parked plan.
            ViewKind::Plan { .. } => {
                let current = session.as_ref().and_then(|s| s.read(cx).plan_under_review()).map(|(title, text)| Doc {
                    kind: "Plan review".into(),
                    title,
                    body: mu_front::text::markdown::Markdown::new(text),
                });
                plan::view(&c, &self.scope(cx), current.as_ref().or(self.plan.as_ref()))
            }
            // The recent files are the session's own; the outline is the host's. A host that cannot list its
            // directory leaves the outline out.
            ViewKind::Files { .. } => match agent {
                Some(a) => {
                    let outline = match &self.outline {
                        Some(Ok(lines)) => lines
                            .iter()
                            .map(|l| files::Outline { name: l.name.clone(), depth: l.depth, dir: l.dir })
                            .collect(),
                        _ => Vec::new(),
                    };
                    files::view(&c, &self.scope(cx), &Files::of(a, outline))
                }
                None => self.empty("No session"),
            },
            ViewKind::SubagentTranscript { .. } => match &self.sub {
                Some(sub) => {
                    let toggle: Toggle = Rc::new(|_: BlockId, _, _| {});
                    subagent::view(&c, sub, &self.sub_transcript, &toggle)
                }
                None => self.empty("Reading the subagent's transcript"),
            },
            ViewKind::ToolOutput { block, .. } => {
                let out = agent.and_then(|a| a.entry(*block).and_then(|e| Output::of(e, a.home())));
                match out {
                    Some(out) => output::view(&c, &out),
                    None => self.empty("This output is no longer in the transcript"),
                }
            }
            ViewKind::Memory { .. } => match &self.memory {
                Some(m) => {
                    let weak: WeakEntity<Self> = cx.weak_entity();
                    let press: memory::Press = Rc::new(move |outcome, window, cx: &mut App| {
                        let _ = weak.update(cx, |this, cx| this.memory_press(outcome, window, cx));
                    });
                    memory::view(&c, &m.doc, &m.input, &press)
                }
                None => self.empty("Reading the memory file from the host"),
            },
            ViewKind::Agents => {
                let ctx = match self.agents.mode {
                    agents::Mode::Plain => "jobs",
                    agents::Mode::Confirm(_) => "jobs_confirm",
                    agents::Mode::Find(_) | agents::Mode::Message { .. } => "jobs_input",
                };
                let weak: WeakEntity<Self> = cx.weak_entity();
                let pick: agents::Pick = Rc::new(move |at, _, cx: &mut App| {
                    let _ = weak.update(cx, |this, cx| this.pick_agent(at, cx));
                });
                div()
                    .size_full()
                    .min_h_0()
                    .track_focus(&self.focus)
                    .key_context(ctx)
                    .on_action(cx.listener(|this, run: &Run, window, cx| this.on_agents_run(run, window, cx)))
                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| this.on_agents_key(ev, cx)))
                    .child(agents::view(&c, self.wide, &self.listing, &self.agents, Some(&pick), self.line.as_ref()))
                    .into_any_element()
            }
            // The shell draws the session tiles.
            ViewKind::Session(_) => div().into_any_element(),
        }
    }
}
