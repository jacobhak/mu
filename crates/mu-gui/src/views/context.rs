//! The transcript's context menu, anchored at the right click.

use super::{ViewCtx, popover, row, text};
use crate::theme::{metrics, ty};
use crate::ux::press;
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, App, Pixels, Point, Window, anchored, deferred, div, px};
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    /// The selection, or the block when nothing is selected.
    Copy,
    CopyBlock,
    QuoteSelection,
    Quote,
    PickReply,
    Open,
    BrowseTranscript,
}

impl Item {
    pub fn label(self) -> &'static str {
        match self {
            Item::Copy => "Copy",
            Item::CopyBlock => "Copy Block",
            Item::QuoteSelection => "Quote Selection",
            Item::Quote => "Quote in Reply",
            Item::PickReply => "Pick Reply…",
            Item::Open => "Open Block in Tile",
            Item::BrowseTranscript => "Browse Transcript",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Item::Copy => "context-copy",
            Item::CopyBlock => "context-copy-block",
            Item::QuoteSelection => "context-quote-selection",
            Item::Quote => "context-quote",
            Item::PickReply => "context-pick-reply",
            Item::Open => "context-open",
            Item::BrowseTranscript => "context-browse-transcript",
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
pub fn view(c: &ViewCtx, items: &[Item], at: Point<Pixels>, pick: &Pick) -> AnyElement {
    let t = c.t;
    let close = pick.clone();
    let menu = popover(t)
        .min_w(pt(metrics::LEFT_BAR_W - 2.0 * metrics::PAD))
        .occlude()
        .on_mouse_down_out(move |_, window, cx| close(Press::Close, window, cx))
        .children(items.iter().map(|item| {
            let choose = pick.clone();
            let item = *item;
            press::pressable_fill(
                item.id(),
                row(t, false, true)
                    .debug_selector(move || item.id().to_string())
                    .child(press::truncated("label", div().flex_1().child(item.label()), item.label()))
                    .children((item == Item::PickReply).then(|| c.hint(&mu_front::keymap::REPLY)).flatten()),
                Some(t.fill),
                press::KeyRoute::Bind(&mu_front::keymap::REPLY),
                move |_, window, cx| choose(Press::Item(item), window, cx),
            )
        }));
    // gate: allow(fixed-size) a margin from the window's edge, which the zoom does not move
    deferred(anchored().position(at).snap_to_window_with_margin(px(metrics::GRID)).child(text(t, ty::BODY).child(menu)))
        .with_priority(1)
        .into_any_element()
}
