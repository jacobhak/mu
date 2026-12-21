//! A window as it was left: its tabs, each tab's tiles with the view in them, its bars and focus, the sessions by
//! their agent and file, and the window's place. `windows.json` (`Home::windows_file`) lists every window open at
//! quit, each with its profile and one of these; a window that closes is parked as its profile's
//! `<profile home>/gui/workspace.json`, which the next window on that profile picks up. `shell::restore` turns one
//! back into tabs. It is JSON: nobody edits it (named layouts, in `layouts.toml`, are the hand-edited kind).
use crate::layouts::LayoutNode;
use crate::tiling::{BarMode, Side};
use mu_common::paths::Home;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Workspace {
    #[serde(default)]
    pub active: usize,
    #[serde(default)]
    pub window: Option<WindowState>,
    /// The left bar, which every tab shows alike. Older files kept one per tab (`SavedTab::left`).
    #[serde(default)]
    pub left: Option<SavedBar>,
    #[serde(default)]
    pub tabs: Vec<SavedTab>,
    /// Where each agent's session lives: a dead agent is started again on its file, in its directory.
    #[serde(default)]
    pub sessions: BTreeMap<String, SavedSession>,
    /// The agent list's projects folded away, and those whose "Show more" is open.
    #[serde(default)]
    pub agents: SavedAgents,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedAgents {
    #[serde(default)]
    pub folded: Vec<String>,
    #[serde(default)]
    pub more: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedSession {
    pub file: PathBuf,
    pub cwd: PathBuf,
    /// How to open an agent on another machine again; `file` is then the row's path, which is not read.
    #[serde(default)]
    pub attach: Option<SavedAttach>,
}

/// What `mu --attach` is started with for an agent of a remote, as its list row gave it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedAttach {
    pub command: String,
    #[serde(default)]
    pub helper: Option<String>,
    #[serde(default)]
    pub state_key: Option<String>,
    /// The remote's name, which the tile's header shows.
    #[serde(default)]
    pub host: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Windowed,
    Maximized,
    Fullscreen,
}

/// Where the window was, in points: with `Maximized` and `Fullscreen` the rectangle is the one to restore to.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowState {
    pub mode: Mode,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SavedFocus {
    /// The `n`th tile kept in `root`.
    Tile {
        n: usize,
    },
    Bar {
        side: Side,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedBar {
    pub on: bool,
    pub mode: BarMode,
    pub selected: usize,
    pub views: Vec<LayoutNode>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedTab {
    #[serde(default)]
    pub name: Option<String>,
    /// The tiles that show something saved; `None` for a tab of drafts alone, which comes back as a new tab.
    #[serde(default)]
    pub root: Option<LayoutNode>,
    /// Only read, from files written before the left bar was the window's.
    #[serde(default, skip_serializing)]
    pub left: Option<SavedBar>,
    #[serde(default)]
    pub right: Option<SavedBar>,
    #[serde(default)]
    pub focus: Option<SavedFocus>,
    /// The `n`th tile kept in `root`.
    #[serde(default)]
    pub zoom: Option<usize>,
}

pub fn path(home: &Home) -> PathBuf {
    home.profile_home().join("gui").join("workspace.json")
}

impl Workspace {
    /// Reads the file: before the window exists, or off the UI thread. A missing file holds nothing. A file that
    /// cannot be read is moved aside, so that the next save does not overwrite it, and the error says where.
    pub fn load(home: &Home) -> Result<Option<Workspace>, String> {
        crate::guard::blocking("reading the workspace file");
        let path = path(home);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("The window's last layout could not be read ({}): {e}", path.display())),
        };
        match serde_json::from_str::<Workspace>(&text) {
            Ok(w) => Ok(Some(w).filter(|w| !w.tabs.is_empty())),
            Err(e) => Err(format!("The window's last layout could not be read ({e}); {}", set_aside(&path))),
        }
    }

    /// The parked layout of `home`'s profile, which a window picks up once: read, and its file removed, so that
    /// the next window opens on a new tab. Off the UI thread.
    pub fn take(home: &Home) -> Result<Option<Workspace>, String> {
        let found = Self::load(home)?;
        if found.is_some() {
            Self::clear(&path(home)).map_err(|e| format!("The parked layout could not be removed: {e}"))?;
        }
        Ok(found)
    }

    /// Removes the file at `path`; a file that is not there is already removed. Off the UI thread.
    pub fn clear(path: &Path) -> std::io::Result<()> {
        crate::guard::blocking("removing the workspace file");
        // gate: allow(destructive-without-confirmed) removes the app's own parked layout once it is picked up
        match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// Writes the file to `path`; the caller runs it off the UI thread.
    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        crate::guard::blocking("writing the workspace file");
        write_json(path, self)
    }

    /// What is left of the layout once the tiles that show an agent of `shown` are taken out (they are open in
    /// another window): the tabs that held only those go, focus and zoom follow the tiles that stay. `None` when no
    /// tab keeps a tile.
    pub fn without_agents(mut self, shown: &BTreeSet<String>) -> Option<Workspace> {
        if shown.is_empty() {
            return Some(self);
        }
        self.sessions.retain(|id, _| !shown.contains(id));
        let mut kept: Vec<bool> = Vec::new();
        for tab in &mut self.tabs {
            let mut moved = Vec::new();
            let had = tab.root.is_some();
            tab.root = tab.root.take().and_then(|root| prune(root, shown, &mut moved, &mut 0));
            let to = |n: usize| moved.get(n).copied().flatten();
            tab.focus = match tab.focus {
                Some(SavedFocus::Tile { n }) => to(n).map(|n| SavedFocus::Tile { n }),
                other => other,
            };
            tab.zoom = tab.zoom.and_then(to);
            for bar in [&mut tab.left, &mut tab.right].into_iter().flatten() {
                bar.views.retain(|v| !names_agent(v, shown));
            }
            kept.push(tab.root.is_some() || !had);
        }
        if let Some(bar) = &mut self.left {
            bar.views.retain(|v| !names_agent(v, shown));
        }
        self.active = kept.iter().take(self.active).filter(|k| **k).count();
        let mut at = 0;
        self.tabs.retain(|_| {
            at += 1;
            kept[at - 1]
        });
        self.tabs.iter().any(|t| t.root.is_some()).then_some(self)
    }
}

/// The leaves of `node` that do not name an agent of `shown`; `moved[n]` is where the `n`th leaf of the tree went
/// among them, `None` for one that went. `seen` counts the new leaves.
fn prune(
    node: LayoutNode,
    shown: &BTreeSet<String>,
    moved: &mut Vec<Option<usize>>,
    seen: &mut usize,
) -> Option<LayoutNode> {
    match node {
        LayoutNode::Split { axis, ratio, a, b } => {
            let a = prune(*a, shown, moved, seen);
            let b = prune(*b, shown, moved, seen);
            match (a, b) {
                (Some(a), Some(b)) => Some(LayoutNode::Split { axis, ratio, a: Box::new(a), b: Box::new(b) }),
                (a, b) => a.or(b),
            }
        }
        leaf if names_agent(&leaf, shown) => {
            moved.push(None);
            None
        }
        leaf => {
            moved.push(Some(*seen));
            *seen += 1;
            Some(leaf)
        }
    }
}

/// Whether a view is of an agent in `agents`.
fn names_agent(node: &LayoutNode, agents: &BTreeSet<String>) -> bool {
    match node {
        LayoutNode::Session { agent }
        | LayoutNode::Memory { agent }
        | LayoutNode::SubagentTranscript { agent, .. }
        | LayoutNode::ToolOutput { agent, .. } => agents.contains(agent),
        LayoutNode::Review { agent: Some(agent), .. }
        | LayoutNode::Plan { agent: Some(agent), .. }
        | LayoutNode::Files { agent: Some(agent), .. } => agents.contains(agent),
        _ => false,
    }
}

fn write_json(path: &Path, value: &impl Serialize) -> std::io::Result<()> {
    crate::guard::blocking("writing a layout file");
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_vec(value).map_err(std::io::Error::other)?;
    mu_common::fs::write_atomic(path, &text)
}

/// Moves an unreadable file aside, so that the next save does not overwrite it: what the error says of where it went.
fn set_aside(path: &Path) -> String {
    crate::guard::blocking("moving a layout file aside");
    let aside = path.with_extension("json.unreadable");
    // gate: allow(destructive-without-confirmed) keeps the app's own unreadable layout file aside, deleting nothing
    match std::fs::rename(path, &aside) {
        Ok(()) => format!("kept as {}", aside.display()),
        Err(re) => format!("and it could not be moved aside: {re}"),
    }
}

/// The version of `windows.json` this build writes. Older files (no version, or a lower one) read as they are; a
/// higher one was written by a newer mu and is not guessed at.
pub const WINDOWS_VERSION: u32 = 1;

/// One window of `windows.json`: the profile it runs under (`None`: the default) and its layout.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedWindow {
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default)]
    pub workspace: Workspace,
}

/// `windows.json`: every main window open at quit, in the order they opened, and which one was in front.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OpenWindows {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub front: usize,
    #[serde(default)]
    pub windows: Vec<SavedWindow>,
    /// With no window open (the last one closed and the app stayed): the profile it was on, `""` for the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_profile: Option<String>,
}

impl OpenWindows {
    pub fn new(front: usize, windows: Vec<SavedWindow>) -> Self {
        Self { version: WINDOWS_VERSION, front, windows, last_profile: None }
    }

    /// The same file saying the last window closed on `profile` (`Some(None)`: the default profile).
    pub fn with_last(mut self, profile: Option<Option<String>>) -> Self {
        self.last_profile = profile.map(Option::unwrap_or_default);
        self
    }

    /// The profile the last window was on, when the file lists none: `Some(None)` is the default profile.
    pub fn last(&self) -> Option<Option<String>> {
        self.last_profile.as_ref().map(|p| Some(p.clone()).filter(|p| !p.is_empty()))
    }

    /// Reads the file: before the first window exists. A missing file, or one that lists no window and no last
    /// profile, holds nothing.
    /// A file that cannot be read, or that a newer mu wrote, is moved aside, and the error says where.
    pub fn load(home: &Home) -> Result<Option<OpenWindows>, String> {
        crate::guard::blocking("reading the windows file");
        let path = home.windows_file();
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("The open windows could not be read ({}): {e}", path.display())),
        };
        #[derive(Deserialize)]
        struct Probe {
            #[serde(default)]
            version: u32,
        }
        let unreadable = |why: String| format!("The open windows could not be read ({why}); {}", set_aside(&path));
        match serde_json::from_str::<Probe>(&text) {
            Ok(p) if p.version > WINDOWS_VERSION => {
                return Err(unreadable(format!("written by a newer mu, version {}", p.version)));
            }
            Ok(_) => {}
            Err(e) => return Err(unreadable(e.to_string())),
        }
        match serde_json::from_str::<OpenWindows>(&text) {
            Ok(w) => Ok(Some(w).filter(|w| !w.windows.is_empty() || w.last_profile.is_some())),
            Err(e) => Err(unreadable(e.to_string())),
        }
    }

    /// Writes the file to `path`; the caller runs it off the UI thread.
    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        crate::guard::blocking("writing the windows file");
        write_json(path, self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_workspace_round_trips_through_json() {
        let ws = Workspace {
            active: 1,
            window: Some(WindowState { mode: Mode::Maximized, x: 10.0, y: 20.0, w: 900.0, h: 700.0 }),
            left: Some(SavedBar { on: true, mode: BarMode::Tabbed, selected: 0, views: vec![LayoutNode::Agents] }),
            tabs: vec![SavedTab {
                name: Some("work".into()),
                root: Some(LayoutNode::Split {
                    axis: crate::tiling::Axis::Row,
                    ratio: 0.4,
                    a: Box::new(LayoutNode::Session { agent: "a1".into() }),
                    b: Box::new(LayoutNode::Review { pinned: false, agent: None }),
                }),
                left: None,
                right: None,
                focus: Some(SavedFocus::Tile { n: 1 }),
                zoom: Some(0),
            }],
            sessions: BTreeMap::from([
                ("a1".into(), SavedSession { file: "/s/a1.jsonl".into(), cwd: "/w".into(), attach: None }),
                (
                    "dev-vm/r1".into(),
                    SavedSession {
                        file: "/r/r1.jsonl".into(),
                        cwd: "/srv/w".into(),
                        attach: Some(SavedAttach {
                            command: "mu remote connect dev-vm r1".into(),
                            helper: Some("mu remote helper".into()),
                            state_key: Some("/k/r1".into()),
                            host: Some("dev-vm".into()),
                        }),
                    },
                ),
            ]),
            agents: SavedAgents { folded: vec!["~/a".into()], more: vec!["~/b".into()] },
        };
        let text = serde_json::to_string(&ws).unwrap();
        assert_eq!(serde_json::from_str::<Workspace>(&text).unwrap(), ws);
    }

    fn tab(root: LayoutNode) -> SavedTab {
        SavedTab { name: None, root: Some(root), left: None, right: None, focus: None, zoom: None }
    }

    fn session(agent: &str) -> LayoutNode {
        LayoutNode::Session { agent: agent.into() }
    }

    fn split(a: LayoutNode, b: LayoutNode) -> LayoutNode {
        LayoutNode::Split { axis: crate::tiling::Axis::Row, ratio: 0.5, a: Box::new(a), b: Box::new(b) }
    }

    fn windows_file(text: &str) -> (mu_testutil::TempDir, Home) {
        let dir = mu_testutil::tmp();
        let home = Home::at(dir.path());
        std::fs::create_dir_all(home.windows_file().parent().unwrap()).unwrap();
        std::fs::write(home.windows_file(), text).unwrap();
        (dir, home)
    }

    #[test]
    fn the_open_windows_round_trip_through_their_file() {
        let dir = mu_testutil::tmp();
        let home = Home::at(dir.path());
        let window = |profile: Option<&str>, agent: &str| SavedWindow {
            profile: profile.map(str::to_string),
            workspace: Workspace {
                window: Some(WindowState { mode: Mode::Windowed, x: 1.0, y: 2.0, w: 800.0, h: 600.0 }),
                tabs: vec![tab(session(agent))],
                ..Workspace::default()
            },
        };
        let open = OpenWindows::new(1, vec![window(None, "a1"), window(Some("work"), "b1")]);
        open.save_to(&home.windows_file()).unwrap();
        assert_eq!(OpenWindows::load(&home).unwrap(), Some(open));
    }

    #[test]
    fn the_profile_of_the_last_window_survives_a_file_that_lists_none() {
        let dir = mu_testutil::tmp();
        let home = Home::at(dir.path());
        for last in [Some(Some("work".to_string())), Some(None)] {
            let file = OpenWindows::new(0, Vec::new()).with_last(last.clone());
            file.save_to(&home.windows_file()).unwrap();
            let read = OpenWindows::load(&home).unwrap().expect("the profile is kept");
            assert_eq!((read.windows.len(), read.last()), (0, last));
        }
        assert_eq!(OpenWindows::new(0, Vec::new()).last(), None);
    }

    #[test]
    fn no_file_and_no_windows_hold_nothing() {
        let dir = mu_testutil::tmp();
        let home = Home::at(dir.path());
        assert_eq!(OpenWindows::load(&home), Ok(None));
        OpenWindows::new(0, Vec::new()).save_to(&home.windows_file()).unwrap();
        assert_eq!(OpenWindows::load(&home), Ok(None));
    }

    #[test]
    fn a_file_with_no_version_is_older_and_still_reads() {
        let (_dir, home) = windows_file(r#"{"windows":[{"workspace":{"tabs":[{"root":null}]}}]}"#);
        let open = OpenWindows::load(&home).unwrap().expect("a window");
        assert_eq!((open.windows.len(), open.windows[0].profile.clone(), open.front), (1, None, 0));
    }

    #[test]
    fn a_file_of_a_newer_version_is_moved_aside_not_read() {
        let (_dir, home) = windows_file(r#"{"version":2,"windows":[{"profile":"x","shape":"new"}]}"#);
        let why = OpenWindows::load(&home).unwrap_err();
        assert!(why.contains("newer mu") && why.contains("windows.json.unreadable"), "{why}");
        assert!(!home.windows_file().exists());
        assert!(home.windows_file().with_extension("json.unreadable").exists());
    }

    #[test]
    fn a_file_that_is_not_json_is_moved_aside() {
        let (_dir, home) = windows_file("{not json");
        assert!(OpenWindows::load(&home).is_err());
        assert!(home.windows_file().with_extension("json.unreadable").exists());
    }

    #[test]
    fn a_parked_layout_is_taken_once() {
        let dir = mu_testutil::tmp();
        let home = Home::at(dir.path());
        let ws = Workspace { tabs: vec![tab(session("a1"))], ..Workspace::default() };
        ws.save_to(&path(&home)).unwrap();
        assert_eq!(Workspace::take(&home), Ok(Some(ws)));
        assert_eq!(Workspace::take(&home), Ok(None));
    }

    #[test]
    fn leaving_out_shown_agents_drops_their_tiles_and_moves_focus_and_zoom_with_the_rest() {
        let ws = Workspace {
            active: 1,
            tabs: vec![
                SavedTab {
                    focus: Some(SavedFocus::Tile { n: 2 }),
                    zoom: Some(1),
                    ..tab(split(session("a"), split(session("b"), session("c"))))
                },
                tab(session("a")),
                tab(LayoutNode::Agents),
            ],
            sessions: BTreeMap::from([
                ("a".into(), SavedSession { file: "/a".into(), cwd: "/".into(), attach: None }),
                ("b".into(), SavedSession { file: "/b".into(), cwd: "/".into(), attach: None }),
            ]),
            ..Workspace::default()
        };
        let shown = BTreeSet::from(["a".to_string()]);
        let left = ws.without_agents(&shown).expect("tiles are left");
        assert_eq!(left.tabs.len(), 2, "the tab of only `a` goes");
        assert_eq!(left.tabs[0].root, Some(split(session("b"), session("c"))));
        assert_eq!(left.tabs[0].focus, Some(SavedFocus::Tile { n: 1 }), "`c` was the third tile, now the second");
        assert_eq!(left.tabs[0].zoom, Some(0), "`b` was the second, now the first");
        assert_eq!(left.active, 1, "the active tab went, the one after it is active");
        assert_eq!(left.sessions.keys().collect::<Vec<_>>(), ["b"]);
    }

    #[test]
    fn leaving_out_every_tile_leaves_no_layout() {
        let ws = Workspace { tabs: vec![tab(session("a"))], ..Workspace::default() };
        assert_eq!(ws.without_agents(&BTreeSet::from(["a".to_string()])), None);
    }

    #[test]
    fn a_workspace_saved_with_a_left_bar_per_tab_still_reads_it() {
        let old = r#"{"tabs":[{"root":null,"left":{"on":true,"mode":"stacked","selected":0,"views":[]}}]}"#;
        let ws = serde_json::from_str::<Workspace>(old).unwrap();
        assert_eq!((ws.left, ws.tabs[0].left.as_ref().map(|b| b.on)), (None, Some(true)));
    }

    #[test]
    fn a_workspace_saved_before_remote_tiles_still_loads() {
        let old = r#"{"sessions":{"a1":{"file":"/s/a1.jsonl","cwd":"/w"}},"tabs":[{"root":null}]}"#;
        let ws = serde_json::from_str::<Workspace>(old).unwrap();
        assert_eq!(ws.sessions["a1"].attach, None);
    }
}
