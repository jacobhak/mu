//! Views are functions from the theme, the data, their session and whether they have focus to an element.
//! They hold no state: the shell owns focus, scrolling is GPUI's per-element state (give a scrollable an `id`).
//!
//! The helpers here are the only way views set type, icons, boxes, rows, buttons and key hints, so every view looks
//! the same. Sizes come from `theme::ty` and `theme::metrics`, colours from `Theme`'s roles; views add no others.
use crate::data::{AgentState, Data, Session, SessionId};
use crate::theme::{MONO, SANS, TextStyle, Theme, metrics, ty};
use gpui::prelude::*;
use gpui::{Div, Hsla, Svg, div, px, svg};

pub mod agents;
pub mod composer;
pub mod diff;
pub mod jobs;
pub mod markdown;
pub mod palette;
pub mod request;
pub mod review;
pub mod session;
pub mod transcript;

pub struct ViewCtx<'a> {
    pub t: &'a Theme,
    pub data: &'a Data,
    /// The session this view shows (a session tile), or follows (a review).
    pub session: SessionId,
    /// The view's tile (or bar) has focus: it takes the keyboard.
    pub focused: bool,
    /// The tile is wide enough for the table form of the agent list.
    pub wide: bool,
    /// A review pinned to its session.
    pub pinned: bool,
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

impl ViewCtx<'_> {
    pub fn s(&self) -> &Session {
        self.data.session(self.session)
    }

    /// The composer takes the keys: its tile has focus and no request waits, since a waiting request takes them.
    pub fn composer_has_keys(&self) -> bool {
        self.focused && self.s().request.is_none()
    }
}

// ---------------------------------------------------------------- type

/// Text in the system UI font, in a HIG text style, in `label`.
pub fn text(t: &Theme, s: TextStyle) -> Div {
    div().font_family(SANS).text_size(px(s.size)).line_height(px(s.line)).font_weight(s.weight).text_color(t.label)
}

/// Interface text: Body in `label`.
pub fn ui(t: &Theme) -> Div {
    text(t, ty::BODY)
}

/// Prose (the model's replies, the user's prompt, documents): Body in `text`.
pub fn prose(t: &Theme) -> Div {
    text(t, ty::BODY).text_color(t.text)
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
        .font_family(MONO)
        .text_size(px(ty::CODE.size))
        .line_height(px(ty::CODE.line))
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
        }
    }
}

/// An icon sized to the text beside it (HIG icons#Best-practices): its box is that style's line height.
pub fn icon(i: Icon, s: TextStyle, color: Hsla) -> Svg {
    svg().path(format!("icons/{}.svg", i.file())).flex_none().size(px(s.line)).text_color(color)
}

/// An agent's state as an icon whose shape, not only its colour, tells the states apart.
pub fn state_icon(t: &Theme, state: AgentState, s: TextStyle) -> Svg {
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
pub fn row_state_icon(t: &Theme, state: AgentState, s: TextStyle, selected: bool, focused: bool) -> Svg {
    let i = state_icon(t, state, s);
    if selected && focused { i.text_color(t.on_selection) } else { i }
}

// ---------------------------------------------------------------- boxes, rows, buttons

/// A box on a surface: the `fill` layer, the control radius, the bezel padding. No border, no shadow.
pub fn card(t: &Theme) -> Div {
    div().flex().flex_col().rounded(px(metrics::RADIUS)).bg(t.fill)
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

/// A key hint as macOS menus draw a shortcut: glyphs in `secondary` (or `color`), no box.
pub fn shortcut(t: &Theme, keys: &str) -> Div {
    small(t).flex_none().whitespace_nowrap().child(mac_keys(keys))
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
