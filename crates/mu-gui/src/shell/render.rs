//! How the shell draws: the tile tree with its dividers, the bars, the tab bar, the status bar, and the layers over
//! the window (the palette, the setup panel, the floating panel).
use super::*;
use crate::decorations::{self, Csd};
use crate::ux::press;
use crate::views::composer::{ProviderQuota, provider_quotas, text_width, usage_row};
use crate::zoom::pt;

fn quota_strip(t: &Theme, quotas: &[ProviderQuota], available: f32, window: &Window) -> Div {
    let width = |s: &str| text_width(window, s, t.secondary).ceil();
    let group_width = |q: &ProviderQuota| {
        width(&q.name)
            + q.facts
                .iter()
                .map(|f| {
                    width(&f.label)
                        + width(&format!("{}%", f.percent))
                        + width(&f.resets)
                        + metrics::STACK
                        + 2.0 * metrics::GRID
                })
                .sum::<f32>()
    };
    let total = quotas.iter().map(group_width).sum::<f32>() + (quotas.len() - 1) as f32 * metrics::PAD;
    let visible = if total <= available {
        quotas
    } else {
        let primary = quotas.iter().find(|q| q.focused).unwrap_or(&quotas[0]);
        std::slice::from_ref(primary)
    };
    let extra = quotas.len() - visible.len();
    let more = format!("+{extra}");
    let room = available - if extra > 0 { width(&more) + metrics::PAD } else { 0.0 };
    div()
        .flex()
        .items_center()
        .gap(pt(metrics::PAD))
        .whitespace_nowrap()
        .children(visible.iter().map(|q| {
            let mut facts = q.facts.as_slice();
            if visible.len() == 1 && group_width(q) > room {
                facts = &facts[..1];
            }
            div()
                .flex()
                .gap(pt(metrics::STACK))
                .overflow_hidden()
                .child(div().text_color(t.label).child(q.name.clone()))
                .child(usage_row(t, facts))
        }))
        .children(
            (extra > 0).then(|| {
                div().flex_none().text_color(t.accent).debug_selector(|| "status-more-quotas".into()).child(more)
            }),
        )
}

impl Shell {
    /// What the views the shell draws itself are given: the theme and, with `[gui] shortcut_hints`, the keymap.
    pub(super) fn view_ctx(&self, focused: bool, dimmed: bool) -> ViewCtx<'_> {
        ViewCtx { t: &self.theme, focused, dimmed, hints: self.opts.gui.shortcut_hints.then_some(&*self.km) }
    }

    /// The view a tile shows. A session tile draws its entity, the other views their own; a tile whose entity is gone
    /// (a session that ended) holds a placeholder.
    fn render_tile(&self, kind: &ViewKind, focused: bool) -> AnyElement {
        if let ViewKind::Session(k) = kind
            && let Some(view) = self.sessions.get(k)
        {
            return view.clone().into_any_element();
        }
        if let Some(h) = self.views.iter().find(|h| &h.kind == kind) {
            return h.view.clone().into_any_element();
        }
        self.placeholder(kind, focused)
    }

    fn placeholder(&self, kind: &ViewKind, focused: bool) -> AnyElement {
        let t = &self.theme;
        let c = self.view_ctx(focused, !focused);
        let label = kind.label();
        let header = ui(t)
            .flex()
            .flex_none()
            .items_center()
            .gap(pt(metrics::GRID))
            .h(pt(metrics::ROW_H))
            .px(pt(metrics::PAD))
            .child(press::truncated(
                "placeholder-title",
                div().flex_1().font_weight(ty::BODY.emphasized).child(label),
                label,
            ));
        let body =
            div().flex_1().flex().items_center().justify_center().child(small(t).child(format!("{label} is closed")));
        dim(&c, div().flex().flex_col().size_full().child(header).child(separator(t)).child(body)).into_any_element()
    }

    fn render_node(
        &self,
        node: &Node,
        path: &mut Vec<bool>,
        tab: &Tab,
        rects: &[(TileId, Rect)],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match node {
            Node::Leaf(id) => self.render_leaf(*id, tab, rects, cx),
            Node::Split { axis, ratio, a, b } => {
                let mut part = |n: &Node, side: bool, grow: f32, cx: &mut Context<Self>| {
                    let c = div().flex_basis(pt(0.)).flex_grow(grow).flex_shrink(1.0).min_w_0().min_h_0();
                    let c = match axis {
                        Axis::Row => c.h_full(),
                        Axis::Col => c.w_full(),
                    };
                    path.push(side);
                    let child = self.render_node(n, path, tab, rects, cx);
                    path.pop();
                    c.child(child)
                };
                let first = part(a, false, *ratio, cx);
                let second = part(b, true, 1.0 - ratio, cx);
                let bounds = Rc::new(Cell::new(Bounds::default()));
                let (split_axis, split_path, split_bounds) = (*axis, path.clone(), bounds.clone());
                let handle = self.handle(split_axis, "split-divider", cx, move |_| Drag::Split {
                    path: split_path.clone(),
                    axis: split_axis,
                    bounds: split_bounds.clone(),
                });
                let measure = {
                    let bounds = bounds.clone();
                    gpui::canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {}).absolute().size_full()
                };
                let d = div().relative().flex().size_full();
                let d = match axis {
                    Axis::Row => d.flex_row(),
                    Axis::Col => d.flex_col(),
                };
                d.child(measure).child(first).child(handle).child(second).into_any_element()
            }
        }
    }

    /// A divider: a hairline with a small grab area that takes the pointer, which turns to the resize
    /// cursor over it (NSSplitView's thin style: nothing else changes).
    fn handle(
        &self,
        axis: Axis,
        selector: &'static str,
        cx: &mut Context<Self>,
        start: impl Fn(&MouseDownEvent) -> Drag + 'static,
    ) -> Div {
        let t = &self.theme;
        const GRAB: f32 = 3.0;
        let line = divider(t, axis);
        let h = div().flex_none().relative().occlude();
        let h = match axis {
            Axis::Row => h.w(pt(GRAB)).ml(pt(-(GRAB - metrics::DIVIDER))).h_full().cursor_col_resize(),
            Axis::Col => h.h(pt(GRAB)).mt(pt(-(GRAB - metrics::DIVIDER))).w_full().cursor_row_resize(),
        };
        let line = match axis {
            Axis::Row => line.absolute().right_0().top_0(),
            Axis::Col => line.absolute().bottom_0().left_0(),
        };
        press::surface_down(
            h.debug_selector(move || selector.to_string()).child(line),
            cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                this.drag = Some(start(ev));
                cx.stop_propagation();
            }),
        )
    }

    /// The pointer moved with a divider held.
    fn drag_to(&mut self, at: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let Some(drag) = &self.drag else { return };
        let (path, axis, b) = match drag {
            Drag::Window => {
                self.drag = None;
                window.start_window_move();
                return;
            }
            Drag::LeftBar { start_x, width } | Drag::RightBar { start_x, width } => {
                let left = matches!(drag, Drag::LeftBar { .. });
                let side = if left { Side::Left } else { Side::Right };
                let scale = crate::zoom::factor(window);
                let viewport = f32::from(window.viewport_size().width) / scale;
                let delta = f32::from(at.x - *start_x) / scale;
                if self.set_bar_width(side, viewport, width + if left { delta } else { -delta }) {
                    cx.notify();
                }
                return;
            }
            Drag::Split { path, axis, bounds } => (path, *axis, bounds.get()),
        };
        let (from, size, pos) = match axis {
            Axis::Row => (b.origin.x, b.size.width, at.x),
            Axis::Col => (b.origin.y, b.size.height, at.y),
        };
        let size: f32 = size.into();
        if size <= 0.0 {
            return;
        }
        let ratio = (f32::from(pos) - f32::from(from)) / size;
        let path = path.clone();
        if self.tab_mut().set_ratio(&path, ratio) {
            cx.notify();
        }
    }

    fn render_leaf(&self, id: TileId, tab: &Tab, rects: &[(TileId, Rect)], cx: &mut Context<Self>) -> AnyElement {
        let t = &self.theme;
        let Some(kind) = tab.kind(id) else { return div().into_any_element() };
        let focused = tab.focus == Focus::Tile(id);
        let multi = rects.len() > 1 || tab.left_on || tab.right_on;
        panel()
            .id(("tile", id))
            .size_full()
            .bg(if focused { t.window } else { t.sunk })
            .when(multi, |d| d.border_t_2().border_color(if focused { t.accent } else { gpui::transparent_black() }))
            .capture_any_mouse_down(cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                if this.tab().focus != Focus::Tile(id) || this.tab().renaming {
                    this.focus_view(Focus::Tile(id), window, cx);
                }
            }))
            .child(self.render_tile(kind, focused))
            .into_any_element()
    }

    pub(super) fn bar_widths(&self, tab: &Tab, viewport: f32) -> [Option<f32>; 2] {
        let left = tab.left.as_ref().is_some_and(|bar| tab.left_on && !bar.views.is_empty());
        let right = tab.right.as_ref().filter(|bar| tab.right_on && !bar.views.is_empty());
        let room = (viewport - metrics::DIVIDER * f32::from(u8::from(left) + u8::from(right.is_some()))).max(0.0);
        let right = right.map(|bar| {
            let default = if bar.views.iter().any(|v| matches!(v, ViewKind::Pr { .. })) {
                metrics::PR_BAR_W
            } else {
                metrics::RIGHT_BAR_W
            };
            let reserve = if left { metrics::BAR_MIN_W.min(room / 3.0) } else { 0.0 };
            Self::clamp_bar_width(room, reserve, self.right_bar_width.unwrap_or(default))
        });
        let left = left.then(|| Self::clamp_bar_width(room, right.unwrap_or(0.0), self.left_bar_width));
        [left, right]
    }

    fn clamp_bar_width(room: f32, other: f32, width: f32) -> f32 {
        // Leave the center at least as wide as either sidebar.
        let max = ((room - other) / 2.0).min(room - 2.0 * other).max(0.0);
        width.clamp(metrics::BAR_MIN_W.min(max), max)
    }

    pub(super) fn set_bar_width(&mut self, side: Side, viewport: f32, desired: f32) -> bool {
        let [left, right] = self.bar_widths(self.tab(), viewport);
        let (current, other) = match side {
            Side::Left => (left, right),
            Side::Right => (right, left),
        };
        let Some(current) = current else { return false };
        let room = viewport - metrics::DIVIDER * if other.is_some() { 2.0 } else { 1.0 };
        let width = Self::clamp_bar_width(room, other.unwrap_or(0.0), desired);
        if width == current {
            return false;
        }
        match side {
            Side::Left => self.left_bar_width = width,
            Side::Right => self.right_bar_width = Some(width),
        }
        true
    }

    /// A bar holds one view, or several stacked or tabbed. The view that takes the keys is the bar's selected one.
    fn render_bar(&self, tab: &Tab, side: Side, w: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (bar, on) = match side {
            Side::Left => (tab.left.as_ref(), tab.left_on),
            Side::Right => (tab.right.as_ref(), tab.right_on),
        };
        let bar: &Bar = bar.filter(|_| on)?;
        let sel = bar.selected.min(bar.views.len().checked_sub(1)?);
        let t = &self.theme;
        let bar_focused = tab.focus == Focus::Bar(side);
        let section = |i: usize, kind: &ViewKind, cx: &mut Context<Self>| {
            let focused = bar_focused && i == sel;
            panel()
                .flex_1()
                .min_h_0()
                .w_full()
                .capture_any_mouse_down(cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                    let tab = this.tab();
                    let cur = match side {
                        Side::Left => tab.left.as_ref().map(|b| b.selected),
                        Side::Right => tab.right.as_ref().map(|b| b.selected),
                    };
                    if tab.focus != Focus::Bar(side) || cur != Some(i) || tab.renaming {
                        this.bar_select(side, i, window, cx);
                    }
                }))
                .child(self.render_tile(kind, focused))
        };
        let body = match bar.mode {
            BarMode::Stacked => {
                let mut col = div().flex().flex_col().size_full().min_h_0();
                for (i, v) in bar.views.iter().enumerate() {
                    if i > 0 {
                        col = col.child(divider(t, Axis::Col));
                    }
                    col = col.child(section(i, v, cx));
                }
                col.into_any_element()
            }
            BarMode::Tabbed => {
                let labels: Vec<&'static str> = bar.views.iter().map(ViewKind::label).collect();
                let weak = cx.weak_entity();
                let on_seg: crate::views::SegSelect = Rc::new(move |i, window, cx| {
                    ux::gone::update(&weak, cx, |this, cx| this.bar_select(side, i, window, cx));
                });
                // Directional window focus moves between views once focus is in this sidebar.
                let route = |_| press::KeyRoute::Nav("Focus this sidebar, then use Focus Up or Focus Down");
                div()
                    .flex()
                    .flex_col()
                    .size_full()
                    .min_h_0()
                    .child(
                        div()
                            .flex_none()
                            .p(pt(metrics::PAD))
                            .child(crate::views::segmented_click(t, &labels, sel, route, on_seg).w_full()),
                    )
                    .child(section(sel, &bar.views[sel], cx))
                    .into_any_element()
            }
        };
        Some(
            panel()
                .debug_selector(move || match side {
                    Side::Left => "left-sidebar".into(),
                    Side::Right => "right-sidebar".into(),
                })
                .w(pt(w))
                .h_full()
                .flex_none()
                .border_t_2()
                .border_color(if bar_focused { t.accent } else { gpui::transparent_black() })
                .bg(t.sunk)
                .child(body)
                .into_any_element(),
        )
    }

    /// A tab's label: its name, and while its sessions need you, a flag with their count.
    fn tab_label(&self, n: usize, cx: &App) -> Div {
        let t = &self.theme;
        let tab = &self.tabs[n];
        let waiting =
            tab.sessions().iter().filter(|s| self.sessions.get(s).is_some_and(|v| v.read(cx).needs_you())).count();
        div().flex().items_center().gap(pt(metrics::GRID)).child(self.tab_title(n, cx)).when(waiting > 0, |d| {
            d.child(
                small(t)
                    .flex()
                    .items_center()
                    .text_color(t.warn)
                    .child(icon(Icon::Flag, ty::SUBHEADLINE, t.warn))
                    .child(waiting.to_string()),
            )
        })
    }

    /// The tab bar, in the title bar after the window controls: it drags the window like a title bar does. A
    /// client-decorated window (`csd`) has its controls in it, on the sides the desktop puts them.
    fn render_tab_bar(&self, csd: Option<Csd>, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.theme;
        let c = self.view_ctx(true, false);
        let lead = if cfg!(target_os = "macos") { metrics::TRAFFIC_LIGHTS_W } else { metrics::PAD };
        let left_controls = csd.and_then(|d| decorations::controls(t, d, true));
        let bar = ui(t)
            .flex()
            .flex_none()
            .items_center()
            .h(pt(metrics::TITLE_BAR_H))
            .pl(pt(if left_controls.is_some() { metrics::GRID } else { lead }))
            .pr(pt(if csd.is_some() { metrics::GRID } else { metrics::PAD }))
            .gap(pt(metrics::GRID))
            .window_control_area(WindowControlArea::Drag)
            .text_color(t.secondary)
            .children(left_controls);
        // A double click on the bar, as on a title bar. The tabs and the plus stop their own presses. Linux has no
        // drag area of the platform's: a press arms a move that the first drag starts, so a double click still lands.
        let mut bar = press::surface_down(
            bar,
            cx.listener(move |this, ev: &MouseDownEvent, window, _| {
                if csd.is_some() && ev.click_count == 1 {
                    this.drag = Some(Drag::Window);
                }
                if ev.click_count == 2 {
                    // macOS does what the system setting says (zoom, minimize or nothing).
                    if cfg!(target_os = "macos") {
                        window.titlebar_double_click();
                    } else {
                        window.zoom_window();
                    }
                }
            }),
        );
        for (n, tab) in self.tabs.iter().enumerate() {
            let active = n == self.active;
            // A tab being renamed holds its field in place of its title; the field has its own fill.
            let label = if active && tab.renaming {
                text_field(t, tab.name.as_deref().unwrap_or(""), "", true).into_any_element()
            } else {
                self.tab_label(n, cx).into_any_element()
            };
            bar = bar.child(
                press::pressable_down(
                    div()
                        .flex()
                        .items_center()
                        .h(pt(metrics::CONTROL_H))
                        .px(pt(metrics::STACK))
                        .rounded(pt(metrics::RADIUS))
                        .gap(pt(metrics::GRID))
                        .when(active && !tab.renaming, |d| d.bg(t.fill).text_color(t.label)),
                    None,
                    press::KeyRoute::Bind(&mu_front::keymap::WINDOW_NEXT_TAB),
                    cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.go_tab(n);
                        this.after_change(window, cx);
                    }),
                )
                .child(label)
                .children(crate::keys::tab_bind(n).and_then(|b| c.hint(b)).filter(|_| !tab.renaming)),
            );
        }
        let new_tab_hint = c.hint(&mu_front::keymap::WINDOW_NEW_TAB);
        bar = bar.child(press::tip(
            press::pressable_down(
                div()
                    .id("new-tab")
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(pt(metrics::GRID))
                    .h(pt(metrics::CONTROL_H))
                    .min_w(pt(metrics::CONTROL_H))
                    .when(new_tab_hint.is_some(), |d| d.px(pt(metrics::GRID)))
                    .child(icon(Icon::Plus, ty::BODY, t.tertiary))
                    .children(new_tab_hint),
                None,
                press::KeyRoute::Bind(&mu_front::keymap::WINDOW_NEW_TAB),
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.new_tab(window, cx)
                }),
            ),
            c.tip("New Tab", &mu_front::keymap::WINDOW_NEW_TAB),
        ));
        if let Some(d) = csd {
            bar = press::secondary_down(bar, move |ev, window, _| {
                if d.controls.window_menu {
                    window.show_window_menu(ev.position);
                }
            });
            bar = bar.child(div().flex_1()).children(decorations::controls(t, d, false));
        }
        bar.into_any_element()
    }

    /// The status bar covers the whole app: the profile, how many sessions run or need you, and the last message.
    fn render_status_bar(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.theme;
        let c = self.view_ctx(true, false);
        let running = self.sessions.values().filter(|v| v.read(cx).running()).count();
        let need = self.sessions.values().filter(|v| v.read(cx).needs_you()).count();
        let profile = self.home.profile().map_or_else(|| "μ".to_string(), |p| format!("μ {p}"));
        let pending = window
            .pending_input_keystrokes()
            .map(|k| k.iter().map(|k| k.unparse(host_os())).collect::<Vec<_>>().join(" "))
            // gate: allow(swallowed-error) no pending keystroke shows nothing: an empty string
            .unwrap_or_default();
        let focused = self
            .focused_session()
            .or(self.tab().last_session)
            .and_then(|k| self.sessions.get(&k))
            .map(|v| v.read(cx).agent());
        let sessions = self.sessions.values().map(|v| {
            let view = v.read(cx);
            (view.agent(), view.quota_received_at)
        });
        let quotas = provider_quotas(self.quota_accounts(cx), sessions, focused, mu_base::message::now_ms());
        let note = self.note.clone().or_else(|| self.hub.read(cx).stop_error().map(|why| why.to_owned().into()));
        let quota_button = (!quotas.is_empty()).then(|| {
            let width = |s: &str| text_width(window, s, t.secondary);
            let mut reserved =
                width(&profile) + width(&pending) + 2.0 * metrics::PAD + 6.0 * metrics::STACK + ty::SUBHEADLINE.size;
            if let Some(keys) = c.hint_label(&mu_front::keymap::WINDOW_SWITCH_PROFILE) {
                reserved += width(&keys) + metrics::PAD;
            }
            if running > 0 {
                reserved += width(&format!("{running} running")) + metrics::PAD;
            }
            if need > 0 {
                reserved += width(&format!("{need} need you")) + ty::SUBHEADLINE.size + metrics::PAD;
                if let Some(keys) = c.hint_label(&mu_front::keymap::WINDOW_NEXT_REQUEST) {
                    reserved += width(&keys) + metrics::PAD;
                }
            }
            if let Some(n) = &note {
                reserved += width(&n.to_string()) + width("Undo") + metrics::PAD;
            }
            let available = f32::from(window.viewport_size().width) / crate::zoom::factor(window) - reserved;
            press::tip(
                press::pressable_fill(
                    "status-quotas",
                    quota_strip(t, &quotas, available, window)
                        .rounded(pt(metrics::RADIUS))
                        .px(pt(metrics::GRID))
                        .max_w(pt(available.max(0.0)))
                        .overflow_hidden(),
                    Some(t.fill),
                    press::KeyRoute::Command("/usage"),
                    cx.listener(|this, _, window, cx| {
                        this.show_usage(window, cx);
                        if let Some(h) = this.views.iter().find(|h| h.kind == ViewKind::Usage) {
                            h.view.update(cx, |view, cx| view.show_limits(cx));
                        }
                    }),
                )
                .debug_selector(|| "status-quotas".into()),
                "Usage · Limits",
            )
        });
        let item = || div().flex().items_center().gap(pt(metrics::GRID));
        let profile_button = press::tip(
            press::pressable_down(
                div()
                    .id("profile-selector")
                    .flex()
                    .items_center()
                    .gap(pt(metrics::GRID / 2.0))
                    .px(pt(metrics::GRID))
                    .py(pt(2.0))
                    .rounded(pt(metrics::RADIUS))
                    .text_color(t.label),
                Some(t.fill),
                press::KeyRoute::Bind(&mu_front::keymap::WINDOW_SWITCH_PROFILE),
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.switch_profile_picker(window, cx);
                }),
            )
            .child(profile)
            .children(c.hint(&mu_front::keymap::WINDOW_SWITCH_PROFILE))
            .child(icon(Icon::ChevronDown, ty::SUBHEADLINE, t.tertiary)),
            c.tip("Switch Profile", &mu_front::keymap::WINDOW_SWITCH_PROFILE),
        );
        let left = div()
            .flex()
            .items_center()
            .gap(pt(metrics::PAD))
            .child(profile_button)
            // Like the TUI's footer, a count that is zero is left out.
            .when(running > 0, |d| d.child(item().text_color(t.accent).child(format!("{running} running"))))
            .when(need > 0, |d| {
                d.child(
                    item()
                        .text_color(t.warn)
                        .child(icon(Icon::Flag, ty::SUBHEADLINE, t.warn))
                        .child(format!("{need} need you"))
                        .children(c.hint(&mu_front::keymap::WINDOW_NEXT_REQUEST)),
                )
            });
        // With nothing else to say, the right of the bar names the three keys that open everything else.
        let idle_keys = (note.is_none() && pending.is_empty())
            .then(|| {
                use mu_front::keymap::{WINDOW_AGENT_PALETTE, WINDOW_FULL_PALETTE, WINDOW_SPLIT};
                [("Commands", &WINDOW_FULL_PALETTE), ("Agents", &WINDOW_AGENT_PALETTE), ("New Session", &WINDOW_SPLIT)]
                    .into_iter()
                    .filter_map(|(what, b)| c.hint_label(b).map(|k| format!("{k} {what}")))
                    .collect::<Vec<_>>()
                    .join("  ·  ")
            })
            .filter(|s| !s.is_empty());
        small(t)
            .flex()
            .flex_none()
            .items_center()
            .gap(pt(metrics::STACK))
            .h(pt(metrics::STATUS_BAR_H))
            .px(pt(metrics::PAD))
            .child(left)
            .when(!pending.is_empty(), |d| d.child(div().text_color(t.accent).child(format!("{pending} …"))))
            .when_some(note, |d, n| {
                let undo = self.undo.as_ref().is_some_and(|u| u.note.to_string() == n.to_string());
                d.child(div().child(n.to_string())).when(undo, |d| {
                    d.child(press::pressable_fill(
                        "status-undo",
                        div()
                            .px(pt(metrics::GRID))
                            .rounded(pt(metrics::RADIUS))
                            .text_color(t.accent)
                            .debug_selector(|| "status-undo".to_string())
                            .child("Undo"),
                        Some(t.fill),
                        press::KeyRoute::Command("/unarchive"),
                        cx.listener(|this, _, window, cx| this.undo_archive(window, cx)),
                    ))
                })
            })
            .child(match idle_keys {
                Some(keys) => press::truncated(
                    "status-keys",
                    div().flex_1().whitespace_nowrap().text_right().child(keys.clone()),
                    keys,
                )
                .into_any_element(),
                None => div().flex_1().into_any_element(),
            })
            .children(quota_button)
            .into_any_element()
    }

    /// The palette over the window, under the title bar on a scrim. Its keys are its own
    /// context's, and typed text goes to its query.
    fn render_palette(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.palette.as_ref()?;
        let c = self.view_ctx(true, false);
        let shell = cx.entity();
        let pick: crate::views::palette::Pick =
            Rc::new(move |index, window, app| shell.update(app, |this, cx| this.palette_pick(index, window, cx)));
        let list = crate::views::palette::view(&c, &p.model, Some(&p.line), Some(&pick));
        Some(
            press::surface_down(
                div()
                    .key_context("palette")
                    .track_focus(&p.focus)
                    .absolute()
                    .inset_0()
                    .flex()
                    .justify_center()
                    .items_start()
                    .pt(pt(metrics::TITLE_BAR_H + metrics::PAD_WIDE))
                    .bg(self.theme.scrim),
                cx.listener(|this, _: &MouseDownEvent, window, cx| this.close_palette(window, cx)),
            )
            .on_action(cx.listener(|this, run: &Run, window, cx| this.palette_action(run, window, cx)))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                let Some(key) = crate::keys::key_of(&ev.keystroke) else { return };
                let bind = if this.km.hit(&mu_front::keymap::SELECT_CONTEXT_UP, &key) {
                    &mu_front::keymap::SELECT_CONTEXT_UP
                } else if this.km.hit(&mu_front::keymap::SELECT_CONTEXT_DOWN, &key) {
                    &mu_front::keymap::SELECT_CONTEXT_DOWN
                } else {
                    return;
                };
                this.palette_action(&Run { ctx: bind.ctx, name: bind.name }, window, cx);
                cx.stop_propagation();
            }))
            .child(press::swallow_down(div()).child(list))
            .into_any_element(),
        )
    }

    /// The setup panel over the window: the flow's screen, with the keys its context takes.
    fn render_setup(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let panel = self.setup.panel()?;
        let c = self.view_ctx(true, false);
        let weak: WeakEntity<Self> = cx.weak_entity();
        let click: crate::views::setup::Click = Rc::new(move |hit, window, cx: &mut App| {
            ux::gone::update(&weak, cx, |this, cx| {
                let acts = this.setup.press(hit);
                this.run_setup(acts, window, cx);
                cx.notify();
            });
        });
        let dismissable = matches!(panel, crate::views::setup::Panel::List(_) | crate::views::setup::Panel::Loading(_));
        let view = press::swallow_down(div())
            .child(crate::views::setup::view(&c, &panel, Some(&click), self.setup_line.as_ref()))
            .into_any_element();
        let root = div()
            .key_context("select")
            .track_focus(&self.setup_focus)
            .absolute()
            .inset_0()
            .on_action(cx.listener(|this, run: &Run, window, cx| this.setup_action(run, window, cx)))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| this.setup_typed(ev, window, cx)))
            .child(if self.setup.scrim() {
                floating::layer(&self.theme, view)
            } else {
                // The theme picker has no scrim, so the preview behind it is true.
                div().absolute().inset_0().flex().justify_center().items_center().child(view)
            });
        // A click outside a picker or a wait is its Esc; a typed field keeps what is typed.
        let root = if dismissable {
            press::surface_down(
                root,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    let acts = this.setup.cancel();
                    this.run_setup(acts, window, cx);
                }),
            )
        } else {
            root
        };
        Some(root.into_any_element())
    }

    /// The floating panel over the window: the session with its request docked, its header's Open in Tile and
    /// Close. The session is the same entity its tile shows, if a tile shows it.
    fn render_float(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let key = self.float?;
        let view = self.sessions.get(&key)?.clone();
        let (title, host) = {
            let s = view.read(cx);
            (s.title(), s.host_name().to_string())
        };
        let weak: WeakEntity<Self> = cx.weak_entity();
        let (open_weak, close_weak) = (weak.clone(), weak);
        let on_open: Press = Rc::new(move |window: &mut Window, cx: &mut App| {
            ux::gone::update(&open_weak, cx, |this, cx| this.open_float_in_tile(window, cx));
        });
        let on_close: Press = Rc::new(move |window: &mut Window, cx: &mut App| {
            ux::gone::update(&close_weak, cx, |this, cx| this.close_float(window, cx));
        });
        let c = self.view_ctx(true, false);
        let panel = FloatingPanel {
            title,
            host,
            body: view.into_any_element(),
            on_open: Some(on_open),
            on_close: Some(on_close),
        };
        Some(floating::layer(&self.theme, floating::view(&c, panel)).into_any_element())
    }

    fn render_quick_look(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let quick = self.quick_look.as_ref()?;
        let weak = cx.weak_entity();
        let close: quicklook::Close = Rc::new(move |window, cx| {
            ux::gone::update(&weak, cx, |this, cx| this.close_quick_look(window, cx));
        });
        let view = quicklook::view(&self.view_ctx(true, false), &quick.viewer, &close, window, cx);
        let layer = div().absolute().inset_0().flex().flex_col().track_focus(&quick.focus).occlude().child(view);
        Some(gpui::deferred(layer).with_priority(2).into_any_element())
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::zoom::apply(window, self.opts.gui.zoom);
        let t = self.theme.clone();
        let csd = self.scene_csd.or_else(|| decorations::of(window, cx));
        let Some(tab) = self.tabs.get(self.active) else {
            return div().size_full().bg(t.chrome).into_any_element();
        };
        let rects = tab.rects();
        let main = match tab.zoom {
            Some(z) => self.render_leaf(z, tab, &rects, cx),
            None => self.render_node(&tab.root, &mut Vec::new(), tab, &rects, cx),
        };
        let viewport = f32::from(window.viewport_size().width) / crate::zoom::factor(window);
        let mut body = div().flex().flex_row().flex_1().min_h_0().border_y_1().border_color(t.separator);
        let [left, right] = self.bar_widths(tab, viewport);
        if let Some(width) = left
            && let Some(bar) = self.render_bar(tab, Side::Left, width, cx)
        {
            let handle = self.handle(Axis::Row, "left-sidebar-divider", cx, move |ev| Drag::LeftBar {
                start_x: ev.position.x,
                width,
            });
            body = body.child(bar).child(handle);
        }
        body = body.child(div().flex_1().min_w_0().h_full().bg(t.window).child(main));
        if let Some(width) = right
            && let Some(bar) = self.render_bar(tab, Side::Right, width, cx)
        {
            let handle = self.handle(Axis::Row, "right-sidebar-divider", cx, move |ev| Drag::RightBar {
                start_x: ev.position.x,
                width,
            });
            body = body.child(handle).child(bar);
        }

        let root = div()
            .key_context("window")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(t.chrome)
            .text_color(t.text)
            .on_action(cx.listener(|this, run: &Run, window, cx| {
                if this.quick_look.is_some() {
                    if crate::keys::APP_ACTIONS.contains(&run.name) || menus::System::of(run.name).is_some() {
                        cx.propagate();
                    }
                    return;
                }
                // Quit and Settings are the app's, handled past the window (`app.rs`): an action stops at its
                // first listener unless it propagates.
                let app_owned =
                    crate::keys::APP_ACTIONS.contains(&run.name) || (run.name == "close_tile" && this.closes_window());
                // Modal overlays block background tile/tab mutations (next_request still cycles waiting floats).
                let modal = this.palette.is_some()
                    || this.setup.open()
                    || this.add_remote.is_some()
                    || this.setup_sheet_open()
                    || (this.float.is_some() && run.name != "next_request");
                if run.ctx == "menu"
                    && let Some(text) = menus::slash_text(run.name)
                {
                    if modal {
                        this.note = Some("Close the open panel first (Esc), then try again.".into());
                        cx.notify();
                    } else {
                        this.menu_slash(&text, window, cx);
                    }
                } else if (run.ctx == "window" && !app_owned)
                    || (matches!(run.ctx, "chat" | "pr" | "pr_write" | "pr_diff" | "pr_diff_write")
                        && keys::handled(run.ctx, run.name))
                {
                    if modal {
                        this.note = Some("Close the open panel first (Esc), then try again.".into());
                        cx.notify();
                        return;
                    }
                    let handled = match run.ctx {
                        "chat" => this.run_chat_action(run, window, cx),
                        "pr" | "pr_write" => this.run_pr_action(run.name, window, cx),
                        "pr_diff" | "pr_diff_write" => this.run_pr_diff_action(run.name, window, cx),
                        _ => this.window_action(run.name, window, cx),
                    };
                    if !handled {
                        cx.propagate();
                    }
                } else {
                    cx.propagate();
                }
            }))
            .capture_key_down(cx.listener(|this, _: &KeyDownEvent, _, cx| this.pulse_presence(cx)))
            .capture_any_mouse_down(cx.listener(|this, _: &MouseDownEvent, _, cx| this.pulse_presence(cx)))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| this.on_key(ev, window, cx)))
            .on_modifiers_changed(cx.listener(|this, ev: &gpui::ModifiersChangedEvent, _, cx| {
                let held = crate::keys::mods_of(&ev.modifiers);
                let numbering = crate::keys::holds_modifiers_of(&this.km, &mu_front::keymap::WINDOW_AGENT_1, held);
                this.number_hints(numbering, cx);
            }))
            .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, window, cx| {
                if ev.dragging() {
                    this.drag_to(ev.position, window, cx);
                } else {
                    this.drag = None;
                }
            }))
            .on_mouse_up_out(gpui::MouseButton::Left, cx.listener(|this, _, _, _| this.drag = None));
        // A click on blank space focuses the shell's own handle: the composer takes the keys back. A held
        // divider lets go.
        press::surface_up(
            root,
            cx.listener(|this, _, window, cx| {
                if this.drag.take().is_some_and(|d| !matches!(d, Drag::Window)) {
                    return;
                }
                cx.defer_in(window, |this, window, cx| this.focus_default(window, cx))
            }),
        )
        .when(cfg!(target_os = "linux"), |root| root.child(self.render_app_menu(window, cx)))
        .child(self.render_tab_bar(csd, cx))
        .child(body)
        .child(self.render_status_bar(window, cx))
        .when_some(self.render_float(cx), |d, f| d.child(f))
        .when_some(self.render_palette(cx), |d, p| d.child(p))
        .when_some(self.render_add_remote(cx), |d, p| d.child(p))
        .when_some(self.render_onboarding(cx), |d, p| d.child(p))
        .when_some(self.render_setup(cx), |d, p| d.child(p))
        .children(self.render_quick_look(window, cx))
        .into_any_element()
    }
}
