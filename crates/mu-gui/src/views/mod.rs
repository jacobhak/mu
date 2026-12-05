//! Views are functions from the theme, the state they show and whether they have focus to an element. They hold no
//! state: the entities that own it (the session, the window shell) own focus, and scrolling is GPUI's per-element
//! state (give a scrollable an `id`).
//!
//! The helpers here are the only way views set type, icons, boxes, rows, buttons and key hints, so every view looks
//! the same. Sizes come from `theme::ty` and `theme::metrics`, colours from `Theme`'s roles; views add no others.
use crate::theme::{TextStyle, Theme, metrics, mono as mono_family, sans, ty};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, Div, Global, Hsla, RenderOnce, ScrollHandle, Stateful, StyledText, Svg,
    TimedTransformation, Transformation, Window, canvas, div, fill, px, size, svg,
};
use mu_front::editor::Editor;
use std::rc::Rc;
use std::time::Duration;

pub mod agents;
pub mod composer;
pub mod context;
pub mod diff;
pub mod dock;
pub mod document;
pub mod files;
pub mod floating;
pub mod jobs;
pub mod line;
pub mod markdown;
pub mod memo;
pub mod memory;
pub mod output;
pub mod palette;
pub mod plan;
pub mod pty;
pub mod quicklook;
pub mod request;
pub mod review;
pub mod roles;
pub mod session;
pub mod settings;
pub mod setup;
pub mod subagent;
pub mod transcript;

/// What every view is given besides its own state.
pub struct ViewCtx<'a> {
    pub t: &'a Theme,
    /// The view's tile (or bar) has focus: it takes the keyboard.
    pub focused: bool,
    /// The tile is unfocused and other tiles share the tab: the view dims itself with `dim`, except a waiting
    /// request (the owner's decision: a request in an unfocused tile is not dimmed).
    pub dimmed: bool,
}

/// How far an unfocused tile's content fades (the owner's dimming).
pub const DIM_OPACITY: f32 = 0.42;

/// `d` faded when the view is dimmed.
pub fn dim(c: &ViewCtx, d: Div) -> Div {
    if c.dimmed { d.opacity(DIM_OPACITY) } else { d }
}

/// An agent's state, as a list row and a tab show it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentState {
    NeedsYou,
    Running,
    Idle,
    Finished,
    Failed,
}

// ---------------------------------------------------------------- type

/// Text in the system UI font, in a HIG text style, in `label`.
pub fn text(t: &Theme, s: TextStyle) -> Div {
    div().font_family(sans()).text_size(px(s.size)).line_height(px(s.line)).font_weight(s.weight).text_color(t.label)
}

/// Interface text: Body in `label`.
pub fn ui(t: &Theme) -> Div {
    text(t, ty::BODY)
}

/// Prose (the model's replies, the user's prompt, documents): editorial 14/22 in `text`.
pub fn prose(t: &Theme) -> Div {
    text(t, ty::PROSE).text_color(t.text)
}

/// Meta lines and secondary facts: Callout in `secondary`.
pub fn meta(t: &Theme) -> Div {
    text(t, ty::CALLOUT).text_color(t.secondary)
}

/// Small print: key hints, column headers, counts. Subheadline in `secondary`.
pub fn small(t: &Theme) -> Div {
    text(t, ty::SUBHEADLINE).text_color(t.secondary)
}

/// Code, paths, commands, diffs: the fixed-pitch font in the Code style, in `text`.
pub fn mono(t: &Theme) -> Div {
    div()
        .font_family(mono_family())
        .text_size(px(ty::CODE.size))
        .line_height(px(ty::CODE.line))
        .font_weight(ty::CODE.weight)
        .text_color(t.text)
}

// ---------------------------------------------------------------- icons

/// The Lucide icons bundled in `assets/icons`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)] // the bundled set, a few not drawn yet
pub enum Icon {
    Flag,
    Circle,
    CircleCheck,
    CircleX,
    CircleSlash,
    CircleDashed,
    CircleAlert,
    Loader,
    FileText,
    Search,
    Pencil,
    Terminal,
    Brain,
    Sparkles,
    Retry,
    Fold,
    Info,
    Bot,
    ListTodo,
    Plan,
    Pin,
    Image,
    Branch,
    ArrowDown,
    ChevronRight,
    ChevronDown,
    Ellipsis,
    X,
    Check,
    Plus,
    Folder,
    Clock,
    Eye,
    Lock,
    KeyRound,
    Link,
    Copy,
    ExternalLink,
    WifiOff,
    RefreshCw,
    Power,
    LogOut,
    LogIn,
    Trash,
    Square,
    SquareCheck,
    Menu,
    Settings,
    Upload,
    Download,
    GitFork,
    History,
    Undo,
    File,
    FilePlus,
    ChevronUp,
    Minus,
    CircleDot,
    Hourglass,
    Server,
    TriangleAlert,
    ArrowRight,
    LayoutGrid,
    PanelLeft,
    UserRound,
    Cpu,
    Globe,
    Plug,
    Unplug,
    NotebookPen,
    Palette,
    ScrollText,
    Bell,
    Keyboard,
    Gauge,
    SquarePen,
    Play,
    Save,
    TextCursor,
    AtSign,
}

impl Icon {
    fn file(self) -> &'static str {
        match self {
            Icon::Flag => "flag",
            Icon::Circle => "circle",
            Icon::CircleCheck => "circle-check",
            Icon::CircleX => "circle-x",
            Icon::CircleSlash => "circle-slash",
            Icon::CircleDashed => "circle-dashed",
            Icon::CircleAlert => "circle-alert",
            Icon::Loader => "loader-circle",
            Icon::FileText => "file-text",
            Icon::Search => "search",
            Icon::Pencil => "pencil",
            Icon::Terminal => "square-terminal",
            Icon::Brain => "brain",
            Icon::Sparkles => "sparkles",
            Icon::Retry => "rotate-cw",
            Icon::Fold => "fold-vertical",
            Icon::Info => "info",
            Icon::Bot => "bot",
            Icon::ListTodo => "list-todo",
            Icon::Plan => "clipboard-list",
            Icon::Pin => "pin",
            Icon::Image => "image",
            Icon::Branch => "git-branch",
            Icon::ArrowDown => "arrow-down",
            Icon::ChevronRight => "chevron-right",
            Icon::ChevronDown => "chevron-down",
            Icon::Ellipsis => "ellipsis",
            Icon::X => "x",
            Icon::Check => "check",
            Icon::Plus => "plus",
            Icon::Folder => "folder",
            Icon::Clock => "clock",
            Icon::Eye => "eye",
            Icon::Lock => "lock",
            Icon::KeyRound => "key-round",
            Icon::Link => "link",
            Icon::Copy => "copy",
            Icon::ExternalLink => "external-link",
            Icon::WifiOff => "wifi-off",
            Icon::RefreshCw => "refresh-cw",
            Icon::Power => "power",
            Icon::LogOut => "log-out",
            Icon::LogIn => "log-in",
            Icon::Trash => "trash-2",
            Icon::Square => "square",
            Icon::SquareCheck => "square-check",
            Icon::Menu => "menu",
            Icon::Settings => "settings",
            Icon::Upload => "upload",
            Icon::Download => "download",
            Icon::GitFork => "git-fork",
            Icon::History => "history",
            Icon::Undo => "undo-2",
            Icon::File => "file",
            Icon::FilePlus => "file-plus",
            Icon::ChevronUp => "chevron-up",
            Icon::Minus => "minus",
            Icon::CircleDot => "circle-dot",
            Icon::Hourglass => "hourglass",
            Icon::Server => "server",
            Icon::TriangleAlert => "triangle-alert",
            Icon::ArrowRight => "arrow-right",
            Icon::LayoutGrid => "layout-grid",
            Icon::PanelLeft => "panel-left",
            Icon::UserRound => "user-round",
            Icon::Cpu => "cpu",
            Icon::Globe => "globe",
            Icon::Plug => "plug",
            Icon::Unplug => "unplug",
            Icon::NotebookPen => "notebook-pen",
            Icon::Palette => "palette",
            Icon::ScrollText => "scroll-text",
            Icon::Bell => "bell",
            Icon::Keyboard => "keyboard",
            Icon::Gauge => "gauge",
            Icon::SquarePen => "square-pen",
            Icon::Play => "play",
            Icon::Save => "save",
            Icon::TextCursor => "text-cursor-input",
            Icon::AtSign => "at-sign",
        }
    }
}

thread_local! {
    /// Each list's scroll handle by id, with the child the keys were last on. The views hold no state, and the
    /// window draws on one thread.
    static SCROLLS: std::cell::RefCell<std::collections::HashMap<&'static str, (ScrollHandle, Option<usize>)>> =
        std::cell::RefCell::default();
}

/// A scrolling column for a list the keys move a selection through: when `selected` (the index of the selected
/// child) changes, the list scrolls to show it. The caller sets the height limit and adds the children.
pub fn scroll_list(id: &'static str, selected: Option<usize>) -> Stateful<Div> {
    let handle = SCROLLS.with(|s| {
        let mut s = s.borrow_mut();
        let (handle, last) = s.entry(id).or_default();
        if selected.is_some() && *last != selected {
            handle.scroll_to_item(selected.unwrap_or(0));
        }
        *last = selected;
        handle.clone()
    });
    div().id(id).flex().flex_col().overflow_y_scroll().track_scroll(&handle)
}

/// Which of `children` (indices among the list `id`'s children) its last frame drew at least partly in view, in
/// their order. `None` when the list has not been drawn.
pub fn in_view(id: &'static str, children: &[usize]) -> Option<Vec<usize>> {
    let handle = SCROLLS.with(|s| s.borrow().get(id).map(|(h, _)| h.clone()))?;
    let view = handle.bounds();
    if view.size.height <= px(0.0) {
        return None;
    }
    let shown = children
        .iter()
        .copied()
        .filter(|&i| {
            handle
                .bounds_for_item(i)
                .is_some_and(|b| b.bottom() > view.top() && b.top() < view.bottom() && b.size.height > px(0.0))
        })
        .collect();
    Some(shown)
}

/// Digits of one width (`tnum`), for a number that changes in place (a running timer), so its neighbours stay put.
pub fn tabular<T: Styled>(el: T) -> T {
    el.font_features(gpui::FontFeatures(std::sync::Arc::new(vec![("tnum".to_string(), 1)])))
}

/// Set by the scene renderer: a spinner is drawn at rest, as no frame clock runs there to turn it.
pub struct StillGlyphs;

impl Global for StillGlyphs {}

/// Frames a second the loader is presented at. Uncapped it follows the display (up to 120 Hz); measured in the
/// real window, 30 halves the CPU of a tile waiting on the model, and a lower rate saves little more.
const SPIN_FPS: f32 = 30.0;

/// An icon. The loader turns once a second, moved by the window's compositor on the scene it already has: a spin
/// that re-rendered the view every frame (`with_animation`) redrew the whole window at the display's rate.
#[derive(IntoElement)]
pub struct Glyph {
    svg: Svg,
    spin: bool,
}

impl Glyph {
    pub fn text_color(mut self, color: Hsla) -> Self {
        self.svg = self.svg.text_color(color);
        self
    }
}

impl RenderOnce for Glyph {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        if self.spin && !cx.has_global::<StillGlyphs>() {
            self.svg
                .with_timed_transformation(
                    TimedTransformation::rotation(Duration::from_secs(1), Transformation::default())
                        .with_max_fps(SPIN_FPS),
                )
                .into_any_element()
        } else {
            self.svg.into_any_element()
        }
    }
}

/// An icon sized proportionally to the text beside it (never oversized by a tall editorial line height).
pub fn icon(i: Icon, s: TextStyle, color: Hsla) -> Glyph {
    let dim = (s.size + 2.0).min(s.line);
    let svg = svg().path(format!("icons/{}.svg", i.file())).flex_none().size(px(dim)).text_color(color);
    Glyph { svg, spin: i == Icon::Loader }
}

/// An agent's state as an icon whose shape, not only its colour, tells the states apart.
pub fn state_icon(t: &Theme, state: AgentState, s: TextStyle) -> Glyph {
    let (i, c) = match state {
        AgentState::NeedsYou => (Icon::Flag, t.warn),
        AgentState::Running => (Icon::Loader, t.accent),
        AgentState::Idle => (Icon::Circle, t.tertiary),
        AgentState::Finished => (Icon::CircleCheck, t.ok),
        AgentState::Failed => (Icon::CircleX, t.err),
    };
    icon(i, s, c)
}

/// `state_icon` inside a list row: on the focused accent selection it takes the selection's text colour.
pub fn row_state_icon(t: &Theme, state: AgentState, s: TextStyle, selected: bool, focused: bool) -> Glyph {
    let i = state_icon(t, state, s);
    if selected && focused { i.text_color(t.on_selection) } else { i }
}

// ---------------------------------------------------------------- boxes, rows, buttons

/// A card on a surface: lifted `surface` fill, hairline `border`, card corner radius.
pub fn card(t: &Theme) -> Div {
    div().flex().flex_col().rounded(px(metrics::CARD_RADIUS)).bg(t.surface).border_1().border_color(t.border)
}

/// A horizontal hairline.
pub fn separator(t: &Theme) -> Div {
    div().flex_none().w_full().h(px(metrics::DIVIDER)).bg(t.separator)
}

/// A list row: `ROW_H` tall, the control radius, a selection highlight when `selected`, accent when the list has
/// focus (HIG focus-and-selection). The caller adds the children and sets their colours from `row_fg`.
pub fn row(t: &Theme, selected: bool, focused: bool) -> Div {
    let bg = match (selected, focused) {
        (true, true) => Some(t.selection),
        (true, false) => Some(t.selection_unfocused),
        _ => None,
    };
    ui(t)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(metrics::GRID))
        .min_h(px(metrics::ROW_H))
        .px(px(metrics::GRID))
        .rounded(px(metrics::RADIUS))
        .when_some(bg, |d, c| d.bg(c))
        .when(selected && focused, |d| d.text_color(t.on_selection))
}

/// The colour for secondary text in a row: on the accent selection it is the selection's own text colour.
pub fn row_fg(t: &Theme, selected: bool, focused: bool, normal: Hsla) -> Hsla {
    if selected && focused { t.on_selection } else { normal }
}

/// A push button: regular control height, the control radius. `primary` is the default button (accent, Return).
pub fn button(t: &Theme, label: &'static str, primary: bool) -> Div {
    ui(t)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(metrics::CONTROL_H))
        .px(px(metrics::PAD))
        .rounded(px(metrics::RADIUS))
        .when(primary, |d| d.bg(t.selection).text_color(t.on_selection))
        .when(!primary, |d| d.bg(t.fill))
        .child(label)
}

// ---------------------------------------------------------------- controls

/// The HIG's rounded text field: `fill` at control height with the control radius. While it takes the keys its
/// border is the focus ring and a caret follows the text; the border is always drawn so focus never moves it. A
/// masked field shows one bullet per character (only a pasted key is masked).
pub fn text_field(t: &Theme, value: &str, placeholder: &str, focused: bool, masked: bool) -> Div {
    let shown = if masked { "•".repeat(value.chars().count()) } else { value.to_string() };
    let caret = || div().flex_none().w(px(metrics::DIVIDER)).h(px(ty::BODY.line)).bg(t.accent);
    let inner = if shown.is_empty() {
        div()
            .flex()
            .items_center()
            .children(focused.then(caret))
            .child(ui(t).text_color(t.tertiary).child(placeholder.to_string()))
    } else {
        div().flex().items_center().min_w_0().child(prose(t).truncate().child(shown)).children(focused.then(caret))
    };
    div()
        .flex()
        .items_center()
        .min_w_0()
        .h(px(metrics::CONTROL_H))
        .px(px(metrics::GRID))
        .rounded(px(metrics::RADIUS))
        .bg(t.fill)
        .border_1()
        .border_color(if focused { t.focus_ring } else { gpui::transparent_black() })
        .child(inner)
}

/// A text field for prose answers (a dialog's free text or note): it wraps and grows with its text instead of
/// truncating, and while it takes the keys its caret sits at byte `caret` of `value` (placed from the text's layout,
/// so it follows the wrapping).
pub fn text_area(t: &Theme, value: &str, caret: usize, placeholder: &str, focused: bool) -> Div {
    if value.is_empty() {
        return text_field(t, value, placeholder, focused, false);
    }
    let styled = StyledText::new(value.to_string());
    let layout = styled.layout().clone();
    let at = caret.min(value.len());
    let color = t.accent;
    let bar = canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            if let Some(p) = layout.position_for_index(at) {
                window.paint_quad(fill(Bounds::new(p, size(px(metrics::DIVIDER), layout.line_height())), color));
            }
        },
    )
    .absolute()
    .size_full();
    let pad = ((metrics::CONTROL_H - ty::PROSE.line) / 2.0).max(0.0);
    div()
        .flex()
        .min_w_0()
        .min_h(px(metrics::CONTROL_H))
        .px(px(metrics::GRID))
        .py(px(pad))
        .rounded(px(metrics::RADIUS))
        .bg(t.fill)
        .border_1()
        .border_color(if focused { t.focus_ring } else { gpui::transparent_black() })
        .child(prose(t).relative().flex_1().min_w_0().child(styled).children(focused.then_some(bar)))
}

/// The byte in `ed.text()` where its cursor is: the place `text_area` draws the caret.
pub fn caret_byte(ed: &Editor) -> usize {
    let before: usize = ed.lines.iter().take(ed.row).map(|l| l.len() + 1).sum();
    let line = ed.lines.get(ed.row).map_or("", String::as_str);
    before + line.char_indices().nth(ed.col).map_or(line.len(), |(i, _)| i)
}

/// A checkbox at AppKit's regular size, drawn with Lucide's square icons; checked takes the accent.
pub fn checkbox(t: &Theme, checked: bool, on_selection: bool) -> Svg {
    let (i, c) = if checked { (Icon::SquareCheck, t.accent) } else { (Icon::Square, t.secondary) };
    let c = if on_selection { t.on_selection } else { c };
    svg().path(format!("icons/{}.svg", i.file())).flex_none().size(px(metrics::CHECKBOX)).text_color(c)
}

/// An `NSSwitch` at its regular size: a capsule track (accent when on, `fill` when off) and a round knob.
pub fn switch(t: &Theme, on: bool) -> Div {
    let knob = div().flex_none().size(px(metrics::CONTROL_H_SM)).rounded_full().bg(gpui::white()).shadow_sm();
    div()
        .flex()
        .flex_none()
        .items_center()
        .when(on, |d| d.justify_end())
        .w(px(metrics::SWITCH_W))
        .h(px(metrics::SWITCH_H))
        .px(px((metrics::SWITCH_H - metrics::CONTROL_H_SM) / 2.0))
        .rounded(px(metrics::capsule(metrics::SWITCH_H)))
        .bg(if on { t.accent } else { t.fill })
        .child(knob)
}

/// Callback when clicking a segment of a segmented control.
pub type SegSelect = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// A clickable segmented control: clicking segment `i` invokes `on_select(i, window, cx)`.
pub fn segmented_click(t: &Theme, labels: &[&'static str], selected: usize, on_select: SegSelect) -> Div {
    let inset = (metrics::CONTROL_H - metrics::CONTROL_H_SM) / 2.0;
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(metrics::CONTROL_H))
        .px(px(inset))
        .rounded(px(metrics::capsule(metrics::CONTROL_H)))
        .bg(t.fill)
        .children(labels.iter().enumerate().map(|(i, l)| {
            let on_select = on_select.clone();
            small(t)
                .id(("seg", i))
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .h(px(metrics::CONTROL_H_SM))
                .px(px(metrics::PAD))
                .rounded(px(metrics::capsule(metrics::CONTROL_H_SM)))
                .when(i == selected, |d| d.bg(t.raised).text_color(t.label).shadow_sm())
                .cursor_pointer()
                .on_click(move |_, window, cx| on_select(i, window, cx))
                .child(*l)
        }))
}

/// A pop-up button (HIG pop-up-buttons): the value and a chevron on `fill`, at control height.
pub fn popup_button(t: &Theme, value: &str) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(metrics::GRID))
        .h(px(metrics::CONTROL_H))
        .px(px(metrics::STACK))
        .rounded(px(metrics::RADIUS))
        .bg(t.fill)
        .child(ui(t).child(value.to_string()))
        .child(icon(Icon::ChevronDown, ty::SUBHEADLINE, t.secondary))
}

/// One item of a menu. `checked` draws the checkmark column's mark; `separator` draws a hairline above it. The
/// tile's `⋯` menu draws with it (Phase 6).
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, Default)]
pub struct MenuItem {
    pub label: &'static str,
    /// Emacs-style keys, drawn as macOS menus draw them; `""` for none.
    pub key: &'static str,
    pub checked: bool,
    pub selected: bool,
    pub separator: bool,
    pub disabled: bool,
    /// Opens a submenu: a trailing chevron in place of a shortcut (HIG menus).
    pub submenu: bool,
}

#[allow(dead_code)]
impl MenuItem {
    pub const fn new(label: &'static str, key: &'static str) -> Self {
        Self { label, key, checked: false, selected: false, separator: false, disabled: false, submenu: false }
    }
}

/// An overlay box: `raised`, a hairline border, the overlay shadow, a radius concentric with rows inset by `GRID`.
pub fn popover(t: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .p(px(metrics::GRID))
        .rounded(px(metrics::concentric(metrics::RADIUS, metrics::GRID)))
        .bg(t.raised)
        .border_1()
        .border_color(t.border)
        .shadow(t.overlay_shadow())
}

/// A menu, as the `/` menu's popover: a checkmark column, the label, the shortcut trailing. The caller positions it.
#[allow(dead_code)]
pub fn menu(t: &Theme, items: &[MenuItem]) -> Div {
    popover(t).min_w(px(metrics::LEFT_BAR_W - 2.0 * metrics::PAD)).children(items.iter().flat_map(|m| {
        let sep = m.separator.then(|| div().py(px(metrics::GRID)).child(separator(t)).into_any_element());
        let fg = |c| row_fg(t, m.selected, true, c);
        let r = row(t, m.selected, true)
            .child(
                div()
                    .flex_none()
                    .size(px(ty::BODY.line))
                    .when(m.checked, |d| d.child(icon(Icon::Check, ty::BODY, fg(t.label)))),
            )
            .child(div().flex_1().min_w_0().truncate().when(m.disabled, |d| d.text_color(t.tertiary)).child(m.label))
            .when(!m.key.is_empty(), |d| d.child(shortcut(t, m.key).text_color(fg(t.secondary))))
            .when(m.submenu, |d| d.child(icon(Icon::ChevronRight, ty::SUBHEADLINE, fg(t.secondary))));
        sep.into_iter().chain(std::iter::once(r.into_any_element()))
    }))
}

/// A grouped form's group (macOS System Settings): a `card` whose rows are split by inset hairlines.
pub fn form_group(t: &Theme, rows: Vec<AnyElement>) -> Div {
    let n = rows.len();
    let mut g = card(t);
    for (i, r) in rows.into_iter().enumerate() {
        g = g.child(r);
        if i + 1 < n {
            g = g.child(div().px(px(metrics::PAD)).child(separator(t)));
        }
    }
    g
}

/// A form row: the label leading, its control (or value) trailing.
pub fn form_row(t: &Theme, label: impl IntoElement, control: impl IntoElement) -> Div {
    ui(t)
        .flex()
        .items_center()
        .gap(px(metrics::STACK))
        .min_h(px(metrics::CONTROL_H))
        .px(px(metrics::PAD))
        .py(px(metrics::GRID))
        .child(div().flex_1().min_w_0().child(label))
        .child(div().flex_none().flex().items_center().gap(px(metrics::GRID)).child(control))
}

/// A form group's title, above the group.
pub fn form_title(t: &Theme, title: &'static str) -> Div {
    small(t).font_weight(ty::SUBHEADLINE.emphasized).px(px(metrics::PAD)).pb(px(metrics::GRID)).child(title)
}

/// A group under its title, as one block, so the column's gap falls above the title and not between the two.
pub fn titled_group(t: &Theme, title: &'static str, group: Div) -> Div {
    div().flex().flex_col().child(form_title(t, title)).child(group)
}

/// The dock: the box a request, a session state or the take-control question sits in, raised above the
/// composer. Its border is the focus ring while it takes the keys; always drawn so focus never moves it.
pub fn dock_frame(t: &Theme, focused: bool) -> Div {
    card(t)
        .m(px(metrics::PAD))
        .p(px(metrics::PAD))
        .gap(px(metrics::STACK))
        .min_h_0()
        .rounded(px(metrics::concentric(metrics::RADIUS, metrics::PAD)))
        .border_1()
        .border_color(if focused { t.focus_ring } else { gpui::transparent_black() })
}

/// A key hint formatted for the current platform: macOS glyphs on macOS, readable names (`Ctrl+`, `Enter`, `Esc`)
/// on Linux/other platforms.
pub fn shortcut(t: &Theme, keys: &str) -> Div {
    small(t).flex_none().whitespace_nowrap().child(platform_keys(keys))
}

/// Formats Emacs-style key names for the current platform (`mac_keys` on macOS, `Ctrl+`/`Alt+`/`Enter`/`Esc` on Linux).
pub fn platform_keys(keys: &str) -> String {
    if cfg!(target_os = "macos") {
        return mac_keys(keys);
    }
    keys.split(' ')
        .map(|chord| {
            let mut mods = String::new();
            let mut rest = chord;
            loop {
                if let Some(r) = rest.strip_prefix("C-") {
                    mods.push_str("Ctrl+");
                    rest = r;
                } else if let Some(r) = rest.strip_prefix("M-") {
                    mods.push_str("Alt+");
                    rest = r;
                } else if let Some(r) = rest.strip_prefix("S-") {
                    mods.push_str("Shift+");
                    rest = r;
                } else if let Some(r) = rest.strip_prefix("s-") {
                    mods.push_str("Super+");
                    rest = r;
                } else {
                    break;
                }
            }
            let key = match rest {
                "RET" | "Enter" | "enter" => "Enter".to_string(),
                "Esc" | "esc" => "Esc".to_string(),
                "Tab" | "tab" => "Tab".to_string(),
                "Up" | "up" => "↑".to_string(),
                "Down" | "down" => "↓".to_string(),
                "Left" | "left" => "←".to_string(),
                "Right" | "right" => "→".to_string(),
                k if k.chars().count() == 1 && !mods.is_empty() => k.to_uppercase(),
                k => k.to_string(),
            };
            format!("{mods}{key}")
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Emacs-style key names (`C-x 3`, `M-x`, `S-Up`) and plain keys (`Enter`, `Esc`) in the macOS glyphs, modifiers
/// in Control, Option, Shift, Command order (HIG keyboards#Custom-keyboard-shortcuts).
pub fn mac_keys(keys: &str) -> String {
    keys.split(' ')
        .map(|chord| {
            let mut mods = String::new();
            let mut rest = chord;
            loop {
                if let Some(r) = rest.strip_prefix("C-") {
                    mods.push('⌃');
                    rest = r;
                } else if let Some(r) = rest.strip_prefix("M-") {
                    mods.push('⌥');
                    rest = r;
                } else if let Some(r) = rest.strip_prefix("S-") {
                    mods.push('⇧');
                    rest = r;
                } else if let Some(r) = rest.strip_prefix("s-") {
                    mods.push('⌘');
                    rest = r;
                } else {
                    break;
                }
            }
            let key = match rest {
                "RET" | "Enter" | "enter" => "↩".to_string(),
                "Esc" | "esc" => "⎋".to_string(),
                "Tab" | "tab" => "⇥".to_string(),
                "Up" | "up" => "↑".to_string(),
                "Down" | "down" => "↓".to_string(),
                "Left" | "left" => "←".to_string(),
                "Right" | "right" => "→".to_string(),
                k if k.chars().count() == 1 => k.to_uppercase(),
                k => k.to_string(),
            };
            format!("{mods}{key}")
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_caret_byte_counts_bytes_across_lines_and_wide_chars() {
        let mut ed = Editor::from_text("åäö\nhej");
        assert_eq!(caret_byte(&ed), "åäö\nhej".len(), "from_text leaves the cursor at the end");
        ed.row = 0;
        ed.col = 2;
        assert_eq!(caret_byte(&ed), "åä".len());
        ed.row = 1;
        ed.col = 1;
        assert_eq!(caret_byte(&ed), "åäö\nh".len());
    }
}
