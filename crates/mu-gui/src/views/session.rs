//! A session tile's own pieces: the header (title, host, and the `⋯` menu). The
//! tile's body is assembled in `session.rs`, where the entities are.

use super::composer::PickItem;
use super::line::Line;
use super::{Icon, ViewCtx, icon, popover, row, row_fg, separator, text};
use crate::theme::{Theme, metrics, ty};
use gpui::prelude::*;
use gpui::{App, Div, Entity, FocusHandle, Stateful, Window, deferred, div, px};
use std::rc::Rc;

/// What the `⋯` menu holds (the owner's decision): Rename…, Fork, Detach and Close Tile,
/// Stop Agent….
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Rename,
    Fork,
    Detach,
    Stop,
}

impl Item {
    fn label(self) -> &'static str {
        match self {
            Item::Rename => "Rename…",
            Item::Fork => "Fork",
            Item::Detach => "Detach and Close Tile",
            Item::Stop => "Stop Agent…",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Item::Rename => "tile-menu-rename",
            Item::Fork => "tile-menu-fork",
            Item::Detach => "tile-menu-detach",
            Item::Stop => "tile-menu-stop",
        }
    }
}

/// The menu: whether it is open, and which items the tile has (a tile with no agent only closes).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Menu {
    pub open: bool,
    pub has_agent: bool,
}

impl Menu {
    pub fn items(&self) -> &'static [Item] {
        if self.has_agent { &[Item::Rename, Item::Fork, Item::Detach, Item::Stop] } else { &[Item::Detach] }
    }
}

/// What a click in the header asks: the `⋯` opens or closes the menu, a click outside it closes it, a row is chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    Toggle,
    Close,
    Item(Item),
}

pub type Pick = Rc<dyn Fn(Press, &mut Window, &mut App)>;

/// The header row: the title (truncated), the host in secondary text, and the `⋯` button, whose menu opens under it.
/// A header drawn with no `pick` (a scene) has no `⋯`.
pub fn header(c: &ViewCtx, title: &str, host: &str, menu: &Menu, pick: Option<&Pick>) -> Div {
    let t = c.t;
    let row_ = header_row(t)
        .child(div().flex_1().min_w_0().truncate().font_weight(ty::BODY.emphasized).child(title.to_string()))
        .child(div().flex_none().text_color(t.secondary).child(host.to_string()));
    match pick {
        Some(pick) => with_menu(c, row_, menu, pick),
        None => row_,
    }
}

fn header_row(t: &Theme) -> Div {
    text(t, ty::BODY)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(metrics::GRID))
        .h(px(metrics::ROW_H + 4.0))
        .px(px(metrics::PAD))
}

/// `row_` with the `⋯` button at its end, and the menu under it while it is open.
fn with_menu(c: &ViewCtx, mut row_: Div, menu: &Menu, pick: &Pick) -> Div {
    let t = c.t;
    let toggle = pick.clone();
    row_ = row_.child(
        div()
            .id("tile-menu")
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(metrics::CONTROL_H_SM))
            .rounded(px(metrics::RADIUS))
            .cursor_pointer()
            .when(menu.open, |d| d.bg(t.fill))
            .hover(|d| d.bg(t.fill))
            .on_click(move |_, window, cx| toggle(Press::Toggle, window, cx))
            .debug_selector(|| "tile-menu".to_string())
            .child(icon(Icon::Ellipsis, ty::BODY, t.secondary)),
    );
    if menu.open {
        let close = pick.clone();
        row_ = row_.child(
            div().absolute().top_full().right(px(metrics::PAD)).child(deferred(
                popover(t)
                    .min_w(px(metrics::LEFT_BAR_W - 2.0 * metrics::PAD))
                    .occlude()
                    .on_mouse_down_out(move |_, window, cx| close(Press::Close, window, cx))
                    .children(menu.items().iter().enumerate().flat_map(|(n, item)| {
                        let choose = pick.clone();
                        let item = *item;
                        // Stopping the agent is set apart from the rest by a hairline.
                        let sep = (item == Item::Stop && n > 0)
                            .then(|| div().py(px(metrics::GRID)).child(separator(t)).into_any_element());
                        let r = row(t, false, true)
                            .id(item.id())
                            .cursor_pointer()
                            .hover(|d| d.bg(t.fill))
                            .on_click(move |_, window, cx| choose(Press::Item(item), window, cx))
                            .debug_selector(move || item.id().to_string())
                            .child(div().flex_1().min_w_0().truncate().child(item.label()));
                        sep.into_iter().chain(std::iter::once(r.into_any_element()))
                    })),
            )),
        );
    }
    row_
}
