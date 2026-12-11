//! A tool's full output in a tile of its own: the call's header, then every
//! line of its output, uncut, scrolling. The transcript cuts a long output to its head; this shows all of it.
use super::{ViewCtx, dim, mono, separator, text};
use crate::theme::{metrics, ty};
use crate::ux::press;
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, ScrollHandle, div};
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
    /// The output of a block that has one: a bash command's, or a call still running. `home` shortens paths in the
    /// target as the transcript does.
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
                target: tilde(&summary(name, args, None), home),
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
    view_with(c, out, None)
}

pub fn view_with(c: &ViewCtx, out: &Output, scroll: Option<&ScrollHandle>) -> AnyElement {
    let t = c.t;
    let header = text(t, ty::BODY)
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(metrics::GRID))
        .h(pt(metrics::ROW_H))
        .px(pt(metrics::PAD))
        .child(div().flex_none().font_weight(ty::BODY.emphasized).child(out.verb.clone()))
        .child(press::truncated("output-target", mono(t).flex_1().child(out.target.clone()), out.target.clone()))
        .child(div().flex_none().text_color(t.tertiary).child(out.facts.clone()));
    let mut lines = mono(t).flex().flex_col().px(pt(metrics::PAD)).py(pt(metrics::PAD)).text_color(t.secondary);
    for l in &out.lines {
        lines = lines.child(div().flex_none().child(if l.is_empty() { " ".to_string() } else { l.clone() }));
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
