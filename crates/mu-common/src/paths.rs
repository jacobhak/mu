use std::path::{Path, PathBuf};
use std::sync::RwLock;

/// Process-local profile override set when the GUI switches profiles in place (avoids `std::env::set_var` UB).
/// `None` means read from the environment (`PROFILE_VARS`); `Some(p)` means `p` is the active profile.
static PROFILE_OVERRIDE: RwLock<Option<Option<String>>> = RwLock::new(None);

/// The roots mu derives its paths from. Production reads them from the environment (`Home::from_env`);
/// code that takes a `Home` is tested with `Home::at`, without touching process-wide variables.
#[derive(Clone, Debug)]
pub struct Home {
    home: PathBuf,
    mu_home: PathBuf,
    profile: Option<String>,
}

impl Home {
    /// `$HOME`, `$MU_HOME` (default `<home>/.mu`) and the active profile.
    pub fn from_env() -> Self {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
        let mu_home = match std::env::var_os("MU_HOME") {
            Some(d) if !d.is_empty() => PathBuf::from(d),
            _ => home.join(".mu"),
        };
        Self { home, mu_home, profile: profile() }
    }

    /// `home` as the user's home with mu's state under `<home>/.mu` and no profile.
    pub fn at(home: impl Into<PathBuf>) -> Self {
        let home = home.into();
        Self { mu_home: home.join(".mu"), home, profile: None }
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

/// Sets the active profile for this process without mutating environment variables.
pub fn set_profile(profile: Option<String>) {
    let profile = profile.filter(|s| !s.is_empty());
    *PROFILE_OVERRIDE.write().unwrap_or_else(|e| e.into_inner()) = Some(profile);
}

/// Clears any runtime profile override so `profile()` reads from the environment again.
pub fn clear_profile_override() {
    *PROFILE_OVERRIDE.write().unwrap_or_else(|e| e.into_inner()) = None;
}

/// The runtime profile override, if one has been set via `set_profile`.
pub fn profile_override() -> Option<Option<String>> {
    PROFILE_OVERRIDE.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// A command whose child sees this process's runtime profile override. The override is not an environment variable,
/// so a child that reads its profile from the environment (`mu`, `mu-remote`) would have none; without an override
/// the child inherits the environment as it is. The apps that switch profile at runtime (`mu-gui`, and `mu-front`
/// for it) start every child through this or `tokio_command`: their clippy.toml bans `Command::new`.
pub fn command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    let mut command = std::process::Command::new(program);
    apply_override(&mut command, profile_override());
    command
}

/// `command` for tokio.
pub fn tokio_command(program: impl AsRef<std::ffi::OsStr>) -> tokio::process::Command {
    tokio::process::Command::from(command(program))
}

fn apply_override(command: &mut std::process::Command, overridden: Option<Option<String>>) {
    let Some(profile) = overridden else { return };
    for k in PROFILE_VARS {
        command.env_remove(k);
    }
    if let Some(p) = profile {
        command.env("MU_PROFILE", p);
    }
}

/// The active profile name (runtime override if set, else `MU_PROFILE`, else `OMP_PROFILE`, else `PI_PROFILE`;
/// an empty one is unset), if any.
pub fn profile() -> Option<String> {
    if let Some(overridden) = profile_override() {
        return overridden;
    }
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
    fn a_child_sees_the_profile_the_app_switched_to_and_inherits_the_environment_without_one() {
        let envs = |over| {
            let mut c = std::process::Command::new("x");
            apply_override(&mut c, over);
            c.get_envs()
                .map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(|v| v.to_string_lossy().into_owned())))
                .collect::<Vec<_>>()
        };
        assert!(envs(None).is_empty());
        let set = envs(Some(Some("private".into())));
        assert!(set.contains(&("MU_PROFILE".into(), Some("private".into()))));
        assert!(set.contains(&("OMP_PROFILE".into(), None)), "the other profile variables are cleared: {set:?}");
        let none = envs(Some(None));
        assert!(none.contains(&("MU_PROFILE".into(), None)), "{none:?}");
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

    #[test]
    fn profile_override_controls_active_profile_and_can_be_cleared() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                clear_profile_override();
            }
        }
        let _reset = Reset;
        set_profile(Some("work".into()));
        assert_eq!(profile().as_deref(), Some("work"));
        assert_eq!(profile_override(), Some(Some("work".into())));
        let said = command("sh").args(["-c", "printf %s \"$MU_PROFILE\""]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&said.stdout), "work", "a child of `command` sees the override");
        let has = |c: &tokio::process::Command| {
            c.as_std().get_envs().any(|(k, v)| k == "MU_PROFILE" && v.is_some_and(|v| v == "work"))
        };
        assert!(has(&tokio_command("sh")), "a child of `tokio_command` sees it too");
        set_profile(None);
        assert_eq!(profile(), None);
        assert_eq!(profile_override(), Some(None));
        set_profile(Some(String::new()));
        assert_eq!(profile(), None);
        clear_profile_override();
        assert_eq!(profile_override(), None);
    }
}
