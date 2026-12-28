use crate::model_config::{self, Import, ModelConfig, ModelLimits, RoleMeta, RuntimeImport};
use crate::pi_import::{self, Applied, PiPlan};
use mu_common::paths;
use serde::Deserialize;
use std::cell::RefCell;

mod edit;
mod mu;
mod retry;
pub mod watch;

pub use edit::{Edit, Setting, edit_config};

pub use mu::{AgentGroup, AgentScope, AskLayout, CloseAgent, JumpCount, Keyboard, MuGui, OpenSession, Word};
pub use mu::{
    CacheRetention, MuAgent, MuAntigravity, MuAutocompact, MuClaude, MuCodex, MuExperiment, MuRemote, StateKey,
    ToolArm, ToolsExperiment,
};
pub use mu::{
    Cards, DisplayFold, KeySpec, MuBell, MuConfig, MuDisplay, MuKeys, MuNotify, MuPermissions, MuStatus, MuTheme,
    NotifyKind,
};
use mu::{
    MuPredict, MuTask, check_autocompact, check_predict, check_status, check_task, check_usage_items, load_permissions,
    parse_remotes,
};
use retry::check_retry;
#[cfg(test)]
use retry::{DEFAULT_MAX_ATTEMPTS, DEFAULT_MAX_WAIT, RetryPolicy};
pub use retry::{MuRetry, RetryRule, parse_duration};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// How a threshold value bounds the context window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Threshold {
    /// Integer: caps the window itself.
    Window(u32),
    /// `"N%"` of the window.
    Percent(u32),
    /// `"fN"`: fixed token count.
    Fixed(u32),
}

/// Largest token count accepted in a threshold (100M); bigger values are clamped with a warning.
pub(crate) const MAX_THRESHOLD: u32 = 100_000_000;

/// Converts to `u32`, clamping to `MAX_THRESHOLD` and noting it in `warn`.
fn clamp_tokens(n: u64, key: &str, warn: &mut Vec<String>) -> u32 {
    match u32::try_from(n) {
        Ok(v) if v <= MAX_THRESHOLD => v,
        _ => {
            warn.push(format!("threshold for {key} is out of range ({n}); using {MAX_THRESHOLD}"));
            MAX_THRESHOLD
        }
    }
}

impl Threshold {
    fn from_toml(v: &toml::Value, key: &str, warn: &mut Vec<String>) -> Option<Self> {
        match v {
            toml::Value::Integer(n) => match u64::try_from(*n) {
                Ok(n) => Some(Self::Window(clamp_tokens(n, key, warn))),
                Err(_) => {
                    warn.push(format!("ignoring negative threshold for {key}"));
                    None
                }
            },
            toml::Value::String(s) => Self::from_str(s, key, warn),
            _ => None,
        }
    }

    fn from_str(s: &str, key: &str, warn: &mut Vec<String>) -> Option<Self> {
        let s = s.trim();
        if let Some(p) = s.strip_suffix('%') {
            return p.trim().parse().ok().map(Self::Percent);
        }
        if let Some(n) = s.strip_prefix('f') {
            return n.trim().parse::<u64>().ok().map(|n| Self::Fixed(clamp_tokens(n, key, warn)));
        }
        s.parse::<u64>().ok().map(|n| Self::Window(clamp_tokens(n, key, warn)))
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct OmpConfig {
    pub skills: OmpSkills,
    pub composer: OmpComposer,
    pub symbol_preset: Option<String>,
    pub hide_thinking_block: bool,
    pub display: OmpDisplay,
    pub completion: OmpCompletion,
}

#[derive(Debug, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct OmpDisplay {
    pub smooth_streaming: bool,
}

impl Default for OmpDisplay {
    fn default() -> Self {
        Self { smooth_streaming: true }
    }
}

/// omp's `completion.notify` (`on`/`off`, default on): ring the terminal when a turn you typed ends
/// with nothing running in the background, or when a running turn needs you (`ask`, an approval,
/// plan review), whoever started it.
#[derive(Debug, Clone, Copy)]
pub struct OmpCompletion {
    pub notify: bool,
}

impl Default for OmpCompletion {
    fn default() -> Self {
        Self { notify: true }
    }
}

impl<'de> Deserialize<'de> for OmpCompletion {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Raw {
            notify: Option<serde_yaml_ng::Value>,
        }
        let raw = Raw::deserialize(d)?;
        let notify = match raw.notify {
            Some(serde_yaml_ng::Value::Bool(b)) => b,
            Some(serde_yaml_ng::Value::String(s)) => {
                !matches!(s.trim().to_ascii_lowercase().as_str(), "off" | "false" | "no")
            }
            _ => true,
        };
        Ok(Self { notify })
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct OmpComposer {
    pub shape: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct OmpSkills {
    pub enable_claude_user: bool,
}

#[derive(Debug, Default)]
pub struct Configs {
    pub omp: OmpConfig,
    pub mu: MuConfig,
    pub models: RefCell<ModelConfig>,
    /// What `mu models import` would copy; set at load when models.toml is missing and omp has model config.
    pub import_offer: RefCell<Option<Import>>,
    /// The same for pi's setup (`mu models import --from pi`).
    pub pi_import_offer: RefCell<Option<PiPlan>>,
    /// Problems found while loading; shown as notices at startup.
    pub warnings: Vec<String>,
}

/// This profile's `models.toml`.
pub fn models_path() -> PathBuf {
    models_path_in(&paths::Home::from_env())
}

pub fn models_path_in(home: &paths::Home) -> PathBuf {
    home.profile_home().join("models.toml")
}

/// mu's old `[compaction.model_thresholds]` in `config.toml`, which an import carries over.
fn old_mu_thresholds(home: &paths::Home) -> BTreeMap<String, toml::Value> {
    mu_common::config::load(&home.config_files())
        .0
        .get("compaction")
        .and_then(|c| c.get("model_thresholds"))
        .and_then(toml::Value::as_table)
        .map(|t| t.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
        .unwrap_or_default()
}

/// What copying omp's model config (and mu's old thresholds) into `models.toml` would write.
pub fn omp_import() -> Option<Import> {
    omp_import_in(&paths::Home::from_env())
}

/// `omp_import` for the profile `home` names.
pub fn omp_import_in(home: &paths::Home) -> Option<Import> {
    let mut ignored = Vec::new();
    let config = yaml_doc(home, "config.yml", &mut ignored);
    let models = yaml_doc(home, "models.yml", &mut ignored);
    model_config::build_import(&config, &models, &old_mu_thresholds(home))
}

/// A read-only preview of an import into `models.toml` (not MCP, credentials or runtime settings).
#[derive(Debug, Clone, PartialEq)]
pub struct ModelImportPreview {
    target: PathBuf,
    pub lines: Vec<String>,
    import: Option<Import>,
}

impl ModelImportPreview {
    fn new(home: &paths::Home, import: Option<Import>, mut notes: Vec<String>) -> Self {
        let target = models_path_in(home);
        let mut lines = vec![];
        let import = import.filter(|import| match check_import_path(&target, false) {
            Ok(()) => {
                lines.extend(import.lines.iter().cloned());
                true
            }
            Err(e) => {
                notes.push(format!("skipped model settings: {e}"));
                false
            }
        });
        lines.extend(notes);
        Self { target, lines, import }
    }

    pub fn target(&self) -> &std::path::Path {
        &self.target
    }

    pub fn can_apply(&self) -> bool {
        self.import.is_some()
    }

    /// Writes only if `models.toml` is still absent.
    pub fn apply(&self, cfg: &Configs) -> Result<(), String> {
        let import = self.import.as_ref().ok_or("nothing to import into models.toml")?;
        cfg.write_import_at(&self.target, import, false)
    }
}

pub fn preview_omp_import_in(home: &paths::Home) -> ModelImportPreview {
    ModelImportPreview::new(home, omp_import_in(home), vec![])
}

pub fn preview_runtime_import_in(home: &paths::Home, source: RuntimeImport) -> ModelImportPreview {
    let configured = |key| std::env::var_os(key).filter(|v| !v.is_empty()).map(PathBuf::from);
    let file = match source {
        RuntimeImport::ClaudeCode => mu_common::config::load(&home.config_files())
            .0
            .get("claude")
            .and_then(|v| v.get("config_dir"))
            .and_then(toml::Value::as_str)
            .filter(|s| !s.is_empty())
            .map(|s| home.expand_tilde(s).unwrap_or_else(|| PathBuf::from(s)))
            .or_else(|| configured("CLAUDE_CONFIG_DIR"))
            .unwrap_or_else(|| home.dir().join(".claude"))
            .join("settings.json"),
        RuntimeImport::Codex => {
            configured("CODEX_HOME").unwrap_or_else(|| home.dir().join(".codex")).join("config.toml")
        }
    };
    preview_runtime_import_file_in(home, source, &file)
}

/// Previews only the supplied settings file, useful when its location is already known.
pub fn preview_runtime_import_file_in(
    home: &paths::Home,
    source: RuntimeImport,
    file: &std::path::Path,
) -> ModelImportPreview {
    let (import, notes) = source.read(file);
    ModelImportPreview::new(home, import, notes)
}

/// What importing pi's setup would copy; `None` when pi has nothing mu can use, or when pi's agent
/// dir is omp's (`PI_CODING_AGENT_DIR` points both at one place).
pub fn pi_import() -> Option<PiPlan> {
    pi_import_in(&paths::Home::from_env())
}

/// `pi_import` for the profile `home` names.
pub fn pi_import_in(home: &paths::Home) -> Option<PiPlan> {
    let dir = paths::pi_agent_dir_in(home.dir());
    if dir == home.omp_agent_dir() {
        return None;
    }
    Some(pi_import::plan(&dir)).filter(PiPlan::has_content)
}

/// One top-level YAML section; a bad one falls back to its default and warns, naming the section only.
fn yaml_section<T: Default + for<'de> Deserialize<'de>>(
    doc: &serde_yaml_ng::Mapping,
    key: &str,
    file: &str,
    warn: &mut Vec<String>,
) -> T {
    match doc.get(key) {
        None | Some(serde_yaml_ng::Value::Null) => T::default(),
        Some(v) => serde_yaml_ng::from_value(v.clone()).unwrap_or_else(|e| {
            warn.push(format!("{file}: ignoring `{key}`: {e}"));
            T::default()
        }),
    }
}

fn yaml_doc(home: &paths::Home, name: &str, warn: &mut Vec<String>) -> serde_yaml_ng::Mapping {
    let p = home.omp_agent_dir().join(name);
    let Ok(text) = std::fs::read_to_string(&p) else { return Default::default() };
    match serde_yaml_ng::from_str::<serde_yaml_ng::Value>(&text) {
        Ok(serde_yaml_ng::Value::Mapping(m)) => m,
        Ok(serde_yaml_ng::Value::Null) => Default::default(),
        Ok(_) => {
            warn.push(format!("{}: expected a mapping at the top level; ignored", p.display()));
            Default::default()
        }
        Err(e) => {
            warn.push(format!("{}: {e}; ignored", p.display()));
            Default::default()
        }
    }
}

fn load_omp(home: &paths::Home, warn: &mut Vec<String>) -> OmpConfig {
    let d = yaml_doc(home, "config.yml", warn);
    let f = "config.yml";
    OmpConfig {
        skills: yaml_section(&d, "skills", f, warn),
        composer: yaml_section(&d, "composer", f, warn),
        symbol_preset: yaml_section(&d, "symbolPreset", f, warn),
        hide_thinking_block: yaml_section(&d, "hideThinkingBlock", f, warn),
        display: yaml_section(&d, "display", f, warn),
        completion: yaml_section(&d, "completion", f, warn),
    }
}

/// Sets `[theme] source` in `config.toml`, keeping comments, other keys and other sections.
pub fn save_theme_source(source: &str) -> Result<(), String> {
    save_theme_source_in(&paths::Home::from_env(), source)
}

/// `save_theme_source` for the profile `home` names.
pub fn save_theme_source_in(home: &paths::Home, source: &str) -> Result<(), String> {
    set_theme_source(&home.config_path(), source)
}

fn set_theme_source(path: &std::path::Path, source: &str) -> Result<(), String> {
    set_config_value(path, "theme", "source", toml_edit::Value::from(source))
}

/// Sets `[display] hide_thinking_block` in `config.toml`, keeping comments, other keys and sections.
pub fn save_hide_thinking_block(hide: bool) -> Result<(), String> {
    save_hide_thinking_block_in(&paths::Home::from_env(), hide)
}

/// `save_hide_thinking_block` for the profile `home` names.
pub fn save_hide_thinking_block_in(home: &paths::Home, hide: bool) -> Result<(), String> {
    set_config_value(&home.config_path(), "display", "hide_thinking_block", toml_edit::Value::from(hide))
}

/// Whether `config.toml` (this profile's, over the shared one) sets `[table] key`; a file that cannot be
/// read or parsed sets nothing.
pub fn mu_config_sets(table: &str, key: &str) -> bool {
    mu_config_sets_in(&paths::Home::from_env(), table, key)
}

pub fn mu_config_sets_in(home: &paths::Home, table: &str, key: &str) -> bool {
    let doc = mu_common::config::load(&home.config_files()).0;
    doc.get(table).and_then(toml::Value::as_table).is_some_and(|t| t.contains_key(key))
}

fn set_config_value(path: &std::path::Path, table: &str, key: &str, v: toml_edit::Value) -> Result<(), String> {
    write_config_value(path, table, key, v, None)
}

fn write_config_value(
    path: &std::path::Path,
    table: &str,
    key: &str,
    v: toml_edit::Value,
    keep_existing_in: Option<&paths::Home>,
) -> Result<(), String> {
    use toml_edit::{DocumentMut, Item, Table};
    let lock_path = path.with_file_name("config.toml.lock");
    let _lock = mu_common::fs::FileLock::exclusive(&lock_path).map_err(|e| format!("{}: {e}", lock_path.display()))?;
    if keep_existing_in.is_some_and(|home| mu_config_sets_in(home, table, key)) {
        return Err(format!("[{table}] {key} is already set; left unchanged"));
    }
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let mut doc: DocumentMut = text.parse().map_err(|e| format!("{}: {e}; fix it by hand", path.display()))?;
    let section = doc.as_table_mut().entry(table).or_insert_with(|| Item::Table(Table::new()));
    let section = section
        .as_table_mut()
        .ok_or_else(|| format!("{}: [{table}] is not a table; set it by hand", path.display()))?;
    section.insert(key, toml_edit::Item::Value(v));
    mu_common::fs::write_atomic(path, doc.to_string().as_bytes()).map_err(|e| format!("{}: {e}", path.display()))
}

/// The switches that ring: `[notify]` when the table is set (`[bell]` is then ignored, with a warning),
/// else what `[bell]` implies.
fn notify_switches(table: &toml::Table, bell: MuBell, warn: &mut Vec<String>) -> MuNotify {
    let Some(v) = table.get("notify") else { return MuNotify::from_bell(bell) };
    if table.contains_key("bell") {
        warn.push("config.toml: [bell] is ignored because [notify] is set".to_string());
    }
    v.clone().try_into().unwrap_or_else(|e| {
        warn.push(format!("config.toml: ignoring [notify]: {e}"));
        MuNotify::default()
    })
}

fn load_config_with_remotes(home: &paths::Home, warn: &mut Vec<String>) -> (toml::Table, BTreeMap<String, MuRemote>) {
    let (table, mut problems) = mu_common::config::load(&home.config_files());
    // Skipping a broken overlay can expose a shared alias for a different SSH destination.
    let remotes = if problems.is_empty() { parse_remotes(table.get("remote"), &mut problems) } else { BTreeMap::new() };
    warn.extend(problems);
    (table, remotes)
}

pub fn load_remotes() -> BTreeMap<String, MuRemote> {
    let mut warnings = Vec::new();
    let (_, remotes) = load_config_with_remotes(&paths::Home::from_env(), &mut warnings);
    for warning in warnings {
        eprintln!("mu remote: {warning}");
    }
    remotes
}

fn load_mu(home: &paths::Home, warn: &mut Vec<String>) -> MuConfig {
    let (table, remote) = load_config_with_remotes(home, warn);
    let section =
        |key: &str| -> toml::Value { table.get(key).cloned().unwrap_or(toml::Value::Table(Default::default())) };
    fn parse<T: Default + for<'de> Deserialize<'de>>(v: toml::Value, key: &str, warn: &mut Vec<String>) -> T {
        v.try_into().unwrap_or_else(|e| {
            warn.push(format!("config.toml: ignoring [{key}]: {e}"));
            T::default()
        })
    }
    fn expand_home_path(home: &paths::Home, path: Option<PathBuf>) -> Option<PathBuf> {
        path.map(|p| p.to_str().and_then(|s| home.expand_tilde(s)).unwrap_or(p))
    }
    if table.contains_key("compaction") {
        warn.push(format!(
            "config.toml: [compaction] is no longer read; thresholds now live in [compaction.thresholds] of {}",
            home.profile_home().join("models.toml").display()
        ));
    }
    if table.contains_key("bash") {
        warn.push(
            "config.toml: [bash] is no longer read; an ordinary `bash` call waits for its own result instead of \
             being refused (see docs/background-jobs.md)"
                .to_string(),
        );
    }
    if table.contains_key("experimental") {
        warn.push("config.toml: [experimental] is no longer read; `interruptible_wait` is now always on".to_string());
    }
    let bell: MuBell = parse(section("bell"), "bell", warn);
    let notify = notify_switches(&table, bell, warn);
    let predict: MuPredict = parse(section("predict"), "predict", warn);
    check_predict(&predict, warn);
    let retry: MuRetry = parse(section("retry"), "retry", warn);
    check_retry(&retry, warn);
    let mut status: MuStatus = parse(section("status"), "status", warn);
    check_status(&mut status, warn);
    if section("autocompact").get("before_cache_expiry").is_some() {
        warn.push(
            "config.toml: [autocompact] before_cache_expiry is no longer read; set after_idle, the idle time after \
             which a session is compacted (such as \"4m\")"
                .to_string(),
        );
    }
    let autocompact: MuAutocompact = parse(section("autocompact"), "autocompact", warn);
    check_autocompact(&autocompact, warn);
    check_usage_items(&section("display"), warn);
    let task: MuTask = parse(section("task"), "task", warn);
    check_task(&task, warn);
    MuConfig {
        predict,
        ask: parse(section("ask"), "ask", warn),
        theme: parse(section("theme"), "theme", warn),
        display: parse(section("display"), "display", warn),
        update: parse(section("update"), "update", warn),
        edit: parse(section("edit"), "edit", warn),
        experiment: parse(section("experiment"), "experiment", warn),
        retry,
        mcp: parse(section("mcp"), "mcp", warn),
        gateway: parse(section("gateway"), "gateway", warn),
        secrets: parse(section("secrets"), "secrets", warn),
        status,
        task,
        agent: parse(section("agent"), "agent", warn),
        permissions: load_permissions(&section("permissions"), warn),
        bell,
        notify,
        sessions: parse(section("sessions"), "sessions", warn),
        remote,
        keys: parse(section("keys"), "keys", warn),
        cwd: parse(section("cwd"), "cwd", warn),
        github: parse(section("github"), "github", warn),
        claude: {
            let mut claude: MuClaude = parse(section("claude"), "claude", warn);
            claude.config_dir = expand_home_path(home, claude.config_dir);
            claude
        },
        antigravity: {
            let mut antigravity: MuAntigravity = parse(section("antigravity"), "antigravity", warn);
            antigravity.gemini_dir = expand_home_path(home, antigravity.gemini_dir);
            antigravity
        },
        codex: parse(section("codex"), "codex", warn),
        gui: parse(section("gui"), "gui", warn),
        autocompact,
        images: parse(section("images"), "images", warn),
        paste: parse(section("paste"), "paste", warn),
        providers: parse(section("providers"), "providers", warn),
    }
}

pub fn nothing_to_import() -> String {
    format!("nothing to import: omp has no model config in {}", paths::omp_agent_dir().display())
}

pub fn nothing_to_import_from_pi() -> String {
    format!("nothing to import: pi has no models, keys or settings mu can use in {}", paths::pi_agent_dir().display())
}

/// An import must not silently replace an existing `models.toml`.
pub fn check_import_target(force: bool) -> Result<(), String> {
    check_import_path(&models_path(), force)
}

pub fn check_import_target_in(home: &paths::Home, force: bool) -> Result<(), String> {
    check_import_path(&models_path_in(home), force)
}

fn check_import_path(path: &std::path::Path, force: bool) -> Result<(), String> {
    if force {
        return Ok(());
    }
    match std::fs::symlink_metadata(path) {
        Ok(_) => Err(format!("{} already exists; left unchanged", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn invalid_set_name(name: &str) -> String {
    format!("invalid set name `{name}`: use a letter, then letters, digits, - or _")
}

fn validate_failover_chain(chain: &[String]) -> Result<(), String> {
    if chain.iter().any(|s| !model_config::concrete_selector(s)) {
        return Err("failover models must be concrete provider/model selectors".into());
    }
    Ok(())
}

fn validate_failover_threshold(threshold: &str) -> Result<(), String> {
    if parse_duration(threshold).is_none() {
        return Err("invalid wait threshold; use a duration such as 30s".into());
    }
    Ok(())
}

impl Configs {
    /// Test and tool helper: a `Configs` holding just this `models.toml` text.
    pub fn from_models_toml(text: &str) -> Self {
        Self { models: RefCell::new(model_config::parse(text).0), ..Default::default() }
    }

    /// Configured `provider/model[:level]` for a role in the active set.
    pub fn role(&self, name: &str) -> Option<String> {
        self.models.borrow().role(name).cloned()
    }

    /// Ordered concrete alternatives for an assigned role in a particular set.
    pub fn failover_chain(&self, set: &str, role: &str) -> Vec<String> {
        self.models.borrow().failover.sets.get(set).and_then(|roles| roles.get(role)).cloned().unwrap_or_default()
    }

    pub fn failover_wait_threshold(&self) -> std::time::Duration {
        parse_duration(&self.models.borrow().failover.wait_threshold).unwrap_or(std::time::Duration::from_secs(30))
    }

    pub fn failover_wait_threshold_text(&self) -> String {
        self.models.borrow().failover.wait_threshold.clone()
    }

    /// Atomically saves a role's failover chain and the global threshold.
    pub fn edit_failover(&self, set: &str, role: &str, chain: &[String], threshold: &str) -> Result<(), String> {
        validate_failover_threshold(threshold)?;
        validate_failover_chain(chain)?;
        self.edit_models(|text| {
            model_config::validate_role_target(text, set)?;
            model_config::write_failover(text, set, role, chain, threshold)
        })
    }

    /// Saves the global failover threshold without changing any role's chain.
    pub fn edit_failover_threshold(&self, threshold: &str) -> Result<(), String> {
        validate_failover_threshold(threshold)?;
        self.edit_models(|text| model_config::write_failover_threshold(text, threshold))
    }

    /// Saves a role assignment and its failover chain in one transaction.
    pub fn edit_role_with_failover(
        &self,
        set: &str,
        name: &str,
        model: Option<&str>,
        chain: &[String],
    ) -> Result<(), String> {
        validate_failover_chain(chain)?;
        self.edit_models(|text| {
            model_config::validate_role_target(text, set)?;
            let text = match model {
                Some(model) => model_config::write_role(text, set, name, model)?,
                None => model_config::remove_role(text, set, name)?,
            };
            model_config::write_failover_chain(&text, set, name, chain)
        })
    }

    /// Saves a custom role assignment, metadata and failover chain in one transaction.
    pub fn edit_custom_role_with_failover(
        &self,
        set: &str,
        name: &str,
        model: Option<&str>,
        meta: &RoleMeta,
        chain: &[String],
    ) -> Result<(), String> {
        validate_failover_chain(chain)?;
        self.edit_models(|text| {
            model_config::validate_role_target(text, set)?;
            let text = model_config::write_role_meta(text, name, meta)?;
            let text = match model {
                Some(model) => model_config::write_role(&text, set, name, model)?,
                None => model_config::remove_role(&text, set, name)?,
            };
            model_config::write_failover_chain(&text, set, name, chain)
        })
    }

    pub fn role_cycle(&self) -> Vec<String> {
        self.models.borrow().role_cycle()
    }

    /// What `[roles.<name>]` says about a custom role.
    pub fn role_meta(&self, name: &str) -> Option<RoleMeta> {
        self.models.borrow().roles.get(name).cloned()
    }

    /// Every role mu does not use itself: the active set's keys and every `[roles.<name>]`, sorted.
    pub(crate) fn custom_role_names(&self) -> Vec<String> {
        let models = self.models.borrow();
        let mut names: Vec<String> = models
            .active()
            .and_then(|s| models.sets.get(s))
            .map(|roles| roles.keys().cloned().collect())
            .unwrap_or_default();
        names.extend(models.roles.keys().cloned());
        if let Some(roles) = models.failover.sets.get(models.active().unwrap_or(model_config::MAIN_SET)) {
            names.extend(roles.keys().cloned());
        }
        names.retain(|n| !crate::roles::is_builtin(n));
        names.sort_unstable();
        names.dedup();
        names
    }

    pub fn model_limits(&self, id: &str) -> Option<ModelLimits> {
        self.models.borrow().models.get(id).copied()
    }

    /// Ids with limits in models.toml.
    pub fn listed_models(&self) -> Vec<String> {
        self.models.borrow().models.keys().cloned().collect()
    }

    /// Every set that assigns the role, sorted.
    pub(crate) fn sets_with_role(&self, name: &str) -> Vec<String> {
        let models = self.models.borrow();
        models.sets.iter().filter(|(_, roles)| roles.contains_key(name)).map(|(set, _)| set.clone()).collect()
    }

    pub fn set_names(&self) -> Vec<String> {
        self.models.borrow().sets.keys().cloned().collect()
    }

    /// Another host process for this profile may have edited the picker since startup.
    pub fn picker_exclusions(&self) -> Vec<String> {
        match std::fs::read_to_string(models_path()) {
            Ok(text) => model_config::parse(&text).0.picker_exclude,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(_) => self.models.borrow().picker_exclude.clone(),
        }
    }

    pub fn set_model_excluded(&self, id: &str, excluded: bool) -> Result<(), String> {
        self.edit_models(|text| model_config::write_picker_exclusion(text, id, excluded))
    }

    pub fn active_set(&self) -> Option<String> {
        self.models.borrow().active().map(String::from)
    }

    /// Applies `f` to the current text of `models.toml` (read fresh, so another session's changes are
    /// kept), writes the result and reloads from it.
    fn edit_models(&self, f: impl FnOnce(&str) -> Result<String, String>) -> Result<(), String> {
        self.edit_models_at(&models_path(), true, f)
    }

    fn edit_models_at(
        &self,
        path: &std::path::Path,
        allow_existing: bool,
        f: impl FnOnce(&str) -> Result<String, String>,
    ) -> Result<(), String> {
        // Held to the end: another session's read-modify-write must not interleave with ours.
        let mut lock_name = path.file_name().unwrap_or_default().to_os_string();
        lock_name.push(".lock");
        let _lock = mu_common::fs::FileLock::exclusive(&path.with_file_name(lock_name))
            .map_err(|e| format!("{}: locking: {e}", path.display()))?;
        check_import_path(path, allow_existing)?;
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let out = f(&text)?;
        if out != text {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            }
            mu_common::fs::write_atomic(path, out.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        *self.models.borrow_mut() = model_config::parse(&out).0;
        *self.import_offer.borrow_mut() = None;
        *self.pi_import_offer.borrow_mut() = None;
        Ok(())
    }

    /// Whether the display setting hides thinking blocks: `[display] hide_thinking_block` in
    /// `config.toml`, else omp's `hideThinkingBlock`.
    pub fn hide_thinking_block(&self) -> bool {
        self.mu.display.hide_thinking_block.unwrap_or(self.omp.hide_thinking_block)
    }

    /// `hide_thinking_block` for the desktop app: thinking is folded to its marker unless `[display]
    /// hide_thinking_block = false` says to show it (omp's setting is the terminal's).
    pub fn gui_hides_thinking(&self) -> bool {
        self.mu.display.hide_thinking_block.unwrap_or(true)
    }

    /// `[theme] source` for the desktop app: `noir` unless `[theme] source` (or `MU_THEME`) was set explicitly.
    pub fn gui_theme_source(&self) -> &str {
        if self.mu.theme.source_explicit { &self.mu.theme.source } else { "noir" }
    }

    /// Whether streamed text is revealed at a steady pace: `[display] smooth_streaming`, else omp's
    /// `display.smoothStreaming`.
    pub fn smooth_streaming(&self) -> bool {
        self.mu.display.smooth_streaming.unwrap_or(self.omp.display.smooth_streaming)
    }

    /// Writes the parts of a pi import that are mu's own files: `models.toml` (never over an
    /// existing one without `force`), `[theme] source` and `[display] hide_thinking_block` (never
    /// over a value `config.toml` already sets without `force`). Each item reports on its own.
    pub fn write_pi_settings(
        &self,
        models: Option<&Import>,
        theme: Option<&str>,
        hide: Option<bool>,
        force: bool,
    ) -> Applied {
        self.write_pi_settings_in(&paths::Home::from_env(), models, theme, hide, force)
    }

    pub fn write_pi_settings_in(
        &self,
        home: &paths::Home,
        models: Option<&Import>,
        theme: Option<&str>,
        hide: Option<bool>,
        force: bool,
    ) -> Applied {
        let mut out = Applied::default();
        if let Some(import) = models {
            let path = models_path_in(home);
            let r = self.write_import_at(&path, import, force);
            out.record(r.map(|()| format!("wrote {}", path.display())));
        }
        let path = home.config_path();
        let keep_existing_in = (!force).then_some(home);
        if let Some(source) = theme {
            let r = write_config_value(&path, "theme", "source", source.into(), keep_existing_in);
            out.record(r.map(|()| format!("theme: {source}")));
        }
        if let Some(hide) = hide {
            let r = write_config_value(&path, "display", "hide_thinking_block", hide.into(), keep_existing_in);
            out.record(r.map(|()| format!("hide_thinking_block = {hide}")));
        }
        out
    }

    /// Saves the default in the set that is active at the time of the write.
    pub fn save_default_in(&self, home: &paths::Home, selector: &str) -> Result<(), String> {
        if !model_config::concrete_selector(selector) {
            return Err("the default must be a concrete provider/model selector".into());
        }
        self.edit_models_at(&models_path_in(home), true, |text| {
            let (models, _) = model_config::parse(text);
            let set = models.active().unwrap_or(model_config::MAIN_SET);
            model_config::validate_role_target(text, set)?;
            model_config::write_role(text, set, "default", selector)
        })
    }

    /// Assigns or removes a role in a specific set, using the current on-disk configuration.
    pub fn edit_role(&self, set: &str, name: &str, model: Option<&str>) -> Result<(), String> {
        self.edit_models(|text| {
            model_config::validate_role_target(text, set)?;
            match model {
                Some(model) => model_config::write_role(text, set, name, model),
                None => model_config::remove_role(text, set, name),
            }
        })
    }

    /// Assigns or removes a custom role in `set` and writes its `[roles.<name>]` settings in the
    /// same edit; empty settings remove the table, so deleting a role leaves nothing behind.
    pub fn edit_custom_role(&self, set: &str, name: &str, model: Option<&str>, meta: &RoleMeta) -> Result<(), String> {
        self.edit_models(|text| {
            model_config::validate_role_target(text, set)?;
            let text = model_config::write_role_meta(text, name, meta)?;
            match model {
                Some(model) => model_config::write_role(&text, set, name, model),
                None => model_config::remove_role(&text, set, name),
            }
        })
    }

    fn no_such_set(&self, name: &str) -> String {
        let names = self.set_names();
        if names.is_empty() {
            format!("no model set `{name}`: there are no model sets yet")
        } else {
            format!("no model set `{name}` (sets: {})", names.join(", "))
        }
    }

    /// Makes `name` the active set, for this profile.
    pub fn switch_set(&self, name: &str) -> Result<(), String> {
        if !self.set_names().iter().any(|n| n == name) {
            return Err(self.no_such_set(name));
        }
        self.edit_models(|t| model_config::write_active(t, name))
    }

    /// Adds set `name` holding a copy of the active set's roles and makes it active. Returns the set
    /// it was copied from.
    pub fn new_set(&self, name: &str) -> Result<Option<String>, String> {
        if !model_config::valid_set_name(name) {
            return Err(invalid_set_name(name));
        }
        if self.set_names().iter().any(|n| n == name) {
            return Err(format!("model set `{name}` already exists"));
        }
        let mut from = None;
        self.edit_models(|t| {
            let current = model_config::parse(t).0;
            from = current.active().map(String::from);
            let roles = from.as_ref().and_then(|f| current.sets.get(f)).cloned().unwrap_or_default();
            let t = model_config::write_set(t, name, &roles)?;
            let t = model_config::copy_set_failover(&t, from.as_deref(), name)?;
            model_config::write_active(&t, name)
        })?;
        Ok(from)
    }

    pub fn delete_set(&self, name: &str) -> Result<(), String> {
        if !self.set_names().iter().any(|n| n == name) {
            return Err(self.no_such_set(name));
        }
        if self.active_set().as_deref() == Some(name) {
            return Err(format!("`{name}` is the active model set; switch to another first"));
        }
        self.edit_models(|t| model_config::remove_set(t, name))
    }

    pub fn rename_set(&self, old: &str, new: &str) -> Result<(), String> {
        if !self.set_names().iter().any(|n| n == old) {
            return Err(self.no_such_set(old));
        }
        if old == new {
            return Err(format!("model set `{old}` already has that name"));
        }
        if !model_config::valid_set_name(new) {
            return Err(invalid_set_name(new));
        }
        if self.set_names().iter().any(|n| n == new) {
            return Err(format!("model set `{new}` already exists"));
        }
        let active = self.active_set().as_deref() == Some(old);
        self.edit_models(|t| model_config::rename_set(t, old, new, active))
    }

    /// Copies omp's model config into `models.toml`; returns what was copied, one line per item.
    pub fn import_models(&self, force: bool) -> Result<Vec<String>, String> {
        check_import_target(force)?;
        let import = omp_import().ok_or_else(nothing_to_import)?;
        self.write_import(&import, force)?;
        Ok(import.lines)
    }

    /// Writes `import` as `models.toml`; refuses to replace an existing file unless `force`.
    pub fn write_import(&self, import: &Import, force: bool) -> Result<(), String> {
        self.write_import_at(&models_path(), import, force)
    }

    fn write_import_at(&self, path: &std::path::Path, import: &Import, force: bool) -> Result<(), String> {
        let text = model_config::render(&import.config);
        self.edit_models_at(path, force, |_| Ok(text))
    }

    pub fn load() -> Self {
        Self::load_in(&paths::Home::from_env())
    }

    /// Reloads `config.toml` and `models.toml`, returning `Err` if any existing file cannot be
    /// read or fails TOML syntax parsing so the caller can keep its previous working config.
    pub fn try_reload() -> Result<Self, Vec<String>> {
        Self::try_reload_in(&paths::Home::from_env())
    }

    /// `try_reload` for the profile `home` names.
    pub fn try_reload_in(home: &paths::Home) -> Result<Self, Vec<String>> {
        let mut errors = Vec::new();
        for p in watch::watched_files(home) {
            match std::fs::read_to_string(&p) {
                Ok(text) => {
                    if let Err(e) = text.parse::<toml::Table>() {
                        errors.push(format!("{}: {e}", p.display()));
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => errors.push(format!("{}: {e}", p.display())),
            }
        }
        if !errors.is_empty() {
            return Err(errors);
        }
        Ok(Self::load_in(home))
    }

    /// `load` for the profile `home` names: its config files, omp's files and `models.toml`.
    pub fn load_in(home: &paths::Home) -> Self {
        let mut warnings = Vec::new();
        let mut mu = load_mu(home, &mut warnings);
        // `--theme` (via MU_THEME) overrides `[theme] source` for this run.
        if let Some(t) = std::env::var("MU_THEME").ok().filter(|t| !t.is_empty()) {
            mu.theme.source = t;
            mu.theme.source_explicit = true;
        }
        let omp = load_omp(home, &mut warnings);
        let path = home.profile_home().join("models.toml");
        let mut models = ModelConfig::default();
        let mut import_offer = None;
        let mut pi_import_offer = None;
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                let (cfg, w) = model_config::parse(&text);
                models = cfg;
                warnings.extend(w);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                import_offer = omp_import_in(home);
                pi_import_offer = pi_import_in(home);
            }
            Err(e) => warnings.push(format!("{}: {e}", path.display())),
        }
        let mut cfg = Self {
            omp,
            mu,
            models: RefCell::new(models),
            import_offer: RefCell::new(import_offer),
            pi_import_offer: RefCell::new(pi_import_offer),
            warnings,
        };
        let mut w = Vec::new();
        cfg.thresholds_with(&mut w);
        cfg.warnings.extend(w);
        cfg
    }

    pub fn thresholds(&self) -> BTreeMap<String, Threshold> {
        self.thresholds_with(&mut Vec::new())
    }

    fn thresholds_with(&self, warn: &mut Vec<String>) -> BTreeMap<String, Threshold> {
        self.models
            .borrow()
            .compaction
            .thresholds
            .iter()
            .filter_map(|(k, v)| Some((k.clone(), Threshold::from_toml(v, k, warn)?)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permissions::PermissionMode;

    #[test]
    fn runtime_previews_copy_only_the_model_and_compatible_effort() {
        for (source, name, text, role) in [
            (
                RuntimeImport::ClaudeCode,
                "settings.json",
                r#"{"model":"sonnet[1m]","effortLevel":"high","env":{"ANTHROPIC_AUTH_TOKEN":"fixture-token"}}"#,
                "claude-code/sonnet[1m]:high",
            ),
            (
                RuntimeImport::Codex,
                "config.toml",
                "model = 'gpt-5.3-codex'\nmodel_reasoning_effort = 'xhigh'\n[mcp_servers.other]\ncommand = 'fixture-token'\n",
                "codex/gpt-5.3-codex:xhigh",
            ),
        ] {
            let dir = mu_testutil::tmp();
            let home = paths::Home::at(dir.path()).with_profile(Some("work".into()));
            let file = dir.join(name);
            let login = dir.join("auth.json");
            std::fs::write(&file, text).unwrap();
            std::fs::write(&login, "fixture-login").unwrap();
            let preview = preview_runtime_import_file_in(&home, source, &file);
            assert!(preview.can_apply());
            assert_eq!(preview.lines, [format!("set main: default = {role}")]);
            assert!(!home.mu_home().exists(), "preview must not create even a lock file");

            let cfg = Configs::default();
            preview.apply(&cfg).unwrap();
            assert_eq!(cfg.role("default").as_deref(), Some(role));
            let models = std::fs::read_to_string(preview.target()).unwrap();
            assert!(!models.contains("fixture-"));
            assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
            assert_eq!(std::fs::read_to_string(&login).unwrap(), "fixture-login");
            for name in ["config.toml", "auth.json", "mcp.json", "providers.toml"] {
                assert!(!home.profile_home().join(name).exists(), "unexpected write: {name}");
            }
        }
    }

    #[test]
    fn runtime_preview_ignores_invalid_values_without_echoing_them() {
        let dir = mu_testutil::tmp();
        let home = paths::Home::at(dir.path());
        let file = dir.join("config.toml");
        let preview = || preview_runtime_import_file_in(&home, RuntimeImport::Codex, &file);
        assert!(!preview().can_apply());
        std::fs::write(&file, "model = 'gpt-5.3-codex'\nmodel_reasoning_effort = 'fixture-token'").unwrap();
        let result = preview();
        assert!(result.can_apply());
        assert_eq!(result.lines[0], "set main: default = codex/gpt-5.3-codex");
        assert!(result.lines[1].contains("effort has no equivalent"));
        for unsupported in
            ["model_reasoning_effort = 'high'", "model = 'https://fixture-token'", "bad = [fixture-token"]
        {
            std::fs::write(&file, unsupported).unwrap();
            let result = preview();
            assert!(!result.can_apply() && !result.lines.join("\n").contains("fixture-token"));
        }
        assert!(!home.mu_home().exists());
    }

    #[test]
    fn omp_model_preview_refuses_existing_or_late_models_files() {
        let dir = mu_testutil::tmp();
        let home = paths::Home::at(dir.path()).with_profile(Some("work".into()));
        let source = home.omp_agent_dir().join("config.yml");
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::write(&source, "modelRoles: {default: copied/model}\n").unwrap();
        let preview = preview_omp_import_in(&home);
        assert!(preview.can_apply() && !home.mu_home().exists());
        let target = preview.target();
        assert_eq!(target, home.profile_home().join("models.toml").as_path());
        let existing = "[sets.main]\ndefault = 'my/model'\n";
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(target, existing).unwrap();
        assert!(preview.apply(&Configs::default()).unwrap_err().contains("already exists"));
        let blocked = preview_omp_import_in(&home);
        assert!(!blocked.can_apply() && blocked.lines.join("\n").contains("already exists"));
        assert_eq!(std::fs::read_to_string(target).unwrap(), existing);
        std::fs::remove_file(target).unwrap();
        let cfg = Configs::default();
        preview_omp_import_in(&home).apply(&cfg).unwrap();
        assert_eq!(cfg.role("default").as_deref(), Some("copied/model"));
    }

    #[test]
    fn edit_role_reads_disk_and_skips_unchanged_writes() {
        use std::os::unix::fs::MetadataExt;
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = LOCK.lock().unwrap();
        let home = mu_testutil::home();
        let path = home.join("models.toml");
        let cfg = Configs::from_models_toml("[sets.main]\ndefault = \"stale/model:high\"\n");
        let disk = "# disk\n[sets.main]\ndefault = \"disk/model:high\"\nsmol = \"disk/small\"\n";
        std::fs::write(&path, disk).unwrap();
        cfg.edit_role("main", "default", Some("new/model")).unwrap();
        let out = std::fs::read_to_string(&path).unwrap();
        assert!(out.contains("# disk") && out.contains("smol = \"disk/small\""));
        assert_eq!(cfg.role("default").as_deref(), Some("new/model"));
        let inode = std::fs::metadata(&path).unwrap().ino();
        *cfg.models.borrow_mut() = ModelConfig::default();
        cfg.edit_role("main", "absent", None).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().ino(), inode);
        assert_eq!(cfg.role("default").as_deref(), Some("new/model"));
        cfg.edit_role("main", "default", None).unwrap();
        assert_eq!(cfg.role("default"), None);
        assert!(std::fs::read_to_string(&path).unwrap().contains("[sets.main]"));
        let before = cfg.models.borrow().clone();
        std::fs::write(&path, "sets = 3\n").unwrap();
        assert!(cfg.edit_role("main", "default", Some("x/y")).is_err());
        assert_eq!(*cfg.models.borrow(), before);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "sets = 3\n");
        std::fs::write(&path, "[sets.other]\nx = \"x/y\"\n").unwrap();
        assert!(cfg.edit_role("main", "default", Some("x/y")).is_err());
        assert_eq!(*cfg.models.borrow(), before);

        std::fs::write(&path, disk).unwrap();
        let meta = RoleMeta { description: Some("Docs".into()), fallback: vec!["smol".into()], delegate: true };
        cfg.edit_custom_role("main", "writer", Some("w/m"), &meta).unwrap();
        let out = std::fs::read_to_string(&path).unwrap();
        assert!(out.contains("[sets.main]") && out.contains("[roles.writer]"), "{out}");
        assert_eq!((cfg.role("writer").as_deref(), cfg.role_meta("writer")), (Some("w/m"), Some(meta.clone())));
        assert_eq!(cfg.sets_with_role("writer"), ["main"]);
        cfg.edit_custom_role("main", "writer", None, &RoleMeta::default()).unwrap();
        let out = std::fs::read_to_string(&path).unwrap();
        assert!(!out.contains("[roles") && !out.contains("writer"), "{out}");
        assert_eq!((cfg.role("writer"), cfg.sets_with_role("writer")), (None, vec![]));

        std::fs::write(&path, "# disk\n[sets.main]\ndefault = 'old/model'\n[failover]\nwait_threshold = '10s'\n[failover.sets.main]\nsmol = ['other/model']\n").unwrap();
        cfg.edit_role_with_failover("main", "default", Some("new/model"), &["backup/model".into()]).unwrap();
        assert_eq!(cfg.role("default").as_deref(), Some("new/model"));
        assert_eq!(cfg.failover_chain("main", "default"), ["backup/model"]);
        cfg.edit_custom_role_with_failover("main", "writer", Some("w/m"), &meta, &["w/backup".into()]).unwrap();
        assert_eq!(cfg.role_meta("writer"), Some(meta.clone()));
        assert_eq!(cfg.failover_chain("main", "writer"), ["w/backup"]);
        cfg.edit_failover_threshold("45s").unwrap();
        assert_eq!(cfg.failover_wait_threshold_text(), "45s");
        assert_eq!(cfg.failover_chain("main", "smol"), ["other/model"]);
        assert_eq!(cfg.failover_chain("main", "default"), ["backup/model"]);
        assert_eq!(cfg.failover_chain("main", "writer"), ["w/backup"]);
        let before = std::fs::read_to_string(&path).unwrap();
        assert!(before.contains("# disk"));
        assert!(cfg.edit_failover_threshold("invalid").is_err());
        assert!(cfg.edit_role_with_failover("main", "default", Some("x/y"), &["@smol".into()]).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        assert_eq!(cfg.role("default").as_deref(), Some("new/model"));
        cfg.edit_custom_role_with_failover("main", "writer", None, &RoleMeta::default(), &[]).unwrap();
        assert_eq!(cfg.role("writer"), None);
        assert_eq!(cfg.role_meta("writer"), None);
        assert!(cfg.failover_chain("main", "writer").is_empty());
        cfg.edit_custom_role_with_failover("main", "writer", None, &RoleMeta::default(), &["w/backup".into()]).unwrap();
        assert!(cfg.custom_role_names().contains(&"writer".to_string()));
        std::fs::write(&path, "[sets.main]\ndefault = 'old/model'\nfailover = 'bad'\n[failover]\nsets = 1\n").unwrap();
        let before = std::fs::read_to_string(&path).unwrap();
        let cached = cfg.models.borrow().clone();
        assert!(cfg.edit_role_with_failover("main", "default", Some("new/model"), &["b/m".into()]).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        assert_eq!(*cfg.models.borrow(), cached);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn predict_engine_and_threads_parse_and_unknown_engine_warns() {
        let p = toml::from_str::<MuPredict>("engine = \"smollm\"\nthreads = 2\n").unwrap();
        assert_eq!((p.engine.as_str(), p.threads), ("smollm", 2));
        let d = MuPredict::default();
        assert_eq!((d.engine.as_str(), d.threads, d.threshold), ("ngram", 4, 0.3));
        let mut w = Vec::new();
        check_predict(&toml::from_str::<MuPredict>("engine = \"bogus\"").unwrap(), &mut w);
        check_predict(&MuPredict::default(), &mut w);
        check_predict(&p, &mut w);
        assert_eq!(w.len(), 1);
        assert!(w[0].contains("bogus"), "{}", w[0]);
    }

    #[test]
    fn completion_notify_accepts_omp_spellings() {
        let on = |y: &str| serde_yaml_ng::from_str::<OmpCompletion>(y).unwrap().notify;
        assert!(on("{}"));
        assert!(on("notify: on"));
        assert!(!on("notify: off"));
        assert!(!on("notify: \"off\""));
        assert!(!on("notify: false"));
        assert!(on("notify: true"));
        assert!(OmpCompletion::default().notify);
    }

    #[test]
    fn theme_section_parses_with_defaults() {
        let c = toml::from_str::<MuConfig>("[theme]\nsource = \"gruvbox\"\ncards = \"outline\"\n").unwrap();
        assert_eq!((c.theme.source.as_str(), c.theme.cards), ("gruvbox", Cards::Outline));
        let d = toml::from_str::<MuConfig>("").unwrap();
        assert_eq!((d.theme.source.as_str(), d.theme.accent, d.theme.cards), ("tokyo-night", None, Cards::Filled));
    }

    #[test]
    fn saving_the_theme_keeps_the_rest_of_the_file() {
        let dir = std::env::temp_dir().join(format!("mu-theme-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "# mine\n[theme]\nsource = \"nord\" # old\ncards = \"outline\"\n\n[bell]\nturn_end = false\n",
        )
        .unwrap();
        set_theme_source(&path, "gruvbox").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# mine") && text.contains("cards = \"outline\"") && text.contains("[bell]"), "{text}");
        let c: MuConfig = toml::from_str(&text).unwrap();
        assert_eq!((c.theme.source.as_str(), c.theme.cards, c.bell.turn_end), ("gruvbox", Cards::Outline, false));

        std::fs::write(&path, "").unwrap();
        set_theme_source(&path, "white").unwrap();
        let c: MuConfig = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(c.theme.source, "white");

        std::fs::write(&path, "theme = 3\n").unwrap();
        assert!(set_theme_source(&path, "white").unwrap_err().contains("not a table"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn keys_section_takes_a_chord_or_a_list() {
        let c = toml::from_str::<MuConfig>(
            "[keys.chat]\ntoggle_thinking = \"f5\"\nmodel_picker = [\"alt+m\", \"f2\"]\nreply = []\n",
        )
        .unwrap();
        let chat = &c.keys.0["chat"];
        assert_eq!(chat["toggle_thinking"].chords(), ["f5"]);
        assert_eq!(chat["model_picker"].chords(), ["alt+m", "f2"]);
        assert!(chat["reply"].chords().is_empty());
        assert!(toml::from_str::<MuConfig>("").unwrap().keys.0.is_empty());
    }

    #[test]
    fn retry_policy_resolves_per_provider_and_decides_by_context() {
        use std::time::Duration;
        let c = toml::from_str::<MuConfig>(
            "[retry]\nmax_wait = \"10m\"\n[retry.providers.anthropic]\nmax_wait = \"3h\"\ncontext_below = 40\n",
        )
        .unwrap();
        let a = c.retry.policy("anthropic");
        assert_eq!((a.max_wait, a.context_below), (Duration::from_secs(3 * 3600), Some(40.0)));
        assert_eq!(c.retry.policy("openai").max_wait, Duration::from_secs(600));
        assert_eq!(MuConfig::default().retry.policy("x"), RetryPolicy::default());
        // Either condition retries: a long wait with a small context, or a long context with a short wait.
        assert_eq!(a.limit(10.0), Duration::MAX);
        assert_eq!(a.limit(60.0), Duration::from_secs(3 * 3600));
        assert_eq!(RetryPolicy::default().limit(0.0), DEFAULT_MAX_WAIT);
    }

    #[test]
    fn status_thresholds_default_and_reject_bad_values() {
        let d = toml::from_str::<MuConfig>("").unwrap().status;
        assert_eq!((d.warn_tokens, d.err_tokens, d.warn_percent, d.err_percent), (270_000, 500_000, 50.0, 70.0));
        let mut s = toml::from_str::<MuStatus>("warn_tokens = 100000\nerr_percent = 150\nerr_tokens = 0").unwrap();
        let mut w = Vec::new();
        check_status(&mut s, &mut w);
        assert_eq!(s, MuStatus { warn_tokens: 100_000, ..MuStatus::default() });
        assert_eq!(w.len(), 2, "{w:?}");
        assert!(!d.wrap);
        assert!(toml::from_str::<MuConfig>("[status]\nwrap = true").unwrap().status.wrap);
    }

    #[test]
    fn autocompact_is_off_by_default_and_needs_a_positive_idle_time() {
        use std::time::Duration;
        let d = toml::from_str::<MuConfig>("").unwrap().autocompact;
        assert_eq!((d.after_idle(), d.min_tokens), (None, 200_000));
        let a =
            toml::from_str::<MuConfig>("[autocompact]\nafter_idle = \"55m\"\nmin_tokens = 150000").unwrap().autocompact;
        assert_eq!((a.after_idle(), a.min_tokens), (Some(Duration::from_secs(55 * 60)), 150_000));
        for bad in ["soon", "0s"] {
            let a = MuAutocompact { after_idle: Some(bad.into()), ..MuAutocompact::default() };
            let mut w = Vec::new();
            check_autocompact(&a, &mut w);
            assert_eq!((a.after_idle(), w.len()), (None, 1), "{bad}: {w:?}");
        }
        let mut w = Vec::new();
        check_autocompact(&a, &mut w);
        assert!(w.is_empty());
    }

    #[test]
    fn task_budget_defaults_and_overrides() {
        let d = toml::from_str::<MuConfig>("").unwrap().task;
        assert_eq!((d.soft_request_budget, d.budget_notice), (200, true));
        let t = toml::from_str::<MuConfig>("[task]\nsoft_request_budget = 50\nbudget_notice = false").unwrap().task;
        assert_eq!((t.soft_request_budget, t.budget_notice), (50, false));
    }

    #[test]
    fn task_running_notice_defaults_to_30m_and_turns_off() {
        use std::time::Duration;
        let notice = |v: &str| {
            let t = MuTask { running_notice: v.into(), ..MuTask::default() };
            let mut w = Vec::new();
            check_task(&t, &mut w);
            (t.running_notice(), w.len())
        };
        assert_eq!(MuTask::default().running_notice(), Some(Duration::from_secs(1800)));
        assert_eq!(notice("1h"), (Some(Duration::from_secs(3600)), 0));
        assert_eq!(notice("off"), (None, 0));
        assert_eq!(notice("0s"), (None, 0));
        assert_eq!(notice("soon"), (Some(Duration::from_secs(1800)), 1), "a typo keeps the default and warns");
    }

    #[test]
    fn agent_idle_stop_defaults_to_ten_minutes_and_can_be_overridden() {
        use std::time::Duration;

        let stop = |text| toml::from_str::<MuConfig>(text).unwrap().agent.idle_stop_duration().unwrap();
        for text in ["", "[agent]\napproval_timeout = 30"] {
            assert_eq!(stop(text), Some(Duration::from_secs(600)));
        }
        assert_eq!(stop("[agent]\nidle_stop = '2m'"), Some(Duration::from_secs(120)));
        assert_eq!(stop("[agent]\nidle_stop = 'off'"), None);
    }

    #[test]
    fn the_agents_state_key_source_and_session_sources_parse() {
        let a = toml::from_str::<MuConfig>("[agent]\nstate_key = \"ssh\"\nstate_key_file = \"/k\"").unwrap().agent;
        assert_eq!((a.state_key, a.state_key_file.as_deref(), a.state_key_command), (StateKey::Ssh, Some("/k"), None));
        let d = MuAgent::default();
        assert!(d.state_key == StateKey::Off && d.state_key_file.is_none() && d.state_key_command.is_none());
        assert!(MuConfig::default().sessions.sources.is_none());
        let s = toml::from_str::<MuConfig>("[sessions]\nsources = [[\"mu\", \"remote\", \"rows\"], [\"x\"]]")
            .unwrap()
            .sessions;
        assert_eq!(
            s.sources,
            Some(vec![vec!["mu".to_string(), "remote".to_string(), "rows".to_string()], vec!["x".to_string()]])
        );
    }

    #[test]
    fn bell_defaults_on_and_switches_off_per_trigger() {
        assert_eq!(toml::from_str::<MuConfig>("").unwrap().bell, MuBell::default());
        let b = toml::from_str::<MuConfig>("[bell]\nturn_end = false").unwrap().bell;
        assert_eq!(b, MuBell { turn_end: false, attention: true });
    }

    #[test]
    fn notify_is_what_bell_implies_until_a_notify_table_is_set() {
        let table = |text: &str| text.parse::<toml::Table>().unwrap();
        let bell = MuBell { turn_end: false, attention: false };
        let mut w = Vec::new();
        let n = notify_switches(&table(""), bell, &mut w);
        assert_eq!(n, MuNotify { request: false, turn_end: false, ..MuNotify::default() });
        assert!(w.is_empty());
        assert_eq!(notify_switches(&table(""), MuBell::default(), &mut w), MuNotify::default());
        assert_eq!(MuConfig::default().notify, MuNotify::default());
    }

    #[test]
    fn a_notify_table_wins_over_bell_and_a_bad_one_reads_as_defaults() {
        let mut w = Vec::new();
        let text = "[notify]\nrequest = true\njob_done = true\n[bell]\nturn_end = false\nattention = false\n";
        let n = notify_switches(&text.parse().unwrap(), MuBell { turn_end: false, attention: false }, &mut w);
        assert_eq!(n, MuNotify { job_done: true, ..MuNotify::default() });
        assert_eq!(w.len(), 1, "[bell] is named as ignored: {w:?}");
        assert!(w[0].contains("[bell] is ignored"));

        let mut w = Vec::new();
        let n = notify_switches(&"notify = 3".parse().unwrap(), MuBell::default(), &mut w);
        assert_eq!(n, MuNotify::default());
        assert_eq!(w.len(), 1, "{w:?}");
    }

    #[test]
    fn notify_switches_parse_and_each_kind_follows_its_own() {
        let n = toml::from_str::<MuNotify>("turn_failed = true\nlocked = true").unwrap();
        assert_eq!(n, MuNotify { turn_failed: true, locked: true, ..MuNotify::default() });
        let kinds =
            [NotifyKind::Request, NotifyKind::TurnEnd, NotifyKind::TurnFailed, NotifyKind::JobDone, NotifyKind::Locked];
        assert_eq!(kinds.map(|k| MuNotify::default().wants(k)), [true, true, false, false, false]);
        assert_eq!(kinds.map(|k| n.wants(k)), [true, true, true, false, true]);
    }

    #[test]
    fn pr_notify_switches_have_independent_defaults_and_overrides() {
        let kinds = [NotifyKind::PrChecksFailed, NotifyKind::PrReview, NotifyKind::PrMerged];
        let defaults = MuNotify::from_bell(MuBell { turn_end: false, attention: false });
        assert_eq!(kinds.map(|kind| defaults.wants(kind)), [true, true, false]);
        let config =
            toml::from_str::<MuNotify>("pr_checks_failed = false\npr_review = false\npr_merged = true").unwrap();
        assert_eq!(kinds.map(|kind| config.wants(kind)), [false, false, true]);
    }

    #[test]
    fn display_cut_offs_and_fold_are_optional_and_a_bad_fold_reads_as_unset() {
        let d = toml::from_str::<MuConfig>("").unwrap().display;
        assert_eq!((d.fold, d.smooth_streaming, d.bash_tail, d.diff_cut), (None, None, None, None));
        let usage = |text: &str| toml::from_str::<MuConfig>(text).unwrap().display.usage.shown();
        assert_eq!(usage(""), crate::usage_line::UsageItems::TURN, "on by default");
        assert!(usage("[display.usage]\nenabled = false\nitems = [\"turn.cost\"]").is_empty());
        assert_eq!(usage("[display.usage]\nitems = [\"turn.cost\"]"), crate::usage_line::UsageItems::of(["turn.cost"]));
        let text = "[display]\nfold = \"expanded\"\nsmooth_streaming = false\nbash_tail = 30\ndiff_cut = 100\n";
        let d = toml::from_str::<MuConfig>(text).unwrap().display;
        assert_eq!((d.fold, d.smooth_streaming), (Some(DisplayFold::Expanded), Some(false)));
        assert_eq!((d.bash_tail, d.diff_cut, d.text_cut), (Some(30), Some(100), None));
        let d = toml::from_str::<MuConfig>("[display]\nfold = \"sideways\"").unwrap().display;
        assert_eq!(d.fold, None);
    }

    #[test]
    fn smooth_streaming_follows_omp_unless_display_sets_it() {
        let mut cfg = Configs::default();
        assert!(cfg.smooth_streaming());
        cfg.omp.display.smooth_streaming = false;
        assert!(!cfg.smooth_streaming());
        cfg.mu.display.smooth_streaming = Some(true);
        assert!(cfg.smooth_streaming());
    }

    #[test]
    fn hyperlinks_default_on_and_switch_off() {
        assert!(toml::from_str::<MuConfig>("").unwrap().display.hyperlinks);
        assert!(toml::from_str::<MuConfig>("[display]\nhide_thinking_block = true").unwrap().display.hyperlinks);
        assert!(!toml::from_str::<MuConfig>("[display]\nhyperlinks = false").unwrap().display.hyperlinks);
    }

    #[test]
    fn the_removed_settings_warn_and_other_sections_still_load() {
        let path = mu_testutil::home().join("config.toml");
        let text = "[bash]\nwait_sleep_secs = 0\n[experimental]\ninterruptible_wait = true\n\
                    [autocompact]\nbefore_cache_expiry = \"1m\"\nmin_tokens = 1000\n\
                    [ask]\nnudge = false\n[bell]\nattention = false\n";
        std::fs::write(&path, text).unwrap();
        let mut warnings = Vec::new();
        let config = load_mu(&paths::Home::from_env(), &mut warnings);
        assert!(!config.ask.nudge && !config.bell.attention, "other sections still load");
        assert_eq!((config.autocompact.after_idle(), config.autocompact.min_tokens), (None, 1000));
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        assert!(warnings.iter().any(|w| w.contains("before_cache_expiry is no longer read")), "{warnings:?}");
        assert!(warnings.iter().any(|w| w.contains("[bash] is no longer read")), "{warnings:?}");
        assert!(warnings.iter().any(|w| w.contains("[experimental] is no longer read")), "{warnings:?}");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn permissions_default_to_yolo_and_warn_on_bad_values() {
        let default = load_permissions(&toml::Value::Table(Default::default()), &mut Vec::new());
        assert_eq!(default.mode, PermissionMode::Yolo);
        assert!(default.readonly_bash);
        assert!(default.rules.is_empty());

        let mut w = Vec::new();
        let text: toml::Table =
            "mode = \"nope\"\nreadonly_bash = 3\n[rules]\nbash = { \"git push *\" = \"deny\" }".parse().unwrap();
        let p = load_permissions(&toml::Value::Table(text), &mut w);
        assert_eq!(p.mode, PermissionMode::Ask, "a bad mode falls back to ask");
        assert!(p.readonly_bash, "a bad readonly_bash falls back to true");
        assert_eq!(p.rules.0.len(), 1);
        assert_eq!(w.len(), 2, "{w:?}");
        assert!(w[0].contains("mode"));

        let mut w = Vec::new();
        let text: toml::Table = "[rules]\nbash = \"push\"".parse().unwrap();
        let p = load_permissions(&toml::Value::Table(text), &mut w);
        assert!(p.rules.is_empty(), "an unknown action never becomes allow");
        assert_eq!(w.len(), 1);

        let mut w = Vec::new();
        let text: toml::Table = "[rules]\n\"mcp__github_*\" = \"allow\"".parse().unwrap();
        let p = load_permissions(&toml::Value::Table(text), &mut w);
        assert!(w.is_empty());
        assert_eq!(p.rules.0[0].1.pattern, "*", "a string value means every call of the tool");
    }

    #[test]
    fn durations_are_groups_of_a_number_and_one_unit() {
        use std::time::Duration;
        assert_eq!(parse_duration("90s"), Some(Duration::from_secs(90)));
        assert_eq!(parse_duration("30m"), Some(Duration::from_secs(1800)));
        assert_eq!(parse_duration(" 2h "), Some(Duration::from_secs(7200)));
        assert_eq!(parse_duration("1d"), Some(Duration::from_secs(86400)));
        assert_eq!(parse_duration("1h30m"), Some(Duration::from_secs(5400)));
        assert_eq!(parse_duration("2d3h"), Some(Duration::from_secs(183_600)));
        assert_eq!(parse_duration("1s1s"), Some(Duration::from_secs(2)));
        for bad in ["", "  ", "5", "m", "1.5h", "-1m", "2x", "5é", "1h30", "1h 30m", "h1", "1h-30m"] {
            assert_eq!(parse_duration(bad), None, "{bad}");
        }
        assert_eq!(parse_duration("18446744073709551615d"), None, "an overflowing count is not a duration");
        let r = toml::from_str::<MuRetry>("max_wait = \"soon\"\ncontext_below = 150\n[providers.x]\nmax_wait = \"1h\"")
            .unwrap();
        let mut w = Vec::new();
        check_retry(&r, &mut w);
        assert_eq!(w.len(), 2, "{w:?}");
        assert_eq!(r.policy("y").max_wait, DEFAULT_MAX_WAIT);
    }

    #[test]
    fn max_attempts_is_kept_between_1_and_20() {
        let kept = toml::from_str::<MuRetry>("max_attempts = 7").unwrap();
        let mut w = Vec::new();
        check_retry(&kept, &mut w);
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(kept.max_attempts(), 7);
        assert_eq!(MuRetry::default().max_attempts(), DEFAULT_MAX_ATTEMPTS);

        for bad in [0, 21] {
            let r = toml::from_str::<MuRetry>(&format!("max_attempts = {bad}")).unwrap();
            let mut w = Vec::new();
            check_retry(&r, &mut w);
            assert_eq!(
                w,
                [format!("config.toml: [retry] max_attempts {bad} is not between 1 and 20; using the default")]
            );
            assert_eq!(r.max_attempts(), DEFAULT_MAX_ATTEMPTS);
        }
    }

    #[test]
    fn realistic_configs() {
        let omp: OmpConfig = serde_yaml_ng::from_str("unknown: {a: 1}\nskills:\n  enableClaudeUser: true\n").unwrap();
        assert!(omp.skills.enable_claude_user);
        let cfg = Configs::from_models_toml(
            "[compaction.thresholds]\n\"anthropic/claude-haiku-5-5\" = \"f20000\"\n\"openai/*\" = \"50%\"\nbig = 800000\n",
        );
        let t = cfg.thresholds();
        assert_eq!(t["anthropic/claude-haiku-5-5"], Threshold::Fixed(20000));
        assert_eq!(t["openai/*"], Threshold::Percent(50));
        assert_eq!(t["big"], Threshold::Window(800000));
    }

    #[test]
    fn display_flags() {
        let omp: OmpConfig =
            serde_yaml_ng::from_str("hideThinkingBlock: true\ndisplay:\n  smoothStreaming: false\n").unwrap();
        assert!(omp.hide_thinking_block);
        assert!(!omp.display.smooth_streaming);
        let omp: OmpConfig = serde_yaml_ng::from_str("{}").unwrap();
        assert!(!omp.hide_thinking_block);
        assert!(omp.display.smooth_streaming);
    }

    #[test]
    fn mu_display_setting_wins_over_omps() {
        let mut cfg = Configs::default();
        cfg.omp.hide_thinking_block = true;
        assert!(cfg.hide_thinking_block());
        cfg.mu = toml::from_str("[display]\nhide_thinking_block = false\n").unwrap();
        assert!(!cfg.hide_thinking_block());
        cfg.mu = toml::from_str("[display]\n").unwrap();
        assert!(cfg.hide_thinking_block());
    }

    #[test]
    fn the_desktop_app_folds_thinking_unless_told_to_show_it() {
        let mut cfg = Configs::default();
        assert!(cfg.gui_hides_thinking());
        cfg.mu = toml::from_str("[display]\nhide_thinking_block = false\n").unwrap();
        assert!(!cfg.gui_hides_thinking());
        cfg.mu = toml::from_str("[display]\nhide_thinking_block = true\n").unwrap();
        assert!(cfg.gui_hides_thinking());
    }

    #[test]
    fn the_desktop_app_defaults_to_noir_unless_theme_source_is_set() {
        let mut cfg = Configs::default();
        assert_eq!(cfg.mu.theme.source, "tokyo-night");
        assert_eq!(cfg.gui_theme_source(), "noir");
        cfg.mu = toml::from_str("[theme]\ncards = \"outline\"\n").unwrap();
        assert_eq!(cfg.mu.theme.source, "tokyo-night");
        assert_eq!(cfg.gui_theme_source(), "noir");
        cfg.mu = toml::from_str("[theme]\nsource = \"tokyo-night\"\n").unwrap();
        assert_eq!(cfg.gui_theme_source(), "tokyo-night");
        cfg.mu = toml::from_str("[theme]\nsource = \"catppuccin\"\n").unwrap();
        assert_eq!(cfg.gui_theme_source(), "catppuccin");
    }

    #[test]
    fn thresholds_are_clamped_not_truncated() {
        let mut w = Vec::new();
        let big = toml::Value::Integer(5_000_000_000);
        assert_eq!(Threshold::from_toml(&big, "m", &mut w), Some(Threshold::Window(MAX_THRESHOLD)));
        assert_eq!(w.len(), 1);
        assert_eq!(Threshold::from_toml(&toml::Value::Integer(-5), "m", &mut w), None);
        assert_eq!(Threshold::from_str("f999999999999", "m", &mut w), Some(Threshold::Fixed(MAX_THRESHOLD)));
    }

    #[test]
    fn one_bad_section_does_not_drop_the_rest() {
        let doc: serde_yaml_ng::Mapping = serde_yaml_ng::from_str("composer: {shape: box}\nskills: 7\n").unwrap();
        let mut w = Vec::new();
        let composer: OmpComposer = yaml_section(&doc, "composer", "config.yml", &mut w);
        let skills: OmpSkills = yaml_section(&doc, "skills", "config.yml", &mut w);
        assert_eq!(composer.shape.as_deref(), Some("box"));
        assert!(!skills.enable_claude_user);
        assert_eq!(w.len(), 1);
        assert!(w[0].contains("skills"));
    }

    #[test]
    fn try_reload_rejects_malformed_toml_and_loads_valid_changes() {
        let root = std::env::temp_dir().join(format!("mu-try-reload-{}", uuid::Uuid::new_v4()));
        let home = paths::Home::at(root.clone());
        let dir = home.mu_home().to_path_buf();
        std::fs::create_dir_all(&dir).unwrap();

        std::fs::write(dir.join("config.toml"), "[ask]\nnudge = false\n").unwrap();
        let cfg = Configs::try_reload_in(&home).unwrap();
        assert!(!cfg.mu.ask.nudge);

        std::fs::write(dir.join("config.toml"), "[ask\nnot valid toml = =").unwrap();
        let errs = Configs::try_reload_in(&home).unwrap_err();
        assert_eq!(errs.len(), 1);
        assert!(errs[0].contains("config.toml"), "{errs:?}");

        std::fs::write(dir.join("config.toml"), "[ask]\nnudge = true\n").unwrap();
        std::fs::write(dir.join("models.toml"), "= bad =").unwrap();
        let errs = Configs::try_reload_in(&home).unwrap_err();
        assert_eq!(errs.len(), 1);
        assert!(errs[0].contains("models.toml"), "{errs:?}");

        std::fs::write(dir.join("models.toml"), "[sets.main]\ndefault = \"anthropic/claude\"\n").unwrap();
        let cfg = Configs::try_reload_in(&home).unwrap();
        assert!(cfg.mu.ask.nudge);
        assert_eq!(cfg.role("default").as_deref(), Some("anthropic/claude"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn runtime_config_dirs_expand_leading_tilde_against_home() {
        let root = std::env::temp_dir().join(format!("mu-tilde-cfg-{}", uuid::Uuid::new_v4()));
        let home = paths::Home::at(root.clone());
        let dir = home.mu_home().to_path_buf();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("config.toml"),
            "[claude]\nconfig_dir = \"~/.claude-private\"\n[antigravity]\ngemini_dir = \"~/.gemini-alt\"\n",
        )
        .unwrap();

        let cfg = Configs::load_in(&home);
        assert_eq!(cfg.mu.claude.config_dir, Some(root.join(".claude-private")));
        assert_eq!(cfg.mu.antigravity.gemini_dir, Some(root.join(".gemini-alt")));

        let claude_dir = root.join(".claude-private");
        std::fs::create_dir_all(&claude_dir).unwrap();
        std::fs::write(claude_dir.join("settings.json"), r#"{"model":"sonnet"}"#).unwrap();
        let preview = preview_runtime_import_in(&home, RuntimeImport::ClaudeCode);
        assert!(preview.lines.iter().any(|l| l.contains("claude-code/sonnet")), "{:?}", preview.lines);

        let _ = std::fs::remove_dir_all(&root);
    }
}
