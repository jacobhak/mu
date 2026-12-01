//! The transcript's context menu (the owner's decision, gui-decisions.md: copy is the menu and Cmd+C, with no copy
//! button): Copy, Copy Block, Quote in Reply and Open Block in Tile, at the point of the right click.

use super::{popover, row, text};
use crate::theme::{Theme, metrics, ty};
use gpui::prelude::*;
use gpui::{AnyElement, App, Pixels, Point, Window, anchored, deferred, div, px};
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    /// The selection, or the block when nothing is selected.
    Copy,
    CopyBlock,
    Quote,
    Open,
}

impl Item {
    pub fn label(self) -> &'static str {
        match self {
            Item::Copy => "Copy",
            Item::CopyBlock => "Copy Block",
            Item::Quote => "Quote in Reply",
            Item::Open => "Open Block in Tile",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Item::Copy => "context-copy",
            Item::CopyBlock => "context-copy-block",
            Item::Quote => "context-quote",
            Item::Open => "context-open",
        }
    }
}

/// What a click on the menu asks: an item, or a click outside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    Item(Item),
    Close,
}

pub type Pick = Rc<dyn Fn(Press, &mut Window, &mut App)>;

/// The menu with its top left corner at `at` (window coordinates), kept inside the window.
pub fn view(t: &Theme, items: &[Item], at: Point<Pixels>, pick: &Pick) -> AnyElement {
    let close = pick.clone();
    let menu = popover(t)
        .min_w(px(metrics::LEFT_BAR_W - 2.0 * metrics::PAD))
        .occlude()
        .on_mouse_down_out(move |_, window, cx| close(Press::Close, window, cx))
        .children(items.iter().map(|item| {
            let choose = pick.clone();
            let item = *item;
            row(t, false, true)
                .id(item.id())
                .cursor_pointer()
                .hover(|d| d.bg(t.fill))
                .on_click(move |_, window, cx| choose(Press::Item(item), window, cx))
                .debug_selector(move || item.id().to_string())
                .child(div().flex_1().min_w_0().truncate().child(item.label()))
        }));
    deferred(anchored().position(at).snap_to_window_with_margin(px(metrics::GRID)).child(text(t, ty::BODY).child(menu)))
        .with_priority(1)
        .into_any_element()
}
