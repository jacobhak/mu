//! The views a tile or a bar shows besides a session: jobs, review, plan, files, a subagent's transcript, a tool's
//! output and the memory editor. Each is an entity with its own state (the jobs selection, the loaded documents, the
//! editor's text), its loads over the session's host, and its keys. The drawing is in `views/`; the shell owns which
//! view a tile holds (`ViewKind`) and carries out what a view asks through `TileEvent`.
//!
//! `let _ = this.update(..)` in a task: the error is the view or its window having closed while the load waited, and
//! then there is nothing left to show it in. What an action or a load reports goes to `note`, a line in the tile.

use crate::bridge::HostProxy;
use crate::keys::{self, Prim, Run};
use crate::pr_panel::{PrEvent, PrPanel, Source};
use crate::session::SessionView;
use crate::shell::{SessionKey, ViewKind};
use crate::theme::{Theme, ty};
use crate::ux::{self, Confirmed, Note, note_line};
use crate::views::agents::{self, Listing, Outcome as AgentOutcome};
use crate::views::composer::input::Input;
use crate::views::document::Doc;
use crate::views::files::{self, Files};
use crate::views::jobs::{self, Job, Outcome as JobOutcome};
use crate::views::line::{Line, LineEvent};
use crate::views::markdown::{RenderedText, TextDrag, TextTouch};
use crate::views::memory::{self, MemoryFile, Outcome as MemoryOutcome};
use crate::views::output::{self, Output};
use crate::views::plan::{self, Scope};
use crate::views::pr::pulls;
use crate::views::review::{self, Branch, FileDiff};
use crate::views::subagent::{self, Sub};
use crate::views::transcript::{self, BlockTextSelection, RowId, TextTarget, Toggle, Touch, TranscriptState, UnitKey};
use crate::views::{ViewCtx, dim, text};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClipboardItem, Context, Div, Entity, EventEmitter, FocusHandle, KeyDownEvent, MouseButton,
    MouseDownEvent, Render, Subscription, Task, WeakEntity, Window, div,
};
use mu_base::config::{JumpCount, OpenSession};
use mu_base::events::Command;
use mu_front::block::Block;
use mu_front::child::ChildThen;
use mu_front::composer::Field;
use mu_front::host::review::{Changes, DiffArgs, FILES_OUTLINE, OutlineArgs, OutlineLine, REVIEW_DIFF};
use mu_front::keymap::{self, Keymap};
use mu_front::keys::Mods;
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
    /// The PR panel asks for a prompt to go to an agent of `session`'s window (a check or a comment to address, a
    /// stack to rebase).
    Pr {
        session: SessionKey,
        ev: PrEvent,
    },
    PrReview {
        session: SessionKey,
        detail: std::sync::Arc<mu_github::PrDetail>,
    },
    Pulls(pulls::Event),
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
    km: Rc<Keymap>,
    /// `[gui] shortcut_hints`, and `[gui] jump_counts`, which says which rows the agent keys' hints go beside.
    hints: bool,
    jump_counts: JumpCount,
    /// The jobs view takes the keys while its tile has the focus.
    pub(crate) focus: FocusHandle,
    /// The session the view reads, as of the last sync.
    session: Option<Entity<SessionView>>,
    /// The session's replay epoch when a `ViewKind::ToolOutput` tile first bound to its block.
    output_epoch: Option<u64>,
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
    /// Output tiles share the transcript's selection state without handling its other actions.
    sub_transcript: TranscriptState,
    drag: TextDrag,
    dragged: Option<TextTarget>,
    memory: Option<MemoryState>,
    memory_started: bool,
    /// What the last action or load of this view reported, drawn under the view.
    note: Option<Note>,
    /// The agent list: its selection and fields, and the rows the shell gave it.
    agents: agents::State,
    listing: Listing,
    /// The rows the agent number keys reach, drawn with their numbers while the keys' modifier is held.
    numbers: Vec<String>,
    /// The agent row under the pointer, which shows its Archive button.
    agent_hover: Option<String>,
    /// A key's action changed the list's mode (`/`, `n`, `S`): GPUI runs the action before the key-down handler, so
    /// the same key must not then be typed into the field or cancel the confirmation it opened.
    mode_key: bool,
    /// The agent list's Find or Message field while `/` or `n` is on: it edits the text, and the mode keeps a copy.
    pub(crate) line: Option<Entity<Line>>,
    _line_sub: Option<Subscription>,
    /// Scroll handle for scrollable tile views (Review, Plan, Files, ToolOutput, SubagentTranscript).
    scroll: gpui::ScrollHandle,
    /// Scroll handle for the Jobs detail/output/diff card.
    jobs_scroll: gpui::ScrollHandle,
    /// Per-view scroll state for the Agents list, indexed by `usize::from(wide)` so a sidebar and a tile never share height.
    agents_scroll: [crate::views::PinnedScroll; 2],
    /// Selected file index in Review view.
    review_at: usize,
    tasks: Vec<Task<()>>,
    /// The PR panel, for a `ViewKind::Pr` view, and its events.
    pr: Option<Entity<PrPanel>>,
    pr_diff: Option<Entity<crate::pr_diff::PrDiff>>,
    _pr_sub: Option<Subscription>,
    usage: Option<Entity<crate::usage_panel::UsagePanel>>,
    pulls: Option<Entity<pulls::Pulls>>,
    _pulls_sub: Option<Subscription>,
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

    /// Whether the view is currently dimmed (the tests).
    #[cfg(test)]
    pub(crate) fn is_dimmed(&self) -> bool {
        self.dimmed
    }

    /// The app's theme changed (`/theme`): the view draws with it from the next frame.
    pub fn set_theme(&mut self, t: Theme, cx: &mut Context<Self>) {
        if let Some(line) = &self.line {
            line.update(cx, |l, cx| l.set_theme(t.clone(), cx));
        }
        if let Some(pr) = &self.pr {
            pr.update(cx, |p, cx| p.set_theme(t.clone(), cx));
        }
        if let Some(usage) = &self.usage {
            usage.update(cx, |p, cx| p.set_theme(t.clone(), cx));
        }
        if let Some(pulls) = &self.pulls {
            pulls.update(cx, |p, cx| p.set_theme(t.clone(), cx));
        }
        self.t = t;
        cx.notify();
    }

    /// The keymap changed (Settings wrote a key): the view reads its keys from it from now on.
    pub fn set_keymap(&mut self, km: Rc<Keymap>) {
        self.km = km;
    }

    /// `[gui] shortcut_hints` or `[gui] jump_counts` changed.
    pub fn set_hints(&mut self, on: bool, counts: JumpCount, cx: &mut Context<Self>) {
        if self.hints != on || self.jump_counts != counts {
            self.hints = on;
            self.jump_counts = counts;
            if let Some(diff) = &self.pr_diff {
                diff.update(cx, |diff, cx| diff.set_hints(self.km.clone(), on, cx));
            }
            if let Some(usage) = &self.usage {
                usage.update(cx, |usage, cx| usage.set_hints(on, cx));
            }
            cx.notify();
        }
    }

    /// A view of `kind`, drawn in `t`. The shell's `sync` gives it its session and focus.
    pub fn new(kind: ViewKind, t: Theme, km: Rc<Keymap>, cx: &mut Context<Self>) -> Self {
        let scroll = gpui::ScrollHandle::new();
        let pr = matches!(kind, ViewKind::Pr { .. }).then(|| {
            let (t, scroll) = (t.clone(), scroll.clone());
            cx.new(|cx| PrPanel::new(t, scroll, cx))
        });
        let pulls = (kind == ViewKind::PullRequests).then(|| cx.new(|cx| pulls::Pulls::new(t.clone(), cx)));
        let pulls_sub = pulls
            .as_ref()
            .map(|view| cx.subscribe(view, |_, _, ev: &pulls::Event, cx| cx.emit(TileEvent::Pulls(ev.clone()))));
        let session = kind.session();
        let pr_sub = pr.as_ref().zip(session).map(|(p, session)| {
            cx.subscribe(p, move |_, _, ev: &PrEvent, cx| cx.emit(TileEvent::Pr { session, ev: ev.clone() }))
        });
        let weak: WeakEntity<Self> = cx.weak_entity();
        let pointer: transcript::Pointer = Rc::new(move |touch, _, cx: &mut App| {
            if let Touch::Rendered(target, touch, spans) = touch {
                ux::gone::update(&weak, cx, |this, cx| this.select(target, touch, spans, cx));
            }
        });
        Self {
            kind,
            t,
            km,
            hints: true,
            jump_counts: JumpCount::Shown,
            focus: cx.focus_handle(),
            session: None,
            output_epoch: None,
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
            sub_transcript: TranscriptState { selection_only: Some(pointer), ..Default::default() },
            drag: TextDrag::default(),
            dragged: None,
            memory: None,
            memory_started: false,
            note: None,
            agents: agents::State::default(),
            listing: Listing::default(),
            numbers: Vec::new(),
            agent_hover: None,
            mode_key: false,
            line: None,
            _line_sub: None,
            scroll,
            jobs_scroll: gpui::ScrollHandle::new(),
            agents_scroll: [crate::views::PinnedScroll::new(), crate::views::PinnedScroll::new()],
            review_at: 0,
            tasks: Vec::new(),
            pr,
            pr_diff: None,
            _pr_sub: pr_sub,
            usage: None,
            pulls,
            _pulls_sub: pulls_sub,
        }
    }

    fn select(&mut self, target: TextTarget, touch: TextTouch, spans: RenderedText, cx: &mut Context<Self>) {
        if matches!(touch, TextTouch::Over { .. }) && self.dragged.as_ref() != Some(&target) {
            return;
        }
        self.drag.update(touch);
        self.sub_transcript.text_selection =
            self.drag.range().map(|range| BlockTextSelection { target: target.clone(), range, spans });
        self.dragged = Some(target);
        cx.notify();
    }

    fn selectable(&self, root: Div, cx: &Context<Self>) -> Div {
        root.capture_any_mouse_down(cx.listener(|this, ev: &MouseDownEvent, window, cx| {
            if ev.button == MouseButton::Left {
                // The text's own handler stops the press before it would focus the view.
                window.focus(&this.focus, cx);
                this.drag = TextDrag::default();
                this.dragged = None;
                if this.sub_transcript.text_selection.take().is_some() {
                    cx.notify();
                }
            }
        }))
        .capture_action(cx.listener(|this, _: &gpui_component::input::Copy, _, cx| {
            if let Some(selection) = &this.sub_transcript.text_selection {
                let text = selection.spans.extract(selection.range);
                if text.is_empty() {
                    return;
                }
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                cx.stop_propagation();
            }
        }))
    }

    pub(crate) fn show_limits(&self, cx: &mut App) {
        if let Some(panel) = &self.usage {
            panel.update(cx, |p, cx| p.select_tab(crate::views::usage::Tab::Limits, cx));
        }
    }

    pub(crate) fn start_usage(
        &mut self,
        home: mu_common::paths::Home,
        host: crate::bridge::HostProxy,
        cx: &mut Context<Self>,
    ) {
        let t = self.t.clone();
        let hints = self.hints;
        self.usage = Some(cx.new(|cx| crate::usage_panel::UsagePanel::new(t, home, host, hints, cx)));
    }

    /// Where the PR panel reads its PR from (`None`: PR features are off).
    pub fn set_pr_source(&mut self, source: Option<Source>, cx: &mut Context<Self>) {
        if let Some(pr) = &self.pr {
            pr.update(cx, |p, cx| p.set_source(source, cx));
        }
    }

    /// What the window did with the PR panel's prompt: the panel says it.
    pub fn pr_told(&mut self, note: Note, cx: &mut Context<Self>) {
        if let Some(pr) = &self.pr {
            pr.update(cx, |p, cx| p.told(note, cx));
        }
    }

    pub(crate) fn pulls(&self) -> Option<Entity<pulls::Pulls>> {
        self.pulls.clone()
    }

    pub(crate) fn pr_panel(&self) -> Option<Entity<PrPanel>> {
        self.pr.clone()
    }

    pub(crate) fn set_pr_diff(&mut self, diff: Entity<crate::pr_diff::PrDiff>, cx: &mut Context<Self>) {
        diff.update(cx, |d, cx| d.set_hints(self.km.clone(), self.hints, cx));
        if let ViewKind::PrDiff { session } = self.kind {
            self._pr_sub = Some(cx.subscribe(&diff, move |_, _, ev: &crate::pr_diff::ReviewUpdated, cx| {
                cx.emit(TileEvent::PrReview { session, detail: std::sync::Arc::new(ev.0.clone()) });
            }));
        }
        self.pr_diff = Some(diff);
        cx.notify();
    }

    pub(crate) fn pr_diff(&self) -> Option<Entity<crate::pr_diff::PrDiff>> {
        self.pr_diff.clone()
    }

    /// Gives GPUI keyboard focus to this tile view (its editor/line input when active, else its own focus handle).
    pub fn focus_view(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(diff) = &self.pr_diff {
            let focus = diff.read(cx).focus_handle();
            if !focus.contains_focused(window, cx) && !diff.update(cx, |d, cx| d.focus_review_input(window, cx)) {
                window.focus(&focus, cx);
            }
            return;
        }
        if let Some(m) = &self.memory {
            if !m.input.focused(window, cx) {
                m.input.focus(window, cx);
            }
            return;
        }
        if let Some(line) = &self.line {
            let h = line.read(cx).focus_handle(cx);
            if !h.is_focused(window) {
                window.focus(&h, cx);
            }
            return;
        }
        if !self.focus.contains_focused(window, cx) {
            window.focus(&self.focus, cx);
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
                // gate: allow(swallowed-error) a row that is gone leaves the title out of the placeholder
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

    /// The rows the agent number keys count, in their order: those the list draws (with its search), or only those
    /// its last frame had on screen. A list not drawn yet counts every row it would draw.
    pub fn jump_rows(&self, count: JumpCount) -> Vec<String> {
        let q = match &self.agents.mode {
            agents::Mode::Find(q) => q.as_str(),
            _ => "",
        };
        let shown: Vec<String> = self.listing.shown(q).into_iter().map(|r| r.key.clone()).collect();
        if count == JumpCount::Shown {
            return shown;
        }
        let children = agents::row_children(&self.listing, &self.agents, self.wide);
        match self.agents_scroll[usize::from(self.wide)].in_view(&children) {
            Some(seen) => shown.into_iter().zip(children).filter(|(_, c)| seen.contains(c)).map(|(k, _)| k).collect(),
            None => shown,
        }
    }

    /// Draws `numbers` beside their rows (the agent keys' modifier is held), or no numbers.
    pub fn set_numbers(&mut self, numbers: Vec<String>, cx: &mut Context<Self>) {
        if self.numbers != numbers {
            self.numbers = numbers;
            cx.notify();
        }
    }

    /// The rows the agent list shows now (the shell's, after a poll or a change of an agent).
    pub fn set_listing(&mut self, listing: Listing, cx: &mut Context<Self>) {
        if self.listing != listing {
            self.listing = listing;
            // A row that left the list takes the pointer's hover with it, since its own leave never comes.
            if self.agent_hover.as_ref().is_some_and(|k| !self.listing.rows.iter().any(|r| r.key == *k)) {
                self.agent_hover = None;
            }
            if !self.focused {
                self.sync_agent_selection();
            }
            cx.notify();
        }
    }

    /// Moves the agent list's cursor to the focused session's row, when it is shown.
    fn sync_agent_selection(&mut self) {
        if let Some(at) = self.listing.focused_index(&self.agents) {
            self.agents.at = at;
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
        let was_focused = self.focused;
        self.session = session;
        self.focused = focused;
        self.dimmed = dimmed;
        self.wide = wide;
        match self.kind {
            ViewKind::Agents if focused != was_focused => self.sync_agent_selection(),
            ViewKind::PullRequests => {
                if let Some(pulls) = &self.pulls {
                    pulls.update(cx, |p, cx| p.focus(focused, cx));
                }
            }
            ViewKind::Plan { .. } => self.sync_plan(cx),
            ViewKind::Pr { .. } => {
                if let Some(pr) = &self.pr {
                    pr.update(cx, |p, cx| p.set_tile(focused, dimmed, cx));
                }
            }
            ViewKind::Review { .. } | ViewKind::Files { .. } => self.sync_tree(cx),
            ViewKind::SubagentTranscript { .. } => self.sync_subagent(cx),
            ViewKind::Memory { .. } => self.sync_memory(window, cx),
            ViewKind::ToolOutput { block, .. } => {
                if let Some(session) = &self.session {
                    let epoch = session.read(cx).replay_epoch();
                    let bound = *self.output_epoch.get_or_insert(epoch);
                    if bound == epoch {
                        let tile = cx.weak_entity();
                        session.update(cx, |s, cx| s.show_output(tile, block, window, cx));
                    }
                }
            }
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
            ux::gone::update(&this, cx, |this, cx| {
                match doc {
                    Ok(doc) => this.plan = Some(doc),
                    Err(e) => this.tell(Note::error(format!("The plan cannot be read: {e}")), cx),
                }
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
        let (host_name, blobs) = (s.host_name().to_string(), s.home().clone());
        let title = if job.is_empty() { subagent::title_of(&path) } else { job };
        let Some(host) = s.host() else { return };
        let task = cx.spawn(async move |this, cx| {
            let events = subagent::load(&host, path).await;
            ux::gone::update(&this, cx, |this, cx| {
                match events {
                    Ok(e) => this.sub = Some(Sub::from_events(&title, &host_name, blobs, e, true)),
                    Err(e) => {
                        this.sub = None;
                        this.tell(Note::error(format!("The subagent's transcript cannot be read: {e}")), cx);
                    }
                }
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
            let loaded = async {
                let files: Vec<MemoryFile> = memory::files(&host, &cwd).await?;
                let Some(path) = asked.or_else(|| files.first().map(|f| f.path.clone())) else { return Ok(None) };
                let body = memory::load(&host, &path).await?;
                Ok::<_, String>(Some((files, path, body)))
            }
            .await;
            let (files, path, body) = match loaded {
                Ok(Some(loaded)) => loaded,
                Ok(None) => return,
                Err(e) => {
                    ux::gone::update(&this, cx, |this, cx| {
                        this.tell(Note::error(format!("The memory file cannot be read: {e}")), cx);
                    });
                    return;
                }
            };
            ux::gone::update_in(&this, cx, |this, window, cx| {
                let mut input = Input::new(window, cx);
                input.with_field(window, cx, |f| f.set(&body));
                if this.focused {
                    input.focus(window, cx);
                }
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
                ux::gone::update(&this, cx, |this, cx| {
                    this.changes = Some(read);
                    cx.notify();
                });
            } else {
                let args = OutlineArgs { cwd, depth: 3 };
                let read = crate::views::plan::call::<_, Vec<OutlineLine>>(&host, FILES_OUTLINE, &args).await;
                ux::gone::update(&this, cx, |this, cx| {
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
            let body = memory::load(&host, &path).await;
            ux::gone::update_in(&this, cx, |this, window, cx| {
                match body {
                    Ok(body) => {
                        if let Some(m) = this.memory.as_mut() {
                            m.input.with_field(window, cx, |f| f.set(&body));
                        }
                    }
                    Err(e) => this.tell(Note::error(format!("The memory file cannot be read again: {e}")), cx),
                }
                cx.notify();
            });
        });
        self.tasks.push(task);
    }

    /// The jobs of the session, as the jobs view shows them now.
    fn job_rows(&self, cx: &App) -> Vec<Job> {
        // gate: allow(swallowed-error) a view with no session has no jobs to list
        self.session.as_ref().map(|s| jobs::rows(s.read(cx).agent(), SystemTime::now())).unwrap_or_default()
    }

    /// Shows `note` under this view: the answer to what the user did here.
    fn tell(&mut self, note: Note, cx: &mut Context<Self>) {
        self.note = Some(note);
        cx.notify();
    }

    /// Cancels the job `name`, or every running job, on the session's agent.
    fn kill_jobs(&mut self, name: Option<String>, _: Confirmed, cx: &mut Context<Self>) {
        let Some(s) = self.session.clone() else {
            return self.tell(Note::error("This view has no session to send that to."), cx);
        };
        s.update(cx, |s, _| {
            s.command(Command::KillJobs(name));
        });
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

    /// A key of the agent list's contexts (`jobs`, or `jobs_input` while a field takes them). The window's actions
    /// pass through.
    fn on_agents_run(&mut self, run: &Run, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(run.ctx, "jobs" | "jobs_input") {
            cx.propagate();
            return;
        }
        let before = self.agents.mode.clone();
        self.note = None;
        let outcome = agents::on_action(&mut self.agents, &self.listing, run.ctx, run.name);
        self.mode_key = self.agents.mode != before;
        self.agents_outcome(outcome, cx);
        self.sync_line(window, cx);
        cx.notify();
    }

    /// In Find mode, Up/Down/Ctrl+P/Ctrl+N move the selection through the filtered results.
    fn on_agents_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.mode_key) {
            return;
        }
        if matches!(self.agents.mode, agents::Mode::Find(_)) {
            let dir = match keys::key_of(&ev.keystroke).and_then(|k| keys::motion(&k, false)) {
                Some(keys::Move::Down) => Some("down"),
                Some(keys::Move::Up) => Some("up"),
                _ => None,
            };
            if let Some(name) = dir {
                if let Err(why) = agents::on_action(&mut self.agents, &self.listing, "jobs", name) {
                    self.tell(why.into(), cx);
                }
                cx.stop_propagation();
                cx.notify();
            }
        }
    }

    /// A click on row `at` of the agent list: it opens where `[gui] open_session` says, or where `how` (a modifier
    /// held) asks. A click ends a message that was waiting.
    fn pick_agent(&mut self, at: usize, how: Option<OpenSession>, cx: &mut Context<Self>) {
        if matches!(self.agents.mode, agents::Mode::Message { .. }) {
            self.agents.mode = agents::Mode::Plain;
        }
        self.agents.at = at;
        let outcome = match (agents::on_enter(&mut self.agents, &self.listing), how) {
            (Ok(Some(AgentOutcome::Open(key))), Some(how)) => Ok(Some(AgentOutcome::OpenAs(key, how))),
            (outcome, _) => outcome,
        };
        self.agents_outcome(outcome, cx);
        cx.notify();
    }

    fn agents_outcome(&mut self, outcome: agents::Reply, cx: &mut Context<Self>) {
        match outcome {
            Err(why) => self.tell(why.into(), cx),
            Ok(None) => {}
            Ok(Some(AgentOutcome::Close)) => cx.emit(TileEvent::Close),
            Ok(Some(o)) => cx.emit(TileEvent::Agents(o)),
        }
    }

    /// A key of the `jobs` context, carried out here or by the session.
    fn on_run(&mut self, run: &Run, window: &mut Window, cx: &mut Context<Self>) {
        if run.ctx != "jobs" {
            cx.propagate();
            return;
        }
        let rows = self.job_rows(cx);
        self.note = None;
        match jobs::on_action(&mut self.jobs, &rows, run.ctx, run.name) {
            Ok(Some(outcome)) => self.jobs_outcome(outcome, rows, window, cx),
            Ok(None) => {}
            Err(why) => self.tell(why.into(), cx),
        }
        cx.notify();
    }

    fn jobs_outcome(&mut self, outcome: JobOutcome, rows: Vec<Job>, window: &mut Window, cx: &mut Context<Self>) {
        match outcome {
            JobOutcome::Close => cx.emit(TileEvent::Close),
            JobOutcome::Open(i) => {
                let (Some(job), Some(session)) = (rows.get(i), self.kind.session()) else {
                    return self.tell(Note::info("This job is gone from the list."), cx);
                };
                if job.has_session {
                    cx.emit(TileEvent::Beside(ViewKind::SubagentTranscript { session, job: job.name.clone() }));
                } else {
                    self.tell(Note::info("A bash job's output is in its row below the table."), cx);
                }
            }
            JobOutcome::Kill(name) => self.confirm_kill(name, window, cx),
            JobOutcome::KillAll { running } => self.confirm_kill_all(running, window, cx),
            JobOutcome::OpenPorts { ports, .. } => {
                let Some(lowest) = ports.iter().copied().min() else {
                    return self.tell(Note::info("This job listens on no port."), cx);
                };
                cx.open_url(&format!("http://localhost:{lowest}"));
                self.jobs.forwarded();
            }
        }
    }

    /// `X`: cancels every running job once a native alert says so.
    fn confirm_kill_all(&mut self, running: usize, window: &mut Window, cx: &mut Context<Self>) {
        let title =
            if running == 1 { "Cancel 1 running job?".to_string() } else { format!("Cancel {running} running jobs?") };
        let alert =
            crate::ux::Alert::new(title, "The jobs stop where they are. Their results are kept.", "Cancel Jobs")
                .cancel("Keep Running");
        crate::ux::confirm(window, cx, alert, |this, yes, _, cx| this.kill_jobs(None, yes, cx));
    }

    /// `k`: cancels the job once a native alert says so.
    fn confirm_kill(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let alert = crate::ux::Alert::new(
            format!("Cancel the job {name}?"),
            "The job stops where it is. Its result is kept.",
            "Cancel Job",
        )
        .cancel("Keep Running");
        crate::ux::confirm(window, cx, alert, move |this, yes, _, cx| this.kill_jobs(Some(name), yes, cx));
    }

    /// The memory editor's buttons: Save writes the text to the host; Open in External Editor runs the editor.
    fn memory_press(&mut self, outcome: MemoryOutcome, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = &self.memory else { return };
        let (text, path) = (m.input.text(cx), m.path.clone());
        self.note = None;
        match outcome {
            MemoryOutcome::Save => {
                let Some(host) = self.host(cx) else {
                    return self.tell(Note::error("This view has no host to save the memory file on."), cx);
                };
                let task = cx.spawn(async move |this, cx| {
                    let saved = memory::save(&host, &path, text).await;
                    ux::gone::update(&this, cx, |this, cx| {
                        let note = match saved {
                            Ok(()) => Note::info("Memory saved."),
                            Err(e) => Note::error(format!("The memory file cannot be saved: {e}")),
                        };
                        this.tell(note, cx);
                    });
                });
                self.tasks.push(task);
            }
            MemoryOutcome::OpenExternal => match self.session.clone() {
                Some(s) => {
                    s.update(cx, |s, cx| s.edit_host_file(path, true, "memory file", ChildThen::MemoryEdit, window, cx))
                }
                None => self.tell(Note::error("This view has no session to run the editor in."), cx),
            },
        }
    }

    fn on_scroll_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = keys::key_of(&ev.keystroke);
        if key.as_ref().is_some_and(|k| self.km.hit(&keymap::VIEW_CLOSE, k)) {
            cx.stop_propagation();
            cx.emit(TileEvent::Close);
            return;
        }
        if keys::scroll_handle_key(&self.scroll, ev) {
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn on_pr_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(pr) = &self.pr {
            if keys::key_of(&ev.keystroke).as_ref().is_some_and(|k| keys::is(k, Prim::Cancel))
                && pr.update(cx, |p, cx| p.merge_escape(window, cx))
            {
                cx.stop_propagation();
                return;
            }
            if pr.read(cx).pr_text_focused(window, cx) {
                return;
            }
        }
        if let Some(motion) = keys::key_of(&ev.keystroke).as_ref().and_then(|k| keys::motion(k, true))
            && let Some(pr) = &self.pr
            && pr.update(cx, |p, cx| p.move_cursor(motion, cx))
        {
            cx.stop_propagation();
        } else {
            self.on_scroll_key(ev, cx);
        }
    }

    fn on_pr_run(&mut self, run: &Run, window: &mut Window, cx: &mut Context<Self>) {
        let cmd = match run.ctx {
            "pr" => keys::pr_command(run.name),
            "pr_write" => keys::pr_write_command(run.name),
            _ => None,
        };
        if let (Some(cmd), Some(pr)) = (cmd, &self.pr)
            && (run.ctx == "pr_write" || !pr.read(cx).pr_text_focused(window, cx))
        {
            pr.update(cx, |p, cx| p.on_command(cmd, window, cx));
        } else {
            cx.propagate();
        }
    }

    fn on_review_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = keys::key_of(&ev.keystroke);
        // gate: allow(swallowed-error) a read that failed has no files to move over: the view shows why
        let len = self.changes.as_ref().and_then(|r| r.as_ref().ok()).map_or(0, |c| c.files.len());
        if key.as_ref().is_some_and(|k| self.km.hit(&keymap::VIEW_CLOSE, k)) {
            cx.stop_propagation();
            cx.emit(TileEvent::Close);
            return;
        }
        if len > 0
            && let Some(key) = &key
        {
            match (keys::motion(key, true), keys::is(key, Prim::Submit) || keys::is(key, Prim::Space)) {
                (Some(keys::Move::Down), _) => {
                    self.review_at = (self.review_at + 1).min(len - 1);
                    self.scroll.scroll_to_item(self.review_at);
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                (Some(keys::Move::Up), _) => {
                    self.review_at = self.review_at.saturating_sub(1);
                    self.scroll.scroll_to_item(self.review_at);
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                (None, true) => {
                    if let Some(path) = self
                        .changes
                        .as_ref()
                        // gate: allow(swallowed-error) a read that failed has no file to unfold: the view shows why
                        .and_then(|r| r.as_ref().ok())
                        .and_then(|c| c.files.get(self.review_at))
                        .map(|f| f.path.clone())
                    {
                        self.toggle_file(path, cx);
                        cx.stop_propagation();
                    }
                    return;
                }
                _ => {}
            }
        }
        if keys::scroll_handle_key(&self.scroll, ev) {
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn on_jobs_detail_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(key) = keys::key_of(&ev.keystroke) else { return };
        let delta: Option<f32> = if self.km.hit(&keymap::JOBS_VIEW_HALF_DOWN, &key) {
            Some(-200.0)
        } else if self.km.hit(&keymap::JOBS_VIEW_HALF_UP, &key) {
            Some(200.0)
        } else if keys::is_with(&key, Prim::Down, Mods::SHIFT) {
            Some(-48.0)
        } else if keys::is_with(&key, Prim::Up, Mods::SHIFT) {
            Some(48.0)
        } else {
            None
        };
        if let Some(dy) = delta {
            let cur = self.jobs_scroll.offset();
            let max_y = f32::from(self.jobs_scroll.max_offset().y).max(0.0);
            let clamped = (f32::from(cur.y) + dy).clamp(-max_y, 0.0);
            self.jobs_scroll.set_offset(gpui::point(cur.x, gpui::px(clamped)));
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn on_memory_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = keys::key_of(&ev.keystroke) else { return };
        let save = self.km.hit(&keymap::MEMORY_SAVE, &key);
        let ext = self.km.hit(&keymap::EDIT_EXTERNAL, &key);
        if save {
            cx.stop_propagation();
            self.memory_press(MemoryOutcome::Save, window, cx);
        } else if ext {
            cx.stop_propagation();
            self.memory_press(MemoryOutcome::OpenExternal, window, cx);
        }
    }

    /// What a view shows while it has nothing to show yet, in its tile's chrome.
    fn empty(&self, what: &str) -> AnyElement {
        let c = ViewCtx { t: &self.t, focused: self.focused, dimmed: self.dimmed, hints: None };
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
        let body = self.draw(window, cx);
        match &self.note {
            Some(note) => div()
                .flex()
                .flex_col()
                .size_full()
                .child(div().flex_1().min_h_0().child(body))
                .child(note_line(&self.t, note))
                .into_any_element(),
            None => body,
        }
    }
}

/// The key context of the agent list: its fields take their own keys while one is open.
fn agents_context(mode: &agents::Mode) -> &'static str {
    match mode {
        agents::Mode::Plain => "jobs",
        agents::Mode::Find(_) | agents::Mode::Message { .. } => "jobs_input",
    }
}

impl TileView {
    fn draw(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.kind == ViewKind::Agents {
            self.sync_line(window, cx);
        }
        let session = self.session.clone();
        let agent = session.as_ref().map(|s| s.read(cx).agent());
        let c =
            ViewCtx { t: &self.t, focused: self.focused, dimmed: self.dimmed, hints: self.hints.then_some(&*self.km) };
        match &self.kind {
            ViewKind::Jobs { .. } => {
                let rows = self.job_rows(cx);
                div()
                    .size_full()
                    .min_h_0()
                    .track_focus(&self.focus)
                    .key_context("jobs")
                    .on_action(cx.listener(|this, run: &Run, window, cx| this.on_run(run, window, cx)))
                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| this.on_jobs_detail_key(ev, cx)))
                    .child(jobs::view_with(&c, self.wide, &rows, &self.jobs, Some(&self.jobs_scroll)))
                    .into_any_element()
            }
            ViewKind::Usage => div()
                .size_full()
                .min_h_0()
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                    if keys::stroke_is(&ev.keystroke, Prim::Cancel) {
                        cx.stop_propagation();
                        cx.emit(TileEvent::Close);
                    } else if let Some(usage) = &this.usage {
                        usage.update(cx, |panel, cx| panel.on_key(ev, cx));
                    }
                }))
                .children(self.usage.clone())
                .into_any_element(),
            ViewKind::PullRequests => div()
                .size_full()
                .min_h_0()
                .track_focus(&self.focus)
                .key_context("pull_requests")
                .on_action(cx.listener(|this, run: &Run, window, cx| {
                    if run.ctx == "pull_requests"
                        && let Some(pulls) = &this.pulls
                        && !pulls.read(cx).query_focused(window, cx)
                    {
                        pulls.update(cx, |p, cx| p.key(run.name, window, cx));
                    } else {
                        cx.propagate();
                    }
                }))
                .children(self.pulls.clone())
                .into_any_element(),
            ViewKind::Pr { .. } => match &self.pr {
                Some(pr) => div()
                    .size_full()
                    .min_h_0()
                    .track_focus(&self.focus)
                    .key_context("pr")
                    .on_action(cx.listener(|this, run: &Run, window, cx| this.on_pr_run(run, window, cx)))
                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| this.on_pr_key(ev, window, cx)))
                    .child(pr.clone())
                    .into_any_element(),
                None => self.empty("No pull request"),
            },
            ViewKind::PrDiff { .. } => match &self.pr_diff {
                Some(diff) => div()
                    .size_full()
                    .min_h_0()
                    .key_context("pr_diff")
                    .on_action(cx.listener(|this, run: &Run, window, cx| {
                        use mu_front::keymap::Action;
                        if let Some(action) = Action::from_id(run.ctx, run.name)
                            && let Some(diff) = &this.pr_diff
                        {
                            if run.ctx == "pr_diff_write"
                                || (action != Action::PrDiffClose && !diff.read(cx).writing_focused(window, cx))
                            {
                                diff.update(cx, |diff, cx| diff.action(action, window, cx));
                            } else {
                                cx.propagate();
                            }
                        } else {
                            cx.propagate();
                        }
                    }))
                    .child(diff.clone())
                    .into_any_element(),
                None => self.empty("No pull request"),
            },
            ViewKind::Review { .. } => {
                let inner = match &self.changes {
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
                        let sel = (!files.is_empty()).then(|| self.review_at.min(files.len() - 1));
                        let branch = Branch {
                            scope: changes.scope.clone(),
                            plus: files.iter().map(|f| f.plus).sum(),
                            minus: files.iter().map(|f| f.minus).sum(),
                            files,
                        };
                        let weak: WeakEntity<Self> = cx.weak_entity();
                        let toggle: review::Toggle = Rc::new(move |path, _, cx: &mut App| {
                            ux::gone::update(&weak, cx, |this, cx| this.toggle_file(path, cx));
                        });
                        review::view_with(&c, &self.scope(cx), &branch, Some(&toggle), sel, Some(&self.scroll))
                    }
                    Some(Err(why)) => self.empty(&format!("The changes cannot be read: {why}")),
                    None => self.empty("Reading the changes from the host"),
                };
                div()
                    .size_full()
                    .min_h_0()
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| this.on_review_key(ev, cx)))
                    .child(inner)
                    .into_any_element()
            }
            // The plan under review is the current document; without one, the last parked plan.
            ViewKind::Plan { .. } => {
                let current = session
                    .as_ref()
                    .and_then(|s| s.read(cx).plan_under_review())
                    .map(|(title, text)| Doc { title, body: mu_front::text::markdown::Markdown::new(text) });
                div()
                    .size_full()
                    .min_h_0()
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| this.on_scroll_key(ev, cx)))
                    .child(plan::view_with(
                        &c,
                        &self.scope(cx),
                        current.as_ref().or(self.plan.as_ref()),
                        Some(&self.scroll),
                    ))
                    .into_any_element()
            }
            // The recent files are the session's own; the outline is the host's. A host that cannot list its
            // directory leaves the outline out.
            ViewKind::Files { .. } => {
                let inner = match agent {
                    Some(a) => {
                        let outline = match &self.outline {
                            Some(Ok(lines)) => lines
                                .iter()
                                .map(|l| files::Outline { name: l.name.clone(), depth: l.depth, dir: l.dir })
                                .collect(),
                            _ => Vec::new(),
                        };
                        files::view_with(&c, &self.scope(cx), &Files::of(a, outline), Some(&self.scroll))
                    }
                    None => self.empty("No session"),
                };
                div()
                    .size_full()
                    .min_h_0()
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| this.on_scroll_key(ev, cx)))
                    .child(inner)
                    .into_any_element()
            }
            ViewKind::SubagentTranscript { .. } => {
                let inner = match &self.sub {
                    Some(sub) => {
                        let weak: WeakEntity<Self> = cx.weak_entity();
                        let toggle: Toggle = Rc::new(move |row: RowId, _, cx: &mut App| {
                            ux::gone::update(&weak, cx, |this, cx| {
                                if let Some(sub) = &mut this.sub {
                                    let open = transcript::keys(&sub.view, &this.sub_transcript)
                                        .iter()
                                        .find(|k| k.row() == Some(row))
                                        .and_then(UnitKey::expanded);
                                    if let Some(open) = open {
                                        transcript::set_open(&mut sub.view, &mut this.sub_transcript, row, !open);
                                        cx.notify();
                                    }
                                }
                            });
                        });
                        subagent::view_with(&c, sub, &self.sub_transcript, &toggle, Some(&self.scroll))
                    }
                    None => self.empty("Reading the subagent's transcript"),
                };
                let root = div()
                    .size_full()
                    .min_h_0()
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| this.on_scroll_key(ev, cx)))
                    .child(inner);
                self.selectable(root, cx).into_any_element()
            }
            ViewKind::ToolOutput { block, .. } => {
                let stale = self
                    .output_epoch
                    .is_some_and(|e| self.session.as_ref().is_some_and(|s| s.read(cx).replay_epoch() != e));
                let body = (!stale)
                    .then(|| {
                        agent.and_then(|a| a.body(*block).cloned()).filter(|b| *b != mu_front::agent_view::Body::Held)
                    })
                    .flatten();
                let out = (!stale)
                    .then(|| agent.and_then(|a| a.entry(*block).and_then(|e| Output::of(e, a.home()))))
                    .flatten();
                let inner = match (body, out) {
                    (Some(mu_front::agent_view::Body::Failed(_)), _) => self.empty("The output could not be read"),
                    (Some(_), _) => self.empty("Loading the output…"),
                    (None, Some(out)) => {
                        let select = transcript::selection_for(&self.sub_transcript, TextTarget::Output);
                        output::view_with(&c, &out, Some(&self.scroll), select.as_ref())
                    }
                    (None, None) => self.empty("This output is no longer in the transcript"),
                };
                let root = div()
                    .size_full()
                    .min_h_0()
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| this.on_scroll_key(ev, cx)))
                    .child(inner);
                self.selectable(root, cx).into_any_element()
            }
            ViewKind::Memory { .. } => {
                let inner = match &self.memory {
                    Some(m) => {
                        let weak: WeakEntity<Self> = cx.weak_entity();
                        let press: memory::Press = Rc::new(move |outcome, window, cx: &mut App| {
                            ux::gone::update(&weak, cx, |this, cx| this.memory_press(outcome, window, cx));
                        });
                        memory::view(&c, &m.doc, &m.input, &press)
                    }
                    None => self.empty("Reading the memory file from the host"),
                };
                div()
                    .size_full()
                    .min_h_0()
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| this.on_memory_key(ev, window, cx)))
                    .child(inner)
                    .into_any_element()
            }
            ViewKind::Agents => {
                let ctx = agents_context(&self.agents.mode);
                let weak: WeakEntity<Self> = cx.weak_entity();
                let pick: agents::Pick = Rc::new(move |at, how, _, cx: &mut App| {
                    ux::gone::update(&weak, cx, |this, cx| this.pick_agent(at, how, cx));
                });
                let weak: WeakEntity<Self> = cx.weak_entity();
                let on_head: agents::OnHead = Rc::new(move |head, _, cx: &mut App| {
                    ux::gone::update(&weak, cx, |_, cx| cx.emit(TileEvent::Agents(AgentOutcome::Head(head))));
                });
                // With hints on, rows 1-9 always carry their key; else the numbers show while the modifier is held.
                let jumps: Vec<String> = if self.hints {
                    self.jump_rows(self.jump_counts).into_iter().take(9).collect()
                } else {
                    Vec::new()
                };
                let numbers: &[String] = if self.hints { &jumps } else { &self.numbers };
                let weak: WeakEntity<Self> = cx.weak_entity();
                let on_archive: agents::OnArchive = Rc::new(move |key, _, cx: &mut App| {
                    ux::gone::update(&weak, cx, |_, cx| cx.emit(TileEvent::Agents(AgentOutcome::Archive(key))));
                });
                let weak: WeakEntity<Self> = cx.weak_entity();
                let on_hover: agents::OnHover = Rc::new(move |key, inside, _, cx: &mut App| {
                    ux::gone::update(&weak, cx, |this, cx| {
                        let next = match (inside, &this.agent_hover) {
                            (true, _) => Some(key),
                            (false, Some(k)) if *k == key => None,
                            (false, k) => k.clone(),
                        };
                        if next != this.agent_hover {
                            this.agent_hover = next;
                            cx.notify();
                        }
                    });
                });
                let weak_resize = cx.entity().downgrade();
                let on_resize: agents::OnResize = Rc::new(move |_, cx| {
                    ux::gone::update(&weak_resize, cx, |_, cx| cx.notify());
                });
                let extras = agents::Extras {
                    head: Some(&on_head),
                    numbers,
                    archive: Some(&on_archive),
                    hovered: self.agent_hover.as_deref(),
                    on_hover: Some(&on_hover),
                    scroll: Some(&self.agents_scroll[usize::from(self.wide)]),
                    on_resize: Some(&on_resize),
                };
                div()
                    .size_full()
                    .min_h_0()
                    .track_focus(&self.focus)
                    .key_context(ctx)
                    .on_action(cx.listener(|this, run: &Run, window, cx| this.on_agents_run(run, window, cx)))
                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| this.on_agents_key(ev, cx)))
                    .child(agents::view(
                        &c,
                        self.wide,
                        &self.listing,
                        &self.agents,
                        Some(&pick),
                        self.line.as_ref(),
                        &extras,
                    ))
                    .into_any_element()
            }
            // The shell draws the session tiles.
            ViewKind::Session(_) => div().into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::SessionOut;
    use crate::shell::SessionKey;
    use crate::theme::metrics;
    use gpui::{Bounds, Modifiers, Pixels, Point, TestAppContext, VisualTestContext, point, px, size};
    use mu_base::events::AgentEvent;
    use mu_base::message::Message;
    use serde::Deserialize;
    use serde_json::json;

    fn tile(kind: ViewKind, cx: &mut Context<TileView>) -> TileView {
        TileView::new(kind, Theme::build(0), Rc::new(Keymap::defaults()), cx)
    }

    fn bounds(vcx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        vcx.debug_bounds(selector).expect(selector)
    }

    fn copied(vcx: &mut VisualTestContext) -> Option<String> {
        vcx.update(|window, cx| window.dispatch_action(Box::new(gpui_component::input::Copy), cx));
        vcx.run_until_parked();
        vcx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()))
    }

    fn drag_copy(vcx: &mut VisualTestContext, from: Point<Pixels>, to: Point<Pixels>) -> Option<String> {
        let mods = Modifiers::none();
        vcx.simulate_mouse_down(from, MouseButton::Left, mods);
        vcx.simulate_mouse_move(to, MouseButton::Left, mods);
        vcx.simulate_mouse_up(to, MouseButton::Left, mods);
        copied(vcx)
    }

    #[gpui::test]
    fn a_drag_in_the_live_bash_output_tile_copies_wrapped_command_and_output(cx: &mut TestAppContext) {
        cx.update(gpui_component::init);
        mu_testutil::home();
        let command = format!("echo {}word\nprintf done", "word ".repeat(40));
        let output = format!("{}\nlast line", "word ".repeat(100));
        let chunk = format!("{output}\n");
        let (_tile, vcx) = cx.add_window_view(|window, cx| {
            let session = cx.new(|cx| {
                SessionView::new(
                    mu_front::agent_view::AgentView::new(true, false),
                    Rc::new(Keymap::defaults()),
                    Theme::build(0),
                    mu_common::paths::Home::from_env(),
                    window,
                    cx,
                )
            });
            session.update(cx, |s, cx| {
                let start = AgentEvent::ToolStart {
                    id: "b1".into(),
                    name: "bash".into(),
                    builtin: true,
                    args: json!({"command": command}),
                };
                for event in [start, AgentEvent::ToolOutput { id: "b1".into(), chunk }] {
                    s.on_out(SessionOut::Event(event), window, cx);
                }
            });
            let block = session.read(cx).agent().entries().last().expect("the call").id;
            let mut tile = tile(ViewKind::ToolOutput { session: SessionKey(1), block }, cx);
            tile.session = Some(session);
            tile
        });
        vcx.simulate_resize(size(px(600.0), px(600.0)));
        let target = bounds(vcx, "output-target");
        assert!(target.size.height > px(2.0 * ty::CODE.line), "the two-line command wraps");
        let inset = point(px(1.0), px(1.0));
        assert_eq!(drag_copy(vcx, target.origin + inset, target.bottom_right() - inset), Some(command));

        let lines = bounds(vcx, "output-lines");
        assert!(lines.size.height > px(4.0 * ty::CODE.line + 2.0 * metrics::PAD), "the long line wraps");
        let inset = point(px(metrics::PAD + 1.0), px(metrics::PAD + 1.0));
        assert_eq!(drag_copy(vcx, lines.origin + inset, lines.bottom_right() - inset), Some(output));
    }

    #[gpui::test]
    fn a_triple_click_in_a_subagents_transcript_copies_the_line(cx: &mut TestAppContext) {
        cx.update(gpui_component::init);
        let reply = json!({"role":"assistant","content":[{"type":"text","text":"No issues found."}],"api":"a",
            "provider":"p","model":"m","usage":{"input":1,"output":1,"cacheRead":0,"cacheWrite":0,"totalTokens":2,
            "cost":{"total":0.0}},"stopReason":"stop","timestamp":2});
        let (_tile, vcx) = cx.add_window_view(|_, cx| {
            let mut tile = tile(ViewKind::SubagentTranscript { session: SessionKey(1), job: "Review".into() }, cx);
            let messages = [Message::deserialize(reply).expect("a reply")];
            tile.sub = Some(Sub::from_messages("Review", "here", &messages, true));
            tile
        });
        let block = bounds(vcx, "block-reply");
        vcx.simulate_event(MouseDownEvent {
            position: point(block.center().x, block.bottom() - px(4.0)),
            button: MouseButton::Left,
            modifiers: Modifiers::none(),
            click_count: 3,
            first_mouse: false,
        });
        assert_eq!(copied(vcx).as_deref(), Some("No issues found."));
    }
}
