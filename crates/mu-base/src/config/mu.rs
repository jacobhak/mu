//! mu's own `config.toml` sections (`[retry]` is in `retry.rs`).

use super::retry::MuRetry;
use crate::permissions::{PermissionMode, RuleSet};
use crate::usage_line::{ITEM_NAMES, UsageItems};
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct MuConfig {
    pub predict: MuPredict,
    pub ask: MuAsk,
    pub theme: MuTheme,
    pub display: MuDisplay,
    pub update: MuUpdate,
    pub edit: MuEdit,
    pub retry: MuRetry,
    pub mcp: MuMcp,
    pub gateway: MuGateway,
    pub secrets: MuSecrets,
    pub status: MuStatus,
    pub task: MuTask,
    pub agent: MuAgent,
    pub sessions: MuSessions,
    pub keys: MuKeys,
    pub cwd: MuCwd,
    pub github: MuGithub,
    /// `[permissions]`, parsed by `load_permissions` rather than serde.
    #[serde(skip)]
    pub permissions: MuPermissions,
    pub bell: MuBell,
    /// The switches that ring: `[notify]`, or `[bell]` when there is no `[notify]`. `load_mu` sets it.
    #[serde(skip)]
    pub notify: MuNotify,
    pub claude: MuClaude,
    pub antigravity: MuAntigravity,
    pub codex: MuCodex,
    pub gui: MuGui,
    pub autocompact: MuAutocompact,
    pub images: MuImages,
    pub paste: MuPaste,
    pub providers: MuProviders,
    pub experiment: MuExperiment,
    /// `[remote.NAME]`: the SSH hosts `mu remote` reaches. Read from the profile's own config files only, never a
    /// project's: listing a host here is what trusts it.
    #[serde(skip)]
    pub remote: BTreeMap<String, MuRemote>,
}

impl MuConfig {
    /// The commands that list agents on other machines: `[sessions] sources` when set (`[]` included), else
    /// `mu remote rows` when a `[remote.NAME]` is configured and a `mu` binary is found.
    pub fn session_sources(&self) -> Vec<Vec<String>> {
        self.sessions.sources_for(!self.remote.is_empty())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MuRemote {
    pub host: String,
    #[serde(default)]
    pub state_key: Option<String>,
}

/// The `[remote]` table: each entry that parses and names a usable host. The others are skipped with a warning.
pub(super) fn parse_remotes(table: Option<&toml::Value>, warn: &mut Vec<String>) -> BTreeMap<String, MuRemote> {
    let mut out = BTreeMap::new();
    let Some(table) = table else { return out };
    let Some(table) = table.as_table() else {
        warn.push("config.toml: ignoring [remote]: expected a table of [remote.NAME] sections".to_string());
        return out;
    };
    for (name, value) in table {
        if name == "local"
            || name.is_empty()
            || name.starts_with('-')
            || !name.bytes().all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        {
            warn.push(format!("config.toml: ignoring invalid or reserved remote name {name:?}"));
            continue;
        }
        match value.clone().try_into::<MuRemote>() {
            Ok(r) if r.host.is_empty() || r.host.contains(char::is_whitespace) || r.host.starts_with('-') => {
                warn.push(format!("config.toml: ignoring [remote.{name}]: host {:?} is not an ssh host alias", r.host));
            }
            Ok(r) => {
                out.insert(name.clone(), r);
            }
            Err(e) => warn.push(format!("config.toml: ignoring [remote.{name}]: {e}")),
        }
    }
    out
}

/// `[gui]`: the desktop app's agent list in the left bar, and what the agent number keys (`agent_N`) reach.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct MuGui {
    /// Which agents the list shows.
    #[serde(deserialize_with = "lenient")]
    pub agent_list: AgentScope,
    /// Whether the list is one flat list of sessions or grouped under project folders.
    #[serde(deserialize_with = "lenient")]
    pub agent_group: AgentGroup,
    /// With `agent_group = "project"`: the agents a project lists before its "Show more" row; 0 lists them all.
    pub project_rows: usize,
    /// Which rows `agent_N` counts.
    #[serde(deserialize_with = "lenient")]
    pub jump_counts: JumpCount,
    /// The numbers beside the agents while the number keys' modifier is held.
    pub number_hints: bool,
    /// The primary keyboard shortcut beside each control that has one.
    pub shortcut_hints: bool,
    /// Where a session opened from the agent list, the palette or the number keys goes.
    #[serde(deserialize_with = "lenient")]
    pub open_session: OpenSession,
    /// With `open_session = "fit"`: the narrowest a tile may get, in logical pixels, before a new tab opens instead.
    pub min_tile_width: usize,
    /// Where an ask option's artifact (an image, a document or a page) is shown.
    #[serde(deserialize_with = "lenient")]
    pub ask_layout: AskLayout,
    /// The desktop app's size, as a percentage of its natural size (Cmd/Ctrl +, − and 0).
    pub zoom: u16,
    #[serde(deserialize_with = "lenient")]
    pub close_agent: CloseAgent,
    /// Whether Stop Agent also closes the agent's tile.
    pub close_tile_on_stop: bool,
    /// Which keyboard layout the app's shortcuts follow on Linux; macOS always uses its own.
    #[serde(deserialize_with = "lenient")]
    pub keyboard: Keyboard,
}

impl Default for MuGui {
    fn default() -> Self {
        Self {
            agent_list: AgentScope::Tab,
            agent_group: AgentGroup::State,
            project_rows: 5,
            jump_counts: JumpCount::Shown,
            number_hints: true,
            shortcut_hints: true,
            open_session: OpenSession::Fit,
            min_tile_width: 500,
            ask_layout: AskLayout::Tile,
            zoom: 100,
            close_agent: CloseAgent::Ask,
            close_tile_on_stop: true,
            keyboard: Keyboard::Mac,
        }
    }
}

/// `[gui] keyboard`: the shortcut set the desktop app uses on Linux.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Keyboard {
    /// The macOS shortcuts, with the physical Super key as Command (`Super+T`, `Ctrl+1`, `Super+Enter`), shown as
    /// `⌘T`. The `Ctrl+Shift` alternatives stay bound.
    #[default]
    Mac,
    /// Linux's own: `Ctrl+Shift+T`, `Alt+1`, `Ctrl+Enter`, shown as words.
    Native,
}

impl Word for Keyboard {
    const WORDS: &'static [(&'static str, Self)] = &[("mac", Self::Mac), ("native", Self::Native)];
}

/// `[gui] close_agent` applies only to agents listed as idle when their last tile closes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CloseAgent {
    /// The app asks whether to stop it.
    #[default]
    Ask,
    Keep,
    Stop,
}

impl Word for CloseAgent {
    const WORDS: &'static [(&'static str, Self)] = &[("ask", Self::Ask), ("keep", Self::Keep), ("stop", Self::Stop)];
}

/// `[gui] ask_layout`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AskLayout {
    /// The artifact fills the session tile's body; the question's strip is in its dock.
    #[default]
    Tile,
    /// The artifact is a pane beside the session tile and follows the highlighted option.
    Beside,
}

/// `[gui] open_session`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OpenSession {
    /// A new column beside the others while each stays `min_tile_width` wide, else a new tab.
    #[default]
    Fit,
    /// The focused tile.
    Replace,
    /// A split of the focused tile.
    Split,
    /// A new tab.
    Tab,
}

/// `[gui] agent_group`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AgentGroup {
    /// Sections by session state: Needs you, Working, Idle, Recent.
    #[default]
    State,
    /// Folders, one per project, with the sessions under them.
    Project,
    /// One list of sessions, newest activity first.
    None,
}

/// `[gui] agent_list`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AgentScope {
    /// Every agent, and the ended sessions.
    All,
    /// The agents that run, wait or idle; no ended sessions.
    Live,
    /// The agents the tiles of the tab on show hold.
    #[default]
    Tab,
    /// The agents in the focused session's project.
    Project,
}

/// `[gui] jump_counts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum JumpCount {
    /// The rows the list draws: a folded project's and those behind "Show more" are not counted.
    #[default]
    Shown,
    /// The rows on screen now, as the list is scrolled.
    OnScreen,
}

/// A setting's word in `config.toml`, and back.
pub trait Word: Sized + Copy + Default + PartialEq + 'static {
    const WORDS: &'static [(&'static str, Self)];

    fn word(self) -> &'static str {
        Self::WORDS.iter().find(|(_, v)| *v == self).map_or("", |(w, _)| w)
    }
}

impl Word for AgentScope {
    const WORDS: &'static [(&'static str, Self)] =
        &[("all", Self::All), ("live", Self::Live), ("tab", Self::Tab), ("project", Self::Project)];
}

impl Word for AgentGroup {
    const WORDS: &'static [(&'static str, Self)] =
        &[("state", Self::State), ("project", Self::Project), ("none", Self::None)];
}

impl Word for JumpCount {
    const WORDS: &'static [(&'static str, Self)] = &[("shown", Self::Shown), ("on_screen", Self::OnScreen)];
}

impl Word for AskLayout {
    const WORDS: &'static [(&'static str, Self)] = &[("tile", Self::Tile), ("beside", Self::Beside)];
}

impl Word for OpenSession {
    const WORDS: &'static [(&'static str, Self)] =
        &[("fit", Self::Fit), ("replace", Self::Replace), ("split", Self::Split), ("tab", Self::Tab)];
}

#[cfg(test)]
mod gui_tests {
    use super::*;

    #[test]
    fn the_gui_table_reads_its_words_and_a_bad_one_keeps_the_default() {
        let read = |s: &str| toml::from_str::<MuConfig>(s).expect("parses").gui;
        assert_eq!(read(""), MuGui::default());
        let g = read(
            "[gui]\nagent_list = \"project\"\nagent_group = \"project\"\nproject_rows = 0\njump_counts = \"on_screen\"\nnumber_hints = false\nshortcut_hints = false\nopen_session = \"split\"\nmin_tile_width = 640\nzoom = 125",
        );
        assert_eq!(
            g,
            MuGui {
                agent_list: AgentScope::Project,
                agent_group: AgentGroup::Project,
                project_rows: 0,
                jump_counts: JumpCount::OnScreen,
                number_hints: false,
                shortcut_hints: false,
                open_session: OpenSession::Split,
                min_tile_width: 640,
                ask_layout: AskLayout::Tile,
                zoom: 125,
                close_agent: CloseAgent::Ask,
                close_tile_on_stop: true,
                keyboard: Keyboard::Mac,
            }
        );
        assert!(!read("[gui]\nclose_tile_on_stop = false").close_tile_on_stop);
        assert_eq!(read("").keyboard, Keyboard::Mac);
        assert_eq!(read("[gui]\nkeyboard = \"native\"").keyboard, Keyboard::Native);
        assert_eq!(read("[gui]\nkeyboard = \"dvorak\"").keyboard, Keyboard::Mac);
        assert_eq!(read("[gui]\nclose_agent = \"keep\"").close_agent, CloseAgent::Keep);
        assert_eq!(read("[gui]\nclose_agent = \"stop\"").close_agent, CloseAgent::Stop);
        assert_eq!(read("[gui]\nclose_agent = \"never\"").close_agent, CloseAgent::Ask);
        assert_eq!(read("[gui]\nask_layout = \"beside\"").ask_layout, AskLayout::Beside);
        assert_eq!(read("[gui]\nask_layout = \"left\"").ask_layout, AskLayout::Tile);
        assert_eq!(read("[gui]\nagent_list = \"everything\"").agent_list, AgentScope::Tab);
        assert_eq!(read("[gui]\nagent_group = \"folders\"").agent_group, AgentGroup::State);
        assert_eq!(read("[gui]\nopen_session = \"bogus\"").open_session, OpenSession::Fit);
        assert_eq!(read("").min_tile_width, 500);
        assert_eq!(read("").zoom, 100);
        assert!(MuGui::default().shortcut_hints && read("").shortcut_hints);
        assert_eq!(AgentScope::Live.word(), "live");
    }
}

/// A word of `T::WORDS`; anything else reads as the default rather than failing the file.
fn lenient<'de, D: serde::Deserializer<'de>, T: Word>(d: D) -> Result<T, D::Error> {
    let s = Option::<String>::deserialize(d)?;
    Ok(s.and_then(|s| T::WORDS.iter().find(|(w, _)| *w == s).map(|(_, v)| *v)).unwrap_or_default())
}

/// `[autocompact]`: compact a session that has been idle for `after_idle` (`"4m"`, `"55m"`) since its
/// last reply, so the next request sends a summary instead of the whole context. Pick a duration
/// shorter than the provider's prompt cache lifetime: the summary is then made while the cache is
/// still warm. Off unless `after_idle` is set. Only a context of more than `min_tokens` is compacted.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct MuAutocompact {
    pub after_idle: Option<String>,
    pub min_tokens: u64,
}

impl Default for MuAutocompact {
    fn default() -> Self {
        Self { after_idle: None, min_tokens: 200_000 }
    }
}

impl MuAutocompact {
    /// How long a session stays idle before it is compacted; `None` when off or not a positive duration.
    pub fn after_idle(&self) -> Option<std::time::Duration> {
        super::parse_duration(self.after_idle.as_deref()?).filter(|d| !d.is_zero())
    }
}

pub(super) fn check_usage_items(display: &toml::Value, warn: &mut Vec<String>) {
    let items = display.get("usage").and_then(|u| u.get("items")).and_then(|i| i.as_array());
    for name in items.into_iter().flatten().filter_map(|n| n.as_str()) {
        if !ITEM_NAMES.contains(&name) {
            warn.push(format!("config.toml: [display.usage] items has no {name:?}"));
        }
    }
}

pub(super) fn check_autocompact(a: &MuAutocompact, warn: &mut Vec<String>) {
    if let Some(v) = &a.after_idle
        && v.trim() != "off"
        && a.after_idle().is_none()
    {
        warn.push(format!(
            "config.toml: [autocompact] after_idle {v:?} is not a positive duration such as 4m or 55m; automatic \
             compaction of idle sessions is off"
        ));
    }
}

/// `[images]`: what happens when a conversation holds more images than a request may carry.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct MuImages {
    /// The oldest images are dropped in steps of this percent of the provider's limit; 0 drops only
    /// the excess.
    pub eviction_step: u32,
}

impl Default for MuImages {
    fn default() -> Self {
        Self { eviction_step: 25 }
    }
}

/// `[paste]`: what happens to a large block pasted into a prompt.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct MuPaste {
    /// A pasted block of more lines than this is saved in the session's private storage and the
    /// prompt names the file instead; 0 keeps every paste inline.
    pub auto_file_threshold: usize,
}

impl Default for MuPaste {
    fn default() -> Self {
        Self { auto_file_threshold: 2000 }
    }
}

/// `[providers]`: request options forwarded to the providers that take them.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct MuProviders {
    pub cache_retention: CacheRetention,
    pub anthropic: MuAnthropic,
}

/// `[providers.anthropic]`: the Anthropic Messages wire, direct or through the gateway.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct MuAnthropic {
    /// Save each refused request and its reply under `~/.mu/logs/refusals/`.
    pub dump_refusals: bool,
}

/// Prompt-cache routing and retention for OpenAI-compatible requests.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CacheRetention {
    /// Isolate side requests and omit explicit Responses cache directives.
    None,
    /// 30 minutes for the shared prompt-cache head.
    #[default]
    Short,
    /// 12 hours, on OpenAI GPT-5.6+ with an API key.
    Long,
}

/// `[claude]`: local Claude Code CLI runtime (`claude-code/<alias-or-id>` models).
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct MuClaude {
    /// Set to `false` to hide Claude Code models and disable probing/spawning.
    pub enabled: bool,
    /// Optional executable path or program name (defaults to `claude` on `PATH`).
    /// Relative paths with separators resolve against mu's config directory, never the project cwd.
    pub command: Option<String>,
    /// Optional `CLAUDE_CONFIG_DIR` override (otherwise inherited from the environment or CLI default).
    pub config_dir: Option<std::path::PathBuf>,
}

impl Default for MuClaude {
    fn default() -> Self {
        Self { enabled: true, command: None, config_dir: None }
    }
}

/// `[antigravity]`: local Antigravity CLI ACP runtime (`antigravity/<model>` models).
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct MuAntigravity {
    /// Set to `false` to hide Antigravity models and disable probing/spawning.
    pub enabled: bool,
    /// Optional executable path or program name (defaults to `antigravity` or `agy` on `PATH`).
    /// Relative paths with separators resolve against mu's config directory, never the project cwd.
    pub command: Option<String>,
    /// Optional `--gemini-dir` override (otherwise Antigravity's default `.gemini` under `$HOME`).
    pub gemini_dir: Option<std::path::PathBuf>,
    /// Optional `--app-data-dir` relative directory name (must not be absolute).
    pub app_data_dir: Option<String>,
}

impl Default for MuAntigravity {
    fn default() -> Self {
        Self { enabled: true, command: None, gemini_dir: None, app_data_dir: None }
    }
}

/// `[codex]`: local Codex CLI app-server runtime (`codex/<model>` models).
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct MuCodex {
    /// Set to `false` to hide Codex models and disable probing/spawning.
    pub enabled: bool,
    /// Optional executable path or program name (defaults to `codex` on `PATH`).
    /// Relative paths with separators resolve against mu's config directory, never the project cwd.
    pub command: Option<String>,
}

impl Default for MuCodex {
    fn default() -> Self {
        Self { enabled: true, command: None }
    }
}

/// `[cwd]`: `restore = false` keeps the working directory where `/cd` or the model's `set_cwd` left it
/// when `/new` starts a session or mu quits; by default both go back to the directory mu started in.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(default)]
pub struct MuCwd {
    pub restore: bool,
}

impl Default for MuCwd {
    fn default() -> Self {
        Self { restore: true }
    }
}

/// `[github]`: the GitHub pull request features. `enabled = false` turns them all off; `draft = true` tells the agent
/// to open the PRs it creates as drafts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct MuGithub {
    pub enabled: bool,
    pub draft: bool,
}

impl Default for MuGithub {
    fn default() -> Self {
        Self { enabled: true, draft: false }
    }
}

/// `[sessions]`: `sources` are commands that list agents on other machines for the Sessions tab.
/// Each prints JSON lines in the shape of `mu agent list --json`, plus `host` and `hint` (and
/// optionally `attach`, a command that opens the row); see docs/remote-contracts.md. Unset, the list is
/// `mu remote rows` when `[remote.NAME]` hosts are configured; any list, `[]` included, replaces that.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct MuSessions {
    pub sources: Option<Vec<Vec<String>>>,
}

impl MuSessions {
    /// The commands to run: the configured ones, else `mu remote rows` when `hosts` is true.
    pub(super) fn sources_for(&self, hosts: bool) -> Vec<Vec<String>> {
        if let Some(s) = &self.sources {
            return s.clone();
        }
        if !hosts {
            return Vec::new();
        }
        let exe = std::env::current_exe().ok();
        let found =
            mu_binary(std::env::var_os("MU_BIN").as_deref(), exe.as_deref(), std::env::var_os("PATH").as_deref());
        found.map(|p| vec![vec![p.to_string_lossy().into_owned(), "remote".into(), "rows".into()]]).unwrap_or_default()
    }
}

/// The `mu` binary to run `remote rows` with: `MU_BIN`, this executable when it is `mu`, else the `mu` beside it
/// (the desktop app is `mu-gui`) or on the `PATH`.
fn mu_binary(
    env: Option<&std::ffi::OsStr>,
    exe: Option<&std::path::Path>,
    path: Option<&std::ffi::OsStr>,
) -> Option<std::path::PathBuf> {
    use std::path::{Path, PathBuf};
    if let Some(p) = env.filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p));
    }
    if let Some(exe) = exe.filter(|e| e.file_name().is_some_and(|n| n == "mu")) {
        return Some(exe.to_path_buf());
    }
    exe.and_then(Path::parent)
        .map(Path::to_path_buf)
        .into_iter()
        .chain(path.into_iter().flat_map(std::env::split_paths))
        .map(|d| d.join("mu"))
        .find(|p| p.is_file())
}

/// `[keys.<context>]`: `action = "chord"` or `action = ["chord", ...]`. The UI owns the context and
/// action names and the chord syntax (docs/keys.md); this only carries the table.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(transparent)]
pub struct MuKeys(pub std::collections::BTreeMap<String, std::collections::BTreeMap<String, KeySpec>>);

/// One binding: a chord, or a list of them (empty: the action is unbound).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum KeySpec {
    One(String),
    Many(Vec<String>),
}

impl KeySpec {
    pub fn chords(&self) -> Vec<&str> {
        match self {
            Self::One(s) => vec![s.as_str()],
            Self::Many(v) => v.iter().map(String::as_str).collect(),
        }
    }
}

/// `[permissions]`: which tool calls may run without asking, and the rules that override it.
#[derive(Debug, Clone)]
pub struct MuPermissions {
    pub mode: PermissionMode,
    /// The built-in read-only command set counts as tier read.
    pub readonly_bash: bool,
    pub rules: RuleSet,
}

impl Default for MuPermissions {
    fn default() -> Self {
        Self { mode: PermissionMode::Yolo, readonly_bash: true, rules: RuleSet::default() }
    }
}

pub(super) fn load_permissions(v: &toml::Value, warn: &mut Vec<String>) -> MuPermissions {
    let mut p = MuPermissions::default();
    let Some(t) = v.as_table() else {
        warn.push("config.toml: [permissions] is not a table; ignored".to_string());
        return p;
    };
    match t.get("mode") {
        None => {}
        Some(v) => {
            let s = v.as_str();
            match s.and_then(PermissionMode::parse) {
                Some(m) => p.mode = m,
                None => {
                    p.mode = PermissionMode::Ask;
                    warn.push(format!(
                        "config.toml: [permissions] mode \"{}\" is not ask, edits or yolo; using ask",
                        s.map_or_else(|| v.to_string(), str::to_string)
                    ));
                }
            }
        }
    }
    match t.get("readonly_bash") {
        None => {}
        Some(toml::Value::Boolean(b)) => p.readonly_bash = *b,
        Some(v) => warn.push(format!("config.toml: [permissions] readonly_bash {v} is not true or false; using true")),
    }
    match t.get("rules") {
        None => {}
        Some(v) => match v.as_table() {
            Some(table) => p.rules = RuleSet::parse(table, "config.toml", warn),
            None => warn.push("config.toml: [permissions] rules is not a table; ignored".to_string()),
        },
    }
    p
}

/// `[bell]`: which events ring the terminal. `turn_end`: a turn you typed ends with no background
/// command or subagent running. `attention`: a running turn needs you (`ask`, an approval, plan
/// review). omp's `completion.notify = off` silences both.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(default)]
pub struct MuBell {
    pub turn_end: bool,
    pub attention: bool,
}

impl Default for MuBell {
    fn default() -> Self {
        Self { turn_end: true, attention: true }
    }
}

/// `[notify]`: one switch per event that rings the terminal (the TUI) or posts a notice (the app).
/// Without this table `[bell]` sets `request` and `turn_end` (`MuNotify::from_bell`); with it, `[bell]`
/// is ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct MuNotify {
    /// A running turn needs you: a question, an approval, a plan review or web setup.
    pub request: bool,
    /// A turn you typed ends with no background command or subagent running.
    pub turn_end: bool,
    /// A turn ends on a fatal error.
    pub turn_failed: bool,
    /// A background job or subagent finishes.
    pub job_done: bool,
    /// An agent's state is sealed and needs unlocking.
    pub locked: bool,
    pub pr_checks_failed: bool,
    pub pr_review: bool,
    pub pr_merged: bool,
}

impl Default for MuNotify {
    fn default() -> Self {
        Self {
            request: true,
            turn_end: true,
            turn_failed: false,
            job_done: false,
            locked: false,
            pr_checks_failed: true,
            pr_review: true,
            pr_merged: false,
        }
    }
}

/// What a notice is for: one per `[notify]` switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotifyKind {
    Request,
    TurnEnd,
    TurnFailed,
    JobDone,
    Locked,
    PrChecksFailed,
    PrReview,
    PrMerged,
}

impl MuNotify {
    /// The switches `[bell]` implies when there is no `[notify]`: `attention` is `request`, `turn_end` is `turn_end`.
    pub fn from_bell(bell: MuBell) -> Self {
        Self { request: bell.attention, turn_end: bell.turn_end, ..Self::default() }
    }

    /// Whether a notice of `kind` is switched on.
    pub fn wants(&self, kind: NotifyKind) -> bool {
        match kind {
            NotifyKind::Request => self.request,
            NotifyKind::TurnEnd => self.turn_end,
            NotifyKind::TurnFailed => self.turn_failed,
            NotifyKind::JobDone => self.job_done,
            NotifyKind::Locked => self.locked,
            NotifyKind::PrChecksFailed => self.pr_checks_failed,
            NotifyKind::PrReview => self.pr_review,
            NotifyKind::PrMerged => self.pr_merged,
        }
    }
}

/// `[status]`: when the footer's context share turns warning or error colour. A level is reached at
/// its percent of the window or its token count, whichever is lower. `wrap = true` flows a footer
/// that does not fit onto further lines instead of dropping segments.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(default)]
pub struct MuStatus {
    pub warn_percent: f64,
    pub warn_tokens: u64,
    pub err_percent: f64,
    pub err_tokens: u64,
    pub wrap: bool,
}

impl Default for MuStatus {
    fn default() -> Self {
        Self { warn_percent: 50.0, warn_tokens: 270_000, err_percent: 70.0, err_tokens: 500_000, wrap: false }
    }
}

/// Puts back the default for a `[status]` value that is not a percentage above 0 and up to 100, or
/// a token count of at least 1.
pub(super) fn check_status(s: &mut MuStatus, warn: &mut Vec<String>) {
    let d = MuStatus::default();
    for (key, v, default) in
        [("warn_percent", &mut s.warn_percent, d.warn_percent), ("err_percent", &mut s.err_percent, d.err_percent)]
    {
        if !(v.is_finite() && *v > 0.0 && *v <= 100.0) {
            warn.push(format!(
                "config.toml: [status] {key} {v} is not a percentage above 0 and up to 100; using {default}"
            ));
            *v = default;
        }
    }
    for (key, v, default) in
        [("warn_tokens", &mut s.warn_tokens, d.warn_tokens), ("err_tokens", &mut s.err_tokens, d.err_tokens)]
    {
        if *v == 0 {
            warn.push(format!("config.toml: [status] {key} must be at least 1; using {default}"));
            *v = default;
        }
    }
}

/// `[ask]`: `nudge = false` turns off the reminder to use `ask` when a turn ends with a decision question in prose.
#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct MuAsk {
    pub nudge: bool,
}

impl Default for MuAsk {
    fn default() -> Self {
        Self { nudge: true }
    }
}

/// `[task]`: a subagent's soft request budget. Crossing it steers a wrap-up notice (`budget_notice`);
/// at 1.5x the run is stopped and asked for its partial result; 0 turns the guard off. A `scout` is
/// capped at 100 however high the budget is, as in omp.
#[derive(Debug, PartialEq, Deserialize)]
#[serde(default)]
pub struct MuTask {
    pub soft_request_budget: u32,
    pub budget_notice: bool,
    /// Subagents started together write a shared prompt-cache head once: the first sends, its
    /// siblings wait for its first output.
    pub prompt_cache_fanout: bool,
    /// Agent name → the MCP servers it and its descendants may use (`mcp::server_scope`); an entry
    /// replaces the agent file's `mcp:`.
    pub agent_mcp: BTreeMap<String, serde_json::Value>,
    /// How often the parent of a background subagent is told it still runs (a duration, or "off").
    pub running_notice: String,
}

const RUNNING_NOTICE: std::time::Duration = std::time::Duration::from_secs(30 * 60);

impl Default for MuTask {
    fn default() -> Self {
        Self {
            soft_request_budget: 200,
            budget_notice: true,
            prompt_cache_fanout: false,
            agent_mcp: BTreeMap::new(),
            running_notice: "30m".into(),
        }
    }
}

impl MuTask {
    /// `None` when off ("off" or zero); a value that is no duration keeps the 30-minute default.
    pub fn running_notice(&self) -> Option<std::time::Duration> {
        let v = self.running_notice.trim();
        if v == "off" {
            return None;
        }
        Some(super::parse_duration(v).unwrap_or(RUNNING_NOTICE)).filter(|d| !d.is_zero())
    }
}

pub(super) fn check_task(t: &MuTask, warn: &mut Vec<String>) {
    let v = t.running_notice.trim();
    if v != "off" && super::parse_duration(v).is_none() {
        warn.push(format!(
            "config.toml: [task] running_notice {v:?} is not a duration such as 30m or \"off\"; using 30m"
        ));
    }
}

/// `[agent]`: what `mu agent` does when a question or approval waits and no client is attached.
/// `notify_command` is run (under `sh -c`) with the session id and a one-line summary as `$1` and
/// `$2`; `approval_timeout` is the seconds after which a waiting approval is answered `Unavailable`
/// (a waiting question is cancelled); 0 (the default) waits for ever. `idle_stop` (a duration, as
/// `retry`'s) ends the agent once no turn runs, nothing waits and no connection is open for that long; the
/// session resumes like any other. `state_key = "ssh"` encrypts the agent's credentials at rest under a key a
/// client unlocks with its SSH key; `state_key_file` and `state_key_command` give an unattended 32-byte key
/// instead (the file wins), and imply encryption.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct MuAgent {
    pub notify_command: Option<String>,
    pub approval_timeout: u64,
    pub idle_stop: Option<String>,
    pub state_key: StateKey,
    pub state_key_file: Option<String>,
    pub state_key_command: Option<String>,
}

impl Default for MuAgent {
    fn default() -> Self {
        Self {
            notify_command: None,
            approval_timeout: 0,
            idle_stop: Some("10m".into()),
            state_key: StateKey::default(),
            state_key_file: None,
            state_key_command: None,
        }
    }
}

impl MuAgent {
    pub fn idle_stop_duration(&self) -> Result<Option<std::time::Duration>, &str> {
        match self.idle_stop.as_deref() {
            None => Ok(None),
            Some(s) if s.trim() == "off" => Ok(None),
            Some(s) => super::parse_duration(s).map(Some).ok_or(s),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StateKey {
    #[default]
    Off,
    Ssh,
}

/// `[mcp]`: `lifetime` of MCP server processes (`session`, `idle:10m`, `call`); default `session`.
#[derive(Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct MuMcp {
    pub lifetime: String,
}

/// `[gateway]`: `plugin` names the installed plugin that serves as the gateway; unset, the only
/// loaded plugin with `provider = "gateway"` (several and none named: no gateway).
#[derive(Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct MuGateway {
    pub plugin: Option<String>,
}

/// `[edit]`: `mode = "sloppy"` (default, find/replace by text) or `"hashline"` (line numbers under a tag).
#[derive(Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct MuEdit {
    pub mode: String,
}

/// `[experiment]`: `tools` puts new sessions into the tool-set A/B test (docs/tool-experiment.md).
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct MuExperiment {
    pub tools: ToolsExperiment,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolsExperiment {
    #[default]
    Off,
    Control,
    Shell,
    Random,
}

/// The tool set a session runs with in the A/B test. `Shell` drops `grep`, `glob` and `write`
/// and lets the model use the shell for them; `Control` is the usual set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolArm {
    Control,
    Shell,
}

impl ToolArm {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Control => "control",
            Self::Shell => "shell",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "control" => Some(Self::Control),
            "shell" => Some(Self::Shell),
            _ => None,
        }
    }
}

impl ToolsExperiment {
    /// The arm of a new session; `None` when the experiment is off. `Random` is a fair coin per call.
    pub fn pick(self) -> Option<ToolArm> {
        match self {
            Self::Off => None,
            Self::Control => Some(ToolArm::Control),
            Self::Shell => Some(ToolArm::Shell),
            Self::Random => {
                Some(if uuid::Uuid::new_v4().as_bytes()[0] & 1 == 0 { ToolArm::Control } else { ToolArm::Shell })
            }
        }
    }
}

/// `[update]`: `check = false` turns off the daily release check at startup.
#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct MuUpdate {
    pub check: bool,
}

impl Default for MuUpdate {
    fn default() -> Self {
        Self { check: true }
    }
}

/// `[secrets]`: `env` names extra environment variables whose values count as secrets. Redaction
/// itself cannot be turned off.
#[derive(Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct MuSecrets {
    pub env: Vec<String>,
}

/// `[display]`: settings that otherwise come from omp's `config.yml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct MuDisplay {
    /// Hide the model's thinking blocks; unset follows omp's `hideThinkingBlock`.
    pub hide_thinking_block: Option<bool>,
    /// Write URLs in the assistant's replies as clickable terminal hyperlinks (OSC 8).
    pub hyperlinks: bool,
    /// Reveal streamed text at a steady pace; unset follows omp's `display.smoothStreaming`.
    pub smooth_streaming: Option<bool>,
    /// Whether blocks start folded or expanded: `"folded"` (the default) or `"expanded"`; anything
    /// else reads as unset.
    #[serde(deserialize_with = "lenient_fold")]
    pub fold: Option<DisplayFold>,
    /// The last lines of a bash card's output (default 10).
    pub bash_tail: Option<usize>,
    /// The last lines of a `write` or `edit` call's body while it streams (default 12).
    pub stream_tail: Option<usize>,
    /// The lines of a plain text result (default 10).
    pub text_cut: Option<usize>,
    /// The lines of an error (default 10).
    pub error_lines: Option<usize>,
    /// The last lines of a bash job's output under its row (default 8).
    pub job_tail: Option<usize>,
    /// The rows of a diff (default 40).
    pub diff_cut: Option<usize>,
    /// `[display.usage]`: the usage lines under replies.
    pub usage: MuUsageLines,
}

/// `[display.usage]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct MuUsageLines {
    pub enabled: bool,
    pub items: UsageItems,
}

impl Default for MuUsageLines {
    fn default() -> Self {
        Self { enabled: true, items: UsageItems::TURN }
    }
}

impl MuUsageLines {
    /// What the lines hold; nothing while they are off.
    pub fn shown(self) -> UsageItems {
        if self.enabled { self.items } else { UsageItems::default() }
    }
}

impl Default for MuDisplay {
    fn default() -> Self {
        Self {
            hide_thinking_block: None,
            hyperlinks: true,
            smooth_streaming: None,
            fold: None,
            bash_tail: None,
            stream_tail: None,
            text_cut: None,
            error_lines: None,
            job_tail: None,
            diff_cut: None,
            usage: MuUsageLines::default(),
        }
    }
}

/// `[display] fold`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayFold {
    Folded,
    Expanded,
}

fn lenient_fold<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<DisplayFold>, D::Error> {
    Ok(match Option::<String>::deserialize(d)?.as_deref() {
        Some("folded") => Some(DisplayFold::Folded),
        Some("expanded") => Some(DisplayFold::Expanded),
        _ => None,
    })
}

/// `[theme]`: palette source, accent and card style.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MuTheme {
    /// Bundled or ~/.mu/themes name | "terminal" | "omarchy" | path to a colors.toml. Default "tokyo-night".
    pub source: String,
    /// Whether `[theme] source` (or `MU_THEME`) was set explicitly rather than defaulted.
    pub source_explicit: bool,
    /// Palette key (e.g. "blue", "magenta", "accent") or "#rrggbb".
    pub accent: Option<String>,
    pub cards: Cards,
}

impl Default for MuTheme {
    fn default() -> Self {
        Self { source: "tokyo-night".into(), source_explicit: false, accent: None, cards: Cards::Filled }
    }
}

impl<'de> Deserialize<'de> for MuTheme {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Raw {
            source: Option<String>,
            accent: Option<String>,
            cards: Cards,
        }
        let raw = Raw::deserialize(d)?;
        let source_explicit = raw.source.is_some();
        let source = raw.source.unwrap_or_else(|| "tokyo-night".into());
        Ok(Self { source, source_explicit, accent: raw.accent, cards: raw.cards })
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Cards {
    /// Border only, on the terminal background.
    Outline,
    /// Border on the recessed surface (`dark_background`).
    #[default]
    Filled,
}

/// `[predict]`: ghost-text prediction in the composer. `engine` and `threads` are read by the predict plugin.
#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct MuPredict {
    pub enabled: bool,
    pub threshold: f32,
    /// `ngram` (default) or `smollm`; other values warn and mean `ngram`.
    pub engine: String,
    /// CPU threads for SmolLM; 0 means all cores.
    pub threads: usize,
    /// Also learn from omp's and Claude Code's prompt histories; read by the predict plugin.
    pub other_histories: bool,
}

impl Default for MuPredict {
    fn default() -> Self {
        Self { enabled: true, threshold: 0.3, engine: "ngram".into(), threads: 4, other_histories: true }
    }
}

/// Warns about a `[predict]` value the plugin would not understand; the section itself is kept.
pub(super) fn check_predict(p: &MuPredict, warn: &mut Vec<String>) {
    if !matches!(p.engine.as_str(), "ngram" | "smollm") {
        warn.push(format!("config.toml: [predict] engine {:?} is not \"ngram\" or \"smollm\"; using ngram", p.engine));
    }
}

#[cfg(test)]
mod sessions_tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn mu_binary_is_this_mu_else_the_one_beside_it_or_on_the_path() {
        let t = std::env::temp_dir().join(format!("mu-sources-{}", std::process::id()));
        let (bin, other) = (t.join("bin"), t.join("other"));
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let gui = bin.join("mu-gui");
        let path = Some(other.as_os_str());
        assert_eq!(mu_binary(None, Some(&gui), path), None);
        std::fs::write(other.join("mu"), "").unwrap();
        assert_eq!(mu_binary(None, Some(&gui), path), Some(other.join("mu")));
        std::fs::write(bin.join("mu"), "").unwrap();
        assert_eq!(mu_binary(None, Some(&gui), path), Some(bin.join("mu")), "beside the app wins");
        assert_eq!(mu_binary(None, Some(&other.join("mu")), path), Some(other.join("mu")), "this mu wins");
        assert_eq!(mu_binary(Some("/x/mu".as_ref()), Some(&gui), path), Some(PathBuf::from("/x/mu")), "MU_BIN wins");
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn remote_rows_are_a_source_only_with_hosts_and_an_explicit_list_overrides() {
        let unset = MuSessions::default();
        assert!(unset.sources_for(false).is_empty(), "no hosts, no source");
        let empty = MuSessions { sources: Some(vec![]) };
        assert!(empty.sources_for(true).is_empty(), "an explicit empty list turns the default off");
        let own = MuSessions { sources: Some(vec![vec!["x".into()]]) };
        assert_eq!(own.sources_for(false), vec![vec!["x".to_string()]]);
    }

    #[test]
    fn remote_sections_need_a_host_and_bad_ones_are_skipped_with_a_warning() {
        let table: toml::Table = "[a]\nhost = \"box\"\nstate_key = \"k\"\n[b]\nhost = \"box2\"\n[c]\nstate_key = \"k\"\n[d]\nhost = \"-oProxyCommand=x\"\n[e]\nhost = \"\""
            .parse()
            .unwrap();
        let mut warn = Vec::new();
        let got = parse_remotes(Some(&toml::Value::Table(table)), &mut warn);
        assert_eq!(got["a"], MuRemote { host: "box".into(), state_key: Some("k".into()) });
        assert_eq!(got["b"], MuRemote { host: "box2".into(), state_key: None });
        assert_eq!(got.keys().collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(warn.len(), 3, "{warn:?}");
        assert!(parse_remotes(None, &mut warn).is_empty());
    }
}

#[cfg(test)]
mod experiment_tests {
    use super::*;

    #[test]
    fn experiment_tools_parses_and_random_picks_both_arms() {
        let e: MuExperiment = toml::from_str("tools = \"random\"").unwrap();
        assert_eq!(e.tools, ToolsExperiment::Random);
        assert_eq!(MuExperiment::default().tools.pick(), None, "off unless configured");
        assert_eq!(ToolsExperiment::Shell.pick(), Some(ToolArm::Shell));
        let picks: Vec<_> = (0..64).map(|_| ToolsExperiment::Random.pick().unwrap()).collect();
        assert!(picks.contains(&ToolArm::Control) && picks.contains(&ToolArm::Shell), "{picks:?}");
        for arm in [ToolArm::Control, ToolArm::Shell] {
            assert_eq!(ToolArm::parse(arm.as_str()), Some(arm));
        }
    }
}

#[cfg(test)]
mod github_tests {
    use super::*;

    #[test]
    fn github_is_on_with_ready_prs_unless_the_config_says_otherwise() {
        let read = |s: &str| toml::from_str::<MuConfig>(s).expect("parses").github;
        assert_eq!(read(""), MuGithub { enabled: true, draft: false });
        assert_eq!(read("[github]\ndraft = true"), MuGithub { enabled: true, draft: true });
        assert_eq!(read("[github]\nenabled = false"), MuGithub { enabled: false, draft: false });
    }
}
