//! Laying blocks out as rows of neutral spans at a width: user prompts, tool headers and framed
//! tool cards, thinking, job rows. The cut-offs (`… n more lines`) and summaries live here.
use super::parts::{Fact, end_quotes, run_time, skill_call, summary, tilde, timeout_part, todo_counts, todo_mark};
use super::{AskQ, Block, Compaction, CostState, DiffKind, Entry, ImageRef, JobBlock, NoticeTone, Tone, ToolBlock};
use crate::layout::LayoutCx;
use crate::style::{Attrs, Line, Role, Span, fill, line_width, truncate, wrap};
use crate::text::diffview;
use crate::text::markdown::{self, Markdown};
use mu_base::events::{JobKind, SubagentState};
use mu_base::text::truncate_text as trunc;
use mu_base::todo::{Phase, Status};
use mu_base::tool::ToolMeta;
use serde_json::Value;

const CMD_CUT: usize = 12;
/// Widest a chart card is drawn: a line stretched over a wide terminal reads worse, not better.
pub const CHART_WIDTH: usize = 100;
/// Widest a diagram card is drawn in the terminal.
pub const DIAGRAM_WIDTH: usize = 120;

/// What the keys that act on a marked job are called, as (action, label) pairs a UI resolves
/// through its keymap.
pub static FOCUSED_JOB_HINTS: [(&crate::keymap::Bind, &str); 4] = [
    (&crate::keymap::JOB_MARK_CANCEL, "cancel"),
    (&crate::keymap::JOB_UNMARK, "unmark"),
    (&crate::keymap::JOB_NEXT, "next"),
    (&crate::keymap::JOB_PREV, "previous"),
];

fn fg(text: impl Into<String>, role: Role) -> Span {
    Span::new(text).fg(role)
}

fn more(n: usize) -> Line {
    vec![fg(format!("… {n} more lines"), Role::Faint)]
}

fn name_span(text: impl Into<String>) -> Span {
    fg(text, Role::Tool).attrs(Attrs::BOLD)
}

fn card_bg(cx: &LayoutCx) -> Option<Role> {
    cx.filled_cards.then_some(Role::Surface)
}

impl Block {
    /// The rows of one block. A tool block is laid out alone: `Plan` and `Todo`, which add to the
    /// header's row, need `tool` over the whole result.
    pub fn layout(&self, cx: &LayoutCx) -> Vec<Line> {
        match self {
            Block::UserPrompt { text, images, .. } => user_prompt(text, images, cx),
            Block::Prose { md, linked } => md.render(cx, *linked),
            Block::Thinking { md, secs } => thinking(md, *secs, cx),
            Block::Notice { text, tone } => notice(text, *tone),
            Block::Usage { text } => notice(text, NoticeTone::Info),
            Block::Answered { host, answer, .. } => notice(&format!("answered on {host}: {answer}"), NoticeTone::Info),
            Block::Woken { .. } | Block::Todo { .. } => Vec::new(),
            Block::Retry { attempt, max, reason, delay } => {
                let text = mu_base::events::retry_notice(*attempt, *max, *delay, reason);
                notice(&format!("↻ {text}"), NoticeTone::Info)
            }
            // The running row is the UI's own, with its spinner.
            Block::Compaction(Compaction::Running) => Vec::new(),
            Block::Compaction(Compaction::Done { before, after }) => {
                notice(&format!("── compacted {before}→{after} tokens"), NoticeTone::Info)
            }
            Block::ParkedPlan { id, path } => {
                notice(&format!("plan parked: {id} · {}", path.display()), NoticeTone::Info)
            }
            Block::Error { text } => notice(text, NoticeTone::Error),
            Block::Tool(t) => tool(std::slice::from_ref(t), cx),
            Block::Result { blocks, images, .. } => {
                let mut rows = tool(blocks, cx);
                // A read of a picture says what it is in its own line already.
                if !matches!(blocks.last(), Some(ToolBlock::Image { .. })) {
                    rows.extend(image_rows(images, cx.width));
                }
                rows
            }
            Block::Call(c) => tool(&[c.live_block(cx.limits.bash_tail)], cx),
            Block::Job(j) => job(j, cx),
            Block::Terminal { .. } => Vec::new(),
        }
    }
}

impl Entry {
    /// The rows of the entry, folded or expanded as it is.
    pub fn layout(&self, cx: &LayoutCx) -> Vec<Line> {
        self.block.layout(&(*cx).expanded(self.fold.expanded()))
    }
}

/// One row per line of `text`: dim for information, the error colour for an error.
pub fn notice(text: &str, tone: NoticeTone) -> Vec<Line> {
    text.lines()
        .map(|l| {
            vec![match tone {
                NoticeTone::Info => Span::new(l).attrs(Attrs::DIM),
                NoticeTone::Error => fg(l, Role::Err),
            }]
        })
        .collect()
}

/// `user` block: a full-width lifted band, an accent bar on every row, the prompt rendered as
/// markdown, and one padding row above and below. A skill invocation shows as one header row
/// instead of its expanded body (see `skill_call`).
pub fn user_prompt(text: &str, images: &[ImageRef], cx: &LayoutCx) -> Vec<Line> {
    let width = cx.width;
    let bg = Some(Role::Surface);
    let inner = width.saturating_sub(1).max(1);
    let bar = || fg("▎", Role::Accent).bg(Role::Surface);
    let blank = || fill(&[bar()], width, bg);
    let mut out = vec![blank()];
    let mut rows = prompt_rows(text, &LayoutCx { width: inner, ..*cx });
    rows.extend(image_rows(images, inner));
    for l in rows {
        let mut row = vec![bar()];
        row.extend(l.into_iter().map(|mut s| {
            if s.fg.is_none() {
                s.fg = Some(Role::Strong);
            }
            s
        }));
        out.push(fill(&row, width, bg));
    }
    out.push(blank());
    out
}

/// One line per image: `image 1 (image/png, 1.2 KB)`, numbered within the block.
fn image_rows(images: &[ImageRef], width: usize) -> Vec<Line> {
    images
        .iter()
        .enumerate()
        .map(|(i, img)| truncate(&[fg(format!("image {} ({})", i + 1, img.label()), Role::Faint)], width))
        .collect()
}

/// The rows of a user prompt's text, before the band is drawn around them.
fn prompt_rows(text: &str, cx: &LayoutCx) -> Vec<Line> {
    let Some(call) = skill_call(text) else {
        return markdown::render(&end_quotes(text), cx);
    };
    let head =
        vec![name_span(format!("/skill:{}", call.name)), fg(format!(" · {}", tilde(call.path, cx.home)), Role::Faint)];
    let mut rows = vec![truncate(&head, cx.width)];
    if !call.args.is_empty() {
        rows.extend(markdown::render(call.args, cx));
    }
    rows
}

fn header_line(icon: &str, icon_role: Role, name: &str, args: &Value, meta: Option<&ToolMeta>, width: usize) -> Line {
    let summary = summary(name, args, meta);
    let mut chars = name.chars();
    let title: String = chars.next().into_iter().flat_map(char::to_uppercase).chain(chars).collect();
    let mut l = vec![fg(format!("{icon} "), icon_role), name_span(title)];
    if !summary.is_empty() {
        l.push(fg(format!(" {summary}"), Role::Tool));
    }
    truncate(&l, width)
}

fn border(tone: Tone) -> Role {
    match tone {
        Tone::Pending => Role::AccentSoft,
        Tone::Success => Role::Border,
        Tone::Error => Role::ErrSoft,
    }
}

/// One body section of a card. A labelled section draws a titled separator above it.
struct Section {
    label: Option<&'static str>,
    rows: Vec<Line>,
}

struct Card {
    tone: Tone,
    /// Label on the top rule.
    title: Option<Line>,
    sections: Vec<Section>,
    footer: Option<Line>,
}

/// Rounded frame with `│` sides, an optional card fill, and footer facts on the bottom rule.
fn frame(card: &Card, width: usize, bg: Option<Role>) -> Vec<Line> {
    frame_at(card, width, bg).0
}

/// `frame`, plus the index of the first row of the `Output` section (`None` if there is none).
fn frame_at(card: &Card, width: usize, bg: Option<Role>) -> (Vec<Line>, Option<usize>) {
    let w = width.max(6);
    let cw = w - 4;
    let edge = |text: String| {
        let s = fg(text, border(card.tone));
        Span { bg, ..s }
    };
    let blank = || Span { bg, ..Span::new(" ") };
    let rule = |l: char, r: char, label: Option<Line>| -> Line {
        let mut out = vec![edge(format!("{l}─"))];
        let mut used = 3;
        if let Some(label) = label {
            let t = truncate(&label, w.saturating_sub(used + 2));
            used += line_width(&t) + 2;
            out.push(blank());
            out.extend(t);
            out.push(blank());
        }
        out.push(edge("─".repeat(w.saturating_sub(used))));
        out.push(edge(r.to_string()));
        fill(&out, w, bg)
    };
    let mut out = vec![rule('╭', '╮', card.title.clone())];
    let mut anchor = None;
    let mut first = true;
    for s in &card.sections {
        if s.rows.is_empty() && s.label.is_none() {
            continue;
        }
        if let Some(label) = s.label {
            out.push(rule('├', '┤', Some(vec![fg(label, Role::Tool)])));
        } else if !first {
            out.push(rule('├', '┤', None));
        }
        first = false;
        if s.label == Some("Output") {
            anchor = Some(out.len());
        }
        for row in &s.rows {
            for w_line in wrap(row, cw) {
                let row_bg = w_line.first().and_then(|s| s.bg).or(bg);
                let mut l = vec![edge("│ ".into())];
                l.extend(fill(&w_line, cw, row_bg));
                l.push(edge(" │".into()));
                out.push(l);
            }
        }
    }
    out.push(rule('╰', '╯', card.footer.clone()));
    (out, anchor)
}

/// Footer facts joined by faint dots.
fn facts(parts: &[Fact], tone: Tone) -> Line {
    let mut out = Line::new();
    for (i, p) in parts.iter().enumerate() {
        if i > 0 {
            out.push(fg(" · ", Role::Line));
        }
        out.push(fg(p.label(), if tone == Tone::Error { p.role() } else { Role::Faint }));
    }
    out
}

/// What a bash card shows.
struct Bash<'a> {
    command: &'a str,
    timeout: Option<f64>,
    output: &'a [String],
    /// Whether the output's cut-off is lifted.
    expanded: bool,
    /// How many of the last output lines show while it is not expanded.
    tail: usize,
    tone: Tone,
    footer: Vec<Fact>,
}

/// Bash box: `$ command`, an `Output` section (the last `tail` lines unless expanded), and the footer facts.
fn bash_box(b: Bash, width: usize, bg: Option<Role>) -> Vec<Line> {
    bash_box_at(b, width, bg).0
}

/// `bash_box`, plus the index of the first output row among the lines (`None` when there is no output).
fn bash_box_at(b: Bash, width: usize, bg: Option<Role>) -> (Vec<Line>, Option<usize>) {
    let Bash { command, timeout, output, expanded, tail, tone, mut footer } = b;
    let cmd_lines: Vec<&str> = command.lines().collect();
    let mut cmd_rows: Vec<Line> = cmd_lines
        .iter()
        .take(CMD_CUT)
        .enumerate()
        .map(|(i, l)| vec![fg(if i == 0 { "$ " } else { "  " }, Role::Faint), fg(*l, Role::Command)])
        .collect();
    if cmd_lines.len() > CMD_CUT {
        cmd_rows.push(more(cmd_lines.len() - CMD_CUT));
    }
    if cmd_rows.is_empty() {
        cmd_rows.push(vec![fg("$ ", Role::Faint)]);
    }
    let mut sections = vec![Section { label: None, rows: cmd_rows }];
    if !output.is_empty() {
        let skip = if expanded { 0 } else { output.len().saturating_sub(tail) };
        let mut rows = Vec::new();
        if skip > 0 {
            rows.push(more(skip));
        }
        rows.extend(output[skip..].iter().map(|l| vec![fg(l.as_str(), Role::Muted)]));
        sections.push(Section { label: Some("Output"), rows });
    }
    let at = footer.iter().position(|f| matches!(f, Fact::Wall(_) | Fact::Running(_))).map_or(0, |i| i + 1);
    if let Some(t) = timeout_part(timeout) {
        footer.insert(at, t);
    }
    let footer = (!footer.is_empty()).then(|| facts(&footer, tone));
    frame_at(&Card { tone, title: None, sections, footer }, width, bg)
}

/// Lines of a job block that is not a row: a finished bash job's card, or the rows under an expanded job.
pub fn job(b: &JobBlock, cx: &LayoutCx) -> Vec<Line> {
    match b {
        JobBlock::BashResult { command, output, tone, facts } => bash_box(
            Bash {
                command,
                timeout: None,
                output,
                expanded: cx.expanded,
                tail: cx.limits.bash_tail,
                tone: *tone,
                footer: facts.clone(),
            },
            cx.width,
            card_bg(cx),
        ),
        JobBlock::Details { task, agent, secs, cwd, last, output_tail } => {
            let inner = cx.width.saturating_sub(6);
            let mut rows = Vec::new();
            let mut row = |text: &str| {
                let body = vec![fg(text.replace('\t', "    "), Role::Muted)];
                rows.extend(wrap(&body, inner).into_iter().map(|mut l| {
                    l.insert(0, fg("    │ ", Role::Faint));
                    l
                }));
            };
            task.iter().for_each(|t| row(t));
            row(&format!("{agent} · {} · {cwd}", run_time(*secs)));
            if let Some(last) = last {
                row(&format!("last: {last}"));
            }
            output_tail.iter().flatten().for_each(|l| row(l));
            rows
        }
        JobBlock::Row { .. } => vec![job_row(b, cx, true)],
    }
}

/// A job's row: state mark (the spinner while running), name, and by kind its run time or its
/// model and tool count, the cost and the last activity (`with_last`).
pub fn job_row(b: &JobBlock, cx: &LayoutCx, with_last: bool) -> Line {
    let JobBlock::Row { name, state, kind, secs, model, tools, cost, last, .. } = b else { return Line::new() };
    let (mark, role) = match state {
        SubagentState::Queued => ('·', Role::Muted),
        SubagentState::Running => (cx.spin, Role::Accent),
        SubagentState::Done => ('✓', Role::Ok),
        SubagentState::Failed => ('✗', Role::Err),
    };
    let mut row = vec![fg(format!("  {mark} "), role), Span::new(name.clone())];
    match kind {
        // A bash job runs one command: its row says how long it has run, not what it called.
        JobKind::Bash => row.push(fg(format!(" · {}", run_time(*secs)), Role::Muted)),
        JobKind::Subagent => {
            if let Some(m) = model {
                row.push(fg(format!(" · {m}"), Role::Muted));
            }
            row.push(fg(format!(" · {tools} tools"), Role::Muted));
        }
    }
    if let CostState::Known(c) = cost {
        row.push(fg(" · ", Role::Muted));
        row.push(fg(format!("${c:.2}"), Role::Cost));
    }
    if with_last {
        row.push(fg(format!(" · {last}"), Role::Muted));
    }
    row
}

/// A running job's row with the inline marker (`▸`, row highlighted), and the keys that act on it
/// in a row of its own. `hints` are the keys as the UI shows them, with what each does.
pub fn focused_job(mut row: Line, hints: &[(String, &str)], width: usize) -> Vec<Line> {
    if let Some(first) = row.first_mut() {
        first.text = first.text.replacen("  ", "▸ ", 1);
    }
    let row = fill(&truncate(&row, width), width, Some(Role::Selected));
    let keys: Vec<String> = hints.iter().map(|(k, label)| format!("{k} {label}")).collect();
    let hint = format!("    {}", keys.join(" · "));
    vec![row, vec![fg(trunc(&hint, width), Role::Faint)]]
}

/// Plain indented result rows, cut at `cut` lines unless expanded.
fn text_rows(text: &str, expanded: bool, cut: usize, style: impl Fn(&str) -> (Role, Attrs)) -> Vec<Line> {
    let lines: Vec<&str> = text.lines().collect();
    let shown = if expanded { lines.len() } else { lines.len().min(cut) };
    let mut rows: Vec<Line> = lines[..shown]
        .iter()
        .map(|l| {
            let (role, attrs) = style(l);
            vec![fg(format!("  {l}"), role).attrs(attrs)]
        })
        .collect();
    if shown < lines.len() {
        rows.push(vec![fg(format!("  … {} more lines", lines.len() - shown), Role::Faint)]);
    }
    rows
}

fn error_rows(text: &str, limit: usize) -> Vec<Line> {
    let lines: Vec<&str> = text.lines().collect();
    let mut rows: Vec<Line> = lines[..lines.len().min(limit)].iter().map(|l| vec![fg(*l, Role::Muted)]).collect();
    if lines.len() > limit {
        rows.push(more(lines.len() - limit));
    }
    rows
}

fn command_of(args: &Value) -> &str {
    args["command"].as_str().unwrap_or("")
}

/// The rows of one tool result's blocks (see `ToolBlock::result`), or of a live call.
pub fn tool(blocks: &[ToolBlock], cx: &LayoutCx) -> Vec<Line> {
    let (width, expanded, bg) = (cx.width, cx.expanded, card_bg(cx));
    let mut lines: Vec<Line> = Vec::new();
    let muted = |text: String| vec![fg(text, Role::Muted)];
    for b in blocks {
        match b {
            ToolBlock::Header { name, args, meta, failed } => {
                let icon = if *failed { "✗" } else { "●" };
                lines.push(header_line(icon, Role::Faint, name, args, meta.as_ref(), width));
            }
            ToolBlock::Bash { command, output, facts, timeout, .. } => lines.extend(bash_box(
                Bash {
                    command,
                    timeout: *timeout,
                    output,
                    expanded,
                    tail: cx.limits.bash_tail,
                    tone: Tone::Success,
                    footer: facts.clone(),
                },
                width,
                bg,
            )),
            // The call only started a job: its result comes as a card of its own when the job
            // finishes, and the header marks the call.
            ToolBlock::BashBackground { .. } => {}
            ToolBlock::Error { text } => {
                let card = Card {
                    tone: Tone::Success,
                    title: None,
                    sections: vec![Section { label: None, rows: error_rows(text, cx.limits.error_lines) }],
                    footer: None,
                };
                lines.extend(frame(&card, width, bg));
            }
            ToolBlock::Plan { lines: n } => {
                if let Some(h) = lines.last_mut() {
                    h.push(fg(format!(" · {n} lines"), Role::Faint));
                    *h = truncate(h, width);
                }
            }
            ToolBlock::Diff { path, lang, diff, kind } => {
                let edit = *kind == DiffKind::Edit;
                let (rows, adds, dels) = diffview::rows(diff, lang, cx);
                let mut title = vec![
                    fg(if edit { "✎ Edit" } else { "✎ Write" }, Role::Tool),
                    fg(": ", Role::Faint),
                    fg(path.clone(), Role::Tool),
                    fg(" ", Role::Faint),
                ];
                if edit {
                    title.extend([
                        fg("⟦", Role::Faint),
                        fg(format!("+{adds}"), Role::Ok),
                        fg("/", Role::Faint),
                        fg(format!("-{dels}"), Role::Err),
                        fg("⟧", Role::Faint),
                    ]);
                } else {
                    title.push(fg(format!("· {adds} lines"), Role::Faint));
                }
                let card = Card {
                    tone: Tone::Success,
                    title: Some(title),
                    sections: vec![Section { label: None, rows }],
                    footer: None,
                };
                lines.extend(frame(&card, width, bg));
            }
            ToolBlock::Read { lines: n } => lines.push(muted(format!("  {n} lines"))),
            ToolBlock::Image { mime, bytes } => lines.push(muted(format!("  image ({mime}, {bytes} bytes)"))),
            ToolBlock::Count { what, n } => lines.push(muted(format!("  {n} {}", what.label()))),
            ToolBlock::Review { md, needs_fixes } => {
                let tone = if *needs_fixes { Tone::Error } else { Tone::Success };
                let rows = markdown::render(md, &LayoutCx { width: width.saturating_sub(4), ..*cx });
                let card = Card { tone, title: None, sections: vec![Section { label: None, rows }], footer: None };
                lines.extend(frame(&card, width, bg));
            }
            ToolBlock::Ask { questions, answers } => lines.extend(ask_rows(questions, answers, width)),
            ToolBlock::Chart(c) => {
                let Some(draw) = cx.chart else { continue };
                let w = width.min(CHART_WIDTH);
                let rows = draw(c, w.saturating_sub(4).max(2));
                let card = Card {
                    tone: Tone::Success,
                    title: None,
                    sections: vec![Section { label: None, rows }],
                    footer: None,
                };
                lines.extend(frame(&card, w, bg));
            }
            ToolBlock::Diagram(d) => {
                let Some(draw) = cx.diagram else { continue };
                let w = width.min(DIAGRAM_WIDTH);
                let inner = w.saturating_sub(4);
                let rows =
                    draw(&d.source, inner).unwrap_or_else(|| d.source.lines().map(|l| vec![Span::new(l)]).collect());
                let card = Card {
                    tone: Tone::Success,
                    title: None,
                    sections: vec![Section { label: None, rows }],
                    footer: None,
                };
                lines.extend(frame(&card, w, bg));
            }
            ToolBlock::Presented(record) => {
                use mu_base::present::ItemKind;
                let inner = width.saturating_sub(4).max(1);
                let sections = record.items.iter().map(|item| {
                    let kind = match item.kind {
                        ItemKind::Image => "Image",
                        ItemKind::Report => "Report",
                    };
                    let mut rows = wrap(&[name_span(format!("{} · {kind}", item.title))], inner);
                    rows.extend(wrap(&[fg(&item.path, Role::Faint)], inner));
                    if !item.caption.is_empty() {
                        rows.extend(wrap(&[Span::new(&item.caption)], inner));
                    }
                    Section { label: None, rows }
                });
                let notes = (!record.notes.is_empty()).then(|| Section {
                    label: None,
                    rows: record.notes.iter().flat_map(|note| wrap(&[fg(note, Role::Muted)], inner)).collect(),
                });
                let card = Card {
                    tone: Tone::Success,
                    title: Some(vec![name_span("Presented")]),
                    sections: sections.chain(notes).collect(),
                    footer: None,
                };
                lines.extend(frame(&card, width, bg));
            }
            ToolBlock::Todo { phases } => {
                let (rows, count) = todo_rows(phases, width);
                if let Some(h) = lines.last_mut() {
                    h.push(fg(count, Role::Faint));
                    *h = truncate(h, width);
                }
                lines.extend(rows);
            }
            ToolBlock::Text { text, heading } => lines.extend(text_rows(text, expanded, cx.limits.text_cut, |l| {
                if *heading && l.starts_with("## ") {
                    (Role::Tool, Attrs::BOLD)
                } else {
                    (Role::Muted, Attrs::default())
                }
            })),
            ToolBlock::Streaming { name, args } => lines.extend(streaming(name, args, cx)),
            ToolBlock::Running { name, args, tail, elapsed } => lines.extend(running(name, args, tail, *elapsed, cx)),
            ToolBlock::Pty { .. } => lines.extend(pty(b, cx).0),
        }
    }
    lines
}

/// A todo result as one checklist: a mark per task, phase names only when there are several. The
/// string is the count for the header's row.
fn todo_rows(phases: &[Phase], width: usize) -> (Vec<Line>, String) {
    let (done, total) = todo_counts(phases);
    let multi = phases.len() > 1;
    let indent = if multi { "    " } else { "  " };
    let mut rows = Vec::new();
    for p in phases {
        if multi {
            rows.push(truncate(&[fg(format!("  {}", p.name), Role::Muted)], width));
        }
        for t in &p.tasks {
            let (mark, mark_role, text_role) = todo_mark(t.status);
            let mut row = vec![fg(format!("{indent}{mark} "), mark_role), fg(t.content.clone(), text_role)];
            if t.status == Status::Blocked
                && let Some(b) = &t.blocker
            {
                row.push(fg(format!(" ({b})"), Role::Faint));
            }
            rows.push(truncate(&row, width));
        }
    }
    (rows, format!(" · {done}/{total}"))
}

/// An answered `ask`: context and the emphasized question above the answer the tool returned for
/// it (`id: answer` lines after the `User answers:` header). The model still gets only the tool text.
fn ask_rows(questions: &[AskQ], answers: &[Option<String>], width: usize) -> Vec<Line> {
    let inner = width.saturating_sub(2).max(1);
    let mut rows = Vec::new();
    let mut push = |text: &str, role: Option<Role>, attrs: Attrs| {
        for mut row in markdown::words(text, role, attrs, inner) {
            row.insert(0, Span::new("  ").attrs(Attrs::DIM));
            rows.push(row);
        }
    };
    for (q, answer) in questions.iter().zip(answers) {
        if let Some(c) = &q.context {
            push(c, None, Attrs::default());
        }
        push(&q.title(), None, Attrs::BOLD);
        if let Some(a) = answer {
            // Wrapped, not cut: a note after the choice, and every line of a multi-line answer, is part of it.
            push(a, Some(Role::Muted), Attrs::default());
        }
    }
    rows
}

/// A call that is executing: the bash box with its streaming tail, or a spinner header.
fn running(name: &str, args: &Value, tail: &[String], elapsed: u64, cx: &LayoutCx) -> Vec<Line> {
    if name == "bash" {
        let b = Bash {
            command: command_of(args),
            timeout: args["timeout"].as_f64(),
            output: tail,
            expanded: false,
            tail: cx.limits.bash_tail,
            tone: Tone::Pending,
            footer: vec![Fact::Running(elapsed)],
        };
        return bash_box(b, cx.width, card_bg(cx));
    }
    vec![header_line(&cx.spin.to_string(), Role::Accent, name, args, None, cx.width)]
}

/// A live bash card around an embedded terminal screen (`ToolBlock::Pty`). Returns the lines and
/// the cursor `(row, col)` within them.
pub fn pty(b: &ToolBlock, cx: &LayoutCx) -> (Vec<Line>, Option<(usize, usize)>) {
    let ToolBlock::Pty { args, rows, cursor, elapsed, waiting } = b else { return (Vec::new(), None) };
    let mut footer = vec![Fact::Running(*elapsed)];
    if *waiting {
        footer.push(Fact::Note("waiting for input".into()));
    }
    footer.push(Fact::KillHint);
    let b = Bash {
        command: command_of(args),
        timeout: args["timeout"].as_f64(),
        output: rows,
        expanded: true,
        tail: cx.limits.bash_tail,
        tone: Tone::Pending,
        footer,
    };
    let (lines, first) = bash_box_at(b, cx.width, card_bg(cx));
    // Terminal rows never wrap (they are at most the inner width), so the screen row `r` is
    // `first + r`. With no output rows there is nowhere to put the cursor.
    let cur = first.map(|first| (first + cursor.0, 2 + cursor.1));
    (lines, cur)
}

/// A tool call whose arguments are still streaming.
fn streaming(name: &str, args: &Value, cx: &LayoutCx) -> Vec<Line> {
    let (width, bg) = (cx.width, card_bg(cx));
    if name == "bash" {
        let b = Bash {
            command: command_of(args),
            timeout: args["timeout"].as_f64(),
            output: &[],
            expanded: false,
            tail: cx.limits.bash_tail,
            tone: Tone::Pending,
            footer: vec![],
        };
        return bash_box(b, width, bg);
    }
    let mut out = vec![header_line(&cx.spin.to_string(), Role::Accent, name, args, None, width)];
    let (body, footer) = match name {
        "write" => (args["content"].as_str(), true),
        "edit" => (args["input"].as_str(), false),
        _ => (None, false),
    };
    let Some(body) = body.filter(|b| !b.is_empty()) else { return out };
    let lines: Vec<&str> = body.lines().collect();
    let skip = lines.len().saturating_sub(cx.limits.stream_tail);
    let mut rows = Vec::new();
    if skip > 0 {
        rows.push(more(skip));
    }
    rows.extend(lines[skip..].iter().map(|l| {
        let role = if name == "edit" {
            if l.starts_with('+') {
                Role::Ok
            } else if l.starts_with("PUT") || l.starts_with("CUT") || l.starts_with('[') || l.starts_with("***") {
                Role::Strong
            } else {
                Role::Muted
            }
        } else {
            Role::Muted
        };
        vec![fg(*l, role)]
    }));
    let footer = footer.then(|| facts(&[Fact::Lines(lines.len())], Tone::Pending));
    out.extend(frame(
        &Card { tone: Tone::Pending, title: None, sections: vec![Section { label: None, rows }], footer },
        width,
        bg,
    ));
    out
}

/// The live marker of thinking in progress.
pub fn thinking_live(spin: char, secs: u64) -> Line {
    vec![fg(format!("{spin} "), Role::Accent), fg(format!("Thinking… {secs}s"), Role::Faint).attrs(Attrs::ITALIC)]
}

/// The marker after a thinking block.
pub fn thinking_done(secs: u64) -> Line {
    vec![fg(format!("◇ Thought for {secs}s"), Role::Faint).attrs(Attrs::ITALIC)]
}

/// Thinking text as muted italic markdown with a one-column gutter, then the marker when `secs` is known.
pub fn thinking(md: &Markdown, secs: Option<u64>, cx: &LayoutCx) -> Vec<Line> {
    let mut out = Vec::new();
    // A finished thinking block (it has its time) shows only the marker until it is expanded.
    if !md.src.trim().is_empty() && (secs.is_none() || cx.expanded) {
        out = md
            .render(&LayoutCx { width: cx.width.saturating_sub(2), ..*cx }, false)
            .into_iter()
            .map(|l| {
                let mut row = vec![Span::new(" ")];
                row.extend(l.into_iter().map(|mut s| {
                    s.fg = Some(Role::Thinking);
                    s.attrs = s.attrs.with(Attrs::ITALIC);
                    s
                }));
                row
            })
            .collect();
    }
    if let Some(s) = secs {
        out.push(thinking_done(s));
    }
    out
}

/// Gutter-only row joining separately committed thinking chunks.
pub fn thinking_gap() -> Line {
    vec![Span::new(" ")]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::line_text;
    use crate::text::highlight::Syntax;
    use mu_base::chart::Chart;

    fn text(lines: &[Line]) -> Vec<String> {
        lines.iter().map(|l| line_text(l)).collect()
    }

    fn bash(output: usize) -> ToolBlock {
        ToolBlock::Bash {
            command: "seq".into(),
            output: (1..=output).map(|i| format!("row{i}")).collect(),
            tone: Tone::Success,
            facts: vec![Fact::Wall(2.0)],
            timeout: None,
        }
    }

    #[test]
    fn a_bash_card_keeps_the_last_ten_lines_unless_expanded() {
        let syntax = Syntax::new();
        let cx = LayoutCx::new(40, &syntax);
        let t = text(&tool(&[bash(30)], &cx));
        assert_eq!(t.len(), 1 + 1 + 1 + 1 + 10 + 1);
        assert!(t[3].starts_with("│ … 20 more lines"), "{t:?}");
        assert!(t[4].starts_with("│ row21") && t[13].starts_with("│ row30"), "{t:?}");
        assert_eq!(tool(&[bash(30)], &cx.expanded(true)).len(), 1 + 1 + 1 + 30 + 1);
    }

    #[test]
    fn the_cut_offs_follow_the_limits_the_cx_carries() {
        use crate::layout::Limits;
        let syntax = Syntax::new();
        let cx = LayoutCx::new(40, &syntax).limits(Limits { bash_tail: 3, ..Limits::default() });
        let t = text(&tool(&[bash(30)], &cx));
        assert_eq!(t.len(), 1 + 1 + 1 + 1 + 3 + 1, "{t:?}");
        assert!(t[3].starts_with("│ … 27 more lines"), "{t:?}");
        let wide = LayoutCx::new(40, &syntax).limits(Limits { bash_tail: 50, ..Limits::default() });
        assert_eq!(tool(&[bash(30)], &wide).len(), 1 + 1 + 1 + 30 + 1, "a longer tail shows it all");

        let errors = |limit| {
            let cx = LayoutCx::new(40, &syntax).limits(Limits { error_lines: limit, ..Limits::default() });
            let body = (1..=20).map(|i| format!("e{i}")).collect::<Vec<_>>().join("\n");
            text(&tool(&[ToolBlock::Error { text: body }], &cx))
        };
        assert!(errors(2).iter().any(|l| l.contains("18 more lines")));
        assert!(errors(30).iter().all(|l| !l.contains("more lines")));
    }

    #[test]
    fn cards_are_filled_only_when_asked() {
        let syntax = Syntax::new();
        let cx = LayoutCx::new(40, &syntax);
        let bg = |cx: &LayoutCx| tool(&[bash(1)], cx)[0][0].bg;
        assert_eq!(bg(&cx), None);
        assert_eq!(bg(&cx.filled_cards(true)), Some(Role::Surface));
    }

    #[test]
    fn a_chart_is_drawn_by_the_hook_inside_a_card_and_nowhere_without_one() {
        let syntax = Syntax::new();
        let chart = mu_base::chart::parse(&serde_json::json!({"kind": "spark", "values": [1, 2]})).unwrap();
        let block = [ToolBlock::Chart(chart)];
        let cx = LayoutCx::new(40, &syntax);
        assert!(tool(&block, &cx).is_empty());
        let seen = std::cell::Cell::new(0);
        let draw = |_: &Chart, w: usize| {
            seen.set(w);
            vec![vec![Span::new("~")]]
        };
        let t = text(&tool(&block, &cx.chart(&draw)));
        assert_eq!(seen.get(), 36);
        assert!(t[1].starts_with("│ ~") && t.len() == 3, "{t:?}");
    }

    #[test]
    fn a_marked_job_lists_its_keys_after_the_row() {
        let rows = focused_job(
            vec![Span::new("  ⠋ "), Span::new("b1")],
            &[("k".into(), "cancel"), ("Esc".into(), "unmark")],
            40,
        );
        let t = text(&rows);
        assert_eq!(t[0].trim_end(), "▸ ⠋ b1");
        assert_eq!(t[1], "    k cancel · Esc unmark");
        assert_eq!(rows[0].last().and_then(|s| s.bg), Some(Role::Selected));
    }

    #[test]
    fn a_user_prompt_is_strong_unless_markdown_says_otherwise() {
        let syntax = Syntax::new();
        let cx = LayoutCx::new(12, &syntax);
        let rows = user_prompt("hi", &[], &cx);
        assert_eq!(rows.len(), 3);
        assert!(rows[1].iter().all(|s| s.bg == Some(Role::Surface)));
        assert_eq!(rows[1][1].fg, Some(Role::Strong));
        assert!(user_prompt("# hi", &[], &cx)[1].iter().any(|s| s.fg == Some(Role::Heading)));
    }

    #[test]
    fn a_notice_is_a_row_per_line() {
        let rows = notice("a\nb", NoticeTone::Error);
        assert_eq!(text(&rows), ["a", "b"]);
        assert_eq!(rows[0][0].fg, Some(Role::Err));
        assert!(notice("a", NoticeTone::Info)[0][0].attrs.has(Attrs::DIM));
    }
}
