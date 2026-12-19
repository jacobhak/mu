//! The palette: what it lists, how the list is filtered and ordered, and what choosing a row does. The agent
//! palette, the full palette and the pickers it narrows to share this model; `views::palette` draws it and the
//! shell runs the `Outcome`. Filtering is `mu_front::select`'s, so a query matches the rows the TUI's pickers match.

use crate::bridge::HostProxy;
use crate::launch::AgentRow;
use crate::ux::copy::term;
use crate::views::AgentState;
use mu_base::events::{PlanMeta, RewindPoint};
use mu_base::text::truncate_text;
use mu_front::editor::Editor;
use mu_front::host::complete::Entry as Command;
use mu_front::host::completion::{COMPLETIONS, Completions};
use mu_front::host::decode;
use mu_front::host::sessions::RECENT_SESSIONS;
use mu_front::keymap::{self, Keymap};
use mu_front::select::{Item as SelItem, Row as SelRow, Select, clean_paste};
use mu_front::text::markdown;
use mu_front::time::ago;
use serde::Deserialize;
use serde_json::Value;
use std::path::PathBuf;
use std::time::SystemTime;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Agent,
    Full,
    Narrow(Kind),
}

/// The lists the palette narrows to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Resume,
    Plans,
    Deliver,
    Rewind,
    Copy,
    Open,
    Views,
    SwitchLayout,
    SaveLayout,
    Profile,
    /// The profiles, to open a new window on one.
    WindowProfile,
}

/// What a copyable row holds, which picks its icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tag {
    Plain,
    Reply,
    Code,
    Command,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    /// A keymap action, with its binding for the platform (see `key_label`).
    Action {
        ctx: &'static str,
        name: &'static str,
        label: &'static str,
        keys: String,
    },
    /// A slash command, without the slash. `needs_arg`: choosing it types the name and waits for the argument.
    Slash {
        command: String,
        description: String,
        needs_arg: bool,
    },
    Agent {
        row: Box<AgentRow>,
        detail: String,
    },
    Layout {
        name: String,
        detail: String,
    },
    /// A profile (`None` is the default profile).
    Profile {
        name: Option<String>,
        active: bool,
    },
    /// A view for the focused tile, by the name the shell opens it under (`VIEWS`).
    View {
        name: &'static str,
    },
    Reference {
        number: usize,
        info: mu_front::github::RefInfo,
    },
    /// A row of a narrowed list: `value` is what choosing it returns (a session's path, a plan's id, a rewind
    /// point's id, a copied text, a file's path).
    Pick {
        kind: Kind,
        tag: Tag,
        label: String,
        detail: String,
        value: String,
    },
}

/// What choosing a row asks the shell to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Close,
    RunAction {
        ctx: &'static str,
        name: &'static str,
    },
    /// The text to send to the focused session as if typed in its composer; a trailing space when the command
    /// wants an argument.
    SendSlash(String),
    AttachAgent(String),
    SwitchLayout(String),
    SaveLayout(String),
    SwitchProfile(Option<String>),
    /// A new window on the profile (`None` is the default one).
    OpenWindow(Option<String>),
    OpenView(&'static str),
    OpenReference(mu_front::github::RefInfo),
    Picked(Kind, String),
}

/// A row as drawn: the item it stands for, its text, and the extras the view shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub item: usize,
    pub label: String,
    pub detail: String,
    /// The binding, in `key_label`'s form; `""` for none.
    pub keys: String,
    pub state: Option<AgentState>,
    /// The heading drawn above this row, at the first row of each section.
    pub section: Option<&'static str>,
}

#[derive(Clone, Debug)]
pub struct Palette {
    pub mode: Mode,
    pub query: String,
    /// Every item, in the order the lists show them before filtering.
    pub items: Vec<Item>,
    /// The highlighted row, an index into `rows()`.
    pub selected: usize,
}

/// The views the shell opens in a tile: name, label and detail as the view picker shows them.
pub const VIEWS: [(&str, &str, &str); 9] = [
    ("session", "Session", "the last session focused"),
    ("agents", "Agent list", "every session, grouped by project"),
    ("jobs", "Jobs", "background jobs and their results"),
    ("review", "Review", "the branch's diff"),
    ("plan", "Plan", "the plan document"),
    ("files", "Files", "touched and mentioned files, and the outline"),
    ("pr", "Pull request", "the session's PR: checks, reviews, comments, stack"),
    ("usage", "Usage", "profile limits, costs and tokens"),
    ("pull_requests", "Pull requests", "review requests and your open GitHub pull requests"),
];

/// The label of each `window` action, as the full palette shows it.
const ACTION_LABELS: &[(&str, &str)] = &[
    ("show_pull_requests", "Show Pull Requests"),
    ("agent_palette", term::AGENT_PALETTE),
    ("full_palette", term::PALETTE),
    ("next_request", "Next request waiting on you"),
    ("new_tab", "Tab: new"),
    ("close_tab", "Tab: close"),
    ("next_tab", "Tab: next"),
    ("prev_tab", "Tab: previous"),
    ("rename_tab", "Tab: rename"),
    ("tab_1", "Tab: go to 1"),
    ("tab_2", "Tab: go to 2"),
    ("tab_3", "Tab: go to 3"),
    ("tab_4", "Tab: go to 4"),
    ("tab_5", "Tab: go to 5"),
    ("tab_6", "Tab: go to 6"),
    ("tab_7", "Tab: go to 7"),
    ("tab_8", "Tab: go to 8"),
    ("tab_9", "Tab: go to 9"),
    ("agent_1", "Agent list: go to 1"),
    ("agent_2", "Agent list: go to 2"),
    ("agent_3", "Agent list: go to 3"),
    ("agent_4", "Agent list: go to 4"),
    ("agent_5", "Agent list: go to 5"),
    ("agent_6", "Agent list: go to 6"),
    ("agent_7", "Agent list: go to 7"),
    ("agent_8", "Agent list: go to 8"),
    ("agent_9", "Agent list: go to 9"),
    ("new_window", "Window: new"),
    ("new_window_profile", "New Window with Profile…"),
    ("next_window", "Window: next"),
    ("close_window", "Window: close"),
    ("split", "Session: new"),
    ("split_right", "Tile: split right"),
    ("split_down", "Tile: split down"),
    ("close_tile", "Tile: close"),
    ("stop_agent", "Session: stop agent"),
    ("focus_next", "Tile: focus next"),
    ("focus_prev", "Tile: focus previous"),
    ("focus_left", "Tile: focus left"),
    ("focus_down", "Tile: focus down"),
    ("focus_up", "Tile: focus up"),
    ("focus_right", "Tile: focus right"),
    ("swap_left", "Tile: swap left"),
    ("swap_down", "Tile: swap down"),
    ("swap_up", "Tile: swap up"),
    ("swap_right", "Tile: swap right"),
    ("taller", "Tile: taller"),
    ("shorter", "Tile: shorter"),
    ("narrower", "Narrower"),
    ("wider", "Wider"),
    ("zoom", "Tile: zoom"),
    ("zoom_window", "Window: zoom"),
    ("zoom_in", "Window: zoom in"),
    ("zoom_out", "Window: zoom out"),
    ("zoom_reset", "Window: actual size"),
    ("toggle_left_bar", "Sidebar: toggle left"),
    ("toggle_right_bar", "Sidebar: toggle right"),
    ("focus_left_bar", "Sidebar: focus left"),
    ("focus_right_bar", "Sidebar: focus right"),
    ("cycle_agent_scope", "Sidebar: cycle filter"),
    ("cycle_agent_group", "Sidebar: cycle grouping"),
    ("open_view", "Tile: open a view"),
    ("pin_view", "Tile: pin the view to its session"),
    ("save_layout", "Layout: save"),
    ("switch_layout", "Layout: switch"),
    ("switch_profile", "Profile: switch"),
    ("settings", "Settings…"),
    ("quit", "Quit mu"),
    // Chat actions.
    ("abort", "Session: stop running turn"),
    ("cycle_thinking", "Session: cycle thinking level"),
    ("pop_queue", "Session: edit queued message"),
    ("toggle_thinking", "Session: toggle thinking blocks"),
    ("toggle_expanded", "Session: toggle tool output"),
    ("model_picker", "Session: choose model"),
    ("mode_picker", "Session: choose permission mode"),
    ("folder_picker", "Session: choose folder"),
    ("host_picker", "Session: choose host"),
    ("toggle_todo", "Session: toggle todo list"),
    ("browse_transcript", "Session: browse transcript"),
    ("preview_attachment", "Session: preview attached image"),
    ("toggle_grow", "Session: toggle tall composer"),
    ("reply", "Session: pick a reply to quote"),
    ("edit_external", "Session: edit prompt in external editor"),
];

/// App and window menu actions that are not keymap binds, kept in 1:1 parity with `menus::MENUS`.
const MENU_ACTIONS: &[(&str, &str)] = &[
    ("updates", "Software Updates…"),
    ("usage", "Usage"),
    ("minimize", "Window: minimize"),
    ("full_screen", "Window: toggle full screen"),
];

/// The full palette's sections, in the order they are drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Section {
    Actions,
    Commands,
    Agents,
    Layouts,
    Views,
}

impl Section {
    fn title(self) -> &'static str {
        match self {
            Section::Actions => "Actions",
            Section::Commands => "Commands",
            Section::Agents => "Agents",
            Section::Layouts => "Layouts",
            Section::Views => "Views",
        }
    }

    fn of(item: &Item) -> Section {
        match item {
            Item::Action { .. } => Section::Actions,
            Item::Slash { .. } => Section::Commands,
            Item::Agent { .. } => Section::Agents,
            Item::Layout { .. } => Section::Layouts,
            Item::Profile { .. } | Item::View { .. } | Item::Pick { .. } => Section::Views,
            Item::Reference { .. } => Section::Actions,
        }
    }
}

impl Palette {
    pub fn new(mode: Mode, items: Vec<Item>) -> Self {
        Self { mode, query: String::new(), items, selected: 0 }
    }

    /// The rows the list shows: the items the query matches, in the order they are listed, sectioned in the full
    /// palette.
    pub fn rows(&self) -> Vec<Row> {
        let texts: Vec<(String, String)> = self.items.iter().map(|it| self.text(it)).collect();
        let mut sel = Select::new(
            "",
            texts.iter().map(|(label, detail)| SelItem { label: label.clone(), detail: detail.clone() }).collect(),
        );
        sel.filter = Editor::from_text(&self.query);
        let mut order: Vec<usize> =
            sel.rows().iter().filter_map(|r| if let SelRow::Item(i) = r { Some(*i) } else { None }).collect();
        let full = self.mode == Mode::Full;
        if full {
            order.sort_by_key(|&i| Section::of(&self.items[i]));
        }
        let layouts_titled = matches!(self.mode, Mode::Narrow(Kind::SwitchLayout | Kind::SaveLayout));
        let profiles_titled = matches!(self.mode, Mode::Narrow(Kind::Profile | Kind::WindowProfile));
        let mut last: Option<Section> = None;
        let mut rows = Vec::with_capacity(order.len());
        for (n, i) in order.into_iter().enumerate() {
            let item = &self.items[i];
            let mut section = None;
            if full {
                let s = Section::of(item);
                if last != Some(s) {
                    last = Some(s);
                    section = Some(s.title());
                }
            } else if layouts_titled && n == 0 {
                section = Some("Layouts");
            } else if profiles_titled && n == 0 {
                section = Some("Profiles");
            }
            let (label, detail) = texts[i].clone();
            let (keys, state) = match item {
                Item::Action { keys, .. } => (keys.clone(), None),
                Item::Agent { row, .. } => (String::new(), Some(agent_state(row))),
                _ => (String::new(), None),
            };
            rows.push(Row { item: i, label, detail, keys, state, section });
        }
        rows
    }

    /// The highlighted item.
    pub fn highlighted(&self) -> Option<&Item> {
        let i = self.rows().get(self.selected)?.item;
        self.items.get(i)
    }

    /// Typed text goes to the query, and the list starts again at its first row.
    #[cfg(any(test, feature = "shots"))]
    pub fn type_text(&mut self, s: &str) {
        self.query.push_str(&clean_paste(s));
        self.selected = 0;
    }

    /// The query field's text changed (the field edits it; the palette keeps a copy for the filter).
    pub fn set_query(&mut self, s: &str) {
        self.query = clean_paste(s);
        self.selected = 0;
    }

    /// A bound action of the `palette` or `select` context (what the keymap names), or `None` when it keeps the
    /// palette open: the highlight moved, or the query changed.
    pub fn on_action(&mut self, ctx: &str, name: &str) -> Option<Outcome> {
        if !matches!(ctx, "palette" | "select") {
            return None;
        }
        match name {
            // Esc drops a typed layout name first, and only then leaves the list (the owner's rule for Esc).
            "cancel" if self.mode == Mode::Narrow(Kind::SaveLayout) && !self.query.is_empty() => {
                self.query.clear();
                self.selected = 0;
                None
            }
            "cancel" => Some(Outcome::Close),
            "run" | "choose" => self.choose(),
            "next" | "move_down" => {
                self.step(1);
                None
            }
            "prev" | "move_up" => {
                self.step(-1);
                None
            }
            "context_down" => {
                self.step(5);
                None
            }
            "context_up" => {
                self.step(-5);
                None
            }
            _ => None,
        }
    }

    fn step(&mut self, delta: isize) {
        let n = self.rows().len();
        if n > 0 {
            self.selected = (self.selected as isize + delta).rem_euclid(n as isize) as usize;
        }
    }

    /// Selects and chooses row `index` (a pointer click).
    pub fn pick(&mut self, index: usize) -> Option<Outcome> {
        let rows = self.rows();
        let row = rows.get(index)?;
        self.selected = index;
        Some(self.choose_item(&self.items[row.item]))
    }

    fn choose(&self) -> Option<Outcome> {
        // Saving under a typed name saves under it, even when the list holds a row: the typed text narrows the
        // list, so a new name leaves no row selected.
        if self.mode == Mode::Narrow(Kind::SaveLayout) {
            let name = self.query.trim();
            if !name.is_empty() {
                return Some(Outcome::SaveLayout(name.to_string()));
            }
        }
        if let Mode::Narrow(kind @ (Kind::Profile | Kind::WindowProfile)) = self.mode {
            let outcome = |name| match kind {
                Kind::WindowProfile => Outcome::OpenWindow(name),
                _ => Outcome::SwitchProfile(name),
            };
            if let Some(Item::Profile { name, .. }) = self.highlighted() {
                return Some(outcome(name.clone()));
            }
            let name = self.query.trim();
            if !name.is_empty() {
                let target = if name == "default" { None } else { Some(name.to_string()) };
                return Some(outcome(target));
            }
            return None;
        }
        let item = self.highlighted()?;
        Some(self.choose_item(item))
    }

    fn choose_item(&self, item: &Item) -> Outcome {
        match item {
            Item::Action { ctx, name, .. } => Outcome::RunAction { ctx, name },
            Item::Slash { command, needs_arg, .. } => {
                Outcome::SendSlash(if *needs_arg { format!("/{command} ") } else { format!("/{command}") })
            }
            Item::Agent { row, .. } => Outcome::AttachAgent(row.id.clone()),
            Item::Layout { name, .. } if self.mode == Mode::Narrow(Kind::SaveLayout) => {
                Outcome::SaveLayout(name.clone())
            }
            Item::Layout { name, .. } => Outcome::SwitchLayout(name.clone()),
            Item::Profile { name, .. } if self.mode == Mode::Narrow(Kind::WindowProfile) => {
                Outcome::OpenWindow(name.clone())
            }
            Item::Profile { name, .. } => Outcome::SwitchProfile(name.clone()),
            Item::View { name } => Outcome::OpenView(name),
            Item::Reference { info, .. } => Outcome::OpenReference(info.clone()),
            Item::Pick { kind, value, .. } => Outcome::Picked(*kind, value.clone()),
        }
    }

    /// The label and detail of `item` as this palette lists it: the full palette prefixes the kind.
    fn text(&self, item: &Item) -> (String, String) {
        let full = self.mode == Mode::Full;
        match item {
            Item::Action { label, .. } => (label.to_string(), String::new()),
            Item::Slash { command, description, .. } => (format!("/{command}"), description.clone()),
            Item::Agent { row, detail } => {
                let label = agent_label(row);
                (if full { format!("Agent: {label}") } else { label }, detail.clone())
            }
            Item::Layout { name, detail } => {
                (if full { format!("Layout: {name}") } else { name.clone() }, detail.clone())
            }
            Item::Profile { name, active } => {
                let label = name.as_deref().unwrap_or("default").to_string();
                let detail = if *active { "active".to_string() } else { String::new() };
                (label, detail)
            }
            Item::View { name } => {
                let (_, label, detail) = view_row(name);
                if full {
                    (format!("View: {}", label.to_lowercase()), "open in the focused tile".to_string())
                } else {
                    (label.to_string(), detail.to_string())
                }
            }
            Item::Reference { number, info } => (format!("Open reference {number}: {}", info.title), info.url.clone()),
            Item::Pick { label, detail, .. } => (label.clone(), detail.clone()),
        }
    }
}

fn view_row(name: &str) -> (&'static str, &'static str, &'static str) {
    VIEWS.iter().copied().find(|(n, _, _)| *n == name).unwrap_or(("", "", ""))
}

fn agent_state(row: &AgentRow) -> AgentState {
    if row.waiting { AgentState::NeedsYou } else { AgentState::Idle }
}

fn agent_label(row: &AgentRow) -> String {
    crate::watch::session_title(row.title.as_deref(), "").unwrap_or_else(|| crate::watch::NEW_SESSION.into())
}

fn action_label(ctx: &str, name: &str) -> &'static str {
    if let Some(item) = crate::menus::PR_ITEMS
        .iter()
        .chain(crate::menus::PR_DIFF_ITEMS)
        .find(|i| matches!(i.target, crate::menus::Target::Key(c, n) if (c, n) == (ctx, name)))
    {
        return item.label;
    }
    ACTION_LABELS.iter().find(|(n, _)| *n == name).map_or("", |(_, l)| *l)
}

// ---------------------------------------------------------------- item lists

/// The palette's actions when no PR diff tile has focus.
#[cfg(any(test, feature = "shots"))]
pub fn actions(km: &Keymap, mac: bool) -> Vec<Item> {
    actions_for(km, mac, false)
}

/// The full palette's actions for the focus it was opened from, with resolved `[keys]` overrides.
pub fn actions_for(km: &Keymap, mac: bool, pr_diff_focused: bool) -> Vec<Item> {
    keymap::all()
        .filter(|b| {
            (!matches!(b.ctx, "pr_diff" | "pr_diff_write") || pr_diff_focused) && crate::keys::handled(b.ctx, b.name)
        })
        .map(|b| Item::Action {
            ctx: b.ctx,
            name: b.name,
            label: action_label(b.ctx, b.name),
            keys: crate::keys::primary_label(km, b, mac),
        })
        .chain(MENU_ACTIONS.iter().map(|&(name, label)| Item::Action { ctx: "menu", name, label, keys: String::new() }))
        .collect()
}

/// The built-in slash commands the app runs. The host lists every command of the TUI; one the app has no handler
/// for is not offered (the full palette and the composer's `/` menu) until it has one (Phase 7). A command that is
/// not a built-in (a skill, a user command) is the host's to expand, and is offered.
pub const APP_COMMANDS: &[&str] = &[
    "login",
    "logout",
    "dependencies",
    "web",
    "mcp",
    "context",
    "roles",
    "model",
    "modelset",
    "theme",
    "memory",
    "resume",
    "plans",
    "deliver",
    "rewind",
    "retry",
    "review",
    "cd",
    "refresh",
    "reload",
    "session",
    "skills",
    "plugins",
    "copy",
    "rename",
    "fork",
    "compact",
    "image",
    "upload",
    "open",
    "remote",
    "move",
    "schedule",
    "usage",
];

pub fn normalize_model_commands(entries: &mut [Command]) {
    // Older remote hosts advertise the role editor as model and session selection as switch.
    if !entries.iter().any(|e| e.name == "roles") && entries.iter().any(|e| e.name == "switch") {
        for entry in entries {
            match entry.name.as_str() {
                "model" => entry.name = "roles".into(),
                "switch" => entry.name = "model".into(),
                _ => {}
            }
        }
    }
}

/// The entries of the host's completion list that the app runs.
pub fn offered(entries: Vec<Command>) -> Vec<Command> {
    entries
        .into_iter()
        .filter(|e| mu_front::commands::find(&e.name).is_none() || APP_COMMANDS.contains(&e.name.as_str()))
        .collect()
}

/// The slash commands the focused session offers (the composer's `/` menu's entries).
pub fn commands(entries: &[Command]) -> Vec<Item> {
    entries
        .iter()
        .filter(|e| mu_front::commands::find(&e.name).is_none() || APP_COMMANDS.contains(&e.name.as_str()))
        .map(|e| Item::Slash { command: e.name.clone(), description: e.desc.clone(), needs_arg: e.needs_arg })
        .collect()
}

/// The agents `mu agent list` shows, most recently started first.
pub fn agents(rows: &[AgentRow]) -> Vec<Item> {
    let mut rows: Vec<&AgentRow> = rows.iter().collect();
    rows.sort_by_key(|a| std::cmp::Reverse(a.started));
    rows.into_iter()
        .map(|row| {
            let since = std::time::UNIX_EPOCH + std::time::Duration::from_secs(row.started.max(0) as u64);
            Item::Agent { row: Box::new(row.clone()), detail: format!("here · {}", ago(since)) }
        })
        .collect()
}

/// Named layouts: name and what it holds.
pub fn layouts(list: &[(String, String)]) -> Vec<Item> {
    list.iter().map(|(name, detail)| Item::Layout { name: name.clone(), detail: detail.clone() }).collect()
}

/// Profiles: the default profile, then every named profile (sorted), including `current` even if its directory does
/// not exist on disk yet.
pub fn profiles(names: &[String], current: Option<&str>) -> Vec<Item> {
    let mut all: Vec<String> = names.to_vec();
    if let Some(cur) = current
        && !all.iter().any(|n| n == cur)
    {
        all.push(cur.to_string());
    }
    all.sort();
    all.dedup();
    let mut out = Vec::with_capacity(all.len() + 1);
    out.push(Item::Profile { name: None, active: current.is_none() });
    for name in all {
        let active = current == Some(name.as_str());
        out.push(Item::Profile { name: Some(name), active });
    }
    out
}

pub fn views() -> Vec<Item> {
    VIEWS.iter().map(|(name, _, _)| Item::View { name }).collect()
}

/// One session of `/resume`'s list, read the way the host sends it (its `SessionInfo`).
#[derive(Clone, Debug, Deserialize)]
pub struct RecentSession {
    pub path: PathBuf,
    pub title: Option<String>,
    pub first_prompt: String,
    pub modified: SystemTime,
}

pub fn sessions(list: &[RecentSession]) -> Vec<Item> {
    list.iter()
        .map(|s| Item::Pick {
            kind: Kind::Resume,
            tag: Tag::Plain,
            label: s.title.clone().unwrap_or_else(|| truncate_text(&s.first_prompt, 80)),
            detail: ago(s.modified),
            value: s.path.display().to_string(),
        })
        .collect()
}

/// The files the agent touched or mentioned, newest first, for `/open`.
pub fn recent_files(files: &[String]) -> Vec<Item> {
    files
        .iter()
        .map(|p| Item::Pick {
            kind: Kind::Open,
            tag: Tag::Plain,
            label: p.clone(),
            detail: String::new(),
            value: p.clone(),
        })
        .collect()
}

/// The parked plans of the repository, tagged with the picker `kind` (`Plans` to open, `Deliver` to run).
pub fn plans(list: &[PlanMeta], kind: Kind) -> Vec<Item> {
    list.iter()
        .map(|m| {
            let mode = if m.mode == "plan" { String::new() } else { format!(" · {}", m.mode) };
            let day = m.updated.get(..10).unwrap_or(m.updated.as_str());
            Item::Pick {
                kind,
                tag: Tag::Plain,
                label: m.title.clone(),
                detail: format!("{} · {day}{mode}", m.id),
                value: m.id.clone(),
            }
        })
        .collect()
}

/// The prompts and replies to go back to, newest first (`points` as the agent sends them, oldest first).
pub fn rewind(points: &[RewindPoint]) -> Vec<Item> {
    points
        .iter()
        .rev()
        .enumerate()
        .map(|(n, p)| {
            let first = p.text.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
            let who = if p.reply { "agent" } else { "you" };
            Item::Pick {
                kind: Kind::Rewind,
                tag: Tag::Plain,
                label: format!("{who}: {}", truncate_text(first, 74)),
                detail: if n == 0 { "last".to_string() } else { format!("{n} back") },
                value: p.id.clone(),
            }
        })
        .collect()
}

/// What `/copy` offers: the last 20 replies with their code blocks, then the last 10 commands, newest first.
/// `replies` and `commands` are in the order the session holds them, oldest first.
pub fn copy(replies: &[String], commands: &[String]) -> Vec<Item> {
    let first = |s: &str| s.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
    let pick = |tag: Tag, label: String, body: &str| Item::Pick {
        kind: Kind::Copy,
        tag,
        label,
        detail: crate::ux::copy::count(body.lines().count(), "line", "lines"),
        value: body.to_string(),
    };
    let mut out = Vec::new();
    for r in replies.iter().rev().take(20) {
        out.push(pick(Tag::Reply, format!("Reply: {}", truncate_text(&first(r), 60)), r));
        for (lang, body) in markdown::code_blocks(r) {
            let lang = if lang.is_empty() { "text".to_string() } else { lang };
            out.push(pick(Tag::Code, format!("Code {lang}: {}", truncate_text(&first(&body), 50)), &body));
        }
    }
    for c in commands.iter().rev().take(10) {
        out.push(pick(Tag::Command, format!("Command: {}", truncate_text(&first(c), 60)), c));
    }
    out
}

// ---------------------------------------------------------------- loaders

/// The focused session's slash commands, from its `completions` host call.
pub async fn load_commands(host: &HostProxy) -> Result<Vec<Item>, String> {
    let c: Completions = decode(host.call(COMPLETIONS, Value::Null).await)?;
    Ok(commands(&c.entries))
}

/// This directory's sessions, for `/resume`.
pub async fn load_sessions(host: &HostProxy) -> Result<Vec<Item>, String> {
    let list: Vec<RecentSession> = decode(host.call(RECENT_SESSIONS, Value::Null).await)?;
    Ok(sessions(&list))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_base::events::Status;
    use mu_front::keymap::Keymap;

    fn km() -> Keymap {
        Keymap::defaults()
    }

    fn action(name: &'static str, keys: &str) -> Item {
        Item::Action { ctx: "window", name, label: action_label("window", name), keys: keys.into() }
    }

    fn slash(command: &str, description: &str) -> Item {
        Item::Slash { command: command.into(), description: description.into(), needs_arg: false }
    }

    fn agent(id: &str, title: &str, started: i64, waiting: bool) -> AgentRow {
        AgentRow {
            repo: None,
            prs: Vec::new(),
            id: id.into(),
            cwd: "/w/mu".into(),
            started,
            title: Some(title.into()),
            owner: None,
            client: None,
            clients: Vec::new(),
            running: false,
            waiting,
            locked: false,
        }
    }

    fn now() -> i64 {
        SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs() as i64
    }

    fn full(items: Vec<Item>) -> Palette {
        Palette::new(Mode::Full, items)
    }

    fn labels(p: &Palette) -> Vec<String> {
        p.rows().into_iter().map(|r| r.label).collect()
    }

    #[test]
    fn every_action_is_labelled_and_bound_once() {
        let map = km();
        let items = actions_for(&map, true, true);
        assert_eq!(items.len() - actions(&map, true).len(), mu_front::keymap::Action::ALL.len() - 1);
        assert!(!items.is_empty());
        for it in &items {
            let Item::Action { name, label, .. } = it else { panic!("only actions") };
            assert!(!label.is_empty(), "window.{name} has no palette label");
        }
        assert_eq!(
            items.len(),
            keymap::all().filter(|b| crate::keys::handled(b.ctx, b.name)).count() + MENU_ACTIONS.len()
        );
    }

    #[test]
    fn full_palette_lists_sections_in_order_with_one_heading_each() {
        let items = vec![
            Item::View { name: "jobs" },
            slash("compact", "Compact the context"),
            Item::Layout { name: "review".into(), detail: "3 tiles".into() },
            action("split_right", "s-S-\\"),
            Item::Agent { row: Box::new(agent("a1", "Deploy", now(), false)), detail: "here".into() },
            slash("roles", "Edit saved model roles"),
            action("split_down", "s-S--"),
        ];
        let p = full(items);
        let rows = p.rows();
        let heads: Vec<_> = rows.iter().filter_map(|r| r.section).collect();
        assert_eq!(heads, ["Actions", "Commands", "Agents", "Layouts", "Views"]);
        let kinds: Vec<_> = rows.iter().map(|r| Section::of(&p.items[r.item])).collect();
        assert_eq!(
            kinds,
            [
                Section::Actions,
                Section::Actions,
                Section::Commands,
                Section::Commands,
                Section::Agents,
                Section::Layouts,
                Section::Views
            ]
        );
    }

    #[test]
    fn rows_keep_the_listing_order_within_a_section_and_full_rows_carry_the_kind_prefix() {
        let p = full(vec![action("split_down", ""), action("split_right", ""), action("split", "")]);
        assert_eq!(labels(&p), ["Tile: split down", "Tile: split right", "Session: new"]);
        let p =
            full(vec![Item::Layout { name: "review".into(), detail: "3 tiles".into() }, Item::View { name: "jobs" }]);
        assert_eq!(labels(&p), ["Layout: review", "View: jobs"]);
        let p = Palette::new(Mode::Agent, vec![Item::Layout { name: "review".into(), detail: String::new() }]);
        assert_eq!(labels(&p), ["review"]);
    }

    #[test]
    fn the_query_filters_with_the_tui_matcher_and_resets_the_highlight() {
        let mut p = full(vec![
            action("split_right", ""),
            action("focus_left", ""),
            slash("compact", "Compact the context"),
            Item::View { name: "jobs" },
        ]);
        p.selected = 2;
        p.type_text("focus");
        assert_eq!(p.selected, 0);
        // The view's detail says "focused", so the TUI matcher finds it too.
        assert_eq!(labels(&p), ["Tile: focus left", "View: jobs"]);
        p.set_query("focu");
        assert_eq!(labels(&p), ["Tile: focus left", "View: jobs"], "one letter less still matches the same");
        p.query = "ompact".into();
        assert_eq!(labels(&p), ["/compact"]);
        p.query = "the context".into();
        assert_eq!(labels(&p), ["/compact"], "the description is searched too");
        p.query = "zzz".into();
        assert!(p.rows().is_empty());
        assert_eq!(p.on_action("palette", "run"), None, "nothing to choose");
    }

    #[test]
    fn key_labels_show_the_platforms_own_chord_and_the_user_bindings() {
        let km = km();
        let label = |b, mac| crate::keys::primary_label(&km, b, mac);
        assert_eq!(label(&keymap::WINDOW_SPLIT_RIGHT, true), "⇧⌘\\", "Apple's order: Shift, then Command");
        assert_eq!(label(&keymap::WINDOW_SPLIT_RIGHT, false), "Ctrl+X 3");
        assert_eq!(label(&keymap::WINDOW_AGENT_PALETTE, true), "⌘P");
        assert_eq!(label(&keymap::WINDOW_AGENT_PALETTE, false), "Ctrl+Shift+P");
        assert_eq!(label(&keymap::WINDOW_NEXT_TAB, true), "⇧⌘]");
        assert_eq!(label(&keymap::WINDOW_NEXT_TAB, false), "Ctrl+PageDown");
        assert_eq!(label(&keymap::WINDOW_ZOOM, true), "⌃X 1", "a bind with no Cmd chord shows its first");
        assert_eq!(label(&keymap::MODE_PICKER, true), "⌥⇧M", "shifted modified letter keeps Shift on macOS");
        assert_eq!(label(&keymap::WINDOW_STOP_AGENT, true), "⇧⌘W", "Cmd+Shift+W keeps Shift on macOS");
        let km = Keymap::with_overrides(&[("window", "agent_palette", &["f6"])]);
        let label = |b, mac| crate::keys::primary_label(&km, b, mac);
        assert_eq!(label(&keymap::WINDOW_AGENT_PALETTE, true), "F6");
        assert_eq!(label(&keymap::WINDOW_AGENT_PALETTE, false), "F6");
        let km = Keymap::with_overrides(&[("window", "agent_palette", &[])]);
        assert_eq!(crate::keys::primary_label(&km, &keymap::WINDOW_AGENT_PALETTE, true), "", "unbound");
        let items = actions(&km, false);
        assert!(items.iter().any(|a| matches!(a, Item::Action { name: "agent_palette", keys, .. } if keys.is_empty())));
    }

    #[test]
    fn choosing_an_action_runs_it_in_its_context() {
        let mut p = full(vec![action("split_right", "")]);
        assert_eq!(p.on_action("palette", "run"), Some(Outcome::RunAction { ctx: "window", name: "split_right" }));
        assert_eq!(p.on_action("select", "choose"), Some(Outcome::RunAction { ctx: "window", name: "split_right" }));
    }

    #[test]
    fn a_slash_command_is_sent_as_typed_and_one_that_wants_an_argument_waits_for_it() {
        let mut p = full(vec![
            slash("compact", "Compact the context"),
            Item::Slash { command: "rename".into(), description: "Rename this session".into(), needs_arg: true },
        ]);
        assert_eq!(p.on_action("palette", "run"), Some(Outcome::SendSlash("/compact".into())));
        p.on_action("palette", "next");
        assert_eq!(p.on_action("palette", "run"), Some(Outcome::SendSlash("/rename ".into())));
    }

    #[test]
    fn the_other_kinds_of_row_choose_their_own_outcome() {
        let mut p = full(vec![
            Item::Agent { row: Box::new(agent("a1", "Deploy", now(), true)), detail: "here · 2m".into() },
            Item::Layout { name: "review".into(), detail: String::new() },
            Item::View { name: "jobs" },
        ]);
        assert_eq!(p.on_action("palette", "run"), Some(Outcome::AttachAgent("a1".into())));
        p.on_action("palette", "next");
        assert_eq!(p.on_action("palette", "run"), Some(Outcome::SwitchLayout("review".into())));
        p.on_action("palette", "next");
        assert_eq!(p.on_action("palette", "run"), Some(Outcome::OpenView("jobs")));
    }

    #[test]
    fn the_highlight_wraps_and_escape_closes() {
        let mut p = full(vec![slash("a", ""), slash("b", "")]);
        assert_eq!(p.on_action("palette", "prev"), None);
        assert_eq!(p.selected, 1);
        assert_eq!(p.on_action("select", "move_down"), None);
        assert_eq!(p.selected, 0);
        assert_eq!(p.on_action("palette", "cancel"), Some(Outcome::Close));
        assert_eq!(p.on_action("window", "cancel"), None, "not a palette context");
    }

    #[test]
    fn escape_drops_a_typed_layout_name_before_it_closes_the_save_picker() {
        let mut p = Palette::new(
            Mode::Narrow(Kind::SaveLayout),
            layouts(&[("review".into(), "3 tiles".into()), ("work".into(), "2 tiles".into())]),
        );
        p.type_text("wo");
        assert_eq!(labels(&p), ["work"]);
        assert_eq!(p.on_action("palette", "cancel"), None);
        assert!(p.query.is_empty());
        assert_eq!(p.on_action("palette", "cancel"), Some(Outcome::Close));
    }

    #[test]
    fn saving_a_layout_uses_the_typed_name_or_the_highlighted_one() {
        let mut p = Palette::new(Mode::Narrow(Kind::SaveLayout), layouts(&[("review".into(), "3 tiles".into())]));
        p.on_action("palette", "next");
        assert_eq!(p.on_action("palette", "run"), Some(Outcome::SaveLayout("review".into())));
        p.type_text("team");
        assert_eq!(p.on_action("palette", "run"), Some(Outcome::SaveLayout("team".into())));
        let mut p = Palette::new(Mode::Narrow(Kind::SwitchLayout), layouts(&[("review".into(), "3 tiles".into())]));
        p.type_text("team");
        assert_eq!(p.on_action("palette", "run"), None, "switching needs a row");
    }

    #[test]
    fn the_narrowed_lists_return_their_value_and_the_layout_section_titles_the_first_row() {
        let t = SystemTime::now() - std::time::Duration::from_secs(180);
        let mut p = Palette::new(
            Mode::Narrow(Kind::Resume),
            sessions(&[
                RecentSession {
                    path: "/s/one.jsonl".into(),
                    title: Some("Desktop app design".into()),
                    first_prompt: "x".into(),
                    modified: t,
                },
                RecentSession {
                    path: "/s/two.jsonl".into(),
                    title: None,
                    first_prompt: "fix the attach test".into(),
                    modified: t,
                },
            ]),
        );
        assert_eq!(labels(&p), ["Desktop app design", "fix the attach test"]);
        assert_eq!(p.rows()[0].detail, "3m ago");
        p.on_action("palette", "next");
        assert_eq!(p.on_action("palette", "run"), Some(Outcome::Picked(Kind::Resume, "/s/two.jsonl".into())));
        let p = Palette::new(Mode::Narrow(Kind::SwitchLayout), layouts(&[("review".into(), "3 tiles".into())]));
        assert_eq!(p.rows()[0].section, Some("Layouts"));
    }

    #[test]
    fn agents_are_listed_newest_first_and_a_waiting_one_needs_you() {
        let n = now();
        let rows = [agent("old", "Old", n - 7200, false), agent("new", "New", n - 60, true)];
        let items = agents(&rows);
        let p = Palette::new(Mode::Agent, items);
        let got = p.rows();
        assert_eq!(got.iter().map(|r| r.label.as_str()).collect::<Vec<_>>(), ["New", "Old"]);
        assert_eq!(got[0].state, Some(AgentState::NeedsYou));
        assert_eq!(got[1].state, Some(AgentState::Idle));
        assert_eq!(got[0].detail, "here · 1m ago");
    }

    #[test]
    fn an_agent_without_a_title_is_a_new_session() {
        let mut row = agent("abc", "", 0, false);
        row.title = None;
        assert_eq!(agent_label(&row), "New session");
    }

    #[test]
    fn slash_entries_become_commands_with_their_description() {
        let entry = |name: &str, desc: &str| Command {
            name: name.into(),
            desc: desc.into(),
            needs_arg: false,
            args: vec![],
            arg_descs: vec![],
            paths: false,
            sub: vec![],
        };
        let entries = vec![entry("copy", "Copy a reply"), entry("schedule", "Send a prompt later")];
        assert_eq!(commands(&entries), [slash("copy", "Copy a reply"), slash("schedule", "Send a prompt later")]);
    }

    #[test]
    fn copy_offers_replies_code_blocks_then_commands_newest_first() {
        let replies = vec!["Older reply".to_string(), "The tests pass.\n\n```rust\nenum Pushed {}\n```".to_string()];
        let items = copy(&replies, &["cargo test".to_string()]);
        let p = Palette::new(Mode::Narrow(Kind::Copy), items);
        let got = p.rows();
        assert_eq!(
            got.iter().map(|r| r.label.as_str()).collect::<Vec<_>>(),
            ["Reply: The tests pass.", "Code rust: enum Pushed {}", "Reply: Older reply", "Command: cargo test",]
        );
        assert_eq!(got[1].detail, "1 line");
        let mut p = p;
        p.on_action("palette", "next");
        p.on_action("palette", "next");
        p.on_action("palette", "next");
        assert_eq!(p.on_action("palette", "run"), Some(Outcome::Picked(Kind::Copy, "cargo test".into())));
    }

    #[test]
    fn rewind_is_newest_first_with_how_far_back_it_is() {
        let points = vec![
            RewindPoint { id: "p1".into(), text: "run the attach tests".into(), reply: false },
            RewindPoint { id: "r1".into(), text: "\nThe tests pass.".into(), reply: true },
        ];
        let p = Palette::new(Mode::Narrow(Kind::Rewind), rewind(&points));
        let got = p.rows();
        assert_eq!(got[0].label, "agent: The tests pass.");
        assert_eq!(got[0].detail, "last");
        assert_eq!(got[1].label, "you: run the attach tests");
        assert_eq!(got[1].detail, "1 back");
        assert_eq!(p.items.len(), 2);
    }

    #[test]
    fn plans_show_their_id_date_and_mode_when_it_is_not_plan() {
        let meta = |id: &str, mode: &str| PlanMeta {
            id: id.into(),
            title: "Persist the observer role".into(),
            status: Status::Pending,
            repo: PathBuf::from("/r"),
            base: None,
            read: vec![],
            session: None,
            created: "2026-11-20T10:00:00Z".into(),
            updated: "2026-11-20T10:00:00Z".into(),
            hash: "h".into(),
            approved: None,
            mode: mode.into(),
        };
        let items = plans(&[meta("b04e19", "edits"), meta("7f3a2c", "plan")], Kind::Plans);
        let p = Palette::new(Mode::Narrow(Kind::Plans), items);
        let got = p.rows();
        assert_eq!(got[0].detail, "b04e19 · 2026-11-20 · edits");
        assert_eq!(got[1].detail, "7f3a2c · 2026-11-20");
    }

    #[test]
    fn the_views_picker_opens_the_view_it_names() {
        let mut p = Palette::new(Mode::Narrow(Kind::Views), views());
        assert_eq!(
            labels(&p),
            ["Session", "Agent list", "Jobs", "Review", "Plan", "Files", "Pull request", "Usage", "Pull requests"]
        );
        p.on_action("palette", "next");
        p.on_action("palette", "next");
        assert_eq!(p.on_action("palette", "run"), Some(Outcome::OpenView("jobs")));
    }

    #[test]
    fn a_numbered_reference_can_be_filtered_and_opened_from_the_palette() {
        use mu_front::github::{PrState, RefInfo, RefKind};
        let info = RefInfo {
            kind: RefKind::Pr(PrState::Open),
            title: "Keep the outbox".into(),
            url: "https://github.com/acme/mu/pull/214".into(),
        };
        let mut p = full(vec![action("split", ""), Item::Reference { number: 2, info: info.clone() }]);
        p.type_text("open reference 2");
        assert_eq!(labels(&p), ["Open reference 2: Keep the outbox"]);
        assert_eq!(p.on_action("palette", "run"), Some(Outcome::OpenReference(info)));
    }

    #[test]
    fn picking_a_row_by_index_selects_and_returns_its_outcome() {
        let mut p = Palette::new(Mode::Narrow(Kind::Views), views());
        assert_eq!(p.pick(3), Some(Outcome::OpenView("review")));
        assert_eq!(p.selected, 3);
        assert_eq!(p.pick(99), None);
    }

    #[test]
    fn the_profile_picker_lists_default_and_named_profiles_and_allows_creating_a_new_one() {
        let items = profiles(&["work".into(), "alpha".into()], Some("ephemeral"));
        let mut p = Palette::new(Mode::Narrow(Kind::Profile), items);
        assert_eq!(labels(&p), ["default", "alpha", "ephemeral", "work"]);
        let rows = p.rows();
        assert_eq!(rows[0].section, Some("Profiles"));
        assert_eq!(rows[2].detail, "active");
        assert_eq!(rows[0].detail, "");

        // Selecting an existing profile returns it.
        p.on_action("palette", "next");
        assert_eq!(p.on_action("palette", "run"), Some(Outcome::SwitchProfile(Some("alpha".into()))));

        // Typing a brand-new profile name creates/switches to it.
        p.set_query("staging");
        assert!(p.rows().is_empty());
        assert_eq!(p.on_action("palette", "run"), Some(Outcome::SwitchProfile(Some("staging".into()))));

        // Selecting default switches to None.
        p.set_query("default");
        assert_eq!(p.on_action("palette", "run"), Some(Outcome::SwitchProfile(None)));
    }

    #[test]
    fn the_agent_loader_lists_what_mu_prints() {
        let dir = mu_testutil::tmp();
        let mu = dir.path().join("mu");
        mu_testutil::write_executable(
            &mu,
            "#!/bin/sh\necho '{\"id\":\"a1\",\"cwd\":\"/w/mu\",\"started\":5,\"title\":\"Deploy\",\"waiting\":true,\"running\":false,\"locked\":false,\"clients\":[]}'\n",
        );
        let mu = crate::launch::Mu::with_bin(mu, &mu_common::paths::Home::from_env());
        let items = agents(&crate::launch::list_agents(&mu).unwrap());
        let p = Palette::new(Mode::Agent, items);
        assert_eq!(p.rows()[0].label, "Deploy");
        assert_eq!(p.rows()[0].state, Some(AgentState::NeedsYou));
    }
}
