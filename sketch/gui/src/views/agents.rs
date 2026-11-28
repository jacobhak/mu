//! The agent list: narrow (in a bar, like a sidebar) and wide (as a table in a tile). `c.wide` selects the table. Its
//! modes are the keys' states: `n` puts a message field under the selected row, `/` filters the rows by a query.
use super::palette::key_hint;
use super::{Icon, ViewCtx, dim, icon, meta, prose, row, row_fg, row_state_icon, separator, small, text_field, ui};
use crate::data::{AgentRow, AgentState, RecentRow};
use crate::theme::{Theme, metrics, ty};
use gpui::prelude::*;
use gpui::{AnyElement, Div, div, px};

const HEADERS: [&str; 6] = ["Kind", "Host", "Branch", "Attached", "Ran", "Cost"];

/// The list's state set by a key: none, a message field under the selected row, or a find query that filters the
/// rows. The jobs view takes the same type: a finished job's result (`Diff`) or a running job's port (`Forwarded`),
/// by the job's index.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ListMode {
    #[default]
    Plain,
    Message,
    Find(&'static str),
    Diff(usize),
    Forwarded(usize),
}

pub fn view_mode(c: &ViewCtx, mode: ListMode) -> AnyElement {
    if c.wide { wide(c, mode) } else { narrow(c, mode) }
}

fn div_col() -> Div {
    div().flex().flex_col()
}

fn shell_col(c: &ViewCtx, id: &'static str) -> gpui::Stateful<Div> {
    div_col().id((id, c.session)).flex_1().min_h_0().overflow_y_scroll()
}

fn count(rows: &[AgentRow]) -> usize {
    rows.iter().map(|r| 1 + count(&r.subs)).sum()
}

/// A session waiting for the user says so on its kind, as the TUI does.
fn kind_label(r: &AgentRow) -> String {
    if r.state == AgentState::NeedsYou { format!("{} waiting", r.kind) } else { r.kind.to_string() }
}

/// The query a mode filters by; empty when it does not.
fn query(mode: ListMode) -> &'static str {
    match mode {
        ListMode::Find(q) => q,
        _ => "",
    }
}

/// Whether `title` holds the query, ignoring case; an empty query holds everything.
fn hit(title: &str, q: &str) -> bool {
    q.is_empty() || title.to_lowercase().contains(&q.to_lowercase())
}

/// A row shows when its title or a subagent's holds the query, so a match keeps its parent in the list.
fn shows(r: &AgentRow, q: &str) -> bool {
    hit(r.title, q) || r.subs.iter().any(|s| hit(s.title, q))
}

/// The message field under the selected row, in `Message` mode.
fn message_below(c: &ViewCtx, r: &AgentRow, mode: ListMode) -> Option<Div> {
    (r.current && mode == ListMode::Message).then(|| {
        let t = c.t;
        div_col()
            .flex_none()
            .gap(px(metrics::GRID))
            .px(px(metrics::GRID))
            .pb(px(metrics::GRID))
            .child(text_field(t, "", &format!("Message {}…", r.title), true, false))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(metrics::STACK))
                    .child(key_hint(t, "Enter", "Send"))
                    .child(key_hint(t, "Esc", "Cancel")),
            )
    })
}

/// The find field: its query with a caret while it takes the keys, or "Find" when nothing is typed.
fn find_field(t: &Theme, q: &str, focused: bool) -> Div {
    let typed = if q.is_empty() { small(t).child("Find") } else { prose(t).truncate().child(q.to_string()) };
    let caret = div().flex_none().w(px(metrics::DIVIDER)).h(px(ty::BODY.line)).bg(t.accent);
    div()
        .flex()
        .items_center()
        .gap(px(metrics::GRID))
        .h(px(metrics::CONTROL_H))
        .px(px(metrics::PAD))
        .rounded(px(metrics::capsule(metrics::CONTROL_H)))
        .bg(t.fill)
        .child(icon(Icon::Search, ty::SUBHEADLINE, t.tertiary))
        .child(div().flex().items_center().flex_1().min_w_0().child(typed).when(focused, |d| d.child(caret)))
}

fn group_label(t: &Theme, mark: Option<Icon>, text: &'static str) -> Div {
    small(t)
        .flex()
        .items_center()
        .gap(px(metrics::GRID))
        .font_weight(ty::SUBHEADLINE.emphasized)
        .px(px(metrics::GRID))
        .pt(px(metrics::STACK))
        .pb(px(metrics::GRID))
        .when_some(mark, |d, m| d.child(icon(m, ty::SUBHEADLINE, t.secondary)))
        .child(text)
}

/// The first table column: the state icon, then the title, which takes the rest of the width.
fn title_cell(indent: bool) -> Div {
    div().flex().items_center().gap(px(metrics::GRID)).flex_1().min_w_0().when(indent, |d| d.pl(px(metrics::INDENT)))
}

fn cell(d: Div, w: f32) -> Div {
    d.w(px(w)).flex_none().truncate()
}

// ---------------------------------------------------------------- narrow

fn narrow(c: &ViewCtx, mode: ListMode) -> AnyElement {
    let t = c.t;
    let q = query(mode);
    let mut body = div_col().flex_none();
    let needs: Vec<&AgentRow> = c.data.needs_you.iter().filter(|r| shows(r, q)).collect();
    if !needs.is_empty() {
        body = body.child(group_label(t, None, "Needs You"));
        for r in needs {
            body = body.child(narrow_row(c, r, false)).children(message_below(c, r, mode));
        }
    }
    for g in &c.data.groups {
        let rows: Vec<&AgentRow> = g.rows.iter().filter(|r| shows(r, q)).collect();
        let recent: Vec<&RecentRow> = g.recent.iter().filter(|r| hit(r.title, q)).collect();
        if rows.is_empty() && recent.is_empty() {
            continue;
        }
        body = body.child(group_label(t, Some(Icon::Folder), g.name));
        for r in rows {
            body = body.child(narrow_row(c, r, false)).children(message_below(c, r, mode));
            for s in r.subs.iter().filter(|s| hit(s.title, q)) {
                body = body.child(narrow_row(c, s, true));
            }
        }
        if !recent.is_empty() {
            body = body.child(group_label(t, None, "Recent"));
            for r in recent {
                body = body.child(narrow_recent(c, r));
            }
        }
    }
    // An empty list shows nothing, the find field included (the owner's empty-state rule).
    let empty = c.data.needs_you.is_empty() && c.data.groups.is_empty();
    let root = div_col()
        .size_full()
        .when(!empty, |d| {
            d.child(div_col().flex_none().p(px(metrics::PAD)).child(find_field(
                t,
                q,
                matches!(mode, ListMode::Find(_)),
            )))
        })
        .child(shell_col(c, "agents-scroll").px(px(metrics::PAD)).pb(px(metrics::PAD)).child(body));
    dim(c, root).into_any_element()
}

/// An agent in the bar: the state icon and title, then a meta line (kind, host, branch, age, cost).
fn narrow_row(c: &ViewCtx, r: &AgentRow, indent: bool) -> Div {
    let t = c.t;
    let (sel, foc) = (r.current, c.focused);
    let title = ui(t).truncate().text_color(row_fg(t, sel, foc, t.label)).child(r.title);
    // Age and cost never truncate; the host and branch give way.
    let where_ = format!("{} · {} · {}", kind_label(r), r.host, r.branch);
    let detail = meta(t)
        .flex()
        .min_w_0()
        .text_color(row_fg(t, sel, foc, t.secondary))
        .child(div().min_w_0().truncate().child(where_))
        .child(div().flex_none().whitespace_nowrap().child(format!(" · {} · {}", r.ran, r.cost)));
    row(t, sel, foc)
        .items_start()
        .py(px(metrics::GRID))
        .child(row_state_icon(t, r.state, ty::BODY, sel, foc).when(indent, |d| d.ml(px(metrics::INDENT))))
        .child(div_col().flex_1().min_w_0().child(title).child(detail))
}

fn narrow_recent(c: &ViewCtx, r: &RecentRow) -> Div {
    let t = c.t;
    row(t, false, c.focused)
        .child(ui(t).flex_1().min_w_0().truncate().text_color(t.secondary).child(r.title))
        .child(small(t).flex_none().text_color(t.tertiary).child(r.cost))
        .child(small(t).flex_none().text_color(t.tertiary).child(r.age))
}

// ---------------------------------------------------------------- wide

/// Each column's width: its widest cell (or header) in characters, at the small style's size.
#[derive(Clone, Copy)]
struct Widths {
    kind: f32,
    host: f32,
    branch: f32,
    attached: f32,
    ran: f32,
    cost: f32,
}

fn measure(n: &mut [usize; 6], r: &AgentRow) {
    let cells = [
        kind_label(r).chars().count(),
        r.host.chars().count(),
        r.branch.chars().count(),
        r.attached.chars().count(),
        r.ran.chars().count(),
        r.cost.chars().count(),
    ];
    for (w, k) in n.iter_mut().zip(cells) {
        *w = (*w).max(k);
    }
    for s in &r.subs {
        measure(n, s);
    }
}

fn widths(c: &ViewCtx) -> Widths {
    let mut n = [0usize; 6];
    for (w, h) in n.iter_mut().zip(HEADERS) {
        *w = h.chars().count();
    }
    for r in c.data.needs_you.iter().chain(c.data.groups.iter().flat_map(|g| g.rows.iter())) {
        measure(&mut n, r);
    }
    for g in &c.data.groups {
        for r in &g.recent {
            n[5] = n[5].max(r.cost.chars().count());
        }
    }
    let em = |i: usize| n[i] as f32 * ty::SUBHEADLINE.size;
    Widths { kind: em(0), host: em(1), branch: em(2), attached: em(3), ran: em(4), cost: em(5) }
}

fn wide(c: &ViewCtx, mode: ListMode) -> AnyElement {
    let t = c.t;
    let q = query(mode);
    let total = count(&c.data.needs_you) + c.data.groups.iter().map(|g| count(&g.rows)).sum::<usize>();
    let w = widths(c);
    let top = div()
        .flex()
        .items_center()
        .gap(px(metrics::STACK))
        .p(px(metrics::PAD))
        .child(find_field(t, q, matches!(mode, ListMode::Find(_))).flex_1().min_w_0())
        .child(small(t).flex().items_center().gap(px(metrics::GRID)).flex_none().child("Group: project").child(icon(
            Icon::ChevronDown,
            ty::SUBHEADLINE,
            t.tertiary,
        )))
        .child(small(t).flex_none().child(format!("{total} live")));

    let mut body = div_col().flex_none().child(header_row(t, w));
    let mut n = 0usize;
    let needs: Vec<&AgentRow> = c.data.needs_you.iter().filter(|r| shows(r, q)).collect();
    if !needs.is_empty() {
        body = body.child(group_label(t, None, "Needs You"));
        for r in needs {
            body = body.child(table_row(c, r, w, false, n % 2 == 1));
            n += 1;
            body = body.children(message_below(c, r, mode));
        }
    }
    for g in &c.data.groups {
        let rows: Vec<&AgentRow> = g.rows.iter().filter(|r| shows(r, q)).collect();
        let recent: Vec<&RecentRow> = g.recent.iter().filter(|r| hit(r.title, q)).collect();
        if rows.is_empty() && recent.is_empty() {
            continue;
        }
        body = body.child(group_label(t, Some(Icon::Folder), g.name));
        for r in rows {
            body = body.child(table_row(c, r, w, false, n % 2 == 1));
            n += 1;
            body = body.children(message_below(c, r, mode));
            for s in r.subs.iter().filter(|s| hit(s.title, q)) {
                body = body.child(table_row(c, s, w, true, n % 2 == 1));
                n += 1;
            }
        }
        if !recent.is_empty() {
            body = body.child(group_label(t, None, "Recent"));
            for r in recent {
                body = body.child(table_recent(c, r, w, n % 2 == 1));
                n += 1;
            }
        }
    }

    let body = shell_col(c, "agents-table-scroll").px(px(metrics::PAD)).pb(px(metrics::PAD)).child(body);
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
        .child(key_hint(t, "S-s", "Terminate"))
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
        .child(
            title_cell(false).child(div().w(px(ty::BODY.line)).flex_none()).child(small(t).truncate().child("Title")),
        )
        .child(cell(small(t), w.kind).child("Kind"))
        .child(cell(small(t), w.host).child("Host"))
        .child(cell(small(t), w.branch).child("Branch"))
        .child(cell(small(t), w.attached).child("Attached"))
        .child(cell(small(t), w.ran).text_right().child("Ran"))
        .child(cell(small(t), w.cost).text_right().child("Cost"))
}

fn table_row(c: &ViewCtx, r: &AgentRow, w: Widths, indent: bool, odd: bool) -> Div {
    let t = c.t;
    let (sel, foc) = (r.current, c.focused);
    let label = row_fg(t, sel, foc, t.label);
    let muted = row_fg(t, sel, foc, t.secondary);
    row(t, sel, foc)
        .gap(px(metrics::COLUMN))
        .when(odd && !sel, |d| d.bg(t.fill_faint))
        .child(
            title_cell(indent)
                .child(row_state_icon(t, r.state, ty::BODY, sel, foc))
                .child(ui(t).min_w_0().truncate().text_color(label).child(r.title)),
        )
        .child(cell(small(t).text_color(muted), w.kind).child(kind_label(r)))
        .child(cell(small(t).text_color(muted), w.host).child(r.host))
        .child(cell(small(t).text_color(muted), w.branch).child(r.branch))
        .child(cell(small(t).text_color(muted), w.attached).child(r.attached))
        .child(cell(small(t).text_color(muted), w.ran).text_right().child(r.ran))
        .child(cell(small(t).text_color(muted), w.cost).text_right().child(r.cost))
}

fn table_recent(c: &ViewCtx, r: &RecentRow, w: Widths, odd: bool) -> Div {
    let t = c.t;
    row(t, false, c.focused)
        .gap(px(metrics::COLUMN))
        .when(odd, |d| d.bg(t.fill_faint))
        .child(
            title_cell(false)
                .child(div().w(px(ty::BODY.line)).flex_none())
                .child(ui(t).flex_1().min_w_0().truncate().text_color(t.secondary).child(r.title))
                .child(small(t).flex_none().text_color(t.tertiary).child(format!("ended {} ago", r.age))),
        )
        .child(cell(small(t), w.kind))
        .child(cell(small(t), w.host))
        .child(cell(small(t), w.branch))
        .child(cell(small(t), w.attached))
        .child(cell(small(t), w.ran))
        .child(cell(small(t).text_color(t.tertiary), w.cost).text_right().child(r.cost))
}
