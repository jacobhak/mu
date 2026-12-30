//! Views are functions from the theme, the state they show and whether they have focus to an element. They hold no
//! state: the entities that own it (the session, the window shell) own focus, and scrolling is GPUI's per-element
//! state (give a scrollable an `id`).
//!
//! The helpers here are the only way views set type, icons, boxes, rows, buttons and key hints, so every view looks
//! the same. Sizes come from `theme::ty` and `theme::metrics`, colours from `Theme`'s roles; views add no others.
use crate::theme::{TextStyle, Theme, metrics, mono as mono_family, sans, ty};
use crate::ux::press;
use crate::ux::secret::Entry;
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, Div, Global, Hsla, RenderOnce, ScrollHandle, SharedString, Stateful, StyledText, Svg,
    TimedTransformation, Transformation, Window, canvas, div, fill, px, size, svg,
};
use mu_front::editor::Editor;
use mu_front::keymap::{Bind, Keymap};
use std::rc::Rc;
use std::time::Duration;

pub mod agents;
pub mod artifact;
pub mod chart;
pub mod composer;
pub mod context;
pub mod diagram;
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
pub mod onboarding;
pub mod output;
pub mod palette;
pub mod plan;
pub mod pr;
pub mod pr_panel;
pub mod pty;
pub mod quicklook;
pub mod reply;
pub mod request;
pub mod review;
pub mod roles;
pub mod session;
pub mod settings;
pub mod setup;
pub mod subagent;
pub mod transcript;
pub mod usage;

/// What every view is given besides its own state.
pub struct ViewCtx<'a> {
    pub t: &'a Theme,
    /// The view's tile (or bar) has focus: it takes the keyboard.
    pub focused: bool,
    /// The tile is unfocused and other tiles share the tab: the view dims itself with `dim`, except a waiting
    /// request (the owner's decision: a request in an unfocused tile is not dimmed).
    pub dimmed: bool,
    /// The keymap the shortcut hints read; `None` with `[gui] shortcut_hints` off.
    pub hints: Option<&'a Keymap>,
}

impl ViewCtx<'_> {
    /// The primary binding of `b` as a hint spells it; `None` when hints are off or `b` is unbound.
    pub fn hint_label(&self, b: &Bind) -> Option<String> {
        let label = crate::keys::primary(self.hints?, b);
        (!label.is_empty()).then_some(label)
    }

    /// The quiet inline hint for `b`; `None` when hints are off or `b` is unbound.
    pub fn hint(&self, b: &Bind) -> Option<Div> {
        self.hint_label(b).map(|l| key_hint_inline(self.t, &l))
    }

    /// The quiet inline hint for a primitive key (`Esc`, `End`); `None` when hints are off.
    pub fn hint_prim(&self, p: crate::keys::Prim) -> Option<Div> {
        self.hints.map(|_| key_hint_inline(self.t, &crate::keys::prim_label(p)))
    }

    /// `label` with a primitive key after it, for a tooltip.
    pub fn tip_prim(&self, label: &str, p: crate::keys::Prim) -> String {
        match self.hints {
            Some(_) => format!("{label}  {}", crate::keys::prim_label(p)),
            None => label.to_string(),
        }
    }

    /// `label` with its binding after it (`New Tab  ⌘T`), for a tooltip; `label` alone when there is no hint.
    pub fn tip(&self, label: &str, b: &Bind) -> String {
        match self.hint_label(b) {
            Some(k) => format!("{label}  {k}"),
            None => label.to_string(),
        }
    }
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
    div().font_family(sans()).text_size(pt(s.size)).line_height(pt(s.line)).font_weight(s.weight).text_color(t.label)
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
        .text_size(pt(ty::CODE.size))
        .line_height(pt(ty::CODE.line))
        .font_weight(ty::CODE.weight)
        .text_color(t.text)
}

// ---------------------------------------------------------------- icons

/// The Lucide icons bundled in `assets/icons`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Flag,
    Circle,
    CircleCheck,
    CircleX,
    CircleSlash,
    CircleStop,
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
    ArrowUp,
    ChevronRight,
    ChevronDown,
    Ellipsis,
    X,
    Check,
    Plus,
    Folder,
    Clock,
    Link,
    ExternalLink,
    WifiOff,
    Square,
    SquareCheck,
    Menu,
    File,
    FilePlus,
    CircleDot,
    Hourglass,
    Server,
    TriangleAlert,
    LayoutGrid,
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
    PrOpen,
    PrDraft,
    PrClosed,
    Merge,
    Commit,
    Minus,
    /// Two overlapping squares: a maximized window's restore.
    Restore,
}

impl Icon {
    fn file(self) -> &'static str {
        match self {
            Icon::Flag => "flag",
            Icon::Circle => "circle",
            Icon::CircleCheck => "circle-check",
            Icon::CircleX => "circle-x",
            Icon::CircleSlash => "circle-slash",
            Icon::CircleStop => "circle-stop",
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
            Icon::ArrowUp => "arrow-up",
            Icon::ChevronRight => "chevron-right",
            Icon::ChevronDown => "chevron-down",
            Icon::Ellipsis => "ellipsis",
            Icon::X => "x",
            Icon::Check => "check",
            Icon::Plus => "plus",
            Icon::Folder => "folder",
            Icon::Clock => "clock",
            Icon::Link => "link",
            Icon::ExternalLink => "external-link",
            Icon::WifiOff => "wifi-off",
            Icon::Square => "square",
            Icon::SquareCheck => "square-check",
            Icon::Menu => "menu",
            Icon::File => "file",
            Icon::FilePlus => "file-plus",
            Icon::CircleDot => "circle-dot",
            Icon::Hourglass => "hourglass",
            Icon::Server => "server",
            Icon::TriangleAlert => "triangle-alert",
            Icon::LayoutGrid => "layout-grid",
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
            Icon::PrOpen => "git-pull-request-arrow",
            Icon::PrDraft => "git-pull-request-draft",
            Icon::PrClosed => "git-pull-request-closed",
            Icon::Merge => "git-merge",
            Icon::Commit => "git-commit-horizontal",
            Icon::Minus => "minus",
            Icon::Restore => "copy",
        }
    }
}

thread_local! {
    /// Each list's scroll handle by id, with the child the keys were last on. The views hold no state, and the
    /// window draws on one thread.
    static SCROLLS: std::cell::RefCell<std::collections::HashMap<&'static str, (ScrollHandle, Option<usize>)>> =
        std::cell::RefCell::default();
    /// Fallback per-id state for stateless scene renders of `scroll_list_pinned`.
    static SCENE_PINNED_SCROLLS: std::cell::RefCell<std::collections::HashMap<&'static str, PinnedScroll>> =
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

/// Per-view scroll state for `scroll_list_pinned`, keeping independent windows' scroll offsets, viewport heights,
/// and child bounds isolated from each other.
#[derive(Clone, Default)]
pub struct PinnedScroll {
    handle: ScrollHandle,
    last: std::rc::Rc<std::cell::Cell<Option<usize>>>,
    applied_h: std::rc::Rc<std::cell::Cell<gpui::Pixels>>,
    prev_h: std::rc::Rc<std::cell::Cell<gpui::Pixels>>,
    children: std::rc::Rc<std::cell::RefCell<Vec<Bounds<gpui::Pixels>>>>,
}

impl PinnedScroll {
    pub fn new() -> Self {
        Self::default()
    }

    /// Which of `children` (indices among the inner column's children) its last frame drew at least partly in view.
    pub fn in_view(&self, children: &[usize]) -> Option<Vec<usize>> {
        let view = self.handle.bounds();
        if view.size.height <= px(0.0) {
            return None;
        }
        let inner = self.children.borrow();
        let shown = children
            .iter()
            .copied()
            .filter(|&i| {
                inner
                    .get(i)
                    .is_some_and(|b| b.bottom() > view.top() && b.top() < view.bottom() && b.size.height > px(0.0))
            })
            .collect();
        Some(shown)
    }

    #[cfg(test)]
    pub(crate) fn bounds(&self) -> Bounds<gpui::Pixels> {
        self.handle.bounds()
    }

    #[cfg(test)]
    pub(crate) fn max_offset(&self) -> gpui::Point<gpui::Pixels> {
        self.handle.max_offset()
    }

    #[cfg(test)]
    pub(crate) fn children_bounds(&self) -> Vec<Bounds<gpui::Pixels>> {
        self.children.borrow().clone()
    }
}

/// Callback invoked once when a pinned scroll list's viewport height or scroll offset changes during prepaint.
pub type OnScrollResize = std::rc::Rc<dyn Fn(&mut Window, &mut App)>;

/// Like `scroll_list`, but places `content` inside a non-shrinking inner flex column whose `min_h` matches the
/// viewport height so `mt_auto()` pins trailing sections to the bottom when there is spare space while overflowing
/// content still scrolls as one list. Uses per-view `scroll` state when provided, falling back to a scene-scoped
/// entry by `id`.
pub fn scroll_list_pinned(
    id: &'static str,
    scroll: Option<&PinnedScroll>,
    selected: Option<usize>,
    on_relayout: Option<OnScrollResize>,
    content: Div,
) -> Stateful<Div> {
    let state = match scroll {
        Some(s) => s.clone(),
        None => SCENE_PINNED_SCROLLS.with(|m| m.borrow_mut().entry(id).or_default().clone()),
    };
    let prev_selected = state.last.get();
    let scroll_to = (selected.is_some() && prev_selected != selected).then_some(selected).flatten();
    state.last.set(selected);
    let view_h = state.applied_h.get();
    let track = state.handle.clone();
    let applied_h = state.applied_h.clone();
    let prev_h = state.prev_h.clone();
    let children_cell = state.children.clone();
    let inner = content
        .flex()
        .flex_col()
        .flex_none()
        .w_full()
        .when(view_h > px(0.0), |d| d.min_h(view_h))
        .on_children_prepainted(move |kids, window, cx| {
            *children_cell.borrow_mut() = kids.clone();
            let view = track.bounds();
            if view.size.height > px(0.0) {
                let actual = view.size.height;
                let cur = applied_h.get();
                let mut needs_relayout = false;
                if (actual - cur).abs() <= px(1.0) {
                    if (prev_h.get() - cur).abs() > px(1.0) && (actual - view_h).abs() <= px(1.0) {
                        prev_h.set(cur);
                    }
                } else if (actual - prev_h.get()).abs() > px(1.0) {
                    prev_h.set(cur);
                    applied_h.set(actual);
                    needs_relayout = true;
                }
                if let Some(ix) = scroll_to
                    && let Some(item) = kids.get(ix)
                {
                    let offset = track.offset();
                    let next_y = if item.top() < view.top() {
                        Some(offset.y + (view.top() - item.top()))
                    } else if item.bottom() > view.bottom() {
                        Some(offset.y - (item.bottom() - view.bottom()))
                    } else {
                        None
                    };
                    if let Some(y) = next_y {
                        let min_y = -track.max_offset().y;
                        let clamped = y.clamp(min_y, px(0.0));
                        if (clamped - offset.y).abs() > px(0.5) {
                            track.set_offset(gpui::point(offset.x, clamped));
                            needs_relayout = true;
                        }
                    }
                }
                if needs_relayout && let Some(on_relayout) = &on_relayout {
                    let on_relayout = on_relayout.clone();
                    window.defer(cx, move |window, cx| on_relayout(window, cx));
                }
            }
        });
    div().id(id).flex().flex_col().overflow_y_scroll().track_scroll(&state.handle).child(inner)
}

/// Digits of one width (`tnum`), for a number that changes in place (a running timer), so its neighbours stay put.
pub fn tabular<T: Styled>(el: T) -> T {
    el.font_features(gpui::FontFeatures(std::sync::Arc::new(vec![("tnum".to_string(), 1)])))
}

/// Set by the scene renderer: a spinner is drawn at rest, as no frame clock runs there to turn it.
pub struct StillGlyphs;

impl Global for StillGlyphs {}

/// Frames a second the loader is presented at while the window is active.
const SPIN_FPS: f32 = 12.0;

/// An icon. The loader turns once a second while the window is active, moved by the window's compositor on the scene
/// it already has: a spin that re-rendered the view every frame (`with_animation`) redrew the whole window at the
/// display's rate.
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
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        if self.spin && window.is_window_active() && !cx.has_global::<StillGlyphs>() {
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

/// The size of an icon beside text of style `s`: proportional to the text, never oversized by a tall line height.
pub fn icon_size(s: TextStyle) -> f32 {
    (s.size + 2.0).min(s.line)
}

/// An icon sized proportionally to the text beside it (never oversized by a tall editorial line height).
pub fn icon(i: Icon, s: TextStyle, color: Hsla) -> Glyph {
    let svg = svg().path(format!("icons/{}.svg", i.file())).flex_none().size(pt(icon_size(s))).text_color(color);
    Glyph { svg, spin: i == Icon::Loader }
}

/// An agent's state as an icon whose shape, not only its colour, tells the states apart.
pub fn state_icon(t: &Theme, state: AgentState, s: TextStyle) -> Glyph {
    let (i, c) = match state {
        AgentState::NeedsYou => (Icon::Flag, t.warn),
        AgentState::Running => (Icon::CircleDot, t.accent),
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
    div().flex().flex_col().rounded(pt(metrics::CARD_RADIUS)).bg(t.surface).border_1().border_color(t.border)
}

/// A horizontal hairline.
pub fn separator(t: &Theme) -> Div {
    div().flex_none().w_full().h(pt(metrics::DIVIDER)).bg(t.separator)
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
        .gap(pt(metrics::GRID))
        .min_h(pt(metrics::ROW_H))
        .px(pt(metrics::GRID))
        .rounded(pt(metrics::RADIUS))
        .when_some(bg, |d, c| d.bg(c))
        .when(selected && focused, |d| d.text_color(t.on_selection))
}

/// The colour for secondary text in a row: on the accent selection it is the selection's own text colour.
pub fn row_fg(t: &Theme, selected: bool, focused: bool, normal: Hsla) -> Hsla {
    if selected && focused { t.on_selection } else { normal }
}

/// A push button: regular control height, the control radius. `primary` is the default button (accent, Return).
pub fn button(t: &Theme, label: impl Into<SharedString>, primary: bool) -> Div {
    ui(t)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(pt(metrics::CONTROL_H))
        .px(pt(metrics::PAD))
        .rounded(pt(metrics::RADIUS))
        .when(primary, |d| d.bg(t.selection).text_color(t.on_selection))
        .when(!primary, |d| d.bg(t.fill))
        .child(label.into())
}

// ---------------------------------------------------------------- controls

/// The HIG's rounded text field: `fill` at control height with the control radius. While it takes the keys its
/// border is the focus ring and a caret follows the text; the border is always drawn so focus never moves it.
pub fn text_field(t: &Theme, value: &str, placeholder: &str, focused: bool) -> Div {
    shell(t, value.to_string(), placeholder, focused)
}

/// A field for a typed `Entry`: a hidden one shows one bullet per character.
pub fn entry_field(t: &Theme, value: &Entry, placeholder: &str, focused: bool) -> Div {
    shell(t, value.shown(), placeholder, focused)
}

fn shell(t: &Theme, shown: String, placeholder: &str, focused: bool) -> Div {
    let caret = || div().flex_none().w(pt(metrics::DIVIDER)).h(pt(ty::BODY.line)).bg(t.accent);
    let inner = if shown.is_empty() {
        div()
            .flex()
            .items_center()
            .children(focused.then(caret))
            .child(ui(t).text_color(t.tertiary).child(placeholder.to_string()))
    } else {
        div()
            .flex()
            .items_center()
            .min_w_0()
            .child(press::truncated(
                press::child_id("field-value", placeholder.to_string()),
                prose(t).child(shown.clone()),
                shown,
            ))
            .children(focused.then(caret))
    };
    div()
        .flex()
        .items_center()
        .min_w_0()
        .h(pt(metrics::CONTROL_H))
        .px(pt(metrics::GRID))
        .rounded(pt(metrics::RADIUS))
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
        return text_field(t, value, placeholder, focused);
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
        .min_h(pt(metrics::CONTROL_H))
        .px(pt(metrics::GRID))
        .py(pt(pad))
        .rounded(pt(metrics::RADIUS))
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
    svg().path(format!("icons/{}.svg", i.file())).flex_none().size(pt(metrics::CHECKBOX)).text_color(c)
}

/// An `NSSwitch` at its regular size: a capsule track (accent when on, `fill` when off) and a round knob.
pub fn switch(t: &Theme, on: bool) -> Div {
    let knob = div().flex_none().size(pt(metrics::CONTROL_H_SM)).rounded_full().bg(t.switch_knob).shadow_sm();
    div()
        .flex()
        .flex_none()
        .items_center()
        .when(on, |d| d.justify_end())
        .w(pt(metrics::SWITCH_W))
        .h(pt(metrics::SWITCH_H))
        .px(pt((metrics::SWITCH_H - metrics::CONTROL_H_SM) / 2.0))
        .rounded(pt(metrics::capsule(metrics::SWITCH_H)))
        .bg(if on { t.accent } else { t.fill })
        .child(knob)
}

/// Callback when clicking a segment of a segmented control.
pub type SegSelect = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// A clickable segmented control: clicking segment `i` invokes `on_select(i, window, cx)`.
pub fn segmented_click(
    t: &Theme,
    labels: &[&'static str],
    selected: usize,
    route: impl Fn(usize) -> press::KeyRoute,
    on_select: SegSelect,
) -> Div {
    segmented_click_named(t, "seg", labels, None, selected, route, on_select)
}

/// A segmented control with stable IDs and debug selectors of the form `<id>-<index>`.
fn segmented_click_named(
    t: &Theme,
    id: &'static str,
    labels: &[&'static str],
    hints: Option<&[&'static str]>,
    selected: usize,
    route: impl Fn(usize) -> press::KeyRoute,
    on_select: SegSelect,
) -> Div {
    let inset = (metrics::CONTROL_H - metrics::CONTROL_H_SM) / 2.0;
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(pt(metrics::CONTROL_H))
        .px(pt(inset))
        .rounded(pt(metrics::capsule(metrics::CONTROL_H)))
        .bg(t.fill)
        .children(labels.iter().enumerate().map(|(i, l)| {
            let on_select = on_select.clone();
            let hint = hints.and_then(|keys| keys.get(i).copied());
            let seg = press::pressable_fill(
                press::item_id(id, i),
                small(t)
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap(pt(metrics::GRID))
                    .h(pt(metrics::CONTROL_H_SM))
                    .px(pt(metrics::PAD))
                    .rounded(pt(metrics::capsule(metrics::CONTROL_H_SM)))
                    .when(i == selected, |d| d.bg(t.raised).text_color(t.label).shadow_sm())
                    .child(*l)
                    .children(hint.map(|k| key_hint_inline(t, k))),
                None,
                route(i),
                move |_, window, cx| on_select(i, window, cx),
            )
            .debug_selector(move || format!("{id}-{i}"));
            match hint {
                Some(k) => press::tip(seg, format!("{l}  {k}")),
                None => seg,
            }
        }))
}

/// A pop-up button (HIG pop-up-buttons): the value and a chevron on `fill`, at control height.
pub fn popup_button(t: &Theme, value: &str) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(metrics::GRID))
        .h(pt(metrics::CONTROL_H))
        .px(pt(metrics::STACK))
        .rounded(pt(metrics::RADIUS))
        .bg(t.fill)
        .child(ui(t).child(value.to_string()))
        .child(icon(Icon::ChevronDown, ty::SUBHEADLINE, t.secondary))
}

/// An overlay box: `raised`, a hairline border, the overlay shadow, a radius concentric with rows inset by `GRID`.
pub fn popover(t: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .p(pt(metrics::GRID))
        .rounded(pt(metrics::concentric(metrics::RADIUS, metrics::GRID)))
        .bg(t.raised)
        .border_1()
        .border_color(t.border)
        .shadow(t.overlay_shadow())
}

/// A grouped form's group (macOS System Settings): a `card` whose rows are split by inset hairlines.
pub fn form_group(t: &Theme, rows: Vec<AnyElement>) -> Div {
    let n = rows.len();
    let mut g = card(t);
    for (i, r) in rows.into_iter().enumerate() {
        g = g.child(r);
        if i + 1 < n {
            g = g.child(div().px(pt(metrics::PAD)).child(separator(t)));
        }
    }
    g
}

/// A form row: the label leading, its control (or value) trailing.
pub fn form_row(t: &Theme, label: impl IntoElement, control: impl IntoElement) -> Div {
    ui(t)
        .flex()
        .items_center()
        .gap(pt(metrics::STACK))
        .min_h(pt(metrics::CONTROL_H))
        .px(pt(metrics::PAD))
        .py(pt(metrics::GRID))
        .child(div().flex_1().min_w_0().child(label))
        .child(div().flex_none().flex().items_center().gap(pt(metrics::GRID)).child(control))
}

/// A form group's title, above the group.
pub fn form_title(t: &Theme, title: &'static str) -> Div {
    small(t).font_weight(ty::SUBHEADLINE.emphasized).px(pt(metrics::PAD)).pb(pt(metrics::GRID)).child(title)
}

/// A group under its title, as one block, so the column's gap falls above the title and not between the two.
pub fn titled_group(t: &Theme, title: &'static str, group: Div) -> Div {
    div().flex().flex_col().child(form_title(t, title)).child(group)
}

/// The dock: the box a request, a session state or the take-control question sits in, raised above the
/// composer. Its border is the focus ring while it takes the keys; always drawn so focus never moves it.
pub fn dock_frame(t: &Theme, focused: bool) -> Div {
    card(t)
        .debug_selector(|| "dock-frame".into())
        .m(pt(metrics::PAD))
        .p(pt(metrics::PAD))
        .gap(pt(metrics::STACK))
        .min_h_0()
        .overflow_hidden()
        .rounded(pt(metrics::concentric(metrics::RADIUS, metrics::PAD)))
        .border_1()
        .border_color(if focused { t.focus_ring } else { gpui::transparent_black() })
}

/// A key hint formatted for the current platform: macOS glyphs on macOS, readable names (`Ctrl+`, `Enter`, `Esc`)
/// on Linux/other platforms.
pub fn shortcut(t: &Theme, keys: &str) -> Div {
    small(t).flex_none().whitespace_nowrap().child(platform_keys(keys))
}

/// A key hint whose label is already spelt for the platform (`keys::primary_label`): small print, no box.
pub fn key_hint_inline(t: &Theme, label: &str) -> Div {
    small(t).flex_none().whitespace_nowrap().child(label.to_string())
}

/// Formats Emacs-style key names for the current platform (`ux::copy::keys`).
pub fn platform_keys(keys: &str) -> String {
    crate::ux::copy::keys(keys)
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

    #[test]
    fn state_icon_does_not_spin_for_running() {
        let t = Theme::build(0);
        assert!(icon(Icon::Loader, ty::BODY, t.accent).spin);
        assert!(!state_icon(&t, AgentState::Running, ty::BODY).spin);
    }
}
