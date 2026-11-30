//! The window: tabs of tiles, the two bars, the status bar, focus, zoom, and the overlays (palettes, the
//! floating panel). Keys are GPUI actions bound in `bind_keys` with the defaults of
//! `docs/design/gui-wireframes.md` section 6.
use crate::data::{self, AgentState, Data, JobState, SessionId, sid};
use crate::theme::{Theme, metrics, palette_names, ty};
use crate::views::agents::ListMode;
use crate::views::composer;
use crate::views::{
    Icon, ViewCtx, agents, files, icon, jobs, palette, plan, review, segmented, session, small, text_field, ui,
};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, Context, FocusHandle, Focusable, KeyBinding, MouseButton, MouseDownEvent, Pixels,
    PromptLevel, Render, Window, WindowControlArea, actions, canvas, div, px,
};
use std::cell::Cell;

thread_local! {
    /// Where a lone tile was last drawn, for the headless shots to crop to.
    pub static LONE_TILE: Cell<Option<Bounds<Pixels>>> = const { Cell::new(None) };
}

actions!(
    sketch,
    [
        AgentPalette,
        FullPalette,
        JumpRequest,
        NewTab,
        CloseTab,
        NextTab,
        PrevTab,
        GoTab1,
        GoTab2,
        GoTab3,
        GoTab4,
        GoTab5,
        GoTab6,
        GoTab7,
        GoTab8,
        GoTab9,
        RenameTab,
        Split,
        SplitRight,
        SplitDown,
        CloseTile,
        FocusNext,
        FocusPrev,
        FocusLeft,
        FocusRight,
        FocusUp,
        FocusDown,
        SwapLeft,
        SwapRight,
        SwapUp,
        SwapDown,
        Narrower,
        Wider,
        Shorter,
        Taller,
        Zoom,
        ToggleLeftBar,
        ToggleRightBar,
        OpenView,
        Pin,
        SaveLayout,
        SwitchLayout,
        CyclePalette,
        Quit,
        CloseOverlay,
        PaletteUp,
        PaletteDown,
        PaletteRun,
        OpenInTile,
        ListMessage,
        ListFind,
        ListTake,
        ListTerminate,
        ListCancel,
        ListCancelAll,
        ListDiff,
        ListApply,
        ListPorts,
        EndListMode,
        EndRename,
        GrowComposer,
        NextScene,
        PrevScene,
    ]
);

/// Key bindings: frequent actions on a platform modifier, the rest after the leader `ctrl-x`.
pub fn bind_keys(cx: &mut App) {
    let w = Some("window");
    let mut keys = vec![
        // Emacs windows: `o` other window, `0` delete, `1` delete others (zoom), `2` below, `3` right.
        KeyBinding::new("ctrl-x o", FocusNext, w),
        KeyBinding::new("ctrl-x shift-o", FocusPrev, w),
        KeyBinding::new("ctrl-x 0", CloseTile, w),
        KeyBinding::new("ctrl-x 1", Zoom, w),
        KeyBinding::new("ctrl-x 2", SplitDown, w),
        KeyBinding::new("ctrl-x 3", SplitRight, w),
        KeyBinding::new("ctrl-x enter", Split, w),
        // `^` enlarge-window, `{` `}` shrink and enlarge horizontally. The shifted spellings cover keyboards where
        // GPUI reports the base key.
        KeyBinding::new("ctrl-x ^", Taller, w),
        KeyBinding::new("ctrl-x shift-6", Taller, w),
        KeyBinding::new("ctrl-x -", Shorter, w),
        KeyBinding::new("ctrl-x {", Narrower, w),
        KeyBinding::new("ctrl-x shift-[", Narrower, w),
        KeyBinding::new("ctrl-x }", Wider, w),
        KeyBinding::new("ctrl-x shift-]", Wider, w),
        // Directions, as arrows: Shift+arrow (Emacs's windmove) is the composer's, so they stay on the leader.
        KeyBinding::new("ctrl-x left", FocusLeft, w),
        KeyBinding::new("ctrl-x down", FocusDown, w),
        KeyBinding::new("ctrl-x up", FocusUp, w),
        KeyBinding::new("ctrl-x right", FocusRight, w),
        KeyBinding::new("ctrl-x shift-left", SwapLeft, w),
        KeyBinding::new("ctrl-x shift-down", SwapDown, w),
        KeyBinding::new("ctrl-x shift-up", SwapUp, w),
        KeyBinding::new("ctrl-x shift-right", SwapRight, w),
        // `b` switch buffer is the agent palette; `M-x` is the full one; `C-g` cancels, as everywhere in Emacs.
        KeyBinding::new("ctrl-x b", AgentPalette, None),
        KeyBinding::new("alt-x", FullPalette, None),
        KeyBinding::new("ctrl-x ctrl-c", Quit, None),
        KeyBinding::new("ctrl-g", CloseOverlay, Some("palette")),
        // Tabs are the tab-bar prefix `C-x t`: `2` new, `0` close, `o` other, `r` rename.
        KeyBinding::new("ctrl-x t 2", NewTab, w),
        KeyBinding::new("ctrl-x t 0", CloseTab, w),
        KeyBinding::new("ctrl-x t o", NextTab, w),
        KeyBinding::new("ctrl-x t shift-o", PrevTab, w),
        KeyBinding::new("ctrl-x t r", RenameTab, w),
        KeyBinding::new("ctrl-x t 1", GoTab1, w),
        KeyBinding::new("ctrl-x t 3", GoTab3, w),
        KeyBinding::new("ctrl-x t 4", GoTab4, w),
        KeyBinding::new("ctrl-x t 5", GoTab5, w),
        KeyBinding::new("ctrl-x t 6", GoTab6, w),
        KeyBinding::new("ctrl-x t 7", GoTab7, w),
        KeyBinding::new("ctrl-x t 8", GoTab8, w),
        KeyBinding::new("ctrl-x t 9", GoTab9, w),
        // Window configurations live in registers: `C-x r w` saves one, `C-x r j` jumps to one.
        KeyBinding::new("ctrl-x r w", SaveLayout, w),
        KeyBinding::new("ctrl-x r j", SwitchLayout, w),
        KeyBinding::new("ctrl-x a", JumpRequest, None),
        KeyBinding::new("ctrl-x [", ToggleLeftBar, w),
        KeyBinding::new("ctrl-x ]", ToggleRightBar, w),
        KeyBinding::new("ctrl-x v", OpenView, w),
        // The agent list's and the jobs view's keys, in the contexts `Shell::key_context` adds for what has the keys.
        KeyBinding::new("n", ListMessage, Some("agents")),
        KeyBinding::new("/", ListFind, Some("agents")),
        KeyBinding::new("t", ListTake, Some("agents")),
        KeyBinding::new("shift-s", ListTerminate, Some("agents")),
        KeyBinding::new("x", ListCancel, Some("jobs")),
        KeyBinding::new("shift-x", ListCancelAll, Some("jobs")),
        KeyBinding::new("d", ListDiff, Some("jobs")),
        KeyBinding::new("a", ListApply, Some("jobs")),
        KeyBinding::new("o", ListPorts, Some("jobs")),
        KeyBinding::new("escape", EndListMode, Some("listmode")),
        KeyBinding::new("enter", EndListMode, Some("listmode")),
        KeyBinding::new("escape", EndRename, Some("renaming")),
        KeyBinding::new("enter", EndRename, Some("renaming")),
        // Not in a palette, which has Ctrl+G as its cancel.
        KeyBinding::new("ctrl-g", GrowComposer, Some("window && !palette")),
        KeyBinding::new("ctrl-x p", Pin, w),
        // Sketch only: cycle the palette, step through the scenes.
        KeyBinding::new("ctrl-x c", CyclePalette, None),
        KeyBinding::new("ctrl-x .", NextScene, None),
        KeyBinding::new("ctrl-x ,", PrevScene, None),
        KeyBinding::new("escape", CloseOverlay, Some("palette")),
        KeyBinding::new("up", PaletteUp, Some("palette")),
        KeyBinding::new("down", PaletteDown, Some("palette")),
        KeyBinding::new("ctrl-p", PaletteUp, Some("palette")),
        KeyBinding::new("ctrl-n", PaletteDown, Some("palette")),
        KeyBinding::new("enter", PaletteRun, Some("palette")),
        KeyBinding::new("o", OpenInTile, Some("floating")),
    ];
    #[cfg(target_os = "macos")]
    keys.extend([
        KeyBinding::new("cmd-p", AgentPalette, None),
        KeyBinding::new("cmd-k", FullPalette, None),
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-t", NewTab, w),
        KeyBinding::new("cmd-1", GoTab1, w),
        KeyBinding::new("cmd-2", GoTab2, w),
        KeyBinding::new("cmd-3", GoTab3, w),
        KeyBinding::new("cmd-4", GoTab4, w),
        KeyBinding::new("cmd-5", GoTab5, w),
        KeyBinding::new("cmd-6", GoTab6, w),
        KeyBinding::new("cmd-7", GoTab7, w),
        KeyBinding::new("cmd-8", GoTab8, w),
        KeyBinding::new("cmd-9", GoTab9, w),
        KeyBinding::new("cmd-shift-]", NextTab, w),
        KeyBinding::new("cmd-shift-[", PrevTab, w),
        KeyBinding::new("cmd-alt-left", FocusLeft, w),
        KeyBinding::new("cmd-alt-down", FocusDown, w),
        KeyBinding::new("cmd-alt-up", FocusUp, w),
        KeyBinding::new("cmd-alt-right", FocusRight, w),
        KeyBinding::new("cmd-w", CloseTile, w),
        KeyBinding::new("cmd-b", ToggleLeftBar, w),
    ]);
    // Ctrl+Shift+K is both "full palette" and "focus up" in the wireframes' Linux column. The sketch gives it to
    // the palette; focus up stays on the leader (ctrl-x k). See FINDINGS.md.
    #[cfg(not(target_os = "macos"))]
    keys.extend([
        KeyBinding::new("ctrl-shift-p", AgentPalette, None),
        KeyBinding::new("ctrl-shift-k", FullPalette, None),
        KeyBinding::new("ctrl-shift-t", NewTab, w),
        KeyBinding::new("ctrl-shift-1", GoTab1, w),
        KeyBinding::new("ctrl-shift-2", GoTab2, w),
        KeyBinding::new("ctrl-shift-3", GoTab3, w),
        KeyBinding::new("ctrl-shift-4", GoTab4, w),
        KeyBinding::new("ctrl-shift-5", GoTab5, w),
        KeyBinding::new("ctrl-shift-6", GoTab6, w),
        KeyBinding::new("ctrl-shift-7", GoTab7, w),
        KeyBinding::new("ctrl-shift-8", GoTab8, w),
        KeyBinding::new("ctrl-shift-9", GoTab9, w),
        KeyBinding::new("ctrl-pagedown", NextTab, w),
        KeyBinding::new("ctrl-pageup", PrevTab, w),
        KeyBinding::new("ctrl-shift-h", FocusLeft, w),
        KeyBinding::new("ctrl-shift-j", FocusDown, w),
        KeyBinding::new("ctrl-shift-l", FocusRight, w),
        KeyBinding::new("ctrl-shift-w", CloseTile, w),
        KeyBinding::new("ctrl-shift-b", ToggleLeftBar, w),
    ]);
    cx.bind_keys(keys);
}

/// A tile or a bar: a pane of the split view. Panes meet at 1 pt dividers (HIG split-views#macOS), so they have no
/// corners, borders or shadows of their own.
fn panel() -> gpui::Div {
    div().relative().overflow_hidden()
}

/// The divider between panes.
fn divider(t: &Theme, axis: Axis) -> gpui::Div {
    let d = div().flex_none().bg(t.separator);
    match axis {
        Axis::Row => d.w(px(metrics::DIVIDER)).h_full(),
        Axis::Col => d.h(px(metrics::DIVIDER)).w_full(),
    }
}

/// How a divider looks under the pointer, for the owner to choose (a sketch scene sets it per tab).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum DividerLook {
    #[default]
    Rest,
    /// The hairline stays as it is; only the pointer becomes the resize pointer (NSSplitView's thin style).
    Pointer,
    /// The hairline widens to the focus ring's colour while the pointer is on it or drags it.
    Highlight,
}

/// A split's divider in `look`, with the mock resize pointer over its middle when the pointer is on it.
fn divider_as(t: &Theme, axis: Axis, look: DividerLook) -> gpui::Div {
    match look {
        DividerLook::Highlight => {
            let d = div().flex_none().bg(t.focus_ring);
            match axis {
                Axis::Row => d.w(px(metrics::DIVIDER * 3.0)).h_full(),
                Axis::Col => d.h(px(metrics::DIVIDER * 3.0)).w_full(),
            }
        }
        _ => divider(t, axis),
    }
}

/// The mock resize pointer over a vertical divider at `ratio` of the split's width, drawn over both panes.
fn resize_pointer(t: &Theme, ratio: f32) -> gpui::Div {
    div()
        .absolute()
        .top(px(320.0))
        .left(gpui::relative(ratio))
        .ml(px(-ty::TITLE2.line / 2.0))
        .child(crate::views::icon(crate::views::Icon::MoveHorizontal, ty::TITLE2, t.label))
}

// ---------------------------------------------------------------- tiling

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Dir {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Axis {
    /// Side by side.
    Row,
    /// Stacked.
    Col,
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct R {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

const EPS: f32 = 0.001;

const HOST_OS: gpui::OperatingSystem =
    if cfg!(target_os = "macos") { gpui::OperatingSystem::Mac } else { gpui::OperatingSystem::Linux };

#[derive(Clone, Debug)]
pub(crate) enum Node {
    Leaf(usize),
    Split { axis: Axis, ratio: f32, a: Box<Node>, b: Box<Node> },
}

impl Node {
    fn contains(&self, id: usize) -> bool {
        match self {
            Node::Leaf(i) => *i == id,
            Node::Split { a, b, .. } => a.contains(id) || b.contains(id),
        }
    }

    fn depth_of(&self, id: usize, d: usize) -> Option<usize> {
        match self {
            Node::Leaf(i) => (*i == id).then_some(d),
            Node::Split { a, b, .. } => a.depth_of(id, d + 1).or_else(|| b.depth_of(id, d + 1)),
        }
    }

    fn first_leaf(&self) -> usize {
        match self {
            Node::Leaf(i) => *i,
            Node::Split { a, .. } => a.first_leaf(),
        }
    }

    fn split_leaf(&mut self, id: usize, axis: Axis, new: usize) -> bool {
        if matches!(self, Node::Leaf(i) if *i == id) {
            *self = Node::Split { axis, ratio: 0.5, a: Box::new(Node::Leaf(id)), b: Box::new(Node::Leaf(new)) };
            return true;
        }
        match self {
            Node::Leaf(_) => false,
            Node::Split { a, b, .. } => a.split_leaf(id, axis, new) || b.split_leaf(id, axis, new),
        }
    }

    /// The tree without `id`; `None` when `id` was all of it.
    fn remove(self, id: usize) -> Option<Node> {
        match self {
            Node::Leaf(i) => (i != id).then_some(Node::Leaf(i)),
            Node::Split { axis, ratio, a, b } => match ((*a).remove(id), (*b).remove(id)) {
                (Some(a), Some(b)) => Some(Node::Split { axis, ratio, a: Box::new(a), b: Box::new(b) }),
                (Some(x), None) | (None, Some(x)) => Some(x),
                (None, None) => None,
            },
        }
    }

    fn rects(&self, r: R, out: &mut Vec<(usize, R)>) {
        match self {
            Node::Leaf(i) => out.push((*i, r)),
            Node::Split { axis, ratio, a, b } => match axis {
                Axis::Row => {
                    a.rects(R { w: r.w * ratio, ..r }, out);
                    b.rects(R { x: r.x + r.w * ratio, w: r.w * (1.0 - ratio), ..r }, out);
                }
                Axis::Col => {
                    a.rects(R { h: r.h * ratio, ..r }, out);
                    b.rects(R { y: r.y + r.h * ratio, h: r.h * (1.0 - ratio), ..r }, out);
                }
            },
        }
    }

    /// Moves the edge nearest above `id` along `axis`; `delta` > 0 grows `id`'s side.
    fn resize(&mut self, id: usize, axis: Axis, delta: f32) -> bool {
        let Node::Split { axis: ax, ratio, a, b } = self else { return false };
        let in_a = a.contains(id);
        if !in_a && !b.contains(id) {
            return false;
        }
        let child = if in_a { a } else { b };
        if child.resize(id, axis, delta) {
            return true;
        }
        if *ax == axis {
            *ratio = (*ratio + if in_a { delta } else { -delta }).clamp(0.15, 0.85);
            return true;
        }
        false
    }
}

fn overlap(a0: f32, a1: f32, b0: f32, b1: f32) -> f32 {
    (a1.min(b1) - a0.max(b0)).max(0.0)
}

/// The tile next to `from` in `dir`: the nearest edge, then the longest shared side.
fn neighbor(rects: &[(usize, R)], from: usize, dir: Dir) -> Option<usize> {
    let cur = rects.iter().find(|(i, _)| *i == from)?.1;
    rects
        .iter()
        .filter(|(i, _)| *i != from)
        .filter_map(|(i, r)| {
            let (gap, shared) = match dir {
                Dir::Left => (cur.x - (r.x + r.w), overlap(cur.y, cur.y + cur.h, r.y, r.y + r.h)),
                Dir::Right => (r.x - (cur.x + cur.w), overlap(cur.y, cur.y + cur.h, r.y, r.y + r.h)),
                Dir::Up => (cur.y - (r.y + r.h), overlap(cur.x, cur.x + cur.w, r.x, r.x + r.w)),
                Dir::Down => (r.y - (cur.y + cur.h), overlap(cur.x, cur.x + cur.w, r.x, r.x + r.w)),
            };
            (gap > -EPS && shared > EPS).then_some((*i, gap, shared))
        })
        .min_by(|a, b| (a.1, -a.2).partial_cmp(&(b.1, -b.2)).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(i, _, _)| i)
}

// ---------------------------------------------------------------- tabs

#[derive(Clone, Copy, PartialEq, Debug)]
#[allow(unpredictable_function_pointer_comparisons)]
pub(crate) enum View {
    Session(SessionId),
    Agents,
    Jobs,
    /// Follows the last focused session, or is pinned to `follow`.
    Review {
        follow: SessionId,
        pinned: bool,
    },
    /// The plan document of the session it follows, or is pinned to.
    Plan {
        follow: SessionId,
        pinned: bool,
    },
    /// The files a session touched or mentioned, and the working directory's outline.
    Files {
        follow: SessionId,
        pinned: bool,
    },
    /// A view a scene module draws: any function of the view context, for `session`.
    Custom {
        render: fn(&ViewCtx) -> AnyElement,
        session: SessionId,
    },
}

impl View {
    pub(crate) fn custom(render: fn(&ViewCtx) -> AnyElement, session: SessionId) -> Self {
        View::Custom { render, session }
    }
}

/// How a bar shows several views (set per bar, the owner's decision).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum BarMode {
    Stacked,
    Tabbed,
}

/// What a bar holds: one or more views, stacked or tabbed; `selected` is the tabbed bar's visible view.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Bar {
    pub views: Vec<View>,
    pub mode: BarMode,
    pub selected: usize,
}

impl Bar {
    pub(crate) fn one(v: View) -> Self {
        Self { views: vec![v], mode: BarMode::Stacked, selected: 0 }
    }
}

/// A scenario: the tabs it puts in the window, and an overlay drawn over them until Esc.
pub(crate) struct Scene {
    pub name: &'static str,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub menu_button: bool,
    /// The status bar of an app with no agents (the first window).
    pub empty_status: bool,
}

impl Scene {
    pub(crate) fn new(name: &'static str, tabs: Vec<Tab>) -> Self {
        Self { name, tabs, active: 0, menu_button: false, empty_status: false }
    }

    pub(crate) fn with_empty_status(mut self) -> Self {
        self.empty_status = true;
        self
    }

    /// With the tab bar's menu button, as on Linux (the menus are the platform's on macOS).
    pub(crate) fn with_menu_button(mut self) -> Self {
        self.menu_button = true;
        self
    }
}

/// A tab's overlay: what draws over the window, for which session, and where.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SceneOverlay {
    pub render: fn(&ViewCtx) -> AnyElement,
    pub session: SessionId,
    pub place: Place,
}

/// Where an overlay sits.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Place {
    /// Under the title bar, over the scrim: palettes.
    Top,
    /// Centred over the scrim: floating panels.
    Centre,
    /// Centred, no scrim (the theme picker, so its preview is true).
    CentreClear,
    /// The whole window, no scrim: the overlay positions itself (menus, banners, sheets).
    Free,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Side {
    Left,
    Right,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Focus {
    Tile(usize),
    Bar(Side),
}

pub(crate) struct Tab {
    pub title: &'static str,
    /// The tab's name is being edited in place (`C-x t r`).
    pub renaming: bool,
    /// The focused view's list state, set by its keys (the agent list's message field or find, the jobs view's diff).
    pub list_mode: ListMode,
    /// The focused session's composer fills its tile (Ctrl+G).
    pub grown: bool,
    /// Views by tile id; a closed tile's entry stays so ids stay stable.
    pub tiles: Vec<View>,
    pub root: Node,
    pub focus: Focus,
    pub zoom: Option<usize>,
    pub left: Option<Bar>,
    pub right: Option<Bar>,
    pub left_on: bool,
    pub right_on: bool,
    /// The session the review view follows: the one most recently focused.
    pub last_session: SessionId,
    /// What draws over this tab until Esc: a flow's step, a picker, a menu (a flow's steps are a scene's tabs).
    pub overlay: Option<SceneOverlay>,
    /// How its split dividers look under the pointer.
    pub divider: DividerLook,
}

impl Tab {
    pub(crate) fn new(title: &'static str, tiles: Vec<View>, root: Node) -> Self {
        let first = root.first_leaf();
        let last_session =
            tiles.iter().find_map(|v| if let View::Session(s) = v { Some(*s) } else { None }).unwrap_or(sid::DESIGN);
        Self {
            title,
            tiles,
            root,
            focus: Focus::Tile(first),
            zoom: None,
            left: None,
            right: None,
            left_on: false,
            right_on: false,
            last_session,
            renaming: false,
            list_mode: ListMode::Plain,
            grown: false,
            overlay: None,
            divider: DividerLook::Rest,
        }
    }

    /// With its dividers drawn as the pointer on them would show them.
    pub(crate) fn with_divider(mut self, look: DividerLook) -> Self {
        self.divider = look;
        self
    }

    pub(crate) fn with_overlay(mut self, render: fn(&ViewCtx) -> AnyElement, session: SessionId, place: Place) -> Self {
        self.overlay = Some(SceneOverlay { render, session, place });
        self
    }

    /// One tile and no bar: the headless shots crop it to that tile.
    #[cfg_attr(not(feature = "shots"), allow(dead_code))]
    pub(crate) fn lone(&self) -> bool {
        matches!(self.root, Node::Leaf(_)) && !(self.left_on || self.right_on || self.renaming)
    }

    pub(crate) fn single(title: &'static str, v: View) -> Self {
        Self::new(title, vec![v], Node::Leaf(0))
    }

    pub(crate) fn pair(title: &'static str, a: View, b: View) -> Self {
        let root = Node::Split { axis: Axis::Row, ratio: 0.5, a: Box::new(Node::Leaf(0)), b: Box::new(Node::Leaf(1)) };
        Self::new(title, vec![a, b], root)
    }

    /// With `v` in the left bar, shown.
    pub(crate) fn with_left(mut self, v: View) -> Self {
        self.left = Some(Bar::one(v));
        self.left_on = true;
        self
    }

    /// With the focus on `f` (a tile id or a bar).
    pub(crate) fn focused(mut self, f: Focus) -> Self {
        self.set_focus(f);
        self
    }

    /// With `bar` on `side`, shown.
    pub(crate) fn with_bar(mut self, side: Side, bar: Bar) -> Self {
        match side {
            Side::Left => {
                self.left = Some(bar);
                self.left_on = true;
            }
            Side::Right => {
                self.right = Some(bar);
                self.right_on = true;
            }
        }
        self
    }

    /// With the name being edited in place.
    pub(crate) fn renaming(mut self) -> Self {
        self.renaming = true;
        self
    }

    /// With the focused view in `mode`.
    pub(crate) fn with_list_mode(mut self, mode: ListMode) -> Self {
        self.list_mode = mode;
        self
    }

    /// The view a tile shows: a focused session with its composer grown shows the grown composer instead.
    fn shown_view(&self, id: usize, focused: bool) -> View {
        match self.tiles[id] {
            View::Session(s) if focused && self.grown => View::custom(composer::grown, s),
            v => v,
        }
    }

    /// The view that takes the keys: the focused tile's, or the focused bar's selected one.
    pub(crate) fn focused_view(&self) -> Option<View> {
        match self.focus {
            Focus::Tile(i) => self.tiles.get(i).copied(),
            Focus::Bar(side) => {
                let bar = match side {
                    Side::Left => self.left.as_ref(),
                    Side::Right => self.right.as_ref(),
                }?;
                bar.views.get(bar.selected).copied()
            }
        }
    }

    fn rects(&self) -> Vec<(usize, R)> {
        let mut out = vec![];
        match self.zoom {
            Some(z) => out.push((z, R { x: 0.0, y: 0.0, w: 1.0, h: 1.0 })),
            None => self.root.rects(R { x: 0.0, y: 0.0, w: 1.0, h: 1.0 }, &mut out),
        }
        out
    }

    fn focused_tile(&self) -> Option<usize> {
        if let Focus::Tile(i) = self.focus { Some(i) } else { None }
    }

    pub(crate) fn set_focus(&mut self, f: Focus) {
        if self.focus != f {
            self.list_mode = ListMode::Plain;
            self.grown = false;
        }
        self.focus = f;
        if let Focus::Tile(i) = f
            && let View::Session(s) = self.tiles[i]
        {
            self.last_session = s;
        }
    }

    fn focus_dir(&mut self, dir: Dir) {
        let rects = self.rects();
        match self.focus {
            Focus::Tile(i) => match neighbor(&rects, i, dir) {
                Some(n) => self.set_focus(Focus::Tile(n)),
                None if dir == Dir::Left && self.left_on && self.left.is_some() => {
                    self.set_focus(Focus::Bar(Side::Left))
                }
                None if dir == Dir::Right && self.right_on && self.right.is_some() => {
                    self.set_focus(Focus::Bar(Side::Right))
                }
                None => {}
            },
            Focus::Bar(Side::Left) if dir == Dir::Right => {
                let first = rects.iter().min_by(|a, b| (a.1.x, a.1.y).partial_cmp(&(b.1.x, b.1.y)).unwrap());
                if let Some((i, _)) = first {
                    self.set_focus(Focus::Tile(*i));
                }
            }
            Focus::Bar(Side::Right) if dir == Dir::Left => {
                let last =
                    rects.iter().max_by(|a, b| (a.1.x + a.1.w, -a.1.y).partial_cmp(&(b.1.x + b.1.w, -b.1.y)).unwrap());
                if let Some((i, _)) = last {
                    self.set_focus(Focus::Tile(*i));
                }
            }
            Focus::Bar(_) => {}
        }
    }

    /// Emacs's `other-window`: the next tile in tree order, wrapping; from a bar, the first (or last) tile.
    fn focus_cycle(&mut self, forward: bool) {
        let order: Vec<usize> = self.rects().into_iter().map(|(i, _)| i).collect();
        if order.is_empty() {
            return;
        }
        let at = self.focused_tile().and_then(|f| order.iter().position(|i| *i == f));
        let next = match (at, forward) {
            (Some(p), true) => order[(p + 1) % order.len()],
            (Some(p), false) => order[(p + order.len() - 1) % order.len()],
            (None, true) => order[0],
            (None, false) => order[order.len() - 1],
        };
        self.set_focus(Focus::Tile(next));
    }

    fn view_not_shown(&self) -> View {
        let cands = [
            View::Session(sid::REST),
            View::Session(sid::DEPLOY),
            View::Session(sid::STREAM),
            View::Agents,
            View::Jobs,
        ];
        cands.into_iter().find(|v| !self.tiles.contains(v)).unwrap_or(View::Agents)
    }

    fn split(&mut self, axis: Option<Axis>) -> Option<&'static str> {
        let id = self.focused_tile()?;
        self.zoom = None;
        let depth = self.root.depth_of(id, 0).unwrap_or(0);
        // The spiral: the first split goes right, the next down, and so on.
        let axis = axis.unwrap_or(if depth % 2 == 0 { Axis::Row } else { Axis::Col });
        let new = self.tiles.len();
        self.tiles.push(self.view_not_shown());
        self.root.split_leaf(id, axis, new);
        self.set_focus(Focus::Tile(new));
        None
    }

    fn close_tile(&mut self) -> Option<&'static str> {
        let id = self.focused_tile()?;
        self.zoom = None;
        match self.root.clone().remove(id) {
            Some(root) => {
                self.root = root;
                let next = self.root.first_leaf();
                self.set_focus(Focus::Tile(next));
                None
            }
            None => Some("the last tile stays; close the tab instead"),
        }
    }

    fn swap(&mut self, dir: Dir) {
        let Some(id) = self.focused_tile() else { return };
        if let Some(n) = neighbor(&self.rects(), id, dir) {
            self.tiles.swap(id, n);
            self.set_focus(Focus::Tile(n));
        }
    }

    fn resize(&mut self, axis: Axis, delta: f32) {
        if let Some(id) = self.focused_tile() {
            self.root.resize(id, axis, delta);
        }
    }

    fn pin(&mut self) -> Option<&'static str> {
        let id = self.focused_tile()?;
        let last = self.last_session;
        match &mut self.tiles[id] {
            View::Review { follow, pinned } | View::Plan { follow, pinned } | View::Files { follow, pinned } => {
                *pinned = !*pinned;
                *follow = last;
                None
            }
            _ => Some("only a review, plan or files view can be pinned"),
        }
    }

    /// The sessions the tab shows, a pinned document's session included (its request waits in that tile).
    fn sessions(&self) -> Vec<SessionId> {
        let mut out = vec![];
        let mut seen = vec![];
        self.root.rects(R { x: 0.0, y: 0.0, w: 1.0, h: 1.0 }, &mut seen);
        for (i, _) in seen {
            let s = match self.tiles[i] {
                View::Session(s) => s,
                View::Review { follow, pinned: true } | View::Plan { follow, pinned: true } => follow,
                _ => continue,
            };
            if !out.contains(&s) {
                out.push(s);
            }
        }
        out
    }
}

/// `MU_SKETCH_LIST`: one line per scene and tab, `index<TAB>scene<TAB>tab index<TAB>tab title`, for shoot.sh.
pub fn print_scenes() {
    for (i, s) in build_scenes().iter().enumerate() {
        for (j, t) in s.tabs.iter().enumerate() {
            println!("{i}\t{}\t{j}\t{}", s.name, t.title);
        }
    }
}

/// A tab as the headless shots see it.
#[cfg_attr(not(feature = "shots"), allow(dead_code))]
pub struct TabSpec {
    pub title: &'static str,
    pub overlay: Option<SceneOverlay>,
    pub lone: bool,
}

/// Every scene's name and tabs, in scene order (for the headless shots).
#[cfg_attr(not(feature = "shots"), allow(dead_code))]
pub fn scene_specs() -> Vec<(String, Vec<TabSpec>)> {
    build_scenes()
        .into_iter()
        .map(|s| {
            let tabs = s.tabs.iter().map(|t| TabSpec { title: t.title, overlay: t.overlay, lone: t.lone() }).collect();
            (s.name.to_string(), tabs)
        })
        .collect()
}

/// Every scene: the core tabs first, then each scene module's.
fn build_scenes() -> Vec<Scene> {
    use View::*;
    let cockpit = {
        let root = Node::Split {
            axis: Axis::Row,
            ratio: 0.5,
            a: Box::new(Node::Leaf(0)),
            b: Box::new(Node::Split {
                axis: Axis::Col,
                ratio: 0.5,
                a: Box::new(Node::Leaf(1)),
                b: Box::new(Node::Leaf(2)),
            }),
        };
        let mut t = Tab::new(
            "Cockpit",
            vec![Session(sid::DESIGN), Session(sid::FLAKY), Review { follow: sid::DESIGN, pinned: true }],
            root,
        );
        t.left = Some(Bar::one(Agents));
        t.left_on = true;
        t
    };
    let core = vec![
        cockpit,
        Tab::pair("Tiles only", Session(sid::DESIGN), Session(sid::DEPLOY)),
        Tab::single("Turn at rest", Session(sid::REST)),
        Tab::single("Turn streaming", Session(sid::STREAM)),
        Tab::pair("Approval", Session(sid::APPROVAL), Session(sid::APPROVAL_SCOPE)),
        Tab::pair("Questions", Session(sid::QUESTIONS), Session(sid::QUESTIONS_REVIEW)),
        Tab::single("Plan review", Session(sid::PLAN)),
        Tab::single("Composer", Session(sid::COMPOSER)),
        Tab::single("Agents wide", Agents),
        Tab::single("Jobs", Jobs),
    ];
    let mut scenes = vec![Scene::new("Core", core)];
    scenes.extend(crate::scenes::scenes());
    scenes
}

// ---------------------------------------------------------------- shell

#[derive(Clone, Copy, PartialEq, Debug)]
enum Overlay {
    None,
    Agent(usize),
    Full(usize),
    Floating(SessionId),
    /// A palette narrowed to one list, with its highlighted row.
    Picker {
        kind: Pick,
        at: usize,
    },
    /// The menu bar's menus from the tab bar's button: the open menu, and the highlighted submenu item once one is open.
    Menu {
        top: usize,
        sub: Option<usize>,
    },
}

/// The palettes narrowed to one list (`C-x v`, `C-x r w`, `C-x r j`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pick {
    Views,
    SaveLayout,
    SwitchLayout,
}

/// The views the view picker offers, in its order, for a tile that follows `last`.
fn picked_view(i: usize, last: SessionId) -> View {
    match i {
        0 => View::Session(last),
        1 => View::Agents,
        2 => View::Jobs,
        3 => View::Review { follow: last, pinned: false },
        4 => View::Plan { follow: last, pinned: false },
        _ => View::Files { follow: last, pinned: false },
    }
}

pub struct Shell {
    data: Data,
    theme: Theme,
    palette_ix: usize,
    /// The scenes; the current one's tabs are moved out into `tabs` while it shows.
    scenes: Vec<Scene>,
    scene: usize,
    /// The scene's overlay was closed with Esc.
    scene_overlay_closed: bool,
    tabs: Vec<Tab>,
    active: usize,
    overlay: Overlay,
    focus: FocusHandle,
    note: Option<String>,
    jump: usize,
}

impl Focusable for Shell {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Shell {
    /// Opens on the scene, tab and palette that `MU_SKETCH_SCENE`, `MU_SKETCH_TAB` and `MU_SKETCH_PALETTE` name.
    pub fn new(cx: &mut Context<Self>) -> Self {
        let env = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<usize>().ok());
        let scene = std::env::var("MU_SKETCH_SCENE").ok();
        Self::open(cx, scene.as_deref(), env("MU_SKETCH_TAB"), env("MU_SKETCH_PALETTE").unwrap_or(0))
    }

    /// Opens on `scene` (a name or an index; the first when `None`), its `tab` (its own when `None`) and `palette_ix`.
    pub fn open(cx: &mut Context<Self>, scene: Option<&str>, tab: Option<usize>, palette_ix: usize) -> Self {
        let mut scenes = build_scenes();
        let scene = scene
            .and_then(|v| {
                v.parse::<usize>().ok().or_else(|| scenes.iter().position(|s| s.name.eq_ignore_ascii_case(v)))
            })
            .unwrap_or(0)
            .min(scenes.len() - 1);
        let tabs = std::mem::take(&mut scenes[scene].tabs);
        let active = tab.unwrap_or(scenes[scene].active).min(tabs.len() - 1);
        Self {
            data: data::build(),
            theme: Theme::build(palette_ix),
            palette_ix,
            scenes,
            scene,
            scene_overlay_closed: false,
            tabs,
            active,
            overlay: Overlay::None,
            focus: cx.focus_handle(),
            note: None,
            jump: 0,
        }
    }

    fn go_scene(&mut self, forward: bool) {
        let n = self.scenes.len();
        let cur = &mut self.scenes[self.scene];
        cur.tabs = std::mem::take(&mut self.tabs);
        cur.active = self.active;
        self.scene = if forward { (self.scene + 1) % n } else { (self.scene + n - 1) % n };
        self.tabs = std::mem::take(&mut self.scenes[self.scene].tabs);
        self.active = self.scenes[self.scene].active.min(self.tabs.len().saturating_sub(1));
        self.scene_overlay_closed = false;
        self.overlay = Overlay::None;
        self.note = Some(format!("scene {}: {}", self.scene, self.scenes[self.scene].name));
    }

    fn tab(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    fn go_tab(&mut self, n: usize) {
        if n < self.tabs.len() {
            self.active = n;
            self.scene_overlay_closed = false;
        }
    }

    /// The tab's overlay, unless a palette or panel of the shell's own is open or Esc closed it.
    fn scene_overlay(&self) -> Option<SceneOverlay> {
        if self.overlay != Overlay::None || self.scene_overlay_closed {
            return None;
        }
        self.tabs.get(self.active).and_then(|t| t.overlay)
    }

    /// The key contexts the window adds to its root: the palette or floating panel that has the keys, or, with the
    /// window itself in front, what takes the keys (the agent list, the jobs view, a renaming tab, a list's mode).
    fn key_context(&self) -> String {
        let base = match self.overlay {
            Overlay::None if self.scene_overlay().is_some() => "window palette",
            Overlay::None => "window",
            Overlay::Agent(_) | Overlay::Full(_) | Overlay::Picker { .. } | Overlay::Menu { .. } => "palette",
            Overlay::Floating(_) => "palette floating",
        };
        let mut ctx = base.to_string();
        if base == "window" {
            let tab = &self.tabs[self.active];
            match tab.focused_view() {
                Some(View::Agents) => ctx.push_str(" agents"),
                Some(View::Jobs) => ctx.push_str(" jobs"),
                _ => {}
            }
            if tab.renaming {
                ctx.push_str(" renaming");
            }
            if tab.list_mode != ListMode::Plain {
                ctx.push_str(" listmode");
            }
        }
        ctx
    }

    fn palette_len(&self) -> usize {
        match self.overlay {
            Overlay::Agent(_) => self.data.palette.agents.len(),
            Overlay::Full(_) => palette::full_matches(&self.data).len(),
            Overlay::Picker { kind: Pick::Views, .. } => 6,
            Overlay::Picker { .. } => self.data.palette.layouts.len(),
            Overlay::Menu { sub: None, .. } => crate::menus::MENUS.len(),
            Overlay::Menu { top, sub: Some(_) } => crate::menus::MENUS[top].items.len(),
            _ => 0,
        }
    }

    fn move_selection(&mut self, down: bool) {
        let n = self.palette_len().max(1);
        let step = |s: usize| if down { (s + 1) % n } else { (s + n - 1) % n };
        self.overlay = match self.overlay {
            Overlay::Agent(s) => Overlay::Agent(step(s)),
            Overlay::Full(s) => Overlay::Full(step(s)),
            Overlay::Picker { kind, at } => Overlay::Picker { kind, at: step(at) },
            Overlay::Menu { top, sub: None } => Overlay::Menu { top: step(top), sub: None },
            Overlay::Menu { top, sub: Some(s) } => Overlay::Menu { top, sub: Some(step(s)) },
            o => o,
        };
    }

    fn run_palette(&mut self) {
        match self.overlay {
            Overlay::Agent(s) => {
                let label = self.data.palette.agents.get(s).map(|e| e.label);
                self.overlay = Overlay::None;
                if let Some(label) = label {
                    self.run_label(label, true);
                }
            }
            Overlay::Full(s) => {
                let label = palette::full_matches(&self.data).get(s).map(|e| e.label);
                self.overlay = Overlay::None;
                if let Some(label) = label {
                    self.run_label(label, false);
                }
            }
            Overlay::Picker { kind, at } => {
                self.overlay = Overlay::None;
                self.run_picker(kind, at);
            }
            Overlay::Menu { top, sub: None } => self.overlay = Overlay::Menu { top, sub: Some(0) },
            Overlay::Menu { top, sub: Some(s) } => {
                self.overlay = Overlay::None;
                let label = crate::menus::MENUS[top].items.get(s).map_or("", |i| i.label);
                self.note = Some(format!("would run: {label}"));
            }
            _ => {}
        }
    }

    fn run_label(&mut self, label: &'static str, is_agent: bool) {
        let title = label.strip_prefix("Agent: ").unwrap_or(label);
        let session = self.data.sessions.iter().find(|s| s.title == title).map(|s| s.id);
        match session {
            Some(id) if is_agent || label.starts_with("Agent: ") => {
                let tab = self.tab();
                if let Some(t) = tab.focused_tile() {
                    tab.tiles[t] = View::Session(id);
                    tab.last_session = id;
                }
            }
            _ => self.note = Some(format!("would run: {label}")),
        }
    }

    fn run_picker(&mut self, kind: Pick, at: usize) {
        match kind {
            Pick::Views => {
                let v = picked_view(at, self.tab().last_session);
                let tab = self.tab();
                if let Some(t) = tab.focused_tile() {
                    tab.tiles[t] = v;
                }
            }
            Pick::SaveLayout => self.note = Some("would save the layout under the name typed".into()),
            Pick::SwitchLayout => {
                let name = self.data.palette.layouts.get(at).map_or("", |l| l.0);
                self.note = Some(format!("would switch to layout {name}"));
            }
        }
    }

    /// `n` and `/` on the agent list: the focused list takes the mode.
    fn set_list_mode(&mut self, mode: ListMode) {
        let tab = self.tab();
        if matches!(tab.focused_view(), Some(View::Agents)) {
            tab.list_mode = mode;
        }
    }

    /// Ctrl+G: the focused session's composer fills its tile; again returns it to the transcript.
    fn toggle_grow(&mut self) {
        if matches!(self.tabs[self.active].focused_view(), Some(View::Session(_))) {
            let tab = self.tab();
            tab.grown = !tab.grown;
        } else {
            self.note = Some("only a session's composer grows".into());
        }
    }

    fn on_jobs(&self) -> bool {
        matches!(self.tabs[self.active].focused_view(), Some(View::Jobs))
    }

    /// The first job that `want` picks, by its index.
    fn job_at(&self, want: impl Fn(&data::JobRow) -> bool) -> Option<usize> {
        self.data.jobs.iter().position(want)
    }

    /// `d`: the first finished job's result, in place of its output.
    fn show_result(&mut self) {
        match self.job_at(|j| j.changes.is_some() && !j.applied) {
            Some(i) if self.on_jobs() => self.tab().list_mode = ListMode::Diff(i),
            _ => self.note = Some("no finished job has a result to show".into()),
        }
    }

    /// `o`: the first running job that listens on a port is forwarded.
    fn forward_ports(&mut self) {
        match self.job_at(|j| j.state == JobState::Running && !j.ports.is_empty()) {
            Some(i) if self.on_jobs() => self.tab().list_mode = ListMode::Forwarded(i),
            _ => self.note = Some("no running job listens on a port".into()),
        }
    }

    /// `a`: the first finished job's result is applied with a three-way merge.
    fn apply_result(&mut self) {
        match self.job_at(|j| j.changes.is_some() && !j.applied) {
            Some(i) if self.on_jobs() => {
                let name = self.data.jobs[i].name;
                self.note = Some(format!("applying {name}: a three-way merge into the working tree"));
            }
            _ => self.note = Some("no finished job has a result to apply".into()),
        }
    }

    /// `x`: the first running job is cancelled.
    fn cancel_job(&mut self) {
        if let Some(i) = self.job_at(|j| j.state == JobState::Running).filter(|_| self.on_jobs()) {
            let name = self.data.jobs[i].name;
            self.note = Some(format!("cancelled {name}"));
        }
    }

    /// `X`: the platform's alert asks before every running job is cancelled.
    fn cancel_all(&mut self, w: &mut Window, cx: &mut App) {
        let running = self.data.jobs.iter().filter(|j| j.state == JobState::Running).count();
        if running > 0 && self.on_jobs() {
            let _ = w.prompt(
                PromptLevel::Warning,
                &format!("Cancel all {running} running jobs?"),
                Some("Their work stops. Finished results are kept."),
                &["Cancel", "Cancel All"],
                cx,
            );
        }
    }

    /// `S`: the platform's alert asks before the selected agent is terminated.
    fn terminate_agent(&mut self, w: &mut Window, cx: &mut App) {
        let title = self.data.groups.iter().flat_map(|g| g.rows.iter()).find(|r| r.current).map(|r| r.title);
        if let Some(title) = title
            && matches!(self.tabs[self.active].focused_view(), Some(View::Agents))
        {
            let _ = w.prompt(
                PromptLevel::Warning,
                &format!("Terminate \"{title}\"?"),
                Some("It exits and its unsent input is lost."),
                &["Cancel", "Terminate"],
                cx,
            );
        }
    }

    fn jump_request(&mut self) {
        let waiting = self.data.waiting();
        if waiting.is_empty() {
            self.note = Some("nothing waits on you".into());
            return;
        }
        if matches!(self.overlay, Overlay::Floating(_)) {
            self.jump += 1;
        }
        self.overlay = Overlay::Floating(waiting[self.jump % waiting.len()]);
    }

    fn rebuild_theme(&mut self) {
        self.theme = Theme::build(self.palette_ix);
        self.note = Some(format!("palette: {}", self.theme.name));
    }

    /// The tab's name; while sessions in it need you, a flag and their count after it.
    fn tab_title(&self, t: &Theme, tab: &Tab) -> gpui::Div {
        let waiting = tab.sessions().iter().filter(|s| self.data.session(**s).state == AgentState::NeedsYou).count();
        div().flex().items_center().gap(px(metrics::GRID)).child(tab.title).when(waiting > 0, |d| {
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

    fn render_view(
        &self,
        v: View,
        focused: bool,
        wide: bool,
        dimmed: bool,
        last: SessionId,
        mode: ListMode,
    ) -> AnyElement {
        let mk = |session, pinned| ViewCtx { t: &self.theme, data: &self.data, session, focused, wide, pinned, dimmed };
        match v {
            View::Custom { render, session } => render(&mk(session, false)),
            View::Session(s) => session::view(&mk(s, false)),
            View::Agents => agents::view_mode(&mk(last, false), mode),
            View::Jobs => jobs::view_mode(&mk(last, false), mode),
            View::Review { follow, pinned } => review::view(&mk(if pinned { follow } else { last }, pinned)),
            View::Plan { follow, pinned } => plan::view(&mk(if pinned { follow } else { last }, pinned)),
            View::Files { follow, pinned } => files::view(&mk(if pinned { follow } else { last }, pinned)),
        }
    }

    fn render_node(&self, node: &Node, tab: &Tab, vw: f32, rects: &[(usize, R)]) -> AnyElement {
        let t = &self.theme;
        match node {
            Node::Leaf(id) => {
                let focused = tab.focus == Focus::Tile(*id);
                let wide = rects.iter().find(|(i, _)| i == id).is_some_and(|(_, r)| r.w * vw > 700.0);
                // Focus: no ring on a pane (the owner's decision); the others recede, dimmed and sunk.
                let dim = !focused;
                let lone = rects.len() == 1;
                let max = match tab.tiles[*id] {
                    View::Session(_) if lone => session::max_width(vw),
                    _ => f32::MAX,
                };
                let pane = panel()
                    .id(("tile", *id))
                    .h_full()
                    .w_full()
                    .max_w(px(max))
                    .bg(if dim { t.sunk } else { t.window })
                    // A lone capped tile stands in the chrome: its sides are dividers too.
                    .when(lone && max < f32::MAX, |d| d.border_x_1().border_color(t.separator))
                    .child(self.render_view(
                        tab.shown_view(*id, focused),
                        focused,
                        wide,
                        dim,
                        tab.last_session,
                        if focused { tab.list_mode } else { ListMode::Plain },
                    ))
                    .when(lone, |d| {
                        d.child(
                            canvas(|b, _, _| LONE_TILE.with(|c| c.set(Some(b))), |_, _, _, _| {})
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full(),
                        )
                    });
                div().size_full().flex().justify_center().child(pane).into_any_element()
            }
            Node::Split { axis, ratio, a, b } => {
                let child = |n: &Node, grow: f32| {
                    let mut d = div().flex_basis(px(0.)).flex_grow(grow).flex_shrink(1.0).min_w_0().min_h_0();
                    d = match axis {
                        Axis::Row => d.h_full(),
                        Axis::Col => d.w_full(),
                    };
                    d.child(self.render_node(n, tab, vw, rects))
                };
                let d = div().flex().size_full();
                let d = match axis {
                    Axis::Row => d.flex_row(),
                    Axis::Col => d.flex_col(),
                };
                let pointer = tab.divider != DividerLook::Rest && *axis == Axis::Row;
                d.relative()
                    .child(child(a, *ratio))
                    .child(divider_as(t, *axis, tab.divider))
                    .child(child(b, 1.0 - *ratio))
                    .when(pointer, |d| d.child(resize_pointer(t, *ratio)))
                    .into_any_element()
            }
        }
    }

    /// A bar holds one view, or several stacked or tabbed (set per bar). The view that takes the keys is the bar's
    /// selected one; the other views in the bar are dimmed.
    fn render_bar(&self, tab: &Tab, side: Side) -> Option<AnyElement> {
        let (bar, on) = match side {
            Side::Left => (tab.left.as_ref(), tab.left_on),
            Side::Right => (tab.right.as_ref(), tab.right_on),
        };
        let bar = bar.filter(|_| on)?;
        let sel = bar.selected.min(bar.views.len().checked_sub(1)?);
        let v = bar.views[sel];
        let t = &self.theme;
        let bar_focused = tab.focus == Focus::Bar(side);
        let w = match side {
            Side::Left => metrics::LEFT_BAR_W,
            Side::Right => metrics::RIGHT_BAR_W,
        };
        let section = |i: usize, v: View| {
            let focused = bar_focused && i == sel;
            let mode = if focused { tab.list_mode } else { ListMode::Plain };
            panel().flex_1().min_h_0().w_full().child(self.render_view(
                v,
                focused,
                false,
                !focused,
                tab.last_session,
                mode,
            ))
        };
        let body = match bar.mode {
            BarMode::Stacked => {
                let mut col = div().flex().flex_col().size_full().min_h_0();
                for (i, v) in bar.views.iter().enumerate() {
                    if i > 0 {
                        col = col.child(divider(t, Axis::Col));
                    }
                    col = col.child(section(i, *v));
                }
                col.into_any_element()
            }
            BarMode::Tabbed => {
                let labels: Vec<&'static str> = bar.views.iter().map(|v| self.view_label(*v)).collect();
                div()
                    .flex()
                    .flex_col()
                    .size_full()
                    .min_h_0()
                    .child(div().flex_none().p(px(metrics::PAD)).child(segmented(t, &labels, sel).w_full()))
                    .child(section(sel, v))
                    .into_any_element()
            }
        };
        Some(
            panel()
                .w(px(w))
                .h_full()
                .flex_none()
                .bg(if bar_focused { t.window } else { t.sunk })
                .child(body)
                .into_any_element(),
        )
    }

    /// A bar's segmented control names each view: a session by its title.
    fn view_label(&self, v: View) -> &'static str {
        match v {
            View::Session(s) | View::Custom { session: s, .. } => self.data.session(s).title,
            View::Agents => "Agent list",
            View::Jobs => "Jobs",
            View::Review { .. } => "Review",
            View::Plan { .. } => "Plan",
            View::Files { .. } => "Files",
        }
    }

    /// The menu button shows on Linux, and in the scenes that ask for it.
    fn menu_button(&self) -> bool {
        cfg!(not(target_os = "macos")) || self.scenes[self.scene].menu_button
    }

    /// The tab bar, in the title bar after the window controls: it drags the window like a title bar does.
    fn render_tab_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.theme;
        let mut bar = ui(t)
            .flex()
            .flex_none()
            .items_center()
            .h(px(metrics::TITLE_BAR_H))
            .pl(px(metrics::TRAFFIC_LIGHTS_W))
            .pr(px(metrics::PAD))
            .gap(px(metrics::GRID))
            .window_control_area(WindowControlArea::Drag)
            .text_color(t.secondary);
        for (n, tab) in self.tabs.iter().enumerate() {
            let active = n == self.active;
            // A tab being renamed holds its field in place of its title. The field has its own fill, so the tab
            // drops its own.
            let label = if active && tab.renaming {
                text_field(t, tab.title, "", true, false).into_any_element()
            } else {
                self.tab_title(t, tab).into_any_element()
            };
            bar = bar.child(
                div()
                    .flex()
                    .items_center()
                    .h(px(metrics::CONTROL_H))
                    .px(px(metrics::STACK))
                    .rounded(px(metrics::RADIUS))
                    .when(active && !tab.renaming, |d| d.bg(t.fill).text_color(t.label))
                    .child(label),
            );
        }
        bar = bar.child(div().flex().items_center().justify_center().size(px(metrics::CONTROL_H)).child(icon(
            Icon::Plus,
            ty::BODY,
            t.tertiary,
        )));
        if self.menu_button() {
            let open = matches!(self.overlay, Overlay::Menu { .. });
            let button = div()
                .id("menu-button")
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(metrics::CONTROL_H))
                .rounded(px(metrics::RADIUS))
                .when(open, |d| d.bg(t.fill))
                .hover(|d| d.bg(t.fill_faint))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _: &MouseDownEvent, _, cx| {
                        this.note = None;
                        this.overlay = if matches!(this.overlay, Overlay::Menu { .. }) {
                            Overlay::None
                        } else {
                            Overlay::Menu { top: 0, sub: None }
                        };
                        cx.notify();
                    }),
                )
                .child(icon(Icon::Menu, ty::BODY, t.secondary));
            bar = bar.child(div().flex_1()).child(button);
        }
        bar.into_any_element()
    }

    fn render_status_bar(&self, window: &Window) -> AnyElement {
        let t = &self.theme;
        let empty = crate::data::empty().status;
        let s = if self.scenes[self.scene].empty_status { &empty } else { &self.data.status };
        let pending = window
            .pending_input_keystrokes()
            .map(|k| k.iter().map(|k| k.unparse(HOST_OS)).collect::<Vec<_>>().join(" "))
            .unwrap_or_default();
        let item = || div().flex().items_center().gap(px(metrics::GRID));
        let left = div()
            .flex()
            .items_center()
            .gap(px(metrics::PAD))
            .child(item().text_color(t.label).child(s.profile))
            // Like the TUI's footer, a count or a spend that is zero is left out.
            .when(s.running > 0, |d| {
                d.child(
                    item().child(icon(Icon::Loader, ty::SUBHEADLINE, t.accent)).child(format!("{} running", s.running)),
                )
            })
            .when(s.need_you > 0, |d| {
                d.child(
                    item()
                        .text_color(t.warn)
                        .child(icon(Icon::Flag, ty::SUBHEADLINE, t.warn))
                        .child(format!("{} need you", s.need_you)),
                )
            })
            .when(!s.today.is_empty(), |d| d.child(item().child(format!("today {}", s.today))));
        let mut remotes = div().flex().items_center().gap(px(metrics::PAD));
        for (name, ok) in &s.remotes {
            remotes = remotes.child(item().child(*name).child(if *ok {
                icon(Icon::Check, ty::SUBHEADLINE, t.ok)
            } else {
                icon(Icon::X, ty::SUBHEADLINE, t.err)
            }));
        }
        small(t)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(metrics::STACK))
            .h(px(metrics::STATUS_BAR_H))
            .px(px(metrics::PAD))
            .child(left)
            .when(!pending.is_empty(), |d| d.child(div().text_color(t.accent).child(format!("{pending} …"))))
            .when_some(self.note.clone(), |d, n| d.child(div().child(n)))
            .child(div().flex_1())
            .child(remotes)
            .into_any_element()
    }
}

macro_rules! on {
    ($el:expr, $cx:expr, $A:ty, |$this:ident| $body:expr) => {
        $el.on_action($cx.listener(|$this, _: &$A, _w, cx| {
            $this.note = None;
            $body;
            cx.notify();
        }))
    };
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.focus.is_focused(window) {
            window.focus(&self.focus, cx);
        }
        let t = self.theme.clone();
        let vw: f32 = window.viewport_size().width.into();
        let tab = &self.tabs[self.active];
        let rects = tab.rects();

        let main = match tab.zoom {
            Some(z) => self.render_node(&Node::Leaf(z), tab, vw, &rects),
            None => self.render_node(&tab.root, tab, vw, &rects),
        };
        let body = div()
            .flex()
            .flex_row()
            .flex_1()
            .min_h_0()
            .border_y_1()
            .border_color(t.separator)
            .when_some(self.render_bar(tab, Side::Left), |d, b| d.child(b).child(divider(&t, Axis::Row)))
            .child(div().flex_1().min_w_0().h_full().child(main))
            .when_some(self.render_bar(tab, Side::Right), |d, b| d.child(divider(&t, Axis::Row)).child(b));

        // Palettes open near the top, under the title bar; the floating panel is centred.
        let overlay = match self.overlay {
            Overlay::None => self.scene_overlay().map(|o| {
                let c = ViewCtx {
                    t: &t,
                    data: &self.data,
                    session: o.session,
                    focused: true,
                    wide: false,
                    pinned: false,
                    dimmed: false,
                };
                ((o.render)(&c), o.place)
            }),
            Overlay::Agent(s) => Some((palette::agent(&t, &self.data, s), Place::Top)),
            Overlay::Full(s) => Some((palette::full(&t, &self.data, s), Place::Top)),
            Overlay::Picker { kind, at } => Some((
                match kind {
                    Pick::Views => palette::views_picker(&t, at),
                    Pick::SaveLayout => palette::layouts_picker(&t, &self.data, at, "", true),
                    Pick::SwitchLayout => palette::layouts_picker(&t, &self.data, at, "", false),
                },
                Place::Top,
            )),
            Overlay::Menu { top, sub } => Some((palette::menu_popovers(&t, Some(top), sub), Place::Free)),
            Overlay::Floating(id) => {
                let c = ViewCtx {
                    t: &t,
                    data: &self.data,
                    session: id,
                    focused: true,
                    wide: false,
                    pinned: false,
                    dimmed: false,
                };
                Some((palette::floating(&c), Place::Centre))
            }
        };

        let ctx = self.key_context();
        let root = div()
            .key_context(ctx.as_str())
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(t.chrome)
            .text_color(t.text)
            .child(self.render_tab_bar(cx))
            .child(body)
            .child(self.render_status_bar(window))
            .when_some(overlay, |d, (o, place)| {
                let layer = div().absolute().inset_0().flex().justify_center();
                let layer = match place {
                    Place::Top => layer.bg(t.scrim).items_start().pt(px(metrics::TITLE_BAR_H + metrics::PAD_WIDE)),
                    Place::Centre => layer.bg(t.scrim).items_center(),
                    Place::CentreClear => layer.items_center(),
                    Place::Free => div().absolute().inset_0(),
                };
                d.child(layer.child(o))
            });

        let root = on!(root, cx, AgentPalette, |this| {
            this.overlay = if matches!(this.overlay, Overlay::Agent(_)) { Overlay::None } else { Overlay::Agent(0) }
        });
        let root = on!(root, cx, FullPalette, |this| {
            this.overlay = if matches!(this.overlay, Overlay::Full(_)) { Overlay::None } else { Overlay::Full(0) }
        });
        let root = on!(root, cx, JumpRequest, |this| this.jump_request());
        let root = on!(root, cx, CloseOverlay, |this| {
            if this.overlay == Overlay::None {
                this.scene_overlay_closed = true;
            }
            this.overlay = Overlay::None
        });
        let root = on!(root, cx, NextScene, |this| this.go_scene(true));
        let root = on!(root, cx, PrevScene, |this| this.go_scene(false));
        let root = on!(root, cx, PaletteUp, |this| this.move_selection(false));
        let root = on!(root, cx, PaletteDown, |this| this.move_selection(true));
        let root = on!(root, cx, PaletteRun, |this| this.run_palette());
        let root = on!(root, cx, OpenInTile, |this| {
            if let Overlay::Floating(id) = this.overlay {
                this.overlay = Overlay::None;
                let tab = this.tab();
                if let Some(t) = tab.focused_tile() {
                    tab.tiles[t] = View::Session(id);
                    tab.last_session = id;
                }
            }
        });
        let root = on!(root, cx, NewTab, |this| {
            this.tabs.push(Tab::single("New tab", View::Agents));
            this.active = this.tabs.len() - 1;
        });
        let root = on!(root, cx, CloseTab, |this| {
            if this.tabs.len() > 1 {
                this.tabs.remove(this.active);
                this.active = this.active.min(this.tabs.len() - 1);
            }
        });
        let root = on!(root, cx, NextTab, |this| this.go_tab((this.active + 1) % this.tabs.len()));
        let root = on!(root, cx, PrevTab, |this| this.go_tab((this.active + this.tabs.len() - 1) % this.tabs.len()));
        let root = on!(root, cx, GoTab1, |this| this.go_tab(0));
        let root = on!(root, cx, GoTab2, |this| this.go_tab(1));
        let root = on!(root, cx, GoTab3, |this| this.go_tab(2));
        let root = on!(root, cx, GoTab4, |this| this.go_tab(3));
        let root = on!(root, cx, GoTab5, |this| this.go_tab(4));
        let root = on!(root, cx, GoTab6, |this| this.go_tab(5));
        let root = on!(root, cx, GoTab7, |this| this.go_tab(6));
        let root = on!(root, cx, GoTab8, |this| this.go_tab(7));
        let root = on!(root, cx, GoTab9, |this| this.go_tab(8));
        let root = on!(root, cx, RenameTab, |this| this.tab().renaming = true);
        let root = on!(root, cx, EndRename, |this| this.tab().renaming = false);
        let root = on!(root, cx, GrowComposer, |this| this.toggle_grow());
        let root = on!(root, cx, SaveLayout, |this| this.overlay = Overlay::Picker { kind: Pick::SaveLayout, at: 0 });
        let root =
            on!(root, cx, SwitchLayout, |this| this.overlay = Overlay::Picker { kind: Pick::SwitchLayout, at: 0 });
        let root = on!(root, cx, ListMessage, |this| this.set_list_mode(ListMode::Message));
        let root = on!(root, cx, ListFind, |this| this.set_list_mode(ListMode::Find("")));
        let root = on!(root, cx, ListTake, |this| this.note =
            Some("take over: the run hands its session to this tile".into()));
        let root = on!(root, cx, ListCancel, |this| this.cancel_job());
        let root = on!(root, cx, ListDiff, |this| this.show_result());
        let root = on!(root, cx, ListApply, |this| this.apply_result());
        let root = on!(root, cx, ListPorts, |this| this.forward_ports());
        let root = on!(root, cx, EndListMode, |this| this.tab().list_mode = ListMode::Plain);
        let root = root.on_action(cx.listener(|this, _: &ListTerminate, w, cx| {
            this.note = None;
            this.terminate_agent(w, cx);
            cx.notify();
        }));
        let root = root.on_action(cx.listener(|this, _: &ListCancelAll, w, cx| {
            this.note = None;
            this.cancel_all(w, cx);
            cx.notify();
        }));
        let root = on!(root, cx, Split, |this| this.note = this.tab().split(None).map(Into::into));
        let root = on!(root, cx, SplitRight, |this| this.note = this.tab().split(Some(Axis::Row)).map(Into::into));
        let root = on!(root, cx, SplitDown, |this| this.note = this.tab().split(Some(Axis::Col)).map(Into::into));
        let root = on!(root, cx, CloseTile, |this| this.note = this.tab().close_tile().map(Into::into));
        let root = on!(root, cx, FocusNext, |this| this.tab().focus_cycle(true));
        let root = on!(root, cx, FocusPrev, |this| this.tab().focus_cycle(false));
        let root = on!(root, cx, FocusLeft, |this| this.tab().focus_dir(Dir::Left));
        let root = on!(root, cx, FocusRight, |this| this.tab().focus_dir(Dir::Right));
        let root = on!(root, cx, FocusUp, |this| this.tab().focus_dir(Dir::Up));
        let root = on!(root, cx, FocusDown, |this| this.tab().focus_dir(Dir::Down));
        let root = on!(root, cx, SwapLeft, |this| this.tab().swap(Dir::Left));
        let root = on!(root, cx, SwapRight, |this| this.tab().swap(Dir::Right));
        let root = on!(root, cx, SwapUp, |this| this.tab().swap(Dir::Up));
        let root = on!(root, cx, SwapDown, |this| this.tab().swap(Dir::Down));
        let root = on!(root, cx, Narrower, |this| this.tab().resize(Axis::Row, -0.05));
        let root = on!(root, cx, Wider, |this| this.tab().resize(Axis::Row, 0.05));
        let root = on!(root, cx, Shorter, |this| this.tab().resize(Axis::Col, -0.05));
        let root = on!(root, cx, Taller, |this| this.tab().resize(Axis::Col, 0.05));
        let root = on!(root, cx, Zoom, |this| {
            let tab = this.tab();
            tab.zoom = if tab.zoom.is_some() { None } else { tab.focused_tile() };
        });
        let root = on!(root, cx, ToggleLeftBar, |this| {
            let tab = this.tab();
            tab.left.get_or_insert(Bar::one(View::Agents));
            tab.left_on = !tab.left_on;
            if !tab.left_on && tab.focus == Focus::Bar(Side::Left) {
                tab.focus = Focus::Tile(tab.root.first_leaf());
            }
        });
        let root = on!(root, cx, ToggleRightBar, |this| {
            let tab = this.tab();
            tab.right.get_or_insert(Bar::one(View::Jobs));
            tab.right_on = !tab.right_on;
            if !tab.right_on && tab.focus == Focus::Bar(Side::Right) {
                tab.focus = Focus::Tile(tab.root.first_leaf());
            }
        });
        let root = on!(root, cx, OpenView, |this| this.overlay = Overlay::Picker { kind: Pick::Views, at: 0 });
        let root = on!(root, cx, Pin, |this| this.note = this.tab().pin().map(Into::into));
        let root = on!(root, cx, CyclePalette, |this| {
            this.palette_ix = (this.palette_ix + 1) % palette_names().len();
            this.rebuild_theme();
        });
        root.on_action(|_: &Quit, window, cx| crate::quit(window, cx))
    }
}
