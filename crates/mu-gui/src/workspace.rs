//! The window as it was left (`<profile home>/gui/workspace.json`): its tabs, each tab's tiles with the view in them,
//! its bars and focus, the sessions by their agent and file, and the window's place. The app writes it as these
//! change and reads it once at start; `shell::restore` turns it back into tabs. It is JSON: nobody edits it (named
//! layouts, in `layouts.toml`, are the hand-edited kind).
use crate::layouts::LayoutNode;
use crate::tiling::{BarMode, Side};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

/// Set once the app quits: its agents are stopped and its tiles go with them, and what that leaves is not what the
/// user left, so nothing is written after it.
static FROZEN: AtomicBool = AtomicBool::new(false);

// Quits run in tests, which leave it unfrozen: the freeze is not called there.
#[cfg(not(test))]
pub fn freeze() {
    FROZEN.store(true, Ordering::SeqCst);
}

pub fn frozen() -> bool {
    FROZEN.load(Ordering::SeqCst)
}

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

pub fn path() -> PathBuf {
    mu_common::paths::profile_home().join("gui").join("workspace.json")
}

impl Workspace {
    /// Reads the file: before the window exists, or off the UI thread. A missing file holds nothing. A file that
    /// cannot be read is moved aside, so that the next save does not overwrite it, and the error says where.
    pub fn load() -> Result<Option<Workspace>, String> {
        crate::guard::blocking("reading the workspace file");
        let path = path();
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("The window's last layout could not be read ({}): {e}", path.display())),
        };
        match serde_json::from_str::<Workspace>(&text) {
            Ok(w) => Ok(Some(w).filter(|w| !w.tabs.is_empty())),
            Err(e) => {
                let aside = path.with_extension("json.unreadable");
                // gate: allow(destructive-without-confirmed) keeps the app's own unreadable layout file aside, deleting nothing
                let kept = match std::fs::rename(&path, &aside) {
                    Ok(()) => format!("kept as {}", aside.display()),
                    Err(re) => format!("and it could not be moved aside: {re}"),
                };
                Err(format!("The window's last layout could not be read ({e}); {kept}"))
            }
        }
    }

    /// Writes the file to `path`; the caller runs it off the UI thread.
    pub fn save_to(&self, path: &std::path::Path) -> std::io::Result<()> {
        crate::guard::blocking("writing the workspace file");
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = serde_json::to_vec(self).map_err(std::io::Error::other)?;
        mu_common::fs::write_atomic(path, &text)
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
                            command: "mu-remote attach dev-vm r1".into(),
                            helper: Some("mu-remote helper".into()),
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
