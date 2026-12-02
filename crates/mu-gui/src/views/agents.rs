//! The agent list (wireframes 5a): the agents this app can open, local and on other machines, grouped by project
//! under a pinned "Needs You" group. In a bar it is a list, as a tile a table. The keys are the TUI's `jobs`
//! context, and its text fields (find, message) read `jobs_input`. `on_action` and `on_enter` turn keys into an
//! `Outcome` for the shell, which owns the connections; the list itself holds only the selection and the field.
use super::line::Line;
use super::{
    Icon, ViewCtx, dim, icon, meta, row, row_fg, row_state_icon, scroll_list, separator, shortcut, small, text_field,
    ui,
};
use crate::theme::{Theme, metrics, ty};
use gpui::prelude::*;
use gpui::{AnyElement, App, Div, Entity, Window, div, px};
use std::collections::BTreeSet;
use std::rc::Rc;
use std::time::Instant;

/// One row: an agent the app can open, local or on another machine.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// What the outcomes name the row by: the agent's id, or `host/id` for a row of another machine.
    pub key: String,
    pub title: String,
    pub host: String,
    /// Who is attached (the host of the connection that controls the agent), or `—`.
    pub attached: String,
    /// How long the agent has run, as the list prints it (`4m`, `2h`, `1d`).
    pub ran: String,
    /// The agent's spend (`$0.41`), or empty when it is not known.
    pub cost: String,
    pub state: super::AgentState,
    /// The project the row is grouped under: its working directory.
    pub project: String,
    /// Unix seconds when the agent started; a group lists its newest first.
    pub started: i64,
    /// When a request began to wait on the user: the oldest one leads "Needs You".
    pub waiting_since: Option<Instant>,
    /// A session that ended, listed under its project's "Recent": `key` names its file, `started` is when it was
    /// last written and `ran` how long ago. Opening it resumes it in a new agent.
    pub recent: bool,
}

/// A project's rows, by name, and under them the sessions that ended lately.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Group {
    pub name: String,
    pub rows: Vec<Row>,
    pub recent: Vec<Row>,
}

/// The list as it is shown: "Needs You" first, then the projects by name, drawn in `shape`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Listing {
    pub needs: Vec<Row>,
    pub groups: Vec<Group>,
    pub shape: Shape,
}

/// How the list draws beyond its rows: the projects folded away, those whose "Show more" is open, and how many
/// agents a project lists before that row (0: all of them). A search shows every row it holds, folded or not.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shape {
    pub folded: BTreeSet<String>,
    pub more: BTreeSet<String>,
    pub project_rows: usize,
}

/// One line of the list, in the order it is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Item<'a> {
    /// "Needs You", "Recent", or a project's heading, which folds; `count` is how many rows a folded one holds.
    Head {
        text: &'a str,
        project: bool,
        folded: bool,
        count: usize,
    },
    Row(&'a Row),
    /// The row under a project cut at `Shape::project_rows`: `hidden` more to show, or 0 once they are (it then
    /// shows fewer).
    More {
        project: &'a str,
        hidden: usize,
    },
}

/// A click on a project's heading or on its "Show more" row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Head {
    Fold(String),
    More(String),
}

impl Listing {
    /// Splits and orders `rows`: a waiting agent is in "Needs You" (the one waiting longest first), the rest by
    /// project, and each project's agents newest first, then its ended sessions (newest first) as "Recent".
    pub fn of(rows: Vec<Row>) -> Listing {
        let (mut needs, rest): (Vec<Row>, Vec<Row>) =
            rows.into_iter().partition(|r| r.state == super::AgentState::NeedsYou);
        needs.sort_by_key(|r| (r.waiting_since.is_none(), r.waiting_since, std::cmp::Reverse(r.started)));
        let mut groups: Vec<Group> = Vec::new();
        for r in rest {
            let g = match groups.iter().position(|g| g.name == r.project) {
                Some(i) => &mut groups[i],
                None => {
                    groups.push(Group { name: r.project.clone(), ..Group::default() });
                    groups.last_mut().expect("just pushed")
                }
            };
            if r.recent { g.recent.push(r) } else { g.rows.push(r) }
        }
        groups.sort_by(|a, b| a.name.cmp(&b.name));
        for g in &mut groups {
            g.rows.sort_by_key(|r| std::cmp::Reverse(r.started));
            g.recent.sort_by_key(|r| std::cmp::Reverse(r.started));
        }
        Listing { needs, groups, shape: Shape::default() }
    }

    pub fn is_empty(&self) -> bool {
        self.needs.is_empty() && self.groups.is_empty()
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
        let searching = !query.is_empty();
        let mut out = Vec::new();
        let needs = held(&self.needs, query);
        if !needs.is_empty() {
            out.push(Item::Head { text: "Needs You", project: false, folded: false, count: needs.len() });
            out.extend(needs.into_iter().map(Item::Row));
        }
        for g in &self.groups {
            let rows = held(&g.rows, query);
            let recent = held(&g.recent, query);
            let total = rows.len() + recent.len();
            // A project with only ended sessions still has its heading.
            if total == 0 {
                continue;
            }
            let folded = !searching && self.shape.folded.contains(&g.name);
            out.push(Item::Head { text: &g.name, project: true, folded, count: total });
            if folded {
                continue;
            }
            let cut = self.shape.project_rows;
            let open = searching || self.shape.more.contains(&g.name);
            let limit = if cut == 0 || open { total } else { cut.min(total) };
            let live = rows.len().min(limit);
            let ended = (limit - live).min(recent.len());
            out.extend(rows[..live].iter().copied().map(Item::Row));
            if ended > 0 {
                out.push(Item::Head { text: "Recent", project: false, folded: false, count: ended });
                out.extend(recent[..ended].iter().copied().map(Item::Row));
            }
            if !searching && cut > 0 && total > cut {
                out.push(Item::More { project: &g.name, hidden: total - limit });
            }
        }
        out
    }
}

/// What the list's scrolling column holds, in order: each item, and under the row a message or a confirmation is
/// for, its field or question.
enum Child<'a> {
    Item(Item<'a>),
    Under(&'a Row),
}

fn children<'a>(listing: &'a Listing, st: &State) -> Vec<Child<'a>> {
    let mut out = Vec::new();
    for item in listing.items(query(&st.mode)) {
        out.push(Child::Item(item));
        if let Item::Row(r) = item
            && matches!(&st.mode, Mode::Message { key, .. } | Mode::Confirm(key) if *key == r.key)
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
    /// `S`: terminate the row `key` once `y` says so.
    Confirm(String),
}

/// What a key asks the shell to do. The list changes nothing on its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The tile closes (`q`, Esc).
    Close,
    /// Enter: the agent opens as an observer, in the focused tile, or in the tile that already shows it.
    Open(String),
    /// `t`: the agent is taken over.
    Take(String),
    /// `s`: the agent's turn stops.
    Cancel(String),
    /// `S` and `y`: the agent is terminated.
    Terminate(String),
    /// Enter in the message field: the text goes to the agent (sending it asks to take control).
    Message { key: String, text: String },
    /// A click on a project's heading (it folds) or on its "Show more" row.
    Head(Head),
}

/// The key of the selected row among `shown`, clamped to the list.
fn selected(st: &mut State, shown: &[&Row]) -> Option<String> {
    st.at = st.at.min(shown.len().saturating_sub(1));
    shown.get(st.at).map(|r| r.key.clone())
}

/// `selected`, for a key that acts on a running agent: an ended session has none to act on.
fn selected_live(st: &mut State, shown: &[&Row]) -> Option<String> {
    st.at = st.at.min(shown.len().saturating_sub(1));
    shown.get(st.at).filter(|r| !r.recent).map(|r| r.key.clone())
}

/// The query a mode filters by; empty when it does not.
fn query(mode: &Mode) -> &str {
    match mode {
        Mode::Find(q) => q,
        _ => "",
    }
}

/// The keys of the `jobs` context (the list), `jobs_input` (its fields) and `jobs_confirm`, by the action names
/// `keymap/jobs.rs` gives them. `None` for any other action, or one that asks nothing of the shell.
pub fn on_action(st: &mut State, listing: &Listing, ctx: &str, name: &str) -> Option<Outcome> {
    let q = query(&st.mode).to_string();
    let shown = listing.shown(&q);
    let last = shown.len().saturating_sub(1);
    match (ctx, name) {
        ("jobs", "close") => return Some(Outcome::Close),
        ("jobs", "down") => st.at = (st.at + 1).min(last),
        ("jobs", "up") => st.at = st.at.saturating_sub(1),
        ("jobs", "top") => st.at = 0,
        ("jobs", "bottom") => st.at = last,
        ("jobs", "page_down") => st.at = (st.at + PAGE).min(last),
        ("jobs", "page_up") => st.at = st.at.saturating_sub(PAGE),
        ("jobs", "open") => return selected(st, &shown).map(Outcome::Open),
        ("jobs", "take") => return selected_live(st, &shown).map(Outcome::Take),
        ("jobs", "stop") => return selected_live(st, &shown).map(Outcome::Cancel),
        ("jobs", "terminate") => {
            if let Some(key) = selected_live(st, &shown) {
                st.mode = Mode::Confirm(key);
            }
        }
        ("jobs", "message") => {
            if let Some(key) = selected_live(st, &shown) {
                st.mode = Mode::Message { key, text: String::new() };
            }
        }
        ("jobs", "find") => st.mode = Mode::Find(String::new()),
        ("jobs_input", "cancel") => st.mode = Mode::Plain,
        ("jobs_confirm", "confirm") => {
            if let Mode::Confirm(key) = std::mem::take(&mut st.mode) {
                return Some(Outcome::Terminate(key));
            }
        }
        _ => {}
    }
    None
}

/// Enter: a message is sent, else the selected row opens. A confirmation takes any key but `y` as a no.
pub fn on_enter(st: &mut State, listing: &Listing) -> Option<Outcome> {
    match std::mem::take(&mut st.mode) {
        Mode::Message { key, text } => (!text.trim().is_empty()).then_some(Outcome::Message { key, text }),
        Mode::Confirm(_) => None,
        mode @ (Mode::Plain | Mode::Find(_)) => {
            st.mode = mode;
            let q = query(&st.mode).to_string();
            selected(st, &listing.shown(&q)).map(Outcome::Open)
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
        Mode::Plain | Mode::Confirm(_) => {}
    }
}

/// Esc, or any key that is not `y` while a confirmation waits: back to the list.
pub fn cancel_confirm(st: &mut State) {
    if let Mode::Confirm(_) = st.mode {
        st.mode = Mode::Plain;
    }
}

/// How many rows a page moves the selection.
const PAGE: usize = 10;

/// What a click on a row calls: the row's place among the rows shown.
pub type Pick = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// A row that a click picks (`pick`); a list drawn with none (a scene) is not clickable.
fn pickable(row: Div, at: usize, pick: Option<&Pick>) -> AnyElement {
    let Some(pick) = pick else { return row.into_any_element() };
    let pick = pick.clone();
    row.id(("agent-row", at))
        .cursor_pointer()
        .on_click(move |_, window, cx| pick(at, window, cx))
        .debug_selector(move || format!("agent-row-{at}"))
        .into_any_element()
}

/// What the list draws besides its rows: what a click on a heading or a "Show more" row does, and the rows the
/// agent number keys reach now, in their order (each drawn with its number).
#[derive(Default)]
pub struct Extras<'a> {
    pub head: Option<&'a OnHead>,
    pub numbers: &'a [String],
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
    if listing.is_empty() {
        // An empty list shows nothing, not even its find field (the owner's empty-state rule).
        return dim(c, div().size_full()).into_any_element();
    }
    if wide { wide_view(c, listing, st, pick, line, extras) } else { narrow_view(c, listing, st, pick, line, extras) }
}

fn div_col() -> Div {
    div().flex().flex_col()
}

/// The list's column: it takes the height left, scrolls, and follows the selected child.
fn scroll_rows(id: &'static str, selected: Option<usize>) -> gpui::Stateful<Div> {
    scroll_list(id, selected).flex_1().min_h_0()
}

fn group_label(t: &Theme, folder: bool, text: &str) -> Div {
    small(t)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(metrics::GRID))
        .font_weight(ty::SUBHEADLINE.emphasized)
        .px(px(metrics::GRID))
        .pt(px(metrics::STACK))
        .pb(px(metrics::GRID))
        .when(folder, |d| d.child(icon(Icon::Folder, ty::SUBHEADLINE, t.secondary)))
        .child(text.to_string())
}

/// A heading: a project's folds on a click (its chevron says which way, and a folded one counts its rows).
fn heading(t: &Theme, item: Item, at: usize, on_head: Option<&OnHead>) -> AnyElement {
    let Item::Head { text, project, folded, count } = item else { return div().into_any_element() };
    if !project {
        return group_label(t, false, text).into_any_element();
    }
    let chevron = if folded { Icon::ChevronRight } else { Icon::ChevronDown };
    let label = group_label(t, true, text)
        .child(div().flex_1())
        .when(folded, |d| d.child(small(t).text_color(t.tertiary).child(count.to_string())))
        .child(icon(chevron, ty::SUBHEADLINE, t.tertiary));
    clickable(label, ("agent-head", at), Head::Fold(text.to_string()), on_head)
}

/// The row under a project cut at its limit: how many more it holds, or that they show.
fn more_row(t: &Theme, project: &str, hidden: usize, at: usize, on_head: Option<&OnHead>) -> AnyElement {
    let text = if hidden > 0 { format!("Show {hidden} more") } else { "Show fewer".to_string() };
    let row = small(t).flex().flex_none().items_center().px(px(metrics::GRID)).py(px(metrics::GRID)).child(text);
    clickable(row, ("agent-more", at), Head::More(project.to_string()), on_head)
}

fn clickable(d: Div, id: (&'static str, usize), head: Head, on_head: Option<&OnHead>) -> AnyElement {
    let Some(f) = on_head else { return d.into_any_element() };
    let f = f.clone();
    d.id(id).cursor_pointer().on_click(move |_, window, cx| f(head.clone(), window, cx)).into_any_element()
}

/// The number the agent keys reach a row by, drawn at its end while their modifier is held.
fn number(c: &ViewCtx, numbers: &[String], r: &Row, selected: bool) -> Option<Div> {
    let n = numbers.iter().position(|k| *k == r.key)?;
    let fg = row_fg(c.t, selected, c.focused, c.t.secondary);
    Some(shortcut(c.t, &(n + 1).to_string()).flex_none().text_color(fg))
}

/// The field of the mode that has one: the live one when the view has made it, else (a scene) a drawn one.
fn field(t: &Theme, line: Option<&Entity<Line>>, text: &str, placeholder: &str) -> AnyElement {
    match line {
        Some(line) => line.clone().into_any_element(),
        None => text_field(t, text, placeholder, true, false).into_any_element(),
    }
}

/// The text under the selected row while it has a message or a confirmation: the field, or the question.
fn under(c: &ViewCtx, st: &State, r: &Row, line: Option<&Entity<Line>>) -> Option<Div> {
    let t = c.t;
    match &st.mode {
        Mode::Message { key, text } if *key == r.key => Some(
            div_col()
                .flex_none()
                .gap(px(metrics::GRID))
                .px(px(metrics::GRID))
                .pb(px(metrics::GRID))
                .child(field(t, line, text, &format!("Message {}…", r.title)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(metrics::STACK))
                        .child(key_hint(t, "Enter", "Send"))
                        .child(key_hint(t, "Esc", "Cancel")),
                ),
        ),
        Mode::Confirm(key) if *key == r.key => Some(
            div()
                .flex_none()
                .px(px(metrics::GRID))
                .pb(px(metrics::GRID))
                .child(small(t).child(format!("Terminate {}? y confirms; any other key cancels.", r.title))),
        ),
        _ => None,
    }
}

/// A key and what it does: a named key as the menus draw it, a letter as it is typed (`s` stays lower case, `S`
/// upper), then its name in small print.
fn key_hint(t: &Theme, keys: &str, what: &str) -> Div {
    let key = match keys.chars().count() {
        1 => small(t).flex_none().child(keys.to_string()),
        _ => shortcut(t, keys),
    };
    div().flex().items_center().gap(px(metrics::GRID)).child(key).child(small(t).child(what.to_string()))
}

// ---------------------------------------------------------------- narrow

/// The scrolling column's children: the headings, the rows (each drawn by `row`), the "Show more" rows and the
/// fields under a row. Returns them with the index of the selected row's child.
fn body(
    c: &ViewCtx,
    listing: &Listing,
    st: &State,
    line: Option<&Entity<Line>>,
    extras: &Extras,
    row: impl Fn(&Row, bool) -> Div,
    pick: Option<&Pick>,
) -> (Vec<AnyElement>, Option<usize>) {
    let t = c.t;
    let mut out: Vec<AnyElement> = Vec::new();
    let mut shown = None;
    let mut at = 0;
    for (i, child) in children(listing, st).into_iter().enumerate() {
        let el = match child {
            Child::Item(h @ Item::Head { .. }) => heading(t, h, i, extras.head),
            Child::Item(Item::More { project, hidden }) => more_row(t, project, hidden, i, extras.head),
            Child::Item(Item::Row(r)) => {
                let sel = at == st.at;
                if sel {
                    shown = Some(out.len());
                }
                at += 1;
                pickable(row(r, sel).children(number(c, extras.numbers, r, sel)), at - 1, pick)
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
    let (rows, shown) = body(c, listing, st, line, extras, |r, sel| narrow_row(c, r, sel), pick);
    let find = find_field(t, st, line);
    let root = div_col()
        .size_full()
        .child(div_col().flex_none().p(px(metrics::PAD)).child(find))
        .child(scroll_rows(NARROW_SCROLL, shown).px(px(metrics::PAD)).pb(px(metrics::PAD)).children(rows));
    dim(c, root).into_any_element()
}

/// A row in the bar: the state icon and title, then a meta line (host, age, cost).
fn narrow_row(c: &ViewCtx, r: &Row, selected: bool) -> Div {
    let t = c.t;
    let (sel, foc) = (selected, c.focused);
    // An ended session is muted and has no state: it is not running anywhere.
    let shade = if r.recent { t.secondary } else { t.label };
    let title = ui(t).truncate().text_color(row_fg(t, sel, foc, shade)).child(r.title.clone());
    // Age and cost never truncate; the host gives way.
    let detail = meta(t).flex().min_w_0().text_color(row_fg(t, sel, foc, t.secondary)).map(|d| {
        if r.recent {
            d.child(div().min_w_0().truncate().child(format!("ended {} ago", r.ran)))
        } else {
            d.child(div().min_w_0().truncate().child(r.host.clone()))
                .child(div().flex_none().whitespace_nowrap().child(facts(&r.ran, &r.cost)))
        }
    });
    row(t, sel, foc)
        .items_start()
        .py(px(metrics::GRID))
        .child(lead(t, r, sel, foc))
        .child(div_col().flex_1().min_w_0().child(title).child(detail))
}

/// A row's leading mark: its state icon, or the same room left empty for an ended session.
fn lead(t: &Theme, r: &Row, sel: bool, foc: bool) -> AnyElement {
    if r.recent {
        div().flex_none().size(px(ty::BODY.line)).into_any_element()
    } else {
        row_state_icon(t, r.state, ty::BODY, sel, foc).into_any_element()
    }
}

/// `· 4m · $0.41`, the parts that are known.
fn facts(ran: &str, cost: &str) -> String {
    [ran, cost].iter().filter(|s| !s.is_empty()).map(|s| format!(" · {s}")).collect()
}

// ---------------------------------------------------------------- wide

/// Each column's width: its widest cell (or header) in characters, at the small style's size.
#[derive(Clone, Copy)]
struct Widths {
    host: f32,
    attached: f32,
    ran: f32,
    cost: f32,
}

const HEADERS: [&str; 4] = ["Host", "Attached", "Ran", "Cost"];

fn widths(listing: &Listing) -> Widths {
    let mut n = [0usize; 4];
    for (w, h) in n.iter_mut().zip(HEADERS) {
        *w = h.chars().count();
    }
    let all = listing.needs.iter().chain(listing.groups.iter().flat_map(|g| g.rows.iter()));
    for r in all {
        let cells = [r.host.chars().count(), r.attached.chars().count(), r.ran.chars().count(), r.cost.chars().count()];
        for (w, k) in n.iter_mut().zip(cells) {
            *w = (*w).max(k);
        }
    }
    // An ended session says when it ended in the host's cell.
    for r in listing.groups.iter().flat_map(|g| g.recent.iter()) {
        n[0] = n[0].max(format!("ended {} ago", r.ran).chars().count());
    }
    let em = |i: usize| n[i] as f32 * ty::SUBHEADLINE.size;
    Widths { host: em(0), attached: em(1), ran: em(2), cost: em(3) }
}

/// The find field: the live one while `/` is on, else the drawn empty one.
fn find_field(t: &Theme, st: &State, line: Option<&Entity<Line>>) -> AnyElement {
    match &st.mode {
        Mode::Find(q) => field(t, line, q, "Find"),
        _ => text_field(t, "", "Find", false, false).into_any_element(),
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
    let count = listing.needs.len() + listing.groups.iter().map(|g| g.rows.len()).sum::<usize>();
    let w = widths(listing);
    let top = div()
        .flex()
        .items_center()
        .gap(px(metrics::STACK))
        .p(px(metrics::PAD))
        .child(div().flex_1().min_w_0().child(find_field(t, st, line)))
        .child(small(t).flex_none().child(format!("{count} agents")));

    let (rows, shown) = body(c, listing, st, line, extras, |r, sel| table_row(c, r, w, sel), pick);
    // The header row is the column's first child.
    let body = scroll_rows(WIDE_SCROLL, shown.map(|s| s + 1))
        .px(px(metrics::PAD))
        .pb(px(metrics::PAD))
        .child(header_row(t, w))
        .children(rows);
    let footer = div()
        .flex_none()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(metrics::STACK))
        .px(px(metrics::PAD))
        .py(px(metrics::GRID))
        .child(key_hint(t, "Enter", "Open"))
        .child(key_hint(t, "n", "Message"))
        .child(key_hint(t, "s", "Stop"))
        .child(key_hint(t, "S", "Terminate"))
        .child(key_hint(t, "t", "Take"))
        .child(key_hint(t, "/", "Find"));
    dim(c, div_col().size_full().child(top).child(body).child(separator(t)).child(footer)).into_any_element()
}

fn header_row(t: &Theme, w: Widths) -> Div {
    small(t)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(metrics::COLUMN))
        .min_h(px(metrics::ROW_H))
        .px(px(metrics::GRID))
        .child(title_cell().child(div().w(px(ty::BODY.line)).flex_none()).child(small(t).truncate().child("Title")))
        .child(cell(small(t), w.host).child("Host"))
        .child(cell(small(t), w.attached).child("Attached"))
        .child(cell(small(t), w.ran).text_right().child("Ran"))
        .child(cell(small(t), w.cost).text_right().child("Cost"))
}

fn table_row(c: &ViewCtx, r: &Row, w: Widths, selected: bool) -> Div {
    let t = c.t;
    let (sel, foc) = (selected, c.focused);
    let muted = row_fg(t, sel, foc, t.secondary);
    let label = row_fg(t, sel, foc, if r.recent { t.secondary } else { t.label });
    // An ended session: when it ended, in the host's cell, and nothing else.
    let host = if r.recent { format!("ended {} ago", r.ran) } else { r.host.clone() };
    let (attached, ran) = if r.recent { (String::new(), String::new()) } else { (r.attached.clone(), r.ran.clone()) };
    row(t, sel, foc)
        .gap(px(metrics::COLUMN))
        .child(
            title_cell()
                .child(lead(t, r, sel, foc))
                .child(ui(t).min_w_0().truncate().text_color(label).child(r.title.clone())),
        )
        .child(cell(small(t).text_color(muted), w.host).child(host))
        .child(cell(small(t).text_color(muted), w.attached).child(attached))
        .child(cell(small(t).text_color(muted), w.ran).text_right().child(ran))
        .child(cell(small(t).text_color(muted), w.cost).text_right().child(r.cost.clone()))
}

/// The first column: the state icon, then the title, which takes the rest of the width.
fn title_cell() -> Div {
    div().flex().items_center().gap(px(metrics::GRID)).flex_1().min_w_0()
}

fn cell(d: Div, w: f32) -> Div {
    d.w(px(w)).flex_none().truncate()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::AgentState;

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
            waiting_since: None,
            recent: false,
        }
    }

    fn keys(rows: &[&Row]) -> Vec<String> {
        rows.iter().map(|r| r.key.clone()).collect()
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

    #[test]
    fn a_state_comes_from_waiting_running_and_how_an_agent_exited() {
        assert_eq!(state_of(true, true, None), AgentState::NeedsYou, "a request outranks a running turn");
        assert_eq!(state_of(false, true, None), AgentState::Running);
        assert_eq!(state_of(false, false, None), AgentState::Idle);
        assert_eq!(state_of(false, false, Some(true)), AgentState::Finished);
        assert_eq!(state_of(true, false, Some(false)), AgentState::Failed);
    }

    #[test]
    fn needs_you_leads_the_longest_wait_first_then_projects_by_name_newest_first() {
        let l = sample();
        assert_eq!(keys(&l.shown("")), ["w", "e", "c", "d", "a"]);
        assert_eq!(l.groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["/a", "/b"]);
    }

    #[test]
    fn ended_sessions_are_a_recent_group_under_their_project_that_only_opens() {
        let past = |key: &str, project: &str, started: i64| {
            let mut r = row(key, project, AgentState::Idle, started);
            r.recent = true;
            r
        };
        let l = Listing::of(vec![
            row("live", "/a", AgentState::Idle, 10),
            past("old", "/a", 1),
            past("new", "/a", 5),
            past("only", "/b", 3),
        ]);
        assert_eq!(keys(&l.shown("")), ["live", "new", "old", "only"], "a project's live agents, then its recent");
        let heads: Vec<(&str, bool)> = l
            .items("")
            .into_iter()
            .filter_map(|i| match i {
                Item::Head { text, project, .. } => Some((text, project)),
                _ => None,
            })
            .collect();
        assert_eq!(heads, [("/a", true), ("Recent", false), ("/b", true), ("Recent", false)], "{heads:?}");
        let mut st = State { at: 1, ..State::default() };
        assert_eq!(on_action(&mut st, &l, "jobs", "open"), Some(Outcome::Open("new".into())), "Enter resumes it");
        for key in ["take", "stop", "terminate", "message"] {
            assert_eq!(on_action(&mut st, &l, "jobs", key), None, "{key}");
            assert_eq!(st.mode, Mode::Plain, "an ended session has no agent to {key}");
        }
    }

    #[test]
    fn a_folded_project_keeps_its_heading_and_its_rows_count_for_nothing() {
        let mut l = sample();
        l.shape.folded.insert("/a".into());
        assert_eq!(keys(&l.shown("")), ["w", "e", "d", "a"], "/a's own rows are hidden");
        let heads: Vec<_> = l
            .items("")
            .into_iter()
            .filter_map(|i| match i {
                Item::Head { text, folded, count, .. } => Some((text, folded, count)),
                _ => None,
            })
            .collect();
        assert_eq!(heads, [("Needs You", false, 2), ("/a", true, 1), ("/b", false, 2)]);
        assert_eq!(keys(&l.shown("title c")), ["c"], "a search finds a folded project's rows");
    }

    #[test]
    fn a_project_lists_its_first_rows_then_show_more_and_its_ended_sessions_count_too() {
        let past = |key: &str, started: i64| {
            let mut r = row(key, "/a", AgentState::Idle, started);
            r.recent = true;
            r
        };
        let mut l = Listing::of(vec![
            row("x", "/a", AgentState::Idle, 30),
            row("y", "/a", AgentState::Idle, 20),
            past("p", 10),
            past("q", 5),
        ]);
        l.shape.project_rows = 3;
        assert_eq!(keys(&l.shown("")), ["x", "y", "p"]);
        assert_eq!(l.items("").last(), Some(&Item::More { project: "/a", hidden: 1 }));
        l.shape.more.insert("/a".into());
        assert_eq!(keys(&l.shown("")), ["x", "y", "p", "q"]);
        assert_eq!(l.items("").last(), Some(&Item::More { project: "/a", hidden: 0 }), "it then shows fewer");
        l.shape.project_rows = 4;
        assert!(!l.items("").iter().any(|i| matches!(i, Item::More { .. })), "no cut, no row");
    }

    #[test]
    fn a_rows_place_among_the_columns_children_counts_headings_and_the_field_under_a_row() {
        let l = sample();
        // Needs You, w, e, /a, c, /b, d, a
        let mut st = State::default();
        assert_eq!(row_children(&l, &st, false), [1, 2, 4, 6, 7]);
        assert_eq!(row_children(&l, &st, true), [2, 3, 5, 7, 8], "after the table's header row");
        st.mode = Mode::Message { key: "w".into(), text: String::new() };
        assert_eq!(row_children(&l, &st, false), [1, 3, 5, 7, 8], "w's message field is a child of its own");
    }

    #[test]
    fn find_holds_a_row_by_its_title_host_or_project_ignoring_case() {
        let l = sample();
        assert_eq!(keys(&l.shown("TITLE D")), ["d"]);
        assert_eq!(keys(&l.shown("/a")), ["e", "c"]);
        assert!(l.shown("nothing here").is_empty());
    }

    #[test]
    fn the_selection_moves_within_the_shown_rows_and_opens_the_one_it_is_on() {
        let l = sample();
        let mut st = State::default();
        assert_eq!(on_action(&mut st, &l, "jobs", "down"), None);
        assert_eq!(on_action(&mut st, &l, "jobs", "bottom"), None);
        assert_eq!(st.at, 4);
        assert_eq!(on_action(&mut st, &l, "jobs", "open"), Some(Outcome::Open("a".into())));
        assert_eq!(on_action(&mut st, &l, "jobs", "up"), None);
        assert_eq!(on_action(&mut st, &l, "jobs", "take"), Some(Outcome::Take("d".into())));
        assert_eq!(on_action(&mut st, &l, "jobs", "stop"), Some(Outcome::Cancel("d".into())));
        assert_eq!(on_action(&mut st, &l, "jobs", "close"), Some(Outcome::Close));
        assert_eq!(on_action(&mut st, &l, "window", "down"), None, "other contexts are not the list's");
    }

    #[test]
    fn a_find_query_narrows_the_selection_and_clears_with_cancel() {
        let l = sample();
        let mut st = State::default();
        on_action(&mut st, &l, "jobs", "find");
        set_text(&mut st, "/a");
        assert_eq!(st.mode, Mode::Find("/a".into()));
        assert_eq!(on_enter(&mut st, &l), Some(Outcome::Open("e".into())), "Enter opens the first shown row");
        set_text(&mut st, "/");
        assert_eq!(st.mode, Mode::Find("/".into()));
        on_action(&mut st, &l, "jobs_input", "cancel");
        assert_eq!(st.mode, Mode::Plain);
    }

    #[test]
    fn a_message_is_sent_on_enter_and_an_empty_one_is_not() {
        let l = sample();
        let mut st = State::default();
        on_action(&mut st, &l, "jobs", "down");
        on_action(&mut st, &l, "jobs", "message");
        assert_eq!(st.mode, Mode::Message { key: "e".into(), text: String::new() });
        assert_eq!(on_enter(&mut st, &l), None, "nothing typed sends nothing");
        on_action(&mut st, &l, "jobs", "message");
        set_text(&mut st, "retry this");
        assert_eq!(on_enter(&mut st, &l), Some(Outcome::Message { key: "e".into(), text: "retry this".into() }));
        assert_eq!(st.mode, Mode::Plain);
    }

    #[test]
    fn terminate_asks_first_and_only_y_terminates() {
        let l = sample();
        let mut st = State::default();
        assert_eq!(on_action(&mut st, &l, "jobs", "terminate"), None);
        assert_eq!(st.mode, Mode::Confirm("w".into()));
        assert_eq!(on_action(&mut st, &l, "jobs_confirm", "confirm"), Some(Outcome::Terminate("w".into())));
        on_action(&mut st, &l, "jobs", "terminate");
        cancel_confirm(&mut st);
        assert_eq!(st.mode, Mode::Plain, "any other key cancels");
    }

    #[test]
    fn an_empty_listing_has_nothing_to_show_and_no_key_opens_anything() {
        let l = Listing::of(Vec::new());
        assert!(l.is_empty());
        let mut st = State::default();
        assert_eq!(on_action(&mut st, &l, "jobs", "open"), None);
        assert_eq!(on_enter(&mut st, &l), None);
    }
}
