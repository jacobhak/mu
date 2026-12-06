//! The pointer in the transcript: a drag selects the blocks from where it went down to where it is (the selected-text
//! tint over whole blocks, so what is copied does not depend on which part of a block is on screen), Cmd+C copies
//! them, and a right click opens the context menu (`views::context`).

use super::{SessionEvent, SessionView};
use crate::cursor::text_of;
use crate::views::context::{Item, Press};
use crate::views::output::Output;
use crate::views::transcript::Touch;
use gpui::{App, ClipboardItem, Context, Pixels, Point, Window};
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
    pub(super) menu: Option<Menu>,
    /// The thumbnail open in the Quick Look panel: the entry and the image's index.
    pub(super) quick: Option<(BlockId, usize)>,
    /// The picture attached in the composer open in the panel: its index among the attachments.
    pub(super) quick_draft: Option<usize>,
}

/// A context menu: where it opened and the block it is about.
pub(super) struct Menu {
    pub(super) at: Point<Pixels>,
    pub(super) block: BlockId,
}

impl Pointer {
    pub(super) fn is_active(&self) -> bool {
        self.anchor.is_some() || self.menu.is_some() || self.quick.is_some() || self.quick_draft.is_some()
    }

    /// Something drawn over the transcript holds the keys. A selection alone does not: typing goes on in the composer.
    pub(super) fn takes_keys(&self) -> bool {
        self.menu.is_some() || self.quick.is_some() || self.quick_draft.is_some()
    }
}

impl SessionView {
    pub(super) fn touch(&mut self, touch: Touch, window: &mut Window, cx: &mut Context<Self>) {
        match touch {
            Touch::Down(ids) => {
                self.pointer.menu = None;
                self.pointer.anchor = Some(ids);
                self.pointer.head = None;
            }
            Touch::Over(ids) => {
                if self.pointer.anchor.is_none() || self.pointer.head.as_ref() == Some(&ids) {
                    return;
                }
                self.pointer.head = Some(ids);
            }
            Touch::Image(id, index) => {
                self.pointer.quick = Some((id, index));
                self.pointer.quick_draft = None;
                if let Some(f) = self.agent.want_image(id, index) {
                    self.apply(f, window, cx);
                }
                cx.notify();
                return;
            }
            Touch::Menu(ids, at) => {
                let Some(block) = ids.first().copied() else { return };
                if !self.transcript.selected.contains(&block) {
                    self.pointer.anchor = Some(ids.clone());
                    self.pointer.head = Some(ids);
                }
                self.pointer.menu = Some(Menu { at, block });
            }
        }
        self.sync_selection();
        cx.notify();
    }

    /// The blocks between the anchor and the head, as the entries now stand.
    fn selection(&self) -> Vec<BlockId> {
        let (Some(anchor), Some(head)) = (&self.pointer.anchor, &self.pointer.head) else { return Vec::new() };
        let entries = self.agent.entries();
        let at = |ids: &[BlockId]| entries.iter().position(|e| ids.contains(&e.id));
        let (Some(a), Some(h)) = (at(anchor), at(head)) else { return Vec::new() };
        let last = |ids: &[BlockId]| entries.iter().rposition(|e| ids.contains(&e.id)).unwrap_or(0);
        let (lo, hi) = (a.min(h), last(anchor).max(last(head)).max(a).max(h));
        entries[lo..=hi.min(entries.len() - 1)].iter().map(|e| e.id).collect()
    }

    /// Puts the selection where the transcript draws it.
    pub(super) fn sync_selection(&mut self) {
        let ids: HashSet<BlockId> = self.selection().into_iter().collect();
        if *self.transcript.selected != ids {
            self.transcript.selected = Rc::new(ids);
        }
    }

    /// Puts the cursor's marks where the transcript draws them.
    pub(super) fn sync_marks(&mut self) {
        let marks = self.cursor.as_ref().map_or(&[][..], |c| c.marks.as_slice());
        let same =
            self.transcript.marked.len() == marks.len() && marks.iter().all(|m| self.transcript.marked.contains(m));
        if !same {
            self.transcript.marked = Rc::new(marks.iter().copied().collect());
        }
    }

    /// The image the Quick Look panel shows.
    pub(super) fn quick_image(&self, cx: &App) -> Option<(usize, ImageRef)> {
        if let Some(n) = self.pointer.quick_draft {
            return self.composer.read(cx).images().get(n).map(|i| (n + 1, ImageRef::of(i)));
        }
        let (id, index) = self.pointer.quick?;
        let images = match &self.agent.entry(id)?.block {
            Block::UserPrompt { images, .. } | Block::Result { images, .. } => images,
            _ => return None,
        };
        images.get(index).map(|i| (index + 1, i.clone()))
    }

    /// Esc: the picture closes, or the selection and the menu let go.
    pub(super) fn dismiss(&mut self, cx: &mut Context<Self>) {
        if self.pointer.quick_draft.take().is_some() | self.pointer.quick.take().is_some() {
            cx.notify();
        } else {
            self.clear_pointer(cx);
        }
    }

    /// Lets go of the selection and the menu.
    pub(super) fn clear_pointer(&mut self, cx: &mut Context<Self>) {
        if self.pointer.anchor.is_none() && self.pointer.menu.is_none() {
            return;
        }
        let (quick, draft) = (self.pointer.quick, self.pointer.quick_draft);
        self.pointer = Default::default();
        self.pointer.quick = quick;
        self.pointer.quick_draft = draft;
        self.sync_selection();
        cx.notify();
    }

    /// The selected blocks' texts, in transcript order.
    fn selected_texts(&self) -> Vec<String> {
        let selected = &self.transcript.selected;
        self.agent.entries().iter().filter(|e| selected.contains(&e.id)).filter_map(|e| text_of(&e.block)).collect()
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
        let mut items = Vec::new();
        if !self.selected_texts().is_empty() {
            items.push(Item::Copy);
        }
        if entry.is_some_and(|e| text_of(&e.block).is_some()) {
            items.push(Item::CopyBlock);
            items.push(Item::Quote);
        }
        if entry.is_some_and(|e| Output::of(e, self.agent.home()).is_some()) {
            items.push(Item::Open);
        }
        items
    }

    pub(super) fn context_press(&mut self, press: Press, window: &mut Window, cx: &mut Context<Self>) {
        let Some(block) = self.pointer.menu.as_ref().map(|m| m.block) else { return };
        self.pointer.menu = None;
        match press {
            Press::Close => {}
            Press::Item(Item::Copy) => {
                self.copy_selection(cx);
            }
            Press::Item(Item::CopyBlock) => {
                if let Some(text) = self.agent.entry(block).and_then(|e| text_of(&e.block)) {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }
            Press::Item(Item::Quote) => {
                // The selected blocks, or the one the menu is about when it is not among them.
                let mut texts = self.selected_texts();
                if texts.is_empty() || !self.transcript.selected.contains(&block) {
                    texts = self.agent.entry(block).and_then(|e| text_of(&e.block)).into_iter().collect();
                }
                if !texts.is_empty() {
                    self.composer.update(cx, |c, cx| c.quote(&texts, window, cx));
                }
            }
            Press::Item(Item::Open) => cx.emit(SessionEvent::OpenBlock(block)),
        }
        cx.notify();
    }
}
