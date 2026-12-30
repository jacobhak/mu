//! The pointer in the transcript: a drag selects the blocks from where it went down to where it is (the selected-text
//! tint over whole blocks, so what is copied does not depend on which part of a block is on screen), Cmd+C copies
//! them, and a right click opens the context menu (`views::context`).

use super::history::Later;
use super::{SessionEvent, SessionView};
use crate::cursor::{self, block_text, row_text};
use crate::views::context::{Item, Press};
use crate::views::markdown::{self, TextDrag, TextTouch};
use crate::views::output::Output;
use crate::views::transcript::{self, BlockTextSelection, RowId, TextTarget, Touch, UnitKey};
use gpui::{ClipboardItem, Context, Pixels, Point, Window};
use mu_front::block::{Block, BlockId, ImageRef};
use std::collections::HashSet;
use std::rc::Rc;

/// The selection and the open menu.
#[derive(Default)]
pub(super) struct Pointer {
    /// The unit the primary button went down on.
    anchor: Option<Vec<BlockId>>,
    /// The unit it reached since.
    head: Option<Vec<BlockId>>,
    rows: HashSet<RowId>,
    text_anchor: Option<TextTarget>,
    drag: TextDrag,
    rendered: markdown::RenderedText,
    pub(super) menu: Option<Menu>,
}

/// A context menu: where it opened and the block it is about.
pub(super) struct Menu {
    pub(super) at: Point<Pixels>,
    pub(super) block: BlockId,
}

impl Pointer {
    /// Something drawn over the transcript holds the keys. A selection alone does not: typing goes on in the composer.
    pub(super) fn takes_keys(&self) -> bool {
        self.menu.is_some()
    }
}

impl SessionView {
    pub(super) fn touch(&mut self, touch: Touch, window: &mut Window, cx: &mut Context<Self>) {
        match touch {
            Touch::Row(row) => {
                self.reading = None;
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
            }
            Touch::Over(ids) => {
                if self.pointer.text_anchor.as_ref().and_then(TextTarget::block).is_some_and(|b| ids.contains(&b)) {
                    return;
                }
                if self.pointer.anchor.is_none() || self.pointer.head.as_ref() == Some(&ids) {
                    return;
                }
                self.pointer.text_anchor = None;
                self.pointer.head = Some(ids);
            }
            Touch::Rendered(target, touch, spans) => {
                if matches!(touch, TextTouch::Down { .. }) {
                    self.pointer.menu = None;
                    self.pointer.anchor = if let Some(block) = target.block() {
                        if let Some(row) = self.hit_row(&[block])
                            && let Some(cursor) = &mut self.cursor
                        {
                            cursor.point(row);
                        }
                        Some(vec![block])
                    } else {
                        None
                    };
                    self.pointer.text_anchor = Some(target.clone());
                }
                if self.pointer.text_anchor.as_ref() == Some(&target) {
                    self.pointer.head = None;
                    self.pointer.rendered = spans;
                    self.pointer.drag.update(touch);
                } else if let Some(block) = target.block() {
                    return self.touch(Touch::Over(vec![block]), window, cx);
                } else {
                    return;
                }
            }
            Touch::ToggleJob(name) => {
                let open = !transcript::job_expanded(&self.transcript, &name);
                self.transcript.job_folds.insert(mu_front::live_jobs::job_key(&name), open);
                self.sync_units();
                cx.notify();
                return;
            }
            Touch::ToggleJobGroup(kind) => {
                let open = !transcript::job_group_expanded(&self.transcript, kind);
                self.transcript.job_folds.insert(mu_front::live_jobs::group_key(kind).into(), open);
                self.sync_units();
                cx.notify();
                return;
            }
            Touch::Image(id, index) => {
                self.preview_transcript_image(id, index, window, cx);
                return;
            }
            Touch::PresentImage(block, address) => {
                self.preview_presented(block, address, cx);
                return;
            }
            Touch::OpenFilePath { block, path } => {
                let cwd = self.agent.source_cwd(block).map(std::path::Path::to_path_buf);
                self.open_file_path(&path, cwd.as_deref(), cx);
                return;
            }
            Touch::OpenFileAt { block, path, line } => {
                let cwd = self.agent.source_cwd(block).map(std::path::Path::to_path_buf);
                self.open_file_at(&path, Some(line), cwd.as_deref(), window, cx);
                return;
            }
            Touch::Menu(ids, at) => {
                let Some(block) = ids.first().copied() else { return };
                let keep_text =
                    self.transcript.text_selection.as_ref().is_some_and(|s| s.target.block() == Some(block));
                if !keep_text && !self.transcript.selected.iter().any(|r| r.anchor == block) {
                    self.pointer.text_anchor = None;
                    self.pointer.anchor = None;
                    self.pointer.head = None;
                }
                self.pointer.menu = Some(Menu { at, block });
            }
        }
        // A click or a drag is the reader's newer intent than an action still waiting for outputs.
        self.reading = None;
        self.capture_pointer_rows();
        self.sync_cursor_style();
        cx.notify();
    }

    fn text_selection(&self) -> Option<BlockTextSelection> {
        Some(BlockTextSelection {
            target: self.pointer.text_anchor.clone()?,
            range: self.pointer.drag.range()?,
            spans: self.pointer.rendered.clone(),
        })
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
        let Some(image) = self.transcript_image(block, index).cloned() else {
            if let Some(address) = self.first_presented_picture(block) {
                self.preview_presented(block, address, cx);
            }
            return;
        };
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
        self.reading = None;
        if self.pointer.anchor.is_none() && self.pointer.text_anchor.is_none() && self.pointer.menu.is_none() {
            return;
        }
        self.pointer = Default::default();
        self.sync_cursor_style();
        cx.notify();
    }

    /// The selected text span (when characters/words inside one block or live job are selected), else the selected blocks' texts.
    fn selected_texts(&self) -> Vec<String> {
        if let Some(sel) = self.transcript.text_selection.as_ref() {
            let text = sel.spans.extract(sel.range);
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

    /// The results whose outputs the selected rows would give.
    fn selected_outputs(&self) -> Vec<BlockId> {
        if self.transcript.text_selection.is_some() {
            return Vec::new();
        }
        let selected =
            self.unit_keys.iter().filter(|key| key.row().is_some_and(|row| self.pointer.rows.contains(&row)));
        cursor::output_rows(&self.agent, selected)
    }

    /// Cmd+C with blocks selected: their text goes to the clipboard, once the outputs of stubbed results are read.
    /// `false` when nothing is selected, and the key is the composer's.
    pub(super) fn copy_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let outputs = self.selected_outputs();
        if self.after_bodies(outputs, Later::CopySelection, window, cx) {
            return true;
        }
        self.copy_selection(cx)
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
        let has_selection =
            !self.selected_texts().is_empty() || cursor::lacks_output(&self.agent, &self.selected_outputs());
        let has_block_text =
            entry.is_some_and(|e| block_text(&self.agent, &e.block).is_some()) || self.agent.needs_body(menu.block);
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
        if entry.is_some_and(|e| Output::of(e, self.agent.home()).is_some() || Output::unread(e, &self.agent)) {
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
        let needs = match press {
            Press::Item(Item::Copy | Item::QuoteSelection) if self.transcript.text_selection.is_some() => Vec::new(),
            Press::Item(Item::Copy | Item::QuoteSelection) => {
                let selected = self.selected_outputs();
                if selected.is_empty() { cursor::output_sources(&self.agent, &[block]) } else { selected }
            }
            Press::Item(Item::CopyBlock | Item::Quote | Item::Open) => cursor::output_sources(&self.agent, &[block]),
            _ => Vec::new(),
        };
        if self.after_bodies(needs, Later::Menu(block, press), window, cx) {
            return;
        }
        self.menu_action(block, press, window, cx);
    }

    /// What the menu's `press` does for `block`.
    pub(super) fn menu_action(&mut self, block: BlockId, press: Press, window: &mut Window, cx: &mut Context<Self>) {
        match press {
            Press::Close => {}
            Press::Item(Item::Copy) if self.copy_selection(cx) => {}
            Press::Item(Item::Copy | Item::CopyBlock) => {
                if let Some(text) = self.agent.entry(block).and_then(|e| block_text(&self.agent, &e.block)) {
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
                if let Some(text) = self.agent.entry(block).and_then(|e| block_text(&self.agent, &e.block)) {
                    self.clear_pointer(cx);
                    self.quote_transcript(&[text], window, cx);
                }
            }
            Press::Item(Item::PickReply) => {
                self.open_reply(Some(block), window, cx);
            }
            Press::Item(Item::Open) => {
                if self.agent.entry(block).is_some_and(|e| Output::of(e, self.agent.home()).is_some()) {
                    cx.emit(SessionEvent::OpenBlock(block));
                }
            }
            Press::Item(Item::BrowseTranscript) => {
                self.clear_pointer(cx);
                self.enter_cursor();
                self.sync_focus(window, cx);
            }
        }
        cx.notify();
    }
}
