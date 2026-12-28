//! A tool's full output in a tile of its own: the call's header, then every
//! line of its output, uncut, scrolling. The transcript cuts a long output to its head; this shows all of it.
use super::{ViewCtx, dim, markdown, mono, separator, text};
use crate::theme::{metrics, ty};
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, ScrollHandle, div};
use mu_front::agent_view::AgentView;
use mu_front::block::parts::Fact;
use mu_front::block::parts::{summary, tilde};
use mu_front::block::{Block, Call, Entry, JobBlock, ToolBlock};

/// A call's header (its verb, its target and its facts) and the lines of its output.
pub struct Output {
    pub verb: String,
    pub target: String,
    pub facts: String,
    pub lines: Vec<String>,
}

impl Output {
    /// Whether the entry is a command's result whose output the view lacks but can read again, to show in a tile.
    pub fn unread(entry: &Entry, agent: &AgentView) -> bool {
        agent.needs_body(entry.id)
            && matches!(&entry.block, Block::Result { blocks, .. } if blocks.iter().any(|b| matches!(b, ToolBlock::Bash { .. })))
    }

    /// The output of a block that has one: a bash command's, or a call still running. `home` shortens paths in
    /// non-bash targets as the transcript does.
    pub fn of(entry: &Entry, home: Option<&str>) -> Option<Output> {
        let bash = |command: &String, output: &Vec<String>, facts: &[Fact]| Output {
            verb: "Bash".into(),
            target: command.clone(),
            facts: facts.iter().map(|f| f.label()).collect::<Vec<_>>().join(" · "),
            lines: output.clone(),
        };
        let out = match &entry.block {
            Block::Tool(ToolBlock::Bash { command, output, facts, .. }) => bash(command, output, facts),
            Block::Result { blocks, .. } => blocks.iter().find_map(|b| match b {
                ToolBlock::Bash { command, output, facts, .. } => Some(bash(command, output, facts)),
                _ => None,
            })?,
            Block::Job(JobBlock::BashResult { command, output, facts, .. }) => bash(command, output, facts),
            Block::Call(Call { name, args, live, .. }) => Output {
                verb: name.clone(),
                target: if name == "bash" {
                    super::transcript::command_of(args).to_owned()
                } else {
                    tilde(&summary(name, args, None), home)
                },
                facts: String::new(),
                lines: live
                    .lines
                    .iter()
                    .cloned()
                    .chain((!live.partial.is_empty()).then(|| live.partial.clone()))
                    .collect(),
            },
            _ => return None,
        };
        (!out.lines.is_empty()).then_some(out)
    }
}

#[cfg(feature = "shots")]
pub fn view(c: &ViewCtx, out: &Output) -> AnyElement {
    view_with(c, out, None, None)
}

/// `select` numbers one span per line: the target's lines first, then the output's.
pub fn view_with(
    c: &ViewCtx,
    out: &Output,
    scroll: Option<&ScrollHandle>,
    select: Option<&markdown::TextSelect>,
) -> AnyElement {
    let t = c.t;
    let mut span = 0;
    let mut target = div()
        .id("output-target")
        .debug_selector(|| "output-target".to_string())
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .max_h(pt(ty::CODE.line * 8.0))
        .overflow_y_scroll();
    for line in out.target.lines() {
        span += 1;
        target = target.child(markdown::selectable_mono(t, span, line, t.text, select).flex_none());
    }
    let header = text(t, ty::BODY)
        .line_height(pt(ty::CODE.line))
        .flex()
        .flex_none()
        .items_start()
        .gap(pt(metrics::GRID))
        .px(pt(metrics::PAD))
        .py(pt((metrics::ROW_H - ty::CODE.line) / 2.0))
        .child(div().flex_none().font_weight(ty::BODY.emphasized).child(out.verb.clone()))
        .child(target)
        .child(div().flex_none().text_color(t.tertiary).child(out.facts.clone()));
    let mut lines = mono(t)
        .debug_selector(|| "output-lines".to_string())
        .flex()
        .flex_col()
        .min_w_0()
        .px(pt(metrics::PAD))
        .py(pt(metrics::PAD));
    for l in &out.lines {
        span += 1;
        lines = lines.child(markdown::selectable_mono(t, span, l, t.secondary, select).flex_none());
    }
    let root = div()
        .debug_selector(|| "tool-output".to_string())
        .flex()
        .flex_col()
        .size_full()
        .min_h_0()
        .child(div().flex_none().child(header))
        .child(separator(t))
        .child(
            div()
                .id("output-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .when_some(scroll, |d, h| d.track_scroll(h))
                .child(lines),
        );
    dim(c, root).into_any_element()
}
