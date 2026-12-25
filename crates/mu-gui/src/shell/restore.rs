//! The workspace: the window's tabs as data (`workspace.rs`), handed to the window registry as they change (which
//! writes `windows.json`), and tabs built back from it. A session comes back by its agent when that still runs, else
//! by an agent started on its session file.
use super::*;
use crate::tiling::Focus;
use crate::workspace::{Mode, SavedAgents, SavedBar, SavedFocus, SavedSession, SavedTab, WindowState, Workspace};
use gpui::WindowBounds;
use mu_base::lifecycle::{Group, Observation, Refusal, SessionRow};
use std::cell::RefCell;
use std::collections::HashSet;

/// How long a started agent is waited for before the workspace is recorded without it.
const STARTING_WAIT: Duration = Duration::from_secs(30);

impl Shell {
    pub fn persist_workspace_on(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.persist = true;
        // An untouched draft may never trigger another layout change.
        self.persist_workspace(window, cx);
    }

    /// The tabs, the sessions and the window as they are now. A tile with no agent to name (a draft) is left out.
    pub(super) fn workspace_snapshot(&self, window: &Window, cx: &App) -> Workspace {
        let files = RefCell::new(BTreeMap::new());
        let agent_of = |k: SessionKey| -> Option<String> {
            // A tile on a remote's agent is named by its list row, and saved with how to attach to it again.
            let v = self.sessions.get(&k)?.read(cx);
            if let Some(target) = v.target()
                && let Some(saved) = target.saved()
            {
                let id = target.row_key();
                files.borrow_mut().insert(id.clone(), saved.clone());
                return Some(id);
            }
            if let Some((file, cwd)) = v.read_session() {
                let id = v.session_id()?;
                files.borrow_mut().insert(id.clone(), SavedSession { file, cwd, attach: None });
                return Some(id);
            }
            let id = v.agent_id()?.to_string();
            let file = v.agent().status.session_path.clone()?;
            let cwd = v.cwd().to_path_buf();
            files.borrow_mut().insert(id.clone(), SavedSession { file: file.into(), cwd, attach: None });
            Some(id)
        };
        let tabs = self
            .tabs
            .iter()
            .map(|tab| {
                let (root, kept) = match layouts::snapshot_ordered(&tab.root, &tab.tiles, &agent_of) {
                    Some((node, kept)) => (Some(node), kept),
                    None => (None, Vec::new()),
                };
                let ordinal = |id: TileId| kept.iter().position(|k| *k == id);
                SavedTab {
                    name: tab.name.clone(),
                    root,
                    left: None,
                    right: bar_of(&tab.right, tab.right_on, &agent_of),
                    focus: match tab.focus {
                        Focus::Tile(id) => ordinal(id).map(|n| SavedFocus::Tile { n }),
                        Focus::Bar(side) => Some(SavedFocus::Bar { side }),
                    },
                    zoom: tab.zoom.and_then(ordinal),
                }
            })
            .collect();
        let (mode, b) = match window.window_bounds() {
            WindowBounds::Windowed(b) => (Mode::Windowed, b),
            WindowBounds::Maximized(b) => (Mode::Maximized, b),
            WindowBounds::Fullscreen(b) => (Mode::Fullscreen, b),
        };
        let window = WindowState {
            mode,
            x: f32::from(b.origin.x),
            y: f32::from(b.origin.y),
            w: f32::from(b.size.width),
            h: f32::from(b.size.height),
        };
        let agents = SavedAgents {
            folded: self.agent_shape.folded.iter().cloned().collect(),
            more: self.agent_shape.more.iter().cloned().collect(),
        };
        let left = self.tabs.get(self.active).and_then(|t| bar_of(&t.left, t.left_on, &agent_of));
        Workspace { active: self.active, window: Some(window), left, tabs, sessions: files.into_inner(), agents }
    }

    /// Hands the workspace to the window registry when it differs from the last one.
    pub(super) fn persist_workspace(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.persist || self.tabs.is_empty() {
            return;
        }
        // A restored session whose agent has not said its file yet would be left out: wait for it.
        let sessions = &self.sessions;
        self.starting.retain(|k, since| {
            since.elapsed() < STARTING_WAIT
                && sessions.get(k).is_some_and(|v| {
                    let v = v.read(cx);
                    // A read session names its file before its agent has started.
                    v.agent().status.session_path.is_none() || v.read_session().is_some()
                })
        });
        if !self.starting.is_empty() {
            return;
        }
        let snapshot = self.workspace_snapshot(window, cx);
        if self.ws_last.as_ref() == Some(&snapshot) {
            return;
        }
        self.ws_last = Some(snapshot.clone());
        crate::windows::record(cx, window.window_handle().window_id(), snapshot);
    }

    /// The agents this window has a tile or a session on: what another window opening the same layout leaves out.
    pub(crate) fn shown_agents(&self, cx: &App) -> BTreeSet<String> {
        self.sessions.iter().filter_map(|(k, v)| self.opened.get(k).cloned().or_else(|| v.read(cx).row_key())).collect()
    }

    /// Says `text` in the status bar.
    pub(crate) fn show_note(&mut self, text: String, cx: &mut Context<Self>) {
        self.note = Some(text.into());
        cx.notify();
    }

    /// A tile on an agent of a remote, attached again from what the workspace saved of it and
    /// without waiting for a poll. An agent that is gone shows the attach's failure in the tile.
    fn reattach_remote(
        &mut self,
        id: &str,
        saved: &SavedSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SessionKey {
        let key = self.new_session(window, cx);
        let Some(a) = &saved.attach else { return key };
        self.bind_remote(key, id, saved.clone(), cx);
        let link = attach_link_of(&self.home, &a.command, a.helper.as_deref(), a.state_key.as_deref());
        self.attach_link(key, None, link, Role::Control, window, cx);
        key
    }

    /// Builds the saved tabs: each session attaches to its agent when `live` lists it, else an agent is started on its
    /// session file. `false` (and nothing changed) when no tab came out of it.
    pub fn restore_workspace(
        &mut self,
        saved: &Workspace,
        live: &[AgentRow],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let live: HashSet<&str> = live.iter().map(|a| a.id.as_str()).collect();
        let mut made: HashMap<String, SessionKey> = HashMap::new();
        let mut tabs: Vec<Tab> = Vec::new();
        for st in &saved.tabs {
            let (built, bars) = {
                let mut attach = |id: &str| -> SessionKey {
                    if let Some(k) = made.get(id) {
                        return *k;
                    }
                    let key = match (live.contains(id), saved.sessions.get(id)) {
                        (_, Some(s)) if s.attach.is_some() => self.reattach_remote(id, s, window, cx),
                        (true, _) => self.attach_agent(id.to_string(), window, cx),
                        (false, Some(s)) => {
                            // No agent is started for a layout coming back: the session is read.
                            let key = self.new_session(window, cx);
                            let row = saved_row(id, s);
                            self.read_in(key, &row, window, cx);
                            key
                        }
                        (false, None) => {
                            let key = self.new_session(window, cx);
                            self.failed(key, "The session of this agent was not saved".to_string(), window, cx);
                            key
                        }
                    };
                    made.insert(id.to_string(), key);
                    key
                };
                let built = st.root.as_ref().and_then(|root| layouts::build(root, &mut attach));
                let last = built.as_ref().and_then(|b| b.2);
                let mut bar = |b: Option<&SavedBar>| -> Option<(Bar, bool)> {
                    let b = b?;
                    let views: Vec<ViewKind> =
                        b.views.iter().filter_map(|v| layouts::build_view(v, last, &mut attach)).map(|v| v.0).collect();
                    let selected = b.selected.min(views.len().saturating_sub(1));
                    (!views.is_empty()).then_some((Bar { views, mode: b.mode, selected }, b.on))
                };
                (built, [bar(saved.left.as_ref().or(st.left.as_ref())), bar(st.right.as_ref())])
            };
            let mut tab = match built {
                Some((root, tiles, last)) => {
                    let mut tab = Tab::new(ViewKind::Agents);
                    tab.set_arrangement(root, tiles, last);
                    tab
                }
                None => Tab::new(ViewKind::Session(self.new_draft(window, cx))),
            };
            tab.name = st.name.clone();
            let [left, right] = bars;
            if let Some((bar, on)) = left {
                (tab.left, tab.left_on) = (Some(bar), on);
            }
            if let Some((bar, on)) = right {
                (tab.right, tab.right_on) = (Some(bar), on);
            }
            match st.focus {
                Some(SavedFocus::Tile { n }) => tab.set_focus(Focus::Tile(n)),
                Some(SavedFocus::Bar { side }) => tab.set_focus(Focus::Bar(side)),
                None => {}
            }
            // Tile `n` of the saved arrangement was made the `n`th (ids run in tree order).
            tab.zoom = st.zoom.filter(|n| tab.tiles.contains_key(n));
            tabs.push(tab);
        }
        if tabs.is_empty() {
            return false;
        }
        self.active = saved.active.min(tabs.len() - 1);
        self.tabs = tabs;
        self.share_left_bar();
        self.agent_shape.folded = saved.agents.folded.iter().cloned().collect();
        self.agent_shape.more = saved.agents.more.iter().cloned().collect();
        self.after_change(window, cx);
        true
    }
}

/// What a saved layout knows of a session: its title and state come with the next listing.
fn saved_row(id: &str, saved: &SavedSession) -> SessionRow {
    SessionRow {
        id: id.into(),
        path: saved.file.clone(),
        title: String::new(),
        cwd: saved.cwd.display().to_string(),
        modified: 0,
        group: Group::Idle,
        observation: Observation::Unavailable { reason: Refusal::Unavailable },
    }
}

fn bar_of(bar: &Option<Bar>, on: bool, agent_of: &dyn Fn(SessionKey) -> Option<String>) -> Option<SavedBar> {
    bar.as_ref().map(|b| SavedBar {
        on,
        mode: b.mode,
        selected: b.selected,
        views: b.views.iter().filter_map(|v| layouts::leaf(v, agent_of)).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn a_bound_remote_tile_is_left_out_of_a_parked_layout(cx: &mut gpui::TestAppContext) {
        let dir = mu_testutil::tmp();
        let home = Home::at(dir.path());
        cx.update(gpui_component::init);
        let (shell, vcx) = cx.add_window_view(|window, cx| {
            Shell::new(
                Rc::new(Keymap::defaults()),
                Theme::build(0),
                AgentOptions {
                    show_thinking: true,
                    smooth: false,
                    fold: Fold::Folded,
                    notify: MuNotify::default(),
                    draft: DraftSettings::default(),
                    gui: MuGui::default(),
                },
                Layouts::empty(),
                home,
                window,
                cx,
            )
        });
        shell.update_in(vcx, |s, window, cx| {
            let row = "/usr/local/bin/agent-source/abc";
            let saved = SavedSession {
                file: "remote/abc.jsonl".into(),
                cwd: "/w".into(),
                attach: Some(crate::workspace::SavedAttach {
                    command: "true".into(),
                    helper: None,
                    state_key: None,
                    host: Some("/usr/local/bin/agent-source".into()),
                }),
            };
            let key = s.new_session(window, cx);
            s.sessions[&key].update(cx, |v, _| v.bind(Target::remote(row, saved)));
            s.tabs.push(Tab::new(ViewKind::Session(key)));

            let parked = s.workspace_snapshot(window, cx);
            assert_eq!(parked.tabs[0].root, Some(LayoutNode::Session { agent: row.into() }));
            assert!(parked.without_agents(&s.shown_agents(cx)).is_none(), "the remote tile is already shown");
        });
    }

    #[test]
    fn a_workspace_snapshot_names_each_tab_and_leaves_out_drafts() {
        // Only the data side is checked here: the tiles of a draft tab are not saved, so its root is `None`.
        let tab = Tab::new(ViewKind::Agents);
        let agent_of = |_: SessionKey| None;
        let (root, kept) = match layouts::snapshot_ordered(&tab.root, &tab.tiles, &agent_of) {
            Some((n, k)) => (Some(n), k),
            None => (None, Vec::new()),
        };
        assert_eq!((root, kept), (Some(LayoutNode::Agents), vec![0]));
    }
}
