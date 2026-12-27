//! Keyboard navigation and selection over the transcript's outline projection.

use crate::keys;
use crate::views::transcript::{self, RowId, RowKind, TranscriptState, UnitKey, presentation};
use mu_base::todo::{Phase, Status};
use mu_front::agent_view::AgentView;
use mu_front::block::parts::todo_mark;
use mu_front::block::{AskQ, Block, BlockId, JobBlock, LIVE_CAP, ToolBlock};
use mu_front::keymap::{self as k, Keymap};
use mu_front::keys::Key;
use serde_json::Value;
use std::collections::HashSet;

const PAGE: isize = 10;

#[derive(Default)]
pub struct Cursor {
    pub at: Option<RowId>,
    pub marks: HashSet<RowId>,
    pub range: HashSet<RowId>,
    anchor: Option<RowId>,
    count: Option<usize>,
    goto: bool,
}

#[derive(Debug, PartialEq)]
pub enum Out {
    Nothing,
    Leave,
    Quote(Vec<String>),
    Copy(String),
    Fold(RowId, bool),
    Open(BlockId),
    QuickLook(BlockId),
    /// The command needs the outputs of these results, which the view lacks: they are read, and the command runs
    /// again.
    Read(Vec<BlockId>, &'static str),
}

pub fn index(keys: &[UnitKey], row: RowId) -> Option<usize> {
    keys.iter().position(|key| key.row() == Some(row))
}

/// Visibility fallback, never an index in a different projection.
pub fn visible_row(row: RowId, old: &[UnitKey], new: &[UnitKey]) -> Option<RowId> {
    if index(new, row).is_some() {
        return Some(row);
    }
    let previous = index(old, row).map(|i| &old[i]);
    let sources = previous.map(UnitKey::sources).unwrap_or_else(|| vec![row.anchor]);
    let overlap = |key: &UnitKey| key.sources().iter().any(|id| sources.contains(id));
    if row.kind != RowKind::Block
        && let Some(same_kind) = new.iter().find(|k| k.row().is_some_and(|r| r.kind == row.kind) && overlap(k))
    {
        return same_kind.row();
    }
    // Deepest visible container (preorder), or a surviving source of a removed group.
    new.iter()
        .rev()
        .find(|k| k.row().is_some() && overlap(k))
        .and_then(UnitKey::row)
        .or_else(|| previous?.ancestors().into_iter().filter_map(|a| index(new, a)).max().and_then(|i| new[i].row()))
}

impl Cursor {
    pub fn init_last(&mut self, rows: &[UnitKey]) {
        self.at = rows.iter().rev().find_map(UnitKey::row);
    }

    pub fn point(&mut self, row: RowId) {
        self.at = Some(row);
        self.clear_range();
    }

    fn clear_range(&mut self) {
        self.anchor = None;
        self.range.clear();
    }

    pub fn reconcile(&mut self, v: &AgentView, st: &TranscriptState, old: &[UnitKey], new: &[UnitKey]) {
        if let Some(row) = self.at {
            self.at = visible_row(row, old, new);
        }
        if self.anchor.is_some_and(|a| index(new, a).is_none()) {
            self.anchor = None;
        }
        if self.marks.is_empty() && self.range.is_empty() {
            return;
        }
        let visible: HashSet<_> = new.iter().filter_map(UnitKey::row).collect();
        if self.marks.union(&self.range).all(|row| visible.contains(row)) {
            return;
        }
        let all = transcript::all_keys(v, st);
        let retained: HashSet<_> = all.iter().filter_map(UnitKey::row).collect();
        let replace = |row: RowId| {
            if retained.contains(&row) {
                return Some(row); // hidden, not gone
            }
            // Transfer a regrouped selection only to the same kind of row with surviving sources.
            let sources = index(old, row).map(|i| old[i].sources()).unwrap_or_else(|| vec![row.anchor]);
            all.iter().find_map(|k| {
                k.row().filter(|r| r.kind == row.kind && k.sources().iter().any(|id| sources.contains(id)))
            })
        };
        self.marks = self.marks.iter().copied().filter_map(replace).collect();
        self.range = self.range.iter().copied().filter_map(replace).collect();
    }

    pub fn key(&mut self, key: &Key, v: &AgentView, st: &TranscriptState, rows: &[UnitKey], km: &Keymap) -> Out {
        if let Some(d) = keys::digit(key)
            && (d != 0 || self.count.is_some())
        {
            self.goto = false;
            self.count = Some(self.count.unwrap_or(0).saturating_mul(10).saturating_add(d as usize));
            return Out::Nothing;
        }
        if let Some(bind) = k::all().filter(|b| b.ctx == "reply").find(|b| km.hit(b, key)) {
            self.run(bind.name, v, st, rows)
        } else {
            self.goto = false;
            self.count = None;
            Out::Nothing
        }
    }

    pub fn run(&mut self, name: &str, v: &AgentView, st: &TranscriptState, rows: &[UnitKey]) -> Out {
        let goto = std::mem::take(&mut self.goto);
        let count = self.count.take();
        let n = count.unwrap_or(1).min(isize::MAX as usize) as isize;
        match name {
            "cancel" if count.is_some() || goto => return Out::Nothing,
            "cancel" if !self.range.is_empty() => {
                self.clear_range();
                return Out::Nothing;
            }
            "cancel" | "close" => return Out::Leave,
            "clear" => {
                self.clear_range();
                self.marks.clear();
                return Out::Nothing;
            }
            _ => {}
        }
        if self.at.is_none() {
            self.init_last(rows);
        }
        let Some(row) = self.at else { return Out::Nothing };
        let Some(pos) = index(rows, row) else { return Out::Nothing };
        let key = &rows[pos];
        match name {
            "up" | "block_prev" => self.step(rows, pos, -n, false),
            "down" | "block_next" => self.step(rows, pos, n, false),
            "extend_up" | "range_up" => self.step(rows, pos, -n, true),
            "extend_down" | "range_down" => self.step(rows, pos, n, true),
            "page_up" => self.step(rows, pos, -n.saturating_mul(PAGE), false),
            "page_down" => self.step(rows, pos, n.saturating_mul(PAGE), false),
            "half_up" => self.step(rows, pos, -n.saturating_mul(PAGE / 2), false),
            "half_down" => self.step(rows, pos, n.saturating_mul(PAGE / 2), false),
            "top" => self.step(rows, pos, -isize::MAX, false),
            "bottom" => self.step(rows, pos, isize::MAX, false),
            "goto_prefix" if goto => self.step(rows, pos, -isize::MAX, false),
            "goto_prefix" => self.goto = true,
            "prev_reply" | "next_reply" => {
                let entries = v.entries();
                if let Some(at) = entries.iter().position(|e| e.id == row.anchor) {
                    let reply = |e: &&mu_front::block::Entry| matches!(e.block, Block::Prose { .. });
                    let target = if name == "next_reply" {
                        entries.iter().skip(at + 1).filter(reply).nth(n as usize - 1)
                    } else {
                        entries.iter().take(at).rev().filter(reply).nth(n as usize - 1)
                    };
                    if let Some(e) = target {
                        self.point(RowId::block(e.id));
                    }
                }
            }
            "left" if key.expanded() == Some(true) => return Out::Fold(row, false),
            "left" => {
                if let Some(parent) = key.parent() {
                    self.point(parent);
                }
            }
            "right" if key.expanded() == Some(false) => return Out::Fold(row, true),
            "right" => {
                if let Some(child) = rows[pos + 1..]
                    .iter()
                    .take_while(|k| k.ancestors().contains(&row))
                    .filter(|k| k.parent() == Some(row))
                    .find_map(UnitKey::row)
                {
                    self.point(child);
                }
            }
            "fold" => {
                if let Some(open) = key.expanded() {
                    return Out::Fold(row, !open);
                }
            }
            "mark" if !self.range.is_empty() => {
                self.marks.extend(self.range.drain());
                self.anchor = None;
            }
            "mark" => {
                if !self.marks.remove(&row) {
                    self.marks.insert(row);
                }
            }
            "quote" | "copy" => {
                let selected: HashSet<_> = self.marks.union(&self.range).copied().collect();
                let everything;
                let keys: Vec<&UnitKey> = if selected.is_empty() {
                    vec![key]
                } else {
                    let shown = selected.iter().all(|r| index(rows, *r).is_some());
                    let rows = if shown {
                        rows
                    } else {
                        everything = transcript::all_keys(v, st);
                        &everything[..]
                    };
                    rows.iter().filter(|k| k.row().is_some_and(|r| selected.contains(&r))).collect()
                };
                let outputs = output_rows(v, keys.iter().copied());
                if lacks_output(v, &outputs) {
                    return Out::Read(outputs, if name == "quote" { "quote" } else { "copy" });
                }
                let texts: Vec<String> = keys.into_iter().filter_map(|k| row_text(v, k)).collect();
                if !texts.is_empty() {
                    return if name == "quote" { Out::Quote(texts) } else { Out::Copy(texts.join("\n\n")) };
                }
            }
            "copy_block" => {
                let outputs = output_sources(v, &key.sources());
                if lacks_output(v, &outputs) {
                    return Out::Read(outputs, "copy_block");
                }
                let ids: HashSet<_> = key.sources().into_iter().collect();
                let texts: Vec<_> = v
                    .entries()
                    .iter()
                    .filter(|e| ids.contains(&e.id))
                    .filter_map(|e| source_text(v, &e.block))
                    .collect();
                if !texts.is_empty() {
                    return Out::Copy(texts.join("\n\n"));
                }
            }
            "open_in_tile" if row.kind == RowKind::Block && !key.is_prompt() => {
                let outputs = output_sources(v, &[row.anchor]);
                return if lacks_output(v, &outputs) {
                    Out::Read(outputs, "open_in_tile")
                } else {
                    Out::Open(row.anchor)
                };
            }
            "quick_look" if row.kind == RowKind::Block => return Out::QuickLook(row.anchor),
            _ => {}
        }
        Out::Nothing
    }

    fn step(&mut self, rows: &[UnitKey], pos: usize, delta: isize, extend: bool) {
        let to = if delta < 0 {
            rows[..pos]
                .iter()
                .rev()
                .enumerate()
                .filter(|(_, key)| key.row().is_some())
                .take(delta.unsigned_abs())
                .last()
                .map_or(pos, |(i, _)| pos - i - 1)
        } else {
            rows[pos + 1..]
                .iter()
                .enumerate()
                .filter(|(_, key)| key.row().is_some())
                .take(delta as usize)
                .last()
                .map_or(pos, |(i, _)| pos + i + 1)
        };
        if extend {
            let anchor = self.anchor.and_then(|a| index(rows, a)).unwrap_or(pos);
            self.anchor = rows[anchor].row();
            self.range = rows[anchor.min(to)..=anchor.max(to)].iter().filter_map(UnitKey::row).collect();
            self.at = rows[to].row();
        } else if let Some(row) = rows[to].row() {
            self.point(row);
        }
    }
}

pub fn row_text(v: &AgentView, key: &UnitKey) -> Option<String> {
    key.summary().map(str::to_string).or_else(|| {
        let parts: Vec<_> = key.ids().iter().filter_map(|id| block_text(v, &v.entry(*id)?.block)).collect();
        (!parts.is_empty()).then(|| parts.join("\n\n"))
    })
}

/// The entries among `ids` an action uses and the window must keep until the action finishes, in order: both
/// deferred results and any other selected entries (such as prose in an older turn).
pub fn output_sources(_v: &AgentView, ids: &[BlockId]) -> Vec<BlockId> {
    let mut kept = Vec::new();
    for id in ids {
        if !kept.contains(id) {
            kept.push(*id);
        }
    }
    kept
}

/// The results whose outputs `row_text` of these rows would use.
pub fn output_rows<'a>(v: &AgentView, keys: impl IntoIterator<Item = &'a UnitKey>) -> Vec<BlockId> {
    let ids: Vec<BlockId> = keys.into_iter().filter(|k| k.summary().is_none()).flat_map(UnitKey::ids).collect();
    output_sources(v, &ids)
}

/// Whether the view lacks the output of any of `ids` (a stub): it is read before the action goes on.
pub fn lacks_output(v: &AgentView, ids: &[BlockId]) -> bool {
    ids.iter().any(|id| v.needs_body(*id))
}

fn source_text(v: &AgentView, block: &Block) -> Option<String> {
    let shown = presentation::present(block);
    match (shown, block_text(v, block)) {
        (None, text) => text,
        (Some(p), payload) => {
            let head =
                [p.label, p.subject, p.facts].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
            Some(match payload {
                Some(text) => format!("{head}\n{text}"),
                None => format!("{head}\n[No retained text output]"),
            })
        }
    }
}

/// Whole-block copy and quote use the active terminal screen or the block's retained source.
pub fn block_text(v: &AgentView, b: &Block) -> Option<String> {
    if let Block::Call(c) = b
        && let Some(pty) = v.pty.as_ref().filter(|p| p.id == c.id)
    {
        let command = crate::views::transcript::command_of(&c.args);
        return Some(bash_text(command, &pty.screen_text()));
    }
    text_of(b)
}

pub fn text_of(b: &Block) -> Option<String> {
    let said = |line: crate::ux::Sentence| Some(line.as_str().to_string());
    match b {
        Block::Prose { md, .. } | Block::Thinking { md, .. } if !md.src.trim().is_empty() => Some(md.src.clone()),
        Block::UserPrompt { text, .. } => Some(text.clone()),
        Block::Notice { text, .. } | Block::Error { text } | Block::Usage { text } => Some(text.clone()),
        Block::Woken { jobs, notify } => said(transcript::woken_text(*jobs, *notify)),
        Block::Retry { attempt, max, reason, delay } => said(transcript::retry_history(*attempt, *max, reason, *delay)),
        Block::Compaction(c) => said(transcript::compaction_text(*c)),
        Block::ParkedPlan { path, .. } => said(transcript::parked_text(&path.display().to_string())),
        Block::Answered { summary, host, answer, .. } => said(transcript::answered_text(summary, host, answer)),
        Block::Call(c) => tool_text(&c.live_block(LIVE_CAP)),
        Block::Result { blocks, .. } => {
            let parts: Vec<String> = blocks.iter().filter_map(tool_text).collect();
            (!parts.is_empty()).then(|| parts.join("\n"))
        }
        Block::Tool(tl) => tool_text(tl),
        Block::Job(JobBlock::BashResult { command, output, .. }) => Some(bash_text(command, &output.join("\n"))),
        Block::Job(JobBlock::Details { task, last, output_tail, .. }) => {
            let last = last.as_ref().map(|l| format!("last: {l}"));
            joined(task.iter().chain(output_tail.iter().flatten()).chain(&last).cloned())
        }
        _ => None,
    }
}

fn tool_text(b: &ToolBlock) -> Option<String> {
    match b {
        ToolBlock::Bash { command, output, .. } => Some(bash_text(command, &output.join("\n"))),
        ToolBlock::Text { text, .. } | ToolBlock::Error { text } => Some(text.clone()),
        ToolBlock::Diff { diff, .. } => Some(diff.clone()),
        ToolBlock::Review { md, .. } => Some(md.clone()),
        ToolBlock::Ask { questions, answers } => ask_text(questions, answers),
        ToolBlock::Todo { phases } => todo_text(phases),
        ToolBlock::Diagram(diagram) => Some(diagram.source.clone()),
        ToolBlock::Presented(shown) => {
            let items = shown.items.iter().flat_map(|i| [&i.title, &i.caption, &i.path]);
            joined(items.chain(&shown.notes).filter(|s| !s.is_empty()).cloned())
        }
        ToolBlock::Streaming { name, args } => bash_command(name, args).map(|c| bash_text(c, "")),
        ToolBlock::Running { name, args, tail, .. } => {
            let output = tail.join("\n");
            match bash_command(name, args) {
                Some(command) => Some(bash_text(command, &output)),
                None => (!output.is_empty()).then_some(output),
            }
        }
        _ => None,
    }
}

fn joined(lines: impl Iterator<Item = String>) -> Option<String> {
    let lines: Vec<String> = lines.collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

fn ask_text(questions: &[AskQ], answers: &[Option<String>]) -> Option<String> {
    joined(questions.iter().enumerate().flat_map(|(i, q)| {
        let answer = answers.get(i).cloned().flatten();
        q.context.clone().into_iter().chain([q.title()]).chain(answer)
    }))
}

fn todo_text(phases: &[Phase]) -> Option<String> {
    let multi = phases.len() > 1;
    joined(phases.iter().flat_map(|p| {
        let tasks = p.tasks.iter().map(|task| {
            let line = format!("{} {}", todo_mark(task.status).0, task.content);
            match (task.status, &task.blocker) {
                (Status::Blocked, Some(blocker)) => format!("{line} ({blocker})"),
                _ => line,
            }
        });
        multi.then(|| p.name.clone()).into_iter().chain(tasks)
    }))
}

fn bash_command<'a>(name: &str, args: &'a Value) -> Option<&'a str> {
    args["command"].as_str().filter(|c| name == "bash" && !c.is_empty())
}

fn bash_text(command: &str, output: &str) -> String {
    if output.is_empty() { format!("$ {command}") } else { format!("$ {command}\n{output}") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_front::block::NoticeTone;
    use mu_front::keys::KeyCode;

    fn view(texts: &[&str]) -> AgentView {
        let mut v = AgentView::new(true, false);
        for t in texts {
            v.local(Block::Notice { text: (*t).into(), tone: NoticeTone::Info });
        }
        v
    }

    fn key(c: &mut Cursor, v: &AgentView, code: KeyCode) -> Out {
        let st = TranscriptState::default();
        c.key(&Key::plain(code), v, &st, &transcript::keys(v, &st), &Keymap::defaults())
    }

    fn press(c: &mut Cursor, v: &AgentView, ch: char) -> Out {
        key(c, v, KeyCode::Char(ch))
    }

    fn id(v: &AgentView, i: usize) -> Option<RowId> {
        Some(RowId::block(v.entries()[i].id))
    }

    #[test]
    fn the_cursor_starts_at_the_end_and_moves_by_block() {
        let v = view(&["a", "b", "c"]);
        let mut c = Cursor::default();
        press(&mut c, &v, 'k');
        assert_eq!(c.at, id(&v, 1));
        press(&mut c, &v, 'j');
        press(&mut c, &v, 'j');
        assert_eq!(c.at, id(&v, 2), "down stops at the last block");
        press(&mut c, &v, 'g');
        assert_eq!(c.at, id(&v, 2), "one g is not the top");
        press(&mut c, &v, 'g');
        assert_eq!(c.at, id(&v, 0), "g g goes to the top");
        press(&mut c, &v, 'G');
        assert_eq!(c.at, id(&v, 2));
    }

    #[test]
    fn marks_are_copied_in_transcript_order() {
        let v = view(&["a", "b", "c"]);
        let mut c = Cursor::default();
        // Marks the last block, then the first: copied in transcript order.
        press(&mut c, &v, ' ');
        press(&mut c, &v, 'k');
        press(&mut c, &v, 'k');
        press(&mut c, &v, ' ');
        assert_eq!(press(&mut c, &v, 'y'), Out::Copy("a\n\nc".into()), "the marks, in order");
        assert_eq!(key(&mut c, &v, KeyCode::Esc), Out::Leave, "marks alone do not trap Escape");
    }

    #[test]
    fn enter_quotes_the_cursor_block_when_nothing_is_marked_and_q_leaves() {
        let v = view(&["only"]);
        let mut c = Cursor::default();
        assert_eq!(key(&mut c, &v, KeyCode::Enter), Out::Quote(vec!["only".into()]));
        assert_eq!(press(&mut c, &v, 'q'), Out::Leave);
    }

    #[test]
    fn a_range_shrinks_toward_its_anchor_and_esc_cancels_the_count_first() {
        let v = view(&["a", "b", "c"]);
        let mut c = Cursor::default();
        press(&mut c, &v, 'K');
        assert_eq!(press(&mut c, &v, 'y'), Out::Copy("b\n\nc".into()));
        press(&mut c, &v, 'J');
        assert_eq!(press(&mut c, &v, 'y'), Out::Copy("c".into()));
        press(&mut c, &v, '3');
        assert_eq!(key(&mut c, &v, KeyCode::Esc), Out::Nothing);
        assert!(!c.range.is_empty());
        assert_eq!(key(&mut c, &v, KeyCode::Esc), Out::Nothing);
        assert!(c.range.is_empty());
        assert_eq!(key(&mut c, &v, KeyCode::Esc), Out::Leave);
    }

    #[test]
    fn folding_moves_focus_to_the_group_but_keeps_hidden_marks_and_subtree_copy() {
        let mut v = view(&[]);
        v.on_event(mu_base::events::AgentEvent::user_prompt("question\nfull prompt"));
        let first = v.push_block(Block::Tool(ToolBlock::Text { text: "first".into(), heading: false }));
        v.push_block(Block::Tool(ToolBlock::Text { text: "second".into(), heading: false }));
        let mut st = TranscriptState::default();
        let group = RowId { anchor: first, kind: RowKind::Work };
        let child = RowId::block(first);
        transcript::set_open(&mut v, &mut st, group, true);
        let old = transcript::keys(&v, &st);
        let mut c = Cursor::default();
        c.point(group);
        assert_eq!(c.run("right", &v, &st, &old), Out::Nothing);
        assert_eq!(c.at, Some(child));
        c.run("mark", &v, &st, &old);
        transcript::set_open(&mut v, &mut st, group, false);
        let closed = transcript::keys(&v, &st);
        c.reconcile(&v, &st, &old, &closed);
        assert_eq!(c.at, Some(group));
        assert_eq!(c.run("right", &v, &st, &closed), Out::Fold(group, true));
        c.run("mark", &v, &st, &closed);
        assert_eq!(c.run("copy", &v, &st, &closed), Out::Copy("2 tool calls\n\nfirst".into()));
        assert_eq!(c.run("copy_block", &v, &st, &closed), Out::Copy("Tool\nfirst\n\nTool\nsecond".into()));
    }

    #[test]
    fn status_lines_are_copied_as_they_read() {
        use mu_front::block::Compaction;
        let blocks = [
            (Block::Usage { text: "12 in · 3 out".into() }, "12 in · 3 out"),
            (Block::Woken { jobs: true, notify: false }, "Turn started without a prompt · a finished job"),
            (
                Block::Retry { attempt: 2, max: 5, reason: "timeout".into(), delay: std::time::Duration::from_secs(4) },
                "Retry delay: 4s (timeout) [attempt 2/5]",
            ),
            (Block::Compaction(Compaction::Running), "Compacting context…"),
            (Block::Compaction(Compaction::Done { before: 100, after: 1 }), "Compacted 100→1 token"),
            (Block::ParkedPlan { id: "p1".into(), path: "/plans/p1.md".into() }, "Plan parked · /plans/p1.md"),
            (
                Block::Answered { approval: true, summary: "bash".into(), host: "mac".into(), answer: "once".into() },
                "Bash · answered on mac: once",
            ),
        ];
        for (block, text) in blocks {
            assert_eq!(text_of(&block).as_deref(), Some(text), "{block:?}");
        }
    }

    #[test]
    fn review_ask_todo_and_running_calls_are_copied_with_their_text() {
        use mu_base::todo::Task;
        let task = |content: &str, status, blocker: Option<&str>| Task {
            content: content.into(),
            status,
            blocker: blocker.map(Into::into),
        };
        let phase = |name: &str, tasks| Phase { name: name.into(), tasks };
        let question = |context: Option<&str>, question: &str| AskQ {
            header: None,
            question: question.into(),
            context: context.map(Into::into),
        };
        let blocks = [
            (ToolBlock::Review { md: "## Review: PASS".into(), needs_fixes: false }, "## Review: PASS"),
            (
                ToolBlock::Ask {
                    questions: vec![question(Some("Two ways."), "Which?"), question(None, "Sure?")],
                    answers: vec![Some("the first".into()), None],
                },
                "Two ways.\nWhich?\nthe first\nSure?",
            ),
            (
                ToolBlock::Todo {
                    phases: vec![
                        phase("Build", vec![task("code", Status::Completed, None)]),
                        phase("Ship", vec![task("merge", Status::Blocked, Some("review"))]),
                    ],
                },
                "Build\n✓ code\nShip\n! merge (review)",
            ),
            (
                ToolBlock::Running {
                    name: "bash".into(),
                    args: serde_json::json!({"command": "make"}),
                    tail: vec!["ok".into()],
                    elapsed: 1,
                },
                "$ make\nok",
            ),
        ];
        for (block, text) in blocks {
            let mut v = view(&[]);
            v.push_block(Block::Tool(block));
            assert_eq!(press(&mut Cursor::default(), &v, 'y'), Out::Copy(text.into()));
        }
    }

    #[test]
    fn whole_block_copy_and_quote_use_only_the_matching_live_terminal() {
        use mu_base::events::AgentEvent;
        let mut v = view(&[]);
        let mut start = |id: &str, command: &str, pty: bool| {
            v.on_event(AgentEvent::ToolStart {
                id: id.into(),
                name: "bash".into(),
                args: serde_json::json!({"command": command, "pty": pty}),
                builtin: true,
            });
            v.entries().last().unwrap().id
        };
        let other = start("other", "make", false);
        let terminal = start("screen", "watch build", true);
        let (input, _keys) = tokio::sync::mpsc::unbounded_channel();
        let (reply, _size) = tokio::sync::oneshot::channel();
        v.on_event(AgentEvent::PtyOpen { id: "screen".into(), input, reply });
        v.pty.as_mut().unwrap().set_size(10, 4);
        v.on_event(AgentEvent::ToolOutput { id: "screen".into(), chunk: "1234567890AB\r\n\r\nready".into() });
        v.on_event(AgentEvent::ToolOutput { id: "other".into(), chunk: "done".into() });

        let text = "$ watch build\n1234567890AB\n\nready";
        let st = TranscriptState::default();
        let rows = transcript::keys(&v, &st);
        let row = RowId::block(terminal);
        assert_eq!(row_text(&v, &rows[index(&rows, row).unwrap()]).as_deref(), Some(text));
        assert_eq!(block_text(&v, &v.entry(terminal).unwrap().block).as_deref(), Some(text));
        assert_eq!(block_text(&v, &v.entry(other).unwrap().block).as_deref(), Some("$ make\ndone"));
        let mut c = Cursor::default();
        c.point(row);
        assert_eq!(c.run("copy", &v, &st, &rows), Out::Copy(text.into()));
        assert_eq!(c.run("quote", &v, &st, &rows), Out::Quote(vec![text.into()]));
        assert_eq!(c.run("copy_block", &v, &st, &rows), Out::Copy(format!("Run · watch build · Running\n{text}")));
    }

    #[test]
    fn a_block_without_text_copies_nothing() {
        let v = view(&[]);
        let mut c = Cursor::default();
        assert_eq!(press(&mut c, &v, 'Y'), Out::Nothing);
        assert_eq!(press(&mut c, &v, 'o'), Out::Nothing, "no block, nothing to open");
    }

    #[test]
    fn z_on_a_leaf_does_not_invent_a_disclosure() {
        let v = view(&["notice"]);
        assert_eq!(press(&mut Cursor::default(), &v, 'z'), Out::Nothing);
    }
}
