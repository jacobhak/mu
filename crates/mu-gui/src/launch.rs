//! Starting, listing and stopping the agents the app attaches to, by running the `mu` binary the way a
//! shell user would: `mu agent --detach`, `mu agent list --json`, `mu agent stop`. These block until
//! the command ends (an agent takes a moment to start): run them off the UI thread.

use mu_base::live::ClientInfo;
use mu_base::prlink::{GithubRepo, PrLink};
use mu_common::paths::Home;
use mu_front::attach::Link;
use serde::{Deserialize, Serialize};
use std::cell::OnceCell;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The `mu` binary: `MU_BIN` (the end-to-end tests run the one the checks built), the one next to this executable,
/// else `mu` on `PATH`.
///
/// The UI thread looks it up once, before the window exists (`init`): it asks the file system, and the UI thread
/// never does. Another thread looks it up each time.
pub fn mu_binary() -> PathBuf {
    MU_BINARY.with(|c| c.get_or_init(find_mu_binary).clone())
}

/// The `mu` binary together with the profile its children run under: a window's commands are made from this, so
/// two windows on different profiles never share a setting that lives in the process.
#[derive(Clone, Debug)]
pub struct Mu {
    bin: PathBuf,
    home: Home,
}

impl Mu {
    /// The `mu` binary (`mu_binary`) under the profile `home` names.
    pub fn new(home: &Home) -> Self {
        Self::with_bin(mu_binary(), home)
    }

    pub fn with_bin(bin: impl Into<PathBuf>, home: &Home) -> Self {
        Self { bin: bin.into(), home: home.clone() }
    }

    pub fn home(&self) -> &Home {
        &self.home
    }

    /// A command that runs the binary under the profile.
    fn command(&self) -> Command {
        command(&self.home, &self.bin)
    }
}

thread_local! {
    static MU_BINARY: OnceCell<PathBuf> = const { OnceCell::new() };
    static START_DIR: OnceCell<PathBuf> = const { OnceCell::new() };
}

fn find_mu_binary() -> PathBuf {
    crate::guard::blocking("looking for the mu binary");
    if let Some(path) = std::env::var_os("MU_BIN").filter(|p| !p.is_empty()) {
        return PathBuf::from(path);
    }
    // gate: allow(swallowed-error) with no path to this executable the search falls back to `mu` on PATH
    let beside = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("mu")));
    beside.filter(|p| crate::guard::is_file(p)).unwrap_or_else(|| PathBuf::from("mu"))
}

/// Where a new agent works: the app's directory, or `$HOME` when that is the root a Dock launch has. Looked up once
/// (`init`).
pub fn start_dir() -> PathBuf {
    START_DIR.with(|c| {
        c.get_or_init(|| {
            crate::guard::blocking("looking for the start directory");
            match std::env::current_dir() {
                Ok(d) if d != Path::new("/") => d,
                _ => mu_common::paths::home(),
            }
        })
        .clone()
    })
}

/// Looks up what the app asks the file system for once: the `mu` binary and the start directory. Called before the
/// window exists.
pub fn init() {
    mu_binary();
    start_dir();
}

/// A command whose child starts with no blocked signals. GPUI's executor threads on macOS block SIGTERM, and
/// a child that inherits that mask cannot be stopped. It also runs under the profile `home` names, whatever the
/// process's environment says (`Home::command`). Every `Command` the app runs is made here, or by
/// `Home::tokio_command`.
pub fn command(home: &Home, program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut command = home.command(program);
    unmask(&mut command);
    command
}

/// Makes `command`'s child start with no blocked signals (see `command`).
pub fn unmask(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    // SAFETY: `clear_signal_mask` makes async-signal-safe calls only.
    unsafe { command.pre_exec(mu_base::process::clear_signal_mask) };
}

fn run(mu: &Mu, args: &[&str], cwd: Option<&Path>) -> Result<String, String> {
    crate::guard::blocking("running mu");
    let mut command = mu.command();
    command.args(args).stdin(Stdio::null());
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let out = command.output().map_err(|e| format!("cannot run {}: {e}", mu.bin.display()))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let err = err.trim();
        return Err(if err.is_empty() {
            format!("`mu {}` failed: {}", args.join(" "), out.status)
        } else {
            err.into()
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The settings a new agent starts with: what a draft tile's chips show. A setting left out is the agent's own
/// default.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentStart {
    pub model: Option<String>,
    pub thinking: Option<String>,
    pub permissions: Option<String>,
}

impl AgentStart {
    /// The arguments of `mu agent --detach` that carry the settings.
    fn args(&self) -> Vec<String> {
        [("--model", &self.model), ("--thinking", &self.thinking), ("--permissions", &self.permissions)]
            .into_iter()
            .filter_map(|(flag, v)| v.as_ref().map(|v| [flag.to_string(), v.clone()]))
            .flatten()
            .collect()
    }
}

/// Starts a new detached agent in `cwd` with `start`'s settings and returns its session id.
pub fn start_agent(mu: &Mu, cwd: &Path, start: &AgentStart) -> Result<String, String> {
    detach_agent(mu, cwd, start.args())
}

/// Starts a detached agent in `cwd` that resumes the session file `session`, and returns its session id.
pub fn resume_agent(mu: &Mu, cwd: &Path, session: &Path) -> Result<String, String> {
    detach_agent(mu, cwd, vec!["--resume".into(), session.display().to_string()])
}

/// A second agent cannot open a held session, so attach to its holder instead.
pub fn session_holder(mu: &Mu, session: &Path) -> Option<String> {
    crate::guard::blocking("checking the session owner");
    mu_session::session::owner::agent_holding(mu.home(), session)
}

fn detach_agent(mu: &Mu, cwd: &Path, extra: Vec<String>) -> Result<String, String> {
    let owner = format!("gui:{}", std::process::id());
    let mut args: Vec<String> = ["agent", "--detach", "--owner", &owner].map(String::from).to_vec();
    args.extend(extra);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = run(mu, &args, Some(cwd))?;
    #[derive(Deserialize)]
    struct Printed {
        id: String,
    }
    // gate: allow(swallowed-error) no output reads as an empty line, which the parse below reports as an error
    let line = out.lines().find(|l| !l.trim().is_empty()).unwrap_or_default();
    serde_json::from_str::<Printed>(line)
        .map(|p| p.id)
        .map_err(|e| format!("`mu agent --detach` did not print an id ({e}): {line}"))
}

/// A row of `mu agent list --json`. Every field `mu agent list` always prints is required: a `mu` that prints
/// fewer (an older one) is an error naming the mismatch, not rows that quietly read as idle. The golden row
/// `tests/golden/agent-list-row.json` is what the `mu` side prints, and a test below reads it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AgentRow {
    pub id: String,
    pub cwd: String,
    /// Unix seconds.
    pub started: i64,
    #[serde(default)]
    pub modified: Option<i64>,
    #[serde(default)]
    pub first_prompt: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    /// Who started the agent (`gui:<pid>` for this app), when it said.
    #[serde(default)]
    pub owner: Option<String>,
    /// The connection that controls the agent, if one is attached.
    #[serde(default)]
    pub client: Option<ClientInfo>,
    /// Every connection the agent serves, the controller included.
    pub clients: Vec<ClientInfo>,
    /// A turn runs.
    pub running: bool,
    /// A request waits for an answer.
    pub waiting: bool,
    pub locked: bool,
    /// The GitHub repository the agent's `origin` names, when it has been read.
    #[serde(default)]
    pub repo: Option<GithubRepo>,
    /// The PRs the agent's session is linked to.
    #[serde(default)]
    pub prs: Vec<PrLink>,
}

pub fn list_agents(mu: &Mu) -> Result<Vec<AgentRow>, String> {
    let out = run(mu, &["agent", "list", "--json"], None)?;
    out.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            serde_json::from_str(l).map_err(|e| {
                format!(
                    "`mu agent list` printed a row this app cannot read ({e}); the mu at {} is not this app's version",
                    mu.bin.display()
                )
            })
        })
        .collect()
}

/// Stops the agent `id` (`mu agent stop`): it exits.
pub fn stop_agent(mu: &Mu, id: &str) -> Result<(), String> {
    run(mu, &["agent", "stop", id], None).map(drop)
}

/// Starts `mu agent stop` for the agent `id` and returns without waiting: the command signals the agent at once, then
/// waits up to 15 s for it to go, and exits 0 once it has. The caller decides how long to wait; a command left
/// running carries on after the app is gone.
pub fn stop_agent_spawned(mu: &Mu, id: &str) -> Result<std::process::Child, String> {
    crate::guard::blocking("starting mu agent stop");
    let mut cmd = mu.command();
    cmd.args(["agent", "stop", id])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot run {}: {e}", mu.bin.display()))
}

/// Cancels the turn the agent `id` runs (`mu agent cancel`); the agent stays.
pub fn cancel_agent(mu: &Mu, id: &str) -> Result<(), String> {
    run(mu, &["agent", "cancel", id], None).map(drop)
}

/// The agents some app instance started that died before it recorded them: owned `gui:<pid>` by a pid that no
/// longer runs (and is not this app). The next start adopts them into `started.json`, so quitting stops them.
pub fn orphans(rows: &[AgentRow], me: u32) -> Vec<String> {
    rows.iter()
        .filter(|r| {
            // gate: allow(swallowed-error) an owner that names no pid is not a dead app's
            let pid = r.owner.as_deref().and_then(|o| o.strip_prefix("gui:")).and_then(|p| p.parse::<u32>().ok());
            pid.is_some_and(|pid| pid != me && !pid_alive(pid))
        })
        .map(|r| r.id.clone())
        .collect()
}

fn pid_alive(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else { return false };
    // SAFETY: signal 0 only checks that the pid exists; EPERM means it does, under another user.
    unsafe { libc::kill(pid, 0) == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) }
}

/// Adopts the orphans among the listed agents into `started` and returns their ids. Blocks: run it off the UI thread.
pub fn adopt_orphans(rows: &[AgentRow], started: &Path) -> Result<Vec<String>, String> {
    let ids = orphans(rows, std::process::id());
    for agent in &ids {
        Started::add(started, agent).map_err(|e| format!("cannot record {agent} in {}: {e}", started.display()))?;
    }
    Ok(ids)
}

/// The link to this machine's host process: `mu host --stdio`, a raw pipe to it.
pub fn host_link(mu: &Mu) -> Link {
    // In the directory a draft starts agents in: a program started from the Dock has `/`, which the host would
    // scan for nested AGENTS.md files until that times out.
    let dir = shell_quote(&start_dir().to_string_lossy());
    Link::new(&mu.home, format!("cd {dir} && {} host --stdio", shell_quote(&mu.bin.to_string_lossy())), None)
}

/// The link to the host process of the remote `name`: `mu remote host NAME`, which pipes it over ssh.
pub fn remote_host_link(mu: &Mu, name: &str) -> Link {
    let line = format!("{} remote host {}", shell_quote(&mu.bin.to_string_lossy()), shell_quote(name));
    Link::new(&mu.home, line, None)
}

/// The link that attaches to the agent `id`: a shell command that is a raw pipe to it.
pub fn link_to(mu: &Mu, id: &str) -> Link {
    Link::to_agent(&mu.home, &mu.bin, id)
}

fn shell_quote(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "/._-+=:@%".contains(c)) {
        return s.to_string();
    }
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// The agents this app started, so quitting stops them and no other: `<profile home>/gui/started.json`. Every
/// write holds `started.json.lock` and re-reads the file first, since another window may have written to it.
#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Started {
    #[serde(default)]
    ids: Vec<String>,
}

impl Started {
    pub fn path(home: &Home) -> PathBuf {
        home.profile_home().join("gui").join("started.json")
    }

    /// The file's ids; none when it is missing. A file that does not parse is read for whatever ids it holds.
    pub fn load(path: &Path) -> Self {
        crate::guard::blocking("reading started.json");
        // gate: allow(swallowed-error) read-only: the writes in `update` read the file themselves and fail on an unreadable one
        let text = std::fs::read_to_string(path).unwrap_or_default();
        Self::parse(&text).0
    }

    /// The ids in `text`, and whether it was the file's own format. Text that is not (a torn or hand-edited file)
    /// still gives every id-looking string in it: forgetting an agent leaks it.
    fn parse(text: &str) -> (Self, bool) {
        if text.trim().is_empty() {
            return (Self::default(), true);
        }
        // gate: allow(swallowed-error) text that is not the file's format is recovered below, and the flag tells the caller
        if let Ok(started) = serde_json::from_str::<Self>(text) {
            return (started, true);
        }
        let mut ids: Vec<String> = Vec::new();
        for token in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')) {
            let id_like = token.len() >= 8 && token.chars().any(|c| c.is_ascii_digit());
            if id_like && !ids.iter().any(|i| i == token) {
                ids.push(token.to_string());
            }
        }
        (Self { ids }, false)
    }

    pub fn ids(&self) -> &[String] {
        &self.ids
    }

    pub fn contains(&self, id: &str) -> bool {
        self.ids.iter().any(|i| i == id)
    }

    /// Runs `change` on the file's ids under its lock and writes the result. A file that does not parse is copied
    /// aside (`started.json.corrupt`) and rewritten from what could be read, never overwritten blind.
    fn update(path: &Path, change: impl FnOnce(&mut Vec<String>)) -> std::io::Result<()> {
        crate::guard::blocking("writing started.json");
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let lock = path.with_file_name("started.json.lock");
        let _lock = mu_common::fs::FileLock::exclusive(&lock)?;
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e),
        };
        let (mut now, ok) = Self::parse(&text);
        if !ok {
            std::fs::write(path.with_file_name("started.json.corrupt"), &text)?;
        }
        change(&mut now.ids);
        let text = serde_json::to_string(&now).map_err(std::io::Error::other)?;
        mu_common::fs::write_atomic(path, text.as_bytes())
    }

    /// Records `id` in the file at `path`.
    pub fn add(path: &Path, id: &str) -> std::io::Result<()> {
        Self::update(path, |ids| {
            if !ids.iter().any(|i| i == id) {
                ids.push(id.to_string());
            }
        })
    }

    /// Follows an owned agent across a session change without taking ownership of another agent.
    pub fn moved(path: &Path, old: &str, new: &str) -> std::io::Result<()> {
        Self::update(path, |ids| {
            let ours = ids.iter().any(|id| id == old);
            ids.retain(|id| id != old);
            if ours && !ids.iter().any(|id| id == new) {
                ids.push(new.to_string());
            }
        })
    }

    /// Forgets `id`, which must be gone by now: an id that is still listed leaks its agent.
    pub fn remove(path: &Path, id: &str) -> std::io::Result<()> {
        Self::update(path, |ids| ids.retain(|i| i != id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `mu` that is a shell script: `body` runs with the arguments of the call.
    fn fake_mu(dir: &Path, body: &str) -> Mu {
        let path = dir.join("mu");
        mu_testutil::write_executable(&path, format!("#!/bin/sh\n{body}\n"));
        Mu::with_bin(path, &Home::from_env())
    }

    #[test]
    fn a_started_agent_is_its_printed_id_and_runs_where_asked() {
        let dir = mu_testutil::tmp();
        let work = dir.path().join("work");
        std::fs::create_dir(&work).unwrap();
        let mu =
            fake_mu(dir.path(), "[ \"$1 $2\" = 'agent --detach' ] && pwd > cwd-seen && echo '{\"id\":\"abc123\"}'");
        assert_eq!(start_agent(&mu, &work, &AgentStart::default()), Ok("abc123".to_string()));
        let seen = std::fs::read_to_string(work.join("cwd-seen")).unwrap();
        assert_eq!(Path::new(seen.trim()).canonicalize().unwrap(), work.canonicalize().unwrap());
    }

    #[test]
    fn a_failed_start_says_why_and_a_stream_without_an_id_is_an_error() {
        let dir = mu_testutil::tmp();
        let mu = fake_mu(dir.path(), "echo 'cannot create the session file' >&2; exit 1");
        let none = AgentStart::default();
        assert_eq!(start_agent(&mu, dir.path(), &none), Err("cannot create the session file".to_string()));
        let mu = fake_mu(dir.path(), "echo not-json");
        assert!(start_agent(&mu, dir.path(), &none).unwrap_err().contains("did not print an id"));
        let missing = Mu::with_bin(dir.path().join("missing"), &Home::from_env());
        assert!(start_agent(&missing, dir.path(), &none).unwrap_err().contains("cannot run"));
    }

    #[test]
    fn the_start_settings_are_flags_of_the_agent() {
        let dir = mu_testutil::tmp();
        let mu =
            fake_mu(dir.path(), &format!("echo \"$@\" > '{}/args'; echo '{{\"id\":\"x\"}}'", dir.path().display()));
        let start = AgentStart { model: Some("m".into()), thinking: None, permissions: Some("ask".into()) };
        start_agent(&mu, dir.path(), &start).unwrap();
        let args = std::fs::read_to_string(dir.path().join("args")).unwrap();
        assert!(args.trim().starts_with("agent --detach --owner gui:"), "{args}");
        assert!(args.trim().ends_with("--model m --permissions ask"), "{args}");
    }

    #[test]
    fn a_resumed_agent_is_started_on_the_session_file_where_the_session_worked() {
        let dir = mu_testutil::tmp();
        let mu = fake_mu(
            dir.path(),
            &format!(
                "echo \"$@\" > '{}/args'; pwd > '{}/cwd'; echo '{{\"id\":\"r1\"}}'",
                dir.path().display(),
                dir.path().display()
            ),
        );
        let work = dir.path().join("work");
        std::fs::create_dir(&work).unwrap();
        assert_eq!(resume_agent(&mu, &work, Path::new("/s/one.jsonl")), Ok("r1".to_string()));
        let args = std::fs::read_to_string(dir.path().join("args")).unwrap();
        assert!(args.trim().ends_with("--resume /s/one.jsonl"), "{args}");
        let seen = std::fs::read_to_string(dir.path().join("cwd")).unwrap();
        assert_eq!(Path::new(seen.trim()).canonicalize().unwrap(), work.canonicalize().unwrap());
    }

    #[test]
    fn checking_one_session_uses_its_own_profiles_record_without_running_mu() {
        let dir = mu_testutil::tmp();
        let home = Home::at(dir.path()).with_profile(Some("work".into()));
        let run = home.profile_home().join("run");
        std::fs::create_dir_all(&run).unwrap();
        let file = dir.path().join("date_abc-1.jsonl");
        std::fs::write(&file, "").unwrap();
        let path = run.join("abc-1.json");
        let record = serde_json::json!({"pid":1,"print_run":false,"started":"now","kind":"agent","session":file});
        std::fs::write(&path, record.to_string()).unwrap();
        let lock = std::fs::File::open(path).unwrap();
        lock.lock().unwrap();
        let mu = Mu::with_bin(dir.path().join("absent"), &home);
        assert_eq!(session_holder(&mu, &file).as_deref(), Some("abc-1"));
        let other = Mu::with_bin(&mu.bin, &home.with_profile(None));
        assert_eq!(session_holder(&other, &file), None);
        drop(lock);
        assert_eq!(session_holder(&mu, &file), None);
    }

    #[test]
    fn the_listing_is_a_row_per_line_and_a_row_missing_a_field_is_an_error() {
        let dir = mu_testutil::tmp();
        let rows = "{\"id\":\"a1\",\"cwd\":\"/w\",\"started\":5,\"title\":\"t\",\"client\":{\"host\":\"laptop\",\"since\":3},\"clients\":[{\"host\":\"laptop\",\"since\":3},{\"host\":\"phone\",\"since\":4,\"observer\":true}],\"running\":true,\"waiting\":true,\"locked\":false}\n\
                    {\"id\":\"b2\",\"cwd\":\"\",\"started\":0,\"clients\":[],\"running\":false,\"waiting\":false,\"locked\":false}";
        let mu = fake_mu(dir.path(), &format!("[ \"$2\" = list ] && printf '%s\\n' '{rows}'"));
        let got = list_agents(&mu).unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(
            got[0],
            AgentRow {
                id: "a1".into(),
                cwd: "/w".into(),
                started: 5,
                title: Some("t".into()),
                owner: None,
                client: Some(ClientInfo { host: "laptop".into(), since: 3, client_id: None, observer: false }),
                clients: vec![
                    ClientInfo { host: "laptop".into(), since: 3, client_id: None, observer: false },
                    ClientInfo { host: "phone".into(), since: 4, client_id: None, observer: true },
                ],
                running: true,
                waiting: true,
                locked: false,
                modified: None,
                first_prompt: None,
                repo: None,
                prs: Vec::new(),
            }
        );
        assert_eq!((got[1].id.as_str(), got[1].title.as_deref(), got[1].client.as_ref()), ("b2", None, None));
        assert!(!got[1].running && got[1].clients.is_empty());
        // an older `mu` that prints no `running`, `waiting` or `clients` is refused, not read as idle
        let old = fake_mu(dir.path(), "[ \"$2\" = list ] && echo '{\"id\":\"b2\",\"cwd\":\"/w\",\"started\":1}'");
        let err = list_agents(&old).unwrap_err();
        assert!(err.contains("cannot read") && err.contains("not this app's version"), "{err}");
    }

    /// What `mu agent list` prints for one agent (the `mu` crate's golden) is a row this app reads, with every field.
    #[test]
    fn the_row_mu_prints_is_the_row_the_app_reads() {
        let golden = include_str!("../../../tests/golden/agent-list-row.json");
        let row: AgentRow = serde_json::from_str(golden).unwrap();
        assert_eq!(row.id, "0192f3a1-aaaa");
        assert_eq!((row.started, row.cwd.as_str(), row.title.as_deref()), (1_796_032_800, "/work", Some("A title")));
        assert_eq!(row.owner.as_deref(), Some("gui:4242"));
        assert_eq!(row.client.as_ref().map(|c| c.host.as_str()), Some("laptop"));
        assert_eq!(row.clients.len(), 2);
        assert!(row.clients[1].observer && row.running && row.waiting && !row.locked);
        assert_eq!(
            row.repo,
            Some(GithubRepo { host: "github.com".into(), owner: "acme".into(), name: "widget".into() })
        );
        assert_eq!(row.prs.len(), 1);
        assert_eq!((row.prs[0].number, row.prs[0].url.as_str()), (42, "https://github.com/acme/widget/pull/42"));
    }

    #[test]
    fn stopping_runs_mu_agent_stop_with_the_id() {
        let dir = mu_testutil::tmp();
        let mu = fake_mu(dir.path(), &format!("echo \"$@\" > '{}/args'", dir.path().display()));
        stop_agent(&mu, "abc").unwrap();
        assert_eq!(std::fs::read_to_string(dir.path().join("args")).unwrap().trim(), "agent stop abc");
    }

    #[test]
    fn the_link_quotes_a_binary_path_with_spaces_and_runs_attach_stdio() {
        let home = Home::from_env();
        let l = link_to(&Mu::with_bin("/Applications/Mu App/mu", &home), "abc");
        assert_eq!(l.command, "'/Applications/Mu App/mu' attach --stdio 'abc'");
        assert_eq!(link_to(&Mu::with_bin("mu", &home), "abc").command, "'mu' attach --stdio 'abc'");
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
    }

    #[test]
    fn started_ids_are_kept_once_re_read_before_each_write_and_removable() {
        let dir = mu_testutil::tmp();
        let path = dir.path().join("gui").join("started.json");
        assert!(Started::load(&path).ids().is_empty(), "a missing file is no ids");
        Started::add(&path, "a").unwrap();
        Started::add(&path, "b").unwrap();
        Started::add(&path, "a").unwrap();
        assert_eq!(Started::load(&path).ids(), ["a", "b"]);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"ids\":[\"a\",\"b\"]}");
        Started::remove(&path, "a").unwrap();
        assert!(!Started::load(&path).contains("a") && Started::load(&path).contains("b"));
        std::fs::write(&path, "not json").unwrap();
        assert!(Started::load(&path).ids().is_empty(), "an unreadable file is no ids");
    }

    #[test]
    fn a_file_that_does_not_parse_keeps_its_ids_and_is_copied_aside() {
        let dir = mu_testutil::tmp();
        let path = dir.path().join("started.json");
        std::fs::write(&path, "{\"ids\":[\"0192f3a1-aaaa\",\"0192f3a1-bbbb\"").unwrap();
        assert_eq!(Started::load(&path).ids(), ["0192f3a1-aaaa", "0192f3a1-bbbb"]);
        Started::add(&path, "0192f3a1-cccc").unwrap();
        assert_eq!(Started::load(&path).ids(), ["0192f3a1-aaaa", "0192f3a1-bbbb", "0192f3a1-cccc"]);
        let aside = std::fs::read_to_string(dir.path().join("started.json.corrupt")).unwrap();
        assert!(aside.contains("0192f3a1-bbbb"), "the original is kept: {aside}");
        assert!(serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(&path).unwrap()).is_ok());
    }

    #[test]
    fn an_agent_owned_by_a_dead_app_is_an_orphan_and_one_owned_by_a_live_one_is_not() {
        let dead = {
            let mut child = std::process::Command::new("true").spawn().unwrap();
            child.wait().unwrap();
            child.id()
        };
        let owned = |id: &str, owner: Option<String>| {
            let json = serde_json::json!({
                "id": id, "owner": owner, "cwd": "/w", "started": 1,
                "running": false, "waiting": false, "locked": false, "clients": []
            });
            serde_json::from_value::<AgentRow>(json).unwrap()
        };
        let me = std::process::id();
        let rows = [
            owned("dead", Some(format!("gui:{dead}"))),
            owned("alive", Some(format!("gui:{me}"))),
            owned("none", None),
            owned("shell", Some("cli:1".into())),
        ];
        assert_eq!(orphans(&rows, me + 1), ["dead"]);
        assert_eq!(orphans(&rows, me), ["dead"], "this app's own agents are never orphans");
    }

    #[test]
    fn concurrent_adds_all_stay() {
        let dir = mu_testutil::tmp();
        let path = dir.path().join("gui").join("started.json");
        let threads: Vec<_> = (0..16)
            .map(|n| {
                let path = path.clone();
                std::thread::spawn(move || Started::add(&path, &format!("agent-{n:04}")).unwrap())
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(Started::load(&path).ids().len(), 16);
    }

    #[test]
    fn a_dock_launch_starts_agents_in_home_not_the_root() {
        // The test's own directory is not "/", so it is the start directory.
        assert_eq!(start_dir(), std::env::current_dir().unwrap());
    }
}
