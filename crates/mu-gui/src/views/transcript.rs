//! The transcript: every entry of an `AgentView`, and the open text and thinking still streaming, drawn as blocks
//! The column is anchored to the bottom, so a short transcript sits beside the
//! composer and a long one shows its live end. A foldable block folds on its own: its leading slot shows a chevron
//! in place of its icon while the pointer or the cursor rests on it, and a click on its head calls the `Toggle` the
//! caller passes in; `toggle` does the folding on the view.
use super::markdown::{self, Style};
use super::{Glyph, Icon, ViewCtx, card, diff, icon, memo, meta, mono, popover, pty, roles, separator, small, ui};
use crate::keys::Prim;
use crate::theme::{Theme, metrics, ty};
use crate::ux::Sentence;
use crate::ux::press;
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, App, Div, ElementId, Hsla, MouseButton, Pixels, Point, ScrollHandle, Window, div};
use mu_base::events::{JobKind, SubagentState};
use mu_base::todo::{Phase, Status, Task};
use mu_common::paths::Home;
use mu_front::agent_view::AgentView;
use mu_front::block::parts::{Fact, end_quotes, run_time, skill_call, summary, tilde, timeout_part, todo_counts};
use mu_front::block::{
    AskQ, Block, BlockId, Call, CallState, Compaction, CostState, Entry, Fold, ImageRef, JobBlock, NoticeTone, Tone,
    ToolBlock,
};
use mu_front::composer::without_image_markers;
use mu_front::keymap::Keymap;
use mu_front::layout::Limits;
use mu_front::stream::LiveThinking;
use mu_front::text::markdown::Markdown;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

/// What a click on a foldable block's head calls: the caller folds the block with `toggle` and redraws.
pub type Toggle = Rc<dyn Fn(BlockId, &mut Window, &mut App)>;

/// An active character/word selection inside one transcript block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockTextSelection {
    pub block: BlockId,
    pub range: markdown::TextRange,
}

/// What the pointer does on a unit, by the entries the unit holds.
#[derive(Clone, Debug, PartialEq)]
pub enum Touch {
    /// The primary button went down: a selection may start here.
    Down(Vec<BlockId>),
    /// The pointer moved over the unit with the primary button down: the selection reaches here.
    Over(Vec<BlockId>),
    /// Pointer activity inside one block's markdown text span (character/word selection).
    Text(BlockId, markdown::TextTouch),
    /// The secondary button went down at the point: the context menu.
    Menu(Vec<BlockId>, Point<Pixels>),
    /// A thumbnail was clicked: the entry's image by index.
    Image(BlockId, usize),
}

/// What the caller does with the pointer's touches.
pub type Pointer = Rc<dyn Fn(Touch, &mut Window, &mut App)>;

/// What the transcript shows besides the view's blocks.
#[derive(Default)]
pub struct TranscriptState {
    /// A block drawn as hovered. The app's pointer shows the chevron through GPUI's own hover; this forces it, for
    /// scenes.
    pub hover: Option<BlockId>,
    /// The transcript cursor's block. Its fold slot shows the chevron, as hover does.
    pub cursor: Option<BlockId>,
    /// The blocks the pointer selected, in the selected-text tint.
    pub selected: Rc<HashSet<BlockId>>,
    /// Character/word selection inside one block (drawn inline instead of tinting the whole block).
    pub text_selection: Option<BlockTextSelection>,
    /// The blocks the cursor marked, in the unfocused tint.
    pub marked: Rc<HashSet<BlockId>>,
    /// Where the pointer's touches go; a scene draws none.
    pub pointer: Option<Pointer>,
    /// The pictures drawn whose bytes the view does not hold yet: the caller asks for them.
    pub wanted: RefCell<Vec<(BlockId, usize)>>,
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

/// Folds or expands the block `id`. A subagent row folds with its call's rows, so they stay in one state.
pub fn toggle(v: &mut AgentView, id: BlockId) {
    let Some(e) = v.entry(id) else { return };
    let to = if e.fold.expanded() { Fold::Folded } else { Fold::Expanded };
    let ids: Vec<BlockId> = match &e.block {
        Block::Job(JobBlock::Row { call: Some(c), .. }) => v
            .entries()
            .iter()
            .filter(|x| matches!(&x.block, Block::Job(JobBlock::Row { call: Some(d), .. }) if d == c))
            .map(|x| x.id)
            .collect(),
        _ => vec![id],
    };
    for i in ids {
        v.set_fold(i, to);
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
    keys.iter().position(|k| k.ids().contains(&id))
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
    /// The space above the unit.
    top: f32,
    /// The references' scope it was built in.
    refs: u64,
}

#[derive(Clone, Debug, PartialEq)]
enum What {
    /// An entry, and the generation of its content (which a fold bumps too).
    Entry(BlockId, u64),
    /// Activity and usage can wrap, so a change to either must remeasure the card.
    Subagents { rows: Vec<(BlockId, u64)>, running: Vec<JobBlock> },
    /// A bash job still running.
    Job(String),
    /// The chunks of one thinking that streamed while it was shown, and whether thinking is shown now.
    Thoughts { rows: Vec<(BlockId, u64)>, shown: bool },
    /// Thinking in progress, and how much of it is shown.
    Thinking(usize),
    /// The text streaming, at this generation of the stream.
    Prose(u64),
}

impl UnitKey {
    /// The entries the unit holds.
    pub fn ids(&self) -> Vec<BlockId> {
        match &self.what {
            What::Entry(id, _) => vec![*id],
            What::Subagents { rows, .. } | What::Thoughts { rows, .. } => rows.iter().map(|(id, _)| *id).collect(),
            What::Job(_) | What::Thinking(_) | What::Prose(_) => Vec::new(),
        }
    }
}

/// The keys of the column's units, in order.
pub fn keys(v: &AgentView, st: &TranscriptState) -> Vec<UnitKey> {
    let mut prev: Option<bool> = None;
    units(v, st)
        .iter()
        .map(|u| {
            let one = u.one_line();
            let is_user = matches!(u, Unit::Entry(e) if matches!(e.block, Block::UserPrompt { .. }));
            let top = match prev {
                None => 0.0,
                Some(_) if is_user => metrics::TURN_GAP,
                Some(true) if one => metrics::GRID,
                Some(_) => metrics::PARA_GAP,
            };
            prev = Some(one);
            UnitKey { what: u.what(), top, refs: st.refs_epoch }
        })
        .collect()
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
    let Some(unit) = Unit::of(&key.what, v, st) else { return div().into_any_element() };
    #[cfg(test)]
    BUILT.with(|n| n.set(n.get() + 1));
    let cx = Cx { t: c.t, focused: c.focused, hints: c.hints, v, st, toggle };
    let here = Here {
        group: format!("unit{ix}"),
        on: unit.ids().iter().any(|id| Some(*id) == st.hover || Some(*id) == st.cursor),
    };
    let ids = unit.ids();
    let tint = if ids.iter().any(|i| st.selected.contains(i) || Some(*i) == st.cursor) {
        Some(c.t.text_selection)
    } else if ids.iter().any(|i| st.marked.contains(i)) {
        Some(c.t.text_selection_unfocused)
    } else {
        None
    };
    // Padding, not a margin: the space above belongs to the unit's own height, which the list measures.
    let mut el = div().flex_none().w_full().min_w_0().group(here.group.clone());
    el = match st.pointer.as_ref().filter(|_| !ids.is_empty()) {
        Some(p) => {
            let (down, over, menu) = (p.clone(), p.clone(), p.clone());
            let (a, b, m) = (ids.clone(), ids.clone(), ids);
            let el = press::surface_down(el, move |_, window, cx| down(Touch::Down(a.clone()), window, cx))
                .on_mouse_move(move |ev, window, cx| {
                    if ev.pressed_button == Some(MouseButton::Left) {
                        over(Touch::Over(b.clone()), window, cx);
                    }
                });
            press::secondary_down(el, move |ev, window, cx| menu(Touch::Menu(m.clone(), ev.position), window, cx))
        }
        None => el,
    };
    let name = match &unit {
        Unit::Entry(e) => match &e.block {
            Block::UserPrompt { .. } => "block-prompt",
            Block::Prose { .. } => "block-reply",
            Block::Tool(ToolBlock::Bash { .. }) => "block-bash",
            Block::Result { blocks, .. } if blocks.iter().any(|b| matches!(b, ToolBlock::Bash { .. })) => "block-bash",
            Block::Job(JobBlock::BashResult { .. }) => "block-bash",
            _ => "block",
        },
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
                .child(unit.render(&cx, &here)),
        )
        .into_any_element()
}

#[cfg(test)]
thread_local! {
    /// How many units were built: a virtual list builds only those in view.
    pub static BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The units the column draws, in order.
enum Unit<'a> {
    Entry(&'a Entry),
    Subagents(Group<'a>),
    /// A bash job still running (not yet an entry).
    Job(JobBlock),
    /// The chunks of one thinking that streamed while it was shown; `shown` is whether thinking is shown now.
    Thoughts {
        rows: Vec<&'a Entry>,
        shown: bool,
    },
    Thinking(LiveThinking),
    Prose {
        md: Rc<Markdown>,
        linked: bool,
        gen_: u64,
    },
}

/// The subagent rows of one parent call: finished ones are entries, running ones come from the job list.
struct Group<'a> {
    rows: Vec<&'a Entry>,
    running: Vec<JobBlock>,
}

impl<'a> Unit<'a> {
    /// The unit a key names, as the view holds it now.
    fn of(what: &What, v: &'a AgentView, st: &TranscriptState) -> Option<Unit<'a>> {
        let now = SystemTime::now();
        match what {
            What::Entry(id, _) => v.entry(*id).map(Unit::Entry),
            What::Subagents { rows, running } => {
                let rows: Vec<&Entry> = rows.iter().filter_map(|(id, _)| v.entry(*id)).collect();
                let running = running
                    .iter()
                    .filter_map(|r| {
                        let JobBlock::Row { name, .. } = r else { return None };
                        v.jobs.iter().find(|j| &j.name == name && j.state.is_active())
                    })
                    .map(|j| v.job_row(j, now))
                    .collect();
                Some(Unit::Subagents(Group { rows, running }))
            }
            What::Thoughts { rows, shown } => {
                let rows: Vec<&Entry> = rows.iter().filter_map(|(id, _)| v.entry(*id)).collect();
                (!rows.is_empty()).then_some(Unit::Thoughts { rows, shown: *shown })
            }
            What::Job(name) => v
                .jobs
                .iter()
                .find(|j| &j.name == name && j.kind == JobKind::Bash && j.state.is_active())
                .map(|j| Unit::Job(v.job_row(j, now))),
            What::Thinking(_) => v.stream.live_thinking().map(Unit::Thinking),
            What::Prose(_) => {
                st.live_prose(v).map(|(md, linked)| Unit::Prose { md, linked, gen_: v.stream.live_gen() })
            }
        }
    }

    fn what(&self) -> What {
        match self {
            Unit::Entry(e) => What::Entry(e.id, e.generation),
            Unit::Subagents(g) => What::Subagents {
                rows: g.rows.iter().map(|e| (e.id, e.generation)).collect(),
                running: g
                    .running
                    .iter()
                    .cloned()
                    .map(|mut row| {
                        // The running clock is repainted independently of the list's layout.
                        if let JobBlock::Row { secs, .. } = &mut row {
                            *secs = 0.0;
                        }
                        row
                    })
                    .collect(),
            },
            Unit::Thoughts { rows, shown } => {
                What::Thoughts { rows: rows.iter().map(|e| (e.id, e.generation)).collect(), shown: *shown }
            }
            Unit::Job(JobBlock::Row { name, .. }) => What::Job(name.clone()),
            Unit::Job(_) => What::Job(String::new()),
            Unit::Thinking(l) => What::Thinking(l.md.as_ref().map_or(0, |m| m.src.len())),
            Unit::Prose { gen_, .. } => What::Prose(*gen_),
        }
    }
}

/// The column's units: each entry, with the subagent rows of one call gathered under the first of them; then the
/// jobs running now and the text streaming.
fn units<'a>(v: &'a AgentView, st: &TranscriptState) -> Vec<Unit<'a>> {
    let mut out: Vec<Unit> = Vec::new();
    let mut by_call: HashMap<&str, usize> = HashMap::new();
    for e in v.entries() {
        match &e.block {
            Block::Job(JobBlock::Row { call, .. }) => match call.as_deref() {
                Some(c) => match by_call.get(c) {
                    Some(&i) => {
                        if let Unit::Subagents(g) = &mut out[i] {
                            g.rows.push(e);
                        }
                    }
                    None => {
                        by_call.insert(c, out.len());
                        out.push(Unit::Subagents(Group { rows: vec![e], running: Vec::new() }));
                    }
                },
                None => out.push(Unit::Subagents(Group { rows: vec![e], running: Vec::new() })),
            },
            Block::Todo { .. } => {}
            // The chunks of one thinking are one unit, so Ctrl+T hides them together behind one marker.
            Block::Thinking { secs: None, .. } => match out.last_mut() {
                Some(Unit::Thoughts { rows, .. }) => rows.push(e),
                _ => out.push(Unit::Thoughts { rows: vec![e], shown: v.thinking_default() }),
            },
            _ => out.push(Unit::Entry(e)),
        }
    }
    let now = SystemTime::now();
    for j in v.jobs.iter().filter(|j| j.state.is_active()) {
        let row = v.job_row(j, now);
        let at = j.call.as_deref().and_then(|c| by_call.get(c).copied());
        match (&j.kind, at) {
            (JobKind::Subagent, Some(i)) => {
                if let Unit::Subagents(g) = &mut out[i] {
                    g.running.push(row);
                }
            }
            (JobKind::Subagent, None) => {
                if let Some(c) = j.call.as_deref() {
                    by_call.insert(c, out.len());
                }
                out.push(Unit::Subagents(Group { rows: Vec::new(), running: vec![row] }));
            }
            (JobKind::Bash, _) => out.push(Unit::Job(row)),
        }
    }
    if let Some(l) = v.stream.live_thinking() {
        out.push(Unit::Thinking(l));
    }
    if let Some((md, linked)) = st.live_prose(v) {
        out.push(Unit::Prose { md, linked, gen_: v.stream.live_gen() });
    }
    out
}

impl Unit<'_> {
    fn one_line(&self) -> bool {
        match self {
            Unit::Entry(e) => one_line(e),
            Unit::Thoughts { rows, shown } => !shown && rows.first().is_none_or(|e| !e.fold.expanded()),
            Unit::Subagents(_) | Unit::Job(_) | Unit::Thinking(_) | Unit::Prose { .. } => false,
        }
    }

    /// The entries this unit holds, for the cursor and the hover.
    fn ids(&self) -> Vec<BlockId> {
        match self {
            Unit::Entry(e) => vec![e.id],
            Unit::Subagents(g) => g.rows.iter().map(|e| e.id).collect(),
            Unit::Thoughts { rows, .. } => rows.iter().map(|e| e.id).collect(),
            Unit::Job(_) | Unit::Thinking(_) | Unit::Prose { .. } => Vec::new(),
        }
    }

    fn render(&self, cx: &Cx<'_>, here: &Here) -> AnyElement {
        match self {
            Unit::Entry(e) => entry(cx, e, here),
            Unit::Subagents(g) => group(cx, g, here),
            Unit::Job(JobBlock::Row { name, secs, last, .. }) => {
                icon_row(cx.t, Icon::Loader, cx.t.accent, cx.t.text, format!("{name} · {} · {last}", run_time(*secs)))
                    .into_any_element()
            }
            Unit::Job(_) => div().into_any_element(),
            Unit::Thoughts { rows, shown } => thoughts(cx, rows, *shown, here),
            Unit::Thinking(l) => live_thinking(cx, l),
            Unit::Prose { md, linked, .. } => prose(cx, None, md, *linked),
        }
    }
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

/// Whether a block's expanded form shows more than its folded one: the fold slot is drawn only for those.
fn folds(b: &Block, lim: &Limits) -> bool {
    match b {
        Block::Result { blocks, .. } => blocks.iter().any(|b| tool_folds(b, lim)),
        Block::Tool(tl) => tool_folds(tl, lim),
        Block::Thinking { md, secs } => secs.is_some() && !md.src.trim().is_empty(),
        Block::Job(JobBlock::BashResult { .. }) => true,
        Block::UserPrompt { .. }
        | Block::Prose { .. }
        | Block::Notice { .. }
        | Block::Woken { .. }
        | Block::Retry { .. }
        | Block::Compaction(_)
        | Block::Todo { .. }
        | Block::ParkedPlan { .. }
        | Block::Error { .. }
        | Block::Answered { .. }
        | Block::Call(_)
        | Block::Job(JobBlock::Row { .. })
        | Block::Job(JobBlock::Details { .. })
        | Block::Terminal { .. } => false,
    }
}

fn tool_folds(b: &ToolBlock, lim: &Limits) -> bool {
    match b {
        ToolBlock::Bash { .. } => true,
        ToolBlock::Diff { diff, .. } => diff.lines().count() > lim.diff_cut,
        ToolBlock::Text { text, .. } => text.lines().count() > lim.text_cut,
        ToolBlock::Error { text } => text.lines().count() > 1,
        ToolBlock::Header { .. }
        | ToolBlock::BashBackground { .. }
        | ToolBlock::Plan { .. }
        | ToolBlock::Read { .. }
        | ToolBlock::Image { .. }
        | ToolBlock::Count { .. }
        | ToolBlock::Review { .. }
        | ToolBlock::Ask { .. }
        | ToolBlock::Chart(_)
        | ToolBlock::Todo { .. }
        | ToolBlock::Streaming { .. }
        | ToolBlock::Running { .. }
        | ToolBlock::Pty { .. } => false,
    }
}

/// A block that is one line when it is folded: the spacing between two such blocks is a `GRID`, not a `STACK`.
fn one_line(e: &Entry) -> bool {
    match &e.block {
        Block::Thinking { md, secs } => !(!md.src.trim().is_empty() && (secs.is_none() || e.fold.expanded())),
        // gate: allow(shared-text) measures the text to size the row and draws nothing
        Block::Notice { text, .. } => !text.contains('\n'),
        Block::Retry { .. } | Block::Compaction(_) => true,
        Block::Answered { answer, .. } => !answer.contains('\n'),
        Block::Tool(tl) => tool_one_line(std::slice::from_ref(tl)),
        Block::Result { blocks, images, .. } => images.is_empty() && tool_one_line(blocks),
        Block::Call(c) => c.name != "bash" && c.name != "write" && c.name != "edit",
        Block::UserPrompt { .. }
        | Block::Prose { .. }
        | Block::Woken { .. }
        | Block::Todo { .. }
        | Block::ParkedPlan { .. }
        | Block::Error { .. }
        | Block::Job(_)
        | Block::Terminal { .. } => false,
    }
}

fn tool_one_line(blocks: &[ToolBlock]) -> bool {
    blocks.iter().all(|b| match b {
        ToolBlock::Header { .. }
        | ToolBlock::Plan { .. }
        | ToolBlock::Read { .. }
        | ToolBlock::Count { .. }
        | ToolBlock::Image { .. }
        | ToolBlock::BashBackground { .. } => true,
        ToolBlock::Bash { .. }
        | ToolBlock::Diff { .. }
        | ToolBlock::Review { .. }
        | ToolBlock::Ask { .. }
        | ToolBlock::Chart(_)
        | ToolBlock::Todo { .. }
        | ToolBlock::Text { .. }
        | ToolBlock::Error { .. }
        | ToolBlock::Streaming { .. }
        | ToolBlock::Running { .. }
        | ToolBlock::Pty { .. } => false,
    })
}

/// One entry, drawn as its kind shows.
fn entry(cx: &Cx<'_>, e: &Entry, here: &Here) -> AnyElement {
    let foldable = folds(&e.block, &cx.st.limits);
    match &e.block {
        Block::UserPrompt { text, images, .. } => user(cx, e.id, text, images).into_any_element(),
        Block::Prose { md, linked } => prose(cx, Some(e.id), md, *linked),
        Block::Thinking { md, secs } => thinking(cx, e, md, *secs, here),
        Block::Notice { text, tone } => notice(cx, Sentence::new(text), *tone),
        Block::Woken { jobs, notify } => woken(cx, *jobs, *notify),
        Block::Retry { attempt, max, reason, delay, until } => retry(cx, *attempt, *max, reason, *delay, *until),
        Block::Compaction(c) => compaction(cx, *c),
        // The agent's list is drawn over the tile (`todo_overlay`), not in the column.
        Block::Todo { .. } => div().into_any_element(),
        Block::ParkedPlan { path, .. } => parked(cx, path),
        Block::Error { text } => error(cx, Sentence::new(text)),
        Block::Answered { summary: what, host, answer, .. } => answered(cx, what, host, answer),
        Block::Tool(tl) => results(cx, e, here, foldable, std::slice::from_ref(tl), &[]),
        Block::Call(c) => call(cx, here, c),
        Block::Result { blocks, images, .. } => results(cx, e, here, foldable, blocks, images),
        Block::Job(JobBlock::BashResult { command, output, tone, facts }) => {
            bash_job(cx, e, here, command, output, *tone, facts)
        }
        Block::Job(JobBlock::Row { .. }) => group(cx, &Group { rows: vec![e], running: Vec::new() }, here),
        Block::Job(d @ JobBlock::Details { .. }) => details(cx, here, d),
        // The live pty is drawn at its call (`call`); the entry marks where the terminal is in the transcript.
        Block::Terminal { .. } => div().into_any_element(),
    }
}

/// The text of a retry: the wait left, counted down from `until` while the wait runs.
fn retry_text(attempt: u32, max: u32, delay: Duration, reason: &str, until: Option<Instant>, now: Instant) -> Sentence {
    let left = until.map_or(delay, |u| u.saturating_duration_since(now));
    Sentence::new(&mu_base::events::retry_notice(attempt, max, left, reason))
}

/// Selection hook for one block's markdown text, when the transcript accepts pointer touches.
fn text_select(cx: &Cx<'_>, id: BlockId) -> Option<markdown::TextSelect> {
    let p = cx.st.pointer.clone()?;
    let range = cx.st.text_selection.filter(|s| s.block == id).map(|s| s.range);
    Some(markdown::TextSelect { range, on_touch: Rc::new(move |t, window, app| p(Touch::Text(id, t), window, app)) })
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
        )))
}

/// Live thinking: its text while it streams (when thinking is shown), then its time so far. The marker is the last
/// row, as the TUI's is: the stream commits each stable paragraph as a block above this unit, so a marker drawn over
/// the open text would sit below the committed paragraphs and jump down every time one is committed.
fn live_thinking(cx: &Cx<'_>, l: &LiveThinking) -> AnyElement {
    let t = cx.t;
    let mut col = div().flex().flex_col().w_full().min_w_0().gap(pt(metrics::GRID));
    if let Some(md) = &l.md {
        col = col.child(thinking_rail(t, md, None));
    }
    col.child(icon_row(t, Icon::Brain, t.accent, t.secondary, format!("Thinking… {}s", l.secs))).into_any_element()
}

fn prose(cx: &Cx<'_>, id: Option<BlockId>, md: &Markdown, linked: bool) -> AnyElement {
    let select = id.and_then(|id| text_select(cx, id));
    let refs = cx.st.refs.clone().filter(|_| linked);
    let el = markdown::view_selectable(cx.t, md, Style { linked, muted: false, refs: refs.clone() }, select);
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
    let mut col = div().flex().flex_col().w_full().min_w_0().gap(pt(metrics::GRID)).child(fold_head(cx, e, body, head));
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
        .child(fold_head(cx, first, true, head))
        .when(first.fold.expanded(), |c| c.child(rails()))
        .into_any_element()
}

fn notice(cx: &Cx<'_>, text: Sentence, tone: NoticeTone) -> AnyElement {
    let t = cx.t;
    let row = match tone {
        NoticeTone::Info => icon_row(t, Icon::Info, t.tertiary, t.secondary, sentences(text)),
        NoticeTone::Error => icon_row(t, Icon::CircleAlert, t.err, t.err, sentences(text)),
    };
    row.into_any_element()
}

fn woken(cx: &Cx<'_>, jobs: bool, notify: bool) -> AnyElement {
    let what = match (jobs, notify) {
        (true, true) => " · a finished job and a message",
        (true, false) => " · a finished job",
        (false, true) => " · a message",
        (false, false) => "",
    };
    icon_row(cx.t, Icon::Sparkles, cx.t.accent, cx.t.secondary, format!("Turn started without a prompt{what}"))
        .into_any_element()
}

fn retry(cx: &Cx<'_>, attempt: u32, max: u32, reason: &str, delay: Duration, until: Option<Instant>) -> AnyElement {
    let t = cx.t;
    let text = retry_text(attempt, max, delay, reason, until, Instant::now());
    icon_row(t, Icon::Retry, t.tertiary, t.secondary, sentences(text)).into_any_element()
}

fn compaction(cx: &Cx<'_>, c: Compaction) -> AnyElement {
    let t = cx.t;
    let row = match c {
        Compaction::Running => icon_row(t, Icon::Loader, t.accent, t.secondary, "Compacting context…"),
        Compaction::Done { before, after } => icon_row(
            t,
            Icon::Fold,
            t.tertiary,
            t.secondary,
            sentences(format!("compacted {before}→{}", crate::ux::copy::count(after as usize, "token", "tokens"))),
        ),
    };
    row.into_any_element()
}

fn parked(cx: &Cx<'_>, path: &std::path::Path) -> AnyElement {
    let t = cx.t;
    let text = format!("Plan parked · {}", tilde(&path.display().to_string(), cx.v.home()));
    icon_row(t, Icon::Plan, t.tertiary, t.secondary, sentences(&text)).into_any_element()
}

fn error(cx: &Cx<'_>, text: Sentence) -> AnyElement {
    let t = cx.t;
    card(t)
        .w_full()
        .min_w_0()
        .p(pt(metrics::PAD))
        .child(icon_row(t, Icon::CircleAlert, t.err, t.err, sentences(text)))
        .into_any_element()
}

fn answered(cx: &Cx<'_>, what: &str, host: &str, answer: &str) -> AnyElement {
    let t = cx.t;
    let base = format!("answered on {host}: {answer}");
    let text = if what.is_empty() { base } else { format!("{what} · {base}") };
    icon_row(t, Icon::Check, t.ok, t.secondary, sentences(&text)).into_any_element()
}

fn user(cx: &Cx<'_>, id: BlockId, text: &str, images: &[ImageRef]) -> Div {
    let t = cx.t;
    // The thumbnails stand for the images: markers from a terminal session's prompts are dropped.
    let text = if images.is_empty() { text.to_string() } else { without_image_markers(text) };
    let body = match skill_call(&text) {
        Some(call) => {
            let head = ui(t)
                .flex()
                .items_center()
                .gap(pt(metrics::GRID))
                .child(div().flex_none().font_weight(ty::BODY.emphasized).child(format!("/skill:{}", call.name)))
                .child(press::truncated(
                    press::item_id("skill-path", id.0 as usize),
                    small(t).child(format!("· {}", tilde(call.path, cx.v.home()))),
                    format!("· {}", tilde(call.path, cx.v.home())),
                ));
            let mut body = div().flex().flex_col().gap(pt(metrics::GRID)).child(head);
            if !call.args.is_empty() {
                body = body.child(md_div_selectable(t, call.args, false, false, text_select(cx, id)));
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

/// The markdown source rendered for a `Block::UserPrompt`, shared with pointer text-selection extraction.
pub(crate) fn user_prompt_markdown(text: &str, has_images: bool) -> Option<String> {
    let cleaned = if has_images { without_image_markers(text) } else { text.to_string() };
    match skill_call(&cleaned) {
        Some(call) if !call.args.is_empty() => Some(call.args.to_string()),
        Some(_) => None,
        None if cleaned.is_empty() => None,
        None => Some(end_quotes(&cleaned)),
    }
}

/// Markdown source as a block of its own. A prompt or a review is parsed once, not for each frame that draws it.
fn md_div(t: &Theme, src: &str, muted: bool, linked: bool) -> Div {
    md_div_selectable(t, src, muted, linked, None)
}

fn md_div_selectable(t: &Theme, src: &str, muted: bool, linked: bool, select: Option<markdown::TextSelect>) -> Div {
    let md = PARSED.with(|m| m.get(memo::key(&[&src]), src.len(), || Markdown::new(src)));
    div().min_w_0().child(markdown::view_selectable(t, &md, Style { linked, muted, refs: None }, select))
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

/// A call's results under one head: the header's row, then what each of the call's blocks shows.
fn results(
    cx: &Cx<'_>,
    e: &Entry,
    here: &Here,
    foldable: bool,
    blocks: &[ToolBlock],
    images: &[ImageRef],
) -> AnyElement {
    let facts = facts_of(blocks);
    let headed = blocks.iter().any(|b| matches!(b, ToolBlock::Header { .. }));
    let mut col = div().flex().flex_col().w_full().min_w_0().gap(pt(metrics::GRID));
    for b in blocks {
        if let Some(el) = tool_block(cx, e, here, foldable, &facts, b) {
            col = col.child(el);
        }
    }
    let indent = if headed { ty::BODY.line + metrics::GRID } else { 0.0 };
    col.when(!images.is_empty(), |c| c.child(thumbs(cx, e.id, images, indent))).into_any_element()
}

/// One block of a call's results. `None` for a block that shows only in the header's facts.
fn tool_block(
    cx: &Cx<'_>,
    e: &Entry,
    here: &Here,
    foldable: bool,
    facts: &[String],
    b: &ToolBlock,
) -> Option<AnyElement> {
    let t = cx.t;
    let indent = ty::BODY.line + metrics::GRID;
    let expanded = e.fold.expanded();
    let el = match b {
        ToolBlock::Header { name, args, meta: m, failed } => {
            let (i, fg) = if *failed { (Icon::CircleAlert, t.err) } else { (verb_icon(name), t.tertiary) };
            let slot = lead(t, here, foldable.then_some(e.fold), i, fg);
            let head =
                head_row(t, here.id("target"), slot, capitalize(name), Some(summary(name, args, m.as_ref())), facts);
            fold_head(cx, e, foldable, head)
        }
        ToolBlock::Bash { command, output, tone, facts: fs, timeout } => {
            let status = bash_status(cx, tone_icon(t, *tone), &with_timeout(fs, *timeout));
            bash_card(cx, here, foldable.then_some(e), command, status, expanded, bash_body(e, output))
        }
        ToolBlock::BashBackground { .. }
        | ToolBlock::Plan { .. }
        | ToolBlock::Read { .. }
        | ToolBlock::Image { .. }
        | ToolBlock::Count { .. } => return None,
        ToolBlock::Diff { path, lang, diff: text, .. } => {
            let mut col = div().w_full().min_w_0().flex().flex_col().gap(pt(metrics::GRID)).child(diff::view(
                t,
                here.id("diff"),
                path,
                lang,
                text,
                expanded,
            ));
            let rows = text.lines().count();
            if rows > cx.st.limits.diff_cut {
                let more =
                    if expanded { String::new() } else { format!("{} more lines", rows - cx.st.limits.diff_cut) };
                let slot = lead(t, here, Some(e.fold), Icon::Ellipsis, t.tertiary);
                let row = row_of(t, slot, t.secondary, more);
                col = col.child(click(row, ("diff", e.id.0), e.id, cx.toggle));
            }
            col.into_any_element()
        }
        ToolBlock::Review { md, needs_fixes: _ } => {
            card(t).w_full().min_w_0().p(pt(metrics::PAD)).child(md_div(t, md, false, true)).into_any_element()
        }
        ToolBlock::Ask { questions, answers } => ask(cx, questions, answers, indent),
        ToolBlock::Chart(c) => super::chart::view(t, c),
        ToolBlock::Todo { phases } => {
            card(t).w_full().min_w_0().px(pt(metrics::PAD)).py(pt(10.0)).child(todo_rows(t, phases)).into_any_element()
        }
        ToolBlock::Text { text, heading } => text_rows(cx, e, text, *heading, indent),
        ToolBlock::Error { text } => error_rows(cx, e, text, indent),
        ToolBlock::Streaming { name, args } => streaming(cx, here, name, args),
        ToolBlock::Running { name, args, tail, elapsed } => running(cx, here, name, args, tail, *elapsed),
        ToolBlock::Pty { args, rows, cursor, elapsed, waiting } => {
            pty_card(cx, command_of(args), *elapsed, *waiting, rows, *cursor, None)
        }
    };
    Some(el)
}

/// A call as it stands: its arguments streaming, its bash card with the live tail, or its spinner header.
fn call(cx: &Cx<'_>, here: &Here, c: &Call) -> AnyElement {
    let secs = c.started.elapsed().as_secs();
    match c.state {
        CallState::Streaming => streaming(cx, here, &c.name, &c.args),
        CallState::Running => match cx.v.pty.as_ref().filter(|p| p.id == c.id) {
            Some(p) => {
                let s = p.screen();
                pty_card(cx, command_of(&c.args), secs, p.waiting, &s.text_rows(), s.cursor, cx.st.pty_fit.as_ref())
            }
            None => running(cx, here, &c.name, &c.args, &c.live.tail(cx.st.limits.bash_tail), secs),
        },
    }
}

fn streaming(cx: &Cx<'_>, here: &Here, name: &str, args: &Value) -> AnyElement {
    let t = cx.t;
    if name == "bash" {
        let status = status_icon(t, Icon::Loader, t.accent);
        return bash_card(cx, here, None, command_of(args), status, true, None);
    }
    let slot = lead(t, here, None, verb_icon(name), t.tertiary);
    let head =
        head_row(t, here.id("target"), slot, capitalize(name), Some(summary(name, args, None)), &["…".to_string()]);
    let body = match name {
        "write" => args["content"].as_str(),
        "edit" => args["input"].as_str(),
        _ => None,
    };
    let Some(body) = body.filter(|b| !b.is_empty()) else { return head.into_any_element() };
    let lines: Vec<&str> = body.lines().collect();
    let cut = lines.len().saturating_sub(cx.st.limits.stream_tail);
    let mut rows = mono(t).flex().flex_col().text_color(t.secondary);
    if cut > 0 {
        rows = rows.child(small(t).text_color(t.tertiary).child(format!("… {cut} more lines")));
    }
    for (i, l) in lines[cut..].iter().enumerate() {
        let fg = if name == "edit" { edit_line_color(t, l) } else { t.secondary };
        let shown = if l.is_empty() { " ".to_string() } else { l.to_string() };
        rows = rows.child(press::truncated(
            here.id(format!("line{i}")),
            div().flex_none().text_color(fg).child(shown.clone()),
            shown,
        ));
    }
    card(t)
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .child(div().px(pt(metrics::PAD)).py(pt(8.0)).child(head))
        .child(separator(t))
        .child(div().w_full().min_w_0().bg(t.well).px(pt(metrics::PAD)).py(pt(10.0)).child(rows))
        .into_any_element()
}

/// A line of an edit's input as it streams: additions in `ok`, the patch's markers in `label`, the rest muted.
fn edit_line_color(t: &Theme, l: &str) -> Hsla {
    if l.starts_with('+') {
        t.ok
    } else if l.starts_with("PUT") || l.starts_with("CUT") || l.starts_with('[') || l.starts_with("***") {
        t.label
    } else {
        t.secondary
    }
}

fn running(cx: &Cx<'_>, here: &Here, name: &str, args: &Value, tail: &[String], elapsed: u64) -> AnyElement {
    let t = cx.t;
    if name == "bash" {
        let status = running_status(t, elapsed);
        return bash_card(cx, here, None, command_of(args), status, true, (!tail.is_empty()).then_some(tail));
    }
    let slot = lead(t, here, None, Icon::Loader, t.accent);
    head_row(t, here.id("target"), slot, capitalize(name), Some(summary(name, args, None)), &[]).into_any_element()
}

fn pty_card(
    cx: &Cx<'_>,
    command: &str,
    elapsed: u64,
    waiting: bool,
    rows: &[String],
    cursor: (usize, usize),
    fit: Option<&pty::Fit>,
) -> AnyElement {
    let c = cx.view_ctx();
    pty::card(&c, command, elapsed, waiting, rows, cursor, fit)
}

fn text_rows(cx: &Cx<'_>, e: &Entry, text: &str, heading: bool, indent: f32) -> AnyElement {
    let t = cx.t;
    let lines: Vec<&str> = text.lines().collect();
    let shown = if e.fold.expanded() { lines.len() } else { lines.len().min(cx.st.limits.text_cut) };
    let mut col = div().pl(pt(indent)).flex().flex_col();
    if heading {
        col = col.child(md_div(t, &lines[..shown].join("\n"), false, false));
    } else {
        for l in &lines[..shown] {
            col = col.child(meta(t).child(l.to_string()));
        }
    }
    if shown < lines.len() {
        col = col.child(small(t).text_color(t.tertiary).child(format!("… {} more lines", lines.len() - shown)));
    }
    col.into_any_element()
}

/// An error's first line when folded, its lines (up to the limit) when expanded.
fn error_rows(cx: &Cx<'_>, e: &Entry, text: &str, indent: f32) -> AnyElement {
    let t = cx.t;
    let lines: Vec<&str> = text.lines().collect();
    let shown = if e.fold.expanded() { lines.len().min(cx.st.limits.error_lines) } else { lines.len().min(1) };
    let mut col = div().pl(pt(indent)).flex().flex_col();
    for (n, l) in lines[..shown].iter().enumerate() {
        let fg = if n == 0 { t.err } else { t.secondary };
        col = col.child(meta(t).text_color(fg).child(l.to_string()));
    }
    if lines.len() > shown {
        col = col.child(small(t).text_color(t.tertiary).child(format!("… {} more lines", lines.len() - shown)));
    }
    col.into_any_element()
}

fn ask(cx: &Cx<'_>, questions: &[AskQ], answers: &[Option<String>], indent: f32) -> AnyElement {
    let t = cx.t;
    let mut col = div().pl(pt(indent)).flex().flex_col().gap(pt(metrics::GRID));
    for (q, a) in questions.iter().zip(answers) {
        let mut item = div().flex().flex_col().min_w_0();
        if let Some(c) = &q.context {
            item = item.child(meta(t).child(stacked(c)));
        }
        item = item.child(ui(t).font_weight(ty::BODY.emphasized).child(q.title()));
        if let Some(a) = a {
            item = item.child(meta(t).child(stacked(a)));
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
pub fn todo_overlay(c: &ViewCtx, phases: &[Phase], open: bool, scroll: &ScrollHandle, toggle: TodoFold) -> Option<Div> {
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
            .child(todo_rows(t, phases))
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
fn todo_rows(t: &Theme, phases: &[Phase]) -> Div {
    let multi = phases.len() > 1;
    let mut rows = div().flex().flex_col().gap(pt(metrics::GRID));
    for p in phases {
        if multi {
            rows = rows.child(small(t).child(p.name.clone()));
        }
        for task in &p.tasks {
            rows = rows.child(todo_row(t, task));
        }
    }
    rows
}

fn todo_row(t: &Theme, task: &Task) -> Div {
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
    row_of(t, lead, tone, text)
}

fn bash_job(
    cx: &Cx<'_>,
    e: &Entry,
    here: &Here,
    command: &str,
    output: &[String],
    tone: Tone,
    facts: &[Fact],
) -> AnyElement {
    let status = bash_status(cx, tone_icon(cx.t, tone), facts);
    bash_card(cx, here, Some(e), command, status, e.fold.expanded(), bash_body(e, output))
}

/// The output of a bash card: shown under its hairline when the entry is expanded.
fn bash_body<'a>(e: &Entry, output: &'a [String]) -> Option<&'a [String]> {
    (e.fold.expanded() && !output.is_empty()).then_some(output)
}

/// A bash card with a compact header, an expanded command well, and optional output. The header names the
/// command only while the well is closed: open, the well holds it once.
fn bash_card(
    cx: &Cx<'_>,
    here: &Here,
    fold_of: Option<&Entry>,
    command: &str,
    status: Div,
    show_command: bool,
    body: Option<&[String]>,
) -> AnyElement {
    let t = cx.t;
    let trimmed = command.trim_end();
    let summary = trimmed.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    let slot = lead(t, here, fold_of.map(|e| e.fold), Icon::Terminal, t.tertiary);
    let in_well = show_command && !command.is_empty();
    let title = div()
        .flex()
        .flex_grow(1.0)
        .items_center()
        .min_w_0()
        .gap(pt(metrics::STACK))
        .debug_selector(|| "bash-title".to_string())
        .child(slot)
        .children((!in_well).then(|| {
            div().flex().flex_1().min_w_0().debug_selector(|| "bash-summary".to_string()).child(press::truncated(
                here.id("summary"),
                mono(t).flex_1().child(summary.to_string()),
                summary.to_string(),
            ))
        }));
    let head = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(pt(metrics::STACK))
        .px(pt(metrics::PAD))
        .py(pt(8.0))
        .child(title)
        .child(status.ml_auto());
    let head = match fold_of {
        Some(e) => click(head, ("fold", e.id.0), e.id, cx.toggle),
        None => head.into_any_element(),
    };
    let mut out = card(t).w_full().min_w_0().overflow_hidden().child(head);
    if in_well {
        let cmd_lines = mono(t).flex().flex_col().min_w_0().text_color(t.text).children(
            command
                .split('\n')
                .map(|l| div().w_full().min_w_0().child(if l.is_empty() { " ".to_string() } else { l.to_string() })),
        );
        out = out.child(separator(t)).child(
            div()
                .w_full()
                .min_w_0()
                .bg(t.well)
                .px(pt(metrics::PAD))
                .py(pt(10.0))
                .debug_selector(|| "bash-command".to_string())
                .child(cmd_lines),
        );
    }
    if let Some(lines) = body {
        out = out.child(separator(t)).child(
            div().w_full().min_w_0().bg(t.well).px(pt(metrics::PAD)).py(pt(10.0)).child(output_lines(
                t,
                here.id("output"),
                lines,
            )),
        );
    }
    out.into_any_element()
}

/// The status of a finished call: its facts (a failure's in its colour), then its icon at the card's edge, where
/// every card's icon sits. A success has none, as no other finished tool row marks one.
fn bash_status(cx: &Cx<'_>, mark: Option<(Icon, Hsla)>, facts: &[Fact]) -> Div {
    let t = cx.t;
    let mut s = meta(t).flex().flex_none().items_center().gap(pt(metrics::GRID));
    for (k, f) in facts.iter().enumerate() {
        if k > 0 {
            s = s.child("·");
        }
        s = s.child(div().text_color(roles::color(cx.t, f.role())).child(f.label()));
    }
    s.children(mark.map(|(i, fg)| icon(i, ty::CALLOUT, fg)))
}

fn running_status(t: &Theme, elapsed: u64) -> Div {
    meta(t).flex().flex_none().items_center().gap(pt(metrics::GRID)).child(format!("{elapsed}s")).child(icon(
        Icon::Loader,
        ty::CALLOUT,
        t.accent,
    ))
}

fn status_icon(t: &Theme, i: Icon, fg: Hsla) -> Div {
    meta(t).flex().flex_none().items_center().child(icon(i, ty::CALLOUT, fg))
}

/// A finished call's mark: none for a success.
fn tone_icon(t: &Theme, tone: Tone) -> Option<(Icon, Hsla)> {
    match tone {
        Tone::Pending => Some((Icon::Loader, t.accent)),
        Tone::Success => None,
        Tone::Error => Some((Icon::CircleX, t.err)),
    }
}

/// Footer facts with the call's timeout placed after the wall time, as the TUI's footer places it.
fn with_timeout(facts: &[Fact], timeout: Option<f64>) -> Vec<Fact> {
    let mut out = facts.to_vec();
    if let Some(t) = timeout_part(timeout) {
        let at = out.iter().position(|f| matches!(f, Fact::Wall(_) | Fact::Running(_))).map_or(0, |i| i + 1);
        out.insert(at, t);
    }
    out
}

fn output_lines(t: &Theme, id: ElementId, lines: &[String]) -> Div {
    mono(t).flex().flex_col().text_color(t.secondary).children(lines.iter().enumerate().map(|(i, l)| {
        let shown = if l.is_empty() { " ".to_string() } else { l.clone() };
        press::truncated(press::child_id(id.clone(), i.to_string()), div().flex_none().child(shown.clone()), shown)
    }))
}

/// The head's counts: finished first, then only the states some row is in.
fn tally(jobs: &[&JobBlock]) -> Vec<String> {
    let (mut done, mut failed, mut running, mut queued, mut reading) = (0, 0, 0, 0, 0);
    for j in jobs {
        if let JobBlock::Row { state, cost, .. } = j {
            match (state, cost) {
                (_, CostState::Pending) => reading += 1,
                (SubagentState::Queued, _) => queued += 1,
                (SubagentState::Running, _) => running += 1,
                (SubagentState::Done, _) => done += 1,
                (SubagentState::Failed, _) => failed += 1,
            }
        }
    }
    let mut parts = vec![format!("{done} done")];
    for (n, word) in [(failed, "failed"), (running, "running"), (queued, "queued"), (reading, "reading cost")] {
        if n > 0 {
            parts.push(format!("{n} {word}"));
        }
    }
    parts
}

/// A subagent's group: a head that counts the rows, the rows under it when the group is expanded. The head folds
/// the group, through its first row's entry.
fn group(cx: &Cx<'_>, g: &Group<'_>, here: &Here) -> AnyElement {
    let t = cx.t;
    let jobs: Vec<&JobBlock> = g
        .rows
        .iter()
        .filter_map(|e| match &e.block {
            Block::Job(j) => Some(j),
            _ => None,
        })
        .chain(g.running.iter())
        .collect();
    let parts = tally(&jobs);
    let first = g.rows.first().copied();
    let fold = first.map(|e| e.fold);
    let slot = lead(t, here, fold, Icon::Bot, t.tertiary);
    let head = ui(t)
        .flex()
        .items_center()
        .gap(pt(metrics::GRID))
        .whitespace_nowrap()
        .text_color(t.secondary)
        .child(slot)
        .child(div().flex_none().child("Subagents"))
        .child(div().flex_none().text_color(t.tertiary).child(parts.join(" · ")));
    let head = match first {
        Some(e) => fold_head(cx, e, true, head),
        None => head.into_any_element(),
    };
    let col = div().flex().flex_col().w_full().min_w_0().gap(pt(metrics::GRID)).child(head);
    col.when(fold != Some(Fold::Folded), |c| c.children(jobs.iter().filter_map(|j| sub_card(t, j)))).into_any_element()
}

fn token_count(n: u64) -> String {
    if n < 1000 {
        return n.to_string();
    }
    let (unit, suffix) = if n >= 1_000_000 { (1_000_000., "M") } else { (1000., "k") };
    let value = format!("{:.1}", n as f64 / unit);
    format!("{}{suffix}", value.trim_end_matches(".0"))
}

fn sub_card(t: &Theme, job: &JobBlock) -> Option<Div> {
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
    let title = row()
        .child(icon(mark, ty::BODY, color))
        .child(ui(t).min_w_0().font_weight(ty::BODY.emphasized).child(name.clone()))
        .child(
            small(t)
                .bg(color.opacity(0.12))
                .rounded(pt(metrics::RADIUS))
                .px(pt(metrics::GRID))
                .text_color(t.text)
                .child(label),
        )
        .child(div().flex_1())
        .child(meta(t).child(run_time(*secs)))
        .children(price.map(|s| ui(t).child(s)));
    let activity = result_line.as_ref().unwrap_or(last);
    let activity_style = if result_line.is_some() { ui(t) } else { mono(t) };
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
            .children(model.as_ref().map(|m| meta(t).child(m.clone())))
            .when(!activity.is_empty(), |d| d.child(activity_style.child(activity.clone())))
            .child(usage),
    )
}

/// A job's detail rows under it: its task, agent, run time and directory, the last activity and the output's tail.
fn details(cx: &Cx<'_>, here: &Here, j: &JobBlock) -> AnyElement {
    let t = cx.t;
    let JobBlock::Details { task, agent, secs, cwd, last, output_tail } = j else {
        return div().into_any_element();
    };
    let mut col = div().pl(pt(ty::BODY.line + metrics::GRID)).flex().flex_col().min_w_0();
    for l in task {
        col = col.child(meta(t).child(l.clone()));
    }
    col = col.child(meta(t).child(format!("{agent} · {} · {cwd}", run_time(*secs))));
    if let Some(l) = last {
        col = col.child(meta(t).child(format!("last: {l}")));
    }
    if let Some(lines) = output_tail {
        col = col.child(output_lines(t, here.id("tail"), lines));
    }
    col.into_any_element()
}

/// A tool's one-line head: the leading slot, the verb, the target in code, and the facts in tertiary.
fn head_row(t: &Theme, id: ElementId, slot: Div, verb: String, target: Option<String>, facts: &[String]) -> Div {
    let mut row = ui(t)
        .flex()
        .items_center()
        .gap(pt(metrics::GRID))
        .whitespace_nowrap()
        .text_color(t.secondary)
        .child(slot)
        .child(div().flex_none().child(verb));
    if let Some(target) = target {
        row = row.child(press::truncated(id, mono(t).text_color(t.secondary).child(target.clone()), target));
    }
    if !facts.is_empty() {
        row = row.child(div().flex_none().text_color(t.tertiary).child(facts.join(" · ")));
    }
    row
}

/// What a call's header adds to its row: the sizes and counts its blocks report.
fn facts_of(blocks: &[ToolBlock]) -> Vec<String> {
    blocks
        .iter()
        .filter_map(|b| match b {
            ToolBlock::Read { lines } | ToolBlock::Plan { lines } => {
                Some(crate::ux::copy::count(*lines, "line", "lines"))
            }
            ToolBlock::Count { what, n } => Some(format!("{n} {}", what.label())),
            ToolBlock::Todo { phases } => {
                let (done, total) = todo_counts(phases);
                Some(format!("{done}/{total}"))
            }
            ToolBlock::Image { mime, bytes } => Some(format!("{mime}, {}", mu_front::units::format_bytes(*bytes))),
            ToolBlock::BashBackground { .. } => Some("started job".to_string()),
            ToolBlock::Header { .. }
            | ToolBlock::Bash { .. }
            | ToolBlock::Diff { .. }
            | ToolBlock::Review { .. }
            | ToolBlock::Ask { .. }
            | ToolBlock::Chart(_)
            | ToolBlock::Text { .. }
            | ToolBlock::Error { .. }
            | ToolBlock::Streaming { .. }
            | ToolBlock::Running { .. }
            | ToolBlock::Pty { .. } => None,
        })
        .collect()
}

/// The icon that names a tool's verb.
fn verb_icon(verb: &str) -> Icon {
    match verb {
        "read" => Icon::FileText,
        "write" => Icon::FilePlus,
        "glob" => Icon::File,
        "grep" => Icon::Search,
        "edit" => Icon::Pencil,
        "bash" => Icon::Terminal,
        "task" => Icon::Bot,
        "todo" => Icon::ListTodo,
        _ => Icon::Info,
    }
}

fn capitalize(name: &str) -> String {
    let mut cs = name.chars();
    match cs.next() {
        Some(f) => f.to_uppercase().chain(cs).collect(),
        None => String::new(),
    }
}

fn command_of(args: &Value) -> &str {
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
fn fold_head(cx: &Cx<'_>, e: &Entry, foldable: bool, head: Div) -> AnyElement {
    if foldable {
        let hint = cx.view_ctx().hint(&mu_front::keymap::TOGGLE_EXPANDED).map(|h| h.ml_auto().pl(pt(metrics::GRID)));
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
        move |_, w, cx| toggle(id, w, cx),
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
fn stacked(text: &str) -> Div {
    div().flex().flex_col().min_w_0().children(text.lines().map(|l| div().min_w_0().child(l.to_string())))
}

/// `stacked` for a notice, a status or an error: the text as a sentence, whoever wrote it.
fn sentences(text: impl Into<Sentence>) -> Div {
    stacked(text.into().as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_base::events::{AgentEvent, JobKind, SubagentState, SubagentStatus};
    use mu_base::tool::ToolOutput;
    use mu_front::block::Tone;
    use serde_json::json;
    use std::path::PathBuf;

    fn view(events: Vec<AgentEvent>) -> AgentView {
        let mut v = AgentView::new(true, false);
        for e in events {
            v.on_event(e);
        }
        v
    }

    fn job(name: &str, state: SubagentState, call: Option<&str>) -> SubagentStatus {
        SubagentStatus {
            name: name.into(),
            agent: "task".into(),
            tools: 0,
            last: String::new(),
            state,
            kind: JobKind::Subagent,
            cwd: PathBuf::from("/"),
            task: "do it".into(),
            started: SystemTime::now(),
            ended: None,
            delivered: false,
            note: None,
            session: None,
            model: None,
            changes: None,
            progress: None,
            ports: Vec::new(),
            call: call.map(str::to_string),
            result_line: None,
        }
    }

    fn bash_lines(n: usize) -> ToolBlock {
        ToolBlock::Bash {
            command: "ls".into(),
            output: (0..n).map(|i| format!("l{i}")).collect(),
            tone: Tone::Success,
            facts: Vec::new(),
            timeout: None,
        }
    }

    #[test]
    fn a_block_folds_only_when_its_expanded_form_shows_more() {
        let lim = Limits::default();
        assert!(folds(&Block::Tool(bash_lines(1)), &lim));
        assert!(folds(&Block::Tool(bash_lines(0)), &lim));
        let lines = |n: usize| (0..n).map(|i| format!("{i}")).collect::<Vec<_>>().join("\n");
        let text = |n| Block::Tool(ToolBlock::Text { text: lines(n), heading: false });
        assert!(!folds(&text(lim.text_cut), &lim));
        assert!(folds(&text(lim.text_cut + 1), &lim));
        let error = |s: &str| Block::Tool(ToolBlock::Error { text: s.into() });
        assert!(!folds(&error("one"), &lim));
        assert!(folds(&error("one\ntwo"), &lim));
        assert!(folds(&Block::thinking("hm", Some(3)), &lim));
        assert!(!folds(&Block::thinking("hm", None), &lim), "a streamed chunk has no marker to fold");
        assert!(!folds(&Block::thinking("  ", Some(3)), &lim));
        assert!(!folds(&Block::Tool(ToolBlock::Plan { lines: 3 }), &lim));
        assert!(!folds(&Block::Terminal { id: "t".into() }, &lim));
    }

    #[test]
    fn one_line_blocks_sit_a_grid_apart_and_prose_does_not() {
        let mut v = view(vec![
            AgentEvent::Notice("hello".into()),
            AgentEvent::ToolStart { id: "r".into(), name: "read".into(), args: json!({"path": "x"}), builtin: true },
            AgentEvent::ToolEnd { id: "r".into(), name: "read".into(), output: ToolOutput::ok("a\nb") },
            AgentEvent::Text("body".into()),
            AgentEvent::BlockEnd,
        ]);
        let ones: Vec<bool> = v.entries().iter().map(one_line).collect();
        assert_eq!(ones, [true, true, false]);
        v.set_fold(v.entries()[1].id, Fold::Expanded);
        assert!(one_line(&v.entries()[1]), "a read has no body to expand");
    }

    #[test]
    fn async_task_result_is_one_line_without_agent_instructions() {
        let mut v = view(vec![
            AgentEvent::ToolStart {
                id: "t1".into(),
                name: "task".into(),
                args: json!({"tasks": [{"name": "Phase3RemoteFleet", "task": "audit"}]}),
                builtin: true,
            },
            AgentEvent::ToolEnd {
                id: "t1".into(),
                name: "task".into(),
                output: ToolOutput::ok(
                    "Started 1 background job(s): Phase3RemoteFleet (task)\nWhen each finishes, mu automatically starts your next turn with its result.",
                )
                .with_display(""),
            },
        ]);
        assert_eq!(v.entries().len(), 1);
        assert!(one_line(&v.entries()[0]), "async task renders as a single header line");
        v.set_fold(v.entries()[0].id, Fold::Expanded);
        assert!(one_line(&v.entries()[0]), "no agent-facing body even when expanded");
    }

    #[test]
    fn thinking_shown_as_it_streamed_is_one_unit_that_ctrl_t_hides_behind_a_marker() {
        let mut v = view(vec![
            AgentEvent::Thinking("first thought\n\nsecond thought\n\n".into()),
            AgentEvent::Thinking("third".into()),
            AgentEvent::Text("reply".into()),
            AgentEvent::BlockEnd,
        ]);
        let chunks = v.entries().iter().filter(|e| matches!(e.block, Block::Thinking { secs: None, .. })).count();
        assert!(chunks > 1, "the thinking streamed in chunks");
        let st = TranscriptState::default();
        let thoughts = |v: &AgentView| match units(v, &st).into_iter().next() {
            Some(Unit::Thoughts { rows, shown }) => Some((rows.len(), shown, rows.iter().all(|e| !e.fold.expanded()))),
            _ => None,
        };
        assert_eq!(thoughts(&v).map(|(n, shown, _)| (n, shown)), Some((chunks, true)), "every chunk in one unit");
        let shown_key = keys(&v, &st)[0].what.clone();

        v.set_thinking_default(false);
        assert_eq!(thoughts(&v), Some((chunks, false, true)), "hidden and folded together");
        assert!(units(&v, &st)[0].one_line(), "one marker row");
        assert_ne!(keys(&v, &st)[0].what, shown_key, "the unit is drawn again");

        // A click unfolds the marker; Ctrl+T then folds it back with the rest.
        let first = v.entries()[0].id;
        v.set_fold(first, Fold::Expanded);
        assert!(!units(&v, &st)[0].one_line());
        v.set_thinking_default(true);
        v.set_thinking_default(false);
        assert_eq!(thoughts(&v), Some((chunks, false, true)));
    }

    #[test]
    fn subagent_rows_gather_under_their_call_and_their_running_jobs_join_them() {
        let v = view(vec![AgentEvent::Jobs(vec![
            job("a", SubagentState::Done, Some("t1")),
            job("b", SubagentState::Done, Some("t1")),
            job("c", SubagentState::Done, None),
            job("d", SubagentState::Running, Some("t1")),
        ])]);
        let st = TranscriptState::default();
        let u = units(&v, &st);
        assert_eq!(u.len(), 2, "one group for t1 and one for the row with no call");
        assert!(matches!(&u[0], Unit::Subagents(g) if g.rows.len() == 2 && g.running.len() == 1));
        assert!(matches!(&u[1], Unit::Subagents(g) if g.rows.len() == 1 && g.running.is_empty()));
    }

    #[test]
    fn queued_subagents_show_queued_and_turn_running_when_they_start() {
        let call = Some("t1");
        let batch = |first: SubagentState, rest: SubagentState| {
            let mut jobs = vec![job("Foundation", first, call)];
            jobs.extend(["a", "b", "c", "d"].map(|n| job(n, rest.clone(), call)));
            AgentEvent::Jobs(jobs)
        };
        let st = TranscriptState::default();
        let counts = |v: &AgentView| -> Vec<String> {
            let u = units(v, &st);
            let Some(Unit::Subagents(g)) = u.first() else { panic!("no subagent group") };
            let rows: Vec<&JobBlock> = g
                .rows
                .iter()
                .filter_map(|e| match &e.block {
                    Block::Job(j) => Some(j),
                    _ => None,
                })
                .chain(g.running.iter())
                .collect();
            tally(&rows)
        };
        let mut v = view(vec![batch(SubagentState::Running, SubagentState::Queued)]);
        assert_eq!(counts(&v), ["0 done", "1 running", "4 queued"]);
        let keyed = keys(&v, &st)[0].what.clone();

        v.on_event(batch(SubagentState::Done, SubagentState::Running));
        assert_eq!(counts(&v), ["1 done", "4 running"], "the finished one is a row, the started four run");
        assert_ne!(keys(&v, &st)[0].what, keyed, "the group is drawn again");
    }

    #[test]
    fn toggling_a_row_folds_its_whole_call() {
        let mut v = view(vec![AgentEvent::Jobs(vec![
            job("a", SubagentState::Done, Some("t1")),
            job("b", SubagentState::Done, Some("t1")),
            job("c", SubagentState::Done, None),
        ])]);
        let (a, b, c) = (v.entries()[0].id, v.entries()[1].id, v.entries()[2].id);
        let folds_of = |v: &AgentView| [a, b, c].map(|id| v.entry(id).map(|e| e.fold));
        toggle(&mut v, a);
        assert_eq!(folds_of(&v), [Some(Fold::Expanded), Some(Fold::Expanded), Some(Fold::Folded)]);
        toggle(&mut v, b);
        assert_eq!(folds_of(&v), [Some(Fold::Folded), Some(Fold::Folded), Some(Fold::Folded)]);
    }

    #[test]
    fn a_retry_counts_down_from_the_end_of_its_wait() {
        let now = Instant::now();
        let text = retry_text(2, 5, Duration::from_secs(12), "overloaded", Some(now + Duration::from_secs(8)), now);
        let text = text.as_str();
        assert!(text.contains("8s") && text.contains("overloaded") && text.contains("2/5"), "{text}");
        assert!(text.starts_with(char::is_uppercase), "{text}");
        assert!(retry_text(2, 5, Duration::from_secs(12), "overloaded", None, now).as_str().contains("12s"));
    }
}
