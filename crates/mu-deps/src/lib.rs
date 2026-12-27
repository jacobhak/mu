mod exec;
mod probe;

pub use exec::Cancel;
pub use probe::{parse_tool_version, pinned_in, probe_output, probe_version};

use mu_base::config::Configs;
use mu_base::dependencies::{Action, Auth, Dependency, Facts, Finding, Plan, PlanRequest, Severity, Source, State};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// The scripts that fetch the pinned releases, and the pins they are run with.
pub const FETCH_OMP: &str = include_str!("../../../scripts/fetch-omp.sh");
pub const FETCH_PI: &str = include_str!("../../../scripts/fetch-pi.sh");
pub const PINS: &str = include_str!("../../../upstream.toml");

/// A pinned dependency: the upstream release mu downloads.
struct PinnedSpec {
    id: &'static str,
    label: &'static str,
    /// The gateway plugin that runs it.
    plugin: &'static str,
    /// File names under `$MU_HOME/bin` it owns.
    files: &'static [&'static str],
    size: &'static str,
    purpose: &'static str,
    login: &'static str,
}

const PINNED: [PinnedSpec; 2] = [
    PinnedSpec {
        id: "omp",
        label: "omp (gateway)",
        plugin: "gateway",
        files: &["omp"],
        size: "about 300 MB",
        purpose: "Providers without an API key in mu and their subscription sign-ins, through the `gateway` plugin.",
        login: "/login, then pick an omp provider",
    },
    PinnedSpec {
        id: "pi",
        label: "pi (gateway-pi)",
        plugin: "gateway-pi",
        files: &["pi", "pi.pkg"],
        size: "about 130 MB",
        purpose: "Use the pi coding agent for subscription sign-ins and other providers.",
        login: "/login, then pick a pi provider",
    },
];

/// An external runtime: the user's own program.
struct ExternalSpec {
    id: &'static str,
    label: &'static str,
    purpose: &'static str,
    login: &'static str,
    guidance: &'static [&'static str],
}

const EXTERNAL: [ExternalSpec; 3] = [
    ExternalSpec {
        id: "claude",
        label: "Claude Code",
        purpose: "`claude-code/*` models through your installed Claude Code CLI and its own login.",
        login: "claude auth login",
        guidance: &[
            "curl -fsSL https://claude.ai/install.sh | bash",
            "brew install --cask claude-code",
            "Not on PATH? Set `[claude] command` in config.toml.",
        ],
    },
    ExternalSpec {
        id: "codex",
        label: "Codex CLI",
        purpose: "`codex/*` models through your installed Codex CLI and its own ChatGPT login.",
        login: "codex login",
        guidance: &[
            "curl -fsSL https://chatgpt.com/codex/install.sh | sh",
            "Not on PATH? Set `[codex] command` in config.toml.",
        ],
    },
    ExternalSpec {
        id: "antigravity",
        label: "Antigravity CLI",
        purpose: "`antigravity/*` models through your installed Antigravity CLI and its own Google login.",
        login: "agy login",
        guidance: &[
            "curl -fsSL https://antigravity.google/cli/install.sh | bash",
            "Not on PATH? Set `[antigravity] command` in config.toml.",
        ],
    },
];

/// The prediction weights.
pub const SMOLLM: &str = "smollm";
const SMOLLM_SIZE: &str = "about 140 MiB";
const SMOLLM_SOURCES: &str = "https://huggingface.co/HuggingFaceTB/SmolLM2-135M and \
                              https://huggingface.co/QuantFactory/SmolLM2-135M-GGUF, at the revisions mu-predict pins";

/// A runtime's config: `[claude]`, `[codex]` or `[antigravity]`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Runtime {
    pub enabled: bool,
    pub command: Option<String>,
    /// Optional runtime config directory (`[claude] config_dir`, `[antigravity] gemini_dir`).
    pub config_dir: Option<PathBuf>,
    /// The config refers to it: a `[<name>]` section or a model of its provider in `models.toml`. A runtime that is
    /// enabled by default and never mentioned is not one the user chose, so its absence is not a problem.
    pub used: bool,
}

/// What the config says that the catalog needs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inputs {
    /// `[gateway] plugin`.
    pub gateway_plugin: Option<String>,
    pub claude: Runtime,
    pub codex: Runtime,
    pub antigravity: Runtime,
    /// Where a relative `command` is looked up: the profile's home.
    pub config_dir: PathBuf,
    /// `[predict] engine = "smollm"`.
    pub smollm: bool,
    /// The stdio MCP servers the config defines: (name, command).
    pub mcp: Vec<(String, String)>,
}

impl Inputs {
    pub fn from_configs(cfg: &Configs, mcp: Vec<(String, String)>) -> Self {
        let table = mu_common::paths::load_config().0;
        let models = cfg.models.borrow();
        let ids: Vec<&String> = models
            .sets
            .values()
            .flat_map(|s| s.values())
            .chain(models.models.keys())
            .chain(models.failover.sets.values().flat_map(|s| s.values().flatten()))
            .collect();
        let rt =
            |name: &str, prefix: &str, enabled: bool, command: &Option<String>, config_dir: &Option<PathBuf>| Runtime {
                enabled,
                command: command.clone(),
                config_dir: config_dir.clone(),
                used: table.get(name).is_some() || ids.iter().any(|id| id.starts_with(prefix)),
            };
        Self {
            gateway_plugin: cfg.mu.gateway.plugin.clone().filter(|p| !p.is_empty()),
            claude: rt(
                "claude",
                "claude-code/",
                cfg.mu.claude.enabled,
                &cfg.mu.claude.command,
                &cfg.mu.claude.config_dir,
            ),
            codex: rt("codex", "codex/", cfg.mu.codex.enabled, &cfg.mu.codex.command, &None),
            antigravity: rt(
                "antigravity",
                "antigravity/",
                cfg.mu.antigravity.enabled,
                &cfg.mu.antigravity.command,
                &cfg.mu.antigravity.gemini_dir,
            ),
            config_dir: mu_common::paths::profile_home(),
            smollm: cfg.mu.predict.engine == "smollm",
            mcp,
        }
    }

    fn runtime(&self, id: &str) -> &Runtime {
        match id {
            "claude" => &self.claude,
            "codex" => &self.codex,
            _ => &self.antigravity,
        }
    }
}

/// The text of the fetch scripts; tests replace them.
#[derive(Clone)]
pub struct Scripts {
    pub omp: String,
    pub pi: String,
}

impl Default for Scripts {
    fn default() -> Self {
        Self { omp: FETCH_OMP.into(), pi: FETCH_PI.into() }
    }
}

/// What an action runs. Built from the catalog by `Engine::plan`, never from a request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Operation {
    /// Run a fetch script for `version` into `dest`. `keep_gateway` is a gateway plugin to write to `[gateway]
    /// plugin` first, so that adding a second backend does not change which gateway runs.
    Fetch {
        id: String,
        version: String,
        dest: PathBuf,
        keep_gateway: Option<String>,
    },
    /// Run the predict plugin's setup.
    Setup {
        program: PathBuf,
        args: Vec<String>,
    },
    Remove {
        paths: Vec<PathBuf>,
    },
    /// `table.key = value` in the profile's `config.toml`.
    SetConfig {
        table: &'static str,
        key: &'static str,
        value: String,
    },
}

/// A planned action: the plan to show and what runs when it is confirmed.
#[derive(Clone, Debug)]
pub struct Prepared {
    pub plan: Plan,
    pub op: Option<Operation>,
}

pub struct Engine {
    pub mu_home: PathBuf,
    pub config_path: PathBuf,
    /// Names the machine in the facts.
    pub host: String,
    /// The predict plugin binary.
    pub predict_bin: PathBuf,
    pub scripts: Scripts,
    pub pins: String,
    /// The platform name the releases use, `None` where there is no release.
    pub platform: Option<&'static str>,
    /// `MU_GATEWAY_URL` is set: it wins over the chosen plugin.
    pub gateway_url: bool,
    /// The directories of `PATH`.
    pub path: Vec<PathBuf>,
}

fn hostname() -> String {
    let mut buf = [0u8; 256];
    // SAFETY: the buffer is valid for its length; gethostname writes at most that many bytes.
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
    if rc != 0 {
        return "this machine".into();
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end]).into_owned()
}

fn release_platform() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some("linux-x64"),
        ("linux", "aarch64") => Some("linux-arm64"),
        ("macos", "aarch64") => Some("darwin-arm64"),
        ("macos", "x86_64") => Some("darwin-x64"),
        _ => None,
    }
}

fn which(program: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    if program.contains('/') {
        let p = Path::new(program);
        return p.is_file().then(|| p.to_path_buf());
    }
    dirs.iter().map(|d| d.join(program)).find(|p| p.is_file())
}

static PLAN_SEQ: AtomicU64 = AtomicU64::new(0);

fn mint(id: &str, action: Action) -> String {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    format!("{id}-{}-{nanos:x}-{}", action.name(), PLAN_SEQ.fetch_add(1, Ordering::Relaxed))
}

/// A pinned dependency as found on disk.
struct Found {
    state: State,
    version: Option<String>,
    detail: Option<String>,
    path: PathBuf,
    /// The path is a symlink: someone else's program, which mu leaves alone.
    linked: Option<PathBuf>,
}

impl Engine {
    /// The engine for this process's profile.
    pub fn new() -> Self {
        let mu_home = mu_common::paths::mu_home();
        let predict_bin = mu_common::paths::self_exe()
            .ok()
            .and_then(|e| e.parent().map(|d| d.join("mu-predict")))
            .filter(|p| p.is_file())
            .or_else(|| Some(mu_home.join("bin/mu-predict")).filter(|p| p.is_file()))
            .unwrap_or_else(|| PathBuf::from("mu-predict"));
        Self {
            config_path: mu_common::paths::config_path(),
            host: hostname(),
            predict_bin,
            scripts: Scripts::default(),
            pins: PINS.into(),
            platform: release_platform(),
            gateway_url: std::env::var_os("MU_GATEWAY_URL").is_some_and(|u| !u.is_empty()),
            path: std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default(),
            mu_home,
        }
    }

    fn bin(&self, name: &str) -> PathBuf {
        self.mu_home.join("bin").join(name)
    }

    fn pin(&self, id: &str) -> Option<String> {
        pinned_in(&self.pins, id)
    }

    fn weights_dir(&self) -> PathBuf {
        self.mu_home.join("models").join("SmolLM2-135M")
    }

    fn found(&self, spec: &PinnedSpec) -> Option<Found> {
        let path = self.bin(spec.files[0]);
        let meta = std::fs::symlink_metadata(&path).ok()?;
        let linked = meta.file_type().is_symlink().then(|| std::fs::read_link(&path).unwrap_or_default());
        let pin = self.pin(spec.id);
        let (state, version, detail) = match probe_version(&path) {
            None => (State::Broken, None, Some(format!("`{} --version` did not answer", path.display()))),
            Some(v) if pin.as_deref() == Some(v.as_str()) => (State::Ok, Some(v), None),
            Some(v) => (State::Behind, Some(v), None),
        };
        Some(Found { state, version, detail, path, linked })
    }

    /// The gateway plugins whose backend is installed under `$MU_HOME/bin`. A copy on `PATH` is not one.
    fn managed_plugins(&self) -> Vec<&'static str> {
        PINNED.iter().filter(|s| std::fs::symlink_metadata(self.bin(s.files[0])).is_ok()).map(|s| s.plugin).collect()
    }

    /// The gateway plugin in use: the one `[gateway] plugin` names, else the only installed backend's.
    pub fn selected_gateway(&self, inp: &Inputs) -> Option<String> {
        if let Some(p) = &inp.gateway_plugin {
            return Some(p.clone());
        }
        match self.managed_plugins().as_slice() {
            [only] => Some((*only).to_string()),
            _ => None,
        }
    }

    /// Every dependency and how it is on this host. Starts programs only to ask their version, and the predict
    /// plugin to check the weights; downloads nothing.
    pub fn list(&self, inp: &Inputs) -> Vec<Dependency> {
        self.probe(inp, |_| true)
    }

    fn probe(&self, inp: &Inputs, include: impl Fn(&str) -> bool) -> Vec<Dependency> {
        let mut out = Vec::new();
        for spec in &PINNED {
            if include(spec.id) {
                out.push(self.pinned(spec, inp));
            }
        }
        for spec in &EXTERNAL {
            if include(spec.id) {
                out.push(self.external(spec, inp));
            }
        }
        if include("smollm") {
            out.push(self.smollm(inp));
        }
        for (name, command) in &inp.mcp {
            if include(&format!("mcp:{name}")) {
                out.push(self.mcp(name, command));
            }
        }
        out
    }

    pub fn get(&self, inp: &Inputs, id: &str) -> Option<Dependency> {
        self.probe(inp, |candidate| candidate == id).pop()
    }

    fn pinned(&self, spec: &PinnedSpec, inp: &Inputs) -> Dependency {
        let found = self.found(spec);
        let path = self.bin(spec.files[0]);
        let elsewhere =
            which(spec.id, &self.path).filter(|p| p != &path && found.is_none()).map(|p| p.display().to_string());
        let enabled = found.is_some() && self.selected_gateway(inp).as_deref() == Some(spec.plugin);
        let (state, version, mut detail) = match &found {
            Some(f) => (f.state, f.version.clone(), f.detail.clone()),
            None => (State::Missing, None, None),
        };
        if let Some(l) = found.as_ref().and_then(|f| f.linked.as_ref()) {
            detail = Some(format!("{} is a link to {}: mu leaves it alone", path.display(), l.display()));
        } else if found.is_none()
            && let Some(e) = &elsewhere
        {
            detail =
                Some(format!("{e} is on PATH; mu does not use or replace it (the gateway uses {})", path.display()));
        }
        let linked = found.as_ref().is_some_and(|f| f.linked.is_some());
        let mut actions = Vec::new();
        match state {
            State::Missing => actions.push(Action::Install),
            _ if linked => {}
            State::Ok => actions.push(Action::Remove),
            State::Behind | State::Broken | State::Incompatible => actions.extend([Action::Update, Action::Remove]),
        }
        if matches!(state, State::Ok | State::Behind) && !enabled {
            actions.push(Action::Activate);
        }
        Dependency {
            id: spec.id.into(),
            label: spec.label.into(),
            purpose: spec.purpose.into(),
            source: Source::Pinned,
            state,
            version,
            pinned: self.pin(spec.id),
            required: None,
            path: found.as_ref().map(|f| f.path.display().to_string()).or_else(|| Some(path.display().to_string())),
            elsewhere,
            enabled,
            detail,
            auth: Some(Auth { state: "unchecked".into(), login: spec.login.into() }),
            actions,
            guidance: Vec::new(),
        }
    }

    fn external(&self, spec: &ExternalSpec, inp: &Inputs) -> Dependency {
        let rt = inp.runtime(spec.id);
        let command = rt.command.as_deref();
        let resolved = match spec.id {
            "claude" => mu_claude::resolve_command(command, &inp.config_dir),
            "codex" => mu_codex::resolve_command(command, &inp.config_dir),
            _ => mu_antigravity::resolve_command(command, &inp.config_dir),
        };
        let required = (spec.id == "claude").then(|| {
            let m = mu_claude::MIN_CLAUDE_VERSION;
            format!("{}.{}.{}", m.0, m.1, m.2)
        });
        let (state, version, detail) = match &resolved {
            None => {
                let why =
                    command.map(|c| format!("`[{}] command = {c:?}` was not found", spec.id)).unwrap_or_else(|| {
                        format!("no `{}` on PATH", if spec.id == "antigravity" { "agy" } else { spec.id })
                    });
                (State::Missing, None, Some(why))
            }
            Some(p) => match probe_output(p).as_deref().and_then(probe::semver_in) {
                None => (State::Broken, None, Some(format!("`{} --version` did not report a version", p.display()))),
                Some(v) => {
                    let too_old =
                        spec.id == "claude" && probe::triple(&v).is_some_and(|t| t < mu_claude::MIN_CLAUDE_VERSION);
                    if too_old {
                        let why = format!("{v} is older than the {} mu needs", required.clone().unwrap_or_default());
                        (State::Incompatible, Some(v), Some(why))
                    } else {
                        (State::Ok, Some(v), None)
                    }
                }
            },
        };
        let mut guidance: Vec<String> = Vec::new();
        if matches!(state, State::Missing | State::Incompatible) {
            guidance = spec.guidance.iter().map(|s| (*s).to_string()).collect();
        }
        Dependency {
            id: spec.id.into(),
            label: spec.label.into(),
            purpose: spec.purpose.into(),
            source: Source::External,
            state,
            version,
            pinned: None,
            required,
            path: resolved.map(|p| p.display().to_string()),
            elsewhere: None,
            enabled: rt.enabled && rt.used,
            detail,
            auth: Some(Auth { state: "unchecked".into(), login: spec.login.into() }),
            actions: if matches!(state, State::Missing | State::Incompatible) { vec![Action::Install] } else { vec![] },
            guidance,
        }
    }

    fn smollm(&self, inp: &Inputs) -> Dependency {
        let dir = self.weights_dir();
        let (state, detail) = if !self.predict_bin.is_file() && self.predict_bin.components().count() > 1 {
            (
                State::Broken,
                Some(format!("{} is not installed, so the weights cannot be checked", self.predict_bin.display())),
            )
        } else {
            match exec::capture(&self.predict_bin, &["setup", "smollm", "--status"]) {
                Err(e) => (State::Broken, Some(format!("cannot run {}: {e}", self.predict_bin.display()))),
                Ok((0, _)) => (State::Ok, None),
                Ok((_, out)) => (State::Missing, out.lines().rev().find(|l| !l.trim().is_empty()).map(str::to_string)),
            }
        };
        let present = dir.exists();
        let mut actions = Vec::new();
        match state {
            State::Ok => actions.push(Action::Remove),
            State::Missing => {
                actions.push(Action::Install);
                if present {
                    actions.push(Action::Remove);
                }
            }
            _ => {}
        }
        if state == State::Ok && !inp.smollm {
            actions.push(Action::Activate);
        }
        Dependency {
            id: SMOLLM.into(),
            label: "SmolLM2 prediction weights".into(),
            purpose: "The optional SmolLM engine for ghost-text prediction; the default n-gram engine needs nothing."
                .into(),
            source: Source::Data,
            state,
            version: None,
            pinned: None,
            required: None,
            path: Some(dir.display().to_string()),
            elsewhere: None,
            enabled: inp.smollm,
            detail,
            auth: None,
            actions,
            guidance: Vec::new(),
        }
    }

    /// What `action` on `req.id` would do, with the facts to show. Changes nothing.
    pub fn plan(&self, inp: &Inputs, req: &PlanRequest) -> Result<Prepared, String> {
        let dep = self.get(inp, &req.id).ok_or_else(|| format!("no dependency `{}`", req.id))?;
        if !dep.actions.contains(&req.action) {
            return Err(format!("{} cannot be {}d now: {}", dep.id, req.action.name(), self.why_not(&dep, req.action)));
        }
        let mut facts = Facts { host: self.host_line(), ..Facts::default() };
        let id = dep.id.clone();
        let plan = |facts: Facts, runnable: bool, guidance: Vec<String>| Plan {
            plan: mint(&id, req.action),
            id: id.clone(),
            action: req.action,
            facts,
            runnable,
            guidance,
        };
        match dep.source {
            Source::External => {
                facts.impacts.push(
                    "mu does not install or update this program: it is yours, and mu runs no installer for it.".into(),
                );
                facts.impacts.push("Nothing on this host changes until you run one of the commands.".into());
                Ok(Prepared { plan: plan(facts, false, dep.guidance.clone()), op: None })
            }
            Source::Mcp => Err(format!("{} is an MCP server's command: install it yourself", dep.id)),
            Source::Pinned => self.plan_pinned(inp, &dep, req.action, facts, plan),
            Source::Data => self.plan_smollm(inp, &dep, req.action, facts, plan),
        }
    }

    fn why_not(&self, dep: &Dependency, action: Action) -> String {
        if dep.detail.as_deref().is_some_and(|d| d.contains("mu leaves it alone")) {
            return dep.detail.clone().unwrap_or_default();
        }
        match action {
            Action::Install => "it is already installed".into(),
            Action::Update => "it is not installed, or already at the pin".into(),
            Action::Remove => "it is not installed".into(),
            Action::Activate => "it is not installed, or already in use".into(),
        }
    }

    fn host_line(&self) -> String {
        format!("{} (MU_HOME {})", self.host, self.mu_home.display())
    }

    fn gateway_lines(
        &self,
        inp: &Inputs,
        spec: &PinnedSpec,
        installing: bool,
        keep: &mut Option<String>,
    ) -> Vec<String> {
        let mut lines = vec!["Sign in through the gateway after installation.".to_string()];
        match (&inp.gateway_plugin, installing) {
            (Some(p), _) if p == spec.plugin => {
                lines.push(format!("`[gateway] plugin` is already \"{p}\": it is used as soon as it is installed."));
            }
            (Some(p), _) => {
                lines.push(format!("`[gateway] plugin` stays \"{p}\": this one is not used until you activate it."));
            }
            (None, true) => {
                let other: Vec<&str> = self.managed_plugins().into_iter().filter(|p| *p != spec.plugin).collect();
                if let [only] = other.as_slice() {
                    *keep = Some((*only).to_string());
                    lines.push(format!(
                        "Writes `[gateway] plugin = \"{only}\"` first, so the gateway in use does not change; activate this one to use it."
                    ));
                } else if other.is_empty() {
                    lines.push(
                        "It becomes the gateway at once, being the only one installed; running sessions use it without a restart, and no config is written."
                            .into(),
                    );
                } else {
                    lines.push("No gateway is chosen: set `[gateway] plugin` or activate one.".into());
                }
            }
            (None, false) => {}
        }
        lines.push("No billing route changes for models using a key or sign-in in mu.".into());
        if self.gateway_url {
            lines.push("MU_GATEWAY_URL is set and wins over the plugin.".into());
        }
        lines
    }

    fn plan_pinned(
        &self,
        inp: &Inputs,
        dep: &Dependency,
        action: Action,
        mut facts: Facts,
        make: impl FnOnce(Facts, bool, Vec<String>) -> Plan,
    ) -> Result<Prepared, String> {
        let spec = PINNED.iter().find(|s| s.id == dep.id).ok_or("unknown dependency")?;
        let paths: Vec<PathBuf> = spec.files.iter().map(|f| self.bin(f)).collect();
        facts.destination = Some(paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", "));
        let op = match action {
            Action::Install | Action::Update => {
                let pin = self.pin(spec.id).ok_or_else(|| format!("upstream.toml has no pin for {}", spec.id))?;
                let plat = self
                    .platform
                    .filter(|p| spec.id != "omp" || *p != "darwin-x64")
                    .ok_or("there is no release for this platform")?;
                facts.source = Some(match spec.id {
                    "omp" => format!("https://github.com/can1357/oh-my-pi/releases/download/v{pin}/omp-{plat}"),
                    _ => format!("https://github.com/earendil-works/pi/releases/download/v{pin}/pi-{plat}.tar.gz"),
                });
                facts.verification = Some(
                    "SHA-256 of the download against the SHA256SUMS published with that release; nothing is kept on a mismatch"
                        .into(),
                );
                facts.size = Some(spec.size.into());
                facts.downloads = true;
                facts.pin = Some(pin.clone());
                let mut keep = None;
                facts.impacts = self.gateway_lines(inp, spec, action == Action::Install, &mut keep);
                if action == Action::Update {
                    facts.impacts.push(format!(
                        "{} goes from {} to {pin}. A running mu-gateway restarts on the new binary once its clients are idle.",
                        spec.id,
                        dep.version.as_deref().unwrap_or("an unreadable version")
                    ));
                }
                Operation::Fetch { id: spec.id.into(), version: pin, dest: self.bin(spec.files[0]), keep_gateway: keep }
            }
            Action::Remove => {
                facts.impacts.push(format!(
                    "Removes only what mu installed under {}; a copy elsewhere is untouched, and so is anything {} stored in its own directories.",
                    self.mu_home.join("bin").display(),
                    spec.id
                ));
                if self.selected_gateway(inp).as_deref() == Some(spec.plugin) {
                    facts.impacts.push(if inp.gateway_plugin.is_some() {
                        format!("`[gateway] plugin = \"{}\"` stays in config.toml; gateway models fail with a message until you choose another gateway or reinstall.", spec.plugin)
                    } else {
                        "It is the only gateway installed: gateway models are unavailable afterwards.".into()
                    });
                }
                Operation::Remove { paths }
            }
            Action::Activate => {
                facts.destination = Some(self.config_path.display().to_string());
                facts.impacts.push(format!(
                    "Writes `[gateway] plugin = \"{}\"` to {}. Running sessions on this host switch at once; models from the previous gateway are not offered afterwards.",
                    spec.plugin,
                    self.config_path.display()
                ));
                facts.impacts.push("No billing route changes for models using a key or sign-in in mu.".into());
                if self.gateway_url {
                    facts.impacts.push("MU_GATEWAY_URL is set and wins over the plugin.".into());
                }
                Operation::SetConfig { table: "gateway", key: "plugin", value: spec.plugin.into() }
            }
        };
        Ok(Prepared { plan: make(facts, true, Vec::new()), op: Some(op) })
    }

    fn plan_smollm(
        &self,
        _inp: &Inputs,
        _dep: &Dependency,
        action: Action,
        mut facts: Facts,
        make: impl FnOnce(Facts, bool, Vec<String>) -> Plan,
    ) -> Result<Prepared, String> {
        let dir = self.weights_dir();
        facts.destination = Some(dir.display().to_string());
        let op = match action {
            Action::Install | Action::Update => {
                facts.source = Some(SMOLLM_SOURCES.into());
                facts.verification = Some(
                    "SHA-256 of each file against the values pinned in mu-predict; a verified file is not fetched again, and a partial download resumes"
                        .into(),
                );
                facts.size = Some(SMOLLM_SIZE.into());
                facts.downloads = true;
                facts.impacts.push(
                    "Installing does not turn it on: activate it, or set `[predict] engine = \"smollm\"`.".into(),
                );
                facts.impacts.push("It runs on this host's CPU; there is no billing.".into());
                Operation::Setup { program: self.predict_bin.clone(), args: vec!["setup".into(), "smollm".into()] }
            }
            Action::Remove => {
                facts.impacts.push("Deletes the weights directory; prediction falls back to the n-gram engine.".into());
                Operation::Remove { paths: vec![dir] }
            }
            Action::Activate => {
                facts.destination = Some(self.config_path.display().to_string());
                facts.impacts.push(format!(
                    "Writes `[predict] engine = \"smollm\"` to {}; sessions started afterwards use it.",
                    self.config_path.display()
                ));
                Operation::SetConfig { table: "predict", key: "engine", value: "smollm".into() }
            }
        };
        Ok(Prepared { plan: make(facts, true, Vec::new()), op: Some(op) })
    }

    /// What is wrong between the config and what is installed, for `mu doctor`. Only what the config asks for is an
    /// error: a runtime nobody configured is not a problem when it is missing.
    pub fn diagnose(&self, inp: &Inputs) -> Vec<Finding> {
        let gateway = self.selected_gateway(inp);
        let deps = self.probe(inp, |id| {
            if let Some(spec) = PINNED.iter().find(|spec| spec.id == id) {
                return !self.gateway_url && gateway.as_deref() == Some(spec.plugin);
            }
            if id == "smollm" {
                return inp.smollm;
            }
            let rt = inp.runtime(id);
            id.starts_with("mcp:") || (rt.enabled && rt.used)
        });
        let mut out = Vec::new();
        let finding = |severity, id: &str, message: String, fix: Vec<String>| Finding {
            id: id.to_string(),
            severity,
            message,
            fix,
        };
        let dep = |id: &str| deps.iter().find(|d| d.id == id);
        let chosen = inp.gateway_plugin.as_deref().and_then(|p| PINNED.iter().find(|s| s.plugin == p));
        if self.gateway_url {
            let m = "MU_GATEWAY_URL is set: it wins over any gateway plugin.";
            out.push(finding(Severity::Info, "gateway", m.into(), vec![]));
        }
        if let Some(spec) = chosen
            && let Some(d) = dep(spec.id)
            && matches!(d.state, State::Missing | State::Broken)
        {
            let why = if d.state == State::Missing { "is not installed" } else { "does not run" };
            out.push(finding(
                Severity::Error,
                spec.id,
                format!("`[gateway] plugin = \"{}\"` is set but {} {why}.", spec.plugin, spec.id),
                vec![
                    format!("mu dependencies install {}", spec.id),
                    "or change `[gateway] plugin`, or set MU_GATEWAY_URL".into(),
                ],
            ));
        }
        let managed = self.managed_plugins();
        if !self.gateway_url && inp.gateway_plugin.is_none() && managed.len() > 1 {
            out.push(finding(
                Severity::Warning,
                "gateway",
                format!("no gateway is chosen and {} are installed, so none is used.", managed.join(" and ")),
                PINNED
                    .iter()
                    .filter(|s| managed.contains(&s.plugin))
                    .map(|s| format!("mu dependencies activate {}", s.id))
                    .collect(),
            ));
        }
        for d in &deps {
            let selected = chosen.is_some_and(|s| s.id == d.id);
            match (d.source, d.state) {
                (Source::Pinned, State::Broken) if !selected => {
                    let m = d.detail.clone().unwrap_or_else(|| format!("{} does not run.", d.id));
                    out.push(finding(Severity::Error, &d.id, m, vec![format!("mu dependencies update {}", d.id)]));
                }
                (Source::Pinned, State::Behind) => {
                    let m = format!(
                        "{} {} is not at mu's pin {}.",
                        d.id,
                        d.version.as_deref().unwrap_or("?"),
                        d.pinned.as_deref().unwrap_or("?")
                    );
                    out.push(finding(Severity::Warning, &d.id, m, vec![format!("mu dependencies update {}", d.id)]));
                }
                (Source::External, State::Missing | State::Incompatible | State::Broken) if d.enabled => {
                    let m =
                        format!("{} is configured but {}", d.label, d.detail.as_deref().unwrap_or("does not work."));
                    out.push(finding(Severity::Error, &d.id, m, d.guidance.clone()));
                }
                (Source::Mcp, State::Missing) => {
                    out.push(finding(
                        Severity::Warning,
                        &d.id,
                        d.detail.clone().unwrap_or_default(),
                        d.guidance.clone(),
                    ));
                }
                (Source::Data, s) if inp.smollm && s != State::Ok => {
                    let m = format!(
                        "`[predict] engine = \"smollm\"` is set but the weights are not ready ({}); prediction uses the n-gram engine.",
                        d.detail.as_deref().unwrap_or("unavailable")
                    );
                    out.push(finding(Severity::Warning, &d.id, m, vec![format!("mu dependencies install {}", d.id)]));
                }
                _ => {}
            }
        }
        for (id, key, env_hint, rt) in [
            ("claude", "[claude] config_dir", Some("CLAUDE_CONFIG_DIR"), &inp.claude),
            ("antigravity", "[antigravity] gemini_dir", None, &inp.antigravity),
        ] {
            if rt.enabled
                && rt.used
                && let Some(dir) = &rt.config_dir
                && !dir.is_dir()
            {
                let mut fix = vec![format!("Check `{key}` in config.toml.")];
                if let Some(env_name) = env_hint {
                    fix.push(format!("Or run `{env_name}={} claude auth login` to create it.", dir.display()));
                }
                out.push(finding(
                    Severity::Warning,
                    id,
                    format!("`{key}` points to {}, which does not exist.", dir.display()),
                    fix,
                ));
            }
        }
        out
    }

    /// Runs a planned operation, reporting its output; the caller reports the end. `Ok` is a line saying what changed.
    pub fn execute(
        &self,
        op: &Operation,
        cancel: &Cancel,
        emit: &mut dyn FnMut(mu_base::dependencies::Step),
    ) -> Result<String, String> {
        exec::run(self, op, cancel, emit)
    }
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

impl Engine {
    fn mcp(&self, name: &str, command: &str) -> Dependency {
        let found = which(command, &self.path);
        let missing = found.is_none();
        Dependency {
            id: format!("mcp:{name}"),
            label: format!("MCP server {name}"),
            purpose: format!("The command `{command}` that the MCP server `{name}` starts."),
            source: Source::Mcp,
            state: if missing { State::Missing } else { State::Ok },
            version: None,
            pinned: None,
            required: None,
            path: found.map(|p| p.display().to_string()),
            elsewhere: None,
            enabled: true,
            detail: missing.then(|| format!("`{command}` is not on PATH, so the server `{name}` cannot start")),
            auth: None,
            actions: Vec::new(),
            guidance: if missing {
                vec![format!("Install `{command}`, or change or remove the entry with /mcp.")]
            } else {
                Vec::new()
            },
        }
    }
}

#[cfg(test)]
mod tests;
