use std::path::{Path, PathBuf};

/// The longest path a unix socket address takes with margin: `sun_path` holds 104 bytes on macOS and 108 on Linux,
/// the terminating NUL included.
const SOCKET_PATH_MAX: usize = 100;

/// FNV-1a: a hash that is the same in every build, as two mu versions must name one socket alike.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3))
}

/// The roots mu derives its paths from. Production reads them from the environment (`Home::from_env`);
/// code that takes a `Home` is tested with `Home::at`, without touching process-wide variables.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Home {
    home: PathBuf,
    mu_home: PathBuf,
    profile: Option<String>,
    /// The profile was chosen with `with_profile`, not read from the environment: children then get it explicitly.
    explicit: bool,
}

impl Home {
    /// `$HOME`, `$MU_HOME` (default `<home>/.mu`) and the active profile.
    pub fn from_env() -> Self {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
        let mu_home = match std::env::var_os("MU_HOME") {
            Some(d) if !d.is_empty() => PathBuf::from(d),
            _ => home.join(".mu"),
        };
        Self { home, mu_home, profile: profile(), explicit: false }
    }

    /// `home` as the user's home with mu's state under `<home>/.mu` and no profile.
    pub fn at(home: impl Into<PathBuf>) -> Self {
        let home = home.into();
        Self { mu_home: home.join(".mu"), home, profile: None, explicit: false }
    }

    /// The same roots under `profile` (an empty name is no profile). The profile is then explicit: children of
    /// `command` run under it whatever the environment says.
    pub fn with_profile(mut self, profile: Option<String>) -> Self {
        self.profile = profile.filter(|s| !s.is_empty());
        self.explicit = true;
        self
    }

    /// Whether the profile was chosen with `with_profile` (see `command`).
    pub fn is_explicit(&self) -> bool {
        self.explicit
    }

    /// The profile's name when it is safe as a path component, else `None` (the default profile).
    pub fn profile(&self) -> Option<&str> {
        self.profile.as_deref().filter(|p| valid_profile_name(p))
    }

    /// A command whose child runs under this profile when it was chosen with `with_profile`, whatever the process
    /// environment says: the profile is set as `MU_PROFILE`, or the profile variables are removed for the default
    /// profile. Without that the child inherits the environment as it is.
    pub fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
        let mut command = std::process::Command::new(program);
        if self.explicit {
            for k in PROFILE_VARS {
                command.env_remove(k);
            }
            if let Some(p) = &self.profile {
                command.env("MU_PROFILE", p);
            }
        }
        command
    }

    /// `command` for tokio.
    pub fn tokio_command(&self, program: impl AsRef<std::ffi::OsStr>) -> tokio::process::Command {
        tokio::process::Command::from(self.command(program))
    }

    /// omp's agent directory under this profile (see `omp_agent_dir`).
    pub fn omp_agent_dir(&self) -> PathBuf {
        if self.profile.is_some() {
            return match self.profile() {
                Some(p) => self.home.join(".omp/profiles").join(p).join("agent"),
                None => self.home.join(".omp/agent"),
            };
        }
        match std::env::var_os("PI_CODING_AGENT_DIR") {
            Some(d) if !d.is_empty() => PathBuf::from(d),
            _ => self.home.join(".omp/agent"),
        }
    }

    /// Keeps the home directory but keeps mu's state in `mu_home` (what `MU_HOME` does).
    pub fn with_mu_home(mut self, mu_home: impl Into<PathBuf>) -> Self {
        self.mu_home = mu_home.into();
        self
    }

    /// The user's home directory; empty when `HOME` is unset.
    pub fn dir(&self) -> &Path {
        &self.home
    }

    pub fn mu_home(&self) -> &Path {
        &self.mu_home
    }

    /// See `profile_home`.
    pub fn profile_home(&self) -> PathBuf {
        profile_subdir(self.mu_home.clone(), self.profile.as_deref())
    }

    /// The file listing the desktop app's open windows: one for the install, whatever the profile.
    pub fn windows_file(&self) -> PathBuf {
        self.mu_home.join("gui").join("windows.json")
    }

    /// The unix socket a running desktop app listens on for a second launch: one for the install, whatever the
    /// profile, `<mu home>/gui/app.sock`. When that path is too long for a socket address (`SOCKET_PATH_MAX`) it is
    /// `mu-gui-<hash of the mu home>.sock` in the runtime directory (`$XDG_RUNTIME_DIR`), else in
    /// `<temp dir>/mu-gui-<uid>/`, a folder of the user's own (the caller makes it 0700 and refuses one that is
    /// somebody else's), so one install always has one socket.
    pub fn gui_socket(&self) -> PathBuf {
        let path = self.mu_home.join("gui").join("app.sock");
        if path.to_string_lossy().len() <= SOCKET_PATH_MAX {
            return path;
        }
        let dir = match std::env::var_os("XDG_RUNTIME_DIR") {
            Some(d) if !d.is_empty() => PathBuf::from(d),
            // SAFETY: `geteuid` reads the process's credentials and cannot fail.
            _ => std::env::temp_dir().join(format!("mu-gui-{}", unsafe { libc::geteuid() })),
        };
        dir.join(format!("mu-gui-{:016x}.sock", fnv1a(self.mu_home.to_string_lossy().as_bytes())))
    }

    /// The files `config.toml` is read from: the shared one, then this profile's own over it.
    pub fn config_files(&self) -> Vec<PathBuf> {
        crate::config::files(&self.mu_home, self.profile.as_deref())
    }

    /// The `config.toml` that mu's own changes (a saved theme, a granted permission) are written to: the
    /// profile's under a profile, else the shared one.
    pub fn config_path(&self) -> PathBuf {
        self.profile_home().join("config.toml")
    }

    /// Where custom themes are looked up, a profile's own first.
    pub fn theme_dirs(&self) -> Vec<PathBuf> {
        let own = self.profile_home().join("themes");
        let shared = self.mu_home.join("themes");
        if own == shared { vec![shared] } else { vec![own, shared] }
    }

    pub fn encode_cwd(&self, cwd: &Path) -> String {
        if let Ok(rel) = cwd.strip_prefix(std::env::temp_dir()) {
            return format!("-tmp-{}", dashed(rel));
        }
        if let Ok(rel) = cwd.strip_prefix(&self.home) {
            return format!("-{}", dashed(rel));
        }
        let s = cwd.to_string_lossy();
        format!("--{}--", s.trim_start_matches('/').replace('/', "-"))
    }

    pub fn session_dir(&self, cwd: &Path) -> PathBuf {
        self.profile_home().join("sessions").join(self.encode_cwd(cwd))
    }

    /// `~` and `~/…` under the home directory; `None` for any other path or when no home is set.
    pub fn expand_tilde(&self, p: &str) -> Option<PathBuf> {
        if self.home.as_os_str().is_empty() { None } else { expand_tilde(p, &self.home) }
    }

    /// The named profiles under `$MU_HOME/profiles/`, sorted alphabetically.
    pub fn list_profiles(&self) -> Vec<String> {
        let dir = self.mu_home.join("profiles");
        let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
        let mut names: Vec<String> = rd
            .filter_map(|e| e.ok())
            .filter(|e| e.path().is_dir())
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| valid_profile_name(n))
            .collect();
        names.sort();
        names
    }
}

pub fn home() -> PathBuf {
    Home::from_env().home
}

/// `~` and `~/…` under `home`; `None` for any other path.
pub fn expand_tilde(p: &str, home: &Path) -> Option<PathBuf> {
    if p == "~" {
        return Some(home.to_path_buf());
    }
    p.strip_prefix("~/").map(|rest| home.join(rest))
}

/// The environment variables that name the profile, in order: mu's own, then omp's and pi's.
pub const PROFILE_VARS: [&str; 3] = ["MU_PROFILE", "OMP_PROFILE", "PI_PROFILE"];

/// The active profile name (`MU_PROFILE`, else `OMP_PROFILE`, else `PI_PROFILE`; an empty one is unset), if any.
pub fn profile() -> Option<String> {
    PROFILE_VARS.iter().find_map(|k| std::env::var(k).ok().filter(|s| !s.is_empty()))
}

/// The named profiles under `$MU_HOME/profiles/`, sorted alphabetically.
pub fn list_profiles() -> Vec<String> {
    Home::from_env().list_profiles()
}

/// `name` is safe to use as one path component: no separators, not `.` or `..`.
pub fn valid_profile_name(name: &str) -> bool {
    !name.is_empty() && !name.contains(['/', '\\']) && name != "." && name != ".."
}

/// The active profile name, only if it is safe as a path component (anything else reads as no profile).
pub fn safe_profile() -> Option<String> {
    profile().filter(|p| valid_profile_name(p))
}

/// `base` itself, or `base/profiles/<name>` under a profile: the one rule for per-profile state dirs.
pub fn profile_subdir(base: PathBuf, profile: Option<&str>) -> PathBuf {
    match profile.filter(|p| valid_profile_name(p)) {
        Some(p) => base.join("profiles").join(p),
        None => base,
    }
}

pub fn omp_config_root() -> PathBuf {
    match safe_profile() {
        Some(p) => home().join(".omp/profiles").join(p),
        None => home().join(".omp"),
    }
}

pub fn omp_agent_dir() -> PathBuf {
    if profile().is_some() {
        return omp_config_root().join("agent");
    }
    match std::env::var_os("PI_CODING_AGENT_DIR") {
        Some(d) if !d.is_empty() => PathBuf::from(d),
        _ => home().join(".omp/agent"),
    }
}

/// pi's agent dir: `PI_CODING_AGENT_DIR`, else `~/.pi/agent`. pi has no profiles, so unlike omp's it ignores them.
/// It can equal `omp_agent_dir()` (omp reads the same variable); callers that read both skip the second.
pub fn pi_agent_dir() -> PathBuf {
    pi_agent_dir_in(&home())
}

/// `pi_agent_dir` for a given home directory (the override variable still wins).
pub fn pi_agent_dir_in(home: &Path) -> PathBuf {
    match std::env::var_os("PI_CODING_AGENT_DIR") {
        Some(d) if !d.is_empty() => PathBuf::from(d),
        _ => home.join(".pi/agent"),
    }
}

/// Errors when neither `MU_HOME` nor `HOME` names a directory, so state is never written relative to the cwd.
pub fn check_home() -> Result<(), String> {
    let set = |k| std::env::var_os(k).is_some_and(|v| !v.is_empty());
    if set("MU_HOME") || set("HOME") {
        Ok(())
    } else {
        Err("neither HOME nor MU_HOME is set; mu needs one to know where to keep its state".to_string())
    }
}

pub fn mu_home() -> PathBuf {
    Home::from_env().mu_home
}

/// See `Home::config_path`.
pub fn config_path() -> PathBuf {
    Home::from_env().config_path()
}

/// `$MU_HOME/config.toml` with the profile's own merged over it, and what went wrong reading either.
pub fn load_config() -> (toml::Table, Vec<String>) {
    crate::config::load(&Home::from_env().config_files())
}

/// See `Home::theme_dirs`.
pub fn theme_dirs() -> Vec<PathBuf> {
    Home::from_env().theme_dirs()
}

/// Per-profile state: `$MU_HOME`, or `$MU_HOME/profiles/<name>` under an omp profile. Everything that belongs
/// to one profile's work lives here (sessions and their run records, inbox, artifacts, plans, prompt history,
/// credentials, model and price caches), so profiles never see or overwrite each other's. Install-wide files
/// (bin, plugins, logs, model weights) stay in `mu_home()`; `config.toml` and `themes/` are read from both,
/// the profile's over the shared (see `config`).
pub fn profile_home() -> PathBuf {
    Home::from_env().profile_home()
}

/// The dirs and files `profile_home()` holds that existed in `$MU_HOME` itself before state was per profile.
pub const PROFILE_STATE: &[&str] = &[
    "sessions",
    "run",
    "inbox",
    "artifacts",
    "local",
    "blobs",
    "plans",
    "deliveries",
    "mcp",
    "permissions",
    "predict",
    "history.jsonl",
    "models.toml",
];

/// The running executable, for re-spawning ourselves (subagents, daemons). After the binary is replaced on
/// disk (`cargo install` under a running session) `current_exe()` names a path that no longer exists
/// (`… (deleted)`); `/proc/self/exe` still executes the running image, so children match the parent's version.
pub fn self_exe() -> std::io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    if exe.exists() {
        return Ok(exe);
    }
    let proc_exe = PathBuf::from("/proc/self/exe");
    if proc_exe.exists() { Ok(proc_exe) } else { Ok(exe) }
}

pub fn session_dir(cwd: &Path) -> PathBuf {
    Home::from_env().session_dir(cwd)
}

fn dashed(rel: &Path) -> String {
    rel.to_string_lossy().replace('/', "-")
}

pub fn encode_cwd(cwd: &Path) -> String {
    Home::from_env().encode_cwd(cwd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gui_socket_is_in_the_mu_home_unless_that_path_is_too_long_for_an_address() {
        let short = Home::at("/h").with_mu_home("/h/.mu");
        assert_eq!(short.gui_socket(), PathBuf::from("/h/.mu/gui/app.sock"));
        let long = Home::at("/h").with_mu_home(format!("/h/{}", "d".repeat(120)));
        let socket = long.gui_socket();
        assert!(socket.to_string_lossy().len() <= SOCKET_PATH_MAX, "{socket:?}");
        assert_eq!(socket, long.clone().with_profile(Some("work".into())).gui_socket(), "one socket per install");
        assert_ne!(socket, Home::at("/h").with_mu_home(format!("/h/{}", "e".repeat(120))).gui_socket());
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
    }

    #[test]
    fn a_home_runs_its_children_under_its_own_profile_whatever_the_environment_says() {
        let envs = |home: &Home| {
            home.command("x")
                .get_envs()
                .map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(|v| v.to_string_lossy().into_owned())))
                .collect::<Vec<_>>()
        };
        let work = Home::at("/h").with_profile(Some("work".into()));
        let set = |k: &str, v: Option<&str>| (k.to_string(), v.map(String::from));
        assert_eq!(
            envs(&work),
            [set("MU_PROFILE", Some("work")), set("OMP_PROFILE", None), set("PI_PROFILE", None)],
            "the profile is set, and the ones omp and pi name are removed"
        );
        let default = Home::at("/h").with_profile(None);
        assert_eq!(
            envs(&default),
            [set("MU_PROFILE", None), set("OMP_PROFILE", None), set("PI_PROFILE", None)],
            "the default profile removes every profile variable"
        );
        assert_eq!(work.profile(), Some("work"));
        assert_eq!(default.with_profile(Some(String::new())).profile(), None);
    }

    #[test]
    fn a_home_without_an_explicit_profile_leaves_its_children_the_environment_as_it_is() {
        let envs = |c: &std::process::Command| c.get_envs().count();
        assert_eq!(envs(&Home::at("/h").command("x")), 0);
        assert_eq!(envs(&Home::from_env().command("x")), 0);
        assert_eq!(Home::at("/h").tokio_command("x").as_std().get_envs().count(), 0);
        assert_eq!(envs(&Home::at("/h").with_profile(None).command("x")), PROFILE_VARS.len(), "explicit default");
    }

    #[test]
    fn tilde_expands_only_at_the_start_as_a_whole_component() {
        let h = Path::new("/h");
        assert_eq!(expand_tilde("~", h), Some(PathBuf::from("/h")));
        assert_eq!(expand_tilde("~/a/b", h), Some(PathBuf::from("/h/a/b")));
        assert_eq!(expand_tilde("~x", h), None);
        assert_eq!(expand_tilde("a/~", h), None);
    }

    #[test]
    fn encode() {
        let home = Home::at("/home/u");
        assert_eq!(home.encode_cwd(Path::new("/home/u/code/private/mu")), "-code-private-mu");
        assert_eq!(home.encode_cwd(Path::new("/home/u")), "-");
        assert_eq!(home.encode_cwd(Path::new("/opt/x")), "--opt-x--");
    }

    #[test]
    fn a_profile_adds_its_own_config_and_themes_and_receives_writes() {
        let plain = Home::at("/home/u");
        assert_eq!(plain.config_files(), [PathBuf::from("/home/u/.mu/config.toml")]);
        assert_eq!(plain.config_path(), PathBuf::from("/home/u/.mu/config.toml"));
        assert_eq!(plain.theme_dirs(), [PathBuf::from("/home/u/.mu/themes")]);

        let mut work = Home::at("/home/u");
        work.profile = Some("work".into());
        assert_eq!(
            work.config_files(),
            [PathBuf::from("/home/u/.mu/config.toml"), PathBuf::from("/home/u/.mu/profiles/work/config.toml")]
        );
        assert_eq!(work.config_path(), PathBuf::from("/home/u/.mu/profiles/work/config.toml"));
        assert_eq!(
            work.theme_dirs(),
            [PathBuf::from("/home/u/.mu/profiles/work/themes"), PathBuf::from("/home/u/.mu/themes")]
        );

        work.profile = Some("../x".into());
        assert_eq!(work.config_path(), PathBuf::from("/home/u/.mu/config.toml"), "an unsafe name is no profile");
    }

    #[test]
    fn an_explicit_home_roots_state_without_the_environment() {
        let home = Home::at("/home/u");
        assert_eq!(home.mu_home(), Path::new("/home/u/.mu"));
        assert_eq!(home.session_dir(Path::new("/opt/x")), PathBuf::from("/home/u/.mu/sessions/--opt-x--"));
        let moved = Home::at("/home/u").with_mu_home("/state");
        assert_eq!(moved.profile_home(), PathBuf::from("/state"));
        assert_eq!(Home::at("").expand_tilde("~/x"), None, "an empty home leaves the path alone");
        assert_eq!(home.expand_tilde("~/x"), Some(PathBuf::from("/home/u/x")));
    }

    #[test]
    fn list_profiles_returns_sorted_profile_directories_only() {
        let base = std::env::temp_dir().join(format!("mu-paths-profiles-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let profiles_dir = base.join("profiles");
        std::fs::create_dir_all(profiles_dir.join("work")).unwrap();
        std::fs::create_dir_all(profiles_dir.join("alpha")).unwrap();
        std::fs::write(profiles_dir.join("not-a-dir"), b"hi").unwrap();
        let home = Home::at(&base).with_mu_home(&base);
        assert_eq!(home.list_profiles(), ["alpha", "work"]);
        let _ = std::fs::remove_dir_all(&base);
    }
}
