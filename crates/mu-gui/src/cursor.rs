//! The transcript cursor (Ctrl+R; gui-wireframes 2c): the reply picker's keys over every block of the transcript,
//! not only the model's replies. A count (`3j`), up and down by block, `[`/`]` between replies, the ends, marks,
//! copying and quoting. Pure: the session feeds it keys and carries out what it answers.

use mu_front::agent_view::AgentView;
use mu_front::block::{Block, BlockId, JobBlock, ToolBlock};
use mu_front::keymap::{self as k, Keymap};
use mu_front::keys::{Key, KeyCode, Mods};

/// Rows a page moves the cursor by, in blocks.
const PAGE: usize = 10;

#[derive(Default)]
pub struct Cursor {
    /// The block under the cursor. `None` until the first key, which starts at the transcript's end.
    pub at: Option<BlockId>,
    /// Blocks marked with `space`: copied or quoted together.
    pub marks: Vec<BlockId>,
    count: Option<usize>,
    /// `g` was pressed once: a second one goes to the top.
    goto: bool,
}

/// What a key asks the session to do besides moving the cursor.
#[derive(Debug, PartialEq)]
pub enum Out {
    Nothing,
    /// Leave the cursor; the composer takes the keys again.
    Leave,
    /// Quote these texts into the composer, then leave.
    Quote(Vec<String>),
    /// Copy this text to the clipboard.
    Copy(String),
    /// Fold or unfold the block.
    Fold(BlockId),
    /// Show the block in a tile of its own.
    Open(BlockId),
    /// Open the block's first image in Quick Look.
    QuickLook(BlockId),
}

impl Cursor {
    /// Places the cursor on the last block immediately so entering cursor mode gives visual feedback.
    pub fn init_last(&mut self, v: &AgentView) {
        if self.at.is_none() {
            self.at = v.entries().last().map(|e| e.id);
        }
    }

    /// The block the cursor is on, starting at the transcript's end.
    fn here(&mut self, v: &AgentView) -> Option<usize> {
        let ids: Vec<BlockId> = v.entries().iter().map(|e| e.id).collect();
        let pos = self.at.and_then(|at| ids.iter().position(|id| *id == at)).or(ids.len().checked_sub(1));
        self.at = pos.map(|p| ids[p]);
        pos
    }

    fn move_to(&mut self, v: &AgentView, to: usize) {
        if let Some(e) = v.entries().get(to) {
            self.at = Some(e.id);
        }
    }

    fn step(&mut self, v: &AgentView, by: isize) {
        let Some(pos) = self.here(v) else { return };
        let n = v.entries().len() as isize;
        let to = (pos as isize + by).clamp(0, n - 1) as usize;
        self.move_to(v, to);
    }

    /// The next (`forward`) or previous block that is a model's reply.
    fn reply(&mut self, v: &AgentView, forward: bool) {
        let Some(pos) = self.here(v) else { return };
        let entries = v.entries();
        let found = if forward {
            entries.iter().enumerate().skip(pos + 1).find(|(_, e)| matches!(e.block, Block::Prose { .. }))
        } else {
            entries.iter().enumerate().take(pos).rev().find(|(_, e)| matches!(e.block, Block::Prose { .. }))
        };
        if let Some((i, _)) = found {
            self.move_to(v, i);
        }
    }

    /// A key the keymap did not turn into an action: a digit is a count, and anything else is looked up in the
    /// `reply` binds (the same names `run` takes).
    pub fn key(&mut self, key: &Key, v: &AgentView, km: &Keymap) -> Out {
        if key.code == KeyCode::Char('i') && key.mods == Mods::NONE {
            return match self.here(v) {
                Some(i) => Out::QuickLook(v.entries()[i].id),
                None => Out::Nothing,
            };
        }
        if let KeyCode::Char(c @ '0'..='9') = key.code
            && key.mods == Mods::NONE
            && (c != '0' || self.count.is_some())
        {
            self.goto = false;
            self.count = Some(self.count.unwrap_or(0) * 10 + c.to_digit(10).unwrap_or(0) as usize);
            return Out::Nothing;
        }
        match k::all().filter(|b| b.ctx == "reply").find(|b| km.hit(b, key)) {
            Some(bind) => self.run(bind.name, v),
            None => {
                self.goto = false;
                self.count = None;
                Out::Nothing
            }
        }
    }

    /// The bind `reply.<name>` (what the keymap's `reply` context runs): the cursor moves, marks or answers.
    pub fn run(&mut self, name: &str, v: &AgentView) -> Out {
        let goto = std::mem::take(&mut self.goto);
        let n = self.count.take().unwrap_or(1) as isize;
        match name {
            "cancel" => {
                return if !self.marks.is_empty() {
                    self.marks.clear();
                    Out::Nothing
                } else {
                    Out::Leave
                };
            }
            "close" => return Out::Leave,
            "up" | "block_prev" => self.step(v, -n),
            "down" | "block_next" => self.step(v, n),
            "page_up" => self.step(v, -(PAGE as isize) * n),
            "page_down" => self.step(v, PAGE as isize * n),
            "half_up" => self.step(v, -((PAGE / 2).max(1) as isize) * n),
            "half_down" => self.step(v, (PAGE / 2).max(1) as isize * n),
            "prev_reply" => self.reply(v, false),
            "next_reply" => self.reply(v, true),
            "goto_prefix" => {
                if goto {
                    self.move_to(v, 0);
                } else {
                    self.goto = true;
                }
            }
            "top" => self.move_to(v, 0),
            "bottom" => self.move_to(v, v.entries().len().saturating_sub(1)),
            "mark" => {
                if let Some(id) = self.here(v).and_then(|i| v.entries().get(i)).map(|e| e.id) {
                    match self.marks.iter().position(|m| *m == id) {
                        Some(i) => drop(self.marks.remove(i)),
                        None => self.marks.push(id),
                    }
                }
            }
            "clear" => self.marks.clear(),
            "quote" => {
                let texts = self.selected_texts(v);
                return if texts.is_empty() { Out::Nothing } else { Out::Quote(texts) };
            }
            "copy" => {
                let texts = self.selected_texts(v);
                return if texts.is_empty() { Out::Nothing } else { Out::Copy(texts.join("\n\n")) };
            }
            "copy_block" => {
                return match self.here(v).and_then(|i| v.entries().get(i)).and_then(|e| text_of(&e.block)) {
                    Some(t) => Out::Copy(t),
                    None => Out::Nothing,
                };
            }
            "fold" => {
                return match self.here(v) {
                    Some(i) => Out::Fold(v.entries()[i].id),
                    None => Out::Nothing,
                };
            }
            "open_in_tile" => {
                return match self.here(v) {
                    Some(i) => Out::Open(v.entries()[i].id),
                    None => Out::Nothing,
                };
            }
            _ => {}
        }
        Out::Nothing
    }

    /// The marked blocks' texts in transcript order, or the cursor's block when none is marked.
    fn selected_texts(&mut self, v: &AgentView) -> Vec<String> {
        let ids: Vec<BlockId> = if self.marks.is_empty() {
            self.here(v).and_then(|i| v.entries().get(i)).map(|e| e.id).into_iter().collect()
        } else {
            self.marks.clone()
        };
        v.entries().iter().filter(|e| ids.contains(&e.id)).filter_map(|e| text_of(&e.block)).collect()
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

    fn view(texts: &[&str]) -> AgentView {
        let mut v = AgentView::new(true, false);
        for t in texts {
            v.local(Block::Notice { text: (*t).into(), tone: NoticeTone::Info });
        }
        v
    }

    fn press(c: &mut Cursor, v: &AgentView, ch: char) -> Out {
        c.key(&Key::plain(KeyCode::Char(ch)), v, &Keymap::defaults())
    }

    fn id(v: &AgentView, i: usize) -> Option<BlockId> {
        Some(v.entries()[i].id)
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
    fn marks_are_copied_in_transcript_order_and_escape_clears_them_before_leaving() {
        let v = view(&["a", "b", "c"]);
        let mut c = Cursor::default();
        // Marks the last block, then the first: copied in transcript order.
        press(&mut c, &v, ' ');
        press(&mut c, &v, 'k');
        press(&mut c, &v, 'k');
        press(&mut c, &v, ' ');
        assert_eq!(press(&mut c, &v, 'y'), Out::Copy("a\n\nc".into()), "the marks, in order");
        let esc = Key::plain(KeyCode::Esc);
        assert_eq!(c.key(&esc, &v, &Keymap::defaults()), Out::Nothing, "esc clears the marks first");
        assert_eq!(c.key(&esc, &v, &Keymap::defaults()), Out::Leave, "then leaves");
    }

    #[test]
    fn enter_quotes_the_cursor_block_when_nothing_is_marked_and_q_leaves() {
        let v = view(&["only"]);
        let mut c = Cursor::default();
        assert_eq!(c.key(&Key::plain(KeyCode::Enter), &v, &Keymap::defaults()), Out::Quote(vec!["only".into()]));
        assert_eq!(press(&mut c, &v, 'q'), Out::Leave);
    }

    #[test]
    fn z_folds_the_block_under_the_cursor() {
        let v = view(&["a", "b"]);
        let mut c = Cursor::default();
        assert_eq!(press(&mut c, &v, 'z'), Out::Fold(v.entries()[1].id));
    }

    #[test]
    fn a_block_without_text_copies_nothing() {
        let v = view(&[]);
        let mut c = Cursor::default();
        assert_eq!(press(&mut c, &v, 'Y'), Out::Nothing);
        assert_eq!(press(&mut c, &v, 'o'), Out::Nothing, "no block, nothing to open");
    }

    #[test]
    fn o_opens_the_cursor_block_in_a_tile() {
        let v = view(&["a", "b"]);
        let mut c = Cursor::default();
        assert_eq!(press(&mut c, &v, 'o'), Out::Open(v.entries()[1].id));
    }
}
