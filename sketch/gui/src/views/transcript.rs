//! Every block type, at rest and streaming. A foldable block folds on its own: its leading slot shows a chevron in
//! place of its icon while the pointer or the transcript cursor rests on it (gui-decisions, Transcript). The column is
//! anchored to the bottom, so a short transcript sits next to the composer and a long one shows its live end; the
//! sketch keeps no scroll state to scroll back with. The units of the transcript cursor are taken as each block draws
//! (`reply.rs`).
use super::reply::{self, TEXT_CUT, Walk, barred, take_sentences, wrap};
use super::{
    Icon, ViewCtx, card, diff, dim, icon, markdown, meta, mono, popover, prose, pty, separator, small, text, ui,
};
use crate::data::{Bash, Block, Body, CopyLook, Fold, Pic, Sub, SubState, Subagents, TodoItem, Tool, TranscriptState};
use crate::theme::{Theme, metrics, ty};
use gpui::prelude::*;
use gpui::{AnyElement, Div, Hsla, ObjectFit, div, img, px};

/// Subagent columns: the width of each text column, as a count of characters in the style that column holds.
const SUB_NAME_CH: f32 = 10.0;
const SUB_META_CH: f32 = 6.0;
/// A streaming Write shows the last lines of its content, as the TUI does.
const STREAM_TAIL: usize = 12;

/// Where a block sits for the fold slot: its group (the hover of the whole block) and whether the pointer or the
/// transcript cursor rests on it.
pub struct Here {
    pub group: String,
    pub on: bool,
}

/// The session's transcript as a scrollable column: blocks in order, "↓ new output" when `new_output`.
pub fn view(c: &ViewCtx) -> AnyElement {
    let (t, s) = (c.t, c.s());
    let st: &TranscriptState = &s.transcript;
    let cursor_at = reply::cursor_block(&s.blocks, st);
    let mut walk = Walk::new(st);
    let mut col = ui(t).flex().flex_none().flex_col().w_full().px(px(metrics::PAD)).py(px(metrics::PAD));
    let mut prev: Option<&Block> = None;
    for (i, b) in s.blocks.iter().enumerate() {
        let top = prev.map_or(0.0, |p| if one_line(p) && one_line(b) { metrics::GRID } else { metrics::STACK });
        let here = Here { group: format!("blk{i}"), on: st.hover == Some(i) || cursor_at == Some(i) };
        let el = block(t, b, &here, &mut walk);
        let mut cell = div().relative().flex_none().w_full().min_w_0().mt(px(top)).group(here.group.clone()).child(el);
        if st.hover == Some(i) && matches!(s.copy, CopyLook::Button | CopyLook::Copied) {
            cell = cell.child(div().absolute().top_0().right_0().child(copy_button(t, s.copy == CopyLook::Copied)));
        }
        col = col.child(cell);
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

/// The hovered block's copy control: a small icon button on `raised`, or "Copied" with a check just after a click.
fn copy_button(t: &Theme, copied: bool) -> Div {
    let (i, color) = if copied { (Icon::Check, t.ok) } else { (Icon::Copy, t.secondary) };
    small(t)
        .flex()
        .items_center()
        .justify_center()
        .gap(px(metrics::GRID))
        .h(px(metrics::CONTROL_H_SM))
        .min_w(px(metrics::CONTROL_H_SM))
        .when(copied, |d| d.px(px(metrics::GRID)))
        .rounded(px(metrics::RADIUS))
        .bg(t.raised)
        .shadow(t.overlay_shadow())
        .child(icon(i, ty::SUBHEADLINE, color))
        .when(copied, |d| d.child("Copied"))
}

/// A subagent's own transcript in a tile beside the session (a block opened from the transcript): its title and host
/// in the header, its blocks below. Read-only, so it has no composer.
pub fn sub_tile(c: &ViewCtx) -> AnyElement {
    let (t, s) = (c.t, c.s());
    let header = text(t, ty::BODY)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(metrics::GRID))
        .h(px(metrics::ROW_H))
        .px(px(metrics::PAD))
        .child(div().flex_1().min_w_0().truncate().font_weight(ty::BODY.emphasized).child(s.title))
        .child(div().flex_none().text_color(t.secondary).child(s.host));
    dim(
        c,
        div().flex().flex_col().size_full().min_h_0().child(div().flex_none().child(header)).child(separator(t)).child(
            div()
                .flex_1()
                .min_h_0()
                .child(div().id(("subtranscript", c.session)).size_full().overflow_hidden().child(view(c))),
        ),
    )
    .into_any_element()
}

/// A tool's full output in a tile beside the session: the call's header, then every line of its output, uncut.
pub fn output_tile(c: &ViewCtx) -> AnyElement {
    let (t, s) = (c.t, c.s());
    let Some(tl) = s.blocks.iter().find_map(|b| match b {
        Block::Tool(tl) if !tl.output.is_empty() => Some(tl),
        _ => None,
    }) else {
        return div().into_any_element();
    };
    let header = text(t, ty::BODY)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(metrics::GRID))
        .h(px(metrics::ROW_H))
        .px(px(metrics::PAD))
        .child(div().flex_none().font_weight(ty::BODY.emphasized).child(tl.verb))
        .child(mono(t).flex_1().min_w_0().truncate().child(tl.target))
        .child(div().flex_none().text_color(t.tertiary).child(tl.facts));
    let mut lines = mono(t).flex().flex_col().px(px(metrics::PAD)).py(px(metrics::PAD)).text_color(t.secondary);
    for l in &tl.output {
        lines = lines.child(div().flex_none().truncate().child(if l.is_empty() { " " } else { *l }));
    }
    dim(
        c,
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(div().flex_none().child(header))
            .child(separator(t))
            .child(div().flex_1().min_h_0().overflow_hidden().child(lines)),
    )
    .into_any_element()
}

/// The picture open from a thumbnail, as Quick Look shows one (the owner's choice): a title bar with the close button
/// leading and the label and size centred, then the picture edge to edge.
pub fn picture(c: &ViewCtx) -> AnyElement {
    let t = c.t;
    let pic = c.s().blocks.iter().find_map(|b| match b {
        Block::User { image: Some(p), .. } => Some(*p),
        _ => None,
    });
    let Some(p) = pic else { return div().into_any_element() };
    let close = div()
        .absolute()
        .left(px(metrics::GRID))
        .flex()
        .items_center()
        .justify_center()
        .size(px(metrics::CONTROL_H))
        .child(icon(Icon::X, ty::BODY, t.secondary));
    let title = div()
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(metrics::GRID))
        .h(px(metrics::ROW_H))
        .child(close)
        .child(ui(t).font_weight(ty::BODY.emphasized).child(p.label))
        .child(small(t).child(p.size));
    // The popover wraps the picture at its own size (capped by the jump panel's), so no empty band frames it.
    popover(t)
        .p(px(0.))
        .overflow_hidden()
        .child(title)
        .child(separator(t))
        // The popover's own bottom corners: GPUI clips children to a rectangle, so the picture rounds itself.
        .child(
            img(p.file)
                .max_w(px(metrics::FLOAT_W))
                .max_h(px(metrics::FLOAT_H))
                .object_fit(ObjectFit::Contain)
                .rounded_b(px(metrics::concentric(metrics::RADIUS, metrics::GRID))),
        )
        .into_any_element()
}

/// A one-line row: its icon and text fit one line, so rows like it sit a GRID apart rather than a STACK.
fn one_line(b: &Block) -> bool {
    match b {
        Block::Tool(tool) => tool.error.is_empty() && tool.images.is_empty() && matches!(tool.body, Body::None),
        Block::Thinking { live, .. } => !live,
        Block::Retry(_) | Block::Notice(_) | Block::Compaction(_) | Block::Compacting | Block::Aborted => true,
        Block::Answered(_) => true,
        _ => false,
    }
}

fn block(t: &Theme, b: &Block, here: &Here, w: &mut Walk<'_>) -> AnyElement {
    match b {
        Block::User { text, image } => user(t, text, *image, w).into_any_element(),
        Block::Woken { text } => {
            unit(t, w, icon_row(t, Icon::Sparkles, t.accent, t.secondary, *text)).into_any_element()
        }
        Block::Thinking { time, text, live, fold } => thinking(t, time, text, *live, *fold, here, w).into_any_element(),
        Block::Tool(tool) => tool_block(t, tool, here, w).into_any_element(),
        Block::Prose(md) => div().child(markdown::render_with(t, md, w)).into_any_element(),
        Block::Diff(d) => {
            let slot = lead(t, here, Some(d.fold), Icon::Pencil, t.secondary);
            diff::block(t, d, slot, w).into_any_element()
        }
        Block::Bash(b) => bash(t, b, here, w, None).into_any_element(),
        Block::Job { name, bash: b } => bash(t, b, here, w, Some(*name)).into_any_element(),
        Block::Pty(p) => pty::block(t, p).into_any_element(),
        Block::Subagents(g) => subagents(t, g, here, w).into_any_element(),
        Block::Todo(items) => todo(t, items, w).into_any_element(),
        Block::Retry(s) => unit(t, w, icon_row(t, Icon::Retry, t.tertiary, t.secondary, *s)).into_any_element(),
        Block::Notice(s) => unit(t, w, icon_row(t, Icon::Info, t.tertiary, t.secondary, *s)).into_any_element(),
        Block::Error(s) => error(t, s, w).into_any_element(),
        Block::Compacting => {
            unit(t, w, icon_row(t, Icon::Loader, t.accent, t.secondary, "Compacting context…")).into_any_element()
        }
        Block::Compaction(s) => unit(t, w, icon_row(t, Icon::Fold, t.tertiary, t.secondary, *s)).into_any_element(),
        Block::Aborted => {
            unit(t, w, icon_row(t, Icon::CircleSlash, t.tertiary, t.secondary, "Turn aborted")).into_any_element()
        }
        Block::Answered(s) => unit(t, w, icon_row(t, Icon::Check, t.ok, t.secondary, *s)).into_any_element(),
        Block::Plan(s) => unit(t, w, icon_row(t, Icon::Plan, t.tertiary, t.secondary, *s)).into_any_element(),
    }
}

/// A block's leading slot. For a foldable block it is the fold chevron while the block is hovered or holds the
/// cursor, and its icon otherwise; both layers sit in one box, so the slot never moves.
fn lead(t: &Theme, here: &Here, fold: Option<Fold>, i: Icon, fg: Hsla) -> Div {
    let slot = div().flex_none().relative().size(px(ty::BODY.line));
    let Some(fold) = fold else { return slot.child(icon(i, ty::BODY, fg)) };
    let chevron = if fold == Fold::Folded { Icon::ChevronRight } else { Icon::ChevronDown };
    let layer = |el: gpui::Svg| div().absolute().inset_0().flex().items_center().justify_center().child(el);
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

/// A row: its leading slot, then its text, both in the row's tone.
fn row(t: &Theme, lead: impl IntoElement, fg: Hsla, text: impl IntoElement) -> Div {
    ui(t)
        .flex()
        .items_start()
        .gap(px(metrics::GRID))
        .text_color(fg)
        .child(lead)
        .child(div().flex_1().min_w_0().child(text))
}

fn icon_row(t: &Theme, i: Icon, icon_fg: Hsla, fg: Hsla, text: impl IntoElement) -> Div {
    row(t, icon(i, ty::BODY, icon_fg), fg, text)
}

/// One unit of the transcript cursor, for an element that is one unit.
fn unit(t: &Theme, w: &mut Walk<'_>, el: Div) -> Div {
    let at = w.take(1);
    wrap(t, w.mark(at), el)
}

fn user(t: &Theme, text: &str, image: Option<Pic>, w: &mut Walk<'_>) -> Div {
    card(t)
        .w_full()
        .min_w_0()
        .gap(px(metrics::STACK))
        .p(px(metrics::PAD))
        .child(prose(t).min_w_0().child(reply::text_units(t, text, false, t.text, w)))
        .when_some(image, |d, p| d.child(thumb_row(t, p, 0.0)))
}

fn thinking(t: &Theme, time: &str, text: &str, live: bool, fold: Fold, here: &Here, w: &mut Walk<'_>) -> Div {
    if live {
        return div()
            .flex()
            .flex_col()
            .gap(px(metrics::GRID))
            .child(row(t, icon(Icon::Brain, ty::BODY, t.accent), t.secondary, format!("Thinking… {time}")))
            .child(meta(t).pl(px(ty::BODY.line + metrics::GRID)).child(text.to_string()));
    }
    let at = w.take(1);
    let head = row(t, lead(t, here, Some(fold), Icon::Brain, t.tertiary), t.secondary, format!("Thought for {time}"));
    let mut col = div().flex().flex_col().gap(px(metrics::GRID)).child(wrap(t, w.mark(at), head));
    if fold == Fold::Expanded {
        let (tints, any) = take_sentences(t, w, &reply::sentences(text));
        let body = barred(t, any, div().min_w_0().child(markdown::plain_tinted(text, t.secondary, true, &tints)));
        col = col.child(meta(t).pl(px(ty::BODY.line + metrics::GRID)).child(body));
    }
    col
}

/// The icon that names a tool's verb.
fn verb_icon(verb: &str) -> Icon {
    match verb {
        "Read" => Icon::FileText,
        "Write" => Icon::FilePlus,
        "Glob" => Icon::File,
        "Grep" => Icon::Search,
        "Edit" => Icon::Pencil,
        "Bash" => Icon::Terminal,
        "Task" => Icon::Bot,
        _ => Icon::Info,
    }
}

fn tool_block(t: &Theme, tl: &Tool, here: &Here, w: &mut Walk<'_>) -> Div {
    let failed = !tl.error.is_empty();
    let expanded = tl.fold == Fold::Expanded;
    let plain = matches!(tl.body, Body::None);
    let foldable = plain && (!tl.output.is_empty() || tl.error.len() > 1);
    let facts = match (tl.facts.is_empty(), tl.streaming) {
        (_, true) if tl.facts.is_empty() => "…".to_string(),
        (_, true) => format!("{} …", tl.facts),
        _ => tl.facts.to_string(),
    };
    // One muted line: the verb's icon (a chevron when foldable and hovered), the verb, the target in code, the facts.
    // A failed call swaps the icon for CircleAlert and lists its output under the row.
    let (i, icon_fg) = if failed { (Icon::CircleAlert, t.err) } else { (verb_icon(tl.verb), t.tertiary) };
    let head = ui(t)
        .flex()
        .items_center()
        .gap(px(metrics::GRID))
        .whitespace_nowrap()
        .text_color(t.secondary)
        .child(lead(t, here, foldable.then_some(tl.fold), i, icon_fg))
        .child(div().flex_none().child(tl.verb))
        .child(mono(t).min_w_0().truncate().text_color(t.secondary).child(tl.target))
        .when(!facts.is_empty(), |d| d.child(div().flex_none().text_color(t.tertiary).child(facts)));
    let at = w.take(1);
    let head = wrap(t, w.mark(at), head);

    if !plain {
        // A call whose arguments stream in shows them in a card under its header.
        let mut out =
            card(t).w_full().min_w_0().overflow_hidden().p(px(metrics::PAD)).gap(px(metrics::GRID)).child(head);
        match &tl.body {
            Body::Text(lines) => {
                let shown = lines.len().saturating_sub(STREAM_TAIL);
                let mut body = mono(t).flex().flex_col().text_color(t.secondary);
                for l in &lines[shown..] {
                    body = body.child(div().flex_none().truncate().child(if l.is_empty() { " " } else { *l }));
                }
                out = out.child(body);
            }
            Body::Lines(lines) => out = out.child(diff::lines(t, lines)),
            Body::None => {}
        }
        return out;
    }

    let indent = px(ty::BODY.line + metrics::GRID);
    let mut col = div().flex().flex_col().w_full().min_w_0().gap(px(metrics::GRID)).child(head);
    if expanded && !tl.output.is_empty() {
        let shown = tl.output.len().min(TEXT_CUT);
        let at = w.take(shown);
        let mut body = mono(t).flex().flex_col().pl(indent).text_color(t.secondary);
        for (n, l) in tl.output.iter().take(shown).enumerate() {
            let line = div().flex_none().truncate().child(if l.is_empty() { " " } else { *l });
            body = body.child(wrap(t, w.mark(at + n), line));
        }
        if tl.output.len() > shown {
            let more = format!("… {} more lines", tl.output.len() - shown);
            body = body.child(small(t).text_color(t.tertiary).child(more));
        }
        col = col.child(body);
    }
    if failed {
        // The first line shows folded; the rest, and every line when expanded, are the call's error output.
        let at = if expanded { w.take(tl.error.len()) } else { 0 };
        for (n, l) in tl.error.iter().enumerate() {
            if !expanded && n > 0 {
                break;
            }
            let fg = if n == 0 { t.err } else { t.secondary };
            let el = meta(t).pl(indent).text_color(fg).child(*l);
            col = col.child(if expanded { wrap(t, w.mark(at + n), el) } else { el });
        }
    }
    for p in &tl.images {
        col = col.child(thumb_row(t, *p, ty::BODY.line + metrics::GRID));
    }
    col
}

/// A bash card: the command with its status, and the output under one hairline when expanded. A background job's
/// result passes `name`, shown before the command.
fn bash(t: &Theme, b: &Bash, here: &Here, w: &mut Walk<'_>, name: Option<&str>) -> Div {
    let foldable = !b.tail.is_empty() || b.hidden > 0;
    let expanded = b.fold == Fold::Expanded;
    let status = meta(t).flex().flex_none().items_center().gap(px(metrics::GRID));
    let status = match b.exit {
        None => status.child(icon(Icon::Loader, ty::CALLOUT, t.accent)).child(b.time),
        Some(0) => status.child(icon(Icon::CircleCheck, ty::CALLOUT, t.ok)).child(b.time),
        Some(code) => status
            .child(icon(Icon::CircleX, ty::CALLOUT, t.err))
            .child(div().text_color(t.err).child(format!("exit {code}")))
            .child(b.time),
    };
    let mut head = div()
        .flex()
        .items_center()
        .gap(px(metrics::GRID))
        .px(px(metrics::PAD))
        .py(px(metrics::PAD))
        .child(lead(t, here, foldable.then_some(b.fold), Icon::Terminal, t.tertiary));
    if let Some(n) = name {
        head = head.child(ui(t).flex_none().font_weight(ty::BODY.emphasized).child(n.to_string()));
    }
    head = head.child(mono(t).flex_1().min_w_0().truncate().child(b.command)).child(status);
    let at = w.take(1);
    let mut out = card(t).w_full().min_w_0().child(wrap(t, w.mark(at), head));
    if expanded && foldable {
        let at = w.take(b.tail.len());
        let mut body = mono(t).flex().flex_col().px(px(metrics::PAD)).py(px(metrics::PAD)).text_color(t.secondary);
        if b.hidden > 0 {
            body = body.child(small(t).text_color(t.tertiary).child(format!("… {} more lines", b.hidden)));
        }
        for (n, l) in b.tail.iter().enumerate() {
            let line = div().flex_none().truncate().child(if l.is_empty() { " " } else { *l });
            body = body.child(wrap(t, w.mark(at + n), line));
        }
        out = out.child(separator(t)).child(body);
    }
    out
}

/// The subagent jobs of one parent call, grouped under its row: the row names the call and counts its jobs, and the
/// jobs follow, each with the first line of its result.
fn subagents(t: &Theme, g: &Subagents, here: &Here, w: &mut Walk<'_>) -> Div {
    let count = |state: SubState| g.subs.iter().filter(|s| s.state == state).count();
    let mut parts = vec![format!("{} done", count(SubState::Done))];
    if count(SubState::Failed) > 0 {
        parts.push(format!("{} failed", count(SubState::Failed)));
    }
    if count(SubState::Running) > 0 {
        parts.push(format!("{} running", count(SubState::Running)));
    }
    if count(SubState::Reading) > 0 {
        parts.push(format!("{} reading cost", count(SubState::Reading)));
    }
    let at = w.take(1);
    let head = ui(t)
        .flex()
        .items_center()
        .gap(px(metrics::GRID))
        .whitespace_nowrap()
        .text_color(t.secondary)
        .child(lead(t, here, Some(g.fold), Icon::Bot, t.tertiary))
        .child(div().flex_none().child("Subagents"))
        .child(div().flex_none().text_color(t.tertiary).child(parts.join(" · ")));
    let mut col = div().flex().flex_col().w_full().min_w_0().gap(px(metrics::GRID)).child(wrap(t, w.mark(at), head));
    if g.fold == Fold::Expanded {
        let at = w.take(g.subs.len());
        for (k, s) in g.subs.iter().enumerate() {
            col = col.child(wrap(t, w.mark(at + k), sub_row(t, s)));
        }
    }
    col
}

fn sub_row(t: &Theme, s: &Sub) -> Div {
    let (i, fg, cost) = match s.state {
        SubState::Running => (Icon::Loader, t.accent, s.cost),
        SubState::Reading => (Icon::Loader, t.tertiary, "…"),
        SubState::Done => (Icon::CircleCheck, t.ok, s.cost),
        SubState::Failed => (Icon::CircleX, t.err, s.cost),
    };
    ui(t)
        .flex()
        .items_center()
        .gap(px(metrics::COLUMN))
        .whitespace_nowrap()
        .pl(px(ty::BODY.line + metrics::GRID))
        .child(icon(i, ty::BODY, fg))
        .child(div().flex_none().w(px(ty::BODY.size * SUB_NAME_CH)).child(s.name))
        .child(meta(t).flex_none().w(px(ty::CALLOUT.size * SUB_META_CH)).child(s.kind))
        .child(meta(t).flex_none().w(px(ty::CALLOUT.size * SUB_META_CH)).child(s.time))
        .child(meta(t).flex_none().w(px(ty::CALLOUT.size * SUB_META_CH)).child(cost))
        .child(meta(t).flex_1().min_w_0().truncate().child(s.summary))
}

fn todo(t: &Theme, items: &[TodoItem], w: &mut Walk<'_>) -> Div {
    let done = items.iter().filter(|i| i.state == 2).count();
    let arriving = items.iter().any(|i| i.state == 3);
    let at = w.take(1);
    let head = ui(t)
        .flex()
        .items_center()
        .gap(px(metrics::GRID))
        .child(icon(Icon::ListTodo, ty::BODY, t.secondary))
        .child(ui(t).font_weight(ty::BODY.emphasized).child("Todo"))
        .child(meta(t).child(if arriving {
            format!("· {done}/{} …", items.len())
        } else {
            format!("· {done}/{}", items.len())
        }));
    let rows_at = w.take(items.len());
    let mut rows = div().flex().flex_col().gap(px(metrics::GRID));
    for (k, i) in items.iter().enumerate() {
        let (ic, fg, tone, text) = match i.state {
            2 => (Icon::CircleCheck, t.ok, t.secondary, i.text.to_string()),
            1 => (Icon::Loader, t.accent, t.label, i.text.to_string()),
            3 => (Icon::CircleDashed, t.tertiary, t.tertiary, format!("{} …", i.text)),
            _ => (Icon::CircleDashed, t.tertiary, t.secondary, i.text.to_string()),
        };
        rows = rows.child(wrap(t, w.mark(rows_at + k), icon_row(t, ic, fg, tone, text)));
    }
    card(t).w_full().min_w_0().gap(px(metrics::STACK)).p(px(metrics::PAD)).child(wrap(t, w.mark(at), head)).child(rows)
}

fn error(t: &Theme, msg: &str, w: &mut Walk<'_>) -> Div {
    let el = card(t).w_full().min_w_0().p(px(metrics::PAD)).child(icon_row(
        t,
        Icon::CircleAlert,
        t.err,
        t.err,
        msg.to_string(),
    ));
    unit(t, w, el)
}

/// A picture as a thumbnail (a fitted box of `THUMB`), with its label and size beside it. `indent` lines it up under
/// the row it belongs to.
fn thumb_row(t: &Theme, p: Pic, indent: f32) -> Div {
    // Centred on the thumbnail's box: a fitted picture is letterboxed inside it, so its bottom edge is not the box's.
    div()
        .flex()
        .items_center()
        .gap(px(metrics::GRID))
        .pl(px(indent))
        .child(
            div()
                .flex_none()
                .size(px(metrics::THUMB))
                .rounded(px(metrics::RADIUS))
                .overflow_hidden()
                .child(img(p.file).size_full().object_fit(ObjectFit::Contain)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .child(ui(t).whitespace_nowrap().child(p.label))
                .child(small(t).whitespace_nowrap().child(p.size)),
        )
}
