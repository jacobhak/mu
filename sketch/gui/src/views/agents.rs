//! The agent list: narrow (in a bar, like a sidebar) and wide (as a table in a tile). `c.wide` selects the table.
use super::{Icon, ViewCtx, dim, icon, meta, row, row_fg, row_state_icon, small, ui};
use crate::data::{AgentRow, AgentState, RecentRow};
use crate::theme::{Theme, metrics, ty};
use gpui::prelude::*;
use gpui::{AnyElement, Div, div, px};

const HEADERS: [&str; 6] = ["Kind", "Host", "Branch", "Attached", "Ran", "Cost"];

pub fn view(c: &ViewCtx) -> AnyElement {
    if c.wide { wide(c) } else { narrow(c) }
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

fn find_field(t: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(metrics::GRID))
        .h(px(metrics::CONTROL_H))
        .px(px(metrics::PAD))
        .rounded(px(metrics::capsule(metrics::CONTROL_H)))
        .bg(t.fill)
        .child(icon(Icon::Search, ty::SUBHEADLINE, t.tertiary))
        .child(small(t).child("Find"))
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

fn narrow(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    let mut body = div_col().flex_none();
    if !c.data.needs_you.is_empty() {
        body = body.child(group_label(t, None, "Needs You"));
        for r in &c.data.needs_you {
            body = body.child(narrow_row(c, r, false));
        }
    }
    for g in &c.data.groups {
        body = body.child(group_label(t, Some(Icon::Folder), g.name));
        for r in &g.rows {
            body = body.child(narrow_row(c, r, false));
            for s in &r.subs {
                body = body.child(narrow_row(c, s, true));
            }
        }
        if !g.recent.is_empty() {
            body = body.child(group_label(t, None, "Recent"));
            for r in &g.recent {
                body = body.child(narrow_recent(c, r));
            }
        }
    }
    // An empty list shows nothing, the find field included (the owner's empty-state rule).
    let empty = c.data.needs_you.is_empty() && c.data.groups.is_empty();
    let root = div_col()
        .size_full()
        .when(!empty, |d| d.child(div_col().flex_none().p(px(metrics::PAD)).child(find_field(t))))
        .child(shell_col(c, "agents-scroll").px(px(metrics::PAD)).pb(px(metrics::PAD)).child(body));
    dim(c, root).into_any_element()
}

/// An agent in the bar: the state icon and title, then a meta line (kind, host, branch, age, cost).
fn narrow_row(c: &ViewCtx, r: &AgentRow, indent: bool) -> Div {
    let t = c.t;
    let (sel, foc) = (r.current, c.focused);
    let title = ui(t).truncate().text_color(row_fg(t, sel, foc, t.label)).child(r.title);
    let line = format!("{} · {} · {} · {} · {}", kind_label(r), r.host, r.branch, r.ran, r.cost);
    let detail = meta(t).truncate().text_color(row_fg(t, sel, foc, t.secondary)).child(line);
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

fn wide(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    let total = count(&c.data.needs_you) + c.data.groups.iter().map(|g| count(&g.rows)).sum::<usize>();
    let w = widths(c);
    let top = div()
        .flex()
        .items_center()
        .gap(px(metrics::STACK))
        .p(px(metrics::PAD))
        .child(find_field(t).flex_1().min_w_0())
        .child(small(t).flex().items_center().gap(px(metrics::GRID)).flex_none().child("Group: project").child(icon(
            Icon::ChevronDown,
            ty::SUBHEADLINE,
            t.tertiary,
        )))
        .child(small(t).flex_none().child(format!("{total} live")));

    let mut body = div_col().flex_none().child(header_row(t, w));
    let mut n = 0usize;
    if !c.data.needs_you.is_empty() {
        body = body.child(group_label(t, None, "Needs You"));
        for r in &c.data.needs_you {
            body = body.child(table_row(c, r, w, false, n % 2 == 1));
            n += 1;
        }
    }
    for g in &c.data.groups {
        body = body.child(group_label(t, Some(Icon::Folder), g.name));
        for r in &g.rows {
            body = body.child(table_row(c, r, w, false, n % 2 == 1));
            n += 1;
            for s in &r.subs {
                body = body.child(table_row(c, s, w, true, n % 2 == 1));
                n += 1;
            }
        }
        if !g.recent.is_empty() {
            body = body.child(group_label(t, None, "Recent"));
            for r in &g.recent {
                body = body.child(table_recent(c, r, w, n % 2 == 1));
                n += 1;
            }
        }
    }

    let body = shell_col(c, "agents-table-scroll").px(px(metrics::PAD)).pb(px(metrics::PAD)).child(body);
    dim(c, div_col().size_full().child(top).child(body)).into_any_element()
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
