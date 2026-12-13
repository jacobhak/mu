//! A tab's arrangement as data: the tile tree (splits in the spiral order, zoom, directional focus, swap, resize),
//! the two bars and the focus. Nothing here touches GPUI: the shell draws it and owns the views.

use crate::shell::{SessionKey, ViewKind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A tile's identity in its tab. Ids are not reused within a tab, so a closed tile's id never names another tile.
pub type TileId = usize;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Axis {
    /// Side by side.
    Row,
    /// Stacked.
    Col,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Left,
    Right,
}

/// How a bar shows several views (set per bar).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BarMode {
    Stacked,
    Tabbed,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Focus {
    Tile(TileId),
    Bar(Side),
}

/// What a bar holds: one or more views, stacked or tabbed; `selected` is the tabbed bar's visible view, and the
/// view that takes the keys when the bar has the focus.
#[derive(Clone, Debug, PartialEq)]
pub struct Bar {
    pub views: Vec<ViewKind>,
    pub mode: BarMode,
    pub selected: usize,
}

impl Bar {
    pub fn one(v: ViewKind) -> Self {
        Self { views: vec![v], mode: BarMode::Stacked, selected: 0 }
    }
}

/// A rectangle of the tab, in units of its size: the whole tab is 0..1 both ways.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

const WHOLE: Rect = Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 };
const EPS: f32 = 0.001;
/// A split's ratio stays between these, so no tile vanishes.
const RATIO: (f32, f32) = (0.15, 0.85);

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Leaf(TileId),
    /// `ratio` is the share of `a`: its width for a row, its height for a column.
    Split {
        axis: Axis,
        ratio: f32,
        a: Box<Node>,
        b: Box<Node>,
    },
}

impl Node {
    pub fn leaves(&self) -> Vec<TileId> {
        let mut out = Vec::new();
        self.push_leaves(&mut out);
        out
    }

    fn push_leaves(&self, out: &mut Vec<TileId>) {
        match self {
            Node::Leaf(i) => out.push(*i),
            Node::Split { a, b, .. } => {
                a.push_leaves(out);
                b.push_leaves(out);
            }
        }
    }

    fn depth_of(&self, id: TileId, d: usize) -> Option<usize> {
        match self {
            Node::Leaf(i) => (*i == id).then_some(d),
            Node::Split { a, b, .. } => a.depth_of(id, d + 1).or_else(|| b.depth_of(id, d + 1)),
        }
    }

    pub fn first_leaf(&self) -> TileId {
        match self {
            Node::Leaf(i) => *i,
            Node::Split { a, .. } => a.first_leaf(),
        }
    }

    fn split_leaf(&mut self, id: TileId, axis: Axis, new: TileId) -> bool {
        if matches!(self, Node::Leaf(i) if *i == id) {
            *self = Node::Split { axis, ratio: 0.5, a: Box::new(Node::Leaf(id)), b: Box::new(Node::Leaf(new)) };
            return true;
        }
        match self {
            Node::Leaf(_) => false,
            Node::Split { a, b, .. } => a.split_leaf(id, axis, new) || b.split_leaf(id, axis, new),
        }
    }

    /// The tree without `id`, its split collapsed into the other side; `None` when `id` was all of it.
    fn remove(self, id: TileId) -> Option<Node> {
        match self {
            Node::Leaf(i) => (i != id).then_some(Node::Leaf(i)),
            Node::Split { axis, ratio, a, b } => match ((*a).remove(id), (*b).remove(id)) {
                (Some(a), Some(b)) => Some(Node::Split { axis, ratio, a: Box::new(a), b: Box::new(b) }),
                (Some(x), None) | (None, Some(x)) => Some(x),
                (None, None) => None,
            },
        }
    }

    fn rects(&self, r: Rect, out: &mut Vec<(TileId, Rect)>) {
        match self {
            Node::Leaf(i) => out.push((*i, r)),
            Node::Split { axis, ratio, a, b } => match axis {
                Axis::Row => {
                    a.rects(Rect { w: r.w * ratio, ..r }, out);
                    b.rects(Rect { x: r.x + r.w * ratio, w: r.w * (1.0 - ratio), ..r }, out);
                }
                Axis::Col => {
                    a.rects(Rect { h: r.h * ratio, ..r }, out);
                    b.rects(Rect { y: r.y + r.h * ratio, h: r.h * (1.0 - ratio), ..r }, out);
                }
            },
        }
    }

    /// Sets the ratio of the split at `path` (`false` goes to `a`, `true` to `b`, from the root).
    fn set_ratio(&mut self, path: &[bool], to: f32) -> bool {
        let Node::Split { ratio, a, b, .. } = self else { return false };
        match path.split_first() {
            None => {
                *ratio = to.clamp(RATIO.0, RATIO.1);
                true
            }
            Some((false, rest)) => a.set_ratio(rest, to),
            Some((true, rest)) => b.set_ratio(rest, to),
        }
    }

    /// Moves the nearest edge of `axis` above `id`: `delta` > 0 grows `id`'s side.
    fn resize(&mut self, id: TileId, axis: Axis, delta: f32) -> bool {
        let Node::Split { axis: ax, ratio, a, b } = self else { return false };
        let in_a = a.leaves().contains(&id);
        if !in_a && !b.leaves().contains(&id) {
            return false;
        }
        let child = if in_a { a } else { b };
        if child.resize(id, axis, delta) {
            return true;
        }
        if *ax == axis {
            *ratio = (*ratio + if in_a { delta } else { -delta }).clamp(RATIO.0, RATIO.1);
            return true;
        }
        false
    }
}

fn overlap(a0: f32, a1: f32, b0: f32, b1: f32) -> f32 {
    (a1.min(b1) - a0.max(b0)).max(0.0)
}

/// The tile next to `from` in `dir`: the nearest edge, then the longest shared side.
fn neighbor(rects: &[(TileId, Rect)], from: TileId, dir: Dir) -> Option<TileId> {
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

fn bar_views(bar: &Option<Bar>) -> impl Iterator<Item = &ViewKind> {
    bar.iter().flat_map(|b| b.views.iter())
}

/// One tab: its tiles, its bars and its focus. The shell's tab bar shows `name`, or the first session's title.
pub struct Tab {
    /// The name the user gave the tab.
    pub name: Option<String>,
    /// The tab's name is being edited in place (`C-x t r`).
    pub renaming: bool,
    pub root: Node,
    /// The view in each tile of `root`; a closed tile's entry is removed with it.
    pub tiles: BTreeMap<TileId, ViewKind>,
    next_id: TileId,
    pub focus: Focus,
    /// The tile that had the focus last: where an opened session goes while a bar has it.
    pub last_focused_tile: Option<TileId>,
    pub zoom: Option<TileId>,
    pub left: Option<Bar>,
    pub right: Option<Bar>,
    pub left_on: bool,
    pub right_on: bool,
    /// The session the views that follow the focus show: the one most recently focused.
    pub last_session: Option<SessionKey>,
    pub pr_pin: Option<SessionKey>,
}

impl Tab {
    /// A tab of one tile, showing `kind`.
    pub fn new(kind: ViewKind) -> Self {
        let last_session = kind.session();
        Self {
            name: None,
            renaming: false,
            root: Node::Leaf(0),
            tiles: BTreeMap::from([(0, kind)]),
            next_id: 1,
            focus: Focus::Tile(0),
            last_focused_tile: Some(0),
            zoom: None,
            left: None,
            right: None,
            left_on: false,
            right_on: false,
            last_session,
            pr_pin: None,
        }
    }

    /// Replaces the tiles with an arrangement built elsewhere (a layout), focused on its first tile.
    pub fn set_arrangement(&mut self, root: Node, tiles: BTreeMap<TileId, ViewKind>, last: Option<SessionKey>) {
        self.next_id = tiles.keys().max().map_or(0, |m| m + 1);
        self.root = root;
        self.tiles = tiles;
        self.zoom = None;
        self.repair_last_focused();
        if last.is_some() {
            self.last_session = last;
        }
        self.set_focus(Focus::Tile(self.root.first_leaf()));
    }

    fn repair_last_focused(&mut self) {
        if self.last_focused_tile.is_some_and(|i| !self.tiles.contains_key(&i)) {
            self.last_focused_tile = None;
        }
    }

    /// Takes over the window's left bar: every tab shows it alike.
    pub fn adopt_left(&mut self, left: Option<Bar>, on: bool) {
        self.left = left;
        self.left_on = on;
        if self.focus == Focus::Bar(Side::Left) && !(self.left_on && self.left.is_some()) {
            self.set_focus(Focus::Tile(self.last_focused_tile.unwrap_or_else(|| self.root.first_leaf())));
        }
    }

    /// Every view the tab shows: its tiles and its bars'.
    pub fn views(&self) -> impl Iterator<Item = &ViewKind> {
        self.tiles.values().chain(bar_views(&self.left)).chain(bar_views(&self.right))
    }

    pub fn kind(&self, id: TileId) -> Option<&ViewKind> {
        self.tiles.get(&id)
    }

    pub fn leaves(&self) -> Vec<TileId> {
        self.root.leaves()
    }

    /// The first session the tab's tiles show, in tree order.
    pub fn first_session(&self) -> Option<SessionKey> {
        self.leaves().into_iter().find_map(|i| self.tiles.get(&i).and_then(ViewKind::session))
    }

    /// The sessions the tab shows through a view that does not follow the focus: the sessions whose requests wait in
    /// it (a pinned view's included).
    pub fn sessions(&self) -> Vec<SessionKey> {
        let mut out: Vec<SessionKey> = Vec::new();
        for v in self.views().filter(|v| !v.follows_focus()) {
            if let Some(s) = v.session()
                && !out.contains(&s)
            {
                out.push(s);
            }
        }
        out
    }

    pub fn focused_tile(&self) -> Option<TileId> {
        if let Focus::Tile(i) = self.focus { Some(i) } else { None }
    }

    /// The view that takes the keys: the focused tile's, or the focused bar's selected one.
    pub fn focused_view(&self) -> Option<&ViewKind> {
        match self.focus {
            Focus::Tile(i) => self.tiles.get(&i),
            Focus::Bar(side) => {
                let (bar, on) = match side {
                    Side::Left => (self.left.as_ref(), self.left_on),
                    Side::Right => (self.right.as_ref(), self.right_on),
                };
                let bar = bar.filter(|_| on)?;
                bar.views.get(bar.selected)
            }
        }
    }

    /// Where each tile is drawn: the zoomed tile fills the tab.
    pub fn rects(&self) -> Vec<(TileId, Rect)> {
        match self.zoom {
            Some(z) if self.tiles.contains_key(&z) => vec![(z, WHOLE)],
            _ => {
                let mut out = Vec::new();
                self.root.rects(WHOLE, &mut out);
                out
            }
        }
    }

    /// Moves the focus, if the tile or bar exists and is shown. The views that follow the focus take the session
    /// that the focus has reached.
    pub fn set_focus(&mut self, f: Focus) {
        let shown = match f {
            Focus::Tile(i) => self.tiles.contains_key(&i),
            Focus::Bar(Side::Left) => self.left_on && self.left.is_some(),
            Focus::Bar(Side::Right) => self.right_on && self.right.is_some(),
        };
        if !shown {
            return;
        }
        self.focus = f;
        if let Focus::Tile(i) = f {
            self.last_focused_tile = Some(i);
            if self.zoom.is_some_and(|z| z != i) {
                self.zoom = None;
            }
        }
        if let Some(ViewKind::Session(s)) = self.focused_view() {
            self.last_session = Some(*s);
        }
        if let Some(last) = self.last_session {
            for v in self
                .tiles
                .values_mut()
                .chain(self.left.iter_mut().flat_map(|b| b.views.iter_mut()))
                .chain(self.right.iter_mut().flat_map(|b| b.views.iter_mut()))
            {
                if !matches!(v, ViewKind::Pr { session } if Some(*session) == self.pr_pin) {
                    v.retarget(last);
                }
            }
        }
    }

    /// Directional focus: the nearest tile that way; from the edge, the bar on that side when it is shown.
    pub fn focus_dir(&mut self, dir: Dir) {
        let rects = self.rects();
        match self.focus {
            Focus::Tile(i) => match neighbor(&rects, i, dir) {
                Some(n) => self.set_focus(Focus::Tile(n)),
                None if dir == Dir::Left => self.set_focus(Focus::Bar(Side::Left)),
                None if dir == Dir::Right => self.set_focus(Focus::Bar(Side::Right)),
                None => {}
            },
            Focus::Bar(Side::Left) if dir == Dir::Right => {
                let first = rects.iter().min_by(|a, b| by_corner(a.1, b.1, |r| (r.x, r.y)));
                if let Some((i, _)) = first {
                    self.set_focus(Focus::Tile(*i));
                }
            }
            Focus::Bar(Side::Right) if dir == Dir::Left => {
                let last = rects.iter().max_by(|a, b| by_corner(a.1, b.1, |r| (r.x + r.w, -r.y)));
                if let Some((i, _)) = last {
                    self.set_focus(Focus::Tile(*i));
                }
            }
            Focus::Bar(side) => {
                let bar = match side {
                    Side::Left => self.left.as_mut(),
                    Side::Right => self.right.as_mut(),
                };
                if let Some(bar) = bar
                    && bar.views.len() > 1
                    && matches!(dir, Dir::Up | Dir::Down)
                {
                    let len = bar.views.len();
                    bar.selected = match dir {
                        Dir::Up => bar.selected.saturating_sub(1),
                        Dir::Down => (bar.selected + 1).min(len - 1),
                        _ => bar.selected,
                    };
                }
            }
        }
    }

    /// Emacs's `other-window`: cycles through the tiles in order, wrapping; never the bars. From a bar it goes to
    /// the first tile (last, backwards).
    pub fn focus_cycle(&mut self, forward: bool) {
        let order: Vec<Focus> = self.rects().into_iter().map(|(i, _)| Focus::Tile(i)).collect();
        if order.is_empty() {
            return;
        }
        let at = order.iter().position(|f| *f == self.focus);
        let next = match (at, forward) {
            (Some(p), true) => order[(p + 1) % order.len()],
            (Some(p), false) => order[(p + order.len() - 1) % order.len()],
            (None, true) => order[0],
            (None, false) => order[order.len() - 1],
        };
        self.set_focus(next);
    }

    /// Splits the focused tile (or the last-session / first tile when a bar is focused) and shows `kind` in the new
    /// tile, which takes the focus. Without an `axis` the split follows the spiral.
    pub fn split(&mut self, axis: Option<Axis>, kind: ViewKind) -> Option<TileId> {
        let id = self
            .focused_tile()
            .or_else(|| {
                self.last_session.and_then(|s| {
                    self.tiles.iter().find_map(|(&id, k)| matches!(k, ViewKind::Session(k) if *k == s).then_some(id))
                })
            })
            .unwrap_or_else(|| self.root.first_leaf());
        self.zoom = None;
        let depth = self.root.depth_of(id, 0).unwrap_or(0);
        let axis = axis.unwrap_or(if depth % 2 == 0 { Axis::Row } else { Axis::Col });
        let new = self.next_id;
        self.next_id += 1;
        self.tiles.insert(new, kind);
        self.root.split_leaf(id, axis, new);
        self.set_focus(Focus::Tile(new));
        Some(new)
    }

    /// The columns of the top-level row: a lone tile or a stack is one.
    pub fn columns(&self) -> usize {
        fn count(n: &Node) -> usize {
            match n {
                Node::Split { axis: Axis::Row, a, b, .. } => count(a) + count(b),
                _ => 1,
            }
        }
        count(&self.root)
    }

    /// Adds a column showing `kind` at the right of the top-level row and makes every column equally wide. Stacks
    /// inside the columns stay. The new tile takes the focus.
    pub fn fit(&mut self, kind: ViewKind) -> TileId {
        fn flatten(n: Node, out: &mut Vec<Node>) {
            match n {
                Node::Split { axis: Axis::Row, a, b, .. } => {
                    flatten(*a, out);
                    flatten(*b, out);
                }
                other => out.push(other),
            }
        }
        let new = self.next_id;
        self.next_id += 1;
        self.tiles.insert(new, kind);
        let mut cols = Vec::new();
        flatten(std::mem::replace(&mut self.root, Node::Leaf(new)), &mut cols);
        cols.push(Node::Leaf(new));
        let total = cols.len();
        let mut chain = cols.pop().unwrap_or(Node::Leaf(new));
        while let Some(col) = cols.pop() {
            let ratio = 1.0 / (total - cols.len()) as f32;
            chain = Node::Split { axis: Axis::Row, ratio, a: Box::new(col), b: Box::new(chain) };
        }
        self.root = chain;
        self.zoom = None;
        self.set_focus(Focus::Tile(new));
        new
    }

    /// Closes the focused tile; its neighbour takes its space and focus. The last tile stays.
    pub fn close_tile(&mut self) -> Result<(), &'static str> {
        let Some(id) = self.focused_tile() else { return Ok(()) };
        let rects = self.rects();
        let adjacent = [Dir::Left, Dir::Right, Dir::Up, Dir::Down].into_iter().find_map(|d| neighbor(&rects, id, d));
        match self.root.clone().remove(id) {
            Some(root) => {
                self.root = root;
                self.tiles.remove(&id);
                self.zoom = None;
                self.repair_last_focused();
                let next = adjacent.filter(|n| self.tiles.contains_key(n)).unwrap_or_else(|| self.root.first_leaf());
                self.set_focus(Focus::Tile(next));
                Ok(())
            }
            None => Err("the last tile stays; close the tab instead"),
        }
    }

    /// Exchanges the focused tile's view with the neighbour's; the focus moves with the view.
    pub fn swap(&mut self, dir: Dir) {
        let Some(id) = self.focused_tile() else { return };
        if let Some(n) = neighbor(&self.rects(), id, dir)
            && let (Some(a), Some(b)) = (self.tiles.get(&id).cloned(), self.tiles.get(&n).cloned())
        {
            self.tiles.insert(id, b);
            self.tiles.insert(n, a);
            self.set_focus(Focus::Tile(n));
        }
    }

    /// Moves the edge above the focused tile along `axis` by `delta` of the tab.
    pub fn resize(&mut self, axis: Axis, delta: f32) {
        if let Some(id) = self.focused_tile() {
            self.root.resize(id, axis, delta);
        }
    }

    /// Drags the split at `path` to `ratio` of its extent.
    pub fn set_ratio(&mut self, path: &[bool], ratio: f32) -> bool {
        self.root.set_ratio(path, ratio)
    }

    /// Fills the tab with the focused tile, or gives the tab back its tiles.
    pub fn toggle_zoom(&mut self) {
        self.zoom = if self.zoom.is_some() { None } else { self.focused_tile() };
    }

    /// Pins a review, plan or files view to the session it shows now, or unpins it.
    pub fn pin(&mut self) -> Result<(), &'static str> {
        let last = self.last_session;
        let kind = match self.focus {
            Focus::Tile(id) => self.tiles.get_mut(&id),
            Focus::Bar(side) => {
                let bar = match side {
                    Side::Left => self.left.as_mut(),
                    Side::Right => self.right.as_mut(),
                };
                bar.and_then(|b| {
                    let sel = b.selected.min(b.views.len().saturating_sub(1));
                    b.views.get_mut(sel)
                })
            }
        };
        match kind {
            Some(ViewKind::Review { session, pinned })
            | Some(ViewKind::Plan { session, pinned })
            | Some(ViewKind::Files { session, pinned }) => {
                *pinned = !*pinned;
                if let (true, Some(last)) = (*pinned, last) {
                    *session = last;
                }
                Ok(())
            }
            _ => Err("only a review, plan or files view can be pinned"),
        }
    }

    /// Shows the PR panel in the right bar (beside what the bar holds), or takes it out of the bar again.
    pub fn toggle_pr(&mut self, session: SessionKey) {
        let is_pr = |v: &ViewKind| matches!(v, ViewKind::Pr { .. });
        if self.right_on && self.right.as_ref().is_some_and(|b| b.views.iter().any(is_pr)) {
            self.pr_pin = None;
            if let Some(bar) = &mut self.right {
                bar.views.retain(|v| !is_pr(v));
                bar.selected = 0;
            }
            if self.right.as_ref().is_some_and(|b| b.views.is_empty()) {
                self.right = None;
                self.right_on = false;
            }
            if self.focus == Focus::Bar(Side::Right) && !(self.right_on && self.right.is_some()) {
                self.set_focus(Focus::Tile(self.root.first_leaf()));
            }
            return;
        }
        self.show_pr(session);
    }

    /// Reveals the session's PR in the right bar without moving focus out of the tile.
    pub fn show_pr(&mut self, session: SessionKey) {
        if self.pr_pin != Some(session) {
            self.pr_pin = None;
        }
        let kind = ViewKind::Pr { session };
        let bar = self.right.get_or_insert_with(|| Bar::one(kind.clone()));
        if let Some(i) = bar.views.iter().position(|v| matches!(v, ViewKind::Pr { .. })) {
            bar.views[i] = kind;
            bar.selected = i;
        } else {
            bar.selected = bar.views.len();
            bar.views.push(kind);
        }
        self.right_on = true;
    }

    /// Shows the bar on `side`, or hides it. A bar that is shown for the first time holds `default`.
    pub fn toggle_bar(&mut self, side: Side, default: ViewKind) {
        let (bar, on) = match side {
            Side::Left => (&mut self.left, &mut self.left_on),
            Side::Right => (&mut self.right, &mut self.right_on),
        };
        bar.get_or_insert_with(|| Bar::one(default));
        *on = !*on;
        if !*on && self.focus == Focus::Bar(side) {
            self.set_focus(Focus::Tile(self.root.first_leaf()));
        }
    }
}

/// Orders two rectangles by the corner `key` picks, for the bars' focus.
fn by_corner(a: Rect, b: Rect, key: impl Fn(Rect) -> (f32, f32)) -> std::cmp::Ordering {
    key(a).partial_cmp(&key(b)).unwrap_or(std::cmp::Ordering::Equal)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(n: u64) -> ViewKind {
        ViewKind::Session(SessionKey(n))
    }

    fn shape(n: &Node) -> String {
        match n {
            Node::Leaf(i) => i.to_string(),
            Node::Split { axis, a, b, .. } => {
                let name = if *axis == Axis::Row { "row" } else { "col" };
                format!("{name}({},{})", shape(a), shape(b))
            }
        }
    }

    fn ratio(t: &Tab) -> f32 {
        match &t.root {
            Node::Split { ratio, .. } => *ratio,
            Node::Leaf(_) => panic!("no split"),
        }
    }

    #[test]
    fn splits_without_an_axis_follow_the_spiral() {
        let mut t = Tab::new(s(0));
        for n in 1..4 {
            t.split(None, s(n));
        }
        assert_eq!(shape(&t.root), "row(0,col(1,row(2,3)))");
        assert_eq!(t.focused_tile(), Some(3), "the new tile takes the focus");
    }

    #[test]
    fn closing_a_tile_collapses_its_split_and_the_last_tile_stays() {
        let mut t = Tab::new(s(0));
        t.split(Some(Axis::Row), s(1));
        t.split(Some(Axis::Col), s(2));
        t.set_focus(Focus::Tile(1));
        assert_eq!(t.close_tile(), Ok(()));
        assert_eq!(shape(&t.root), "row(0,2)");
        assert!(!t.tiles.contains_key(&1));
        assert_eq!(t.focused_tile(), Some(0));
        t.set_focus(Focus::Tile(0));
        assert_eq!(t.close_tile(), Ok(()));
        assert_eq!(shape(&t.root), "2");
        t.set_focus(Focus::Tile(2));
        assert!(t.close_tile().is_err(), "the last tile stays");
    }

    #[test]
    fn focus_moves_to_the_nearest_tile_and_out_to_a_shown_bar() {
        let mut t = Tab::new(s(0));
        t.split(Some(Axis::Row), s(1));
        t.split(Some(Axis::Col), s(2));
        t.set_focus(Focus::Tile(0));
        t.focus_dir(Dir::Right);
        assert_eq!(t.focused_tile(), Some(1), "a tie on the shared side goes to the first in tree order");
        t.focus_dir(Dir::Down);
        assert_eq!(t.focused_tile(), Some(2));
        t.focus_dir(Dir::Up);
        assert_eq!(t.focused_tile(), Some(1));
        t.focus_dir(Dir::Left);
        assert_eq!(t.focused_tile(), Some(0));
        t.focus_dir(Dir::Left);
        assert_eq!(t.focus, Focus::Tile(0), "no bar is shown, so the focus stays");
        t.toggle_bar(Side::Left, ViewKind::Agents);
        t.focus_dir(Dir::Left);
        assert_eq!(t.focus, Focus::Bar(Side::Left));
        t.focus_dir(Dir::Right);
        assert_eq!(t.focus, Focus::Tile(0), "from the bar, back to the first tile");
    }

    #[test]
    fn focus_cycles_in_tree_order_and_wraps() {
        let mut t = Tab::new(s(0));
        t.split(Some(Axis::Row), s(1));
        t.set_focus(Focus::Tile(1));
        t.focus_cycle(true);
        assert_eq!(t.focused_tile(), Some(0));
        t.focus_cycle(false);
        assert_eq!(t.focused_tile(), Some(1));
    }

    #[test]
    fn focus_cycle_visits_only_tiles_with_both_bars_on() {
        let mut t = Tab::new(s(0));
        t.split(Some(Axis::Row), s(1));
        t.split(Some(Axis::Col), s(2));
        t.toggle_bar(Side::Left, ViewKind::Agents);
        t.toggle_bar(Side::Right, ViewKind::Agents);
        for forward in [true, false] {
            t.set_focus(Focus::Tile(0));
            let mut seen = Vec::new();
            for _ in 0..6 {
                t.focus_cycle(forward);
                assert!(t.focused_tile().is_some(), "forward={forward}: the cycle stays on tiles");
                seen.push(t.focused_tile().unwrap());
            }
            let mut tiles = seen.clone();
            tiles.sort_unstable();
            tiles.dedup();
            assert_eq!(tiles.len(), 3, "forward={forward}: every tile is visited: {seen:?}");
        }
        t.set_focus(Focus::Bar(Side::Right));
        t.focus_cycle(true);
        assert_eq!(t.focused_tile(), Some(0), "from a bar, forward goes to the first tile");
        t.set_focus(Focus::Bar(Side::Left));
        t.focus_cycle(false);
        assert_eq!(t.focused_tile(), t.leaves().last().copied(), "from a bar, backward goes to the last tile");
    }

    #[test]
    fn swap_exchanges_the_views_and_the_focus_moves_with_the_view() {
        let mut t = Tab::new(s(0));
        t.split(Some(Axis::Row), s(1));
        t.set_focus(Focus::Tile(0));
        t.swap(Dir::Right);
        assert_eq!(t.kind(0), Some(&s(1)));
        assert_eq!(t.kind(1), Some(&s(0)));
        assert_eq!(t.focused_tile(), Some(1));
    }

    #[test]
    fn resize_moves_the_nearest_edge_along_its_axis_and_stops_at_the_limits() {
        let mut t = Tab::new(s(0));
        t.split(Some(Axis::Row), s(1));
        t.set_focus(Focus::Tile(0));
        t.resize(Axis::Row, 0.05);
        assert!((ratio(&t) - 0.55).abs() < 1e-4);
        t.set_focus(Focus::Tile(1));
        t.resize(Axis::Row, 0.05);
        assert!((ratio(&t) - 0.5).abs() < 1e-4, "the second tile's growth shrinks the first");
        t.resize(Axis::Col, 0.05);
        assert!((ratio(&t) - 0.5).abs() < 1e-4, "no column split to move");
        t.set_focus(Focus::Tile(0));
        for _ in 0..30 {
            t.resize(Axis::Row, 0.05);
        }
        assert!((ratio(&t) - 0.85).abs() < 1e-4);
    }

    #[test]
    fn zoom_fills_the_tab_with_the_focused_tile_and_gives_it_back() {
        let mut t = Tab::new(s(0));
        t.split(Some(Axis::Row), s(1));
        assert_eq!(t.rects().len(), 2);
        t.toggle_zoom();
        assert_eq!(t.rects(), vec![(1, WHOLE)]);
        t.toggle_zoom();
        assert_eq!(t.rects().len(), 2);
    }

    #[test]
    fn views_that_follow_the_focus_show_the_last_session_focused_unless_pinned() {
        let mut t = Tab::new(s(0));
        t.split(Some(Axis::Row), s(1));
        t.split(Some(Axis::Col), ViewKind::Review { session: SessionKey(1), pinned: false });
        t.set_focus(Focus::Tile(0));
        assert_eq!(t.kind(2), Some(&ViewKind::Review { session: SessionKey(0), pinned: false }));
        t.set_focus(Focus::Tile(2));
        assert_eq!(t.pin(), Ok(()));
        assert_eq!(t.kind(2), Some(&ViewKind::Review { session: SessionKey(0), pinned: true }));
        t.set_focus(Focus::Tile(1));
        assert_eq!(t.kind(2), Some(&ViewKind::Review { session: SessionKey(0), pinned: true }), "a pinned view stays");
        t.set_focus(Focus::Tile(1));
        assert_eq!(t.pin(), Err("only a review, plan or files view can be pinned"));
    }

    #[test]
    fn sessions_of_a_tab_are_its_sessions_and_pinned_views_sessions() {
        let mut t = Tab::new(s(0));
        t.split(Some(Axis::Row), s(1));
        t.split(Some(Axis::Col), ViewKind::Review { session: SessionKey(2), pinned: false });
        assert_eq!(t.sessions(), vec![SessionKey(0), SessionKey(1)]);
        t.set_focus(Focus::Tile(2));
        assert_eq!(t.pin(), Ok(()));
        assert_eq!(t.sessions(), vec![SessionKey(0), SessionKey(1)], "a pinned view's session is listed once");
    }

    fn widths(t: &Tab) -> Vec<f32> {
        let mut cols: Vec<(f32, f32)> = t.rects().iter().filter(|(_, r)| r.y < EPS).map(|(_, r)| (r.x, r.w)).collect();
        cols.sort_by(|a, b| a.0.total_cmp(&b.0));
        cols.into_iter().map(|c| c.1).collect()
    }

    #[test]
    fn fit_equalizes_the_top_level_columns() {
        let mut t = Tab::new(s(0));
        assert_eq!(t.columns(), 1);
        for n in 1..5u64 {
            t.fit(s(n));
            let w = widths(&t);
            assert_eq!(w.len() as u64, n + 1);
            assert!(w.iter().all(|w| (w - 1.0 / (n + 1) as f32).abs() < 1e-4), "{n}: {w:?}");
            assert_eq!(t.columns() as u64, n + 1);
            assert_eq!(t.focused_tile(), Some(n as usize), "the new tile takes the focus");
        }
    }

    #[test]
    fn fit_keeps_the_stacks_inside_a_column_and_clears_the_zoom() {
        let mut t = Tab::new(s(0));
        t.split(Some(Axis::Row), s(1));
        t.split(Some(Axis::Col), s(2));
        assert_eq!(shape(&t.root), "row(0,col(1,2))");
        t.toggle_zoom();
        assert!(t.zoom.is_some());
        t.fit(s(3));
        assert_eq!(t.zoom, None);
        assert_eq!(shape(&t.root), "row(0,row(col(1,2),3))");
        assert_eq!(t.columns(), 3);
        let w = widths(&t);
        assert!(w.iter().all(|w| (w - 1.0 / 3.0).abs() < 1e-4), "{w:?}");
        let mut lone_stack = Tab::new(s(0));
        lone_stack.split(Some(Axis::Col), s(1));
        assert_eq!(lone_stack.columns(), 1, "a stack is one column");
    }

    #[test]
    fn focusing_another_tile_ends_the_zoom_and_the_last_focused_tile_is_kept() {
        let mut t = Tab::new(s(0));
        t.split(Some(Axis::Row), s(1));
        t.toggle_zoom();
        assert_eq!(t.zoom, Some(1));
        t.set_focus(Focus::Tile(1));
        assert_eq!(t.zoom, Some(1), "the zoomed tile keeps its zoom");
        t.set_focus(Focus::Tile(0));
        assert_eq!(t.zoom, None);
        t.toggle_bar(Side::Left, ViewKind::Agents);
        t.set_focus(Focus::Bar(Side::Left));
        assert_eq!((t.focused_tile(), t.last_focused_tile), (None, Some(0)));
        t.set_focus(Focus::Tile(1));
        t.set_focus(Focus::Bar(Side::Left));
        assert_eq!(t.last_focused_tile, Some(1), "a bar's focus leaves the last tile alone");
        t.set_focus(Focus::Tile(1));
        assert_eq!(t.close_tile(), Ok(()));
        assert_eq!(t.last_focused_tile, Some(0), "closing repairs it to the tile that took the focus");
    }

    #[test]
    fn adopting_a_hidden_left_bar_moves_the_focus_to_a_tile() {
        let mut t = Tab::new(s(0));
        t.toggle_bar(Side::Left, ViewKind::Agents);
        t.set_focus(Focus::Bar(Side::Left));
        t.adopt_left(None, false);
        assert_eq!(t.focus, Focus::Tile(0));
    }

    #[test]
    fn a_bar_is_shown_or_hidden_and_keeps_its_views() {
        let mut t = Tab::new(s(0));
        t.toggle_bar(Side::Right, ViewKind::Agents);
        assert!(t.right_on);
        t.set_focus(Focus::Bar(Side::Right));
        assert_eq!(t.focus, Focus::Bar(Side::Right));
        t.toggle_bar(Side::Right, ViewKind::Agents);
        assert!(!t.right_on && t.right.is_some());
        assert_eq!(t.focus, Focus::Tile(0), "a hidden bar drops the focus");
    }
}
