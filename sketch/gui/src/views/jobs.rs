//! The jobs view: running and finished jobs as a table, with the selected one's details below it. In a bar it is a
//! list with the same details. Its modes show a finished job's result (`d`) or a running job's forwarded port (`o`).
use super::agents::ListMode;
use super::palette::key_hint;
use super::{Icon, ViewCtx, card, diff, dim, icon, meta, mono, row, row_fg, separator, small, text, ui};
use crate::data::{JobRow, JobState};
use crate::theme::{Theme, metrics, ty};
use gpui::prelude::*;
use gpui::{AnyElement, Div, Hsla, div, px};

const HEADERS: [&str; 6] = ["Agent", "Tools", "Elapsed", "Cost", "Ports", "Last activity"];

/// The state icons: a running job spins in accent, a done one is ok, a failed one err, a cancelled one tertiary.
fn job_icon(t: &Theme, s: JobState) -> (Icon, Hsla) {
    match s {
        JobState::Running => (Icon::Loader, t.accent),
        JobState::Done => (Icon::CircleCheck, t.ok),
        JobState::Failed => (Icon::CircleX, t.err),
        JobState::Cancelled => (Icon::CircleSlash, t.tertiary),
    }
}

/// Where the job listens, as the TUI's jobs panel prints it after the cost.
fn port_list(j: &JobRow) -> String {
    j.ports.iter().map(|p| format!(":{p}")).collect::<Vec<_>>().join(" ")
}

fn cell(d: Div, w: f32) -> Div {
    d.w(px(w)).flex_none().truncate()
}

fn name_cell() -> Div {
    div().flex().items_center().gap(px(metrics::GRID)).flex_1().min_w_0()
}

/// Each column's width: its widest cell (or header) in characters, at the small style's size.
#[derive(Clone, Copy)]
struct Widths {
    agent: f32,
    tools: f32,
    elapsed: f32,
    cost: f32,
    ports: f32,
    last: f32,
}

fn widths(jobs: &[JobRow]) -> Widths {
    let mut n = [0usize; 6];
    for (w, h) in n.iter_mut().zip(HEADERS) {
        *w = h.chars().count();
    }
    for j in jobs {
        let cells = [
            j.agent.chars().count(),
            j.tools.to_string().chars().count(),
            j.elapsed.chars().count(),
            j.cost.chars().count(),
            port_list(j).chars().count(),
            j.last.chars().count(),
        ];
        for (w, k) in n.iter_mut().zip(cells) {
            *w = (*w).max(k);
        }
    }
    let em = |i: usize| n[i] as f32 * ty::SUBHEADLINE.size;
    Widths { agent: em(0), tools: em(1), elapsed: em(2), cost: em(3), ports: em(4), last: em(5) }
}

pub fn view_mode(c: &ViewCtx, mode: ListMode) -> AnyElement {
    if c.wide { wide(c, mode) } else { narrow(c, mode) }
}

/// The job the view selects: the mode's job, else the data's.
fn selected(c: &ViewCtx, mode: ListMode) -> usize {
    match mode {
        ListMode::Diff(i) | ListMode::Forwarded(i) => i,
        _ => c.data.job_selected,
    }
}

/// (running, finished) counts for the header.
fn counts(jobs: &[JobRow]) -> (usize, usize) {
    let running = jobs.iter().filter(|j| j.state == JobState::Running).count();
    (running, jobs.len() - running)
}

fn wide(c: &ViewCtx, mode: ListMode) -> AnyElement {
    let t = c.t;
    let d = c.data;
    let at = selected(c, mode);
    let (running, finished) = counts(&d.jobs);

    let header = div()
        .flex()
        .items_center()
        .gap(px(metrics::STACK))
        .p(px(metrics::PAD))
        .child(ui(t).flex_none().font_weight(ty::BODY.emphasized).child("Jobs"))
        .child(small(t).child(format!("{running} running · {finished} finished")));

    let w = widths(&d.jobs);
    let mut table = div().flex().flex_col().flex_none().px(px(metrics::PAD)).pb(px(metrics::PAD)).child(head_row(t, w));
    for (i, j) in d.jobs.iter().enumerate() {
        table = table.child(job_row(c, j, w, i == at, i % 2 == 1));
    }

    let mut root = div().flex().flex_col().size_full().child(header).child(table);
    if let Some(j) = d.jobs.get(at) {
        root = root.child(separator(t)).child(details(c, j, mode));
    }
    root = root.child(separator(t)).child(footer(t, d.jobs.get(at), running > 0));
    dim(c, root).into_any_element()
}

/// In a bar: the jobs as a list above the selected job's details.
fn narrow(c: &ViewCtx, mode: ListMode) -> AnyElement {
    let t = c.t;
    let d = c.data;
    let at = selected(c, mode);
    let (running, finished) = counts(&d.jobs);
    let mut list = div().flex().flex_col().flex_none().px(px(metrics::PAD)).pb(px(metrics::GRID));
    for (i, j) in d.jobs.iter().enumerate() {
        list = list.child(narrow_row(c, j, i == at));
    }
    let mut root = div()
        .flex()
        .flex_col()
        .size_full()
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(metrics::STACK))
                .p(px(metrics::PAD))
                .child(ui(t).flex_none().font_weight(ty::BODY.emphasized).child("Jobs"))
                .child(small(t).truncate().child(format!("{running} running · {finished} finished"))),
        )
        .child(div().id(("jobs-list", c.session)).flex_1().min_h_0().overflow_y_scroll().child(list));
    // A short bar scrolls the details rather than clipping them.
    if let Some(j) = d.jobs.get(at) {
        root = root.child(separator(t)).child(
            div()
                .id(("jobs-details", c.session))
                .flex_shrink(1.0)
                .min_h_0()
                .overflow_y_scroll()
                .child(details(c, j, mode)),
        );
    }
    dim(c, root).into_any_element()
}

/// A job in the bar: its state icon and name, then a meta line (agent, elapsed, cost).
fn narrow_row(c: &ViewCtx, j: &JobRow, selected: bool) -> Div {
    let t = c.t;
    let (i, color) = job_icon(t, j.state);
    let (sel, foc) = (selected, c.focused);
    let title = ui(t).truncate().text_color(row_fg(t, sel, foc, t.label)).child(j.name);
    let detail = meta(t)
        .flex()
        .min_w_0()
        .text_color(row_fg(t, sel, foc, t.secondary))
        .child(div().min_w_0().truncate().child(j.agent))
        .child(div().flex_none().whitespace_nowrap().child(format!(" · {} · {}", j.elapsed, j.cost)));
    row(t, sel, foc)
        .items_start()
        .py(px(metrics::GRID))
        .child(icon(i, ty::BODY, row_fg(t, sel, foc, color)))
        .child(div().flex_1().min_w_0().child(title).child(detail))
}

/// The keys that apply to the selected job, as the TUI's jobs panel takes them, in macOS shortcuts.
fn footer(t: &Theme, j: Option<&JobRow>, any_running: bool) -> Div {
    let running = j.is_some_and(|j| j.state == JobState::Running);
    let result = j.is_some_and(|j| j.changes.is_some());
    div()
        .flex_none()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(metrics::STACK))
        .px(px(metrics::PAD))
        .py(px(metrics::GRID))
        .children(j.is_some().then(|| key_hint(t, "Enter", "Open")))
        .children(running.then(|| key_hint(t, "x", "Cancel")))
        .children(any_running.then(|| key_hint(t, "S-x", "Cancel all")))
        .children(result.then(|| key_hint(t, "d", "Diff")))
        .children(j.is_some_and(|j| result && !j.applied).then(|| key_hint(t, "a", "Apply")))
        .children(j.is_some_and(|j| running && !j.ports.is_empty()).then(|| key_hint(t, "o", "Ports")))
}

fn head_row(t: &Theme, w: Widths) -> Div {
    small(t)
        .flex()
        .items_center()
        .gap(px(metrics::COLUMN))
        .min_h(px(metrics::ROW_H))
        .px(px(metrics::GRID))
        .child(name_cell().child(div().w(px(ty::BODY.line)).flex_none()).child(small(t).truncate().child("Name")))
        .child(cell(small(t), w.agent).child("Agent"))
        .child(cell(small(t), w.tools).text_right().child("Tools"))
        .child(cell(small(t), w.elapsed).text_right().child("Elapsed"))
        .child(cell(small(t), w.cost).text_right().child("Cost"))
        .child(cell(small(t), w.ports).child("Ports"))
        .child(cell(small(t), w.last).child("Last activity"))
}

fn job_row(c: &ViewCtx, j: &JobRow, w: Widths, selected: bool, odd: bool) -> Div {
    let t = c.t;
    let (i, color) = job_icon(t, j.state);
    let label = row_fg(t, selected, c.focused, t.label);
    let muted = row_fg(t, selected, c.focused, t.secondary);
    row(t, selected, c.focused)
        .gap(px(metrics::COLUMN))
        .when(odd && !selected, |d| d.bg(t.fill_faint))
        .child(
            name_cell()
                .child(icon(i, ty::BODY, row_fg(t, selected, c.focused, color)))
                .child(ui(t).min_w_0().truncate().text_color(label).child(j.name)),
        )
        .child(cell(small(t).text_color(muted), w.agent).child(j.agent))
        .child(cell(small(t).text_color(muted), w.tools).text_right().child(j.tools.to_string()))
        .child(cell(small(t).text_color(muted), w.elapsed).text_right().child(j.elapsed))
        .child(cell(small(t).text_color(muted), w.cost).text_right().child(j.cost))
        .child(cell(small(t).text_color(muted), w.ports).child(port_list(j)))
        .child(cell(small(t).text_color(muted), w.last).child(j.last))
}

/// The selected job: its name with the state icon, label and value pairs, then its output in a card that takes the
/// rest of the height, or its result's diff in `Diff` mode, and a forwarded port's line in `Forwarded` mode.
fn details(c: &ViewCtx, j: &JobRow, mode: ListMode) -> Div {
    let t = c.t;
    let (i, color) = job_icon(t, j.state);
    let ports = port_list(j);
    let mut pairs: Vec<(&'static str, String)> = vec![
        ("Task", j.task.to_string()),
        ("Agent", j.agent.to_string()),
        ("Tools", j.tools.to_string()),
        ("Elapsed", j.elapsed.to_string()),
        ("Cost", j.cost.to_string()),
        ("Last activity", j.last.to_string()),
    ];
    if j.changes.is_some() {
        pairs.push(("Result", if j.applied { "applied" } else { "not applied" }.to_string()));
    }
    if !ports.is_empty() {
        pairs.push(("Ports", ports));
    }
    let label_w = pairs.iter().map(|(l, _)| l.chars().count()).max().unwrap_or(0) as f32 * ty::SUBHEADLINE.size;
    let mut rows = div().flex().flex_col().gap(px(metrics::GRID));
    for (label, value) in pairs {
        rows = rows.child(
            div()
                .flex()
                .items_center()
                .gap(px(metrics::GRID))
                .child(cell(small(t), label_w).text_right().child(label))
                .child(ui(t).flex_1().min_w_0().truncate().child(value)),
        );
    }

    let name = text(t, ty::HEADLINE)
        .flex()
        .items_center()
        .gap(px(metrics::GRID))
        .child(icon(i, ty::HEADLINE, color))
        .child(j.name);

    let body: AnyElement = match (mode, &j.changes) {
        (ListMode::Diff(_), Some(d)) => div()
            .id(("jobs-diff", c.session))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(diff::block(
                t,
                d,
                div().child(icon(Icon::Pencil, ty::BODY, t.tertiary)),
                &mut super::reply::Walk::off(),
            ))
            .into_any_element(),
        _ => {
            let mut lines = mono(t).flex().flex_col();
            if j.output.is_empty() {
                lines = lines.text_color(t.tertiary).child("(no output yet)");
            }
            for l in &j.output {
                lines = lines.child(div().min_w_0().child(*l));
            }
            card(t)
                .id(("jobs-output", c.session))
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p(px(metrics::PAD))
                .child(lines)
                .into_any_element()
        }
    };

    let forwarded = match (mode, j.ports.first()) {
        (ListMode::Forwarded(_), Some(p)) => Some(
            meta(t)
                .flex()
                .items_center()
                .gap(px(metrics::GRID))
                .child(icon(Icon::ExternalLink, ty::CALLOUT, t.secondary))
                .child(format!("forwarded {p} → localhost:{p}")),
        ),
        _ => None,
    };

    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .gap(px(metrics::STACK))
        .p(px(metrics::PAD))
        .child(name)
        .child(rows)
        .children(forwarded)
        .child(body)
}
