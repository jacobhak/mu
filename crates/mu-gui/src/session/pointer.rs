//! The pointer in the transcript: a drag selects the blocks from where it went down to where it is (the selected-text
//! tint over whole blocks, so what is copied does not depend on which part of a block is on screen), Cmd+C copies
//! them, and a right click opens the context menu (`views::context`).

use super::{SessionEvent, SessionView};
use crate::cursor::{self, row_text, text_of};
use crate::views::context::{Item, Press};
use crate::views::markdown::{self, TextPos, TextRange, TextTouch};
use crate::views::output::Output;
use crate::views::transcript::{BlockTextSelection, RowId, Touch, UnitKey, user_prompt_markdown};
use gpui::{ClipboardItem, Context, Pixels, Point, Window};
use mu_front::block::{Block, BlockId, ImageRef};
use mu_front::text::markdown::Markdown;
use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;

/// What unit a text selection inside a block snaps to while dragging.
#[derive(Clone, Debug, PartialEq, Eq)]
enum SelectUnit {
    Char,
    Word(Range<usize>),
    Span(usize),
}

struct TextAnchor {
    block: BlockId,
    span: u64,
    offset: usize,
    unit: SelectUnit,
}

struct TextHead {
    span: u64,
    offset: usize,
    word: Range<usize>,
    len: usize,
}

/// The selection and the open menu.
#[derive(Default)]
pub(super) struct Pointer {
    /// The unit the primary button went down on.
    anchor: Option<Vec<BlockId>>,
    /// The unit it reached since.
    head: Option<Vec<BlockId>>,
    rows: HashSet<RowId>,
    /// Character/word selection anchor inside one block.
    text_anchor: Option<TextAnchor>,
    /// Character/word selection head inside the same block.
    text_head: Option<TextHead>,
    pub(super) menu: Option<Menu>,
}

/// A context menu: where it opened and the block it is about.
pub(super) struct Menu {
    pub(super) at: Point<Pixels>,
    pub(super) block: BlockId,
}

impl Pointer {
    pub(super) fn is_active(&self) -> bool {
        self.anchor.is_some() || self.text_anchor.is_some() || self.menu.is_some()
    }

    /// Something drawn over the transcript holds the keys. A selection alone does not: typing goes on in the composer.
    pub(super) fn takes_keys(&self) -> bool {
        self.menu.is_some()
    }
}

impl SessionView {
    pub(super) fn touch(&mut self, touch: Touch, window: &mut Window, cx: &mut Context<Self>) {
        match touch {
            Touch::Row(row) => {
                if let Some(cursor) = &mut self.cursor {
                    cursor.point(row);
                    self.sync_cursor_style();
                    cx.notify();
                }
                return;
            }
            Touch::Down(ids) => {
                self.pointer.menu = None;
                if let Some(row) = self.hit_row(&ids)
                    && let Some(cursor) = &mut self.cursor
                {
                    cursor.point(row);
                }
                self.pointer.anchor = Some(ids);
                self.pointer.head = None;
                self.pointer.text_anchor = None;
                self.pointer.text_head = None;
            }
            Touch::Over(ids) => {
                if let Some(a) = &self.pointer.text_anchor {
                    if ids.contains(&a.block) {
                        return;
                    }
                    self.pointer.text_anchor = None;
                    self.pointer.text_head = None;
                }
                if self.pointer.anchor.is_none() || self.pointer.head.as_ref() == Some(&ids) {
                    return;
                }
                self.pointer.head = Some(ids);
            }
            Touch::Text(block, text_touch) => match text_touch {
                TextTouch::Down { span, offset, click_count, word, len } => {
                    self.pointer.menu = None;
                    if let Some(row) = self.hit_row(&[block])
                        && let Some(cursor) = &mut self.cursor
                    {
                        cursor.point(row);
                    }
                    self.pointer.anchor = Some(vec![block]);
                    self.pointer.head = None;
                    let (unit, head) = match click_count {
                        0 | 1 => (SelectUnit::Char, None),
                        2 => (SelectUnit::Word(word.clone()), Some(TextHead { span, offset, word, len })),
                        _ => (SelectUnit::Span(len), Some(TextHead { span, offset, word, len })),
                    };
                    self.pointer.text_anchor = Some(TextAnchor { block, span, offset, unit });
                    self.pointer.text_head = head;
                }
                TextTouch::Over { span, offset, word, len } => {
                    if let Some(a) = &self.pointer.text_anchor {
                        if a.block == block {
                            self.pointer.head = None;
                            self.pointer.text_head = Some(TextHead { span, offset, word, len });
                        } else {
                            self.pointer.text_anchor = None;
                            self.pointer.text_head = None;
                            self.pointer.head = Some(vec![block]);
                        }
                    } else if self.pointer.anchor.is_some() {
                        let next = vec![block];
                        if self.pointer.head.as_ref() == Some(&next) {
                            return;
                        }
                        self.pointer.head = Some(next);
                    } else {
                        return;
                    }
                }
            },
            Touch::Image(id, index) => {
                self.preview_transcript_image(id, index, window, cx);
                return;
            }
            Touch::Menu(ids, at) => {
                let Some(block) = ids.first().copied() else { return };
                let keep_text = self.transcript.text_selection.is_some_and(|s| s.block == block);
                if !keep_text && !self.transcript.selected.iter().any(|r| r.anchor == block) {
                    self.pointer.text_anchor = None;
                    self.pointer.text_head = None;
                    self.pointer.anchor = None;
                    self.pointer.head = None;
                }
                self.pointer.menu = Some(Menu { at, block });
            }
        }
        self.capture_pointer_rows();
        self.sync_cursor_style();
        cx.notify();
    }

    /// Active character/word selection inside a single block, if non-empty.
    fn text_selection(&self) -> Option<BlockTextSelection> {
        let a = self.pointer.text_anchor.as_ref()?;
        let h = self.pointer.text_head.as_ref()?;
        let range = match &a.unit {
            SelectUnit::Char => TextRange::ordered(
                TextPos { span: a.span, offset: a.offset },
                TextPos { span: h.span, offset: h.offset },
            ),
            SelectUnit::Word(aw) => {
                let a_start = TextPos { span: a.span, offset: aw.start };
                let a_end = TextPos { span: a.span, offset: aw.end };
                let h_start = TextPos { span: h.span, offset: h.word.start };
                let h_end = TextPos { span: h.span, offset: h.word.end };
                TextRange { start: a_start.min(h_start), end: a_end.max(h_end) }
            }
            SelectUnit::Span(alen) => {
                let a_start = TextPos { span: a.span, offset: 0 };
                let a_end = TextPos { span: a.span, offset: *alen };
                let h_start = TextPos { span: h.span, offset: 0 };
                let h_end = TextPos { span: h.span, offset: h.len };
                TextRange { start: a_start.min(h_start), end: a_end.max(h_end) }
            }
        };
        (!range.is_empty()).then_some(BlockTextSelection { block: a.block, range })
    }

    /// Match a row's own source IDs first; for text within an
    /// aggregated row choose the deepest visible row containing its source.
    fn hit_row(&self, ids: &[BlockId]) -> Option<RowId> {
        let keys = self.unit_keys.iter().rev();
        keys.clone()
            .find(|k| k.row().is_some() && k.ids().as_slice() == ids)
            .or_else(|| {
                let id = ids.first()?;
                keys.filter(|k| k.row().is_some()).find(|k| k.sources().contains(id))
            })
            .and_then(UnitKey::row)
    }

    fn capture_pointer_rows(&mut self) {
        self.pointer.rows.clear();
        if self.text_selection().is_some() {
            return;
        }
        let (Some(anchor), Some(head)) = (&self.pointer.anchor, &self.pointer.head) else { return };
        let at = |ids: &[BlockId]| cursor::index(&self.unit_keys, self.hit_row(ids)?);
        let (Some(a), Some(h)) = (at(anchor), at(head)) else { return };
        self.pointer.rows = self.unit_keys[a.min(h)..=a.max(h)].iter().filter_map(UnitKey::row).collect();
    }

    pub(super) fn sync_cursor_style(&mut self) {
        self.transcript.cursor = self.cursor.as_ref().and_then(|c| c.at);
        let marks = self.cursor.as_ref().map(|c| &c.marks);
        match marks {
            Some(marks) if *self.transcript.marked != *marks => self.transcript.marked = Rc::new(marks.clone()),
            None if !self.transcript.marked.is_empty() => self.transcript.marked = Rc::default(),
            _ => {}
        }
        self.transcript.text_selection = self.text_selection();
        let range = self.cursor.iter().flat_map(|c| &c.range);
        let ids = self.pointer.rows.iter().chain(range).copied().collect();
        if *self.transcript.selected != ids {
            self.transcript.selected = Rc::new(ids);
        }
    }

    pub(super) fn preview_attachment(&self, index: usize, cx: &mut Context<Self>) {
        if let Some(image) = self.composer.read(cx).images().get(index) {
            let image = ImageRef::of(&self.home, image);
            cx.emit(SessionEvent::QuickLook { image, number: index + 1, block: None });
        }
    }

    pub(super) fn preview_transcript_image(
        &mut self,
        block: BlockId,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(image) = self.transcript_image(block, index).cloned() else { return };
        if let Some(effect) = self.agent.want_image(block, index) {
            self.apply(effect, window, cx);
        }
        cx.emit(SessionEvent::QuickLook { image, number: index + 1, block: Some(block) });
    }

    pub(crate) fn transcript_image(&self, block: BlockId, index: usize) -> Option<&ImageRef> {
        match &self.agent.entry(block)?.block {
            Block::UserPrompt { images, .. } | Block::Result { images, .. } => images.get(index),
            _ => None,
        }
    }

    /// Lets go of the selection and the menu.
    pub(super) fn clear_pointer(&mut self, cx: &mut Context<Self>) {
        if self.pointer.anchor.is_none() && self.pointer.text_anchor.is_none() && self.pointer.menu.is_none() {
            return;
        }
        self.pointer = Default::default();
        self.sync_cursor_style();
        cx.notify();
    }

    /// The selected text span (when characters/words inside one block are selected), else the selected blocks' texts.
    fn selected_texts(&self) -> Vec<String> {
        if let Some(sel) = self.transcript.text_selection
            && let Some(entry) = self.agent.entry(sel.block)
        {
            let text = match &entry.block {
                Block::Prose { md, linked } => {
                    markdown::selected_text(md, *linked, self.transcript.refs.as_deref(), sel.range)
                }
                Block::Thinking { md, .. } => markdown::selected_text(md, false, None, sel.range),
                Block::UserPrompt { text, images, .. } => match user_prompt_markdown(text, !images.is_empty()) {
                    Some(src) => markdown::selected_text(&Markdown::new(&src), false, None, sel.range),
                    None => String::new(),
                },
                _ => String::new(),
            };
            if !text.is_empty() {
                return vec![text];
            }
        }
        self.unit_keys
            .iter()
            .filter(|key| key.row().is_some_and(|row| self.pointer.rows.contains(&row)))
            .filter_map(|key| row_text(&self.agent, key))
            .collect()
    }

    /// Cmd+C with blocks selected: their text goes to the clipboard. `false` when nothing is selected, and the key
    /// is the composer's.
    pub(super) fn copy_selection(&mut self, cx: &mut Context<Self>) -> bool {
        let texts = self.selected_texts();
        if texts.is_empty() {
            return false;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(texts.join("\n\n")));
        true
    }

    /// What the menu offers for its block: the items that have something to act on.
    pub(super) fn menu_items(&self) -> Vec<Item> {
        let Some(menu) = &self.pointer.menu else { return Vec::new() };
        let entry = self.agent.entry(menu.block);
        let has_selection = !self.selected_texts().is_empty();
        let has_block_text = entry.is_some_and(|e| text_of(&e.block).is_some());
        let mut items = Vec::new();
        if has_selection || has_block_text {
            items.push(Item::Copy);
        }
        if has_block_text {
            items.push(Item::CopyBlock);
        }
        if has_selection {
            items.push(Item::QuoteSelection);
        }
        if has_block_text {
            items.push(Item::Quote);
        }
        if entry.is_some_and(|e| matches!(&e.block, Block::Prose { md, .. } if !md.src.trim().is_empty()))
            && !self.request_docked()
        {
            items.push(Item::PickReply);
        }
        if entry.is_some_and(|e| Output::of(e, self.agent.home()).is_some()) {
            items.push(Item::Open);
        }
        if !self.request_docked() {
            items.push(Item::BrowseTranscript);
        }
        items
    }

    pub(super) fn context_press(&mut self, press: Press, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.pointer.menu.take() else { return };
        let block = menu.block;
        match press {
            Press::Close => {}
            Press::Item(Item::Copy) if self.copy_selection(cx) => {}
            Press::Item(Item::Copy | Item::CopyBlock) => {
                if let Some(text) = self.agent.entry(block).and_then(|e| text_of(&e.block)) {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }
            Press::Item(Item::QuoteSelection) => {
                let texts = self.selected_texts();
                if !texts.is_empty() {
                    self.clear_pointer(cx);
                    self.quote_transcript(&texts, window, cx);
                }
            }
            Press::Item(Item::Quote) => {
                if let Some(text) = self.agent.entry(block).and_then(|e| text_of(&e.block)) {
                    self.clear_pointer(cx);
                    self.quote_transcript(&[text], window, cx);
                }
            }
            Press::Item(Item::PickReply) => {
                self.open_reply(Some(block), window, cx);
            }
            Press::Item(Item::Open) => cx.emit(SessionEvent::OpenBlock(block)),
            Press::Item(Item::BrowseTranscript) => {
                self.clear_pointer(cx);
                self.enter_cursor();
                self.sync_focus(window, cx);
            }
        }
        cx.notify();
    }
}
