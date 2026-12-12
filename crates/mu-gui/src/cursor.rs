//! Keyboard navigation and selection over the transcript's outline projection.

use crate::keys;
use crate::views::transcript::{self, RowId, RowKind, TranscriptState, UnitKey, presentation};
use mu_front::agent_view::AgentView;
use mu_front::block::{Block, BlockId, JobBlock, ToolBlock};
use mu_front::keymap::{self as k, Keymap};
use mu_front::keys::Key;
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
    Reveal(BlockId),
    Open(BlockId),
    QuickLook(BlockId),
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
                        self.clear_range();
                        return Out::Reveal(e.id);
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
                let texts = if selected.is_empty() {
                    row_text(v, key).into_iter().collect()
                } else if selected.iter().all(|r| index(rows, *r).is_some()) {
                    selected_texts(v, rows, &selected)
                } else {
                    selected_texts(v, &transcript::all_keys(v, st), &selected)
                };
                if !texts.is_empty() {
                    return if name == "quote" { Out::Quote(texts) } else { Out::Copy(texts.join("\n\n")) };
                }
            }
            "copy_block" => {
                let ids: HashSet<_> = key.sources().into_iter().collect();
                let texts: Vec<_> =
                    v.entries().iter().filter(|e| ids.contains(&e.id)).filter_map(|e| source_text(&e.block)).collect();
                if !texts.is_empty() {
                    return Out::Copy(texts.join("\n\n"));
                }
            }
            "open_in_tile" if row.kind == RowKind::Block => return Out::Open(row.anchor),
            "quick_look" if matches!(row.kind, RowKind::Block | RowKind::Turn) => return Out::QuickLook(row.anchor),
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
        let parts: Vec<_> = key.ids().iter().filter_map(|id| text_of(&v.entry(*id)?.block)).collect();
        (!parts.is_empty()).then(|| parts.join("\n\n"))
    })
}

fn selected_texts(v: &AgentView, rows: &[UnitKey], selected: &HashSet<RowId>) -> Vec<String> {
    rows.iter().filter(|k| k.row().is_some_and(|r| selected.contains(&r))).filter_map(|k| row_text(v, k)).collect()
}

fn source_text(block: &Block) -> Option<String> {
    let shown = presentation::present(block);
    match (shown, text_of(block)) {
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

/// A block's text as copied or quoted: what was written, or a command with its output. `None` for a block with
/// no text of its own (a call's arguments, a fold of results).
pub fn text_of(b: &Block) -> Option<String> {
    match b {
        Block::Prose { md, .. } | Block::Thinking { md, .. } if !md.src.trim().is_empty() => Some(md.src.clone()),
        Block::UserPrompt { text, .. } => Some(text.clone()),
        Block::Notice { text, .. } | Block::Error { text } => Some(text.clone()),
        Block::Result { blocks, .. } => {
            let parts: Vec<String> = blocks.iter().filter_map(tool_text).collect();
            (!parts.is_empty()).then(|| parts.join("\n"))
        }
        Block::Tool(tl) => tool_text(tl),
        Block::Job(JobBlock::BashResult { command, output, .. }) => Some(bash_text(command, &output.join("\n"))),
        _ => None,
    }
}

fn tool_text(b: &ToolBlock) -> Option<String> {
    match b {
        ToolBlock::Bash { command, output, .. } => Some(bash_text(command, &output.join("\n"))),
        ToolBlock::Text { text, .. } | ToolBlock::Error { text } => Some(text.clone()),
        ToolBlock::Diff { diff, .. } => Some(diff.clone()),
        _ => None,
    }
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
    fn a_count_moves_that_many_blocks() {
        let v = view(&["a", "b", "c", "d"]);
        let mut c = Cursor::default();
        press(&mut c, &v, '3');
        press(&mut c, &v, 'k');
        assert_eq!(c.at, id(&v, 0));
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
    fn folding_moves_focus_to_the_turn_but_keeps_hidden_marks_and_subtree_copy() {
        let mut v = view(&[]);
        v.on_event(mu_base::events::AgentEvent::user_prompt("question\nfull prompt"));
        v.local(Block::Notice { text: "child".into(), tone: NoticeTone::Info });
        let mut st = TranscriptState::default();
        let old = transcript::keys(&v, &st);
        let turn = old[0].row().expect("turn");
        let child = old[1].row().expect("child");
        let mut c = Cursor::default();
        c.point(turn);
        assert_eq!(c.run("right", &v, &st, &old), Out::Nothing);
        assert_eq!(c.at, Some(child));
        c.run("mark", &v, &st, &old);
        transcript::set_open(&mut v, &mut st, turn, false);
        let closed = transcript::keys(&v, &st);
        c.reconcile(&v, &st, &old, &closed);
        assert_eq!(c.at, Some(turn));
        assert_eq!(c.run("right", &v, &st, &closed), Out::Fold(turn, true));
        c.run("mark", &v, &st, &closed);
        assert_eq!(c.run("copy", &v, &st, &closed), Out::Copy("question\n\nchild".into()));
        assert_eq!(c.run("copy_block", &v, &st, &closed), Out::Copy("question\nfull prompt\n\nchild".into()));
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
