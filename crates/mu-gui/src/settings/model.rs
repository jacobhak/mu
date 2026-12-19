//! The Settings window's data: the values the panes show, the host data they read, the edit in
//! progress and what a click asks for. Plain data, so the scenes build it from fixtures.
use crate::setup::Start;
use crate::views::memory::MemoryFile;
use crate::views::settings::Pane;
use mu_base::config::{
    AgentGroup, AgentScope, AskLayout, CloseAgent, Configs, DisplayFold, JumpCount, MuDisplay, MuGui, MuNotify,
    MuStatus, NotifyKind, OpenSession, Word,
};
use mu_front::host::keys::KeyFacts;
use mu_front::host::mcp::McpServers;
use mu_front::host::models::{RoleTable, SetTable};
use mu_front::host::startup::Startup;
use mu_front::host::web::WebState;

/// The client's own settings, read from `config.toml` with what the app uses in effect.
#[derive(Clone, Debug, Default)]
pub struct Prefs {
    pub display: MuDisplay,
    pub notify: MuNotify,
    pub status: MuStatus,
    /// `[theme] source`.
    pub theme: String,
    /// The switch `[display] hide_thinking_block` has in effect (on when unset).
    pub hide_thinking: bool,
    /// The switch `[display] smooth_streaming` has in effect (omp's setting when unset).
    pub smooth: bool,
    /// `[gui]`: the agent list and its number keys.
    pub gui: MuGui,
}

impl Prefs {
    pub fn of(cfg: &Configs) -> Self {
        Self {
            display: cfg.mu.display,
            notify: cfg.mu.notify,
            status: cfg.mu.status,
            theme: cfg.gui_theme_source().to_string(),
            hide_thinking: cfg.gui_hides_thinking(),
            smooth: cfg.smooth_streaming(),
            gui: cfg.mu.gui,
        }
    }

    /// A choice's word as config.toml has it now.
    pub fn word(&self, c: Choice) -> &'static str {
        match c {
            Choice::AgentList => self.gui.agent_list.word(),
            Choice::AgentGroup => self.gui.agent_group.word(),
            Choice::JumpCounts => self.gui.jump_counts.word(),
            Choice::OpenSession => self.gui.open_session.word(),
            Choice::AskLayout => self.gui.ask_layout.word(),
            Choice::CloseAgent => self.gui.close_agent.word(),
        }
    }

    /// The fold default: the TUI folds tool output unless `[display] fold = "expanded"`.
    pub fn folded(&self) -> bool {
        !matches!(self.display.fold, Some(DisplayFold::Expanded))
    }

    /// Whether a switch is on as the app has it now.
    pub fn on(&self, sw: Switch) -> bool {
        match sw {
            Switch::HideThinking => self.hide_thinking,
            Switch::Smooth => self.smooth,
            Switch::Fold => self.folded(),
            Switch::Notify(kind) => self.notify.wants(kind),
            Switch::StatusWrap => self.status.wrap,
            Switch::NumberHints => self.gui.number_hints,
            Switch::ShortcutHints => self.gui.shortcut_hints,
            Switch::CloseTileOnStop => self.gui.close_tile_on_stop,
        }
    }
}

/// A setting of a few words, which a click steps through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    /// `[gui] agent_list`.
    AgentList,
    /// `[gui] agent_group`.
    AgentGroup,
    /// `[gui] jump_counts`.
    JumpCounts,
    /// `[gui] open_session`.
    OpenSession,
    /// `[gui] ask_layout`.
    AskLayout,
    /// `[gui] close_agent`.
    CloseAgent,
}

impl Choice {
    pub fn key(self) -> &'static str {
        match self {
            Choice::AgentList => "agent_list",
            Choice::AgentGroup => "agent_group",
            Choice::JumpCounts => "jump_counts",
            Choice::OpenSession => "open_session",
            Choice::AskLayout => "ask_layout",
            Choice::CloseAgent => "close_agent",
        }
    }

    /// The word after `now`, wrapping.
    pub fn next(self, now: &str) -> &'static str {
        fn after<T: Word>(now: &str) -> &'static str {
            let at = T::WORDS.iter().position(|(w, _)| *w == now).map_or(0, |i| i + 1);
            T::WORDS[at % T::WORDS.len()].0
        }
        match self {
            Choice::AgentList => after::<AgentScope>(now),
            Choice::AgentGroup => after::<AgentGroup>(now),
            Choice::JumpCounts => after::<JumpCount>(now),
            Choice::OpenSession => after::<OpenSession>(now),
            Choice::AskLayout => after::<AskLayout>(now),
            Choice::CloseAgent => after::<CloseAgent>(now),
        }
    }

    /// How a word reads in the pane.
    pub fn label(self, word: &str) -> &'static str {
        match (self, word) {
            (Choice::AgentGroup, "state") => "By state",
            (Choice::AgentGroup, "project") => "By project",
            (Choice::AgentGroup, "none") => "Flat",
            (Choice::OpenSession, "fit") => "Fit beside, else new tab",
            (Choice::OpenSession, "replace") => "Replace the focused tile",
            (Choice::OpenSession, "split") => "Split the focused tile",
            (Choice::OpenSession, "tab") => "New tab",
            (Choice::AskLayout, "tile") => "In the session's tile",
            (Choice::AskLayout, "beside") => "In a pane beside it",
            (Choice::CloseAgent, "ask") => "Ask whether to stop it",
            (Choice::CloseAgent, "keep") => "Keep it running",
            (Choice::CloseAgent, "stop") => "Stop it",
            (_, "all") => "All agents",
            (_, "live") => "Running and idle",
            (_, "tab") => "In this tab",
            (_, "project") => "In this project",
            (_, "shown") => "Rows shown",
            (_, "on_screen") => "Rows on screen",
            _ => "",
        }
    }
}

/// The defaults the TUI and the app use when a `[display]` cut-off is unset (docs/config.md).
pub const BASH_TAIL: usize = 10;
pub const DIFF_CUT: usize = 40;
pub const TEXT_CUT: usize = 10;

/// A host's answer to one read: `None` while it is on its way.
pub type Loaded<T> = Option<Result<T, String>>;

/// The host data the host-data panes show, each read from the selected host.
#[derive(Default)]
pub struct Facts {
    pub keys: Loaded<KeyFacts>,
    pub roles: Loaded<RoleTable>,
    pub sets: Loaded<SetTable>,
    pub web: Loaded<WebState>,
    pub mcp: Loaded<McpServers>,
    pub memory: Loaded<Vec<MemoryFile>>,
    pub startup: Loaded<Startup>,
}

/// A switch in a pane. Each one is one key (or, for a notification, one `[notify]` key).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    HideThinking,
    Smooth,
    /// On is folded (the default), off is expanded.
    Fold,
    Notify(NotifyKind),
    StatusWrap,
    NumberHints,
    ShortcutHints,
    CloseTileOnStop,
}

/// A number edited in place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    BashTail,
    DiffCut,
    TextCut,
    WarnPercent,
    WarnTokens,
    ErrPercent,
    ErrTokens,
    ProjectRows,
    MinTileWidth,
    Zoom,
}

impl Field {
    /// The field's value as its editor starts with it: the number, without units.
    pub fn draft(self, p: &Prefs) -> String {
        match self {
            Field::BashTail => p.display.bash_tail.unwrap_or(BASH_TAIL).to_string(),
            Field::DiffCut => p.display.diff_cut.unwrap_or(DIFF_CUT).to_string(),
            Field::TextCut => p.display.text_cut.unwrap_or(TEXT_CUT).to_string(),
            Field::WarnPercent => p.status.warn_percent.to_string(),
            Field::ErrPercent => p.status.err_percent.to_string(),
            Field::WarnTokens => p.status.warn_tokens.to_string(),
            Field::ErrTokens => p.status.err_tokens.to_string(),
            Field::ProjectRows => p.gui.project_rows.to_string(),
            Field::MinTileWidth => p.gui.min_tile_width.to_string(),
            Field::Zoom => p.gui.zoom.to_string(),
        }
    }
}

/// The row a note is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum At {
    Switch(Switch),
    /// A row that opens a flow, with the item it opens on.
    Open(Row, Option<String>),
}

/// What the last click or write said: shown under the row it was about (`at`), or at the foot of the pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub at: Option<At>,
    pub note: crate::ux::Note,
}

/// A number being typed. `error` is the validator's message for the last Enter; the edit stays open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Editing {
    pub field: Field,
    pub draft: String,
    pub error: Option<String>,
}

/// What a click or a key asks of the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Msg {
    Pane(Pane),
    /// The host picker's next host.
    NextHost,
    Toggle(Switch),
    Begin(Field),
    /// Steps a choice to its next word and saves it.
    Cycle(Choice),
    /// Applies a theme and saves it (`[theme] source`).
    Theme(&'static str),
    /// Focuses the keys search.
    Search,
    /// Highlights a row of the keys table; on the highlighted row, records a new chord for it.
    Record(usize),
    /// Drops the highlighted row's own binding.
    Reset,
    /// A row that opens a setup flow.
    Open(Row),
    /// A row of one item (a key, a role, a server, a memory file): the flow opens on that item, by its label.
    OpenAt(Row, String),
}

/// The rows that open a setup flow on a session of the selected host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    ChatGpt,
    ApiKey,
    Custom,
    AddCustom,
    LogIn,
    Dependencies,
    LogOut,
    Role,
    Sets,
    WebBackend,
    McpServer,
    McpAdd,
    McpImport,
    MemoryFile,
    MemoryHistory,
    /// What omp or pi has that can be copied.
    ImportOffer,
    /// This project's MCP servers that wait for trust.
    TrustOffer,
}

impl Row {
    /// The flow the row opens. Every row drawn has one: a row with no flow is not drawn.
    pub fn start(self) -> Start {
        match self {
            Row::ChatGpt => Start::ChatGpt,
            Row::ApiKey | Row::Custom | Row::AddCustom | Row::LogIn => Start::Login,
            Row::Dependencies => Start::Dependencies,
            Row::LogOut => Start::Logout,
            Row::Role => Start::Models,
            Row::Sets => Start::ModelSets,
            Row::WebBackend => Start::Web,
            Row::McpServer => Start::Mcp,
            Row::McpAdd => Start::McpAdd,
            Row::McpImport => Start::McpImport,
            Row::MemoryFile | Row::MemoryHistory => Start::Memory,
            Row::ImportOffer => Start::ImportOffer,
            Row::TrustOffer => Start::TrustOffer,
        }
    }
}

/// Starts a flow on a session of `host` (the shell's job); the error is the note the window shows.
/// The third argument is the label of the item the flow opens on, when the click was on one.
pub type Launch = std::rc::Rc<dyn Fn(&str, Start, Option<String>, &mut gpui::App) -> Result<(), String>>;

/// Hands the app's window the config Settings has just written, so its theme and keys apply now.
pub type Apply = std::rc::Rc<dyn Fn(&mu_base::config::Configs, &mut gpui::App)>;

/// A row's click: the flow starts through `launch`, or the note says why not.
pub fn open_row(
    launch: impl FnOnce(&str, Start, Option<String>) -> Result<(), String>,
    host: Option<&str>,
    row: Row,
    item: Option<String>,
) -> Result<(), String> {
    let Some(host) = host else { return Err("Open a session first.".into()) };
    launch(host, row.start(), item)
}
