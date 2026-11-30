//! The agent list (wireframes 5a): the agents this app can open, local and on other machines, grouped by project
//! under a pinned "Needs You" group. In a bar it is a list, as a tile a table. The keys are the TUI's `jobs`
//! context, and its text fields (find, message) read `jobs_input`. `on_action` and `on_enter` turn keys into an
//! `Outcome` for the shell, which owns the connections; the list itself holds only the selection and the field.
use super::{Icon, ViewCtx, dim, icon, meta, row, row_fg, row_state_icon, separator, shortcut, small, text_field, ui};
use crate::theme::{Theme, metrics, ty};
use gpui::prelude::*;
use gpui::{AnyElement, App, Div, Window, div, px};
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
}

/// A project's rows, by name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Group {
    pub name: String,
    pub rows: Vec<Row>,
}

/// The list as it is shown: "Needs You" first, then the projects by name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Listing {
    pub needs: Vec<Row>,
    pub groups: Vec<Group>,
}

/// A part of the list that has a heading: "Needs You", or a project.
struct Section<'a> {
    head: &'a str,
    folder: bool,
    rows: Vec<&'a Row>,
}

impl Listing {
    /// Splits and orders `rows`: a waiting agent is in "Needs You" (the one waiting longest first), the rest by
    /// project, and each project's agents newest first.
    pub fn of(rows: Vec<Row>) -> Listing {
        let (mut needs, rest): (Vec<Row>, Vec<Row>) =
            rows.into_iter().partition(|r| r.state == super::AgentState::NeedsYou);
        needs.sort_by_key(|r| (r.waiting_since.is_none(), r.waiting_since, std::cmp::Reverse(r.started)));
        let mut groups: Vec<Group> = Vec::new();
        for r in rest {
            match groups.iter_mut().find(|g| g.name == r.project) {
                Some(g) => g.rows.push(r),
                None => groups.push(Group { name: r.project.clone(), rows: vec![r] }),
            }
        }
        groups.sort_by(|a, b| a.name.cmp(&b.name));
        for g in &mut groups {
            g.rows.sort_by_key(|r| std::cmp::Reverse(r.started));
        }
        Listing { needs, groups }
    }

    pub fn is_empty(&self) -> bool {
        self.needs.is_empty() && self.groups.is_empty()
    }

    /// The rows the list shows, in order, of those that `query` holds.
    pub fn shown(&self, query: &str) -> Vec<&Row> {
        self.sections(query).into_iter().flat_map(|s| s.rows).collect()
    }

    fn sections(&self, query: &str) -> Vec<Section<'_>> {
        let mut out = Vec::new();
        let needs = held(&self.needs, query);
        if !needs.is_empty() {
            out.push(Section { head: "Needs You", folder: false, rows: needs });
        }
        for g in &self.groups {
            let rows = held(&g.rows, query);
            if !rows.is_empty() {
                out.push(Section { head: &g.name, folder: true, rows });
            }
        }
        out
    }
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
}

/// The key of the selected row among `shown`, clamped to the list.
fn selected(st: &mut State, shown: &[&Row]) -> Option<String> {
    st.at = st.at.min(shown.len().saturating_sub(1));
    shown.get(st.at).map(|r| r.key.clone())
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
        ("jobs", "take") => return selected(st, &shown).map(Outcome::Take),
        ("jobs", "stop") => return selected(st, &shown).map(Outcome::Cancel),
        ("jobs", "terminate") => {
            if let Some(key) = selected(st, &shown) {
                st.mode = Mode::Confirm(key);
            }
        }
        ("jobs", "message") => {
            if let Some(key) = selected(st, &shown) {
                st.mode = Mode::Message { key, text: String::new() };
            }
        }
        ("jobs", "find") => st.mode = Mode::Find(String::new()),
        ("jobs_input", "cancel") => st.mode = Mode::Plain,
        ("jobs_input", "backspace") => edit(st, |s| {
            s.pop();
        }),
        ("jobs_input", "clear") => edit(st, |s| s.clear()),
        ("jobs_input", "delete_word_back") => edit(st, |s| {
            let kept = s.trim_end().len();
            let cut =
                s[..kept].char_indices().rev().find(|(_, c)| c.is_whitespace()).map_or(0, |(i, c)| i + c.len_utf8());
            s.truncate(cut);
        }),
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

/// Typed text: into the find query or the message. Any other key cancels a confirmation, which is the caller's
/// to decide (see `Mode::Confirm`); typed text there cancels it.
pub fn on_text(st: &mut State, s: &str) {
    match &mut st.mode {
        Mode::Find(q) => {
            q.push_str(s);
            st.at = 0;
        }
        Mode::Message { text, .. } => text.push_str(s),
        Mode::Plain => {}
        Mode::Confirm(_) => st.mode = Mode::Plain,
    }
}

/// Esc, or any key that is not `y` while a confirmation waits: back to the list.
pub fn cancel_confirm(st: &mut State) {
    if let Mode::Confirm(_) = st.mode {
        st.mode = Mode::Plain;
    }
}

/// Edits the text of the find query or the message.
fn edit(st: &mut State, f: impl FnOnce(&mut String)) {
    match &mut st.mode {
        Mode::Find(q) => {
            f(q);
            st.at = 0;
        }
        Mode::Message { text, .. } => f(text),
        _ => {}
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

pub fn view(c: &ViewCtx, wide: bool, listing: &Listing, st: &State, pick: Option<&Pick>) -> AnyElement {
    if listing.is_empty() {
        // An empty list shows nothing, not even its find field (the owner's empty-state rule).
        return dim(c, div().size_full()).into_any_element();
    }
    if wide { wide_view(c, listing, st, pick) } else { narrow_view(c, listing, st, pick) }
}

fn div_col() -> Div {
    div().flex().flex_col()
}

fn scroll_col(id: &'static str) -> gpui::Stateful<Div> {
    div_col().id(id).flex_1().min_h_0().overflow_y_scroll()
}

fn group_label(t: &Theme, folder: bool, text: &str) -> Div {
    small(t)
        .flex()
        .items_center()
        .gap(px(metrics::GRID))
        .font_weight(ty::SUBHEADLINE.emphasized)
        .px(px(metrics::GRID))
        .pt(px(metrics::STACK))
        .pb(px(metrics::GRID))
        .when(folder, |d| d.child(icon(Icon::Folder, ty::SUBHEADLINE, t.secondary)))
        .child(text.to_string())
}

/// The text under the selected row while it has a message or a confirmation: the field, or the question.
fn under(c: &ViewCtx, st: &State, r: &Row) -> Option<Div> {
    let t = c.t;
    match &st.mode {
        Mode::Message { key, text } if *key == r.key => Some(
            div_col()
                .flex_none()
                .gap(px(metrics::GRID))
                .px(px(metrics::GRID))
                .pb(px(metrics::GRID))
                .child(text_field(t, text, &format!("Message {}…", r.title), true, false))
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

fn narrow_view(c: &ViewCtx, listing: &Listing, st: &State, pick: Option<&Pick>) -> AnyElement {
    let t = c.t;
    let q = query(&st.mode);
    let mut body = div_col().flex_none();
    let mut at = 0;
    for s in listing.sections(q) {
        body = body.child(group_label(t, s.folder, s.head));
        for r in s.rows {
            let sel = at == st.at;
            body = body.child(pickable(narrow_row(c, r, sel), at, pick)).children(under(c, st, r));
            at += 1;
        }
    }
    let find = text_field(t, q, "Find", matches!(st.mode, Mode::Find(_)), false);
    let root = div_col()
        .size_full()
        .child(div_col().flex_none().p(px(metrics::PAD)).child(find))
        .child(scroll_col("agents-scroll").px(px(metrics::PAD)).pb(px(metrics::PAD)).child(body));
    dim(c, root).into_any_element()
}

/// A row in the bar: the state icon and title, then a meta line (host, age, cost).
fn narrow_row(c: &ViewCtx, r: &Row, selected: bool) -> Div {
    let t = c.t;
    let (sel, foc) = (selected, c.focused);
    let title = ui(t).truncate().text_color(row_fg(t, sel, foc, t.label)).child(r.title.clone());
    // Age and cost never truncate; the host gives way.
    let detail = meta(t)
        .flex()
        .min_w_0()
        .text_color(row_fg(t, sel, foc, t.secondary))
        .child(div().min_w_0().truncate().child(r.host.clone()))
        .child(div().flex_none().whitespace_nowrap().child(facts(&r.ran, &r.cost)));
    row(t, sel, foc)
        .items_start()
        .py(px(metrics::GRID))
        .child(row_state_icon(t, r.state, ty::BODY, sel, foc))
        .child(div_col().flex_1().min_w_0().child(title).child(detail))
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
    let em = |i: usize| n[i] as f32 * ty::SUBHEADLINE.size;
    Widths { host: em(0), attached: em(1), ran: em(2), cost: em(3) }
}

fn wide_view(c: &ViewCtx, listing: &Listing, st: &State, pick: Option<&Pick>) -> AnyElement {
    let t = c.t;
    let q = query(&st.mode);
    let count = listing.needs.len() + listing.groups.iter().map(|g| g.rows.len()).sum::<usize>();
    let w = widths(listing);
    let top = div()
        .flex()
        .items_center()
        .gap(px(metrics::STACK))
        .p(px(metrics::PAD))
        .child(text_field(t, q, "Find", matches!(st.mode, Mode::Find(_)), false).flex_1().min_w_0())
        .child(small(t).flex_none().child(format!("{count} agents")));

    let mut body = div_col().flex_none().child(header_row(t, w));
    let mut at = 0;
    for s in listing.sections(q) {
        body = body.child(group_label(t, s.folder, s.head));
        for r in s.rows {
            let sel = at == st.at;
            body = body.child(pickable(table_row(c, r, w, sel), at, pick)).children(under(c, st, r));
            at += 1;
        }
    }
    let body = scroll_col("agents-table-scroll").px(px(metrics::PAD)).pb(px(metrics::PAD)).child(body);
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
    let label = row_fg(t, sel, foc, t.label);
    let muted = row_fg(t, sel, foc, t.secondary);
    row(t, sel, foc)
        .gap(px(metrics::COLUMN))
        .child(
            title_cell()
                .child(row_state_icon(t, r.state, ty::BODY, sel, foc))
                .child(ui(t).min_w_0().truncate().text_color(label).child(r.title.clone())),
        )
        .child(cell(small(t).text_color(muted), w.host).child(r.host.clone()))
        .child(cell(small(t).text_color(muted), w.attached).child(r.attached.clone()))
        .child(cell(small(t).text_color(muted), w.ran).text_right().child(r.ran.clone()))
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
        on_text(&mut st, "/a");
        assert_eq!(st.mode, Mode::Find("/a".into()));
        assert_eq!(on_enter(&mut st, &l), Some(Outcome::Open("e".into())), "Enter opens the first shown row");
        on_action(&mut st, &l, "jobs_input", "backspace");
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
        on_text(&mut st, "try the");
        on_action(&mut st, &l, "jobs_input", "delete_word_back");
        on_text(&mut st, "retry this");
        assert_eq!(on_enter(&mut st, &l), Some(Outcome::Message { key: "e".into(), text: "try retry this".into() }));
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
        on_text(&mut st, "n");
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
