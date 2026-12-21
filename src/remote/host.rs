//! One configured SSH remote: `mu` run on its host through `ssh` (`ssh.rs` builds the command lines). Replies
//! are JSON on stdout, errors are stderr lines.

use super::ssh;
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// The remote cannot do this (no private directory for ssh's control socket).
#[derive(Debug)]
pub struct Unsupported(pub String);

impl std::fmt::Display for Unsupported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unsupported {}

/// `[remote.NAME]`: an ssh host alias, and the key file that unlocks the sealed state of its agents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remote {
    pub name: String,
    pub host: String,
    pub state_key: Option<String>,
    program: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct StartAgent {
    pub resume: Option<String>,
    pub continue_latest: bool,
    pub dir: Option<String>,
    pub model: Option<String>,
}

/// One line of `mu agent list --json`. Only `id` is required.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct AgentInfo {
    pub id: String,
    pub cwd: String,
    pub started: i64,
    pub title: Option<String>,
    pub client: Option<ClientInfo>,
    /// `None` means the listing carries no complete connection list.
    pub clients: Option<Vec<ClientInfo>>,
    pub waiting: bool,
    pub locked: bool,
    /// A turn runs in the agent: the list shows the agent as running.
    pub running: bool,
    /// `agent` (or absent) for a main agent.
    pub kind: String,
    /// The mu build the agent runs; absent for an older mu.
    pub version: Option<String>,
    /// The agent runs another build than the mu installed there.
    pub stale: bool,
}

impl AgentInfo {
    pub fn is_agent(&self) -> bool {
        self.kind.is_empty() || self.kind == "agent"
    }
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ClientInfo {
    pub host: String,
    pub since: i64,
    pub client_id: Option<String>,
    pub observer: bool,
}

/// The options of `update`, as `mu update`'s own flags.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UpdateOpts {
    pub tag: Option<String>,
    pub force: bool,
    /// `--upstream [TOOL]`: only the upstream omp/pi, not mu.
    pub upstream: Option<Option<String>>,
    pub runtime: Option<String>,
}

impl UpdateOpts {
    pub fn args(&self) -> Vec<String> {
        let mut a = Vec::new();
        if let Some(t) = &self.tag {
            a.extend(["--tag".to_string(), t.clone()]);
        }
        if self.force {
            a.push("--force".into());
        }
        if let Some(runtime) = &self.runtime {
            a.extend(["--runtime".into(), runtime.clone()]);
        }
        if let Some(tool) = &self.upstream {
            a.push("--upstream".into());
            a.extend(tool.clone());
        }
        a
    }
}

/// Which agents `restart` replaces.
#[derive(Debug, Clone, PartialEq)]
pub enum Which {
    Id(String),
    All,
    Stale,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RestartOpts {
    pub which: Which,
    /// Seconds a busy agent may take to end its turn; `None`: `mu`'s default.
    pub wait: Option<u64>,
}

impl RestartOpts {
    pub fn args(&self) -> Vec<String> {
        let mut a = match &self.which {
            Which::Id(id) => vec![id.clone()],
            Which::All => vec!["--all".to_string()],
            Which::Stale => vec!["--stale".to_string()],
        };
        if let Some(w) = self.wait {
            a.extend(["--wait".to_string(), w.to_string()]);
        }
        a
    }
}

/// The `status` object: a JSON object that names the `version`.
fn parse_status(text: &str) -> Result<serde_json::Value> {
    let v: serde_json::Value =
        serde_json::from_str(text.trim()).with_context(|| format!("status reply {:?}", text.trim()))?;
    if !v.is_object() || !v.get("version").is_some_and(|x| x.is_string()) {
        bail!("status reply has no `version`: {:?}", text.trim());
    }
    Ok(v)
}

pub fn parse_list(text: &str) -> Result<Vec<AgentInfo>> {
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()) {
        let info: AgentInfo = serde_json::from_str(line).with_context(|| format!("list line {}: {line:?}", n + 1))?;
        if info.id.is_empty() {
            bail!("list line {}: no id", n + 1);
        }
        out.push(info);
    }
    Ok(out)
}

/// The id in a `mu agent --detach` reply (`{"id":ID}` or `{"session":ID,...}`).
fn parse_started(text: &str) -> Result<String> {
    text.lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .find_map(|v| v.get("id").or_else(|| v.get("session")).and_then(|i| i.as_str()).map(str::to_string))
        .filter(|id| !id.is_empty())
        .with_context(|| format!("start printed no id: {:?}", text.trim()))
}

/// Spawns `cmd`, retrying `ETXTBSY`: another thread's fork can briefly hold a just-written script open.
fn spawn(cmd: &mut Command) -> std::io::Result<Child> {
    let mut tries = 0;
    loop {
        match cmd.spawn() {
            Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) && tries < 20 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(25));
            }
            r => return r,
        }
    }
}

pub(crate) fn kill_group(pid: u32) {
    // SAFETY: plain signal to a process group this module created with `process_group(0)`.
    unsafe { libc::kill(-(pid as i32), libc::SIGKILL) };
}

/// Copies `input` into the child's stdin and closes it. A child that stops reading is not an error here: its
/// status says why.
fn feed(input: &mut (dyn Read + Send), mut stdin: std::process::ChildStdin) -> std::io::Result<()> {
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = match input.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if stdin.write_all(&buf[..n]).is_err() {
            return Ok(());
        }
    }
}

impl Remote {
    pub fn new(name: String, config: mu_base::config::MuRemote) -> Self {
        Self { name, host: config.host, state_key: config.state_key, program: ssh::program() }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// The SSH private key that unlocks the agent's encrypted state (`~` expanded).
    pub fn state_key_path(&self) -> PathBuf {
        let path = self.state_key.as_deref().filter(|p| !p.trim().is_empty()).unwrap_or("~/.ssh/id_ed25519");
        let home = mu_common::paths::Home::from_env();
        match path.strip_prefix("~/") {
            Some(rest) => home.dir().join(rest),
            None if path == "~" => home.dir().to_path_buf(),
            None => PathBuf::from(path),
        }
    }

    /// ssh running `remote` (one command line for the remote shell) on the host, not yet spawned.
    pub(crate) fn command(&self, remote: &str) -> Command {
        let mut c = Command::new(&self.program);
        c.args(ssh::argv(&self.host, remote));
        c
    }

    /// Runs `cmd` to its end: stdout goes to `out`, `input` is its stdin (none: /dev/null), and its stderr lines
    /// are the error if it fails.
    fn run(
        &self,
        verb: &str,
        mut cmd: Command,
        timeout: Option<Duration>,
        input: Option<&mut (dyn Read + Send)>,
        out: &mut (dyn Write + Send),
    ) -> Result<()> {
        let stdin = if input.is_some() { Stdio::piped() } else { Stdio::null() };
        cmd.stdin(stdin).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0);
        let mut child = spawn(&mut cmd).with_context(|| format!("cannot run `{}`", self.program))?;
        let pid = child.id();
        let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
            bail!("ssh pipes missing");
        };
        let child_stdin = child.stdin.take();
        let deadline = timeout.map(|t| Instant::now() + t);
        let past = || deadline.is_some_and(|d| Instant::now() >= d);
        let mut timed_out = false;
        let mut status = None;
        let (copied, fed, stderr) = std::thread::scope(|s| {
            let copier = s.spawn(move || std::io::copy(&mut { stdout }, out));
            let feeder = match (input, child_stdin) {
                (Some(input), Some(w)) => Some(s.spawn(move || feed(input, w))),
                _ => None,
            };
            let errors = s.spawn(move || {
                let mut text = String::new();
                let _ = { stderr }.read_to_string(&mut text);
                text
            });
            while status.is_none() && !timed_out {
                match child.try_wait() {
                    Ok(Some(st)) => status = Some(st),
                    Ok(None) if past() => {
                        timed_out = true;
                        kill_group(pid);
                    }
                    Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                    Err(_) => break,
                }
            }
            if timed_out {
                let _ = child.wait();
            }
            (copier.join(), feeder.map(|f| f.join()), errors.join().unwrap_or_default())
        });
        if timed_out {
            bail!("`{verb}` timed out after {}s", timeout.map_or(0, |t| t.as_secs()));
        }
        let status = status.context("ssh status unknown")?;
        if !status.success() {
            let mut msg = stderr.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n");
            if msg.is_empty() {
                msg = format!("`{verb}` failed: {status}");
            }
            if let Some(h) = ssh::hint(&msg) {
                msg.push_str(&format!("\n{h}"));
            }
            bail!("{msg}");
        }
        if let Some(fed) = fed {
            match fed {
                Ok(Ok(())) => {}
                Ok(Err(e)) => bail!("`{verb}` input: {e}"),
                Err(_) => bail!("`{verb}` input thread panicked"),
            }
        }
        match copied {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(e)) => bail!("`{verb}` output: {e}"),
            Err(_) => bail!("`{verb}` output thread panicked"),
        }
    }

    fn capture(&self, verb: &str, cmd: Command, timeout: Option<Duration>) -> Result<String> {
        let mut out = Vec::new();
        self.run(verb, cmd, timeout, None, &mut out)?;
        Ok(String::from_utf8_lossy(&out).into_owned())
    }

    fn require_files(&self) -> Result<()> {
        if ssh::control_dir().is_err() {
            return Err(Unsupported("no private directory for the ssh control socket".into()).into());
        }
        Ok(())
    }

    /// Makes `127.0.0.1:LOCAL` here reach `localhost:PORT` where the agent runs.
    pub fn forward(&self, port: u16, local: u16, timeout: Option<Duration>) -> Result<()> {
        self.require_files()?;
        for argv in ssh::forward(&self.host, port, local)? {
            let mut c = Command::new(&self.program);
            c.args(argv);
            self.capture("forward", c, timeout)?;
        }
        Ok(())
    }

    pub fn unforward(&self, port: u16, local: u16, timeout: Option<Duration>) -> Result<()> {
        self.require_files()?;
        let started = Instant::now();
        ssh::unforward(&self.host, port, local, |argv| {
            let mut c = Command::new(&self.program);
            c.args(argv);
            let remaining = timeout.map(|budget| budget.saturating_sub(started.elapsed()));
            if remaining == Some(Duration::ZERO) {
                bail!("`unforward` timed out before the next ssh command");
            }
            self.capture("unforward", c, remaining)
        })
    }

    /// Writes the bytes of the regular file `path` on the agent's machine to `out`.
    pub fn read(&self, path: &str, out: &mut (dyn Write + Send)) -> Result<()> {
        self.require_files()?;
        self.run("read", self.command(&ssh::read(path)), None, None, out)
    }

    /// Creates `path` (and its parent directories) on the agent's machine with what `input` yields; fails when
    /// the file exists.
    pub fn write(&self, path: &str, input: &mut (dyn Read + Send)) -> Result<()> {
        self.require_files()?;
        self.run("write", self.command(&ssh::write(path)), None, Some(input), &mut std::io::sink())
    }

    /// Starts a detached agent and returns its id once it listens.
    pub fn start(&self, s: &StartAgent) -> Result<String> {
        parse_started(&self.capture("start", self.command(&ssh::start(s)), None)?)
    }

    pub fn list(&self, timeout: Option<Duration>) -> Result<Vec<AgentInfo>> {
        parse_list(&self.capture("list", self.list_command(), timeout)?)
    }

    pub(crate) fn list_command(&self) -> Command {
        self.command(&ssh::list())
    }

    pub(crate) fn watch_command(&self) -> Command {
        self.command(&ssh::watch())
    }

    /// `mu attach --stdio ID` there; the caller sets the stdio and owns the stream.
    pub fn connect_command(&self, id: &str) -> Command {
        self.command(&ssh::connect(id))
    }

    /// `mu host --stdio` there.
    pub fn host_command(&self) -> Command {
        self.command(&ssh::host_stream())
    }

    /// Ends agent `id`.
    pub fn stop(&self, id: &str, timeout: Option<Duration>) -> Result<()> {
        self.capture("stop", self.command(&ssh::stop(id)), timeout).map(drop)
    }

    /// Cancels the current turn of agent `id`.
    pub fn cancel(&self, id: &str, timeout: Option<Duration>) -> Result<()> {
        self.capture("cancel", self.command(&ssh::cancel(id)), timeout).map(drop)
    }

    /// The `mu` there: version, wire range, release, upstream tools and gateway, as `mu update --check --json`
    /// prints them.
    pub fn status(&self, timeout: Option<Duration>) -> Result<serde_json::Value> {
        parse_status(&self.capture("status", self.command(&ssh::status()), timeout)?)
    }

    /// Runs `mu update` there; its stdout is the result.
    pub fn update(&self, o: &UpdateOpts, timeout: Option<Duration>) -> Result<String> {
        self.capture("update", self.command(&ssh::update(&o.args())), timeout)
    }

    /// Runs `mu agent restart … --json` there: its stdout (one JSON object per agent, kept when some failed) and
    /// whether it succeeded.
    pub fn restart(&self, o: &RestartOpts, timeout: Option<Duration>) -> (String, Result<()>) {
        let mut out = Vec::new();
        let r = self.run("restart", self.command(&ssh::restart(&o.args())), timeout, None, &mut out);
        (String::from_utf8_lossy(&out).into_owned(), r)
    }

    /// Leaves `text` for agent `id`; `mu notify`'s one line of stdout says what happened.
    pub fn notify(&self, id: &str, text: &str, timeout: Option<Duration>) -> Result<String> {
        let bytes = format!("{text}\n").into_bytes();
        let mut input: &[u8] = &bytes;
        let mut out = Vec::new();
        self.run("notify", self.command(&ssh::notify(id)), timeout, Some(&mut input), &mut out)?;
        Ok(String::from_utf8_lossy(&out).trim().to_string())
    }
}

/// Replaces this process with `cmd`, which inherits the stdio. Only returns the error.
pub(crate) fn exec(mut cmd: Command) -> anyhow::Error {
    anyhow::Error::new(cmd.exec()).context(format!("cannot run `{}`", ssh::program()))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A fake ssh that records its arguments in `argv` (one per line) and runs `body`.
    pub(crate) fn fake_ssh(dir: &std::path::Path, body: &str) -> String {
        let log = dir.join("argv");
        let p = dir.join("ssh");
        mu_testutil::write_executable(&p, format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\n{body}\n", log.display()));
        p.to_string_lossy().into_owned()
    }

    pub(crate) fn devbox() -> Remote {
        Remote::new("devbox".into(), mu_base::config::MuRemote { host: "devbox".into(), state_key: None })
    }

    fn argv(dir: &std::path::Path) -> Vec<String> {
        std::fs::read_to_string(dir.join("argv")).unwrap().lines().map(str::to_string).collect()
    }

    #[test]
    fn the_state_key_defaults_to_the_ssh_key_and_expands_home() {
        let home = mu_common::paths::Home::from_env().dir().to_path_buf();
        assert_eq!(devbox().state_key_path(), home.join(".ssh/id_ed25519"));
        let keyed = |path: &str| Remote { state_key: Some(path.into()), ..devbox() }.state_key_path();
        assert_eq!(keyed("~/k"), home.join("k"));
        assert_eq!(keyed("/k/id"), PathBuf::from("/k/id"));
    }

    #[test]
    fn verb_arguments_follow_mu_updates_and_restarts_flags() {
        assert!(UpdateOpts::default().args().is_empty());
        let runtime = UpdateOpts { runtime: Some("claude".into()), ..Default::default() };
        assert_eq!(runtime.args(), ["--runtime", "claude"]);
        let u = UpdateOpts { tag: Some("t".into()), force: true, ..Default::default() };
        assert_eq!(u.args(), ["--tag", "t", "--force"]);
        let any = UpdateOpts { upstream: Some(None), ..Default::default() };
        assert_eq!(any.args(), ["--upstream"]);
        let omp = UpdateOpts { upstream: Some(Some("omp".into())), ..Default::default() };
        assert_eq!(omp.args(), ["--upstream", "omp"]);
        let r = RestartOpts { which: Which::Stale, wait: Some(5) };
        assert_eq!(r.args(), ["--stale", "--wait", "5"]);
        assert_eq!(RestartOpts { which: Which::Id("ab".into()), wait: None }.args(), ["ab"]);
        assert_eq!(RestartOpts { which: Which::All, wait: None }.args(), ["--all"]);
    }

    #[test]
    fn a_status_reply_names_the_version() {
        assert!(parse_status("{\"wire\":1}").is_err() && parse_status("[]").is_err());
        assert!(parse_status("{\"version\":\"1\"}").is_ok());
    }

    #[test]
    fn list_tolerates_missing_and_extra_fields_but_not_garbage() {
        let l = parse_list("\n{\"id\":\"a\",\"future\":[1]}\n").unwrap();
        assert_eq!(l, [AgentInfo { id: "a".into(), ..Default::default() }]);
        assert!(parse_list("not json").unwrap_err().to_string().contains("list line 1"));
        assert!(parse_list("{\"cwd\":\"/x\"}").unwrap_err().to_string().contains("no id"));
    }

    #[test]
    fn start_reply_takes_id_or_the_agents_own_session_line() {
        assert_eq!(parse_started("{\"id\":\"a\"}\n").unwrap(), "a");
        assert_eq!(parse_started("{\"session\":\"s\",\"socket\":\"/x\"}").unwrap(), "s");
        assert!(parse_started("ok").is_err());
    }

    #[test]
    fn ssh_runs_mu_on_the_host_without_prompting() {
        let dir = mu_testutil::tmp();
        let ssh = fake_ssh(
            dir.path(),
            r#"for last; do :; done; case "$last" in *list*) echo '{"id":"z","version":"0.9.0","stale":true}' ;; *) echo '{"session":"s9","socket":"/x"}' ;; esac"#,
        );
        let a = Remote { program: ssh, ..devbox() };
        let s = StartAgent { dir: Some("/w x".into()), ..Default::default() };
        assert_eq!(a.start(&s).unwrap(), "s9");
        assert_eq!(argv(dir.path()), ssh::argv("devbox", "cd '/w x' && mu agent --detach"));
        let l = a.list(None).unwrap();
        assert_eq!((l[0].id.as_str(), l[0].version.as_deref(), l[0].stale), ("z", Some("0.9.0"), true));
        assert_eq!(argv(dir.path()), ssh::argv("devbox", "mu agent list --json"));
        assert!(a.connect_command("a'b").stdout(Stdio::null()).status().unwrap().success());
        assert_eq!(argv(dir.path()), ssh::argv("devbox", r"mu attach --stdio 'a'\''b'"));
        let opts = argv(dir.path());
        assert!(opts.contains(&"BatchMode=yes".to_string()) && opts.contains(&"ControlMaster=auto".to_string()));
        a.forward(3000, 4001, None).unwrap();
        let last = argv(dir.path());
        assert_eq!(last[last.len() - 5..], ["-O", "forward", "-L", "127.0.0.1:4001:localhost:3000", "devbox"]);
        a.write("/x y", &mut &b"data"[..]).unwrap();
        assert_eq!(argv(dir.path()), ssh::argv("devbox", &ssh::write("/x y")));
        a.read("/x y", &mut Vec::new()).unwrap();
        assert_eq!(argv(dir.path()), ssh::argv("devbox", "cat -- '/x y'"));
        a.stop("i", None).unwrap();
        assert_eq!(argv(dir.path()), ssh::argv("devbox", "mu agent stop 'i'"));
        a.cancel("i", None).unwrap();
        assert_eq!(argv(dir.path()), ssh::argv("devbox", "mu agent cancel 'i'"));
    }

    #[test]
    fn notify_sends_the_text_on_stdin() {
        let dir = mu_testutil::tmp();
        let seen = dir.path().join("stdin");
        let ssh = fake_ssh(dir.path(), &format!("cat > '{}'; echo 'queued (x)'", seen.display()));
        let remote = Remote { program: ssh, ..devbox() };
        assert_eq!(remote.notify("i", "hello there", None).unwrap(), "queued (x)");
        assert_eq!(std::fs::read_to_string(&seen).unwrap(), "hello there\n");
        assert_eq!(argv(dir.path()), ssh::argv("devbox", "mu notify 'i' -"));
    }

    #[test]
    fn ssh_unforward_does_not_spawn_when_its_budget_is_exhausted() {
        let dir = mu_testutil::tmp();
        let ssh = fake_ssh(dir.path(), "exit 1");
        let remote = Remote { program: ssh, ..devbox() };
        let err = remote.unforward(3000, 4001, Some(Duration::ZERO)).unwrap_err();
        assert!(err.to_string().contains("timed out"), "{err}");
        assert!(!dir.path().join("argv").exists(), "ssh ran after the timeout expired");
    }

    #[test]
    fn ssh_password_hosts_fail_with_an_agent_hint() {
        let dir = mu_testutil::tmp();
        let ssh = fake_ssh(dir.path(), "echo 'devbox: Permission denied (publickey,password).' >&2; exit 255");
        let e = Remote { program: ssh, ..devbox() }.list(None).unwrap_err().to_string();
        assert!(e.contains("Permission denied") && e.contains("ssh-agent"), "{e}");
    }

    #[test]
    fn a_missing_ssh_and_a_timeout_are_errors() {
        let dir = mu_testutil::tmp();
        let mut remote = Remote { program: dir.join("nope").display().to_string(), ..devbox() };
        let e = remote.list(None).unwrap_err().to_string();
        assert!(e.contains("cannot run"), "{e}");
        remote.program = fake_ssh(dir.path(), "mkfifo \"$0.pipe\" && cat \"$0.pipe\"");
        let e = remote.list(Some(Duration::from_millis(300))).unwrap_err();
        assert!(e.to_string().contains("timed out"), "{e}");
    }
}
