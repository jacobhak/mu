//! The bottom-anchored transcript. Outline keys describe the virtual list; the visible rows draw their
//! content from AgentView.
mod density;
pub use density::{JobLayout, job_count};
mod outline;
pub mod presentation;
pub(crate) mod presentations;

use super::markdown::{self, Style};
use super::{Glyph, Icon, ViewCtx, card, diff, icon, memo, meta, mono, popover, pty, small, ui};
use crate::keys::Prim;
use crate::theme::{Theme, metrics, sans, ty};
use crate::ux::{Note, Sentence, copy, press};
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, ElementId, Font, Hsla, MouseButton, Pixels, Point, ScrollHandle, TextRun, Window, div, font,
};
use mu_base::events::{JobKind, SubagentState};
use mu_base::todo::{Phase, Status, Task};
use mu_common::paths::Home;
use mu_front::agent_view::{AgentView, Body};
use mu_front::block::parts::{Fact, end_quotes, run_time, skill_call, tilde, todo_counts};
use mu_front::block::{
    AskQ, Block, BlockId, Call, Compaction, CostState, Entry, Fold, ImageRef, JobBlock, NoticeTone, ToolBlock,
};
use mu_front::composer::without_image_markers;
use mu_front::keymap::Keymap;
use mu_front::layout::Limits;
pub use mu_front::live_jobs::FoldDepth;
use mu_front::stream::LiveThinking;
use mu_front::text::markdown::Markdown;
use outline::{Heading, LiveJob, LiveJobGroup};
pub use outline::{RowId, RowKind};
use presentation::{Activity, Presentation, Severity};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

/// Applies a disclosure from a row's header and redraws.
pub type Toggle = Rc<dyn Fn(RowId, &mut Window, &mut App)>;
type JobToggle = Rc<dyn Fn(&mut Window, &mut App)>;

/// What owns an active character/word selection in the transcript.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextTarget {
    Block(BlockId),
    Job(Rc<str>),
    LiveProse,
    LiveThinking,
    Heading(RowId),
    Output,
    Program,
    Todo,
}

impl TextTarget {
    pub fn block(&self) -> Option<BlockId> {
        match self {
            Self::Block(id) => Some(*id),
            Self::Heading(row) => Some(row.anchor),
            _ => None,
        }
    }
}

/// An active character/word selection inside one transcript block or live job card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockTextSelection {
    pub target: TextTarget,
    pub range: markdown::TextRange,
    pub spans: markdown::RenderedText,
}

/// What the pointer does on a unit, by the entries the unit holds.
#[derive(Clone, Debug, PartialEq)]
pub enum Touch {
    /// The primary button went down: a selection may start here.
    Down(Vec<BlockId>),
    /// The pointer moved over the unit with the primary button down: the selection reaches here.
    Over(Vec<BlockId>),
    Rendered(TextTarget, markdown::TextTouch, markdown::RenderedText),
    /// The header of a live job card was clicked to expand or collapse its details.
    ToggleJob(Rc<str>),
    /// The header of a live-job group (Background jobs or Subagents) was clicked to expand or collapse it.
    ToggleJobGroup(JobKind),
    /// The secondary button went down at the point: the context menu.
    Menu(Vec<BlockId>, Point<Pixels>),
    /// A thumbnail was clicked: the entry's image by index.
    Image(BlockId, usize),
    PresentImage(BlockId, presentations::Picture),
    OpenFilePath {
        block: Option<BlockId>,
        path: std::path::PathBuf,
    },
    OpenFileAt {
        block: Option<BlockId>,
        path: String,
        line: u32,
    },
    /// The pointer hit an outline row (including synthetic headings).
    Row(RowId),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TurnOverflow {
    pub start: Option<RowId>,
    pub width: f32,
    pub height: f32,
    pub depth: FoldDepth,
}

/// What the caller does with the pointer's touches.
pub type Pointer = Rc<dyn Fn(Touch, &mut Window, &mut App)>;

/// What the transcript shows besides the view's blocks.
#[derive(Default)]
pub struct TranscriptState {
    /// A block drawn as hovered. The app's pointer shows the chevron through GPUI's own hover; this forces it, for
    /// scenes.
    pub hover: Option<BlockId>,
    pub cursor: Option<RowId>,
    /// A visible row being held in place by the virtual list while the reader is scrolled back.
    pub scroll_anchor: Option<RowId>,
    /// Global folding depth cycled by Ctrl+O.
    pub depth: FoldDepth,
    /// Explicit outline overrides; an absent group follows its automatic policy.
    pub folds: HashMap<RowId, bool>,
    /// Explicit expand/collapse overrides for live background job cards by job name.
    pub job_folds: HashMap<String, bool>,
    pub job_layout: JobLayout,
    /// Cached proof that the current turn alone overflowed the viewport at this size and fold depth.
    pub(crate) turn_overflows: Option<TurnOverflow>,
    /// The blocks the pointer selected, in the selected-text tint.
    pub selected: Rc<HashSet<RowId>>,
    /// Character/word selection inside one block (drawn inline instead of tinting the whole block).
    pub text_selection: Option<BlockTextSelection>,
    /// The blocks the cursor marked, in the unfocused tint.
    pub marked: Rc<HashSet<RowId>>,
    /// Where the pointer's touches go; a scene draws none.
    pub pointer: Option<Pointer>,
    pub selection_only: Option<Pointer>,
    /// The pictures drawn whose bytes the view does not hold yet: the caller asks for them.
    pub wanted: RefCell<Vec<(BlockId, usize)>>,
    pub(crate) presented: presentations::State,
    /// Output arrived while the view was not at its end: the "new output" pill.
    pub new_output: bool,
    /// Where long blocks are cut off (`[display]`).
    pub limits: Limits,
    /// The streaming text, parsed for the generation of the stream it was parsed at (`Stream::live_gen`): a frame
    /// draws it again without parsing it.
    pub(crate) live: RefCell<Option<(u64, Rc<Markdown>, bool)>>,
    /// Told the width of the live terminal card's screen, as each frame lays it out.
    pub pty_fit: Option<pty::Fit>,
    /// What the replies' references are linked against; `None` draws them as text.
    pub refs: Option<Rc<markdown::Refs>>,
    /// The replies drawn with a reference still waiting for GitHub's answer: when one comes, only these are built
    /// again.
    pub pending: RefCell<HashSet<BlockId>>,
    /// Counts the changes of `refs`' scope; every unit's key holds it.
    pub refs_epoch: u64,
}

impl TranscriptState {
    /// The open text, as a markdown document.
    fn live_prose(&self, v: &AgentView) -> Option<(Rc<Markdown>, bool)> {
        let gen_ = v.stream.live_gen();
        let mut live = self.live.borrow_mut();
        if let Some((_, md, linked)) = live.as_ref().filter(|(g, ..)| *g == gen_) {
            return Some((md.clone(), *linked));
        }
        match v.stream.live_prose() {
            Some(Block::Prose { md, linked }) => {
                let md = Rc::new(md);
                *live = Some((gen_, md.clone(), linked));
                Some((md, linked))
            }
            _ => {
                *live = None;
                None
            }
        }
    }
}

/// Apply a disclosure at the outline level. Opening retained detail also reveals its path.
pub fn set_open(v: &mut AgentView, st: &mut TranscriptState, row: RowId, open: bool) {
    let keys = all_keys(v, st);
    let Some(key) = keys.iter().find(|k| k.row() == Some(row)) else { return };
    if key.expanded().is_none() || (!open && key.required) {
        return;
    }
    if row.kind == RowKind::Block {
        if matches!(v.entry(row.anchor).and_then(|e| e.block.inline_tool()), Some(ToolBlock::Presented(_))) {
            st.presented.fold_reader(row.anchor, open);
            return;
        }
        v.set_fold(row.anchor, Fold::from(open));
        if matches!(&key.what, What::Tool(..)) {
            st.folds.insert(row, open);
        }
    } else {
        st.folds.insert(row, open);
    }
    if open {
        st.folds.extend(key.ancestors.iter().map(|&parent| (parent, true)));
    } else {
        let within = |id| keys.iter().find(|k| k.row() == Some(id)).is_some_and(|k| k.ancestors.contains(&row));
        if st.cursor.is_some_and(within) {
            st.cursor = Some(row);
        }
        if st.scroll_anchor.is_some_and(within) {
            st.scroll_anchor = Some(row);
        }
    }
}

/// The session's transcript in a box of its own size: the blocks bottom-anchored, cut at the top when taller, with
/// the "new output" pill over the bottom. (A short transcript, drawn whole: a scene or a subagent's tail. The
/// session's own is a virtual list, `keys` and `render_unit`.)
pub fn view(c: &ViewCtx, v: &AgentView, st: &TranscriptState, toggle: &Toggle) -> AnyElement {
    let cut = div().size_full().overflow_hidden().flex().flex_col().justify_end().child(content(c, v, st, toggle));
    div().size_full().relative().child(cut).when(st.new_output, |d| d.child(pill(c))).into_any_element()
}

/// Which unit of `keys` holds the block `id`.
pub fn unit_index(keys: &[UnitKey], id: BlockId) -> Option<usize> {
    keys.iter().position(|k| k.own.contains(&id)).or_else(|| keys.iter().rposition(|k| k.sources.contains(&id)))
}

/// The units as one column, every one of them built.
pub fn content(c: &ViewCtx, v: &AgentView, st: &TranscriptState, toggle: &Toggle) -> Div {
    let t = c.t;
    let mut col = ui(t).flex().flex_none().flex_col().w_full().px(pt(metrics::PAD)).py(pt(metrics::PAD));
    let keys = keys(v, st);
    for i in 0..keys.len() {
        col = col.child(render_unit(c, v, st, toggle, &keys, i));
    }
    // Room under the last block so the pill never covers it.
    if st.new_output {
        col = col.child(div().flex_none().h(pt(metrics::CONTROL_H_SM + metrics::PAD)));
    }
    col
}

/// What a unit holds and how it looks beside the one above, as a cheap value to compare: when a unit's key changes
/// its drawn height may have, and the list that holds the units re-measures it.
#[derive(Clone, Debug, PartialEq)]
pub struct UnitKey {
    what: What,
    top: f32,
    refs: u64,
    presented_revision: u64,
    row: Option<RowId>,
    prompt: bool,
    turn_start: bool,
    own: Rc<[BlockId]>,
    sources: Rc<[BlockId]>,
    ancestors: Rc<[RowId]>,
    expanded: Option<bool>,
    required: bool,
    summary: Option<Rc<str>>,
    hidden: Rc<[RowId]>,
    live: Rc<[LiveJob]>,
}

#[derive(Clone, Debug, PartialEq)]
enum What {
    Entry(BlockId, u64, Option<Duration>),
    Tool(BlockId, u64, Rc<Presentation>),
    Group(Rc<Heading>),
    JobGroup(LiveJobGroup),
    Job(LiveJob),
    Chips(Vec<LiveJob>),
    Thoughts {
        rows: Vec<(BlockId, u64)>,
        shown: bool,
    },
    /// Its generation, whether thinking is shown, and its seconds so far.
    Thinking(u64, bool, u64),
    Prose(u64),
}

impl UnitKey {
    pub fn is_prompt(&self) -> bool {
        self.prompt
    }
    pub fn is_turn_start(&self) -> bool {
        self.turn_start
    }
    pub fn is_live_job(&self) -> bool {
        matches!(self.what, What::Job(_) | What::JobGroup(_) | What::Chips(_))
    }
    /// Source IDs for the legacy pointer API. Synthetic headings have no entry of their own.
    pub fn ids(&self) -> Vec<BlockId> {
        if self.own.is_empty() { self.sources.to_vec() } else { self.own.to_vec() }
    }
    pub fn row(&self) -> Option<RowId> {
        self.row
    }
    pub fn parent(&self) -> Option<RowId> {
        self.ancestors.last().copied()
    }
    pub fn expanded(&self) -> Option<bool> {
        self.expanded
    }
    /// The entry of a tool row that is open.
    pub fn open_tool(&self) -> Option<BlockId> {
        match &self.what {
            What::Tool(id, ..) if self.expanded == Some(true) => Some(*id),
            _ => None,
        }
    }
    pub fn sources(&self) -> Vec<BlockId> {
        self.sources.to_vec()
    }
    pub fn summary(&self) -> Option<&str> {
        self.summary.as_deref()
    }
    pub fn ancestors(&self) -> Vec<RowId> {
        self.ancestors.to_vec()
    }
}

/// The visible rows of the virtual list and Browse Transcript.
pub fn keys(v: &AgentView, st: &TranscriptState) -> Vec<UnitKey> {
    outline::project(v, st, false)
}

/// Every row in transcript order, even under a closed ancestor. Used for mark copy and reveal.
pub fn all_keys(v: &AgentView, st: &TranscriptState) -> Vec<UnitKey> {
    outline::project(v, st, true)
}

/// The unit `ix` of `keys`, drawn: only the units a scroll view shows are built.
pub fn render_unit(
    c: &ViewCtx,
    v: &AgentView,
    st: &TranscriptState,
    toggle: &Toggle,
    keys: &[UnitKey],
    ix: usize,
) -> AnyElement {
    let Some(key) = keys.get(ix) else { return div().into_any_element() };
    let entry = match &key.what {
        What::Entry(id, ..) | What::Tool(id, ..) => v.entry(*id),
        _ => None,
    };
    #[cfg(test)]
    BUILT.with(|n| n.set(n.get() + 1));
    let cx = Cx { t: c.t, focused: c.focused, hints: c.hints, v, st, toggle };
    let here = Here {
        group: key.row.map_or_else(|| format!("live{ix}"), |row| format!("{:?}-{}", row.kind, row.anchor.0)),
        on: key.row.is_some_and(|row| st.hover == Some(row.anchor) || st.cursor == Some(row)),
    };
    let ids = &key.own;
    let cursor = key.row.is_some_and(|r| st.cursor == Some(r));
    let marked = key.row.is_some_and(|r| st.marked.contains(&r));
    let hidden_marks = key.hidden.iter().any(|r| st.marked.contains(r));
    let header = matches!(key.what, What::Tool(..) | What::Group(_));
    let tint = if cursor {
        Some(if header { c.t.selection } else { c.t.text_selection })
    } else if key.row.is_some_and(|r| st.selected.contains(&r)) || key.hidden.iter().any(|r| st.selected.contains(r)) {
        Some(c.t.text_selection)
    } else if marked {
        Some(c.t.text_selection_unfocused)
    } else {
        None
    };
    // Padding, not a margin: the space above belongs to the unit's own height, which the list measures.
    let mut el = div().flex_none().w_full().min_w_0().group(here.group.clone());
    if let Some(p) = &st.pointer {
        let hit = key.ids();
        if !hit.is_empty() {
            let (down, over, menu) = (p.clone(), p.clone(), p.clone());
            let (a, b) = (hit.clone(), hit);
            let m = if ids.is_empty() { key.row.iter().map(|r| r.anchor).collect() } else { ids.to_vec() };
            el = press::surface_down(el, move |_, window, cx| down(Touch::Down(a.clone()), window, cx)).on_mouse_move(
                move |ev, window, cx| {
                    if ev.pressed_button == Some(MouseButton::Left) {
                        over(Touch::Over(b.clone()), window, cx);
                    }
                },
            );
            el = press::secondary_down(el, move |ev, window, cx| menu(Touch::Menu(m.clone(), ev.position), window, cx));
        } else if let Some(row) = key.row {
            let pointer = p.clone();
            el = press::surface_down(el, move |_, w, cx| pointer(Touch::Row(row), w, cx));
        }
    }
    let name = match entry {
        Some(e) => match &e.block {
            Block::UserPrompt { .. } => "block-prompt",
            Block::Prose { .. } => "block-reply",
            Block::Tool(ToolBlock::Bash { .. }) => "block-bash",
            Block::Result { blocks, .. } if blocks.iter().any(|b| matches!(b, ToolBlock::Bash { .. })) => "block-bash",
            Block::Job(JobBlock::BashResult { .. }) => "block-bash",
            _ => "block",
        },
        None if matches!(key.what, What::Prose(_)) => "block-reply",
        _ => "block",
    };
    el.debug_selector(move || name.to_string())
        .pt(pt(key.top))
        .child(
            div()
                .w_full()
                .max_w(pt(metrics::PROSE_MAX_W))
                .mx_auto()
                .min_w_0()
                .when_some(tint, |d, bg| d.bg(bg).rounded(pt(metrics::RADIUS)))
                .pl(pt((key.ancestors.len() + usize::from(matches!(&key.what, What::Job(j) if j.indented))) as f32
                    * metrics::COLUMN))
                .child(draw_unit(&cx, &here, key, entry, cursor, hidden_marks)),
        )
        .into_any_element()
}

#[cfg(test)]
thread_local! {
    /// How many units were built: a virtual list builds only those in view.
    pub static BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn draw_unit(
    cx: &Cx<'_>,
    here: &Here,
    key: &UnitKey,
    e: Option<&Entry>,
    cursor: bool,
    hidden_marks: bool,
) -> AnyElement {
    match &key.what {
        What::Entry(_, _, left) => e.map_or_else(|| div().into_any_element(), |e| entry(cx, e, here, *left)),
        What::Tool(_, _, p) => e.map_or_else(|| div().into_any_element(), |e| tool_row(cx, here, key, e, p, cursor)),
        What::Group(h) => group_row(cx, here, key, h, cursor, hidden_marks),
        What::JobGroup(group) => job_group_row(cx, here, group),
        What::Job(job) => job_row(cx, here, job),
        What::Chips(jobs) => div()
            .flex()
            .gap(pt(metrics::STACK))
            .children(jobs.iter().map(|job| {
                let here = Here { group: format!("job-{}", job.name), on: false };
                div().flex_1().min_w_0().child(density::compact(cx, &here, job, JobLayout::Chips, None))
            }))
            .into_any_element(),
        What::Thoughts { rows, shown } => {
            let rows: Vec<_> = rows.iter().filter_map(|(id, _)| cx.v.entry(*id)).collect();
            thoughts(cx, &rows, *shown, here)
        }
        What::Thinking(..) => {
            cx.v.stream.live_thinking().map_or_else(|| div().into_any_element(), |l| live_thinking(cx, &l))
        }
        What::Prose(_) => {
            cx.st.live_prose(cx.v).map_or_else(|| div().into_any_element(), |(md, linked)| prose(cx, None, &md, linked))
        }
    }
}

fn disclosure(cx: &Cx<'_>, here: &Here, key: &UnitKey) -> AnyElement {
    let t = cx.t;
    let slot = div().flex_none().w(pt(ty::BODY.line)).h(pt(metrics::ROW_H)).flex().items_center().justify_center();
    let Some((id, open)) = key.row.zip(key.expanded).filter(|_| !key.required) else {
        return slot.into_any_element();
    };
    let toggle = cx.toggle.clone();
    let report = cx.v.entry(id.anchor).is_some_and(|e| matches!(e.block.inline_tool(), Some(ToolBlock::Presented(_))));
    let glyph = if open { Icon::ChevronDown } else { Icon::ChevronRight };
    let control = press::pressable_fill(
        here.id("disclosure"),
        slot.child(icon(glyph, ty::SUBHEADLINE, t.secondary)),
        None,
        press::KeyRoute::Bind(&mu_front::keymap::TOGGLE_EXPANDED),
        move |_, window, cx| toggle(id, window, cx),
    )
    .debug_selector(move || {
        if report {
            "present-report-toggle"
        } else if open {
            "outline-collapse"
        } else {
            "outline-expand"
        }
        .into()
    });
    let tip = match (report, open) {
        (true, true) => "Collapse report reader",
        (true, false) => "Read full report",
        (false, true) => "Collapse row",
        (false, false) => "Expand row",
    };
    press::tip(control, tip).into_any_element()
}

fn outline_head(
    cx: &Cx<'_>,
    here: &Here,
    key: Option<&UnitKey>,
    heading: &Heading,
    glyph: Icon,
    cursor: bool,
    hidden_marks: bool,
) -> Div {
    let t = cx.t;
    let select = key.and_then(|k| k.row).and_then(|row| selection(cx, TextTarget::Heading(row)));
    let ink = if cursor { t.on_selection } else { t.label };
    let muted = if cursor { ink } else { t.secondary };
    let state_glyph = match heading.severity {
        Severity::Error => Icon::CircleAlert,
        _ if heading.running => Icon::Loader,
        _ => glyph,
    };
    let (state_ink, facts_ink) = match heading.color_severity() {
        Severity::Error => (t.err, t.err),
        Severity::Warn if heading.running => (t.accent, t.warn),
        Severity::Warn => (t.warn, t.warn),
        Severity::Ok if heading.running => (t.accent, t.accent),
        Severity::Ok => (muted, muted),
    };
    let (state_ink, facts_ink) = if cursor { (ink, ink) } else { (state_ink, facts_ink) };
    let mut row = div()
        .flex()
        .items_center()
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .h(pt(metrics::ROW_H))
        .gap(pt(metrics::STACK))
        .px(pt(metrics::GRID))
        .children(key.map(|key| disclosure(cx, here, key)))
        .child(div().flex_none().child(icon(state_glyph, ty::BODY, state_ink)))
        .when(heading.running && heading.severity == Severity::Error, |row| {
            row.child(div().flex_none().child(icon(Icon::Loader, ty::BODY, if cursor { ink } else { t.accent })))
        });
    if heading.subject.is_empty() {
        row = row.child(press::truncated(
            here.id("label"),
            markdown::selectable_text(t, ui(t).flex_1(), 1, &heading.label, ink, select.as_ref()),
            heading.summary(),
        ));
    } else {
        let subject = markdown::selectable_mono(t, 2, &heading.subject, ink, select.as_ref()).flex_1();
        let subject = if matches!(key.map(|k| &k.what), Some(What::Tool(_, _, p)) if p.activity == Activity::Command) {
            subject.debug_selector(|| "bash-summary".to_string())
        } else {
            subject
        };
        row = row
            .child(press::truncated(
                here.id("label"),
                markdown::selectable_text(
                    t,
                    ui(t).flex_none().max_w(gpui::relative(0.35)),
                    1,
                    &heading.label,
                    ink,
                    select.as_ref(),
                ),
                heading.summary(),
            ))
            .child(press::truncated(here.id("subject"), subject, heading.summary()));
    }
    if hidden_marks {
        row = row.child(press::tip(
            div().id(here.id("marks")).flex_none().child(icon(Icon::Check, ty::SUBHEADLINE, muted)),
            "Hidden marks",
        ));
    }
    if !heading.facts.is_empty() {
        row = row.child(press::truncated(
            here.id("facts"),
            markdown::selectable_text(
                t,
                meta(t).max_w(gpui::relative(0.45)),
                3,
                &heading.facts,
                facts_ink,
                select.as_ref(),
            ),
            heading.summary(),
        ));
    }
    row
}

fn group_row(
    cx: &Cx<'_>,
    here: &Here,
    key: &UnitKey,
    heading: &Heading,
    cursor: bool,
    hidden_marks: bool,
) -> AnyElement {
    let Some(row) = key.row else { return div().into_any_element() };
    let glyph = match row.kind {
        RowKind::Explore => Icon::Search,
        RowKind::Agent => Icon::Bot,
        _ => Icon::Clock,
    };
    outline_head(cx, here, Some(key), heading, glyph, cursor, hidden_marks).into_any_element()
}

fn tool_row(cx: &Cx<'_>, here: &Here, key: &UnitKey, e: &Entry, p: &Presentation, cursor: bool) -> AnyElement {
    let glyph = match p.activity {
        Activity::Read => Icon::FileText,
        Activity::Search => Icon::Search,
        Activity::Change if p.label == "Write" => Icon::FilePlus,
        Activity::Change => Icon::Pencil,
        Activity::Command => Icon::Terminal,
        Activity::Delegate => Icon::Bot,
        Activity::Wait => Icon::Clock,
        Activity::Status | Activity::Other => Icon::Info,
    };
    let active = key.live.first();
    let facts = active.map_or_else(
        || p.facts.clone(),
        |job| {
            let current = format!("{} · {}", job.status(), job.seconds);
            if p.facts.is_empty() { current } else { format!("{current} · {}", p.facts) }
        },
    );
    let command_in_well = key.expanded == Some(true) && p.activity == Activity::Command && has_command_well(&e.block);
    let presented = match e.block.inline_tool() {
        Some(ToolBlock::Presented(record)) => Some(record),
        _ => None,
    };
    let subject = match (presented, key.expanded) {
        (Some(_), Some(true)) => "Collapse report reader".into(),
        (Some(_), Some(false)) => "Read full report".into(),
        _ if command_in_well => String::new(),
        _ => p.subject.clone(),
    };
    let heading = Heading {
        label: p.label.clone(),
        subject,
        facts,
        severity: p.severity,
        tint_failure: outline::tints_failure(&e.block),
        running: p.running || active.is_some(),
    };
    let head = outline_head(cx, here, Some(key), &heading, glyph, cursor, false);
    let head = if p.activity == Activity::Command { head.debug_selector(|| "bash-title".to_string()) } else { head };
    if let Some(record) = presented {
        return div()
            .flex()
            .flex_col()
            .min_w_0()
            .w_full()
            .gap(pt(metrics::GRID))
            .child(head.debug_selector(|| "present-title".into()))
            .child(presentations::view(cx, e.id, record, key.expanded == Some(true)))
            .into_any_element();
    }
    let mut col = div().flex().flex_col().min_w_0().w_full().child(head);
    if let Block::Result { images, .. } = &e.block
        && !images.is_empty()
    {
        col = col.child(thumbs(cx, e.id, images, ty::BODY.line + metrics::STACK));
    }
    if key.expanded == Some(true) {
        let mut body = tool_detail(cx, here, e);
        for note in cx.v.body(e.id).map_or_else(Vec::new, body_notes) {
            body = body.child(meta(cx.t).text_color(note.color(cx.t)).child(note.text));
        }
        col = col.child(div().pl(pt(ty::BODY.line + metrics::STACK)).min_w_0().child(body));
    }
    col.into_any_element()
}

/// What an open row says while the view lacks the result's output: that it is being read, or that it could not be,
/// how to try again, and the host's reason as the second line.
fn body_notes(body: &Body) -> Vec<Note> {
    match body {
        Body::Held => Vec::new(),
        Body::Stub | Body::Loading => vec![Note::info("Loading the output…")],
        Body::Failed(why) => vec![
            Note::error("The output could not be read. Close the row and open it again to try again."),
            Note::info(copy::sentence(why).into_owned()),
        ],
    }
}

fn has_command_well(block: &Block) -> bool {
    fn tool(b: &ToolBlock) -> bool {
        match b {
            ToolBlock::Bash { command, .. } => !command.is_empty(),
            ToolBlock::Streaming { name, args } | ToolBlock::Running { name, args, .. } => {
                name == "bash" && !command_of(args).is_empty()
            }
            _ => false,
        }
    }
    match block {
        Block::Call(c) => c.name == "bash" && !command_of(&c.args).is_empty(),
        Block::Result { blocks, .. } => blocks.iter().any(tool),
        Block::Tool(b) => tool(b),
        Block::Job(JobBlock::BashResult { command, .. }) => !command.is_empty(),
        _ => false,
    }
}

fn job_group_row(cx: &Cx<'_>, here: &Here, group: &LiveJobGroup) -> AnyElement {
    let t = cx.t;
    let color = if group.running > 0 { t.accent } else { t.secondary };
    let selector = if group.kind == JobKind::Subagent { "subagents-toggle" } else { "background-jobs-toggle" };
    let row = div()
        .flex()
        .items_center()
        .w_full()
        .min_w_0()
        .gap(pt(metrics::STACK))
        .px(pt(metrics::STACK))
        .py(pt(metrics::GRID))
        .bg(t.fill_faint)
        .rounded(pt(metrics::CARD_RADIUS))
        .child(icon(if group.open { Icon::ChevronDown } else { Icon::ChevronRight }, ty::BODY, t.secondary))
        .child(icon(Icon::Loader, ty::BODY, color))
        .child(ui(t).min_w_0().font_weight(ty::BODY.emphasized).child(group.title.clone()))
        .debug_selector(move || selector.into());
    match &cx.st.pointer {
        Some(p) => {
            let p = p.clone();
            let kind = group.kind;
            press::pressable_fill(
                here.id("job-group-toggle"),
                row,
                Some(t.fill),
                press::KeyRoute::Bind(&mu_front::keymap::TOGGLE_EXPANDED),
                move |_, window, cx| p(Touch::ToggleJobGroup(kind), window, cx),
            )
            .into_any_element()
        }
        None => row.into_any_element(),
    }
}

fn job_row(cx: &Cx<'_>, here: &Here, job: &LiveJob) -> AnyElement {
    let status = cx.v.jobs.iter().find(|j| j.name == job.name && j.state.is_active());
    let now = SystemTime::now();
    let toggle: Option<JobToggle> = cx.st.pointer.clone().map(|p| {
        let name: Rc<str> = Rc::from(job.name.as_str());
        Rc::new(move |window: &mut Window, app: &mut App| p(Touch::ToggleJob(name.clone()), window, app)) as JobToggle
    });
    let max_height = match job.layout {
        JobLayout::Card(height) | JobLayout::Preview(height) => Some(height),
        _ => None,
    };
    if job.layout == JobLayout::Line
        || (matches!(job.layout, JobLayout::Preview(_)) && !job.expanded && job.kind == JobKind::Bash)
    {
        return density::compact(cx, here, job, job.layout, toggle);
    }
    if job.kind == JobKind::Subagent {
        let row = status.map(|j| cx.v.job_row(j, now));
        if let Some(card) = sub_card(
            cx.t,
            Some(here),
            row.as_ref().unwrap_or(job.snapshot.as_ref()),
            job.expanded,
            toggle.as_ref(),
            max_height,
            job_text_select(cx, &job.name).as_ref(),
        ) {
            return card.into_any_element();
        }
    }
    let command = status.map(|j| j.task.as_str()).unwrap_or("");
    let cwd = status.map(|j| tilde(&j.cwd.to_string_lossy(), cx.v.home()));
    let expanded = job_expanded(cx.st, &job.name);
    let tail = job_visible_tail(cx.v, cx.st, &job.name);
    let total_lines = cx.v.job_out.get(&job.name).map_or(0, |out| out.lines().count());
    let select = job_text_select(cx, &job.name);
    bash_card(
        cx.t,
        here,
        &job.name,
        &job.state,
        &job.seconds,
        command,
        &tail,
        total_lines,
        expanded,
        cwd.as_deref().unwrap_or(""),
        select.as_ref(),
        toggle.as_ref(),
        max_height,
    )
    .into_any_element()
}

fn tool_detail(cx: &Cx<'_>, here: &Here, e: &Entry) -> Div {
    let select = text_select(cx, e.id);
    let mut body = div().flex().flex_col().min_w_0().gap(pt(metrics::GRID));
    match &e.block {
        Block::Call(c) => {
            let tail = c.live.tail(cx.st.limits.bash_tail);
            let command = if c.name == "bash" { command_of(&c.args) } else { "" };
            if !command.is_empty() || !tail.is_empty() {
                body = body.child(command_detail(cx, select.as_ref(), command, &tail, &[]));
            }
            if let Some(text) = argument_preview(&c.name, &c.args) {
                body = body.child(stream_preview(cx, select.as_ref().map(|s| s.part(1)).as_ref(), &c.name, text));
            }
        }
        Block::Tool(b) => body = body.children(detail_block(cx, here, select, b)),
        Block::Result { blocks, .. } => {
            body = body.children(blocks.iter().enumerate().filter_map(|(i, b)| {
                let detail = Here { group: format!("{}-detail-{i}", here.group), on: here.on };
                detail_block(cx, &detail, select.as_ref().map(|s| s.part(i)), b)
            }));
        }
        Block::Job(JobBlock::BashResult { command, output, facts, .. }) => {
            body = body.child(command_detail(cx, select.as_ref(), command, output, facts));
        }
        Block::Job(job @ JobBlock::Row { .. }) => {
            body = body.children(sub_card(cx.t, None, job, true, None, None, select.as_ref()));
        }
        _ => {}
    }
    body
}

fn argument_preview<'a>(name: &str, args: &'a Value) -> Option<&'a str> {
    let field = match name {
        "write" => "content",
        "edit" => "input",
        _ => return None,
    };
    args[field].as_str().filter(|s| !s.trim().is_empty())
}

fn detail_block(cx: &Cx<'_>, here: &Here, select: Option<markdown::TextSelect>, b: &ToolBlock) -> Option<AnyElement> {
    let t = cx.t;
    let sel = select.as_ref();
    Some(match b {
        ToolBlock::Bash { command, output, facts, .. } => {
            command_detail(cx, sel, command, output, facts).into_any_element()
        }
        ToolBlock::Diff { path, lang, diff: text, .. } => {
            diff::selectable(t, here.id("diff"), path, lang, text, true, sel)
        }
        ToolBlock::Review { md, .. } => md_div_selectable(t, md, false, true, select).into_any_element(),
        ToolBlock::Ask { questions, answers } => ask(cx, questions, answers, sel),
        ToolBlock::Chart(_) | ToolBlock::Diagram(_) | ToolBlock::Presented(_) => return None,
        ToolBlock::Todo { phases } => todo_rows(t, phases, sel).into_any_element(),
        ToolBlock::Text { heading: true, text } => md_div_selectable(t, text, false, false, select).into_any_element(),
        ToolBlock::Text { text, .. } | ToolBlock::Error { text } => stacked(t, text, sel).into_any_element(),
        ToolBlock::Streaming { name, args } => {
            if name == "bash" {
                command_detail(cx, sel, command_of(args), &[], &[]).into_any_element()
            } else {
                stream_preview(cx, sel, name, argument_preview(name, args)?).into_any_element()
            }
        }
        ToolBlock::Running { name, args, tail, .. } => {
            command_detail(cx, sel, if name == "bash" { command_of(args) } else { "" }, tail, &[]).into_any_element()
        }
        ToolBlock::Pty { args, rows, cursor, elapsed, waiting } => {
            pty::card(&cx.view_ctx(), command_of(args), *elapsed, *waiting, rows, *cursor, None, sel)
        }
        ToolBlock::Header { .. }
        | ToolBlock::BashBackground { .. }
        | ToolBlock::Read { .. }
        | ToolBlock::Image { .. }
        | ToolBlock::Count { .. }
        | ToolBlock::Plan { .. } => return None,
    })
}

/// Compact tail cap for live background bash cards before the user expands them.
pub(crate) const COMPACT_JOB_TAIL: usize = 3;

/// Whether a live job card is expanded.
pub(crate) fn job_expanded(st: &TranscriptState, name: &str) -> bool {
    mu_front::live_jobs::job_open(name, st.depth, &st.job_folds)
}

/// Whether a live-job group (Background jobs or Subagents) is expanded.
pub(crate) fn job_group_expanded(st: &TranscriptState, kind: JobKind) -> bool {
    mu_front::live_jobs::group_open(kind, st.depth, &st.job_folds)
}

/// Visible tail lines of a live job's captured output, matching its compact or expanded state.
pub(crate) fn job_visible_tail(v: &AgentView, st: &TranscriptState, name: &str) -> Vec<String> {
    let cap = if job_expanded(st, name) { st.limits.bash_tail } else { st.limits.bash_tail.min(COMPACT_JOB_TAIL) };
    job_output_tail(v, name, cap)
}

/// Tail lines of a live job's captured output, capped to `max` lines.
pub(crate) fn job_output_tail(v: &AgentView, name: &str, max: usize) -> Vec<String> {
    let Some(out) = v.job_out.get(name) else { return Vec::new() };
    let all: Vec<String> = out.lines().map(str::to_string).collect();
    if all.len() <= max { all } else { all[all.len() - max..].to_vec() }
}

fn command_detail(
    cx: &Cx<'_>,
    select: Option<&markdown::TextSelect>,
    command: &str,
    lines: &[String],
    facts: &[Fact],
) -> Div {
    let t = cx.t;
    let mut span = 1u64;
    let cmd_el = (!command.is_empty()).then(|| {
        let mut col = div()
            .flex()
            .flex_col()
            .min_w_0()
            .px(pt(metrics::PAD))
            .py(pt(metrics::STACK))
            .debug_selector(|| "bash-command".to_string());
        for line in command.lines() {
            col = col.child(markdown::selectable_mono(t, span, line, t.text, select));
            span += 1;
        }
        col
    });
    let out_el = (!lines.is_empty()).then(|| {
        let mut col = div().flex().flex_col().min_w_0().px(pt(metrics::PAD)).py(pt(metrics::STACK));
        for line in lines {
            col = col.child(markdown::selectable_mono(t, span, line, t.secondary, select));
            span += 1;
        }
        col
    });
    div()
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .bg(t.well)
        .rounded(pt(metrics::RADIUS))
        .children(cmd_el)
        .children(out_el)
        .children(
            facts
                .iter()
                .filter(|f| matches!(f, Fact::Artifact(_) | Fact::Note(_)))
                .enumerate()
                .map(|(i, f)| markdown::selectable_text(t, meta(t), span + i as u64, &f.label(), t.secondary, select)),
        )
}

/// A unit's group name (the hover that shows a fold slot's chevron) and whether the cursor is on it.
struct Here {
    group: String,
    on: bool,
}

impl Here {
    /// An element id inside this unit: units are list items, so ids cannot rely on an ancestor's.
    fn id(&self, name: impl Into<gpui::SharedString>) -> ElementId {
        press::child_id(self.group.clone(), name)
    }
}

struct Cx<'a> {
    t: &'a Theme,
    focused: bool,
    hints: Option<&'a Keymap>,
    v: &'a AgentView,
    st: &'a TranscriptState,
    toggle: &'a Toggle,
}

impl Cx<'_> {
    fn view_ctx(&self) -> ViewCtx<'_> {
        ViewCtx { t: self.t, focused: self.focused, dimmed: false, hints: self.hints }
    }
}

/// Whether a non-tool entry has expandable detail.
fn folds(b: &Block) -> bool {
    matches!(b, Block::Thinking { md, secs: Some(_) } if !md.src.trim().is_empty())
}

/// The smaller spacing used between compact non-tool entries.
fn one_line(e: &Entry) -> bool {
    match &e.block {
        Block::Thinking { md, secs } => md.src.trim().is_empty() || secs.is_some() && !e.fold.expanded(),
        // gate: allow(shared-text) measures the text to size the row and draws nothing
        Block::Notice { text, .. } => !text.contains('\n'),
        Block::Retry { .. } | Block::Compaction(_) | Block::Usage { .. } => true,
        Block::Answered { answer, .. } => !answer.contains('\n'),
        _ => false,
    }
}

/// One entry, drawn as its kind shows.
fn entry(cx: &Cx<'_>, e: &Entry, here: &Here, retry_left: Option<Duration>) -> AnyElement {
    if let Some(ToolBlock::Chart(chart)) = e.block.inline_tool() {
        return div()
            .min_w_0()
            .w_full()
            .debug_selector(|| "present-chart".into())
            .child(super::chart::view(cx.t, chart))
            .into_any_element();
    }
    if let Some(ToolBlock::Diagram(diagram)) = e.block.inline_tool() {
        return div()
            .min_w_0()
            .w_full()
            .debug_selector(|| "present-diagram".into())
            .child(super::diagram::view(cx.t, diagram))
            .into_any_element();
    }
    match &e.block {
        Block::UserPrompt { text, images, .. } => user(cx, e.id, text, images).into_any_element(),
        Block::Prose { md, linked } => prose(cx, Some(e.id), md, *linked),
        Block::Thinking { md, secs } => thinking(cx, e, md, *secs, here),
        Block::Notice { text, tone } => notice(cx, e.id, Sentence::new(text), *tone),
        Block::Usage { text } => meta(cx.t)
            .child(status_text(cx, e.id, Sentence::new(text)))
            .debug_selector(|| "usage-line".into())
            .into_any_element(),
        Block::Woken { jobs, notify } => woken(cx, e.id, *jobs, *notify),
        Block::Retry { attempt, max, reason, delay } => retry(cx, e.id, *attempt, *max, reason, *delay, retry_left),
        Block::Compaction(c) => compaction(cx, e.id, *c),
        // The agent's list is drawn over the tile (`todo_overlay`), not in the column.
        Block::Todo { .. } => div().into_any_element(),
        Block::ParkedPlan { path, .. } => parked(cx, e.id, path),
        Block::Error { text } => error(cx, e.id, Sentence::new(text)),
        Block::Answered { summary: what, host, answer, .. } => answered(cx, e.id, what, host, answer),
        Block::Call(c) => live_terminal(cx, e.id, c),
        Block::Job(d @ JobBlock::Details { .. }) => details(cx, e.id, here, d),
        Block::Tool(_) | Block::Result { .. } | Block::Job(_) => div().into_any_element(),
        // The live pty is drawn at its call (`call`); the entry marks where the terminal is in the transcript.
        Block::Terminal { .. } => div().into_any_element(),
    }
}

/// Selection hook for one block's selectable text, when the transcript accepts pointer touches.
fn text_select(cx: &Cx<'_>, id: BlockId) -> Option<markdown::TextSelect> {
    selection(cx, TextTarget::Block(id))
}

fn job_text_select(cx: &Cx<'_>, name: &str) -> Option<markdown::TextSelect> {
    selection(cx, TextTarget::Job(Rc::from(name)))
}

fn selection(cx: &Cx<'_>, target: TextTarget) -> Option<markdown::TextSelect> {
    selection_for(cx.st, target)
}

pub(crate) fn selection_for(st: &TranscriptState, target: TextTarget) -> Option<markdown::TextSelect> {
    let p = st.pointer.as_ref().or(st.selection_only.as_ref())?.clone();
    let range = st.text_selection.as_ref().filter(|s| s.target == target).map(|s| (s.range, s.spans.clone()));
    let spans = markdown::RenderedText::default();
    let source = spans.clone();
    Some(markdown::TextSelect::new(
        range,
        Rc::new(move |t, window, app| p(Touch::Rendered(target.clone(), t, source.clone()), window, app)),
        spans,
    ))
}

/// A quiet left-railed box for thinking prose so reasoning stays visually distinct from the reply.
fn thinking_rail(t: &Theme, md: &Markdown, select: Option<markdown::TextSelect>) -> Div {
    div()
        .flex()
        .w_full()
        .min_w_0()
        .gap(pt(metrics::PAD))
        .pl(pt(metrics::GRID))
        .child(div().flex_none().w(pt(2.0)).rounded(pt(1.0)).bg(t.border))
        .child(div().flex_1().min_w_0().child(markdown::view_selectable(
            t,
            md,
            Style { linked: false, muted: true, refs: None },
            select,
            None,
        )))
}

/// Live thinking: its text while it streams (when thinking is shown), then its time so far. The marker is the last
/// row, as the TUI's is: the stream commits each stable paragraph as a block above this unit, so a marker drawn over
/// the open text would sit below the committed paragraphs and jump down every time one is committed.
fn live_thinking(cx: &Cx<'_>, l: &LiveThinking) -> AnyElement {
    let t = cx.t;
    let mut col = div().flex().flex_col().w_full().min_w_0().gap(pt(metrics::GRID));
    if let Some(md) = &l.md {
        col = col.child(thinking_rail(t, md, selection(cx, TextTarget::LiveThinking)));
    }
    let secs = crate::ux::copy::duration(Duration::from_secs(l.secs));
    col.child(icon_row(t, Icon::Brain, t.accent, t.secondary, format!("Thinking… {secs}"))).into_any_element()
}

fn prose(cx: &Cx<'_>, id: Option<BlockId>, md: &Markdown, linked: bool) -> AnyElement {
    let select = selection(cx, id.map_or(TextTarget::LiveProse, TextTarget::Block));
    let refs = cx.st.refs.clone().filter(|_| linked);
    let path = cx.st.pointer.clone().map(|p| -> markdown::OpenPath {
        Rc::new(move |path, window, app| p(Touch::OpenFilePath { block: id, path }, window, app))
    });
    let file = cx.st.pointer.clone().map(|p| -> markdown::OpenFile {
        Rc::new(move |path, line, window, app| p(Touch::OpenFileAt { block: id, path: path.into(), line }, window, app))
    });
    let el = markdown::view_reply(cx.t, md, Style { linked, muted: false, refs: refs.clone() }, select, path, file);
    if let Some(refs) = refs {
        let waiting = refs.take_waiting();
        if let Some(id) = id {
            let mut pending = cx.st.pending.borrow_mut();
            if waiting {
                pending.insert(id);
            } else {
                pending.remove(&id);
            }
        }
    }
    div().w_full().min_w_0().child(el).into_any_element()
}

fn thinking(cx: &Cx<'_>, e: &Entry, md: &Markdown, secs: Option<u64>, here: &Here) -> AnyElement {
    let t = cx.t;
    let body = !md.src.trim().is_empty();
    let Some(s) = secs else {
        // A chunk the stream committed while thinking was shown: its text, with no marker.
        return if body {
            thinking_rail(t, md, text_select(cx, e.id)).into_any_element()
        } else {
            div().into_any_element()
        };
    };
    let slot = lead(t, here, body.then_some(e.fold), Icon::Brain, t.tertiary);
    let head = row_of(t, slot, t.secondary, format!("Thought for {s}s"));
    let mut col =
        div().flex().flex_col().w_full().min_w_0().gap(pt(metrics::GRID)).child(fold_head(cx, here, e, body, head));
    if body && e.fold.expanded() {
        col = col.child(thinking_rail(t, md, text_select(cx, e.id)));
    }
    col.into_any_element()
}

/// The chunks of one thinking that streamed while thinking was shown. Shown, they are its text; hidden, one marker
/// stands for them and unfolds like a finished thinking's (their time was never counted, so it has none).
fn thoughts(cx: &Cx<'_>, rows: &[&Entry], shown: bool, here: &Here) -> AnyElement {
    let t = cx.t;
    let rails = || {
        let text = rows.iter().filter_map(|e| match &e.block {
            Block::Thinking { md, .. } if !md.src.trim().is_empty() => {
                Some(thinking_rail(t, md, text_select(cx, e.id)))
            }
            _ => None,
        });
        div().flex().flex_col().w_full().min_w_0().gap(pt(metrics::PARA_GAP)).children(text)
    };
    if shown {
        return rails().into_any_element();
    }
    let Some(first) = rows.first() else { return div().into_any_element() };
    let slot = lead(t, here, Some(first.fold), Icon::Brain, t.tertiary);
    let head = row_of(t, slot, t.secondary, "Thought".to_string());
    div()
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .gap(pt(metrics::GRID))
        .child(fold_head(cx, here, first, true, head))
        .when(first.fold.expanded(), |c| c.child(rails()))
        .into_any_element()
}

fn notice(cx: &Cx<'_>, id: BlockId, text: Sentence, tone: NoticeTone) -> AnyElement {
    let t = cx.t;
    let select = text_select(cx, id);
    let row = match tone {
        NoticeTone::Info => icon_row(
            t,
            Icon::Info,
            t.tertiary,
            t.secondary,
            markdown::selectable_lines_linked(t, id.0, text.as_str(), t.secondary, select.as_ref()),
        ),
        NoticeTone::Error => icon_row(
            t,
            Icon::CircleAlert,
            t.err,
            t.err,
            markdown::selectable_lines_linked(t, id.0, text.as_str(), t.err, select.as_ref()),
        ),
    };
    row.into_any_element()
}

fn status_text(cx: &Cx<'_>, id: BlockId, text: Sentence) -> Div {
    let select = text_select(cx, id);
    let lines = text.as_str().lines().enumerate().map(|(i, line)| {
        markdown::selectable_text(cx.t, div().min_w_0(), (i + 1) as u64, line, cx.t.secondary, select.as_ref())
    });
    div().flex().flex_col().min_w_0().children(lines)
}

pub(crate) fn woken_text(jobs: bool, notify: bool) -> Sentence {
    let what = match (jobs, notify) {
        (true, true) => " · a finished job and a message",
        (true, false) => " · a finished job",
        (false, true) => " · a message",
        (false, false) => "",
    };
    Sentence::new(&format!("Turn started without a prompt{what}"))
}

fn woken(cx: &Cx<'_>, id: BlockId, jobs: bool, notify: bool) -> AnyElement {
    let text = status_text(cx, id, woken_text(jobs, notify));
    icon_row(cx.t, Icon::Sparkles, cx.t.accent, cx.t.secondary, text).into_any_element()
}

pub(crate) fn retry_history(attempt: u32, max: u32, reason: &str, delay: Duration) -> Sentence {
    let delay = mu_base::events::wait_text(delay);
    Sentence::new(&format!("Retry delay: {delay} ({reason}) [attempt {attempt}/{max}]"))
}

fn retry(
    cx: &Cx<'_>,
    id: BlockId,
    attempt: u32,
    max: u32,
    reason: &str,
    delay: Duration,
    left: Option<Duration>,
) -> AnyElement {
    use mu_base::events::retry_notice;
    let t = cx.t;
    let text = match left {
        Some(left) => Sentence::new(&retry_notice(attempt, max, left, reason)),
        None => retry_history(attempt, max, reason, delay),
    };
    icon_row(t, Icon::Retry, t.tertiary, t.secondary, status_text(cx, id, text))
        .debug_selector(move || match left {
            Some(left) => format!("retry-countdown-{}", left.as_secs()),
            None => "retry-history".into(),
        })
        .into_any_element()
}

pub(crate) fn compaction_text(c: Compaction) -> Sentence {
    match c {
        Compaction::Running => Sentence::new("Compacting context…"),
        Compaction::Done { before, after } => {
            let after = crate::ux::copy::count(after as usize, "token", "tokens");
            Sentence::new(&format!("compacted {before}→{after}"))
        }
    }
}

fn compaction(cx: &Cx<'_>, id: BlockId, c: Compaction) -> AnyElement {
    let t = cx.t;
    let (i, fg) = match c {
        Compaction::Running => (Icon::Loader, t.accent),
        Compaction::Done { .. } => (Icon::Fold, t.tertiary),
    };
    icon_row(t, i, fg, t.secondary, status_text(cx, id, compaction_text(c))).into_any_element()
}

pub(crate) fn parked_text(path: &str) -> Sentence {
    Sentence::new(&format!("Plan parked · {path}"))
}

fn parked(cx: &Cx<'_>, id: BlockId, path: &std::path::Path) -> AnyElement {
    let t = cx.t;
    let text = parked_text(&tilde(&path.display().to_string(), cx.v.home()));
    icon_row(t, Icon::Plan, t.tertiary, t.secondary, status_text(cx, id, text)).into_any_element()
}

fn error(cx: &Cx<'_>, id: BlockId, text: Sentence) -> AnyElement {
    let t = cx.t;
    let select = text_select(cx, id);
    card(t)
        .w_full()
        .min_w_0()
        .p(pt(metrics::PAD))
        .child(icon_row(
            t,
            Icon::CircleAlert,
            t.err,
            t.err,
            markdown::selectable_lines_linked(t, id.0, text.as_str(), t.err, select.as_ref()),
        ))
        .into_any_element()
}

pub(crate) fn answered_text(what: &str, host: &str, answer: &str) -> Sentence {
    let base = format!("answered on {host}: {answer}");
    Sentence::new(&if what.is_empty() { base } else { format!("{what} · {base}") })
}

fn answered(cx: &Cx<'_>, id: BlockId, what: &str, host: &str, answer: &str) -> AnyElement {
    let t = cx.t;
    let text = status_text(cx, id, answered_text(what, host, answer));
    icon_row(t, Icon::Check, t.ok, t.secondary, text).into_any_element()
}

fn user(cx: &Cx<'_>, id: BlockId, text: &str, images: &[ImageRef]) -> Div {
    let t = cx.t;
    // The thumbnails stand for the images: markers from a terminal session's prompts are dropped.
    let text = if images.is_empty() { text.to_string() } else { without_image_markers(text) };
    let body = match skill_call(&text) {
        Some(call) => {
            let select = text_select(cx, id);
            let part = |i| select.as_ref().map(|s| s.part(i));
            let name = format!("/skill:{}", call.name);
            let name_run = TextRun {
                len: name.len(),
                font: Font { weight: ty::BODY.emphasized, ..font(sans()) },
                color: t.label,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let path = format!("· {}", tilde(call.path, cx.v.home()));
            let head = ui(t)
                .flex()
                .items_center()
                .gap(pt(metrics::GRID))
                .child(markdown::selectable_styled(t, div().flex_none(), 1, &name, vec![name_run], part(0).as_ref()))
                .child(press::truncated(
                    press::item_id("skill-path", id.0 as usize),
                    markdown::selectable_text(t, small(t), 1, &path, t.secondary, part(1).as_ref()),
                    path,
                ));
            let mut body = div().flex().flex_col().gap(pt(metrics::GRID)).child(head);
            if !call.args.is_empty() {
                body = body.child(md_div_selectable(t, call.args, false, false, part(2)));
            }
            body
        }
        None if text.is_empty() => div(),
        None => md_div_selectable(t, &end_quotes(&text), false, false, text_select(cx, id)),
    };
    let bubble = div()
        .flex()
        .flex_col()
        .min_w_0()
        .max_w(gpui::relative(0.82))
        .overflow_hidden()
        .gap(pt(metrics::STACK))
        .px(pt(14.0))
        .py(pt(9.0))
        .rounded(pt(14.0))
        .bg(t.fill)
        .border_1()
        .border_color(t.border)
        .child(body)
        .children((!images.is_empty()).then(|| thumbs(cx, id, images, 0.0)));
    div().flex().flex_row().justify_end().w_full().min_w_0().child(bubble)
}

thread_local! {
    static PARSED: memo::Memo<Markdown> = memo::Memo::default();
}

/// Markdown source as a block of its own. A prompt or a review is parsed once, not for each frame that draws it.
fn md_div_selectable(t: &Theme, src: &str, muted: bool, linked: bool, select: Option<markdown::TextSelect>) -> Div {
    let md = PARSED.with(|m| m.get(memo::key(&[&src]), src.len(), || Markdown::new(src)));
    div().min_w_0().child(markdown::view_selectable(t, &md, Style { linked, muted, refs: None }, select, None))
}

thread_local! {
    /// The files that hold the pictures drawn, by the blob reference: looked up once, not for each frame.
    static PICTURES: RefCell<HashMap<String, PathBuf>> = RefCell::new(HashMap::new());
    /// The profiles the open windows run under. A blob is named by the hash of its bytes, so any of their stores
    /// answers for a picture whichever window draws it.
    static PICTURE_HOMES: RefCell<Vec<Home>> = const { RefCell::new(Vec::new()) };
}

/// Sets the profiles whose blob stores the pictures are looked up in.
pub fn set_picture_homes(homes: Vec<Home>) {
    PICTURE_HOMES.with(|h| *h.borrow_mut() = homes);
}

/// The file of an image whose bytes this machine holds.
pub fn picture_file(img: &ImageRef) -> Option<PathBuf> {
    if !img.held() {
        return None;
    }
    PICTURES.with(|p| {
        if let Some(f) = p.borrow().get(&img.data) {
            return Some(f.clone());
        }
        let file = PICTURE_HOMES.with(|h| {
            let homes = h.borrow();
            match homes.is_empty() {
                true => mu_base::image::blob_file_in(&Home::from_env(), &img.data),
                false => homes.iter().find_map(|home| mu_base::image::blob_file_in(home, &img.data)),
            }
        })?;
        p.borrow_mut().insert(img.data.clone(), file.clone());
        Some(file)
    })
}

/// A block's images, as thumbnails in a row that wraps.
fn thumbs(cx: &Cx<'_>, id: BlockId, images: &[ImageRef], indent: f32) -> Div {
    div()
        .flex()
        .flex_wrap()
        .gap(pt(metrics::GRID))
        .pl(pt(indent))
        .children(images.iter().enumerate().map(|(n, img)| thumb(cx, id, n, img)))
}

/// An image as a thumbnail: a `THUMB` box with the picture (an icon until the picture is loaded). A click opens the
/// picture (`Touch::Image`). The picture of an image the view holds no bytes of is asked for as it is drawn.
fn thumb(cx: &Cx<'_>, id: BlockId, index: usize, img: &ImageRef) -> Div {
    let t = cx.t;
    let frame = div()
        .flex_none()
        .size(pt(metrics::THUMB))
        .rounded(pt(metrics::RADIUS))
        .overflow_hidden()
        .bg(t.fill)
        .flex()
        .items_center()
        .justify_center();
    let picture = match picture_file(img) {
        Some(file) => frame.child(gpui::img(file).size_full().object_fit(gpui::ObjectFit::Cover)),
        None => {
            if !img.held() && !img.blob.is_empty() {
                cx.st.wanted.borrow_mut().push((id, index));
            }
            frame.child(icon(Icon::Image, ty::TITLE2, t.tertiary))
        }
    };
    let thumb_id = press::item_id2("thumb", id.0 as usize, index);
    let row = div().flex().child(picture);
    match cx.st.pointer.clone() {
        Some(p) => div().flex().child(press::tip(
            press::pressable_fill(
                thumb_id,
                row.debug_selector(|| "thumbnail".to_string()),
                None,
                press::KeyRoute::Nav("cursor mode + o"),
                move |_, window, app| p(Touch::Image(id, index), window, app),
            ),
            match cx
                .hints
                .map(|km| crate::keys::primary(km, &mu_front::keymap::REPLY_OPEN_IN_TILE))
                .filter(|k| !k.is_empty())
            {
                Some(k) => format!("Open image  {k}"),
                None => "Open image".to_string(),
            },
        )),
        None => div().flex().child(row.id(thumb_id)),
    }
}

/// Callback when clicking the "new output" pill.
pub type PillClick = Rc<dyn Fn(&mut Window, &mut App)>;

/// The "new output" pill, centred under the transcript.
pub fn pill(c: &ViewCtx) -> Div {
    pill_with(c, None)
}

/// Clickable "new output" pill: clicking jumps to the bottom and resumes tail-following.
pub fn pill_click(c: &ViewCtx, on_click: PillClick) -> Div {
    pill_with(c, Some(on_click))
}

fn pill_with(c: &ViewCtx, on_click: Option<PillClick>) -> Div {
    let t = c.t;
    let badge = ui(t)
        .flex()
        .items_center()
        .gap(pt(metrics::GRID))
        .h(pt(metrics::CONTROL_H_SM))
        .px(pt(metrics::PAD))
        .rounded(pt(metrics::capsule(metrics::CONTROL_H_SM)))
        .bg(t.raised)
        .shadow(t.overlay_shadow())
        .child(icon(Icon::ArrowDown, ty::BODY, t.label))
        .child("new output")
        .children(c.hint_prim(Prim::End));
    let badge = match on_click {
        Some(cb) => press::pressable_fill(
            "new-output-pill",
            badge,
            None,
            press::KeyRoute::Nav("End / scroll down"),
            move |_, w, cx| cb(w, cx),
        )
        .into_any_element(),
        None => badge.id("new-output-pill").into_any_element(),
    };
    div().absolute().bottom(pt(metrics::PAD)).left_0().right_0().flex().justify_center().child(badge)
}

fn live_terminal(cx: &Cx<'_>, id: BlockId, c: &Call) -> AnyElement {
    let Some(p) = cx.v.pty.as_ref().filter(|p| p.id == c.id) else {
        return div().into_any_element();
    };
    let s = p.screen();
    let command = command_of(&c.args);
    let select = text_select(cx, id);
    let card = pty::card(
        &cx.view_ctx(),
        command,
        c.started.elapsed().as_secs(),
        p.waiting,
        &s.text_rows(),
        s.cursor,
        cx.st.pty_fit.as_ref(),
        select.as_ref(),
    );
    if let Some(select) = select {
        let first = command.lines().count() + 1;
        for row in 0..s.rows.len() {
            if p.row_wrapped(row) {
                select.soft_wrap((first + row) as u64);
            }
        }
    }
    card
}

fn stream_preview(cx: &Cx<'_>, select: Option<&markdown::TextSelect>, name: &str, body: &str) -> Div {
    let t = cx.t;
    let lines: Vec<&str> = body.lines().collect();
    let cut = lines.len().saturating_sub(cx.st.limits.stream_tail);
    let mut rows = mono(t).flex().flex_col().text_color(t.secondary);
    if cut > 0 {
        rows = rows.child(
            small(t)
                .text_color(t.tertiary)
                .child(format!("… {} omitted", crate::ux::copy::count(cut, "line", "lines"))),
        );
    }
    for (i, l) in lines[cut..].iter().enumerate() {
        let fg = if name == "edit" { edit_line_color(t, l) } else { t.secondary };
        rows = rows.child(markdown::selectable_mono(t, i as u64 + 1, l, fg, select));
    }
    div().w_full().min_w_0().bg(t.well).px(pt(metrics::PAD)).py(pt(metrics::STACK)).child(rows)
}

/// A line of an edit's input as it streams: additions in `ok`, the patch's markers in `label`, the rest muted.
fn edit_line_color(t: &Theme, l: &str) -> Hsla {
    if l.starts_with('+') {
        t.ok
    } else if ["@@:", "PUT", "CUT", "[", "***"].iter().any(|marker| l.starts_with(marker)) {
        t.label
    } else {
        t.secondary
    }
}

fn ask(
    cx: &Cx<'_>,
    questions: &[AskQ],
    answers: &[Option<String>],
    select: Option<&markdown::TextSelect>,
) -> AnyElement {
    let t = cx.t;
    let mut col = div().flex().flex_col().gap(pt(metrics::GRID));
    for (i, q) in questions.iter().enumerate() {
        let mut item = div().flex().flex_col().min_w_0();
        let part = |n| select.map(|s| s.part(3 * i + n));
        if let Some(c) = &q.context {
            item = item.child(stacked(t, c, part(0).as_ref()));
        }
        item = item.child(markdown::selectable_text(t, ui(t), 1, &q.title(), t.label, part(1).as_ref()));
        if let Some(Some(a)) = answers.get(i) {
            item = item.child(stacked(t, a, part(2).as_ref()));
        }
        col = col.child(item);
    }
    col.into_any_element()
}

/// What a click on the todo overlay's header calls.
pub type TodoFold = Rc<dyn Fn(&mut Window, &mut App)>;

/// The width of the todo overlay.
const TODO_W: f32 = 300.0;
/// How many rows of the checklist the overlay shows before it scrolls.
const TODO_ROWS: f32 = 10.0;

/// The agent's todo list, over the top right of the tile: a header (the count, and a chevron that folds the list to
/// it) and the checklist. The list is the agent's current one, not an entry that scrolls away with the transcript.
/// `None` while the agent has no list. `toggle` folds or unfolds it.
pub fn todo_overlay(
    c: &ViewCtx,
    phases: &[Phase],
    open: bool,
    scroll: &ScrollHandle,
    toggle: TodoFold,
    select: Option<&markdown::TextSelect>,
) -> Option<Div> {
    let t = c.t;
    let (done, total) = todo_counts(phases);
    if total == 0 {
        return None;
    }
    let count_bg = if done == total { t.ok_soft } else { t.fill };
    let count_fg = if done == total { t.ok } else { t.secondary };
    let head = press::pressable_fill(
        "todo-overlay-head",
        ui(t)
            .flex()
            .items_center()
            .gap(pt(metrics::GRID))
            .px(pt(metrics::STACK))
            .h(pt(metrics::ROW_H))
            .debug_selector(|| "todo-overlay-head".to_string()),
        None,
        press::KeyRoute::Bind(&mu_front::keymap::TOGGLE_TODO),
        move |_, window, cx| toggle(window, cx),
    )
    .child(icon(Icon::ListTodo, ty::BODY, t.secondary))
    .child(ui(t).flex_1().font_weight(ty::BODY.emphasized).child("Todo"))
    .child(
        small(t)
            .px(pt(6.0))
            .py(pt(1.0))
            .rounded_full()
            .bg(count_bg)
            .text_color(count_fg)
            .child(format!("{done}/{total}")),
    )
    .children(c.hint(&mu_front::keymap::TOGGLE_TODO))
    .child(icon(if open { Icon::ChevronDown } else { Icon::ChevronRight }, ty::SUBHEADLINE, t.tertiary));
    let body = open.then(|| {
        div()
            .id("todo-overlay")
            .debug_selector(|| "todo-overlay-body".to_string())
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .track_scroll(scroll)
            .max_h(pt(metrics::ROW_H * TODO_ROWS))
            .px(pt(metrics::GRID))
            .pb(pt(metrics::GRID))
            .child(todo_rows(t, phases, select))
    });
    Some(
        div()
            .absolute()
            .top(pt(metrics::PAD))
            .right(pt(metrics::PAD))
            .w(pt(TODO_W))
            .max_w_full()
            .child(popover(t).p(pt(0.0)).occlude().child(head).children(body)),
    )
}

/// The checklist: a row per task, the phase's name above each phase when there are several.
fn todo_rows(t: &Theme, phases: &[Phase], select: Option<&markdown::TextSelect>) -> Div {
    let mut span = 1;
    let multi = phases.len() > 1;
    let mut rows = div().flex().flex_col().gap(pt(metrics::GRID));
    for p in phases {
        if multi {
            rows = rows.child(markdown::selectable_text(t, small(t), span, &p.name, t.secondary, select));
            span += 1;
        }
        for task in &p.tasks {
            rows = rows.child(todo_row(t, task, span, select));
            span += 1;
        }
    }
    rows
}

fn todo_row(t: &Theme, task: &Task, span: u64, select: Option<&markdown::TextSelect>) -> Div {
    let (i, fg, tone) = match task.status {
        Status::Completed => (Icon::CircleCheck, t.ok, t.secondary),
        Status::InProgress => (Icon::Loader, t.accent, t.label),
        Status::Pending => (Icon::CircleDashed, t.tertiary, t.secondary),
        Status::Abandoned => (Icon::CircleSlash, t.tertiary, t.tertiary),
        Status::Blocked => (Icon::CircleAlert, t.err, t.secondary),
    };
    let text = match (&task.status, &task.blocker) {
        (Status::Blocked, Some(b)) => format!("{} ({b})", task.content),
        _ => task.content.clone(),
    };
    let lead =
        div().flex().flex_none().items_center().justify_center().size(pt(ty::BODY.line)).child(icon(i, ty::BODY, fg));
    row_of(t, lead, tone, markdown::selectable_text(t, div(), span, &text, tone, select))
}

fn token_count(n: u64) -> String {
    if n < 1000 {
        return n.to_string();
    }
    let (unit, suffix) = if n >= 1_000_000 { (1_000_000., "M") } else { (1000., "k") };
    let value = format!("{:.1}", n as f64 / unit);
    format!("{}{suffix}", value.trim_end_matches(".0"))
}

fn sub_card(
    t: &Theme,
    here: Option<&Here>,
    job: &JobBlock,
    expanded: bool,
    toggle: Option<&JobToggle>,
    max_height: Option<f32>,
    select: Option<&markdown::TextSelect>,
) -> Option<Div> {
    let JobBlock::Row { name, state, secs, model, cost, last, result_line, tools, tokens, context, .. } = job else {
        return None;
    };
    let (mark, color, label) = match state {
        SubagentState::Queued => (Icon::Loader, t.secondary, "Queued"),
        SubagentState::Running => (Icon::Loader, t.accent, "Running"),
        SubagentState::Done => (Icon::CircleCheck, t.ok, "Done"),
        SubagentState::Failed => (Icon::CircleX, t.err, "Failed"),
    };
    let price = match cost {
        CostState::Known(c) if *c > 0.0 && *c < 0.005 => Some("<$0.01".into()),
        CostState::Known(c) if *c > 0.0 => Some(format!("${c:.2}")),
        CostState::Pending => Some("…".into()),
        _ => None,
    };
    let row = || div().flex().flex_wrap().items_center().gap(pt(metrics::STACK));
    let mut head_row = row().rounded(pt(metrics::RADIUS));
    if here.is_some() {
        head_row =
            head_row.child(icon(if expanded { Icon::ChevronDown } else { Icon::ChevronRight }, ty::BODY, t.secondary));
    }
    head_row = head_row
        .child(icon(mark, ty::BODY, color))
        .child(
            markdown::selectable_text(t, ui(t).min_w_0(), 1, name, t.label, select)
                .debug_selector(|| "subagent-job-title".into()),
        )
        .child(
            small(t)
                .bg(color.opacity(0.12))
                .rounded(pt(metrics::RADIUS))
                .px(pt(metrics::GRID))
                .text_color(t.text)
                .child(label),
        )
        .child(div().flex_1())
        .when(!expanded && *tools > 0, |d| {
            d.child(meta(t).child(crate::ux::copy::count(*tools as usize, "tool", "tools")))
        })
        .child(meta(t).child(run_time(*secs)))
        .children(price.map(|s| ui(t).child(s)));
    let title: AnyElement = match (here, toggle) {
        (Some(here), Some(toggle)) => {
            density::job_press(here.id("sub-toggle"), head_row, t.fill, toggle.clone()).into_any_element()
        }
        _ => head_row.into_any_element(),
    };
    if !expanded {
        return Some(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .bg(t.fill_faint)
                .rounded(pt(metrics::CARD_RADIUS))
                .px(pt(metrics::STACK))
                .py(pt(metrics::GRID))
                .child(title),
        );
    }
    let activity = result_line.as_ref().unwrap_or(last);
    let activity_text = if result_line.is_some() {
        markdown::selectable_text(t, ui(t), 3, activity, t.label, select)
    } else {
        markdown::selectable_mono(t, 3, activity, t.text, select)
    };
    let usage = row()
        .border_t_1()
        .border_color(t.separator)
        .pt(pt(metrics::GRID))
        .gap_x(pt(metrics::COLUMN))
        .child(meta(t).child(crate::ux::copy::count(*tools as usize, "tool", "tools")))
        .children(tokens.map(|n| {
            let unit = if n == 1 { "token" } else { "tokens" };
            meta(t).child(format!("{} {unit}", token_count(n)))
        }))
        .children(context.map(|n| meta(t).child(format!("{} context", token_count(n)))));
    let mut details = div()
        .flex()
        .flex_col()
        .min_w_0()
        .gap(pt(metrics::GRID))
        .children(model.as_ref().map(|m| markdown::selectable_text(t, meta(t), 2, m, t.secondary, select)))
        .when(!activity.is_empty(), |d| d.child(activity_text))
        .child(usage);
    let body: AnyElement = match (here, max_height) {
        (Some(here), Some(cap)) => details
            .id(here.id("sub-body"))
            .max_h(pt((cap - ty::BODY.line - metrics::INDENT * 2.0).max(ty::CODE.line * 4.0)))
            .min_h_0()
            .overflow_y_scroll()
            .into_any_element(),
        _ => {
            details = details.flex_none();
            details.into_any_element()
        }
    };
    Some(
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap(pt(metrics::GRID))
            .bg(t.fill_faint)
            .rounded(pt(metrics::CARD_RADIUS))
            .p(pt(metrics::INDENT))
            .child(title)
            .child(body),
    )
}

/// A live background bash command card, compact by default and expandable into a height-capped scrollable well.
#[allow(clippy::too_many_arguments)]
fn bash_card(
    t: &Theme,
    here: &Here,
    name: &str,
    state: &SubagentState,
    elapsed: &str,
    command: &str,
    output: &[String],
    total_lines: usize,
    expanded: bool,
    cwd: &str,
    select: Option<&markdown::TextSelect>,
    toggle: Option<&JobToggle>,
    max_height: Option<f32>,
) -> Div {
    let (mark, color, label) = match state {
        SubagentState::Queued => (Icon::Loader, t.secondary, "Queued"),
        SubagentState::Running => (Icon::Loader, t.accent, "Running"),
        SubagentState::Done => (Icon::CircleCheck, t.ok, "Done"),
        SubagentState::Failed => (Icon::CircleX, t.warn, "Failed"),
    };
    let head_row = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(pt(metrics::STACK))
        .rounded(pt(metrics::RADIUS))
        .child(icon(if expanded { Icon::ChevronDown } else { Icon::ChevronRight }, ty::BODY, t.secondary))
        .child(icon(mark, ty::BODY, color))
        .child(
            markdown::selectable_text(t, ui(t).min_w_0(), 0, name, t.label, select)
                .debug_selector(|| "bash-job-title".into()),
        )
        .child(
            small(t)
                .bg(color.opacity(0.12))
                .rounded(pt(metrics::RADIUS))
                .px(pt(metrics::GRID))
                .text_color(t.text)
                .child(label),
        )
        .child(div().flex_1())
        .child(meta(t).child(elapsed.to_string()));
    let head: AnyElement = match toggle {
        Some(toggle) => density::job_press(here.id("toggle"), head_row, t.fill, toggle.clone()).into_any_element(),
        None => head_row.into_any_element(),
    };
    let mut span = 1u64;
    let well = (!command.is_empty() || !output.is_empty()).then(|| {
        let mut box_ = div()
            .flex()
            .flex_col()
            .min_w_0()
            .bg(t.well)
            .rounded(pt(metrics::RADIUS))
            .px(pt(metrics::PAD))
            .py(pt(metrics::STACK))
            .gap(pt(metrics::GRID));
        if !command.is_empty() {
            let mut cmd_col = div().flex().flex_col().min_w_0();
            if !expanded {
                cmd_col = cmd_col.max_h(pt(ty::CODE.line * 2.0)).overflow_hidden();
            }
            for (i, line) in command.lines().enumerate() {
                let shown = if i == 0 { format!("$ {line}") } else { line.to_string() };
                cmd_col = cmd_col.child(markdown::selectable_mono(t, span, &shown, t.label, select));
                span += 1;
            }
            box_ = box_.child(cmd_col);
        }
        if !output.is_empty() {
            let mut out_col = div().flex().flex_col().min_w_0();
            if !command.is_empty() {
                out_col = out_col.border_t_1().border_color(t.separator).pt(pt(metrics::GRID));
            }
            for line in output {
                out_col = out_col.child(markdown::selectable_mono(t, span, line, t.secondary, select));
                span += 1;
            }
            if expanded {
                box_ = box_.child(out_col.flex_none());
            } else {
                box_ = box_.child(out_col.max_h(pt(ty::CODE.line * 3.0 + metrics::GRID)).overflow_hidden());
            }
        }
        if expanded {
            box_.id(here.id("well")).max_h(pt(ty::CODE.line * 16.0)).min_h_0().overflow_y_scroll().into_any_element()
        } else {
            box_.into_any_element()
        }
    });
    let mut footer = div()
        .flex()
        .items_center()
        .border_t_1()
        .border_color(t.separator)
        .pt(pt(metrics::GRID))
        .gap(pt(metrics::COLUMN))
        .child(meta(t).flex_none().child("bash"))
        .when(!cwd.is_empty(), |d| {
            d.child(press::truncated(
                here.id("cwd"),
                markdown::selectable_text(t, meta(t).flex_1().min_w_0(), span, cwd, t.secondary, select),
                cwd.to_string(),
            ))
        });
    if total_lines > 0 {
        footer = footer.child(meta(t).flex_none().child(crate::ux::copy::count(total_lines, "line", "lines")));
    }
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .gap(pt(metrics::GRID))
        .bg(t.fill_faint)
        .rounded(pt(metrics::CARD_RADIUS))
        .p(pt(metrics::INDENT))
        .when_some(max_height, |d, h| d.max_h(pt(h)).overflow_hidden())
        .child(div().flex_none().child(head))
        .children(well)
        .when(max_height.is_none_or(|h| h > ty::CODE.line * 6.0), |d| d.child(footer.flex_none()))
}

/// A job's detail rows under it: its task, agent, run time and directory, the last activity and the output's tail.
fn details(cx: &Cx<'_>, id: BlockId, _here: &Here, j: &JobBlock) -> AnyElement {
    let t = cx.t;
    let JobBlock::Details { task, agent, secs, cwd, last, output_tail } = j else {
        return div().into_any_element();
    };
    let select = text_select(cx, id);
    let mut span = 1u64;
    let mut col = div().pl(pt(ty::BODY.line + metrics::GRID)).flex().flex_col().min_w_0().gap(pt(metrics::GRID));
    let cmd = task.join("\n");
    if !cmd.is_empty() || output_tail.as_ref().is_some_and(|l| !l.is_empty()) {
        let mut well = div()
            .flex()
            .flex_col()
            .min_w_0()
            .bg(t.well)
            .rounded(pt(metrics::RADIUS))
            .px(pt(metrics::PAD))
            .py(pt(metrics::STACK))
            .gap(pt(metrics::GRID));
        if !cmd.is_empty() {
            let mut cmd_col = div().flex().flex_col().min_w_0();
            for line in cmd.lines() {
                cmd_col = cmd_col.child(markdown::selectable_mono(t, span, line, t.label, select.as_ref()));
                span += 1;
            }
            well = well.child(cmd_col);
        }
        if let Some(lines) = output_tail
            && !lines.is_empty()
        {
            let mut out_col = div().flex().flex_col().min_w_0();
            if !cmd.is_empty() {
                out_col = out_col.border_t_1().border_color(t.separator).pt(pt(metrics::GRID));
            }
            for line in lines {
                out_col = out_col.child(markdown::selectable_mono(t, span, line, t.secondary, select.as_ref()));
                span += 1;
            }
            well = well.child(out_col);
        }
        col = col.child(well);
    }
    col = col.child(markdown::selectable_text(
        t,
        meta(t),
        span,
        &format!("{agent} · {} · {cwd}", run_time(*secs)),
        t.secondary,
        select.as_ref(),
    ));
    if let Some(l) = last {
        col = col.child(markdown::selectable_text(
            t,
            meta(t),
            span + 1,
            &format!("last: {l}"),
            t.secondary,
            select.as_ref(),
        ));
    }
    col.into_any_element()
}

pub(crate) fn command_of(args: &Value) -> &str {
    args["command"].as_str().unwrap_or("")
}

/// A block's leading slot. For a foldable block it is the fold chevron while the block is hovered or holds the
/// cursor, and its icon otherwise; both layers sit in one box, so the slot never moves.
fn lead(t: &Theme, here: &Here, fold: Option<Fold>, i: Icon, fg: Hsla) -> Div {
    let slot = div().flex_none().relative().size(pt(ty::BODY.line));
    let Some(fold) = fold else {
        return slot.flex().items_center().justify_center().child(icon(i, ty::BODY, fg));
    };
    let chevron = if fold == Fold::Folded { Icon::ChevronRight } else { Icon::ChevronDown };
    let layer = |el: Glyph| div().absolute().inset_0().flex().items_center().justify_center().child(el);
    let group = here.group.clone();
    let shown = here.on;
    slot.child(
        layer(icon(i, ty::BODY, fg)).group_hover(group.clone(), |r| r.invisible()).when(shown, |d| d.invisible()),
    )
    .child(
        layer(icon(chevron, ty::BODY, t.secondary))
            .group_hover(group, |r| r.visible())
            .when(shown, |d| d.visible())
            .when(!shown, |d| d.invisible()),
    )
}

/// `head` as the entry's fold head when `foldable`: a click on it folds the entry.
fn fold_head(cx: &Cx<'_>, here: &Here, e: &Entry, foldable: bool, head: Div) -> AnyElement {
    if foldable {
        let hint = cx.view_ctx().hint(&mu_front::keymap::TOGGLE_EXPANDED).map(|h| {
            h.ml_auto()
                .pl(pt(metrics::GRID))
                .invisible()
                .group_hover(here.group.clone(), |r| r.visible())
                .when(here.on, |d| d.visible())
        });
        click(head.children(hint), ("fold", e.id.0), e.id, cx.toggle)
    } else {
        head.into_any_element()
    }
}

/// `el` clickable: a click calls `toggle` with the block's id.
fn click(el: Div, key: (&'static str, u64), id: BlockId, toggle: &Toggle) -> AnyElement {
    let toggle = toggle.clone();
    press::pressable_fill(
        press::item_id(key.0, key.1 as usize),
        el,
        None,
        press::KeyRoute::Bind(&mu_front::keymap::TOGGLE_EXPANDED),
        move |_, w, cx| toggle(RowId::block(id), w, cx),
    )
    .into_any_element()
}

/// A row: its leading slot, then its text, both in the row's tone.
fn row_of(t: &Theme, lead: impl IntoElement, fg: Hsla, text: impl IntoElement) -> Div {
    ui(t)
        .flex()
        .items_start()
        .gap(pt(metrics::GRID))
        .text_color(fg)
        .child(lead)
        .child(div().flex_1().min_w_0().child(text))
}

fn icon_row(t: &Theme, i: Icon, icon_fg: Hsla, fg: Hsla, text: impl IntoElement) -> Div {
    let lead = div().flex().flex_none().items_center().justify_center().size(pt(ty::BODY.line)).child(icon(
        i,
        ty::BODY,
        icon_fg,
    ));
    row_of(t, lead, fg, text)
}

/// Text with one row per line of `text`.
fn stacked(t: &Theme, text: &str, select: Option<&markdown::TextSelect>) -> Div {
    div().flex().flex_col().min_w_0().children(
        text.lines()
            .enumerate()
            .map(|(i, l)| markdown::selectable_text(t, meta(t).min_w_0(), i as u64 + 1, l, t.secondary, select)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_base::events::AgentEvent;

    #[test]
    fn streamed_sloppy_headers_stand_out_from_escaped_source() {
        let t = Theme::build(0);
        assert_eq!(edit_line_color(&t, "@@:open file"), t.label);
        assert_eq!(edit_line_color(&t, r"\@@:find"), t.secondary);
    }

    #[test]
    fn thinking_shown_as_it_streamed_stays_one_cursor_stop() {
        let mut v = AgentView::new(true, false);
        for event in [
            AgentEvent::Thinking("first thought\n\nsecond thought\n\n".into()),
            AgentEvent::Thinking("third".into()),
            AgentEvent::Text("reply".into()),
            AgentEvent::BlockEnd,
        ] {
            v.on_event(event);
        }
        let chunks: Vec<_> = v
            .entries()
            .iter()
            .filter(|e| matches!(e.block, Block::Thinking { secs: None, .. }))
            .map(|e| e.id)
            .collect();
        assert!(chunks.len() > 1);
        let mut st = TranscriptState::default();
        let shown = keys(&v, &st);
        assert_eq!(shown[0].sources(), chunks);
        assert_eq!(shown[0].expanded(), None);

        v.set_thinking_default(false);
        let hidden = keys(&v, &st);
        assert_eq!(hidden[0].row(), shown[0].row());
        assert_eq!(hidden[0].expanded(), Some(false));
        assert_eq!(hidden[0].sources(), chunks);
        let marker = hidden[0].row().unwrap();
        set_open(&mut v, &mut st, marker, true);
        assert_eq!(keys(&v, &st)[0].expanded(), Some(true));
        v.set_thinking_default(true);
        v.set_thinking_default(false);
        assert_eq!(keys(&v, &st)[0].expanded(), Some(false));
    }

    #[test]
    fn a_failed_read_of_an_output_says_it_in_plain_words_then_why_and_how_to_try_again() {
        let why = "cannot read the session: the session has no result of b2 at e-b2";
        let notes = body_notes(&Body::Failed(why.into()));
        let [first, second] = notes.as_slice() else { panic!("{notes:?}") };
        assert!(first.is_error() && !second.is_error(), "{notes:?}");
        assert!(first.text.starts_with("The output could not be read."), "{}", first.text);
        assert!(first.text.contains("open it again"), "{}", first.text);
        assert!(!first.text.contains("e-b2"), "the internal ids are the secondary line: {}", first.text);
        assert_eq!(second.text, "Cannot read the session: the session has no result of b2 at e-b2");
        assert!(body_notes(&Body::Held).is_empty());
    }
}
