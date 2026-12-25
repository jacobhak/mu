//! A session tile's own pieces: the header (title, host, and the `⋯` menu), and a draft's header with its host
//! and folder pop-ups. The tile's body is assembled in `session.rs`, where the entities are.

use super::composer::PickItem;
use super::{Icon, ViewCtx, button, icon, popover, row, row_fg, separator, text, text_field};
use crate::theme::{Theme, metrics, ty};
use crate::ux::press;
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, App, Div, Window, deferred, div};
use std::rc::Rc;

/// What the `⋯` menu holds: Rename…, Fork, Restart Agent, New Agent, Detach and Close Tile,
/// Stop Agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Rename,
    Fork,
    Restart,
    NewAgent,
    Detach,
    Stop,
    /// The session's one archive action, labelled by its state.
    Lifecycle(&'static str),
}

impl Item {
    fn label(self, exited: bool) -> &'static str {
        match self {
            Item::Rename => "Rename…",
            Item::Fork => "Fork",
            Item::Restart => "Restart Agent",
            Item::NewAgent => "New Agent",
            Item::Detach if exited => "Close Tile",
            Item::Detach => "Detach and Close Tile",
            Item::Stop => "Stop Agent",
            Item::Lifecycle(label) => label,
        }
    }

    fn id(self) -> &'static str {
        match self {
            Item::Rename => "tile-menu-rename",
            Item::Fork => "tile-menu-fork",
            Item::Restart => "tile-menu-restart",
            Item::NewAgent => "tile-menu-new-agent",
            Item::Detach => "tile-menu-detach",
            Item::Stop => "tile-menu-stop",
            Item::Lifecycle(_) => "tile-menu-archive",
        }
    }
}

/// The menu: whether it is open, and which items the tile has (a tile with no agent only closes; an exited agent
/// offers Restart Agent and New Agent instead of Rename/Fork/Stop).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Menu {
    pub open: bool,
    pub has_agent: bool,
    pub exited: bool,
    pub can_restart: bool,
    /// The tile only reads a stored session.
    pub cold: bool,
    /// The archive item's label and the request it makes.
    pub lifecycle: Option<(&'static str, mu_base::lifecycle::Request)>,
}

impl Menu {
    pub fn items(&self) -> Vec<Item> {
        let mut items = if self.exited && self.can_restart {
            vec![Item::Restart, Item::NewAgent, Item::Detach]
        } else if self.exited {
            vec![Item::NewAgent, Item::Detach]
        } else if self.has_agent {
            vec![Item::Rename, Item::Fork, Item::Detach, Item::Stop]
        } else {
            vec![Item::Detach]
        };
        if let Some(&(label, _)) = self.lifecycle.as_ref() {
            let before = items.iter().position(|i| *i == Item::Detach).unwrap_or(items.len());
            items.insert(before, Item::Lifecycle(label));
        }
        items
    }
}

/// What a click in the header asks: the `⋯` opens or closes the menu, a click outside it closes it, a row is chosen.
/// A draft's host and folder buttons open or close their pop-up, a row of it is chosen, a click outside closes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    Toggle,
    Close,
    Item(Item),
    Place(Open),
    Row(usize),
    Dir(usize),
    ConfirmDir,
    Dismiss,
}

pub type Pick = Rc<dyn Fn(Press, &mut Window, &mut App)>;

/// The header row: the title (truncated), the host in secondary text, and the `⋯` button, whose menu opens under it.
/// A header drawn with no `pick` (a scene) has no `⋯`.
pub fn header(c: &ViewCtx, title: &str, host: &str, menu: &Menu, pick: Option<&Pick>) -> Div {
    let t = c.t;
    let row_ = header_row(t)
        .child(press::truncated(
            "session-title",
            div().flex_1().font_weight(ty::BODY.emphasized).child(title.to_string()),
            title.to_string(),
        ))
        .child(div().flex_none().text_color(t.secondary).child(host.to_string()));
    match pick {
        Some(pick) => with_menu(c, row_, menu, pick),
        None => row_,
    }
}

/// The header while an ask shows an artifact in the tile: the highlighted option's name where the title sits, and in
/// place of the host what the artifact is and the switch between the options.
pub fn artifact_header(c: &ViewCtx, title: &str, trailing: AnyElement, menu: &Menu, pick: Option<&Pick>) -> Div {
    let row_ = header_row(c.t)
        .child(press::truncated(
            "session-title",
            div().flex_1().font_weight(ty::BODY.emphasized).child(title.to_string()),
            title.to_string(),
        ))
        .child(trailing);
    match pick {
        Some(pick) => with_menu(c, row_, menu, pick),
        None => row_,
    }
}

/// Which of a draft's two pop-ups hangs under its button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Open {
    Host,
    Folder,
}

/// What a draft's header shows: its folder and host, the open pop-up's rows, or the path being typed.
#[derive(Clone, Debug, Default)]
pub struct Place {
    pub folder: String,
    pub host: String,
    pub open: Option<Open>,
    /// The rows of the open pop-up.
    pub items: Vec<PickItem>,
    /// The text of the one-line folder field, which hangs under the folder button in place of its rows.
    pub typing: Option<String>,
    /// Directory candidates on the draft's host matching `typing`.
    pub dirs: Vec<String>,
    /// Highlighted directory candidate when navigating with arrow keys.
    pub dir_sel: Option<usize>,
    /// True while a directory listing request is in flight.
    pub dirs_loading: bool,
    /// Why listing remote directories failed, if it did.
    pub dirs_error: Option<String>,
}

/// A draft's header: its folder (emphasized, where the title sits once it has a session) and its host as pop-up
/// buttons, then the `⋯`. A pop-up hangs under its button.
pub fn draft_header(c: &ViewCtx, place: &Place, menu: &Menu, pick: Option<&Pick>) -> Div {
    let t = c.t;
    let folder_open = place.open == Some(Open::Folder);
    let pill = |which: Open, i: Icon, value: &str, emphasized: bool, open: bool| {
        let id = match which {
            Open::Folder => "place-folder",
            Open::Host => "place-host",
        };
        let hint = match which {
            Open::Folder => c.hint(&mu_front::keymap::FOLDER_PICKER),
            Open::Host => c.hint(&mu_front::keymap::HOST_PICKER),
        };
        let el = place_button(t, i, value, emphasized, open, hint);
        match pick {
            Some(pick) => {
                let choose = pick.clone();
                let key = match which {
                    Open::Folder => press::KeyRoute::Bind(&mu_front::keymap::FOLDER_PICKER),
                    Open::Host => press::KeyRoute::Bind(&mu_front::keymap::HOST_PICKER),
                };
                press::pressable_fill(id, el, Some(t.border), key, move |_, window, cx| {
                    choose(Press::Place(which), window, cx)
                })
                .debug_selector(move || id.to_string())
            }
            None => el.id(id),
        }
    };
    let mut row_ = header_row(t)
        .child(pill(Open::Folder, Icon::Folder, &place.folder, true, folder_open))
        .child(div().flex_1())
        .child(pill(Open::Host, Icon::Server, &place.host, false, place.open == Some(Open::Host)));
    row_ = match pick {
        Some(pick) => with_menu(c, row_, menu, pick),
        None => row_,
    };
    if let Some(open) = place.open {
        let hang = div().absolute().top_full().pt(pt(metrics::GRID));
        let body = match (open, &place.typing) {
            (Open::Folder, Some(text)) => {
                hang.left(pt(metrics::PAD)).child(deferred(dismissing(folder_field(c, place, text, pick), pick)))
            }
            (Open::Folder, None) => {
                hang.left(pt(metrics::PAD)).child(deferred(dismissing(items_menu(t, &place.items, pick), pick)))
            }
            (Open::Host, _) => {
                hang.right(pt(metrics::PAD)).child(deferred(dismissing(items_menu(t, &place.items, pick), pick)))
            }
        };
        row_ = row_.child(body);
    }
    row_
}

/// `pop` closing when the pointer goes down outside it. It occludes what is under it, as the `⋯` menu does.
fn dismissing(pop: Div, pick: Option<&Pick>) -> Div {
    match pick {
        Some(pick) => {
            let close = pick.clone();
            pop.occlude().on_mouse_down_out(move |_, window, cx| close(Press::Dismiss, window, cx))
        }
        None => pop,
    }
}

/// A pop-up button (HIG pop-up buttons): icon, value, chevron on `fill`. `emphasized` for the folder, which stands
/// where the title does.
fn place_button(t: &Theme, i: Icon, value: &str, emphasized: bool, open: bool, hint: Option<Div>) -> Div {
    div()
        .flex()
        .flex_shrink(1.0)
        .min_w_0()
        .items_center()
        .gap(pt(metrics::GRID))
        .h(pt(metrics::CONTROL_H_SM))
        .px(pt(metrics::GRID))
        .rounded(pt(metrics::RADIUS))
        .bg(if open { t.border } else { t.fill })
        .child(icon(i, ty::BODY, t.secondary))
        .child(press::truncated(
            if emphasized { "place-folder" } else { "place-host" },
            div()
                .when(emphasized, |d| d.font_weight(ty::BODY.emphasized))
                .when(!emphasized, |d| d.text_color(t.secondary))
                .child(value.to_string()),
            value.to_string(),
        ))
        .children(hint)
        .child(icon(Icon::ChevronDown, ty::SUBHEADLINE, t.tertiary))
}

/// The element id of a draft pop-up's `n`th row, which the end-to-end tests click.
pub fn row_id(n: usize) -> &'static str {
    const IDS: [&str; 12] = [
        "place-row-0",
        "place-row-1",
        "place-row-2",
        "place-row-3",
        "place-row-4",
        "place-row-5",
        "place-row-6",
        "place-row-7",
        "place-row-8",
        "place-row-9",
        "place-row-10",
        "place-row-11",
    ];
    IDS.get(n).copied().unwrap_or("place-row-more")
}

/// A pop-up's rows: the checkmark on the current value, a hairline above a row that asks for one.
fn items_menu(t: &Theme, items: &[PickItem], pick: Option<&Pick>) -> Div {
    popover(t).min_w(pt(metrics::LEFT_BAR_W - 2.0 * metrics::PAD)).max_w(pt(metrics::LEFT_BAR_W * 2.0)).children(
        items.iter().enumerate().flat_map(|(n, m)| {
            let sep = m.separator.then(|| div().py(pt(metrics::GRID)).child(separator(t)).into_any_element());
            let body = row(t, m.selected, true)
                .child(
                    div()
                        .flex_none()
                        .size(pt(ty::BODY.line))
                        .when(m.on, |d| d.child(icon(Icon::Check, ty::BODY, row_fg(t, m.selected, true, t.label)))),
                )
                .child(press::truncated(
                    press::item_id("pick-label", n),
                    div().flex_1().child(m.label.clone()),
                    m.label.clone(),
                ));
            let r = match pick {
                Some(pick) => {
                    let choose = pick.clone();
                    press::pressable_fill(
                        row_id(n),
                        body,
                        Some(t.fill),
                        press::KeyRoute::Nav("arrows + Enter + Esc"),
                        move |_, window, cx| choose(Press::Row(n), window, cx),
                    )
                    .debug_selector(move || row_id(n).to_string())
                }
                None => body.id(row_id(n)),
            };
            sep.into_iter().chain(std::iter::once(r.into_any_element()))
        }),
    )
}

/// Maximum directory rows shown at once in the "Other Folder…" popover.
const MAX_DIR_ROWS: usize = 8;

/// "Other Folder…": a path typed on the draft's host with live directory candidates and Tab completion.
fn folder_field(c: &ViewCtx, place: &Place, typed: &str, pick: Option<&Pick>) -> Div {
    let t = c.t;
    let can_confirm = !typed.trim().is_empty() || place.dir_sel.is_some_and(|i| i < place.dirs.len());
    let submit_hint = c.hint_prim(crate::keys::Prim::Submit);
    // gate: allow(raw-button) lone confirm button beside the folder path field
    let confirm_btn = button(t, "Choose", can_confirm)
        .gap(pt(metrics::GRID))
        .children(submit_hint.map(|h| if can_confirm { h.text_color(t.on_selection) } else { h }));
    let confirm: AnyElement = match pick {
        Some(pick) if can_confirm => {
            let choose = pick.clone();
            press::tip(
                press::pressable_fill(
                    "folder-confirm",
                    confirm_btn,
                    None,
                    press::KeyRoute::Nav("Enter"),
                    move |_, window, cx| choose(Press::ConfirmDir, window, cx),
                )
                .debug_selector(|| "folder-confirm".into()),
                c.tip_prim("Choose Folder", crate::keys::Prim::Submit),
            )
            .into_any_element()
        }
        _ => press::disabled(t, "folder-confirm", confirm_btn).into_any_element(),
    };

    let input_row = div()
        .flex()
        .items_center()
        .gap(pt(metrics::GRID))
        .child(text_field(t, typed, "/path/to/folder", true).flex_1().min_w_0())
        .child(confirm);

    let mut pop = popover(t)
        .w(pt(metrics::LEFT_BAR_W * 1.75))
        .gap(pt(metrics::GRID))
        .child(div().px(pt(metrics::GRID)).child(super::small(t).child("Folder on this host")))
        .child(input_row);

    if !place.dirs.is_empty() {
        let total = place.dirs.len();
        let start = place
            .dir_sel
            .map(|sel| sel.saturating_sub(MAX_DIR_ROWS / 2).min(total.saturating_sub(MAX_DIR_ROWS)))
            .unwrap_or(0);
        let end = (start + MAX_DIR_ROWS).min(total);
        pop = pop.child(div().py(pt(metrics::GRID / 2.0)).child(separator(t))).children((start..end).map(|i| {
            let path = &place.dirs[i];
            let selected = place.dir_sel == Some(i);
            let body = row(t, selected, true)
                .child(icon(Icon::Folder, ty::BODY, row_fg(t, selected, true, t.secondary)))
                .child(press::truncated(
                    press::item_id("dir-label", i),
                    div().flex_1().child(path.clone()),
                    path.clone(),
                ));
            match pick {
                Some(pick) => {
                    let choose = pick.clone();
                    press::pressable_fill(
                        press::item_id("dir-row", i),
                        body,
                        Some(t.fill),
                        press::KeyRoute::Nav("Tab or arrows + Enter"),
                        move |_, window, cx| choose(Press::Dir(i), window, cx),
                    )
                    .debug_selector(move || format!("dir-row-{i}"))
                    .into_any_element()
                }
                None => body.id(press::item_id("dir-row", i)).into_any_element(),
            }
        }));
    } else if place.dirs_loading {
        pop = pop
            .child(div().py(pt(metrics::GRID / 2.0)).child(separator(t)))
            .child(div().px(pt(metrics::GRID)).child(super::small(t).child("Loading folders…")));
    } else if let Some(err) = &place.dirs_error {
        pop = pop
            .child(div().py(pt(metrics::GRID / 2.0)).child(separator(t)))
            .child(div().px(pt(metrics::GRID)).child(super::small(t).text_color(t.err).child(err.clone())));
    }
    pop
}

fn header_row(t: &Theme) -> Div {
    text(t, ty::BODY)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(metrics::GRID))
        .h(pt(metrics::ROW_H + 4.0))
        .px(pt(metrics::PAD))
}

/// `row_` with the `⋯` button at its end, and the menu under it while it is open.
fn with_menu(c: &ViewCtx, mut row_: Div, menu: &Menu, pick: &Pick) -> Div {
    let t = c.t;
    let toggle = pick.clone();
    let palette_hint = c.hint(&mu_front::keymap::WINDOW_FULL_PALETTE);
    row_ = row_.child(press::tip(
        press::pressable_fill(
            "tile-menu",
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .gap(pt(metrics::GRID))
                .h(pt(metrics::CONTROL_H_SM))
                .min_w(pt(metrics::CONTROL_H_SM))
                .when(palette_hint.is_some(), |d| d.px(pt(metrics::GRID)))
                .rounded(pt(metrics::RADIUS))
                .when(menu.open, |d| d.bg(t.fill))
                .debug_selector(|| "tile-menu".to_string())
                .child(icon(Icon::Ellipsis, ty::BODY, t.secondary))
                .children(palette_hint),
            Some(t.fill),
            press::KeyRoute::Bind(&mu_front::keymap::WINDOW_FULL_PALETTE),
            move |_, window, cx| toggle(Press::Toggle, window, cx),
        ),
        c.tip("Actions", &mu_front::keymap::WINDOW_FULL_PALETTE),
    ));
    if menu.open {
        let close = pick.clone();
        row_ = row_.child(
            div().absolute().top_full().right(pt(metrics::PAD)).child(deferred(
                popover(t)
                    .min_w(pt(metrics::LEFT_BAR_W - 2.0 * metrics::PAD))
                    .occlude()
                    .on_mouse_down_out(move |_, window, cx| close(Press::Close, window, cx))
                    .children(menu.items().iter().enumerate().flat_map(|(n, item)| {
                        let choose = pick.clone();
                        let item = *item;
                        // Stopping the agent is set apart from the rest by a hairline.
                        let sep = (item == Item::Stop && n > 0)
                            .then(|| div().py(pt(metrics::GRID)).child(separator(t)).into_any_element());
                        let key = match item {
                            Item::Rename => press::KeyRoute::Command("/rename"),
                            Item::Fork => press::KeyRoute::Command("/fork"),
                            Item::Restart => press::KeyRoute::Nav("Enter in the connection dock"),
                            Item::NewAgent => press::KeyRoute::Nav("N or Enter in the connection dock"),
                            Item::Detach => press::KeyRoute::Bind(&mu_front::keymap::WINDOW_CLOSE_TILE),
                            Item::Stop => press::KeyRoute::Bind(&mu_front::keymap::WINDOW_STOP_AGENT),
                            Item::Lifecycle(_) => press::KeyRoute::Command("/archive"),
                        };
                        let hint = match item {
                            Item::Rename => c.hints.map(|_| super::key_hint_inline(t, "/rename")),
                            Item::Fork => c.hints.map(|_| super::key_hint_inline(t, "/fork")),
                            Item::Restart => c.hints.map(|_| super::key_hint_inline(t, &super::platform_keys("Enter"))),
                            Item::NewAgent => c.hints.map(|_| {
                                super::key_hint_inline(
                                    t,
                                    &super::platform_keys(if menu.can_restart { "N" } else { "Enter" }),
                                )
                            }),
                            Item::Detach => c.hint(&mu_front::keymap::WINDOW_CLOSE_TILE),
                            Item::Stop => c.hint(&mu_front::keymap::WINDOW_STOP_AGENT),
                            Item::Lifecycle(_) => None,
                        };
                        let label = item.label(menu.exited || menu.cold);
                        let r = press::pressable_fill(
                            item.id(),
                            row(t, false, true)
                                .debug_selector(move || item.id().to_string())
                                .child(press::truncated("label", div().flex_1().child(label), label))
                                .children(hint),
                            Some(t.fill),
                            key,
                            move |_, window, cx| choose(Press::Item(item), window, cx),
                        );
                        sep.into_iter().chain(std::iter::once(r.into_any_element()))
                    })),
            )),
        );
    }
    row_
}
