//! Named layouts on disk (`<profile home>/gui/layouts.toml`): a name maps to one tab's arrangement, its tile tree with
//! the view in each tile. A session is named by its agent's id, so a layout attaches to those agents again.

use crate::shell::{SessionKey, ViewKind};
use crate::tiling::{Axis, Node, TileId};
use mu_common::paths::Home;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

/// One node of a saved arrangement: a split, or a tile and the view in it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "node", rename_all = "snake_case")]
pub enum LayoutNode {
    Split {
        axis: Axis,
        ratio: f32,
        a: Box<LayoutNode>,
        b: Box<LayoutNode>,
    },
    Session {
        agent: String,
    },
    Agents,
    Jobs,
    Pr,
    PullRequests,
    /// `agent` is kept only for a pinned view: an unpinned one follows the focus.
    Review {
        #[serde(default)]
        pinned: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
    },
    Plan {
        #[serde(default)]
        pinned: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
    },
    Files {
        #[serde(default)]
        pinned: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<String>,
    },
    Memory {
        agent: String,
    },
    SubagentTranscript {
        agent: String,
        job: String,
    },
    ToolOutput {
        agent: String,
        block: u64,
    },
}

/// The arrangement of `root` as a layout. A tile with nothing to show (a session on an agent that is not attached)
/// is left out, and a split that loses a side keeps the other.
pub fn snapshot(
    root: &Node,
    tiles: &BTreeMap<TileId, ViewKind>,
    agent_of: &dyn Fn(SessionKey) -> Option<String>,
) -> Option<LayoutNode> {
    snapshot_ordered(root, tiles, agent_of).map(|(node, _)| node)
}

/// `snapshot`, with the ids of the tiles it kept, in the order `build` makes tiles from it: the tile `build` gives id
/// `n` is the `n`th of them.
pub fn snapshot_ordered(
    root: &Node,
    tiles: &BTreeMap<TileId, ViewKind>,
    agent_of: &dyn Fn(SessionKey) -> Option<String>,
) -> Option<(LayoutNode, Vec<TileId>)> {
    match root {
        Node::Leaf(id) => tiles.get(id).and_then(|k| leaf(k, agent_of)).map(|n| (n, vec![*id])),
        Node::Split { axis, ratio, a, b } => {
            match (snapshot_ordered(a, tiles, agent_of), snapshot_ordered(b, tiles, agent_of)) {
                (Some((a, mut kept)), Some((b, rest))) => {
                    kept.extend(rest);
                    Some((LayoutNode::Split { axis: *axis, ratio: *ratio, a: Box::new(a), b: Box::new(b) }, kept))
                }
                (x, y) => x.or(y),
            }
        }
    }
}

/// The node of one view (a tile's, or a bar's): `None` when it has nothing to show.
pub fn leaf(kind: &ViewKind, agent_of: &dyn Fn(SessionKey) -> Option<String>) -> Option<LayoutNode> {
    Some(match kind {
        ViewKind::Session(s) => LayoutNode::Session { agent: agent_of(*s)? },
        ViewKind::Agents => LayoutNode::Agents,
        ViewKind::Usage => return None,
        ViewKind::PullRequests => LayoutNode::PullRequests,
        ViewKind::Jobs { .. } => LayoutNode::Jobs,
        ViewKind::Pr { session } if *session == crate::shell::UNOWNED_PR => return None,
        ViewKind::Pr { .. } => LayoutNode::Pr,
        ViewKind::PrDiff { .. } => return None,
        ViewKind::Review { session, pinned } => {
            LayoutNode::Review { pinned: *pinned, agent: pinned_agent(*session, *pinned, agent_of)? }
        }
        ViewKind::Plan { session, pinned } => {
            LayoutNode::Plan { pinned: *pinned, agent: pinned_agent(*session, *pinned, agent_of)? }
        }
        ViewKind::Files { session, pinned } => {
            LayoutNode::Files { pinned: *pinned, agent: pinned_agent(*session, *pinned, agent_of)? }
        }
        ViewKind::Memory { session, .. } => LayoutNode::Memory { agent: agent_of(*session)? },
        ViewKind::SubagentTranscript { session, job } => {
            LayoutNode::SubagentTranscript { agent: agent_of(*session)?, job: job.clone() }
        }
        ViewKind::ToolOutput { session, block } => {
            LayoutNode::ToolOutput { agent: agent_of(*session)?, block: block.0 }
        }
    })
}

/// The agent a view names: a pinned view's own session, none for one that follows the focus. `None` when a pinned
/// view's session has no agent.
fn pinned_agent(
    session: SessionKey,
    pinned: bool,
    agent_of: &dyn Fn(SessionKey) -> Option<String>,
) -> Option<Option<String>> {
    if pinned { agent_of(session).map(Some) } else { Some(None) }
}

/// Builds the arrangement a layout names. `attach` gives the session of an agent, attaching it first when it is not
/// attached yet. Views that follow the focus take the last session built before them. Returns the root, the tiles
/// and the last session, or `None` when nothing is left to show.
pub fn build(
    node: &LayoutNode,
    attach: &mut dyn FnMut(&str) -> SessionKey,
) -> Option<(Node, BTreeMap<TileId, ViewKind>, Option<SessionKey>)> {
    let mut b = Builder { tiles: BTreeMap::new(), next: 0, last: None, attach };
    let root = b.node(node)?;
    Some((root, b.tiles, b.last))
}

/// The view a leaf node names, for a bar. `last` is the session the views that follow the focus take; the session the
/// node attaches is returned in its place when it names one.
pub fn build_view(
    node: &LayoutNode,
    last: Option<SessionKey>,
    attach: &mut dyn FnMut(&str) -> SessionKey,
) -> Option<(ViewKind, Option<SessionKey>)> {
    let mut b = Builder { tiles: BTreeMap::new(), next: 0, last, attach };
    let kind = b.kind(node)?;
    Some((kind, b.last))
}

struct Builder<'a> {
    tiles: BTreeMap<TileId, ViewKind>,
    next: TileId,
    last: Option<SessionKey>,
    attach: &'a mut dyn FnMut(&str) -> SessionKey,
}

impl Builder<'_> {
    fn node(&mut self, n: &LayoutNode) -> Option<Node> {
        if let LayoutNode::Split { axis, ratio, a, b } = n {
            return match (self.node(a), self.node(b)) {
                (Some(a), Some(b)) => Some(Node::Split { axis: *axis, ratio: *ratio, a: Box::new(a), b: Box::new(b) }),
                (x, y) => x.or(y),
            };
        }
        let kind = self.kind(n)?;
        let id = self.next;
        self.next += 1;
        self.tiles.insert(id, kind);
        Some(Node::Leaf(id))
    }

    fn kind(&mut self, n: &LayoutNode) -> Option<ViewKind> {
        Some(match n {
            LayoutNode::Split { .. } => return None,
            LayoutNode::Session { agent } => {
                let s = (self.attach)(agent);
                self.last = Some(s);
                ViewKind::Session(s)
            }
            LayoutNode::Agents => ViewKind::Agents,
            LayoutNode::PullRequests => ViewKind::PullRequests,
            LayoutNode::Jobs => ViewKind::Jobs { session: self.last? },
            LayoutNode::Pr => ViewKind::Pr { session: self.last? },
            LayoutNode::Review { pinned, agent } => {
                let session = self.follow_or(*pinned, agent.as_deref())?;
                ViewKind::Review { session, pinned: *pinned }
            }
            LayoutNode::Plan { pinned, agent } => {
                let session = self.follow_or(*pinned, agent.as_deref())?;
                ViewKind::Plan { session, pinned: *pinned }
            }
            LayoutNode::Files { pinned, agent } => {
                let session = self.follow_or(*pinned, agent.as_deref())?;
                ViewKind::Files { session, pinned: *pinned }
            }
            LayoutNode::Memory { agent } => ViewKind::Memory { session: (self.attach)(agent), file: None },
            LayoutNode::SubagentTranscript { agent, job } => {
                ViewKind::SubagentTranscript { session: (self.attach)(agent), job: job.clone() }
            }
            LayoutNode::ToolOutput { agent, block } => {
                ViewKind::ToolOutput { session: (self.attach)(agent), block: mu_front::block::BlockId(*block) }
            }
        })
    }

    /// The session of a pinned view (its agent), or the last session built for one that follows the focus.
    fn follow_or(&mut self, pinned: bool, agent: Option<&str>) -> Option<SessionKey> {
        match (pinned, agent) {
            (true, Some(agent)) => Some((self.attach)(agent)),
            _ => self.last,
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    layouts: BTreeMap<String, LayoutNode>,
}

/// The layouts file: `<profile home>/gui/layouts.toml`.
pub fn path(home: &Home) -> PathBuf {
    home.profile_home().join("gui").join("layouts.toml")
}

/// The layouts of a file. A missing or unreadable file holds none.
#[derive(Clone)]
pub struct Layouts {
    path: PathBuf,
    map: BTreeMap<String, LayoutNode>,
}

/// The saved layouts: none when there is no file, an error when it cannot be read or parsed (saving over it would
/// lose what it holds).
fn read_map(path: &Path) -> io::Result<BTreeMap<String, LayoutNode>> {
    // gate: allow(ui-thread-io) both callers assert guard::blocking before calling this
    match std::fs::read_to_string(path) {
        Ok(text) => toml::from_str::<File>(&text)
            .map(|f| f.layouts)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {e}", path.display()))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(io::Error::new(e.kind(), format!("{}: {e}", path.display()))),
    }
}

impl Layouts {
    /// Reads the layouts file: before the window exists, or off the UI thread.
    pub fn load(home: &Home) -> Self {
        Self::load_from(&path(home))
    }

    /// No layouts, with the default file as where they would be saved: a scene's.
    #[cfg(any(test, feature = "shots"))]
    pub fn empty() -> Self {
        Self { path: path(&Home::from_env()), map: BTreeMap::new() }
    }

    pub fn load_from(path: &Path) -> Self {
        crate::guard::blocking("reading the layouts file");
        // An unreadable file lists no layouts here; saving reads it again and refuses with the reason.
        let map = read_map(path).unwrap_or_else(|_| BTreeMap::new());
        Self { path: path.to_path_buf(), map }
    }

    pub fn names(&self) -> Vec<&str> {
        self.map.keys().map(String::as_str).collect()
    }

    pub fn get(&self, name: &str) -> Option<&LayoutNode> {
        self.map.get(name)
    }

    /// Saves `tree` under `name`, replacing a layout of that name. The file is read again first, as another window
    /// may have saved since.
    #[cfg(test)]
    pub fn save_as(&mut self, name: &str, tree: LayoutNode) -> io::Result<()> {
        *self = self.saved(name, tree)?;
        Ok(())
    }

    /// The layouts with `tree` saved under `name`, as the file holds them after the write. Reads and writes the file:
    /// the caller runs it off the UI thread, on a copy of the layouts.
    pub fn saved(&self, name: &str, tree: LayoutNode) -> io::Result<Layouts> {
        crate::guard::blocking("writing the layouts file");
        let mut file = File { layouts: read_map(&self.path)? };
        file.layouts.insert(name.to_string(), tree);
        let text = toml::to_string(&file).map_err(io::Error::other)?;
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        mu_common::fs::write_atomic(&self.path, text.as_bytes())?;
        Ok(Layouts { path: self.path.clone(), map: file.layouts })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tiling::Tab;

    fn split(a: LayoutNode, b: LayoutNode) -> LayoutNode {
        LayoutNode::Split { axis: Axis::Row, ratio: 0.4, a: Box::new(a), b: Box::new(b) }
    }

    fn session(agent: &str) -> LayoutNode {
        LayoutNode::Session { agent: agent.into() }
    }

    #[test]
    fn a_layout_round_trips_through_the_file() {
        let dir = mu_testutil::tmp();
        let path = dir.path().join("gui").join("layouts.toml");
        let tree = split(session("a1"), LayoutNode::Review { pinned: true, agent: Some("b2".into()) });
        let mut l = Layouts::load_from(&path);
        assert!(l.names().is_empty(), "a missing file holds no layouts");
        l.save_as("work", tree.clone()).unwrap();
        l.save_as("reading", LayoutNode::Agents).unwrap();
        let back = Layouts::load_from(&path);
        assert_eq!(back.names(), ["reading", "work"]);
        assert_eq!(back.get("work"), Some(&tree));
        assert_eq!(back.get("reading"), Some(&LayoutNode::Agents));
    }

    #[test]
    fn saving_under_an_existing_name_replaces_it_and_keeps_the_others() {
        let dir = mu_testutil::tmp();
        let path = dir.path().join("layouts.toml");
        let mut l = Layouts::load_from(&path);
        l.save_as("work", session("a")).unwrap();
        l.save_as("other", session("b")).unwrap();
        l.save_as("work", session("c")).unwrap();
        let back = Layouts::load_from(&path);
        assert_eq!(back.names(), ["other", "work"]);
        assert_eq!(back.get("work"), Some(&session("c")));
    }

    #[test]
    fn a_saved_file_is_readable_toml_with_the_tree_in_it() {
        let dir = mu_testutil::tmp();
        let path = dir.path().join("layouts.toml");
        let mut l = Layouts::load_from(&path);
        l.save_as("work", split(session("a1"), LayoutNode::Jobs)).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("node = \"split\"") && text.contains("agent = \"a1\""), "{text}");
        let unreadable = dir.path().join("bad.toml");
        std::fs::write(&unreadable, "not = [toml").unwrap();
        assert!(Layouts::load_from(&unreadable).names().is_empty(), "an unreadable file holds no layouts");
    }

    #[test]
    fn saving_over_an_unreadable_file_is_refused_and_leaves_it_alone() {
        let dir = mu_testutil::tmp();
        let path = dir.path().join("layouts.toml");
        std::fs::write(&path, "not = [toml").unwrap();
        let Err(err) = Layouts::load_from(&path).saved("work", LayoutNode::Agents) else {
            panic!("saved over a bad file")
        };
        assert!(err.to_string().contains("layouts.toml"), "{err}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "not = [toml");
    }

    #[test]
    fn snapshot_leaves_out_tiles_on_unattached_agents_and_keeps_the_rest_of_the_split() {
        let mut tab = Tab::new(ViewKind::Session(SessionKey(0)));
        tab.split(Some(Axis::Row), ViewKind::Session(SessionKey(1)));
        tab.split(Some(Axis::Col), ViewKind::Review { session: SessionKey(1), pinned: true });
        let agent_of = |k: SessionKey| (k.0 == 0).then(|| "a".to_string());
        let got = snapshot(&tab.root, &tab.tiles, &agent_of);
        assert_eq!(got, Some(session("a")), "the split keeps the one side with a tile");
        let agent_of = |k: SessionKey| Some(format!("agent-{}", k.0));
        let got = snapshot(&tab.root, &tab.tiles, &agent_of).unwrap();
        assert_eq!(
            got,
            LayoutNode::Split {
                axis: Axis::Row,
                ratio: 0.5,
                a: Box::new(session("agent-0")),
                b: Box::new(LayoutNode::Split {
                    axis: Axis::Col,
                    ratio: 0.5,
                    a: Box::new(session("agent-1")),
                    b: Box::new(LayoutNode::Review { pinned: true, agent: Some("agent-1".into()) }),
                }),
            }
        );
    }

    #[test]
    fn build_attaches_each_agent_once_and_follows_the_focus_with_the_last_session() {
        let tree = split(session("a"), split(LayoutNode::Plan { pinned: false, agent: None }, session("b")));
        let mut seen = Vec::new();
        let mut attach = |id: &str| {
            seen.push(id.to_string());
            SessionKey(seen.len() as u64 - 1)
        };
        let (root, tiles, last) = build(&tree, &mut attach).unwrap();
        assert_eq!(seen, ["a", "b"]);
        assert_eq!(last, Some(SessionKey(1)));
        assert_eq!(root.leaves(), [0, 1, 2]);
        assert_eq!(tiles.get(&1), Some(&ViewKind::Plan { session: SessionKey(0), pinned: false }));
    }

    #[test]
    fn a_layout_with_nothing_to_show_builds_nothing() {
        let mut attach = |_: &str| SessionKey(0);
        assert!(build(&LayoutNode::Jobs, &mut attach).is_none(), "jobs need a session to follow");
    }
}
