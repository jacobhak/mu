//! Every block type, at rest and streaming. The column is anchored to the bottom, so a short transcript sits next
//! to the composer and a long one shows its live end; the sketch keeps no scroll state to scroll back with.
use super::{Icon, ViewCtx, card, diff, icon, markdown, meta, mono, prose, separator, small, ui};
use crate::data::{Bash, Block, Sub, SubState, TodoItem, Tool};
use crate::theme::{Theme, metrics, ty};
use gpui::prelude::*;
use gpui::{AnyElement, Div, Hsla, div, px};

/// Subagent columns: the width of each text column, as a count of characters in the style that column holds.
const SUB_NAME_CH: f32 = 10.0;
const SUB_META_CH: f32 = 6.0;

/// The session's transcript as a scrollable column: blocks in order, "↓ new output" when `new_output`.
pub fn view(c: &ViewCtx) -> AnyElement {
    let (t, s) = (c.t, c.s());
    let mut col = ui(t).flex().flex_none().flex_col().w_full().px(px(metrics::PAD)).py(px(metrics::PAD));
    let mut prev: Option<&Block> = None;
    for b in &s.blocks {
        let top = prev.map_or(0.0, |p| if one_line(p) && one_line(b) { metrics::GRID } else { metrics::STACK });
        col = col.child(div().flex_none().w_full().min_w_0().mt(px(top)).child(block(t, b)));
        prev = Some(b);
    }
    // Room under the last block so the pill never covers it.
    if s.new_output {
        col = col.child(div().flex_none().h(px(metrics::CONTROL_H_SM + metrics::PAD)));
    }

    // Overflow leaves at the top: justified to the end, a column taller than the tile is cut at its start.
    div()
        .size_full()
        .relative()
        .child(div().size_full().overflow_hidden().flex().flex_col().justify_end().child(col))
        .when(s.new_output, |d| {
            d.child(
                div().absolute().bottom(px(metrics::PAD)).left_0().right_0().flex().justify_center().child(
                    ui(t)
                        .flex()
                        .items_center()
                        .gap(px(metrics::GRID))
                        .h(px(metrics::CONTROL_H_SM))
                        .px(px(metrics::PAD))
                        .rounded(px(metrics::capsule(metrics::CONTROL_H_SM)))
                        .bg(t.raised)
                        .shadow(t.overlay_shadow())
                        .child(icon(Icon::ArrowDown, ty::BODY, t.label))
                        .child("new output"),
                ),
            )
        })
        .into_any_element()
}

/// A one-line row: its icon and text fit one line, so rows like it sit a GRID apart rather than a STACK.
fn one_line(b: &Block) -> bool {
    match b {
        Block::Tool(tool) => tool.error.is_empty(),
        Block::Thinking { live, .. } => live.is_none(),
        Block::Retry(_) | Block::Notice(_) | Block::Compaction(_) | Block::Answered(_) => true,
        _ => false,
    }
}

fn block(t: &Theme, b: &Block) -> AnyElement {
    match b {
        Block::User { text, image } => user(t, *text, *image).into_any_element(),
        Block::Woken { text } => row(t, Icon::Sparkles, t.accent, t.secondary, *text).into_any_element(),
        Block::Thinking { time, live } => thinking(t, *time, *live),
        Block::Tool(tool) => tool_row(t, tool),
        Block::Prose(md) => div().child(markdown::render(t, md)).into_any_element(),
        Block::Diff(d) => diff::card(t, d).into_any_element(),
        Block::Bash(b) => bash(t, b).into_any_element(),
        Block::Subagents(subs) => subagents(t, subs).into_any_element(),
        Block::Todo(items) => todo(t, items).into_any_element(),
        Block::Retry(s) => row(t, Icon::Retry, t.tertiary, t.secondary, *s).into_any_element(),
        Block::Notice(s) => row(t, Icon::Info, t.tertiary, t.secondary, *s).into_any_element(),
        Block::Error(s) => error(t, *s).into_any_element(),
        Block::Compaction(s) => row(t, Icon::Fold, t.tertiary, t.secondary, *s).into_any_element(),
        Block::Answered(s) => row(t, Icon::Check, t.ok, t.secondary, *s).into_any_element(),
        Block::Plan(s) => row(t, Icon::Plan, t.tertiary, t.secondary, *s).into_any_element(),
    }
}

/// A one-line row: its icon, then its text, both in the row's tone.
fn row(t: &Theme, i: Icon, icon_fg: Hsla, fg: Hsla, text: impl IntoElement) -> Div {
    ui(t)
        .flex()
        .items_start()
        .gap(px(metrics::GRID))
        .text_color(fg)
        .child(icon(i, ty::BODY, icon_fg))
        .child(div().flex_1().min_w_0().child(text))
}

fn user(t: &Theme, text: &'static str, image: Option<&'static str>) -> impl IntoElement {
    card(t)
        .w_full()
        .min_w_0()
        .gap(px(metrics::STACK))
        .p(px(metrics::PAD))
        .child(prose(t).min_w_0().child(text))
        .when_some(image, |d, label| {
            d.child(
                ui(t)
                    .flex()
                    .items_center()
                    .gap(px(metrics::GRID))
                    .self_start()
                    .h(px(metrics::CONTROL_H_SM))
                    .px(px(metrics::GRID))
                    .rounded(px(metrics::capsule(metrics::CONTROL_H_SM)))
                    .bg(t.fill)
                    .child(icon(Icon::Image, ty::SUBHEADLINE, t.secondary))
                    .child(small(t).whitespace_nowrap().child(label)),
            )
        })
}

fn thinking(t: &Theme, time: &'static str, live: Option<&'static str>) -> AnyElement {
    match live {
        None => row(t, Icon::Brain, t.tertiary, t.secondary, format!("Thought for {time}"))
            .child(icon(Icon::ChevronRight, ty::BODY, t.tertiary))
            .into_any_element(),
        Some(tail) => div()
            .flex()
            .flex_col()
            .gap(px(metrics::GRID))
            .child(row(t, Icon::Brain, t.accent, t.secondary, format!("Thinking… {time}")))
            .child(meta(t).pl(px(ty::BODY.line + metrics::GRID)).child(tail))
            .into_any_element(),
    }
}

/// The icon that names a tool's verb.
fn verb_icon(verb: &str) -> Icon {
    match verb {
        "Read" => Icon::FileText,
        "Grep" => Icon::Search,
        "Edit" => Icon::Pencil,
        "Bash" => Icon::Terminal,
        _ => Icon::Info,
    }
}

fn tool_row(t: &Theme, tool: &Tool) -> AnyElement {
    let facts = match (tool.facts.is_empty(), tool.streaming) {
        (_, true) if tool.facts.is_empty() => "…".to_string(),
        (_, true) => format!("{} …", tool.facts),
        _ => tool.facts.to_string(),
    };
    // One muted line: the verb's icon, the verb, the target in code, the facts. A failed call swaps the icon
    // for CircleAlert and lists its output under the row.
    let failed = !tool.error.is_empty();
    let (i, icon_fg) = if failed { (Icon::CircleAlert, t.err) } else { (verb_icon(tool.verb), t.tertiary) };
    let header = ui(t)
        .flex()
        .items_center()
        .gap(px(metrics::GRID))
        .whitespace_nowrap()
        .text_color(t.secondary)
        .child(icon(i, ty::BODY, icon_fg))
        .child(div().flex_none().child(tool.verb))
        .child(mono(t).min_w_0().truncate().text_color(t.secondary).child(tool.target))
        .when(!facts.is_empty(), |d| d.child(div().flex_none().text_color(t.tertiary).child(facts)));
    if !failed {
        return header.into_any_element();
    }
    let mut col = div().flex().flex_col().w_full().min_w_0().gap(px(metrics::GRID)).child(header);
    for (n, l) in tool.error.iter().enumerate() {
        let fg = if n == 0 { t.err } else { t.secondary };
        col = col.child(meta(t).pl(px(ty::BODY.line + metrics::GRID)).text_color(fg).child(*l));
    }
    col.into_any_element()
}

fn bash(t: &Theme, b: &Bash) -> impl IntoElement {
    // The command, with its status trailing; the output sits under one hairline.
    let status = meta(t).flex().flex_none().items_center().gap(px(metrics::GRID));
    let status = match b.exit {
        None => status.child(icon(Icon::Loader, ty::CALLOUT, t.accent)).child(b.time),
        Some(0) => status.child(icon(Icon::CircleCheck, ty::CALLOUT, t.ok)).child(b.time),
        Some(code) => status
            .child(icon(Icon::CircleX, ty::CALLOUT, t.err))
            .child(div().text_color(t.err).child(format!("exit {code}")))
            .child(b.time),
    };
    let header = div()
        .flex()
        .items_center()
        .gap(px(metrics::GRID))
        .px(px(metrics::PAD))
        .py(px(metrics::PAD))
        .child(mono(t).flex_1().min_w_0().truncate().child(b.command))
        .child(status);
    let mut out = card(t).w_full().min_w_0().child(header);
    if !b.tail.is_empty() || b.hidden > 0 {
        let mut body = mono(t).flex().flex_col().px(px(metrics::PAD)).py(px(metrics::PAD)).text_color(t.secondary);
        if b.hidden > 0 {
            body = body.child(small(t).text_color(t.tertiary).child(format!("… {} more lines", b.hidden)));
        }
        for l in &b.tail {
            body = body.child(div().flex_none().truncate().child(if l.is_empty() { " " } else { *l }));
        }
        out = out.child(separator(t)).child(body);
    }
    out
}

fn subagents(t: &Theme, subs: &[Sub]) -> impl IntoElement {
    let count = |state: SubState| subs.iter().filter(|s| s.state == state).count();
    let (done, failed, running) = (count(SubState::Done), count(SubState::Failed), count(SubState::Running));
    let mut parts = vec![format!("{done} done")];
    if failed > 0 {
        parts.push(format!("{failed} failed"));
    }
    if running > 0 {
        parts.push(format!("{running} running"));
    }
    let mut rows = div().flex().flex_col().gap(px(metrics::GRID));
    for s in subs {
        let (i, fg) = match s.state {
            SubState::Running => (Icon::Loader, t.accent),
            SubState::Done => (Icon::CircleCheck, t.ok),
            SubState::Failed => (Icon::CircleX, t.err),
        };
        rows = rows.child(
            ui(t)
                .flex()
                .items_center()
                .gap(px(metrics::COLUMN))
                .whitespace_nowrap()
                .child(icon(i, ty::BODY, fg))
                .child(div().flex_none().w(px(ty::BODY.size * SUB_NAME_CH)).child(s.name))
                .child(meta(t).flex_none().w(px(ty::CALLOUT.size * SUB_META_CH)).child(s.kind))
                .child(meta(t).flex_none().w(px(ty::CALLOUT.size * SUB_META_CH)).child(s.time))
                .child(meta(t).flex_none().w(px(ty::CALLOUT.size * SUB_META_CH)).child(s.cost))
                .child(meta(t).flex_1().min_w_0().truncate().child(s.summary)),
        );
    }
    card(t)
        .w_full()
        .min_w_0()
        .gap(px(metrics::STACK))
        .p(px(metrics::PAD))
        .child(
            ui(t)
                .flex()
                .items_center()
                .gap(px(metrics::GRID))
                .child(icon(Icon::Bot, ty::BODY, t.secondary))
                .child(ui(t).font_weight(ty::BODY.emphasized).child("Subagents"))
                .child(meta(t).child(parts.join(" · "))),
        )
        .child(rows)
}

fn todo(t: &Theme, items: &[TodoItem]) -> impl IntoElement {
    let done = items.iter().filter(|i| i.state == 2).count();
    let mut rows = div().flex().flex_col().gap(px(metrics::GRID));
    for i in items {
        let (ic, fg, tone) = match i.state {
            2 => (Icon::CircleCheck, t.ok, t.secondary),
            1 => (Icon::Loader, t.accent, t.label),
            _ => (Icon::CircleDashed, t.tertiary, t.secondary),
        };
        rows = rows.child(row(t, ic, fg, tone, i.text));
    }
    card(t)
        .w_full()
        .min_w_0()
        .gap(px(metrics::STACK))
        .p(px(metrics::PAD))
        .child(
            ui(t)
                .flex()
                .items_center()
                .gap(px(metrics::GRID))
                .child(icon(Icon::ListTodo, ty::BODY, t.secondary))
                .child(ui(t).font_weight(ty::BODY.emphasized).child("Todo"))
                .child(meta(t).child(format!("· {done}/{}", items.len()))),
        )
        .child(rows)
}

fn error(t: &Theme, msg: &'static str) -> impl IntoElement {
    card(t).w_full().min_w_0().p(px(metrics::PAD)).child(row(t, Icon::CircleAlert, t.err, t.err, msg))
}
