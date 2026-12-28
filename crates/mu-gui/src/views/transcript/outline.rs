//! Project retained entries into an ordered outline. Only the flattened keys escape this module;
//! payloads still belong to AgentView.
use super::presentation::{Activity, Presentation, Severity, present};
use super::{FoldDepth, TranscriptState, UnitKey, What, folds, one_line};
use crate::theme::metrics;
use crate::ux::copy::{count, duration};
use mu_base::events::{JobKind, SubagentState};
use mu_front::agent_view::{AgentView, Body};
use mu_front::block::parts::{job_secs, run_time};
use mu_front::block::{Block, BlockId, Entry, JobBlock, Key, NoticeTone, ToolBlock};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum RowKind {
    Block,
    Work,
    Explore,
    Agent,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct RowId {
    pub anchor: BlockId,
    pub kind: RowKind,
}

impl RowId {
    pub fn block(anchor: BlockId) -> Self {
        Self { anchor, kind: RowKind::Block }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Heading {
    pub label: String,
    pub subject: String,
    pub facts: String,
    pub severity: Severity,
    pub tint_failure: bool,
    pub running: bool,
}

impl Heading {
    pub fn color_severity(&self) -> Severity {
        if self.tint_failure { self.severity } else { Severity::Ok }
    }

    pub fn summary(&self) -> String {
        let title = [self.label.as_str(), self.subject.as_str()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if self.facts.is_empty() { title } else { format!("{title} · {}", self.facts) }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct LiveJobGroup {
    pub key: &'static str,
    pub kind: JobKind,
    pub title: String,
    pub running: usize,
    pub queued: usize,
    pub open: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct LiveJob {
    pub name: String,
    pub seconds: String,
    pub state: SubagentState,
    pub kind: JobKind,
    pub snapshot: Rc<JobBlock>,
    pub expanded: bool,
    pub indented: bool,
    output_rows: usize,
    pub layout: super::JobLayout,
}

impl LiveJob {
    pub fn status(&self) -> &str {
        match self.state {
            SubagentState::Queued => "Queued",
            SubagentState::Running => "Running",
            SubagentState::Done => "Done",
            SubagentState::Failed => "Failed",
        }
    }
}

pub(super) fn tints_failure(block: &Block) -> bool {
    matches!(block, Block::Job(_))
}

struct Node {
    row: Option<RowId>,
    what: What,
    own: Vec<BlockId>,
    children: Vec<Node>,
    detail: Option<bool>,
    compact: bool,
    prompt: bool,
    turn_start: bool,
    required: bool,
    has_open_detail: bool,
    barrier: bool,
    thinking: bool,
    calls: usize,
    failed: bool,
    severity: Severity,
    tint_failure: bool,
    call_failures: usize,
    running: bool,
    live: Vec<LiveJob>,
    /// Set by `gather`: the subtree's runs of `Subtrees::sources` and `Subtrees::rows`.
    sources: Range<usize>,
    below: Range<usize>,
    holds_reader: bool,
}

impl Node {
    fn new(what: What) -> Self {
        Self {
            row: None,
            what,
            own: Vec::new(),
            children: Vec::new(),
            detail: None,
            compact: false,
            prompt: false,
            turn_start: false,
            required: false,
            has_open_detail: false,
            barrier: false,
            thinking: false,
            calls: 0,
            failed: false,
            severity: Severity::Ok,
            tint_failure: false,
            call_failures: 0,
            running: false,
            live: Vec::new(),
            sources: 0..0,
            below: 0..0,
            holds_reader: false,
        }
    }

    fn p(&self) -> Option<&Presentation> {
        match &self.what {
            What::Tool(_, _, p) => Some(p),
            _ => None,
        }
    }

    fn work(&self) -> bool {
        !self.barrier && self.p().is_some()
    }

    fn explore(&self) -> bool {
        self.p().is_some_and(|p| matches!(p.activity, Activity::Read | Activity::Search))
    }

    fn job(&self) -> Option<&str> {
        self.p()?.job.as_deref()
    }

    fn entry(
        v: &AgentView,
        st: &TranscriptState,
        e: &Entry,
        live: Vec<LiveJob>,
        linked_job: Option<&str>,
        failed_job: bool,
    ) -> Self {
        let id = e.id;
        let row = RowId::block(id);
        let terminal = matches!(&e.block, Block::Call(c) if v.pty.as_ref().is_some_and(|pty| pty.id == c.id));
        let required = terminal
            || match &e.block {
                Block::Call(c) => c.name == "ask",
                Block::Result { blocks, .. } => blocks.iter().any(|b| matches!(b, ToolBlock::Pty { .. })),
                Block::Tool(ToolBlock::Pty { .. }) => true,
                _ => false,
            };
        let inline = e.block.inline_tool();
        let barrier = required
            || inline.is_some()
            || match &e.block {
                Block::Result { blocks, .. } => blocks.iter().any(|b| matches!(b, ToolBlock::Ask { .. })),
                Block::Tool(ToolBlock::Ask { .. }) => true,
                _ => false,
            };
        let p = if terminal || matches!(inline, Some(ToolBlock::Chart(_) | ToolBlock::Diagram(_))) {
            None
        } else {
            present(&e.block)
        };
        // The retry notice can wrap differently as the clock advances.
        let left = v.retry_countdown().filter(|(block, _)| *block == id).map(|(_, left)| left);
        let mut node = Self::new(What::Entry(id, e.generation, left));
        // Usage describes a reply; it isn't a separate stop when browsing and copying the transcript.
        node.row = (!matches!(e.block, Block::Usage { .. })).then_some(row);
        node.own.push(id);
        node.prompt = matches!(&e.block, Block::UserPrompt { .. });
        node.turn_start = matches!(&e.block, Block::UserPrompt { .. } | Block::Woken { .. });
        node.required = required;
        node.barrier = barrier;
        node.live = live;
        node.calls = usize::from(matches!(&e.block, Block::Call(_) | Block::Result { .. } | Block::Tool(_)));
        let hard_block_error =
            failed_job || matches!(&e.block, Block::Error { .. } | Block::Notice { tone: NoticeTone::Error, .. });
        node.failed = hard_block_error;
        node.tint_failure = hard_block_error;
        if hard_block_error {
            node.severity = Severity::Error;
        }
        node.running = matches!(&e.block, Block::Call(_)) || !node.live.is_empty();
        if let Some(mut p) = p {
            node.failed |= p.failed;
            node.severity = node.severity.max(p.severity);
            node.tint_failure |= p.failed && tints_failure(&e.block);
            if p.failed {
                node.call_failures = node.calls;
            }
            if p.activity == Activity::Delegate
                && let Some(job) = linked_job
            {
                p.job = Some(job.to_string());
            }
            // A result the view holds as a stub opens to fetch its output.
            p.detail |= v.body(id).is_some_and(Body::missing);
            p.detail |= match &e.block {
                Block::Call(c) => super::argument_preview(&c.name, &c.args).is_some(),
                Block::Tool(ToolBlock::Streaming { name, args }) => {
                    super::argument_preview(name, args).is_some()
                        || name == "bash" && !super::command_of(args).trim().is_empty()
                }
                _ => false,
            };
            node.running |= matches!(&e.block, Block::Tool(_)) && p.running;
            let open = if matches!(inline, Some(ToolBlock::Presented(_))) {
                st.presented.readers_open.contains(&id)
            } else {
                st.folds.get(&row).copied().unwrap_or(e.fold.expanded())
            };
            node.has_open_detail = p.detail && open;
            node.detail = p.detail.then_some(open || required);
            node.compact = inline.is_none()
                && node.detail != Some(true)
                && !matches!(&e.block, Block::Result { images, .. } if !images.is_empty());
            node.what = What::Tool(id, e.generation, Rc::new(p));
        } else {
            let foldable = folds(&e.block);
            node.detail = foldable.then_some(e.fold.expanded());
            node.has_open_detail = foldable && e.fold.expanded();
            node.thinking = !v.thinking_default() && matches!(&e.block, Block::Thinking { secs: Some(_), .. });
            node.compact = one_line(e);
        }
        node
    }

    fn group(row: RowId, label: String, subject: String, children: Vec<Node>) -> Self {
        let calls = children.iter().map(|n| n.calls).sum();
        let failed = children.iter().any(|n| n.failed);
        let tint_failure = children.iter().any(|n| n.tint_failure);
        let call_failures = children.iter().map(|n| n.call_failures).sum::<usize>();
        let any_error = children.iter().any(|n| n.severity == Severity::Error);
        let non_call_error = children.iter().any(|n| n.calls == 0 && n.severity == Severity::Error);
        let severity = match row.kind {
            RowKind::Work | RowKind::Explore => {
                if non_call_error || (any_error && calls > 0 && call_failures == calls) {
                    Severity::Error
                } else if failed {
                    Severity::Warn
                } else {
                    Severity::Ok
                }
            }
            RowKind::Agent | RowKind::Block => {
                if any_error {
                    Severity::Error
                } else if failed {
                    Severity::Warn
                } else {
                    Severity::Ok
                }
            }
        };
        let running = children.iter().any(|n| n.running);
        let required = children.iter().any(|n| n.required);
        let has_open_detail = children.iter().any(|n| n.has_open_detail);
        let mut live = Vec::new();
        for job in children.iter().flat_map(|n| &n.live) {
            if !live.iter().any(|j: &LiveJob| j.name == job.name) {
                live.push(job.clone());
            }
        }
        // The separate subagent cards already show progress. Keep unrelated active tools visible.
        let history = matches!(row.kind, RowKind::Work | RowKind::Agent)
            && !live.is_empty()
            && live.iter().all(|j| j.kind == JobKind::Subagent)
            && children
                .iter()
                .filter(|n| n.running)
                .all(|n| !n.live.is_empty() || n.p().is_some_and(|p| p.activity == Activity::Wait));
        let running = running && !history;
        // Thinking at the end is what the agent does now; the job cards already show the jobs.
        let thinking = match children.last().map(|n| &n.what) {
            Some(What::Thinking(_, _, secs)) => Some(thinking_label(*secs)),
            _ => None,
        };
        let activity = match live.as_slice() {
            _ if thinking.is_some() => thinking,
            _ if history => None,
            [] if running => Some(current_running(&children).unwrap_or_else(|| "Running".to_string())),
            [] => None,
            [j] if row.kind == RowKind::Agent => Some(format!("{} · {}", j.status(), j.seconds)),
            [j] => Some(format!("{} {} · {}", single_line(&j.name), j.status().to_lowercase(), j.seconds)),
            jobs => Some(count(jobs.len(), "active job", "active jobs")),
        };
        let failure = if call_failures > 0 && matches!(row.kind, RowKind::Work | RowKind::Explore) {
            Some(format!("{call_failures} of {calls} failed"))
        } else {
            failed.then(|| "Failed".to_string())
        };
        let facts = [failure, activity].into_iter().flatten().collect::<Vec<_>>().join(" · ");
        Self {
            row: Some(row),
            own: Vec::new(),
            children,
            detail: None,
            compact: true,
            prompt: false,
            turn_start: false,
            what: What::Group(Rc::new(Heading { label, subject, facts, severity, tint_failure, running })),
            required,
            has_open_detail,
            barrier: false,
            thinking: false,
            calls,
            failed,
            severity,
            tint_failure,
            call_failures,
            running,
            live,
            sources: 0..0,
            below: 0..0,
            holds_reader: false,
        }
    }
}

/// Launches keep status badges; the cards follow the transcript in job-list order.
fn jobs(
    v: &AgentView,
    st: &TranscriptState,
    tool_rows: &HashMap<String, BlockId>,
    by_call: &HashMap<&str, BlockId>,
) -> (HashMap<BlockId, Vec<LiveJob>>, Vec<LiveJob>) {
    let mut at = HashMap::<_, Vec<_>>::new();
    let mut cards = Vec::new();
    let now = SystemTime::now();
    for j in v.jobs.iter().filter(|j| j.state.is_active()) {
        let job = LiveJob {
            name: j.name.clone(),
            state: j.state.clone(),
            kind: j.kind,
            seconds: run_time(job_secs(j, now)),
            // Usage and activity affect the card's height, independently of its running clock.
            snapshot: Rc::new(v.job_row(j, j.started)),
            expanded: super::job_expanded(st, &j.name),
            indented: false,
            layout: super::JobLayout::Natural,
            output_rows: v.job_out.get(&j.name).map_or(0, |text| text.lines().count()),
        };
        let anchor = tool_rows.get(&j.name).or_else(|| j.call.as_deref().and_then(|id| by_call.get(id)));
        if let Some(id) = anchor {
            at.entry(*id).or_default().push(job.clone());
        }
        cards.push(job);
    }
    (at, cards)
}

fn outline(v: &AgentView, st: &TranscriptState) -> Vec<Node> {
    let mut by_call = HashMap::new();
    let mut launches = HashMap::new();
    let mut names_by_call = HashMap::<&str, HashSet<&str>>::new();
    let mut failed_calls = HashSet::new();
    for job in &v.jobs {
        if let Some(call) = job.call.as_deref() {
            names_by_call.entry(call).or_default().insert(job.name.as_str());
            if job.state == SubagentState::Failed {
                failed_calls.insert(call);
            }
        }
    }
    for e in v.entries() {
        if let Some(Key::Call(c)) = &e.key {
            by_call.insert(c.as_str(), e.id);
        }
        if let Block::Job(JobBlock::Row { name, state, call: Some(call), .. }) = &e.block {
            names_by_call.entry(call).or_default().insert(name);
            if *state == SubagentState::Failed {
                failed_calls.insert(call);
            }
        }
        // AgentView replaces a bash launch with its result in place.
        if let Block::Result { blocks, .. } = &e.block {
            for b in blocks {
                if let ToolBlock::BashBackground { id } = b {
                    launches.insert(id.clone(), e.id);
                }
            }
        }
    }
    let (mut attached, cards) = jobs(v, st, &launches, &by_call);
    let active = cards.iter().map(|job| (job.name.clone(), job.clone())).collect();
    let make_entry = |e: &Entry, live: Vec<LiveJob>| {
        let call = match &e.key {
            Some(Key::Call(call)) => Some(call.as_str()),
            _ => None,
        };
        let linked = call
            .and_then(|call| names_by_call.get(call))
            .filter(|jobs| jobs.len() == 1)
            .and_then(|jobs| jobs.iter().next().copied());
        Node::entry(v, st, e, live, linked, call.is_some_and(|call| failed_calls.contains(call)))
    };
    let mut nodes = Vec::new();
    let mut entries = v.entries().iter().peekable();
    while let Some(e) = entries.next() {
        match &e.block {
            Block::Todo { .. } | Block::Terminal { .. } => {}
            Block::Thinking { secs: None, .. } => {
                let chunks = std::iter::once(e).chain(std::iter::from_fn(|| {
                    entries.next_if(|next| matches!(next.block, Block::Thinking { secs: None, .. }))
                }));
                let rows: Vec<_> = chunks.map(|e| (e.id, e.generation)).collect();
                let shown = v.thinking_default();
                let own = rows.iter().map(|(id, _)| *id).collect();
                let mut node = Node::new(What::Thoughts { rows, shown });
                node.own = own;
                node.row = Some(RowId::block(e.id));
                node.detail = (!shown).then_some(e.fold.expanded());
                node.has_open_detail = !shown && e.fold.expanded();
                node.thinking = !shown;
                node.compact = !shown && !e.fold.expanded();
                nodes.push(node);
            }
            _ => {
                let live = attached.remove(&e.id).into_iter().flatten().collect();
                nodes.push(make_entry(e, live));
            }
        }
    }
    if v.stream.thinking_active() {
        let shown = v.thinking_default();
        let secs = v.stream.thinking_secs().unwrap_or(0);
        let mut node = Node::new(What::Thinking(v.stream.thinking_gen(), shown, secs));
        node.running = true;
        // Folds where the committed marker will, so the transcript does not regroup when thinking ends.
        node.thinking = !shown;
        node.compact = !shown;
        nodes.push(node);
    }
    if v.stream.live_open() {
        let mut node = Node::new(What::Prose(v.stream.live_gen()));
        node.running = true;
        nodes.push(node);
    }
    let mut roots = work_runs(nodes, &active);
    match st.job_layout {
        super::JobLayout::Count => {}
        super::JobLayout::Chips if !cards.is_empty() => roots.push(Node::new(What::Chips(cards))),
        layout => {
            let inputs: Vec<mu_front::live_jobs::LiveJobInput> = cards
                .iter()
                .map(|j| mu_front::live_jobs::LiveJobInput {
                    name: j.name.clone(),
                    kind: j.kind,
                    running: j.state == SubagentState::Running,
                })
                .collect();
            for row in mu_front::live_jobs::plan(&inputs, st.depth, &st.job_folds) {
                match row {
                    mu_front::live_jobs::LiveJobRow::Group { key, kind, title, running, queued, open } => {
                        let mut node =
                            Node::new(What::JobGroup(LiveJobGroup { key, kind, title, running, queued, open }));
                        node.compact = true;
                        roots.push(node);
                    }
                    mu_front::live_jobs::LiveJobRow::Job { index, group_key, open, .. } => {
                        let mut job = cards[index].clone();
                        job.layout = layout;
                        job.expanded = open;
                        job.indented = group_key.is_some();
                        let mut node = Node::new(What::Job(job));
                        node.compact = !open || layout == super::JobLayout::Line;
                        roots.push(node);
                    }
                }
            }
        }
    }
    roots
}

pub(super) fn single_line(text: &str) -> String {
    text.trim()
        .split(['\n', '\r', '\u{2028}', '\u{2029}'])
        .next()
        .unwrap_or("")
        .chars()
        .filter(
            |&c| !matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'),
        )
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn work_runs(nodes: Vec<Node>, active: &HashMap<String, LiveJob>) -> Vec<Node> {
    let mut out = Vec::new();
    let mut entries = nodes.into_iter().peekable();
    while let Some(first) = entries.next() {
        if !first.work() && !first.thinking {
            out.push(first);
            continue;
        }
        let mut run = vec![first];
        while let Some(node) = entries.next_if(|n| n.work() || n.thinking) {
            run.push(node);
        }
        if !run.iter().any(Node::work) {
            out.extend(run);
            continue;
        }
        let mut children = specialize(run, active);
        if children.len() == 1 {
            out.extend(children.pop());
        } else {
            let anchor = children[0].row.expect("retained work has a row").anchor;
            let calls = children.iter().map(|n| n.calls).sum();
            let title = if calls == 0 {
                count(children.len(), "job record", "job records")
            } else {
                count(calls, "tool call", "tool calls")
            };
            out.push(Node::group(RowId { anchor, kind: RowKind::Work }, title, String::new(), children));
        }
    }
    out
}

fn specialize(run: Vec<Node>, active: &HashMap<String, LiveJob>) -> Vec<Node> {
    let mut out = Vec::new();
    let mut entries = run.into_iter().peekable();
    while let Some(first) = entries.next() {
        // Live thinking has no row and is never the first of a group.
        let anchor = first.row.map(|row| row.anchor);
        let anchor = || anchor.expect("retained work has a row");
        if first.explore() && entries.peek().is_some_and(Node::explore) {
            let anchor = anchor();
            let mut rows = vec![first];
            while let Some(node) = entries.next_if(Node::explore) {
                rows.push(node);
            }
            let label = explore_label(&rows);
            out.push(Node::group(RowId { anchor, kind: RowKind::Explore }, label, String::new(), rows));
        } else if let Some(job) = first.job().map(str::to_string).filter(|name| !name.is_empty()) {
            let mut rows = vec![first];
            while let Some(node) = entries.next_if(|node| node.job() == Some(job.as_str())) {
                rows.push(node);
            }
            if rows.len() == 1 {
                out.extend(rows);
            } else {
                let anchor = anchor();
                let current = active.get(&job).cloned();
                let label = if rows.iter().filter_map(Node::p).any(|p| p.activity == Activity::Delegate)
                    || current.as_ref().is_some_and(|j| j.kind == JobKind::Subagent)
                {
                    "Subagent"
                } else {
                    "Job"
                };
                let mut node =
                    Node::group(RowId { anchor, kind: RowKind::Agent }, label.to_string(), single_line(&job), rows);
                if let Some(current) = current
                    && node.live.is_empty()
                {
                    // This is a current-state badge, not another job card or a rewrite of any poll row.
                    if let What::Group(h) = &mut node.what {
                        let h = Rc::make_mut(h);
                        h.running = true;
                        let state = format!("{} · {}", current.status(), current.seconds);
                        h.facts = if h.severity != Severity::Ok { format!("Failed · {state}") } else { state };
                    }
                    node.running = true;
                    node.live.push(current);
                }
                out.push(node);
            }
        } else {
            out.push(first);
        }
    }
    out
}

/// Summarises the currently running leaf call(s) inside a collapsed group (e.g. `Run cargo test`).
fn current_running(nodes: &[Node]) -> Option<String> {
    fn collect(nodes: &[Node], out: &mut Vec<String>) {
        for n in nodes {
            if !n.running {
                continue;
            }
            match &n.what {
                What::Tool(_, _, p) => {
                    let item = [p.label.as_str(), p.subject.as_str()]
                        .into_iter()
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join(" ");
                    if !item.is_empty() {
                        out.push(item);
                    }
                }
                What::Thinking(_, _, secs) => out.push(thinking_label(*secs)),
                What::Group(_) => collect(&n.children, out),
                _ => {}
            }
        }
    }
    let mut active = Vec::new();
    collect(nodes, &mut active);
    let last = active.pop()?;
    if active.is_empty() { Some(last) } else { Some(format!("{last} (+{})", active.len())) }
}

fn thinking_label(secs: u64) -> String {
    format!("Thinking… {}", duration(Duration::from_secs(secs)))
}

fn explore_label(rows: &[Node]) -> String {
    let mut reads = 0;
    let mut searches = 0;
    let mut paths = HashSet::new();
    let mut all_paths = true;
    for p in rows.iter().filter_map(Node::p) {
        match p.activity {
            Activity::Read => {
                reads += 1;
                all_paths &= !p.subject.is_empty();
                paths.insert(p.subject.as_str());
            }
            Activity::Search => searches += 1,
            _ => {}
        }
    }
    let read = if all_paths {
        format!("Read {}", count(paths.len(), "file", "files"))
    } else {
        format!("Ran {}", count(reads, "read", "reads"))
    };
    let search = count(searches, "search", "searches");
    match (reads, searches) {
        (0, _) => format!("Ran {search}"),
        (_, 0) => read,
        (_, _) => format!("{read} and ran {search}"),
    }
}

/// Preorder, so every node's subtree is one contiguous run of each list.
#[derive(Default)]
struct Subtrees {
    selected: HashSet<BlockId>,
    sources: Vec<BlockId>,
    rows: Vec<RowId>,
}

fn gather(node: &mut Node, st: &TranscriptState, all: &mut Subtrees) {
    let sources = all.sources.len();
    let below = all.rows.len();
    all.sources.extend(&node.own);
    node.holds_reader = node.own.iter().any(|id| all.selected.contains(id));
    for child in &mut node.children {
        all.rows.extend(child.row);
        gather(child, st, all);
        node.holds_reader |=
            child.holds_reader || child.row.is_some_and(|row| st.cursor == Some(row) || st.scroll_anchor == Some(row));
    }
    node.sources = sources..all.sources.len();
    node.below = below..all.rows.len();
}

fn flatten(
    node: Node,
    st: &TranscriptState,
    subtrees: &Subtrees,
    ancestors: &mut Vec<RowId>,
    all: bool,
    out: &mut Vec<UnitKey>,
    prev: &mut Option<bool>,
) {
    let group = matches!(node.what, What::Group(_));
    let expanded = if group && !node.children.is_empty() {
        let keep = node.has_open_detail || node.holds_reader;
        let explicit = node.row.and_then(|row| st.folds.get(&row)).copied();
        let default_open = st.depth != FoldDepth::Compact || keep;
        Some(node.required || explicit.unwrap_or(default_open))
    } else {
        node.detail
    };
    let top = match *prev {
        None => 0.0,
        Some(_) if node.prompt => metrics::TURN_GAP,
        Some(_)
            if matches!(
                node.what,
                What::Chips(_)
                    | What::JobGroup(_)
                    | What::Job(LiveJob { layout: super::JobLayout::Preview(_) | super::JobLayout::Line, .. })
            ) =>
        {
            metrics::STACK
        }
        Some(true) if node.compact => metrics::GRID,
        Some(_) => metrics::PARA_GAP,
    };
    *prev = Some(node.compact);
    let summary = match &node.what {
        What::Group(h) => Some(Rc::<str>::from(h.summary())),
        _ => None,
    };
    let row = node.row;
    out.push(UnitKey {
        refs: st.refs_epoch,
        presented_revision: node.row.map_or(0, |row| st.presented.revision(row.anchor)),
        what: node.what,
        top,
        row,
        prompt: node.prompt,
        turn_start: node.turn_start,
        own: node.own.into(),
        sources: Rc::from(&subtrees.sources[node.sources]),
        ancestors: ancestors.as_slice().into(),
        expanded,
        required: node.required,
        summary,
        hidden: if expanded == Some(false) { Rc::from(&subtrees.rows[node.below]) } else { Rc::from([]) },
        live: node.live.into(),
    });
    if all || expanded == Some(true) {
        ancestors.extend(row);
        for child in node.children {
            flatten(child, st, subtrees, ancestors, all, out, prev);
        }
        if row.is_some() {
            ancestors.pop();
        }
    }
}

fn units(mut roots: Vec<Node>, st: &TranscriptState, all: bool) -> Vec<UnitKey> {
    let mut subtrees = Subtrees { selected: st.selected.iter().map(|row| row.anchor).collect(), ..Default::default() };
    for n in &mut roots {
        gather(n, st, &mut subtrees);
    }
    let mut out = Vec::new();
    let mut ancestors = Vec::new();
    let mut prev = None;
    for n in roots {
        flatten(n, st, &subtrees, &mut ancestors, all, &mut out, &mut prev);
    }
    out
}

pub(super) fn project(v: &AgentView, st: &TranscriptState, all: bool) -> Vec<UnitKey> {
    units(outline(v, st), st, all)
}

#[cfg(test)]
mod tests {
    use super::super::{all_keys, keys, set_open, unit_index};
    use super::*;
    use mu_base::events::{AgentEvent, SubagentStatus};
    use mu_base::tool::{BashMeta, ToolMeta, ToolOutput};
    use serde_json::{Value, json};

    fn start(v: &mut AgentView, id: &str, name: &str, args: Value) -> BlockId {
        v.on_event(AgentEvent::ToolStart { id: id.into(), name: name.into(), args, builtin: true });
        v.entries().last().unwrap().id
    }

    fn end(v: &mut AgentView, id: &str, name: &str, output: ToolOutput) {
        v.on_event(AgentEvent::ToolEnd { id: id.into(), name: name.into(), output });
    }

    fn call(v: &mut AgentView, id: &str, name: &str, args: Value, output: ToolOutput) -> BlockId {
        let block = start(v, id, name, args);
        end(v, id, name, output);
        block
    }

    #[test]
    fn exploration_counts_distinct_files_and_stops_at_prose() {
        let mut v = AgentView::new(false, false);
        let a = call(&mut v, "a", "read", json!({"path":"x"}), ToolOutput::ok("x\nfirst"));
        let b = call(&mut v, "b", "read", json!({"path":"x"}), ToolOutput::ok("x\nsecond"));
        let c = call(&mut v, "c", "grep", json!({"pattern":"p"}), ToolOutput::ok("x: p"));
        let reply = v.push_block(Block::prose("Explanation", true));
        let after = call(&mut v, "d", "read", json!({"path":"y"}), ToolOutput::ok("y\ntext"));
        let st = TranscriptState::default();
        let visible = keys(&v, &st);
        assert_eq!(
            visible.iter().filter_map(UnitKey::row).map(|row| row.kind).collect::<Vec<_>>(),
            [RowKind::Explore, RowKind::Block, RowKind::Block]
        );
        assert_eq!(visible[0].summary(), Some("Read 1 file and ran 1 search"));
        assert_eq!(visible[0].sources(), [a, b, c]);
        assert_eq!(visible[1].row(), Some(RowId::block(reply)));
        assert_eq!(visible[2].row(), Some(RowId::block(after)));
        assert_eq!(all_keys(&v, &st)[1].parent(), visible[0].row());
    }

    #[test]
    fn chart_and_presentation_stand_outside_work_at_every_folding_depth() {
        use mu_base::present::{Item, ItemKind, Presented};
        let mut v = AgentView::new(false, false);
        let mut read = |name| call(&mut v, name, "read", json!({"path":name}), ToolOutput::ok("x\ntext"));
        let a = read("a");
        let b = read("b");
        let chart = call(&mut v, "chart", "chart", json!({"kind":"spark","values":[3,1,2]}), ToolOutput::ok("ok"));
        let mut result = ToolOutput::ok("Shown: Findings");
        result.details = Some(
            Presented {
                items: vec![Item {
                    kind: ItemKind::Report,
                    title: "Findings".into(),
                    caption: "Results".into(),
                    path: "out.md".into(),
                    blob: "a".repeat(64),
                    bytes: 42,
                    mime: "text/markdown".into(),
                    width: 0,
                    height: 0,
                    thumb: None,
                    images: Vec::new(),
                }],
                notes: Vec::new(),
            }
            .details(),
        );
        let presentation = call(&mut v, "present", "present", json!({}), result);
        let failed =
            call(&mut v, "failed", "chart", json!({"kind":"spark","values":[3,1,2]}), ToolOutput::err("failed"));
        assert!(v.entry(failed).unwrap().block.inline_tool().is_none());
        let mut st = TranscriptState::default();
        for depth in [FoldDepth::Compact, FoldDepth::Outline, FoldDepth::Expanded] {
            st.depth = depth;
            let visible = keys(&v, &st);
            for id in [chart, presentation] {
                let rows: Vec<_> = visible.iter().filter(|row| row.sources().contains(&id)).collect();
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0].row(), Some(RowId::block(id)));
                assert_eq!(rows[0].parent(), None);
            }
            let work = visible.iter().find(|row| row.row().is_some_and(|row| row.kind == RowKind::Explore)).unwrap();
            assert_eq!(work.sources(), [a, b]);
        }
        set_open(&mut v, &mut st, RowId::block(presentation), true);
        let visible = keys(&v, &st);
        assert_eq!(visible[unit_index(&visible, presentation).unwrap()].expanded(), Some(true));
    }

    #[test]
    fn closing_work_keeps_its_marks_without_hiding_conversation() {
        let mut v = AgentView::new(false, false);
        v.on_event(AgentEvent::user_prompt("Check the files\nWith tests"));
        let prompt = RowId::block(v.entries()[0].id);
        let good = call(&mut v, "a", "read", json!({"path":"a"}), ToolOutput::ok("a\ntext"));
        let bad = call(&mut v, "b", "read", json!({"path":"b"}), ToolOutput::err("no such file"));
        let reply = RowId::block(v.push_block(Block::prose("One file is missing.", true)));
        let row = RowId::block(bad);
        let mut st = TranscriptState { cursor: Some(row), marked: Rc::new(HashSet::from([row])), ..Default::default() };
        let work = RowId { anchor: good, kind: RowKind::Explore };
        assert_eq!(keys(&v, &st)[3].row(), Some(row));
        set_open(&mut v, &mut st, work, false);
        let visible = keys(&v, &st);
        assert_eq!(visible.iter().filter_map(UnitKey::row).collect::<Vec<_>>(), [prompt, work, reply]);
        for key in [&visible[0], &visible[2]] {
            assert_eq!(key.expanded(), None);
            assert_eq!(key.parent(), None);
        }
        assert_eq!(visible[1].sources(), [good, bad]);
        assert_eq!(visible[1].summary(), Some("Read 2 files · 1 of 2 failed"));
        assert_eq!(st.cursor, Some(work));
        assert!(st.marked.contains(&row));
        assert!(visible[1].hidden.contains(&row));
        assert_eq!(unit_index(&visible, bad), Some(1));

        set_open(&mut v, &mut st, row, true);
        let visible = keys(&v, &st);
        assert_eq!(visible[3].row(), Some(row));
        assert_eq!(visible[3].expanded(), Some(true));
    }

    #[test]
    fn parallel_read_and_command_keep_separate_rows_and_output() {
        let mut v = AgentView::new(false, false);
        let read = start(&mut v, "read", "read", json!({"path":"a"}));
        let bash = start(&mut v, "bash", "bash", json!({"command":"echo ready"}));
        v.on_event(AgentEvent::ToolOutput { id: "bash".into(), chunk: "ready\n".into() });
        let st = TranscriptState::default();
        assert_eq!(keys(&v, &st)[0].expanded(), Some(false));
        let leaves = |v: &AgentView| {
            all_keys(v, &st)
                .into_iter()
                .filter_map(|k| k.row().filter(|r| r.kind == RowKind::Block))
                .collect::<Vec<_>>()
        };
        let rows = [RowId::block(read), RowId::block(bash)];
        assert_eq!(leaves(&v), rows);
        assert!(matches!(&v.entry(bash).unwrap().block, Block::Call(c) if c.live.tail(1) == ["ready"]));

        // The batch publishes results in call order even if the command has already printed output.
        end(&mut v, "read", "read", ToolOutput::ok("a\ntext"));
        assert_eq!(leaves(&v), rows);
        end(&mut v, "bash", "bash", ToolOutput::ok("ready"));
        let all: Vec<_> = all_keys(&v, &st).into_iter().filter_map(|k| k.row()).collect();
        assert_eq!(&all[1..], rows.as_slice());
        assert_eq!(keys(&v, &st)[0].sources(), [read, bash]);
    }

    #[test]
    fn streaming_output_respects_manual_disclosure() {
        let mut v = AgentView::new(false, false);
        let mut st = TranscriptState::default();
        let row = RowId::block(start(&mut v, "a", "bash", json!({"command":"echo ready"})));
        assert_eq!(keys(&v, &st)[0].expanded(), Some(false));
        v.on_event(AgentEvent::ToolOutput { id: "a".into(), chunk: "ready\n".into() });
        assert_eq!(keys(&v, &st)[0].expanded(), Some(false));
        set_open(&mut v, &mut st, row, true);
        end(&mut v, "a", "bash", ToolOutput::ok("ready"));
        assert_eq!(keys(&v, &st)[0].expanded(), Some(true));
    }

    #[test]
    fn completing_work_does_not_close_the_readers_path() {
        let mut v = AgentView::new(false, false);
        let a = start(&mut v, "a", "read", json!({"path":"a"}));
        let b = start(&mut v, "b", "read", json!({"path":"b"}));
        let mut st = TranscriptState::default();
        let child = RowId::block(b);
        let group = keys(&v, &st)[0].row().unwrap();
        assert_eq!(keys(&v, &st)[0].expanded(), Some(false));
        st.scroll_anchor = Some(child);
        end(&mut v, "a", "read", ToolOutput::ok("a\ntext"));
        end(&mut v, "b", "read", ToolOutput::ok("b\ntext"));
        let visible = keys(&v, &st);
        assert_eq!(visible[0].row(), Some(group));
        assert_eq!(visible[0].sources(), [a, b]);
        assert_eq!(visible.last().unwrap().row(), Some(child));
        st.scroll_anchor = None;
        assert_eq!(keys(&v, &st)[0].expanded(), Some(false));
        set_open(&mut v, &mut st, group, true);
        assert_eq!(keys(&v, &st)[0].expanded(), Some(true));
    }

    #[test]
    fn timeout_text_does_not_replace_current_job_state_or_duplicate_the_job_card() {
        let mut v = AgentView::new(false, false);
        let launch =
            call(&mut v, "launch", "task", json!({"tasks":[{"name":"Drive","task":"Check"}]}), ToolOutput::ok(""));
        let wait = call(&mut v, "wait", "wait", json!({"ids":["Drive"]}), ToolOutput::ok("Timed out waiting"));
        let status = call(&mut v, "poll", "job_status", json!({"id":"Drive"}), ToolOutput::ok("Running"));
        v.on_event(AgentEvent::Jobs(vec![SubagentStatus {
            name: "Drive".into(),
            agent: "task".into(),
            tools: 1,
            last: String::new(),
            state: SubagentState::Running,
            kind: JobKind::Subagent,
            cwd: "/".into(),
            task: "Check".into(),
            started: SystemTime::now(),
            ended: None,
            delivered: false,
            note: None,
            session: None,
            model: None,
            ports: Vec::new(),
            call: Some("launch".into()),
            result_line: None,
        }]));
        v.subagent_usage("Drive", Some(0.25), Some(100), Some(90));
        let visible = keys(&v, &TranscriptState::default());
        assert_eq!(visible[0].row(), Some(RowId { anchor: launch, kind: RowKind::Agent }));
        assert_eq!(visible[0].summary().unwrap(), "Subagent Drive");
        assert_eq!(visible.len(), 2);
        assert!(matches!(visible[1].what, What::Job(_)));
        let mut st = TranscriptState::default();
        set_open(&mut v, &mut st, visible[0].row().unwrap(), true);
        let visible = keys(&v, &st);
        assert!(matches!(
            visible[1].live[0].snapshot.as_ref(),
            JobBlock::Row { tokens: Some(100), context: Some(90), .. }
        ));
        assert_eq!(visible[0].sources(), [launch, wait, status]);
        assert_eq!(visible.iter().skip(1).map(|k| k.live.len()).sum::<usize>(), 1);
        assert!(matches!(&visible[2].what, What::Tool(_, _, p) if !p.failed && p.activity == Activity::Wait));

        let mut st = TranscriptState::default();
        set_open(&mut v, &mut st, visible[0].row().unwrap(), false);
        call(&mut v, "build", "bash", json!({"command":"make", "async":true}), ToolOutput::ok(""));
        let mut build = v.jobs[0].clone();
        build.name = "Build".into();
        build.kind = JobKind::Bash;
        build.call = Some("build".into());
        v.on_event(AgentEvent::Jobs(vec![v.jobs[0].clone(), build.clone()]));
        let reply = v.push_block(Block::prose("Checking both results", true));
        let visible = keys(&v, &st);
        let tail = &visible[unit_index(&visible, reply).unwrap() + 1..];
        assert_eq!(tail.len(), 2);
        assert!(matches!(&tail[0].what, What::Job(j) if j.name == "Build"));
        assert!(matches!(&tail[1].what, What::Job(j) if j.name == "Drive"));
        build.state = SubagentState::Done;
        v.on_event(AgentEvent::Jobs(vec![v.jobs[0].clone(), build]));
        let visible = keys(&v, &st);
        assert!(matches!(&visible.last().unwrap().what, What::Job(j) if j.name == "Drive"));
        assert_eq!(visible.iter().filter(|k| matches!(k.what, What::Job(_))).count(), 1);

        let mut medical = v.jobs[0].clone();
        medical.name = "Medical".into();
        medical.state = SubagentState::Queued;
        v.on_event(AgentEvent::Jobs(vec![v.jobs[0].clone(), medical]));
        let collapsed = keys(&v, &st);
        let group = collapsed.last().unwrap();
        assert!(matches!(&group.what, What::JobGroup(g) if g.title == "Subagents · 1 running · 1 queued" && !g.open));
        st.job_folds.insert(mu_front::live_jobs::SUBAGENTS_KEY.into(), true);
        let opened = keys(&v, &st);
        let tail = &opened[opened.len() - 3..];
        assert!(matches!(&tail[0].what, What::JobGroup(g) if g.open));
        assert!(matches!(&tail[1].what, What::Job(j) if j.name == "Drive" && j.indented && !j.expanded));
        assert!(matches!(&tail[2].what, What::Job(j) if j.name == "Medical" && j.indented && !j.expanded));
    }

    #[test]
    fn thinking_folds_into_adjacent_work_when_hidden_and_stays_standalone_otherwise() {
        let mut v = AgentView::new(false, false);
        v.push_block(Block::Thinking { md: mu_front::text::markdown::Markdown::new("plan"), secs: Some(0) });
        call(&mut v, "r1", "read", json!({"path":"a.rs"}), ToolOutput::ok("a"));
        v.push_block(Block::Thinking { md: mu_front::text::markdown::Markdown::new("next"), secs: Some(0) });
        call(&mut v, "b1", "bash", json!({"command":"echo ok"}), ToolOutput::ok("ok"));
        v.push_block(Block::Thinking { md: mu_front::text::markdown::Markdown::new("done"), secs: Some(0) });
        let reply = v.push_block(Block::prose("All set.", true));

        let visible = keys(&v, &TranscriptState::default());
        assert_eq!(visible.len(), 2, "all thinking + tool calls fold into one Work group before the reply");
        assert_eq!(visible[0].row().map(|r| r.kind), Some(RowKind::Work));
        assert_eq!(visible[0].summary(), Some("2 tool calls"));
        assert_eq!(visible[1].row(), Some(RowId::block(reply)));

        // Standalone thinking with no tool calls stays its own row.
        let mut solo = AgentView::new(false, false);
        let t = solo.push_block(Block::Thinking { md: mu_front::text::markdown::Markdown::new("only"), secs: Some(1) });
        let r = solo.push_block(Block::prose("Answer.", true));
        let visible = keys(&solo, &TranscriptState::default());
        assert_eq!(visible.len(), 2);
        assert_eq!(visible[0].row(), Some(RowId::block(t)));
        assert_eq!(visible[1].row(), Some(RowId::block(r)));

        // When Show Thinking is on, thinking stays outside Work groups.
        let mut shown = AgentView::new(true, false);
        let t1 =
            shown.push_block(Block::Thinking { md: mu_front::text::markdown::Markdown::new("plan"), secs: Some(0) });
        call(&mut shown, "r1", "read", json!({"path":"a.rs"}), ToolOutput::ok("a"));
        call(&mut shown, "b1", "bash", json!({"command":"echo ok"}), ToolOutput::ok("ok"));
        let visible = keys(&shown, &TranscriptState::default());
        assert_eq!(visible[0].row(), Some(RowId::block(t1)));
        assert_eq!(visible[1].row().map(|r| r.kind), Some(RowKind::Work));
    }

    #[test]
    fn live_thinking_after_work_shows_on_the_group_and_keeps_its_row_when_it_ends() {
        for calls in [1, 2] {
            let mut v = AgentView::new(false, false);
            call(&mut v, "r1", "read", json!({"path":"a.rs"}), ToolOutput::ok("a"));
            if calls == 2 {
                call(&mut v, "b1", "bash", json!({"command":"echo ok"}), ToolOutput::ok("ok"));
            }
            v.on_event(AgentEvent::Thinking("next".into()));
            let live = keys(&v, &TranscriptState::default());
            assert_eq!(live.len(), 1, "live thinking folds into the work before it");
            assert_eq!(live[0].row().map(|r| r.kind), Some(RowKind::Work));
            assert!(live[0].summary().is_some_and(|s| s.ends_with("· Thinking… 0s")), "{:?}", live[0].summary());

            call(&mut v, "r2", "read", json!({"path":"b.rs"}), ToolOutput::ok("b"));
            let after = keys(&v, &TranscriptState::default());
            assert_eq!(after.len(), 1);
            assert_eq!(after[0].row(), live[0].row(), "the group keeps its row once thinking ends");
        }

        // A running job in the group does not hide the thinking: its own card shows the job.
        let mut v = AgentView::new(false, false);
        call(&mut v, "launch", "task", json!({"tasks":[{"name":"Drive","task":"Check"}]}), ToolOutput::ok(""));
        call(&mut v, "poll", "job_status", json!({"id":"Drive"}), ToolOutput::ok("Running"));
        v.on_event(AgentEvent::Jobs(vec![SubagentStatus {
            name: "Drive".into(),
            agent: "task".into(),
            tools: 1,
            last: String::new(),
            state: SubagentState::Running,
            kind: JobKind::Subagent,
            cwd: "/".into(),
            task: "Check".into(),
            started: SystemTime::now(),
            ended: None,
            delivered: false,
            note: None,
            session: None,
            model: None,
            ports: Vec::new(),
            call: Some("launch".into()),
            result_line: None,
        }]));
        v.on_event(AgentEvent::Thinking("next".into()));
        let live = keys(&v, &TranscriptState::default());
        assert!(live[0].summary().is_some_and(|s| s.ends_with("· Thinking… 0s")), "{:?}", live[0].summary());

        // Shown thinking stays its own row while it streams.
        let mut shown = AgentView::new(true, false);
        call(&mut shown, "r1", "read", json!({"path":"a.rs"}), ToolOutput::ok("a"));
        shown.on_event(AgentEvent::Thinking("next".into()));
        assert_eq!(keys(&shown, &TranscriptState::default()).len(), 2);
    }

    #[test]
    fn tool_failures_keep_their_status_without_tinting_the_call_or_group() {
        for (partial, summary) in [(true, "2 of 3 failed"), (false, "2 of 2 failed")] {
            let mut v = AgentView::new(false, false);
            let read = call(&mut v, "read", "read", json!({"path":"missing.rs"}), ToolOutput::err("not found"));
            let mut fail = ToolOutput::err("check failed");
            fail.meta = Some(ToolMeta::Bash(BashMeta {
                exit_code: Some(1),
                output_end: fail.text.len(),
                ..Default::default()
            }));
            let bash = call(&mut v, "bash", "bash", json!({"command":"git diff --check"}), fail);
            if partial {
                call(&mut v, "success", "bash", json!({"command":"true"}), ToolOutput::ok(""));
            }

            let mut st = TranscriptState::default();
            let folded = keys(&v, &st);
            assert_eq!(folded.len(), 1);
            assert_eq!(folded[0].expanded(), Some(false));
            assert!(
                matches!(&folded[0].what, What::Group(h) if h.color_severity() == Severity::Ok && h.facts == summary)
            );
            set_open(&mut v, &mut st, folded[0].row().unwrap(), true);

            for details_open in [false, true] {
                if details_open {
                    for id in [read, bash] {
                        set_open(&mut v, &mut st, RowId::block(id), true);
                    }
                }
                let visible = keys(&v, &st);
                assert!(
                    matches!(&visible[0].what, What::Group(h) if h.color_severity() == Severity::Ok && h.facts == summary)
                );
                for (id, status) in [(read, "not found"), (bash, "Exit 1")] {
                    let key = &visible[unit_index(&visible, id).unwrap()];
                    assert_eq!(key.expanded(), Some(details_open));
                    assert!(matches!(&key.what, What::Tool(_, _, p) if p.failed && p.facts.contains(status)));
                    assert!(!tints_failure(&v.entry(id).unwrap().block));
                }
            }
        }
    }

    #[test]
    fn collapsed_running_work_group_shows_failure_count_and_currently_running_call() {
        let mut v = AgentView::new(false, false);
        call(&mut v, "r1", "read", json!({"path":"a.rs"}), ToolOutput::err("not found"));
        start(&mut v, "b1", "bash", json!({"command":"cargo test -p mu-gui"}));

        let visible = keys(&v, &TranscriptState::default());
        assert_eq!(visible.len(), 1);
        match &visible[0].what {
            What::Group(h) => {
                assert!(h.running);
                assert_eq!(h.color_severity(), Severity::Ok);
                assert_eq!(h.label, "2 tool calls");
                assert_eq!(h.facts, "1 of 2 failed · Run cargo test -p mu-gui");
            }
            other => panic!("expected running Work group, got {other:?}"),
        }
    }

    #[test]
    fn nested_groups_carry_their_whole_subtree_and_open_around_the_reader() {
        let mut v = AgentView::new(false, false);
        let read = |v: &mut AgentView, name| call(v, name, "read", json!({"path":name}), ToolOutput::ok("x\ntext"));
        let a = read(&mut v, "a");
        let b = read(&mut v, "b");
        let c = call(&mut v, "c", "bash", json!({"command":"make"}), ToolOutput::ok("ok"));
        let d = read(&mut v, "d");
        let e = read(&mut v, "e");
        let [ra, rb, rc, rd, re] = [a, b, c, d, e].map(RowId::block);
        let work = RowId { anchor: a, kind: RowKind::Work };
        let first = RowId { anchor: a, kind: RowKind::Explore };
        let second = RowId { anchor: d, kind: RowKind::Explore };

        let mut st = TranscriptState::default();
        let tree = all_keys(&v, &st);
        type ExpectedRow<'a> = (RowId, &'a [BlockId], &'a [RowId], &'a [RowId]);
        let expected: [ExpectedRow<'_>; 8] = [
            (work, &[a, b, c, d, e], &[first, ra, rb, rc, second, rd, re], &[]),
            (first, &[a, b], &[ra, rb], &[work]),
            (ra, &[a], &[], &[work, first]),
            (rb, &[b], &[], &[work, first]),
            (rc, &[c], &[], &[work]),
            (second, &[d, e], &[rd, re], &[work]),
            (rd, &[d], &[], &[work, second]),
            (re, &[e], &[], &[work, second]),
        ];
        assert_eq!(tree.len(), expected.len());
        for (key, (row, sources, hidden, ancestors)) in tree.iter().zip(expected) {
            assert_eq!(key.row(), Some(row));
            assert_eq!(key.sources(), sources);
            assert_eq!(&key.ancestors[..], ancestors);
            if row.kind == RowKind::Block {
                assert_ne!(key.expanded(), Some(true));
            } else {
                assert_eq!(key.expanded(), Some(false));
                assert_eq!(&key.hidden[..], hidden);
            }
        }

        let open = |st: &TranscriptState| {
            all_keys(&v, st).iter().filter(|k| k.expanded() == Some(true)).filter_map(UnitKey::row).collect::<Vec<_>>()
        };
        st.cursor = Some(rb);
        assert_eq!(open(&st), [work, first]);
        st.cursor = Some(first);
        assert_eq!(open(&st), [work]);
        st.cursor = None;
        st.scroll_anchor = Some(re);
        assert_eq!(open(&st), [work, second]);
        st.scroll_anchor = None;
        st.selected = Rc::new(HashSet::from([rd]));
        assert_eq!(open(&st), [work, second]);
    }

    #[test]
    fn a_deep_outline_keeps_every_subtree_in_order() {
        const DEPTH: usize = 200;
        let mut v = AgentView::new(false, false);
        let ids: Vec<_> = (0..=DEPTH).map(|i| v.push_block(Block::prose(i.to_string(), true))).collect();
        let leaf = |id| {
            let mut node = Node::new(What::Prose(v.stream.live_gen()));
            node.row = Some(RowId::block(id));
            node.own.push(id);
            node
        };
        let group = |i: usize| RowId { anchor: ids[i], kind: RowKind::Work };
        let mut root = leaf(ids[DEPTH]);
        for i in (0..DEPTH).rev() {
            root = Node::group(group(i), String::new(), String::new(), vec![leaf(ids[i]), root]);
        }
        let st = TranscriptState { cursor: Some(RowId::block(ids[DEPTH])), ..Default::default() };
        let open = units(vec![root], &st, false);
        assert_eq!(open.len(), 2 * DEPTH + 1);
        for i in 0..DEPTH {
            let key = &open[2 * i];
            assert_eq!(key.row(), Some(group(i)));
            assert_eq!(key.expanded(), Some(true));
            assert_eq!(key.sources(), ids[i..]);
            assert!(key.hidden.is_empty());
            assert_eq!(key.ancestors.len(), i);
            assert_eq!(open[2 * i + 1].sources(), [ids[i]]);
        }
        assert_eq!(open.last().unwrap().row(), Some(RowId::block(ids[DEPTH])));

        let mut root = leaf(ids[DEPTH]);
        for i in (0..DEPTH).rev() {
            root = Node::group(group(i), String::new(), String::new(), vec![leaf(ids[i]), root]);
        }
        let closed = units(vec![root], &TranscriptState::default(), false);
        assert_eq!(closed.len(), 1);
        let mut hidden = Vec::new();
        for (i, &id) in ids.iter().enumerate().take(DEPTH) {
            if i > 0 {
                hidden.push(group(i));
            }
            hidden.push(RowId::block(id));
        }
        hidden.push(RowId::block(ids[DEPTH]));
        assert_eq!(closed[0].expanded(), Some(false));
        assert_eq!(closed[0].sources(), ids);
        assert_eq!(&closed[0].hidden[..], hidden);
    }

    #[test]
    fn empty_unknown_result_has_no_disclosure() {
        let mut v = AgentView::new(false, false);
        let id = call(&mut v, "a", "custom_tool", json!({}), ToolOutput::ok(""));
        let visible = keys(&v, &TranscriptState::default());
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].row(), Some(RowId::block(id)));
        assert_eq!(visible[0].expanded(), None);
        assert_eq!(visible[0].summary(), None);
    }
}
