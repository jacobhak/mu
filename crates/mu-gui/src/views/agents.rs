//! The agent list: the sessions this app can open, local and on other machines, live and ended, as
//! one list of cards, newest activity first; `[gui] agent_group = "project"` puts them under project folders. In a
//! bar it is a list, as a tile a table. The keys are the TUI's `jobs` context, and its text fields (find, message)
//! read `jobs_input`. `on_action` and `on_enter` turn keys into an `Outcome` for the shell, which owns the
//! connections; the list itself holds only the selection and the field.
use super::line::Line;
use super::pr::{self, PrMark};
use super::{
    Icon, PinnedScroll, ViewCtx, button, card, dim, form_row, icon, row, row_fg, scroll_list_pinned, separator,
    shortcut, small, state_icon, tabular, text_field, ui,
};
use crate::theme::{Theme, metrics, ty};
use crate::ux::{self, Refusal, press};
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, App, Div, Entity, Hsla, Modifiers, SharedString, Stateful, Window, div};
use mu_base::config::{AgentGroup, AgentScope, OpenSession};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::Instant;

/// One row: a session the app can open, live (local or on another machine) or ended.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// What the outcomes name the row by: the agent's id, or `host/id` for a row of another machine.
    pub key: String,
    pub title: String,
    pub host: String,
    /// Who is attached (the host of the connection that controls the agent), or `—`.
    pub attached: String,
    /// How long ago the session was last active, as the list prints it (`4m`, `2h`, `1d`).
    pub ran: String,
    /// The agent's spend (`$0.41`), or empty when it is not known.
    pub cost: String,
    pub state: super::AgentState,
    /// The project the row belongs to: its working directory.
    pub project: String,
    /// Unix seconds of the session's last activity; the list is newest first.
    pub started: i64,
    /// Unix seconds when the agent started; keeps the Working section stable as files update.
    pub began: i64,
    /// When a request began to wait on the user.
    pub waiting_since: Option<Instant>,
    /// A session that ended: `key` names its file. Opening it resumes it in a new agent.
    /// Filed: under `Archived`, and out of `Live`.
    pub archived: bool,
    /// No agent runs it.
    pub dormant: bool,
    /// To be archived when its work finishes.
    pub pending: bool,
    /// A live agent that has had no message yet: the list says it is waiting for one, not "New session".
    pub fresh: bool,
    /// The session's pull request, when PR features are on and it has one: a glyph before the title.
    pub pr: Option<PrMark>,
}

/// What a fresh agent's row says in place of its title.
pub const WAITING: &str = "Waiting for the first message";

/// The title a card shows: the placeholder for an agent that has had no message.
fn shown_title(r: &Row) -> &str {
    if r.fresh { WAITING } else { &r.title }
}

/// The list as it is shown: every row, newest activity first, drawn in `shape`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Listing {
    pub rows: Vec<Row>,
    pub shape: Shape,
    /// The row key of the session shown in the active tab's focused tile, if any.
    pub focused: Option<String>,
    /// The remotes with agents on an older build, which the Updates card offers to mend.
    pub updates: Vec<Update>,
    pub software: usize,
    /// Each project's folder name, by project.
    labels: BTreeMap<String, String>,
}

/// How the list draws beyond its rows: the active scope filter, how rows are grouped (by session state, by project
/// folder, or flat), which groups are folded away, which have "Show more" open, and how many rows a cut group lists
/// before that row (0: all of them). A search shows every row it holds, folded or not.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shape {
    pub scope: AgentScope,
    pub group: AgentGroup,
    pub folded: BTreeSet<String>,
    pub more: BTreeSet<String>,
    pub project_rows: usize,
}

/// Which kind of section heading an `Item::Head` draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeadKind {
    Project,
    NeedsYou,
    Working,
    Idle,
    Archived,
}

/// One line of the list, in the order it is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Item<'a> {
    /// A section or project folder heading, which folds; `count` is how many rows it holds.
    Head {
        key: &'a str,
        label: &'a str,
        kind: HeadKind,
        folded: bool,
        count: usize,
    },
    Row(&'a Row),
    /// The row under a group cut at `Shape::project_rows`: `hidden` more to show, or 0 once they are (it then
    /// shows fewer).
    More {
        group: &'a str,
        hidden: usize,
    },
}

/// A click on a heading, a "Show more" row, a scope filter pill, or the grouping toggle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Head {
    Fold(String),
    More(String),
    Scope(AgentScope),
    CycleGroup,
    /// A button of the Updates card: update the remote, or every one the card lists (`None`).
    Update(Option<String>),
    Software,
    DismissSoftware,
}

/// A remote with agents on an older build, as the Updates card lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Update {
    pub remote: String,
    /// What is outdated there: `2 agents on an older build`.
    pub what: String,
    /// Its update runs now.
    pub running: bool,
}

/// Each project's folder name: the last component of its path, with as many parents as it takes to tell projects
/// of the same name apart (`private/mu`, `work/mu`).
fn folder_labels(rows: &[Row]) -> BTreeMap<String, String> {
    let projects: BTreeSet<&str> = rows.iter().map(|r| r.project.as_str()).collect();
    let parts = |p: &str| p.split('/').filter(|s| !s.is_empty()).count();
    let tail = |p: &str, n: usize| {
        let v: Vec<&str> = p.split('/').filter(|s| !s.is_empty()).collect();
        let label = v[v.len().saturating_sub(n)..].join("/");
        if label.is_empty() { p.to_string() } else { label }
    };
    let mut depth: BTreeMap<&str, usize> = projects.iter().map(|p| (*p, 1)).collect();
    loop {
        let mut named: BTreeMap<String, Vec<&str>> = BTreeMap::new();
        for p in &projects {
            named.entry(tail(p, depth[p])).or_default().push(p);
        }
        let mut grew = false;
        for p in named.values().filter(|v| v.len() > 1).flatten() {
            if depth[p] < parts(p) {
                *depth.entry(p).or_default() += 1;
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    projects.iter().map(|p| (p.to_string(), tail(p, depth[p]))).collect()
}

impl Listing {
    /// Orders `rows`: the newest activity first, ties by key so a poll does not shuffle them.
    pub fn of(mut rows: Vec<Row>) -> Listing {
        rows.sort_by(|a, b| b.started.cmp(&a.started).then_with(|| a.key.cmp(&b.key)));
        let labels = folder_labels(&rows);
        Listing { rows, shape: Shape::default(), focused: None, updates: Vec::new(), software: 0, labels }
    }

    /// The position of the focused session's row among the rows drawn for `st`, if it is shown.
    pub fn focused_index(&self, st: &State) -> Option<usize> {
        let key = self.focused.as_deref()?;
        self.shown(query(&st.mode)).iter().position(|r| r.key == key)
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Whether any row has a PR: the cards then keep a slot for its glyph, so the titles line up.
    pub fn has_prs(&self) -> bool {
        self.rows.iter().any(|r| r.pr.is_some())
    }

    /// A project's folder name.
    pub fn label<'a>(&'a self, project: &'a str) -> &'a str {
        self.labels.get(project).map_or(project, String::as_str)
    }

    /// The rows the list draws, in order, of those that `query` holds: what the selection, Enter and the agent number
    /// keys count.
    pub fn shown(&self, query: &str) -> Vec<&Row> {
        self.items(query)
            .into_iter()
            .filter_map(|i| match i {
                Item::Row(r) => Some(r),
                _ => None,
            })
            .collect()
    }

    /// The lines the list draws for `query`.
    pub fn items(&self, query: &str) -> Vec<Item<'_>> {
        let rows = held(&self.rows, query);
        let searching = !query.is_empty();
        match self.shape.group {
            AgentGroup::None => {
                let (archived, active): (Vec<_>, Vec<_>) = rows.into_iter().partition(|r| r.archived);
                active.into_iter().chain(archived).map(Item::Row).collect()
            }
            AgentGroup::State => {
                let mut needs_you = Vec::new();
                let mut working = Vec::new();
                let mut idle = Vec::new();
                let mut archived = Vec::new();
                for r in rows {
                    if r.archived {
                        archived.push(r);
                    } else {
                        match r.state {
                            super::AgentState::NeedsYou => needs_you.push(r),
                            super::AgentState::Running => working.push(r),
                            _ => idle.push(r),
                        }
                    }
                }
                working.sort_by(|a, b| b.began.cmp(&a.began).then_with(|| a.key.cmp(&b.key)));
                let sections = [
                    ("state:needs_you", "Needs you", HeadKind::NeedsYou, needs_you, false),
                    ("state:idle", "Idle", HeadKind::Idle, idle, false),
                    ("state:working", "Working", HeadKind::Working, working, false),
                    // The fold key is the one the section had as `Recent`, so what was folded stays folded.
                    ("state:recent", "Archived", HeadKind::Archived, archived, true),
                ];
                let mut out = Vec::new();
                for (key, label, kind, group_rows, can_cut) in sections {
                    if group_rows.is_empty() {
                        continue;
                    }
                    let total = group_rows.len();
                    let folded = !searching && self.shape.folded.contains(key);
                    out.push(Item::Head { key, label, kind, folded, count: total });
                    if folded {
                        continue;
                    }
                    let cut = if can_cut { self.shape.project_rows } else { 0 };
                    let open = searching || self.shape.more.contains(key);
                    let limit = if cut == 0 || open { total } else { cut.min(total) };
                    out.extend(group_rows[..limit].iter().copied().map(Item::Row));
                    if !searching && cut > 0 && total > cut {
                        out.push(Item::More { group: key, hidden: total - limit });
                    }
                }
                out
            }
            AgentGroup::Project => {
                let (archived, live): (Vec<_>, Vec<_>) = rows.into_iter().partition(|r| r.archived);
                let mut groups: Vec<(&str, Vec<&Row>)> = Vec::new();
                for r in live {
                    match groups.iter_mut().find(|(p, _)| *p == r.project) {
                        Some((_, v)) => v.push(r),
                        None => groups.push((&r.project, vec![r])),
                    }
                }
                let mut out = Vec::new();
                for (project, rows) in groups {
                    let total = rows.len();
                    let folded = !searching && self.shape.folded.contains(project);
                    out.push(Item::Head {
                        key: project,
                        label: self.label(project),
                        kind: HeadKind::Project,
                        folded,
                        count: total,
                    });
                    if folded {
                        continue;
                    }
                    let cut = self.shape.project_rows;
                    let open = searching || self.shape.more.contains(project);
                    let limit = if cut == 0 || open { total } else { cut.min(total) };
                    out.extend(rows[..limit].iter().copied().map(Item::Row));
                    if !searching && cut > 0 && total > cut {
                        out.push(Item::More { group: project, hidden: total - limit });
                    }
                }
                if !archived.is_empty() {
                    let key = "state:recent";
                    let total = archived.len();
                    let folded = !searching && self.shape.folded.contains(key);
                    out.push(Item::Head { key, label: "Archived", kind: HeadKind::Archived, folded, count: total });
                    if !folded {
                        let cut = self.shape.project_rows;
                        let open = searching || self.shape.more.contains(key);
                        let limit = if cut == 0 || open { total } else { cut.min(total) };
                        out.extend(archived[..limit].iter().copied().map(Item::Row));
                        if !searching && cut > 0 && total > cut {
                            out.push(Item::More { group: key, hidden: total - limit });
                        }
                    }
                }
                out
            }
        }
    }
}

/// What the list's scrolling column holds, in order: each item, and under the row a message is for, its field.
enum Child<'a> {
    Item(Item<'a>),
    Under(&'a Row),
}

fn children<'a>(listing: &'a Listing, st: &State) -> Vec<Child<'a>> {
    let mut out = Vec::new();
    for item in listing.items(query(&st.mode)) {
        out.push(Child::Item(item));
        if let Item::Row(r) = item
            && matches!(&st.mode, Mode::Message { key, .. } if *key == r.key)
        {
            out.push(Child::Under(r));
        }
    }
    out
}

/// Each shown row's place among the scrolling column's children (`wide`: after the table's header row), for what
/// the column has scrolled into view.
pub fn row_children(listing: &Listing, st: &State, wide: bool) -> Vec<usize> {
    let skip = usize::from(wide);
    children(listing, st)
        .iter()
        .enumerate()
        .filter(|(_, c)| matches!(c, Child::Item(Item::Row(_))))
        .map(|(i, _)| i + skip)
        .collect()
}

/// The rows of `v` that `query` holds, in their order.
fn held<'a>(v: &'a [Row], query: &str) -> Vec<&'a Row> {
    v.iter().filter(|r| hit(r, query)).collect()
}

/// Whether a row holds the query in its title, host or project, ignoring case; an empty query holds every row.
fn hit(r: &Row, q: &str) -> bool {
    let q = q.to_lowercase();
    q.is_empty() || [&r.title, &r.host, &r.project].iter().any(|f| f.to_lowercase().contains(&q))
}

/// The state a row shows: a request waits on the user (or the agent is locked) → needs you; a turn runs →
/// running; otherwise idle. `exited` is how an agent that has ended ended: finished, or failed.
pub fn state_of(waiting: bool, running: bool, exited: Option<bool>) -> super::AgentState {
    use super::AgentState::*;
    match (exited, waiting, running) {
        (Some(true), _, _) => Finished,
        (Some(false), _, _) => Failed,
        (None, true, _) => NeedsYou,
        (None, false, true) => Running,
        (None, false, false) => Idle,
    }
}

/// The list's own state: the selected row, and the mode its keys are in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    /// The selected row, by its place in `Listing::shown`.
    pub at: usize,
    pub mode: Mode,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Plain,
    /// `/`: the query filters the rows.
    Find(String),
    /// `n`: a message for the row `key`, sent with Enter.
    Message { key: String, text: String },
}

/// What a key asks the shell to do. The list changes nothing on its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The tile closes (`q`, Esc).
    Close,
    /// Enter: the agent opens in the focused tile, or in the tile that already shows it.
    Open(String),
    /// A modified Enter or click: the agent opens as `[gui] open_session` would not (a tab, a split, or the tile).
    OpenAs(String, OpenSession),
    /// `s`: the agent's turn stops.
    Cancel(String),
    /// `S`: the agent is stopped.
    Terminate(String),
    /// `a` or a row's button: the session is archived or restored, as its state says.
    Archive(String),
    /// Enter in the message field: the text goes to the session's composer, unsent.
    Message { key: String, text: String },
    /// A click on a heading (it folds), a "Show more" row, a scope filter pill, or the grouping toggle.
    Head(Head),
    /// `f`: cycle the scope filter (All / Live / Tab / Project).
    CycleScope,
    /// `v`: cycle the grouping (State / Project / Flat).
    CycleGroup,
}

/// What a key of the list did: it asks the shell for `Some(Outcome)`, changes the list alone (`None`), or is refused
/// with the reason.
pub type Reply = ux::Outcome<Option<Outcome>>;

/// The key of the selected row among `shown`, clamped to the list.
fn selected(st: &mut State, shown: &[&Row], query: &str) -> ux::Outcome<String> {
    st.at = st.at.min(shown.len().saturating_sub(1));
    match shown.get(st.at) {
        Some(r) => Ok(r.key.clone()),
        None if query.is_empty() => Err(Refusal::new("No agent is listed.")),
        None => Err(Refusal::new("No agent matches the filter.")),
    }
}

/// `selected`, for a key that acts on a running agent (`what`: "stop"): an ended session has none to act on.
fn selected_live(st: &mut State, shown: &[&Row], query: &str, what: &str) -> ux::Outcome<String> {
    let key = selected(st, shown, query)?;
    match shown.get(st.at) {
        Some(r) if r.dormant => Err(Refusal::new(format!(
            "No agent is running this session, so there is nothing to {what}: Enter opens it."
        ))),
        _ => Ok(key),
    }
}

/// The query a mode filters by; empty when it does not.
fn query(mode: &Mode) -> &str {
    match mode {
        Mode::Find(q) => q,
        _ => "",
    }
}

/// The keys of the `jobs` context (the list) and `jobs_input` (its fields), by the action names `keymap/jobs.rs`
/// gives them. Any other action changes nothing.
pub fn on_action(st: &mut State, listing: &Listing, ctx: &str, name: &str) -> Reply {
    let q = query(&st.mode).to_string();
    let shown = listing.shown(&q);
    let last = shown.len().saturating_sub(1);
    let ask = |o: Outcome| Ok(Some(o));
    match (ctx, name) {
        ("jobs", "close") => return ask(Outcome::Close),
        ("jobs", "down") => st.at = (st.at + 1).min(last),
        ("jobs", "up") => st.at = st.at.saturating_sub(1),
        ("jobs", "top") => st.at = 0,
        ("jobs", "bottom") => st.at = last,
        ("jobs", "page_down") => st.at = (st.at + PAGE).min(last),
        ("jobs", "page_up") => st.at = st.at.saturating_sub(PAGE),
        ("jobs", "open") => return ask(Outcome::Open(selected(st, &shown, &q)?)),
        ("jobs", "open_tab") => return ask(Outcome::OpenAs(selected(st, &shown, &q)?, OpenSession::Tab)),
        ("jobs", "open_split") => return ask(Outcome::OpenAs(selected(st, &shown, &q)?, OpenSession::Split)),
        ("jobs", "open_replace") => return ask(Outcome::OpenAs(selected(st, &shown, &q)?, OpenSession::Replace)),
        ("jobs", "take") => return ask(Outcome::Open(selected_live(st, &shown, &q, "open")?)),
        ("jobs", "stop") => return ask(Outcome::Cancel(selected_live(st, &shown, &q, "stop")?)),
        ("jobs", "archive") => return ask(Outcome::Archive(selected(st, &shown, &q)?)),
        ("jobs", "terminate") => return ask(Outcome::Terminate(selected_live(st, &shown, &q, "end")?)),
        ("jobs", "message") => {
            let key = selected_live(st, &shown, &q, "message")?;
            st.mode = Mode::Message { key, text: String::new() };
        }
        ("jobs", "find") => st.mode = Mode::Find(String::new()),
        ("jobs", "switch_tab") | ("jobs", "cycle_scope") => return ask(Outcome::CycleScope),
        ("jobs", "cycle_group") => return ask(Outcome::CycleGroup),
        ("jobs", "fold") => {
            if let Some(head) = fold_target(st, listing, &q) {
                return ask(Outcome::Head(head));
            }
        }
        ("jobs_input", "cancel") => st.mode = Mode::Plain,
        _ => {}
    }
    Ok(None)
}

/// The group heading or "Show more" target for `jobs.fold` (`z`): expands a cut group first, else folds the selected
/// row's group, else unfolds the first folded group.
fn fold_target(st: &State, listing: &Listing, q: &str) -> Option<Head> {
    let items = listing.items(q);
    let mut row_idx = 0usize;
    let mut cur_group: Option<&str> = None;
    let mut selected_group: Option<&str> = None;
    let mut first_folded: Option<&str> = None;
    for item in &items {
        match item {
            Item::Head { key, folded, .. } => {
                cur_group = Some(key);
                if *folded && first_folded.is_none() {
                    first_folded = Some(key);
                }
            }
            Item::Row(_) => {
                if row_idx == st.at {
                    selected_group = cur_group;
                }
                row_idx += 1;
            }
            Item::More { group, hidden } if *hidden > 0 && selected_group == Some(*group) => {
                return Some(Head::More((*group).to_string()));
            }
            Item::More { .. } => {}
        }
    }
    selected_group.or(first_folded).map(|g| Head::Fold(g.to_string()))
}

/// Enter: a message is sent, else the selected row opens.
pub fn on_enter(st: &mut State, listing: &Listing) -> Reply {
    match std::mem::take(&mut st.mode) {
        Mode::Message { key, text } => {
            if text.trim().is_empty() {
                st.mode = Mode::Message { key, text };
                return Err(Refusal::new("Type a message first, or press Esc to cancel."));
            }
            Ok(Some(Outcome::Message { key, text }))
        }
        mode @ (Mode::Plain | Mode::Find(_)) => {
            st.mode = mode;
            let q = query(&st.mode).to_string();
            let key = selected(st, &listing.shown(&q), &q)?;
            Ok(Some(Outcome::Open(key)))
        }
    }
}

/// The field's text changed (the field edits it; the mode keeps a copy, which the filter and the send read).
pub fn set_text(st: &mut State, s: &str) {
    match &mut st.mode {
        Mode::Find(q) => {
            *q = s.to_string();
            st.at = 0;
        }
        Mode::Message { text, .. } => *text = s.to_string(),
        Mode::Plain => {}
    }
}

/// How many rows a page moves the selection.
const PAGE: usize = 10;

/// What a click on a row calls: the row's place among the rows shown, and how a held modifier asks it to open.
pub type Pick = Rc<dyn Fn(usize, Option<OpenSession>, &mut Window, &mut App)>;

/// The one-off placement a click's modifiers ask for: the platform's shortcut key a new tab (`jobs.open_tab`), Alt a
/// split (`jobs.open_split`), Shift the focused tile (`jobs.open_replace`). The shortcut key is Cmd on macOS.
pub fn open_override(m: &Modifiers, mac: bool) -> Option<OpenSession> {
    let secondary = if mac { m.platform } else { m.control };
    if secondary {
        Some(OpenSession::Tab)
    } else if m.alt {
        Some(OpenSession::Split)
    } else if m.shift {
        Some(OpenSession::Replace)
    } else {
        None
    }
}

/// A row that a click picks (`pick`); a list drawn with none (a scene) is not clickable. `hover` is the fill under
/// the pointer.
fn pickable(
    row: Div,
    at: usize,
    pick: Option<&Pick>,
    hover: Option<Hsla>,
    on_hover: Option<(&OnHover, String)>,
) -> AnyElement {
    let Some(pick) = pick else { return row.into_any_element() };
    let pick = pick.clone();
    // Keyed by session, not place: a poll that reorders the rows under a still pointer moves hover with the session.
    let id = match &on_hover {
        Some((_, key)) => press::child_id("agent-row", key.clone()),
        None => press::item_id("agent-row", at),
    };
    let el = press::swallow_down(press::pressable_fill(
        id,
        row,
        hover,
        press::KeyRoute::Bind(&mu_front::keymap::JOBS_OPEN),
        move |ev, window, cx| pick(at, open_override(&ev.modifiers(), crate::keys::mac()), window, cx),
    ))
    .debug_selector(move || format!("agent-row-{at}"));
    match on_hover {
        Some((on, key)) => {
            let on = on.clone();
            el.on_hover(move |inside, window, cx| on(key.clone(), *inside, window, cx)).into_any_element()
        }
        None => el.into_any_element(),
    }
}

/// What the list draws besides its rows: what a click on a heading or a "Show more" row does, and the rows the
/// agent number keys reach now, in their order (each drawn with its number).
#[derive(Default)]
pub struct Extras<'a> {
    pub head: Option<&'a OnHead>,
    pub numbers: &'a [String],
    /// What the button a row shows under the pointer calls, with the row's key.
    pub archive: Option<&'a OnArchive>,
    /// The key of the row under the pointer, and what the rows call as the pointer enters (`true`) or leaves one.
    /// The hover is the view's state, not a style, so the layout makes room for the row's button.
    pub hovered: Option<&'a str>,
    pub on_hover: Option<&'a OnHover>,
    /// Per-view scroll state so multiple windows do not share viewport height or child bounds.
    pub scroll: Option<&'a PinnedScroll>,
    /// Notifies the owning view once when the list's viewport height or scroll offset changes during prepaint.
    pub on_resize: Option<&'a OnResize>,
}

pub type OnArchive = Rc<dyn Fn(String, &mut Window, &mut App)>;
pub type OnHover = Rc<dyn Fn(String, bool, &mut Window, &mut App)>;
pub type OnResize = Rc<dyn Fn(&mut Window, &mut App)>;

/// The row's `Archive` / `Unarchive` while the pointer is over it, in flow after the title, so the title truncates
/// instead of running under it. A request is answered first, and a draft has nothing to file.
fn archive_button(c: &ViewCtx, r: &Row, at: usize, extras: &Extras) -> Option<AnyElement> {
    let on = extras.archive?;
    if extras.hovered.is_none_or(|h| h != r.key)
        || r.state == super::AgentState::NeedsYou
        || r.key.starts_with(crate::watch::DRAFT_KEY)
    {
        return None;
    }
    let t = c.t;
    // What a press on it does, as `lifecycle::request` reads the row; the tooltip says it in full.
    let (label, tip) = match (r.archived, r.pending, r.state) {
        (true, _, _) => ("Unarchive", "Unarchive"),
        (_, true, _) => ("Cancel Archive", "Cancel Archive"),
        (_, _, super::AgentState::Running) => ("Archive", "Archive When Finished"),
        _ => ("Archive", "Archive"),
    };
    let (on, key) = (on.clone(), r.key.clone());
    let button = small(t)
        .flex_none()
        .whitespace_nowrap()
        .px(pt(metrics::GRID))
        .rounded(pt(metrics::RADIUS))
        .bg(t.fill)
        .text_color(t.label)
        .debug_selector(move || format!("row-archive-{at}"))
        .child(label);
    let button = press::pressable_fill(
        press::item_id("row-archive", at),
        button,
        Some(t.fill_faint),
        press::KeyRoute::Bind(&mu_front::keymap::JOBS_ARCHIVE),
        move |_, window, cx| {
            cx.stop_propagation();
            on(key.clone(), window, cx)
        },
    );
    Some(press::swallow_down(press::tip(button, format!("{tip} (a)"))).into_any_element())
}

/// What a click on a project's heading or its "Show more" row calls.
pub type OnHead = Rc<dyn Fn(Head, &mut Window, &mut App)>;

/// The scrolling column's id, by layout: `in_view` reads what each has on screen.
pub const NARROW_SCROLL: &str = "agents-scroll";
pub const WIDE_SCROLL: &str = "agents-table-scroll";

pub fn view(
    c: &ViewCtx,
    wide: bool,
    listing: &Listing,
    st: &State,
    pick: Option<&Pick>,
    line: Option<&Entity<Line>>,
    extras: &Extras,
) -> AnyElement {
    if listing.is_empty() && listing.shape.scope == AgentScope::All {
        // An unfiltered empty list shows nothing, not even its find field (the owner's empty-state rule).
        return dim(c, div().size_full()).into_any_element();
    }
    if wide { wide_view(c, listing, st, pick, line, extras) } else { narrow_view(c, listing, st, pick, line, extras) }
}

/// The scope filter pills (`Tab`, `Live`, `Proj`, `All`) and grouping toggle (`State` / `Proj` / `Flat`).
fn filter_bar(c: &ViewCtx, shape: &Shape, on_head: Option<&OnHead>) -> Div {
    let t = c.t;
    let scopes =
        [(AgentScope::Tab, "Tab"), (AgentScope::Live, "Live"), (AgentScope::Project, "Proj"), (AgentScope::All, "All")];
    let pill_px = if c.hints.is_some() { 4. } else { 6. };
    let mut pills = div().flex().items_center().gap(pt(2.));
    for (i, (scope, label)) in scopes.into_iter().enumerate() {
        let active = shape.scope == scope;
        let pill = small(t)
            .flex_none()
            .px(pt(pill_px))
            .py(pt(2.))
            .rounded(pt(metrics::RADIUS))
            .when(active, |d| d.bg(t.fill).text_color(t.label).font_weight(ty::SUBHEADLINE.emphasized))
            .when(!active, |d| d.text_color(t.secondary))
            .child(label);
        let hover = (!active).then_some(t.fill_faint);
        let tip = c.tip(&format!("Show agents: {label}"), &mu_front::keymap::WINDOW_CYCLE_AGENT_SCOPE);
        pills = pills.child(clickable(pill, ("agent-scope", i), hover, Head::Scope(scope), on_head, Some(tip)));
    }
    let pills = pills.children(c.hint(&mu_front::keymap::WINDOW_CYCLE_AGENT_SCOPE));
    let (g_icon, g_label) = match shape.group {
        AgentGroup::State => (Icon::ListTodo, "State"),
        AgentGroup::Project => (Icon::Folder, "Proj"),
        AgentGroup::None => (Icon::Menu, "Flat"),
    };
    let group_btn = small(t)
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(3.))
        .px(pt(pill_px))
        .py(pt(2.))
        .rounded(pt(metrics::RADIUS))
        .text_color(t.secondary)
        .child(icon(g_icon, ty::SUBHEADLINE, t.tertiary))
        .child(g_label)
        .children(c.hint(&mu_front::keymap::WINDOW_CYCLE_AGENT_GROUP));
    div()
        .flex()
        .flex_wrap()
        .flex_none()
        .items_center()
        .justify_between()
        .gap_x(pt(metrics::GRID))
        .gap_y(pt(2.))
        .child(pills)
        .child(clickable(
            group_btn,
            ("agent-group", 0),
            Some(t.fill_faint),
            Head::CycleGroup,
            on_head,
            Some(c.tip(&format!("Group agents: {g_label}"), &mu_front::keymap::WINDOW_CYCLE_AGENT_GROUP)),
        ))
}

fn div_col() -> Div {
    div().flex().flex_col()
}

/// A button of the Updates card. A click runs `head`; the keyboard route is `/remote update`. While the update runs
/// the button reads `Updating…` and does nothing.
fn update_button(
    t: &Theme,
    id: (&'static str, usize),
    selector: String,
    (label, primary, running): (&'static str, bool, bool),
    head: Head,
    on_head: Option<&OnHead>,
) -> AnyElement {
    if running {
        // gate: allow(raw-button) lone inline Update button on a host row
        return press::disabled(t, id, button(t, "Updating…", false).w(pt(metrics::UPDATE_BUTTON_W)))
            .into_any_element();
    }
    // gate: allow(raw-button) lone inline Update button on a host row
    let b = button(t, label, primary).w(pt(metrics::UPDATE_BUTTON_W));
    let Some(f) = on_head else { return b.into_any_element() };
    let f = f.clone();
    press::swallow_down(press::pressable_fill(
        id,
        b,
        None,
        press::KeyRoute::Command(if head == Head::Software { "/remote updates" } else { "/remote update" }),
        move |_, window, cx| f(head.clone(), window, cx),
    ))
    .debug_selector(move || selector.clone())
    .into_any_element()
}

fn software(t: &Theme, listing: &Listing, on_head: Option<&OnHead>) -> Option<Div> {
    let n = listing.software;
    (n > 0).then(|| {
        let close = div()
            .flex()
            .items_center()
            .justify_center()
            .size(pt(metrics::CONTROL_H))
            .rounded(pt(metrics::RADIUS))
            .child(icon(Icon::X, ty::BODY, t.secondary));
        let close = if let Some(f) = on_head.cloned() {
            let button = press::pressable_fill(
                "dismiss-software",
                close,
                Some(t.fill),
                press::KeyRoute::Command("/remote updates dismiss"),
                move |_, window, cx| f(Head::DismissSoftware, window, cx),
            );
            press::tip(press::swallow_down(button), "Dismiss until the next launch or a new update")
                .debug_selector(|| "dismiss-software".into())
                .into_any_element()
        } else {
            close.into_any_element()
        };
        form_row(
            t,
            format!("{n} {} available", if n == 1 { "update" } else { "updates" }),
            div()
                .flex()
                .items_center()
                .gap(pt(metrics::GRID))
                .child(update_button(
                    t,
                    ("software", 0),
                    "software".into(),
                    ("Review…", false, false),
                    Head::Software,
                    on_head,
                ))
                .child(close),
        )
    })
}

/// The Updates card above the list: its header with `Update All`, then a row per remote with what is outdated there
/// and its `Update`. The buttons share one width, so their edges line up down the card; they sit `PAD` from its edge,
/// `PARA_GAP` from the text, and centred in rows of one height.
fn updates_card(t: &Theme, updates: &[Update], on_head: Option<&OnHead>) -> Option<Div> {
    if updates.is_empty() {
        return None;
    }
    let row_h = metrics::ROW_H + 2.0 * metrics::GRID;
    let any_running = updates.iter().any(|u| u.running);
    let all = update_button(
        t,
        ("update-all", 0),
        "update-all".into(),
        ("Update All", true, any_running),
        Head::Update(None),
        on_head,
    );
    let header = div()
        .flex()
        .items_center()
        .gap(pt(metrics::PARA_GAP))
        .px(pt(metrics::PAD))
        .min_h(pt(row_h))
        .child(ui(t).flex_1().min_w_0().font_weight(ty::HEADLINE.weight).child("Updates"))
        .child(all);
    let mut card = card(t).mx(pt(metrics::PAD)).mb(pt(metrics::PAD)).child(header);
    for (i, u) in updates.iter().enumerate() {
        let name = u.remote.clone();
        let text = div_col()
            .flex_1()
            .min_w_0()
            .child(
                press::truncated(("update-name", i), ui(t).font_weight(ty::HEADLINE.weight), name.clone())
                    .child(name.clone()),
            )
            .child(
                press::truncated(("update-what", i), small(t).text_color(t.secondary), u.what.clone())
                    .child(u.what.clone()),
            );
        let action = update_button(
            t,
            ("update-row", i),
            format!("update-{i}"),
            ("Update", false, u.running),
            Head::Update(Some(u.remote.clone())),
            on_head,
        );
        card = card.child(separator(t)).child(
            div()
                .flex()
                .items_center()
                .gap(pt(metrics::PARA_GAP))
                .px(pt(metrics::PAD))
                .py(pt(metrics::GRID))
                .min_h(pt(row_h))
                .child(text)
                .child(action),
        );
    }
    Some(card)
}

/// The list's column: it takes the height left, scrolls, and follows the selected child, sizing its inner column to at
/// least the viewport height so bottom-pinned sections stay at the bottom when there is spare vertical space.
fn scroll_rows(
    id: &'static str,
    scroll: Option<&PinnedScroll>,
    selected: Option<usize>,
    on_resize: Option<&OnResize>,
    content: Div,
) -> gpui::Stateful<Div> {
    scroll_list_pinned(id, scroll, selected, on_resize.cloned(), content).flex_1().min_h_0()
}

/// A section or project folder line: its icon, name, row count, and fold chevron. Headings after the first are spaced
/// from the group above; `pin` pushes the bottom-pinned block (`Working` + `Archived` in State, `Archived` in Project)
/// to the bottom of the list when there is spare vertical space.
fn heading(c: &ViewCtx, item: Item, at: usize, first: bool, pin: bool, on_head: Option<&OnHead>) -> AnyElement {
    let t = c.t;
    let Item::Head { key, label, kind, folded, count } = item else { return div().into_any_element() };
    let chevron = if folded { Icon::ChevronRight } else { Icon::ChevronDown };
    let (lead_icon, icon_color, label_color) = match kind {
        HeadKind::Project => (Some(Icon::Folder), t.secondary, t.secondary),
        HeadKind::NeedsYou => (Some(Icon::Flag), t.warn, t.warn),
        HeadKind::Working => (None, t.accent, t.accent),
        HeadKind::Idle => (Some(Icon::CircleDot), t.secondary, t.secondary),
        HeadKind::Archived => (Some(Icon::Clock), t.tertiary, t.tertiary),
    };
    let show_count = folded || kind != HeadKind::Project;
    let rule = (pin || kind == HeadKind::Archived) && !first;
    let line = small(t)
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(metrics::GRID))
        .font_weight(ty::SUBHEADLINE.emphasized)
        .text_color(label_color)
        .px(pt(metrics::STACK))
        .when(rule, |d| d.border_t_1().border_color(t.separator).pt(pt(metrics::PARA_GAP)))
        .when(!rule, |d| d.pt(pt(if first { metrics::GRID } else { metrics::PARA_GAP })))
        .pb(pt(metrics::GRID))
        .children(lead_icon.map(|i| icon(i, ty::SUBHEADLINE, icon_color)))
        .child(press::truncated(("agent-head-label", at), div().child(label.to_string()), label.to_string()))
        .child(div().flex_1())
        .when(show_count, |d| d.child(small(t).text_color(t.tertiary).child(count.to_string())))
        .children(c.hint(&mu_front::keymap::JOBS_FOLD))
        .child(icon(chevron, ty::SUBHEADLINE, t.tertiary));
    let el = clickable(line, ("agent-head", at), None, Head::Fold(key.to_string()), on_head, None);
    if pin { div().flex_none().mt_auto().child(el).into_any_element() } else { el }
}

/// The row under a group cut at its limit: how many more it holds, or that they show.
fn more_row(t: &Theme, group: &str, hidden: usize, at: usize, on_head: Option<&OnHead>) -> AnyElement {
    let text = if hidden > 0 { format!("Show {hidden} more") } else { "Show fewer".to_string() };
    let row = small(t).flex().flex_none().items_center().px(pt(metrics::STACK)).py(pt(metrics::GRID)).child(text);
    clickable(row, ("agent-more", at), None, Head::More(group.to_string()), on_head, None)
}

fn clickable(
    d: Div,
    id: (&'static str, usize),
    hover: Option<Hsla>,
    head: Head,
    on_head: Option<&OnHead>,
    tip: Option<String>,
) -> AnyElement {
    let Some(f) = on_head else { return d.into_any_element() };
    let f = f.clone();
    let el = press::pressable_fill(
        id,
        d,
        hover,
        press::KeyRoute::Bind(&mu_front::keymap::JOBS_FOLD),
        move |_, window, cx| f(head.clone(), window, cx),
    );
    match tip {
        Some(tip) => press::swallow_down(press::tip(el, tip)).into_any_element(),
        None => press::swallow_down(el).into_any_element(),
    }
}

/// The key the agent keys reach a row by, drawn at its end: with `shortcut_hints` the row's own key (`⌘1`), else the
/// bare number while their modifier is held.
fn number(c: &ViewCtx, numbers: &[String], r: &Row, selected: bool) -> Option<Div> {
    let n = numbers.iter().position(|k| *k == r.key)?;
    let fg = row_fg(c.t, selected, c.focused, c.t.secondary);
    match crate::keys::agent_bind(n).and_then(|b| c.hint_label(b)) {
        Some(label) => Some(super::key_hint_inline(c.t, &label).text_color(fg)),
        None => Some(shortcut(c.t, &(n + 1).to_string()).flex_none().text_color(fg)),
    }
}

/// The field of the mode that has one: the live one when the view has made it, else (a scene) a drawn one.
fn field(t: &Theme, line: Option<&Entity<Line>>, text: &str, placeholder: &str) -> AnyElement {
    match line {
        Some(line) => line.clone().into_any_element(),
        None => text_field(t, text, placeholder, true).into_any_element(),
    }
}

/// The text under the selected row while it has a message or a confirmation: the field, or the question.
fn under(c: &ViewCtx, st: &State, r: &Row, line: Option<&Entity<Line>>) -> Option<Div> {
    let t = c.t;
    match &st.mode {
        Mode::Message { key, text } if *key == r.key => Some(
            div_col()
                .flex_none()
                .gap(pt(metrics::GRID))
                .px(pt(metrics::GRID))
                .pb(pt(metrics::GRID))
                .child(field(t, line, text, &format!("Message {}…", r.title)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(pt(metrics::STACK))
                        .child(key_hint(t, "Enter", "Send"))
                        .child(key_hint(t, "Esc", "Cancel")),
                ),
        ),
        _ => None,
    }
}

/// A key and what it does: a named key as the menus draw it, a letter as it is typed (`s` stays lower case, `S`
/// upper), then its name in small print.
pub(super) fn key_hint(t: &Theme, keys: &str, what: &str) -> Div {
    let key = match keys.chars().count() {
        1 => small(t).flex_none().child(keys.to_string()),
        _ => shortcut(t, keys),
    };
    div().flex().items_center().gap(pt(metrics::GRID)).child(key).child(small(t).child(what.to_string()))
}

/// The row of `Listing::shown` that is selected: `State::at`, held to the list as the keys hold it.
fn selected_at(st: &State, rows: usize) -> usize {
    st.at.min(rows.saturating_sub(1))
}

/// What the pointer over an unselected row paints.
fn hover_of(t: &Theme, selected: bool) -> Option<Hsla> {
    (!selected).then_some(t.fill_faint)
}

// ---------------------------------------------------------------- narrow

/// The scrolling column's children: the headings, the rows (each drawn by `row`, with its number if it has one), the
/// "Show more" rows and the fields under a row. Returns them with the index of the selected row's child.
fn body(
    c: &ViewCtx,
    listing: &Listing,
    st: &State,
    line: Option<&Entity<Line>>,
    extras: &Extras,
    row: impl Fn(&Row, bool, Option<Div>, Option<AnyElement>) -> Div,
    pick: Option<&Pick>,
) -> (Vec<AnyElement>, Option<usize>) {
    let t = c.t;
    let mut out: Vec<AnyElement> = Vec::new();
    let mut shown = None;
    let mut at = 0;
    let shown_rows = listing.shown(query(&st.mode));
    let current = if c.focused {
        (!shown_rows.is_empty()).then(|| selected_at(st, shown_rows.len()))
    } else {
        listing.focused_index(st)
    };
    let mut pinned = false;
    for (i, child) in children(listing, st).into_iter().enumerate() {
        let el = match child {
            Child::Item(h @ Item::Head { kind, .. }) => {
                let is_bottom = match listing.shape.group {
                    AgentGroup::State => matches!(kind, HeadKind::Working | HeadKind::Archived),
                    AgentGroup::Project => kind == HeadKind::Archived,
                    AgentGroup::None => false,
                };
                let pin = is_bottom && !pinned;
                if pin {
                    pinned = true;
                }
                heading(c, h, i, out.is_empty(), pin, extras.head)
            }
            Child::Item(Item::More { group, hidden }) => more_row(t, group, hidden, i, extras.head),
            Child::Item(Item::Row(r)) => {
                let sel = Some(at) == current;
                if sel {
                    shown = Some(out.len());
                }
                at += 1;
                let n = number(c, extras.numbers, r, sel);
                let drawn = row(r, sel, n, archive_button(c, r, at - 1, extras));
                let hover = extras.on_hover.map(|on| (on, r.key.clone()));
                pickable(drawn, at - 1, pick, hover_of(t, sel), hover)
            }
            Child::Under(r) => {
                under(c, st, r, line).map_or_else(|| div().into_any_element(), IntoElement::into_any_element)
            }
        };
        out.push(el);
    }
    (out, shown)
}

fn narrow_view(
    c: &ViewCtx,
    listing: &Listing,
    st: &State,
    pick: Option<&Pick>,
    line: Option<&Entity<Line>>,
    extras: &Extras,
) -> AnyElement {
    let t = c.t;
    let (rows, shown) = body(c, listing, st, line, extras, |r, sel, n, a| narrow_row(c, listing, r, sel, n, a), pick);
    let find = find_field(t, st, line);
    let filters = filter_bar(c, &listing.shape, extras.head);
    let list_body = if rows.is_empty() {
        div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .px(pt(metrics::PAD))
            .child(small(t).text_color(t.tertiary).child("No matching sessions"))
            .into_any_element()
    } else {
        scroll_rows(
            NARROW_SCROLL,
            extras.scroll,
            shown,
            extras.on_resize,
            div().px(pt(metrics::PAD)).pb(pt(metrics::PAD)).children(rows),
        )
        .into_any_element()
    };
    let root = div_col()
        .size_full()
        .child(div_col().flex_none().gap(pt(metrics::GRID)).p(pt(metrics::PAD)).child(find).child(filters))
        .children(software(t, listing, extras.head))
        .children(updates_card(t, &listing.updates, extras.head))
        .child(list_body);
    dim(c, root).into_any_element()
}

/// A row in the bar, a card of two lines: the project's folder name and, at the end, the row's status; then the
/// title. Under its project folder, one line: the title, then the status.
fn narrow_row(
    c: &ViewCtx,
    listing: &Listing,
    r: &Row,
    selected: bool,
    number: Option<Div>,
    archive: Option<AnyElement>,
) -> Div {
    let t = c.t;
    let fg = |normal| row_fg(t, selected, c.focused, normal);
    let on = selected && c.focused;
    // The host is a pill that is never cut, so where an agent runs is read at a glance, whatever its title is.
    let pill = || {
        small(t)
            .flex_none()
            .px(pt(metrics::GRID))
            .rounded(pt(metrics::RADIUS))
            .text_color(fg(t.secondary))
            .when(!on, |d| d.bg(t.fill))
            .child(r.host.clone())
    };
    let title = |id: &'static str| {
        let ink = if r.fresh { fg(t.tertiary) } else { fg(t.label) };
        press::truncated(id, ui(t).text_color(ink).child(shown_title(r).to_string()), shown_title(r).to_string())
    };
    // The PR's glyph leads the title, in a slot every card has once any card has a glyph, so the titles line up;
    // a stack adds `+N` after it.
    let title_line = || {
        let lead = match (&r.pr, listing.has_prs()) {
            (Some(m), _) => {
                let g = pr::pr_glyph(t, m.badge, ty::BODY);
                let g = if on { g.text_color(t.on_selection) } else { g };
                let id = press::child_id("pr-glyph", r.key.clone());
                Some(press::tip(div().id(id).flex_none().child(g), m.tip()).into_any_element())
            }
            (None, true) => Some(div().flex_none().size(pt(super::icon_size(ty::BODY))).into_any_element()),
            (None, false) => None,
        };
        let more = r.pr.as_ref().filter(|m| m.extra() > 0).map(|m| {
            small(t).flex_none().whitespace_nowrap().text_color(fg(t.tertiary)).child(format!("+{}", m.extra()))
        });
        div()
            .flex()
            .items_center()
            .gap(pt(metrics::GRID))
            .min_w_0()
            .children(lead)
            .child(title("narrow-title").flex_1())
            .children(more)
    };
    let card = row(t, selected, c.focused).px(pt(metrics::STACK)).py(pt(metrics::GRID));
    // Under its project folder a row needs no project line: title and status share one line.
    if listing.shape.group == AgentGroup::Project {
        return card
            .gap(pt(metrics::GRID))
            .child(title_line().flex_1())
            .children(archive)
            .child(pill())
            .children(status(t, r, listing.shape.group, on))
            .children(number);
    }
    let top = small(t)
        .flex()
        .items_center()
        .gap(pt(metrics::GRID))
        .min_w_0()
        .text_color(row_fg(t, selected, c.focused, t.secondary))
        .child(pill())
        .child(icon(Icon::Folder, ty::SUBHEADLINE, row_fg(t, selected, c.focused, t.tertiary)))
        .child(press::truncated(
            "narrow-project",
            div().child(listing.label(&r.project).to_string()),
            listing.label(&r.project).to_string(),
        ))
        .child(div().flex_1())
        .children(status(t, r, listing.shape.group, on));
    let bottom = div()
        .flex()
        .items_center()
        .gap(pt(metrics::GRID))
        .min_w_0()
        .child(title_line().flex_1())
        .children(archive)
        .children(number);
    card.flex_col().items_stretch().gap(pt(0.)).child(top).child(bottom)
}

/// The end of a card's first line: a running agent works, one that needs the user says so, the rest give their age
/// and spend. Nothing where the section heading over the card already says it.
fn status(t: &Theme, r: &Row, group: AgentGroup, on_selection: bool) -> Option<Div> {
    use super::AgentState::*;
    let text = status_text(r, group)?;
    let slot = small(t).flex().flex_none().items_center().gap(pt(metrics::GRID)).whitespace_nowrap();
    let ink = |c: Hsla| if on_selection { t.on_selection } else { c };
    Some(match r.state {
        Running => slot.text_color(ink(t.accent)).child(text),
        NeedsYou => slot.text_color(ink(t.warn)).child(text),
        _ => tabular(slot.text_color(ink(t.secondary)).child(text)),
    })
}

fn status_text(r: &Row, group: AgentGroup) -> Option<String> {
    use super::AgentState::*;
    let headed = group == AgentGroup::State && !r.archived;
    if r.pending {
        return Some("Archives when done".into());
    }
    match r.state {
        Running | NeedsYou if headed => None,
        Running => Some("Working".into()),
        NeedsYou => Some("Needs you".into()),
        _ => Some(facts(&r.ran, &r.cost)),
    }
}

/// `4m · $0.41`, the parts that are known.
fn facts(ran: &str, cost: &str) -> String {
    [ran, cost].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" · ")
}

// ---------------------------------------------------------------- wide

/// Each column's width: its widest cell (or header) in characters, at the small style's size. The project column
/// is there while the list is not grouped.
#[derive(Clone, Copy)]
struct Widths {
    project: Option<f32>,
    host: f32,
    attached: f32,
    ran: f32,
    cost: f32,
}

const HEADERS: [&str; 5] = ["Project", "Host", "Attached", "Active", "Cost"];

fn widths(listing: &Listing) -> Widths {
    let mut n = [0usize; 5];
    for (w, h) in n.iter_mut().zip(HEADERS) {
        *w = h.chars().count();
    }
    for r in &listing.rows {
        let cells = [
            listing.label(&r.project).chars().count(),
            r.host.chars().count(),
            r.attached.chars().count(),
            r.ran.chars().count(),
            r.cost.chars().count(),
        ];
        for (w, k) in n.iter_mut().zip(cells) {
            *w = (*w).max(k);
        }
    }
    let em = |i: usize| n[i] as f32 * ty::SUBHEADLINE.size;
    Widths {
        project: (listing.shape.group != AgentGroup::Project).then(|| em(0)),
        host: em(1),
        attached: em(2),
        ran: em(3),
        cost: em(4),
    }
}

/// The find field: the live one while `/` is on, else the drawn empty one.
fn find_field(t: &Theme, st: &State, line: Option<&Entity<Line>>) -> AnyElement {
    match &st.mode {
        Mode::Find(q) => field(t, line, q, "Find"),
        _ => text_field(t, "", "Find", false).into_any_element(),
    }
}

fn wide_view(
    c: &ViewCtx,
    listing: &Listing,
    st: &State,
    pick: Option<&Pick>,
    line: Option<&Entity<Line>>,
    extras: &Extras,
) -> AnyElement {
    let t = c.t;
    let w = widths(listing);
    let top = div_col()
        .flex_none()
        .gap(pt(metrics::GRID))
        .p(pt(metrics::PAD))
        .child(
            div()
                .flex()
                .items_center()
                .gap(pt(metrics::STACK))
                .child(div().flex_1().min_w_0().child(find_field(t, st, line)))
                .child(small(t).flex_none().child(crate::ux::copy::count(listing.rows.len(), "agent", "agents"))),
        )
        .child(filter_bar(c, &listing.shape, extras.head));

    let (rows, shown) = body(c, listing, st, line, extras, |r, sel, n, a| table_row(c, listing, r, w, sel, n, a), pick);
    // The header row is the column's first child.
    let body = scroll_rows(
        WIDE_SCROLL,
        extras.scroll,
        shown.map(|s| s + 1),
        extras.on_resize,
        div().px(pt(metrics::PAD)).pb(pt(metrics::PAD)).child(header_row(t, w)).children(rows),
    );
    let footer = div()
        .flex_none()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(pt(metrics::STACK))
        .px(pt(metrics::PAD))
        .py(pt(metrics::GRID))
        .child(key_hint(t, "Enter", "Open"))
        .child(key_hint(t, "n", "Message"))
        .child(key_hint(t, "s", "Stop"))
        .child(key_hint(t, "S", "Terminate"))
        .child(key_hint(t, "a", "Archive"))
        .child(key_hint(t, "/", "Find"))
        .child(key_hint(t, "Tab", "Filter"))
        .child(key_hint(t, "v", "Group"));
    let card = updates_card(t, &listing.updates, extras.head);
    dim(
        c,
        div_col()
            .size_full()
            .child(top)
            .children(software(t, listing, extras.head))
            .children(card)
            .child(body)
            .child(separator(t))
            .child(footer),
    )
    .into_any_element()
}

fn header_row(t: &Theme, w: Widths) -> Div {
    small(t)
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(metrics::COLUMN))
        .min_h(pt(metrics::ROW_H))
        .px(pt(metrics::GRID))
        .child(title_cell().child(div().w(pt(ty::BODY.line)).flex_none()).child(press::truncated(
            "head-title",
            small(t).child("Title"),
            "Title",
        )))
        .children(w.project.map(|p| cell("project", small(t), p, "Project")))
        .child(cell("host", small(t), w.host, "Host"))
        .child(cell("attached", small(t), w.attached, "Attached"))
        .child(cell("ran", small(t), w.ran, "Active").text_right())
        .child(cell("cost", small(t), w.cost, "Cost").text_right())
}

fn table_row(
    c: &ViewCtx,
    listing: &Listing,
    r: &Row,
    w: Widths,
    selected: bool,
    number: Option<Div>,
    archive: Option<AnyElement>,
) -> Div {
    let t = c.t;
    let muted = row_fg(t, selected, c.focused, t.secondary);
    row(t, selected, c.focused)
        .gap(pt(metrics::COLUMN))
        .child(
            title_cell().child(lead(t, r)).child(
                press::truncated(
                    "row-title",
                    ui(t)
                        .text_color(row_fg(t, selected, c.focused, if r.fresh { t.tertiary } else { t.label }))
                        .child(shown_title(r).to_string()),
                    shown_title(r).to_string(),
                )
                .flex_1(),
            ),
        )
        .children(
            w.project.map(|p| cell("project", small(t).text_color(muted), p, listing.label(&r.project).to_string())),
        )
        .child(cell("host", small(t).text_color(muted), w.host, r.host.clone()))
        .child(cell("attached", small(t).text_color(muted), w.attached, r.attached.clone()))
        // Under the pointer the row's button takes the place of its last two columns, as hover actions do, so the
        // title and the columns keep their room.
        .map(|d| match archive {
            Some(button) => d.child(
                div()
                    .flex()
                    .flex_none()
                    .justify_end()
                    .overflow_hidden()
                    .w(pt(w.ran + metrics::COLUMN + w.cost))
                    .child(button),
            ),
            None => d
                .child(cell("ran", small(t).text_color(muted), w.ran, r.ran.clone()).text_right())
                .child(cell("cost", small(t).text_color(muted), w.cost, r.cost.clone()).text_right()),
        })
        .children(number)
}

/// A table row's leading mark: the state icon of a running agent or one that needs the user, else the same room
/// left empty, so every row's title lines up.
fn lead(t: &Theme, r: &Row) -> AnyElement {
    use super::AgentState::*;
    match r.state {
        Running | NeedsYou => state_icon(t, r.state, ty::BODY).into_any_element(),
        _ => div().flex_none().size(pt(ty::BODY.line)).into_any_element(),
    }
}

/// The first column: the state icon, then the title, which takes the rest of the width.
fn title_cell() -> Div {
    div().flex().items_center().gap(pt(metrics::GRID)).flex_1().min_w_0()
}

fn cell(id: &'static str, d: Div, w: f32, text: impl Into<SharedString>) -> Stateful<Div> {
    let text: SharedString = text.into();
    press::truncated(id, d.w(pt(w)).flex_none().child(text.clone()), text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::AgentState;

    #[test]
    fn a_held_modifier_or_its_key_opens_the_row_somewhere_else_than_the_mode_says() {
        let held = |f: fn(&mut Modifiers)| {
            let mut m = Modifiers::default();
            f(&mut m);
            m
        };
        assert_eq!(open_override(&Modifiers::default(), true), None);
        assert_eq!(open_override(&held(|m| m.platform = true), true), Some(OpenSession::Tab));
        assert_eq!(open_override(&held(|m| m.control = true), true), None, "Ctrl-click is a right click on a Mac");
        assert_eq!(open_override(&held(|m| m.control = true), false), Some(OpenSession::Tab));
        assert_eq!(open_override(&held(|m| m.alt = true), false), Some(OpenSession::Split));
        assert_eq!(open_override(&held(|m| m.shift = true), false), Some(OpenSession::Replace));
        let l = Listing::of(vec![row("w", "/p", AgentState::Idle, 1)]);
        let mut st = State::default();
        for (name, how) in
            [("open_tab", OpenSession::Tab), ("open_split", OpenSession::Split), ("open_replace", OpenSession::Replace)]
        {
            assert_eq!(on_action(&mut st, &l, "jobs", name), Some(Outcome::OpenAs("w".into(), how)), "{name}");
        }
    }

    fn row(key: &str, project: &str, state: AgentState, started: i64) -> Row {
        Row {
            key: key.into(),
            title: format!("title {key}"),
            host: "here".into(),
            attached: "—".into(),
            ran: "4m".into(),
            cost: String::new(),
            state,
            project: project.into(),
            started,
            began: started,
            waiting_since: None,
            archived: false,
            dormant: false,
            pending: false,
            fresh: false,
            pr: None,
        }
    }

    fn keys(rows: &[&Row]) -> Vec<String> {
        rows.iter().map(|r| r.key.clone()).collect()
    }

    /// What the key asks of the shell; a refusal asks nothing.
    fn on_action(st: &mut State, l: &Listing, ctx: &str, name: &str) -> Option<Outcome> {
        super::on_action(st, l, ctx, name).unwrap_or(None)
    }

    fn on_enter(st: &mut State, l: &Listing) -> Option<Outcome> {
        super::on_enter(st, l).unwrap_or(None)
    }

    fn why(r: Reply) -> String {
        r.expect_err("the key is refused").to_string()
    }

    /// A key that is not a cursor move (which at an end of the list stays put, as every list's does) changes the
    /// list, asks the shell for something, or says why it cannot.
    #[test]
    fn an_agent_list_key_that_cannot_apply_says_why() {
        let mut ended = row("old", "/a", AgentState::Idle, 1);
        ended.dormant = true;
        let lists = [("an empty list", Listing::of(Vec::new())), ("an ended session", Listing::of(vec![ended]))];
        for (what, l) in lists {
            for name in ["close", "open", "take", "stop", "terminate", "message", "find", "cycle_scope", "cycle_group"]
            {
                let mut st = State::default();
                let before = st.clone();
                let reply = super::on_action(&mut st, &l, "jobs", name);
                assert!(
                    matches!(reply, Ok(Some(_)) | Err(_)) || st != before,
                    "{name} on {what} did nothing and said nothing"
                );
            }
        }
    }

    #[test]
    fn a_key_that_cannot_apply_says_why() {
        let mut ended = row("old", "/a", AgentState::Idle, 1);
        ended.dormant = true;
        let l = Listing::of(vec![ended]);
        let mut st = State::default();
        for (key, what) in [("take", "open"), ("stop", "stop"), ("terminate", "end"), ("message", "message")] {
            assert_eq!(
                why(super::on_action(&mut st, &l, "jobs", key)),
                format!("No agent is running this session, so there is nothing to {what}: Enter opens it.")
            );
        }
        let empty = Listing::of(Vec::new());
        for key in ["open", "take", "stop", "terminate", "message"] {
            assert_eq!(why(super::on_action(&mut st, &empty, "jobs", key)), "No agent is listed.", "{key}");
        }
        assert_eq!(why(super::on_enter(&mut st, &empty)), "No agent is listed.");
        st.mode = Mode::Find("zzz".into());
        assert_eq!(why(super::on_enter(&mut st, &l)), "No agent matches the filter.");
        st.mode = Mode::Message { key: "a".into(), text: "  ".into() };
        assert_eq!(why(super::on_enter(&mut st, &l)), "Type a message first, or press Esc to cancel.");
        assert!(matches!(st.mode, Mode::Message { .. }), "the field stays for the message");
    }

    fn sample() -> Listing {
        let mut waiting = row("w", "/b", AgentState::NeedsYou, 1);
        waiting.waiting_since = Some(Instant::now());
        Listing::of(vec![
            row("a", "/b", AgentState::Running, 10),
            row("c", "/a", AgentState::Idle, 5),
            row("d", "/b", AgentState::Idle, 20),
            waiting,
            row("e", "/a", AgentState::NeedsYou, 2),
        ])
    }

    fn flat() -> Listing {
        let mut l = sample();
        l.shape.group = AgentGroup::None;
        l
    }

    fn grouped() -> Listing {
        let mut l = sample();
        l.shape.group = AgentGroup::Project;
        l
    }

    #[test]
    fn a_truncated_title_carries_its_full_text() {
        let long = "a title far longer than the column the list gives it, which the row cuts short";
        let mut r = row("a", "/b", AgentState::Idle, 1);
        r.title = long.into();
        let l = Listing::of(vec![r.clone()]);
        let t = crate::theme::Theme::build(0);
        let c = ViewCtx { t: &t, focused: true, dimmed: false, hints: None };
        let wide = crate::ux::press::tests::tips_of(|| drop(table_row(&c, &l, &r, widths(&l), false, None, None)));
        assert!(wide.iter().any(|s| s == long), "table row: {wide:?}");
        let narrow = crate::ux::press::tests::tips_of(|| drop(narrow_row(&c, &l, &r, false, None, None)));
        assert!(narrow.iter().any(|s| s == long), "narrow row: {narrow:?}");
    }

    /// A session's PR set as the service reads it: a stack of three whose middle PR is the session's own.
    fn stack_mark() -> PrMark {
        use crate::views::pr::tests::summary;
        use mu_front::github::{PrState, SessionPrs};
        let prs = vec![
            summary(212, "a", "main", PrState::Open),
            summary(214, "b", "a", PrState::Open),
            summary(215, "c", "b", PrState::Draft),
        ];
        PrMark::of(&SessionPrs::new(prs)).expect("a mark")
    }

    #[test]
    fn a_card_says_its_pr_in_the_glyphs_tooltip_and_the_cards_without_one_keep_the_slot() {
        let mut with = row("a", "/b", AgentState::Idle, 2);
        with.pr = Some(stack_mark());
        let without = row("b", "/b", AgentState::Idle, 1);
        let l = Listing::of(vec![with.clone(), without.clone()]);
        assert!(l.has_prs());
        assert!(!Listing::of(vec![without.clone()]).has_prs(), "no card has a glyph: no slot");
        let t = crate::theme::Theme::build(0);
        let c = ViewCtx { t: &t, focused: true, dimmed: false, hints: None };
        let tips = crate::ux::press::tests::tips_of(|| drop(narrow_row(&c, &l, &with, false, None, None)));
        let tip = tips.iter().find(|s| s.contains("Stack of")).expect("the glyph has a tooltip");
        assert!(tip.starts_with("#"), "{tip}");
        assert!(tip.contains("Stack of 3: #212, #214, #215"), "{tip}");
        let bare = crate::ux::press::tests::tips_of(|| drop(narrow_row(&c, &l, &without, false, None, None)));
        assert!(bare.iter().all(|s| !s.contains("Stack of")), "{bare:?}");
    }

    #[test]
    fn a_card_leaves_out_only_the_status_its_section_heading_says() {
        let status = |state, group| status_text(&row("a", "/p", state, 1), group);
        for group in [AgentGroup::State, AgentGroup::Project, AgentGroup::None] {
            let headed = group == AgentGroup::State;
            assert_eq!(status(AgentState::Running, group), (!headed).then(|| "Working".into()), "{group:?}");
            assert_eq!(status(AgentState::NeedsYou, group), (!headed).then(|| "Needs you".into()), "{group:?}");
            assert_eq!(status(AgentState::Idle, group), Some("4m".into()), "{group:?}");
        }
        let mut ended = row("a", "/p", AgentState::Idle, 1);
        ended.archived = true;
        ended.cost = "$0.41".into();
        assert_eq!(status_text(&ended, AgentGroup::State), Some("4m · $0.41".into()));
    }

    #[test]
    fn a_state_comes_from_waiting_running_and_how_an_agent_exited() {
        assert_eq!(state_of(true, true, None), AgentState::NeedsYou, "a request outranks a running turn");
        assert_eq!(state_of(false, true, None), AgentState::Running);
        assert_eq!(state_of(false, false, None), AgentState::Idle);
        assert_eq!(state_of(false, false, Some(true)), AgentState::Finished);
        assert_eq!(state_of(true, false, Some(false)), AgentState::Failed);
    }

    #[test]
    fn default_listing_splits_rows_by_session_state() {
        let mut ended = row("r", "/a", AgentState::Idle, 100);
        ended.archived = true;
        let mut l = sample();
        l.rows.push(ended);
        let heads: Vec<(&str, HeadKind, usize)> = l
            .items("")
            .into_iter()
            .filter_map(|i| match i {
                Item::Head { label, kind, count, .. } => Some((label, kind, count)),
                _ => None,
            })
            .collect();
        assert_eq!(
            heads,
            [
                ("Needs you", HeadKind::NeedsYou, 2),
                ("Idle", HeadKind::Idle, 2),
                ("Working", HeadKind::Working, 1),
                ("Archived", HeadKind::Archived, 1),
            ]
        );
        assert_eq!(keys(&l.shown("")), ["e", "w", "d", "c", "a", "r"]);
    }

    #[test]
    fn state_groups_list_needs_you_then_idle_then_working_each_newest_activity_first() {
        let l = Listing::of(vec![
            row("run-old", "/p", AgentState::Running, 20),
            row("idle-old", "/p", AgentState::Idle, 10),
            row("run-new", "/p", AgentState::Running, 100),
            row("idle-new", "/p", AgentState::Idle, 90),
            row("wait-old", "/p", AgentState::NeedsYou, 5),
            row("wait-new", "/p", AgentState::NeedsYou, 70),
        ]);
        assert_eq!(keys(&l.shown("")), ["wait-new", "wait-old", "idle-new", "idle-old", "run-new", "run-old"]);
    }

    #[test]
    fn working_section_keeps_order_when_last_activity_changes() {
        let mut earlier = row("earlier", "/p", AgentState::Running, 100);
        earlier.began = 10;
        let mut later = row("later", "/p", AgentState::Running, 200);
        later.began = 50;
        let before = Listing::of(vec![earlier.clone(), later.clone()]);
        assert_eq!(keys(&before.shown("")), ["later", "earlier"]);

        earlier.started = 900;
        let after = Listing::of(vec![earlier, later]);
        assert_eq!(keys(&after.shown("")), ["later", "earlier"]);
    }

    #[test]
    fn the_flat_list_is_one_list_newest_activity_first_with_no_headings() {
        let l = flat();
        assert_eq!(keys(&l.shown("")), ["d", "a", "c", "e", "w"], "a waiting agent is not pinned");
        assert!(l.items("").iter().all(|i| matches!(i, Item::Row(_))), "no headings, no More row");
    }

    #[test]
    fn an_ended_session_is_a_row_like_any_other_that_only_opens() {
        let mut ended = row("old", "/a", AgentState::Idle, 15);
        ended.archived = true;
        ended.dormant = true;
        let mut l =
            Listing::of(vec![row("live", "/a", AgentState::Idle, 10), ended, row("newer", "/b", AgentState::Idle, 20)]);
        l.shape.group = AgentGroup::None;
        assert_eq!(keys(&l.shown("")), ["newer", "live", "old"], "ended sessions sit at the bottom");
        let mut st = State { at: 2, ..State::default() };
        assert_eq!(on_action(&mut st, &l, "jobs", "open"), Some(Outcome::Open("old".into())), "Enter resumes it");
        for key in ["take", "stop", "terminate", "message"] {
            assert_eq!(on_action(&mut st, &l, "jobs", key), None, "{key}");
            assert_eq!(st.mode, Mode::Plain, "an ended session has no agent to {key}");
        }
    }

    #[test]
    fn equal_activity_keeps_a_stable_order_by_key() {
        let l = Listing::of(vec![row("b", "/p", AgentState::Idle, 5), row("a", "/p", AgentState::Idle, 5)]);
        assert_eq!(keys(&l.shown("")), ["a", "b"]);
    }

    #[test]
    fn folder_names_are_the_last_component_and_gain_parents_only_to_tell_projects_apart() {
        let l = Listing::of(vec![
            row("1", "~/code/private/mu", AgentState::Idle, 4),
            row("2", "~/code/work/mu", AgentState::Idle, 3),
            row("3", "~/code/private/brewery", AgentState::Idle, 2),
            row("4", "~", AgentState::Idle, 1),
            row("5", "/srv/mu", AgentState::Idle, 0),
        ]);
        assert_eq!(l.label("~/code/private/mu"), "private/mu");
        assert_eq!(l.label("~/code/work/mu"), "work/mu");
        assert_eq!(l.label("/srv/mu"), "srv/mu");
        assert_eq!(l.label("~/code/private/brewery"), "brewery");
        assert_eq!(l.label("~"), "~");
    }

    #[test]
    fn grouped_rows_sit_under_their_folders_ordered_by_their_newest_row() {
        let l = grouped();
        let heads: Vec<(&str, usize)> = l
            .items("")
            .into_iter()
            .filter_map(|i| match i {
                Item::Head { key, count, .. } => Some((key, count)),
                _ => None,
            })
            .collect();
        assert_eq!(heads, [("/b", 3), ("/a", 2)], "{heads:?}");
        assert_eq!(keys(&l.shown("")), ["d", "a", "w", "c", "e"]);
    }

    #[test]
    fn a_folded_folder_keeps_its_heading_and_its_rows_count_for_nothing() {
        let mut l = grouped();
        l.shape.folded.insert("/a".into());
        assert_eq!(keys(&l.shown("")), ["d", "a", "w"], "/a's own rows are hidden");
        let heads: Vec<_> = l
            .items("")
            .into_iter()
            .filter_map(|i| match i {
                Item::Head { key, folded, count, .. } => Some((key, folded, count)),
                _ => None,
            })
            .collect();
        assert_eq!(heads, [("/b", false, 3), ("/a", true, 2)]);
        assert_eq!(keys(&l.shown("title c")), ["c"], "a search finds a folded project's rows");
    }

    #[test]
    fn a_folder_lists_its_first_rows_then_show_more_when_grouped_only() {
        let mut l = Listing::of(vec![
            row("x", "/a", AgentState::Idle, 30),
            row("y", "/a", AgentState::Idle, 20),
            row("p", "/a", AgentState::Idle, 10),
            row("q", "/a", AgentState::Idle, 5),
        ]);
        l.shape.group = AgentGroup::None;
        l.shape.project_rows = 3;
        assert_eq!(keys(&l.shown("")), ["x", "y", "p", "q"], "a flat list is not cut");
        l.shape.group = AgentGroup::Project;
        assert_eq!(keys(&l.shown("")), ["x", "y", "p"]);
        assert_eq!(l.items("").last(), Some(&Item::More { group: "/a", hidden: 1 }));
        l.shape.more.insert("/a".into());
        assert_eq!(keys(&l.shown("")), ["x", "y", "p", "q"]);
        assert_eq!(l.items("").last(), Some(&Item::More { group: "/a", hidden: 0 }), "it then shows fewer");
        l.shape.project_rows = 4;
        assert!(!l.items("").iter().any(|i| matches!(i, Item::More { .. })), "no cut, no row");
    }

    #[test]
    fn a_rows_place_among_the_columns_children_counts_headings_and_the_field_under_a_row() {
        let l = grouped();
        // /b, d, a, w, /a, c, e
        let mut st = State::default();
        assert_eq!(row_children(&l, &st, false), [1, 2, 3, 5, 6]);
        assert_eq!(row_children(&l, &st, true), [2, 3, 4, 6, 7], "after the table's header row");
        st.mode = Mode::Message { key: "d".into(), text: String::new() };
        assert_eq!(row_children(&l, &st, false), [1, 3, 4, 6, 7], "d's message field is a child of its own");
        assert_eq!(row_children(&flat(), &State::default(), false), [0, 1, 2, 3, 4], "flat: no headings");
    }

    #[test]
    fn find_holds_a_row_by_its_title_host_or_project_ignoring_case() {
        let l = flat();
        assert_eq!(keys(&l.shown("TITLE D")), ["d"]);
        assert_eq!(keys(&l.shown("/a")), ["c", "e"]);
        assert!(l.shown("nothing here").is_empty());
    }

    #[test]
    fn a_selection_past_the_end_of_a_shrunk_list_still_marks_the_last_row() {
        assert_eq!(selected_at(&State { at: 9, ..State::default() }, 3), 2);
        assert_eq!(selected_at(&State::default(), 0), 0);
    }

    #[test]
    fn the_selection_moves_within_the_shown_rows_and_opens_the_one_it_is_on() {
        let l = flat();
        let mut st = State::default();
        assert_eq!(on_action(&mut st, &l, "jobs", "down"), None);
        assert_eq!(on_action(&mut st, &l, "jobs", "bottom"), None);
        assert_eq!(st.at, 4);
        assert_eq!(on_action(&mut st, &l, "jobs", "open"), Some(Outcome::Open("w".into())));
        assert_eq!(on_action(&mut st, &l, "jobs", "up"), None);
        assert_eq!(on_action(&mut st, &l, "jobs", "take"), Some(Outcome::Open("e".into())));
        assert_eq!(on_action(&mut st, &l, "jobs", "stop"), Some(Outcome::Cancel("e".into())));
        assert_eq!(on_action(&mut st, &l, "jobs", "close"), Some(Outcome::Close));
        assert_eq!(on_action(&mut st, &l, "jobs", "cycle_scope"), Some(Outcome::CycleScope));
        assert_eq!(on_action(&mut st, &l, "jobs", "switch_tab"), Some(Outcome::CycleScope));
        assert_eq!(on_action(&mut st, &l, "jobs", "cycle_group"), Some(Outcome::CycleGroup));
        assert_eq!(on_action(&mut st, &l, "window", "down"), None, "other contexts are not the list's");
    }

    #[test]
    fn a_find_query_narrows_the_selection_and_clears_with_cancel() {
        let l = flat();
        let mut st = State::default();
        on_action(&mut st, &l, "jobs", "find");
        set_text(&mut st, "/a");
        assert_eq!(st.mode, Mode::Find("/a".into()));
        assert_eq!(on_enter(&mut st, &l), Some(Outcome::Open("c".into())), "Enter opens the first shown row");
        set_text(&mut st, "/");
        assert_eq!(st.mode, Mode::Find("/".into()));
        on_action(&mut st, &l, "jobs_input", "cancel");
        assert_eq!(st.mode, Mode::Plain);
    }

    #[test]
    fn a_message_is_sent_on_enter_and_an_empty_one_is_not() {
        let l = flat();
        let mut st = State::default();
        on_action(&mut st, &l, "jobs", "down");
        on_action(&mut st, &l, "jobs", "message");
        assert_eq!(st.mode, Mode::Message { key: "a".into(), text: String::new() });
        assert_eq!(on_enter(&mut st, &l), None, "nothing typed sends nothing");
        on_action(&mut st, &l, "jobs", "message");
        set_text(&mut st, "retry this");
        assert_eq!(on_enter(&mut st, &l), Some(Outcome::Message { key: "a".into(), text: "retry this".into() }));
        assert_eq!(st.mode, Mode::Plain);
    }

    #[test]
    fn a_cards_status_is_working_needs_you_or_its_age_and_spend() {
        assert_eq!(facts("2d", "$0.41"), "2d · $0.41");
        assert_eq!(facts("2d", ""), "2d", "no spend, no separator");
        assert_eq!(facts("", ""), "");
    }

    #[test]
    fn an_empty_listing_has_nothing_to_show_and_no_key_opens_anything() {
        let l = Listing::of(Vec::new());
        assert!(l.is_empty());
        let mut st = State::default();
        assert_eq!(on_action(&mut st, &l, "jobs", "open"), None);
        assert_eq!(on_enter(&mut st, &l), None);
    }

    #[test]
    fn focused_index_tracks_the_focused_row_across_order_and_filter() {
        let mut l = Listing::of(vec![
            row("a", "/p", AgentState::Idle, 30),
            row("b", "/p", AgentState::Idle, 20),
            row("c", "/p", AgentState::Idle, 10),
        ]);
        let st = State::default();
        assert_eq!(l.focused_index(&st), None);
        l.focused = Some("b".into());
        assert_eq!(l.focused_index(&st), Some(1));
        let filtered = State { at: 0, mode: Mode::Find("title c".into()) };
        assert_eq!(l.focused_index(&filtered), None);
        l.focused = Some("c".into());
        assert_eq!(l.focused_index(&filtered), Some(0));
    }

    #[gpui::test]
    fn bottom_pinned_sections_sit_at_the_bottom_when_spare_space_exists(cx: &mut gpui::TestAppContext) {
        struct Host {
            listing: Listing,
            state: State,
            wide: bool,
            height: f32,
            scroll: PinnedScroll,
        }
        impl gpui::Render for Host {
            fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
                let t = Theme::build(0);
                let ctx = ViewCtx { t: &t, focused: true, dimmed: false, hints: None };
                let weak = cx.entity().downgrade();
                let on_resize: OnResize = Rc::new(move |_, cx| {
                    let _ = weak.update(cx, |_, cx| cx.notify());
                });
                let extras = Extras { scroll: Some(&self.scroll), on_resize: Some(&on_resize), ..Extras::default() };
                div().w(gpui::px(760.0)).h(gpui::px(self.height)).child(view(
                    &ctx,
                    self.wide,
                    &self.listing,
                    &self.state,
                    None,
                    None,
                    &extras,
                ))
            }
        }
        let draw_settled = |vcx: &mut gpui::VisualTestContext| {
            vcx.update(|window, cx| window.draw(cx).clear(cx));
            vcx.run_until_parked();
            vcx.update(|window, cx| window.draw(cx).clear(cx));
        };
        let make = |group: AgentGroup| {
            let mut arch = row("arch", "/a", AgentState::Idle, 5);
            arch.archived = true;
            let mut l = Listing::of(vec![
                row("wait", "/a", AgentState::NeedsYou, 40),
                row("idle", "/a", AgentState::Idle, 30),
                row("work", "/a", AgentState::Running, 20),
                arch,
            ]);
            l.shape.group = group;
            l
        };

        for (wide, group, label, gap_after) in [
            (false, AgentGroup::State, "narrow state", 3usize),
            (true, AgentGroup::State, "wide state", 4usize),
            (false, AgentGroup::Project, "narrow project", 3usize),
            (true, AgentGroup::Project, "wide project", 4usize),
        ] {
            let listing = make(group);
            let scroll = PinnedScroll::new();
            let (_, vcx) = cx.add_window_view(|_, _| Host {
                listing,
                state: State::default(),
                wide,
                height: 900.0,
                scroll: scroll.clone(),
            });
            draw_settled(vcx);
            let kids = scroll.children_bounds();
            let view_bounds = scroll.bounds();
            let top_last = kids[gap_after];
            let bottom_first = kids[gap_after + 1];
            let last = *kids.last().expect("last child");
            assert!(
                bottom_first.top() - top_last.bottom() > gpui::px(200.0),
                "{label}: expected spare-space gap between top and bottom sections, got top_last={top_last:?} bottom_first={bottom_first:?} view={view_bounds:?}"
            );
            assert!(
                last.bottom() <= view_bounds.bottom() + gpui::px(1.0)
                    && view_bounds.bottom() - last.bottom() < gpui::px(40.0),
                "{label}: expected last child pinned inside bottom of {view_bounds:?}, got last={last:?}"
            );
        }

        // When only Working and Archived exist (no Needs you / Idle), both still pin to the bottom.
        let mut arch = row("arch", "/a", AgentState::Idle, 5);
        arch.archived = true;
        let mut working_only = Listing::of(vec![row("work", "/a", AgentState::Running, 20), arch]);
        working_only.shape.group = AgentGroup::State;
        let scroll = PinnedScroll::new();
        let (_, vcx) = cx.add_window_view(|_, _| Host {
            listing: working_only,
            state: State::default(),
            wide: false,
            height: 900.0,
            scroll: scroll.clone(),
        });
        draw_settled(vcx);
        let kids = scroll.children_bounds();
        let view_bounds = scroll.bounds();
        let first = kids[0];
        let last = *kids.last().expect("last child");
        assert!(
            first.top() - view_bounds.top() > gpui::px(400.0),
            "working-only: expected Working pushed down from top of {view_bounds:?}, got first={first:?}"
        );
        assert!(
            last.bottom() <= view_bounds.bottom() + gpui::px(1.0)
                && view_bounds.bottom() - last.bottom() < gpui::px(40.0),
            "working-only: expected Archived pinned inside bottom of {view_bounds:?}, got last={last:?}"
        );

        // Overflowing content scrolls cleanly and moving selection to the bottom reveals the last row.
        let many: Vec<Row> = (0..18)
            .map(|i| {
                let mut r =
                    row(&format!("r{i}"), "/a", if i < 12 { AgentState::Idle } else { AgentState::Running }, 100 - i);
                if i >= 15 {
                    r.archived = true;
                }
                r
            })
            .collect();
        let mut overflow = Listing::of(many);
        overflow.shape.group = AgentGroup::State;
        let scroll = PinnedScroll::new();
        let (host, vcx) = cx.add_window_view(|_, _| Host {
            listing: overflow,
            state: State::default(),
            wide: false,
            height: 300.0,
            scroll: scroll.clone(),
        });
        draw_settled(vcx);
        assert!(
            scroll.max_offset().y > gpui::px(100.0),
            "overflowing list must remain scrollable, got max_offset={:?}",
            scroll.max_offset()
        );
        host.update(vcx, |h, cx| {
            let last_idx = h.listing.shown("").len() - 1;
            h.state.at = last_idx;
            cx.notify();
        });
        draw_settled(vcx);
        let kids = scroll.children_bounds();
        let view_bounds = scroll.bounds();
        let last = *kids.last().expect("last child");
        assert!(
            last.top() >= view_bounds.top() - gpui::px(1.0) && last.bottom() <= view_bounds.bottom() + gpui::px(1.0),
            "selecting the last row must scroll it into view {view_bounds:?}, got last={last:?}"
        );
    }
}
