use super::*;
use crate::ux::press;
use crate::views::{popover, row, row_fg};
use gpui::{ClickEvent, Deferred, ScrollHandle, anchored, deferred, px};

const KEYS: press::KeyRoute = press::KeyRoute::Nav("F10, arrows, Enter");

impl Shell {
    pub(super) fn render_app_menu(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let t = &self.theme;
        let scroll = self.app_menu.as_ref().map(|m| &m.scroll);
        let bar = ui(t).flex().flex_none().items_center().w_full().h(pt(metrics::ROW_H)).px(pt(metrics::GRID));
        let bar = bar.bg(t.chrome);
        if Self::compact_menu(window) {
            return bar.justify_end().child(self.menu_title("Menu", None, scroll, window, cx));
        }
        // The list of menus, left open by a window that was compact, hangs under the first title.
        let shown = self.app_menu.as_ref().map(|m| m.group.unwrap_or(0));
        bar.children(menus::MENUS.iter().enumerate().map(|(i, menu)| {
            let open = scroll.filter(|_| shown == Some(i));
            self.menu_title(menu.title, Some(i), open, window, cx)
        }))
    }

    fn menu_title(
        &self,
        label: &'static str,
        group: Option<usize>,
        open: Option<&ScrollHandle>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = &self.theme;
        let was_open = self.app_menu.as_ref().is_some_and(|m| m.group == group);
        let title = div()
            .debug_selector(move || format!("linux-menu-{label}"))
            .flex()
            .items_center()
            .h_full()
            .px(pt(metrics::STACK))
            .rounded(pt(metrics::RADIUS))
            .when(open.is_some(), |d| d.bg(t.fill))
            .child(label);
        let title = press::pressable_down(
            title,
            Some(t.fill),
            KEYS,
            cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                // The list's outside press has already closed it: opening it again would undo that.
                if !was_open {
                    this.open_menu(group, window, cx);
                }
            }),
        );
        let list = open.map(|scroll| div().absolute().top_full().left_0().child(self.menu_list(scroll, window, cx)));
        div().relative().flex_none().h_full().child(title).children(list)
    }

    fn menu_list(&self, scroll: &ScrollHandle, window: &Window, cx: &mut Context<Self>) -> Deferred {
        let t = &self.theme;
        let selected = self.app_menu.as_ref().map_or(0, |m| m.selected);
        let height = f32::from(window.viewport_size().height) / zoom::factor(window);
        // Below the bar, less the list's padding and border and the margin to the window's edge.
        let room = height - metrics::ROW_H - 4.0 * metrics::GRID - 2.0 * metrics::DIVIDER;
        let entries = self.menu_entries(cx);
        let checks = entries.iter().any(|e| e.checked);
        let rows = entries.into_iter().enumerate().map(|(i, entry)| {
            let lit = i == selected;
            let secondary = row_fg(t, lit, true, t.secondary);
            let label = entry.label;
            let line = row(t, lit, true)
                .debug_selector(move || format!("linux-menu-item-{label}"))
                .when(checks, |d| {
                    let mark = entry.checked.then(|| icon(Icon::Check, ty::BODY, row_fg(t, lit, true, t.label)));
                    d.child(div().flex_none().w(pt(ty::BODY.line)).children(mark))
                })
                .child(div().flex_1().whitespace_nowrap().child(label))
                .child(div().pl(pt(metrics::PAD)).whitespace_nowrap().text_color(secondary).child(entry.hint))
                .children(entry.group.map(|_| icon(Icon::ChevronRight, ty::BODY, secondary)));
            let item = press::pressable_fill(
                press::item_id("linux-menu-item", i),
                line,
                (!lit).then_some(t.fill),
                KEYS,
                cx.listener(move |this, _: &ClickEvent, window, cx| this.choose_menu(i, window, cx)),
            );
            div().flex().flex_col().flex_none().children(entry.separator.then(|| separator(t))).child(item)
        });
        let list = div()
            .id("linux-menu-list")
            .flex()
            .flex_col()
            .max_h(pt(room))
            .overflow_y_scroll()
            .track_scroll(scroll)
            .children(rows);
        let menu = popover(t)
            .min_w(pt(metrics::RIGHT_BAR_W))
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, window, cx| this.close_menu(window, cx)))
            .child(list);
        // gate: allow(fixed-size) a margin from the window's edge, which the zoom does not move
        deferred(anchored().snap_to_window_with_margin(px(metrics::GRID)).child(menu)).with_priority(1)
    }
}
