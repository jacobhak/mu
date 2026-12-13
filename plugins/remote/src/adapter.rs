//! The adapter contract (version 2; 1 still works, without the file and port verbs; `stop` of an agent, `cancel` and
//! `notify`, `status`, `update` and `restart` are optional, exit 64 meaning not supported): `<adapter> <verb> ...` with
//! `MU_REMOTE_NAME`, `MU_REMOTE_SETTINGS` (JSON), `MU_REMOTE_TRUSTED` (`0`/`1`), `MU_REMOTE_CONTRACT` and
//! `MU_REMOTE_EXE` (this program; `mu-config` prints mu's config as the active profile sees it) in the
//! environment (docs/adapters.md is the spec). Replies are
//! JSON on stdout, errors are stderr lines, and `{"progress":"..."}` stderr lines report progress. `ssh` is built
//! in (`ssh.rs`); any other adapter is a program.

use crate::config::Remote;
use crate::ssh;
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub const CONTRACT: u32 = 2;

/// The exit code of an optional verb (file, port, stop, cancel, notify) that "is not supported here".
const NOT_SUPPORTED: i32 = 64;

/// The adapter cannot do this (a contract-1 adapter, or no private directory for ssh's control socket).
#[derive(Debug)]
pub struct Unsupported(pub String);

impl std::fmt::Display for Unsupported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unsupported {}

enum Kind {
    Ssh { host: String, program: String },
    Program(String),
}

pub struct Adapter {
    name: String,
    kind: Kind,
    host_stream: bool,
    settings: String,
    trusted: bool,
    state_key: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct StartAgent {
    pub resume: Option<String>,
    pub continue_latest: bool,
    pub dir: Option<String>,
    pub model: Option<String>,
    /// A git bundle the adapter clones into `dir` before starting the agent there.
    pub bundle: Option<PathBuf>,
}

pub enum Start {
    Agent(StartAgent),
    Worker { launch: String, bundle: PathBuf, dir: String },
}

impl Start {
    fn args(&self) -> Vec<String> {
        let mut a = vec!["--kind".to_string()];
        match self {
            Start::Agent(s) => {
                a.push("agent".into());
                if let Some(id) = &s.resume {
                    a.extend(["--resume".into(), id.clone()]);
                } else if s.continue_latest {
                    a.push("-c".into());
                }
                if let Some(b) = &s.bundle {
                    a.extend(["--bundle".into(), b.to_string_lossy().into_owned()]);
                }
                if let Some(d) = &s.dir {
                    a.extend(["--dir".into(), d.clone()]);
                }
                if let Some(m) = &s.model {
                    a.extend(["--model".into(), m.clone()]);
                }
            }
            Start::Worker { launch, bundle, dir } => {
                a.extend(["worker".into(), "--launch".into(), launch.clone()]);
                a.extend(["--bundle".into(), bundle.to_string_lossy().into_owned(), "--dir".into(), dir.clone()]);
            }
        }
        a
    }
}

/// One line of `list`. Only `id` is required; an adapter may add fields.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct AgentInfo {
    pub id: String,
    pub cwd: String,
    pub started: i64,
    pub title: Option<String>,
    pub client: Option<ClientInfo>,
    /// `None` means the adapter did not report a complete connection list.
    pub clients: Option<Vec<ClientInfo>>,
    pub waiting: bool,
    pub locked: bool,
    /// A turn runs in the agent (`mu agent list` prints it): the list shows the agent as running.
    pub running: bool,
    /// `agent` or `worker`; absent means agent.
    pub kind: String,
    /// The mu build the agent runs (`mu agent list --json`); absent for an older mu or another adapter.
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

/// The options of `update`, as the verb's arguments (`mu update`'s own flags).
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

/// What `status` says for a `mu` that has no `update --check --json`: its `--version` and `contracts`.
fn legacy_status(version: &str, contracts: &str) -> Result<serde_json::Value> {
    let c: serde_json::Value = serde_json::from_str(contracts.trim()).context("`mu contracts` is not JSON")?;
    let wire = c.get("wire").and_then(|w| w.as_u64()).context("`mu contracts` has no `wire`")?;
    let version = version.split_whitespace().nth(1).context("`mu --version` is empty")?;
    Ok(serde_json::json!({
        "version": version,
        "wire": wire,
        "min_wire": c.get("min_wire").and_then(|w| w.as_u64()).unwrap_or(wire),
        "update": {"status": "unknown", "reason": "this mu has no `update --check --json`"},
        "upstream": null,
        "gateway": null,
    }))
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

/// The id in a `start` reply (`{"id":ID}`; `mu agent`'s own `{"session":ID,...}` is accepted too).
fn parse_started(text: &str) -> Result<String> {
    text.lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .find_map(|v| v.get("id").or_else(|| v.get("session")).and_then(|i| i.as_str()).map(str::to_string))
        .filter(|id| !id.is_empty())
        .with_context(|| format!("start printed no id: {:?}", text.trim()))
}

fn parse_contract(text: &str) -> Result<u32> {
    let v: serde_json::Value =
        serde_json::from_str(text.trim()).with_context(|| format!("version reply {:?}", text.trim()))?;
    v.get("contract").and_then(|c| c.as_u64()).map(|c| c as u32).context("version reply has no `contract`")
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

/// Removes everything whose name looks like it holds a secret from the environment `cmd` gets: an
/// adapter for an untrusted remote must not be able to pass one on. `SSH_AUTH_SOCK` stays: it names
/// a socket, not a key.
pub fn scrub_env(cmd: &mut Command) {
    for (k, _) in std::env::vars_os() {
        let name = k.to_string_lossy().to_ascii_uppercase();
        let secret =
            ["KEY", "TOKEN", "SECRET", "PASSWORD", "PASSWD", "CREDENTIAL", "AUTH"].iter().any(|w| name.contains(w));
        if secret && name != "SSH_AUTH_SOCK" {
            cmd.env_remove(&k);
        }
    }
}

fn kill_group(pid: u32) {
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

impl Adapter {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn trusted(&self) -> bool {
        self.trusted
    }

    /// Whether `start --kind agent` can take a bundle: the ssh adapter starts in a home directory that has
    /// the repository already.
    pub fn takes_bundle(&self) -> bool {
        matches!(self.kind, Kind::Program(_))
    }

    /// The SSH private key that unlocks the agent's encrypted state (`~` expanded).
    pub fn state_key_path(&self) -> PathBuf {
        let path = self.state_key.as_deref().filter(|p| !p.trim().is_empty()).unwrap_or("~/.ssh/id_ed25519");
        match path.strip_prefix("~/") {
            Some(rest) => crate::paths::home().join(rest),
            None if path == "~" => crate::paths::home(),
            None => PathBuf::from(path),
        }
    }

    /// A string in the remote's `settings`.
    pub fn setting(&self, key: &str) -> Option<String> {
        let v: serde_json::Value = serde_json::from_str(&self.settings).ok()?;
        v.get(key)?.as_str().map(str::to_string)
    }

    /// The refusal for a main agent on a remote not marked `trusted = true`.
    pub fn untrusted_agent(&self) -> anyhow::Error {
        anyhow::anyhow!(
            "remote {} is not trusted to run a main agent (set trusted = true on a remote you control)",
            self.name
        )
    }

    pub fn from_config(name: &str, r: &Remote) -> Result<Self> {
        r.validate(name).map_err(anyhow::Error::msg)?;
        let kind = if r.adapter.trim() == "ssh" {
            Kind::Ssh { host: r.host.clone().unwrap_or_default().trim().to_string(), program: ssh::program() }
        } else if r.adapter.trim() == "pod" {
            Kind::Program(crate::paths::state_dir().join("bin/mu-remote-pod").to_string_lossy().into_owned())
        } else if r.adapter.trim() == "local" {
            Kind::Program(crate::paths::state_dir().join("bin/mu-remote-local").to_string_lossy().into_owned())
        } else {
            Kind::Program(r.adapter.trim().to_string())
        };
        Ok(Self {
            name: name.to_string(),
            kind,
            host_stream: matches!(r.adapter.trim(), "ssh" | "local"),
            settings: r.settings_json(),
            trusted: r.trusted,
            state_key: r.state_key.clone(),
        })
    }

    #[cfg(test)]
    fn with_ssh_program(mut self, program: &str) -> Self {
        if let Kind::Ssh { program: p, .. } = &mut self.kind {
            *p = program.to_string();
        }
        self
    }

    /// `remote` builds the command line the ssh adapter runs on the host; a program gets `verb args`.
    fn command(&self, verb: &str, args: &[String], remote: impl FnOnce() -> Result<String>) -> Result<Command> {
        let cmd = match &self.kind {
            Kind::Ssh { host, program } => {
                let mut c = Command::new(program);
                c.args(ssh::argv(host, &remote()?));
                c
            }
            Kind::Program(p) => {
                let mut c = Command::new(p);
                c.arg(verb).args(args);
                c
            }
        };
        Ok(self.finish(cmd))
    }

    /// The environment every adapter command gets.
    fn finish(&self, mut cmd: Command) -> Command {
        if !self.trusted {
            scrub_env(&mut cmd);
        }
        cmd.env("MU_REMOTE_NAME", &self.name)
            .env("MU_REMOTE_SETTINGS", &self.settings)
            .env("MU_REMOTE_TRUSTED", if self.trusted { "1" } else { "0" })
            .env("MU_REMOTE_CONTRACT", CONTRACT.to_string());
        if let Ok(exe) = std::env::current_exe() {
            cmd.env("MU_REMOTE_EXE", exe);
        }
        cmd
    }

    /// Runs `cmd` to its end: stdout goes to `out`, progress lines to `progress`, and any other stderr line
    /// is the error if it fails.
    fn exec(
        &self,
        verb: &str,
        cmd: Command,
        timeout: Option<Duration>,
        progress: &mut dyn FnMut(&str),
        out: &mut (dyn Write + Send),
    ) -> Result<()> {
        self.run(verb, cmd, timeout, progress, None, out)
    }

    /// `exec` with `input` as the command's stdin (none: /dev/null).
    fn run(
        &self,
        verb: &str,
        mut cmd: Command,
        timeout: Option<Duration>,
        progress: &mut dyn FnMut(&str),
        input: Option<&mut (dyn Read + Send)>,
        out: &mut (dyn Write + Send),
    ) -> Result<()> {
        let stdin = if input.is_some() { Stdio::piped() } else { Stdio::null() };
        cmd.stdin(stdin).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0);
        let mut child = spawn(&mut cmd).with_context(|| format!("cannot run adapter `{}`", self.program()))?;
        let pid = child.id();
        let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
            bail!("adapter pipes missing");
        };
        let child_stdin = child.stdin.take();
        let deadline = timeout.map(|t| Instant::now() + t);
        let past = || deadline.is_some_and(|d| Instant::now() >= d);
        let (tx, rx) = mpsc::channel::<String>();
        let mut errors: Vec<String> = Vec::new();
        let mut timed_out = false;
        let mut status = None;
        let (copied, fed) = std::thread::scope(|s| {
            let copier = s.spawn(move || std::io::copy(&mut { stdout }, out));
            let feeder = match (input, child_stdin) {
                (Some(input), Some(w)) => Some(s.spawn(move || feed(input, w))),
                _ => None,
            };
            s.spawn(move || {
                for line in BufReader::new(stderr).lines().map_while(|l| l.ok()) {
                    if tx.send(line).is_err() {
                        break;
                    }
                }
            });
            loop {
                match rx.recv_timeout(Duration::from_millis(50)) {
                    Ok(line) => match serde_json::from_str::<serde_json::Value>(&line)
                        .ok()
                        .and_then(|v| v.get("progress").and_then(|p| p.as_str()).map(str::to_string))
                    {
                        Some(p) => progress(&p),
                        None if !line.trim().is_empty() => errors.push(line.trim().to_string()),
                        None => {}
                    },
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
                if past() {
                    timed_out = true;
                    kill_group(pid);
                    break;
                }
            }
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
            (copier.join(), feeder.map(|f| f.join()))
        });
        if timed_out {
            bail!("`{verb}` timed out after {}s", timeout.map_or(0, |t| t.as_secs()));
        }
        let status = status.context("adapter status unknown")?;
        let optional = matches!(
            verb,
            "forward" | "unforward" | "read" | "write" | "stop" | "cancel" | "notify" | "status" | "update" | "restart"
        );
        if status.code() == Some(NOT_SUPPORTED) && optional && matches!(self.kind, Kind::Program(_)) {
            let why =
                errors.first().cloned().unwrap_or_else(|| format!("adapter `{}` does not support `{verb}`", self.name));
            return Err(Unsupported(why).into());
        }
        if !status.success() {
            let mut msg = errors.join("\n");
            if msg.is_empty() {
                msg = format!("`{verb}` failed: {status}");
            }
            if let (Kind::Ssh { .. }, Some(h)) = (&self.kind, ssh::hint(&msg)) {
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

    fn program(&self) -> &str {
        match &self.kind {
            Kind::Ssh { program, .. } | Kind::Program(program) => program,
        }
    }

    fn capture(
        &self,
        verb: &str,
        cmd: Command,
        timeout: Option<Duration>,
        progress: &mut dyn FnMut(&str),
    ) -> Result<String> {
        let mut out = Vec::new();
        self.exec(verb, cmd, timeout, progress, &mut out)?;
        Ok(String::from_utf8_lossy(&out).into_owned())
    }

    /// The contract version the adapter speaks (1 or 2); anything else is refused. `ssh` answers without running.
    pub fn version(&self, timeout: Option<Duration>) -> Result<u32> {
        if matches!(self.kind, Kind::Ssh { .. }) {
            return Ok(CONTRACT);
        }
        let cmd = self.command("version", &[], || unreachable!())?;
        let v = parse_contract(&self.capture("version", cmd, timeout, &mut |_| {})?)?;
        if !(1..=CONTRACT).contains(&v) {
            bail!("adapter `{}` speaks contract {v}; this mu-remote speaks 1 and {CONTRACT}", self.name);
        }
        Ok(v)
    }

    /// The refusals shared by the file and port verbs: an untrusted remote, an adapter that speaks contract 1
    /// and (ssh) a missing private directory for the control socket.
    fn require_files(&self) -> Result<()> {
        if !self.trusted {
            bail!(
                "remote {} is not trusted to open files or ports (set trusted = true on a remote you control)",
                self.name
            );
        }
        if matches!(self.kind, Kind::Ssh { .. }) {
            if ssh::control_dir().is_err() {
                return Err(Unsupported("no private directory for the ssh control socket".into()).into());
            }
            return Ok(());
        }
        let v = self.version(Some(Duration::from_secs(30)))?;
        if v < 2 {
            return Err(Unsupported(format!(
                "adapter `{}` speaks contract {v}, which has no file or port verbs",
                self.name
            ))
            .into());
        }
        Ok(())
    }

    /// Makes `127.0.0.1:LOCAL` here reach `localhost:PORT` where agent `id` runs.
    pub fn forward(&self, id: &str, port: u16, local: u16, timeout: Option<Duration>) -> Result<()> {
        self.require_files()?;
        self.forwarding("forward", id, port, local, timeout)
    }

    pub fn unforward(&self, id: &str, port: u16, local: u16, timeout: Option<Duration>) -> Result<()> {
        self.require_files()?;
        self.forwarding("unforward", id, port, local, timeout)
    }

    fn forwarding(&self, verb: &str, id: &str, port: u16, local: u16, timeout: Option<Duration>) -> Result<()> {
        if let Kind::Ssh { host, program } = &self.kind {
            if verb == "unforward" {
                let started = Instant::now();
                return ssh::unforward(host, port, local, |argv| {
                    let mut c = Command::new(program);
                    c.args(argv);
                    let c = self.finish(c);
                    let remaining = timeout.map(|budget| budget.saturating_sub(started.elapsed()));
                    if remaining == Some(Duration::ZERO) {
                        bail!("`{verb}` timed out before the next ssh command");
                    }
                    self.capture(verb, c, remaining, &mut |_| {})
                });
            }
            for argv in ssh::forward(host, port, local)? {
                let mut c = Command::new(program);
                c.args(argv);
                self.capture(verb, self.finish(c), timeout, &mut |_| {})?;
            }
            return Ok(());
        }
        let args = [id.to_string(), port.to_string(), local.to_string()];
        let cmd = self.command(verb, &args, || unreachable!())?;
        self.capture(verb, cmd, timeout, &mut |_| {}).map(drop)
    }

    /// Writes the bytes of the regular file `path` on the agent's machine to `out`.
    pub fn read(&self, id: &str, path: &str, out: &mut (dyn Write + Send)) -> Result<()> {
        self.require_files()?;
        let cmd = self.command("read", &[id.to_string(), path.to_string()], || Ok(ssh::read(path)))?;
        self.exec("read", cmd, None, &mut |_| {}, out)
    }

    /// Creates `path` (and its parent directories) on the agent's machine with what `input` yields; fails when
    /// the file exists.
    pub fn write(&self, id: &str, path: &str, input: &mut (dyn Read + Send)) -> Result<()> {
        self.require_files()?;
        let cmd = self.command("write", &[id.to_string(), path.to_string()], || Ok(ssh::write(path)))?;
        self.run("write", cmd, None, &mut |_| {}, Some(input), &mut std::io::sink())
    }

    /// Starts a detached agent or worker and returns its id once it listens.
    pub fn start(&self, what: &Start, progress: &mut dyn FnMut(&str)) -> Result<String> {
        if matches!(what, Start::Agent(_)) && !self.trusted {
            return Err(self.untrusted_agent());
        }
        let cmd = self.command("start", &what.args(), || ssh::start(what))?;
        parse_started(&self.capture("start", cmd, None, progress)?)
    }

    pub fn list(&self, timeout: Option<Duration>) -> Result<Vec<AgentInfo>> {
        let cmd = self.command("list", &[], || Ok(ssh::list()))?;
        parse_list(&self.capture("list", cmd, timeout, &mut |_| {})?)
    }

    pub fn offers_host(&self) -> bool {
        self.trusted && self.host_stream
    }

    pub fn connect_host(&self) -> Result<Child> {
        if !self.trusted {
            return Err(self.untrusted_agent());
        }
        if !self.host_stream {
            bail!("remote {} does not support a profile host stream", self.name);
        }
        let cmd = self.bridge_command(crate::connect::HOST_BRIDGE)?;
        self.spawn_connect(cmd)
    }

    fn bridge_command(&self, id: &str) -> Result<Command> {
        self.command("connect", &[id.to_string()], || Ok(ssh::connect(id)))
    }

    /// `connect ID`, not yet spawned: the caller sets the stdio and owns the stream.
    pub fn connect_command(&self, id: &str) -> Result<Command> {
        if id == crate::connect::HOST_BRIDGE {
            bail!("reserved agent id: {id}");
        }
        self.bridge_command(id)
    }

    /// Spawns `connect ID` with piped stdio.
    pub fn connect(&self, id: &str) -> Result<Child> {
        self.spawn_connect(self.connect_command(id)?)
    }

    fn spawn_connect(&self, mut cmd: Command) -> Result<Child> {
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        spawn(&mut cmd).with_context(|| format!("cannot run adapter `{}`", self.program()))
    }

    /// Writes the worker's result bundle to `out`.
    pub fn fetch(&self, id: &str, out: &mut (dyn Write + Send)) -> Result<()> {
        let cmd =
            self.command("fetch", &[id.to_string()], || bail!("the ssh adapter has no worker results to fetch"))?;
        self.exec("fetch", cmd, None, &mut |_| {}, out)
    }

    /// Ends agent or worker `id`.
    pub fn stop(&self, id: &str, timeout: Option<Duration>) -> Result<()> {
        let cmd = self.command("stop", &[id.to_string()], || Ok(ssh::stop(id)))?;
        self.capture("stop", cmd, timeout, &mut |_| {}).map(drop)
    }

    /// Cancels the current turn of agent `id`.
    pub fn cancel(&self, id: &str, timeout: Option<Duration>) -> Result<()> {
        let cmd = self.command("cancel", &[id.to_string()], || Ok(ssh::cancel(id)))?;
        self.capture("cancel", cmd, timeout, &mut |_| {}).map(drop)
    }

    fn require_trusted(&self, what: &str) -> Result<()> {
        if self.trusted {
            return Ok(());
        }
        bail!("remote {} is not trusted to {what} (set trusted = true on a remote you control)", self.name)
    }

    /// The `mu` there: version, wire range, release, upstream tools and gateway, as `mu update --check --json`
    /// prints them. An older `mu` over ssh is described from `--version` and `contracts`.
    pub fn status(&self, timeout: Option<Duration>) -> Result<serde_json::Value> {
        let cmd = self.command("status", &[], || Ok(ssh::status()))?;
        let first = self.capture("status", cmd, timeout, &mut |_| {}).and_then(|t| parse_status(&t));
        match (first, &self.kind) {
            (Err(e), Kind::Ssh { .. }) => {
                let ask = |remote: String| -> Result<String> {
                    let cmd = self.command("status", &[], || Ok(remote))?;
                    self.capture("status", cmd, timeout, &mut |_| {})
                };
                let old = ask(ssh::version()).and_then(|v| legacy_status(&v, &ask(ssh::contracts())?));
                old.map_err(|_| e)
            }
            (r, _) => r,
        }
    }

    /// Runs `mu update` there; its stdout is the result. Only a trusted remote.
    pub fn update(&self, o: &UpdateOpts, timeout: Option<Duration>, progress: &mut dyn FnMut(&str)) -> Result<String> {
        self.require_trusted("update mu")?;
        let args = o.args();
        let cmd = self.command("update", &args, || Ok(ssh::update(&args)))?;
        self.capture("update", cmd, timeout, progress)
    }

    /// Runs `mu agent restart … --json` there: its stdout (one JSON object per agent, kept when some failed) and
    /// whether it succeeded. Only a trusted remote.
    pub fn restart(&self, o: &RestartOpts, timeout: Option<Duration>) -> (String, Result<()>) {
        let mut out = Vec::new();
        let r = self.require_trusted("restart agents").and_then(|()| {
            let args = o.args();
            let cmd = self.command("restart", &args, || Ok(ssh::restart(&args)))?;
            self.exec("restart", cmd, timeout, &mut |_| {}, &mut out)
        });
        (String::from_utf8_lossy(&out).into_owned(), r)
    }

    /// Leaves `text` for agent `id`; the adapter's one line of stdout says what happened.
    pub fn notify(&self, id: &str, text: &str, timeout: Option<Duration>) -> Result<String> {
        let cmd = self.command("notify", &[id.to_string()], || Ok(ssh::notify(id)))?;
        let bytes = format!("{text}\n").into_bytes();
        let mut input: &[u8] = &bytes;
        let mut out = Vec::new();
        self.run("notify", cmd, timeout, &mut |_| {}, Some(&mut input), &mut out)?;
        Ok(String::from_utf8_lossy(&out).trim().to_string())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Read;
    use std::os::unix::fs::PermissionsExt;

    /// A fake adapter that logs `NAME|SETTINGS|TRUSTED|args` per call and answers each verb.
    pub(crate) fn fake(dir: &std::path::Path, contract: u32) -> PathBuf {
        let log = dir.join("log");
        let script = format!(
            r#"#!/bin/sh
echo "$MU_REMOTE_NAME|$MU_REMOTE_SETTINGS|$MU_REMOTE_TRUSTED|$*" >> '{log}'
case "$1" in
  version) echo '{{"contract":{contract}}}' ;;
  start)
    echo '{{"progress":"scheduling"}}' >&2
    echo '{{"progress":"starting"}}' >&2
    echo '{{"id":"abc123"}}' ;;
  list)
    echo '{{"id":"abc123","cwd":"/w","started":100,"title":null,"client":{{"host":"h","since":150}},"waiting":true,"running":true,"version":"0.9.0","stale":true,"extra":1}}'
    echo '{{"id":"def456"}}' ;;
  connect) cat ;;
  fetch) printf 'BUNDLE' ;;
  stop) ;;
  cancel) ;;
  notify) cat > '{notified}'; echo 'queued (x)' ;;
  forward | unforward) ;;
  read) printf 'FILE:%s' "$3" ;;
  write) cat > '{wrote}' ;;
  *) echo "first problem" >&2; echo "unknown verb $1" >&2; exit 3 ;;
esac
"#,
            log = log.display(),
            wrote = dir.join("wrote").display(),
            notified = dir.join("notified").display()
        );
        let p = dir.join("adapter");
        std::fs::write(&p, script).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    fn remote(adapter: &std::path::Path, trusted: bool) -> Remote {
        let mut settings = toml::Table::new();
        settings.insert("namespace".into(), "ns".into());
        Remote { adapter: adapter.to_string_lossy().into_owned(), settings, trusted, ..Default::default() }
    }

    fn log(dir: &std::path::Path) -> Vec<String> {
        std::fs::read_to_string(dir.join("log")).unwrap().lines().map(str::to_string).collect()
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
    fn an_older_mu_is_described_from_its_version_and_contracts() {
        let v = legacy_status("mu 0.1.0 (abc) oh-my-pi crates 19", r#"{"wire":26,"launcher":2}"#).unwrap();
        assert_eq!(v["version"], "0.1.0");
        assert_eq!((v["wire"].as_u64(), v["min_wire"].as_u64()), (Some(26), Some(26)));
        assert_eq!(v["update"]["status"], "unknown");
        assert!(legacy_status("", "{}").is_err());
        assert!(parse_status("{\"wire\":1}").is_err() && parse_status("[]").is_err());
        assert!(parse_status("{\"version\":\"1\"}").is_ok());
    }

    #[test]
    fn update_and_restart_need_a_trusted_remote_and_only_a_64_is_unsupported() {
        let dir = crate::testutil::tmp();
        let a = Adapter::from_config("far", &remote(&fake(&dir, 2), false)).unwrap();
        let e = a.update(&UpdateOpts::default(), None, &mut |_| {}).unwrap_err().to_string();
        assert!(e.contains("not trusted to update mu"), "{e}");
        let (out, r) = a.restart(&RestartOpts { which: Which::All, wait: None }, None);
        assert!(out.is_empty() && r.unwrap_err().to_string().contains("not trusted"));
        // The fake adapter answers an unknown verb with exit 3.
        let t = Adapter::from_config("far", &remote(&fake(&dir, 2), true)).unwrap();
        let e = t.update(&UpdateOpts::default(), None, &mut |_| {}).unwrap_err();
        assert!(e.downcast_ref::<Unsupported>().is_none() && e.to_string().contains("first problem"), "{e}");
    }

    #[test]
    fn every_verb_runs_with_the_env() {
        let dir = crate::testutil::tmp();
        let a = Adapter::from_config("cluster", &remote(&fake(&dir, 2), true)).unwrap();
        assert_eq!(a.version(None).unwrap(), 2);
        let mut seen = Vec::new();
        let start = StartAgent {
            resume: Some("old".into()),
            dir: Some("/w".into()),
            model: Some("p/m".into()),
            ..Default::default()
        };
        assert_eq!(a.start(&Start::Agent(start), &mut |p| seen.push(p.to_string())).unwrap(), "abc123");
        assert_eq!(seen, ["scheduling", "starting"]);
        let with_repo =
            StartAgent { dir: Some("/work/r".into()), bundle: Some("/r.bundle".into()), ..Default::default() };
        a.start(&Start::Agent(with_repo), &mut |_| {}).unwrap();
        let w = Start::Worker { launch: "L".into(), bundle: "/b.bundle".into(), dir: "/d".into() };
        a.start(&w, &mut |_| {}).unwrap();
        let agents = a.list(None).unwrap();
        assert_eq!(agents.len(), 2);
        assert_eq!(
            agents[0],
            AgentInfo {
                id: "abc123".into(),
                cwd: "/w".into(),
                started: 100,
                title: None,
                client: Some(ClientInfo { host: "h".into(), since: 150, ..Default::default() }),
                clients: None,
                waiting: true,
                locked: false,
                running: true,
                kind: String::new(),
                version: Some("0.9.0".into()),
                stale: true,
            }
        );
        assert_eq!(agents[1].id, "def456");
        let mut fetched = Vec::new();
        a.fetch("abc123", &mut fetched).unwrap();
        assert_eq!(fetched, b"BUNDLE");
        a.stop("abc123", None).unwrap();
        let mut child = a.connect("abc123").unwrap();
        child.stdin.take().unwrap().write_all(b"hello\n").unwrap();
        let mut echoed = String::new();
        child.stdout.take().unwrap().read_to_string(&mut echoed).unwrap();
        child.wait().unwrap();
        assert_eq!(echoed, "hello\n");
        a.forward("abc123", 3000, 4001, Some(Duration::from_secs(30))).unwrap();
        a.unforward("abc123", 3000, 4001, Some(Duration::from_secs(30))).unwrap();
        let mut read = Vec::new();
        a.read("abc123", "/x/y", &mut read).unwrap();
        assert_eq!(read, b"FILE:/x/y");
        a.write("abc123", "/x/z", &mut &b"payload"[..]).unwrap();
        assert_eq!(std::fs::read(dir.join("wrote")).unwrap(), b"payload");

        let settings = r#"{"namespace":"ns"}"#;
        let want = [
            "version",
            "start --kind agent --resume old --dir /w --model p/m",
            "start --kind agent --bundle /r.bundle --dir /work/r",
            "start --kind worker --launch L --bundle /b.bundle --dir /d",
            "list",
            "fetch abc123",
            "stop abc123",
            "connect abc123",
            "version",
            "forward abc123 3000 4001",
            "version",
            "unforward abc123 3000 4001",
            "version",
            "read abc123 /x/y",
            "version",
            "write abc123 /x/z",
        ];
        let got = log(&dir);
        assert_eq!(got.len(), want.len(), "{got:?}");
        for (line, args) in got.iter().zip(want) {
            assert_eq!(line, &format!("cluster|{settings}|1|{args}"));
        }
    }

    #[test]
    fn cancel_and_notify_reach_the_adapter_with_the_id_and_the_text() {
        let dir = crate::testutil::tmp();
        let a = Adapter::from_config("cluster", &remote(&fake(&dir, 2), true)).unwrap();
        a.cancel("abc123", Some(Duration::from_secs(30))).unwrap();
        let line = a.notify("abc123", "hello there", Some(Duration::from_secs(30))).unwrap();
        assert_eq!(line, "queued (x)");
        assert_eq!(std::fs::read_to_string(dir.join("notified")).unwrap(), "hello there\n");
        let settings = r#"{"namespace":"ns"}"#;
        assert_eq!(
            log(&dir),
            [format!("cluster|{settings}|1|cancel abc123"), format!("cluster|{settings}|1|notify abc123")]
        );
    }

    #[test]
    fn untrusted_is_zero_in_the_env() {
        let dir = crate::testutil::tmp();
        let a = Adapter::from_config("far", &remote(&fake(&dir, 1), false)).unwrap();
        a.list(None).unwrap();
        assert_eq!(log(&dir), [r#"far|{"namespace":"ns"}|0|list"#]);
    }

    #[test]
    fn a_main_agent_is_not_started_on_an_untrusted_remote() {
        let dir = crate::testutil::tmp();
        let a = Adapter::from_config("far", &remote(&fake(&dir, 1), false)).unwrap();
        let e = a.start(&Start::Agent(StartAgent::default()), &mut |_| {}).unwrap_err().to_string();
        assert_eq!(e, "remote far is not trusted to run a main agent (set trusted = true on a remote you control)");
        assert!(!dir.join("log").exists(), "the adapter was never called");
        let w = Start::Worker { launch: "L".into(), bundle: "/b".into(), dir: "/d".into() };
        a.start(&w, &mut |_| {}).unwrap();
    }

    #[test]
    fn exit_64_from_a_file_or_port_verb_means_not_supported() {
        let dir = crate::testutil::tmp();
        let path = dir.join("adapter");
        std::fs::write(&path, "#!/bin/sh\ncase \"$1\" in version) echo '{\"contract\":2}' ;; list) exit 64 ;; *) echo nope >&2; exit 64 ;; esac\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        let a = Adapter::from_config("x", &remote(&path, true)).unwrap();
        let e = a.forward("a", 1, 2, None).unwrap_err();
        assert!(e.downcast_ref::<Unsupported>().is_some_and(|u| u.0 == "nope"), "{e:#}");
        assert!(a.read("a", "/x", &mut Vec::new()).unwrap_err().downcast_ref::<Unsupported>().is_some());
        let e = a.list(None).unwrap_err();
        assert!(e.downcast_ref::<Unsupported>().is_none(), "only the file and port verbs may be unsupported");
    }

    #[test]
    fn the_adapter_is_told_the_contract_it_is_run_under() {
        let dir = crate::testutil::tmp();
        let path = dir.join("adapter");
        std::fs::write(&path, "#!/bin/sh\necho \"{\\\"contract\\\":$MU_REMOTE_CONTRACT}\"\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        let a = Adapter::from_config("x", &remote(&path, false)).unwrap();
        assert_eq!(a.version(None).unwrap(), CONTRACT);
    }

    #[test]
    fn another_contract_is_refused() {
        let dir = crate::testutil::tmp();
        let a = Adapter::from_config("x", &remote(&fake(&dir, 3), false)).unwrap();
        let e = a.version(None).unwrap_err().to_string();
        assert_eq!(e, "adapter `x` speaks contract 3; this mu-remote speaks 1 and 2");
    }

    #[test]
    fn file_and_port_verbs_need_trust_and_contract_two() {
        let dir = crate::testutil::tmp();
        let untrusted = Adapter::from_config("far", &remote(&fake(&dir, 2), false)).unwrap();
        let e = untrusted.read("a", "/x", &mut Vec::new()).unwrap_err().to_string();
        assert!(e.contains("not trusted"), "{e}");
        assert!(!dir.join("log").exists(), "the adapter was never called");
        let old = Adapter::from_config("old", &remote(&fake(&dir, 1), true)).unwrap();
        let errors = [
            old.forward("a", 1, 2, None).unwrap_err(),
            old.unforward("a", 1, 2, None).unwrap_err(),
            old.read("a", "/x", &mut Vec::new()).unwrap_err(),
            old.write("a", "/x", &mut &b""[..]).unwrap_err(),
        ];
        for e in errors {
            assert!(e.downcast_ref::<Unsupported>().is_some(), "{e:#}");
        }
        assert!(log(&dir).iter().all(|l| l.ends_with("|version")), "{:?}", log(&dir));
    }

    #[test]
    fn a_failed_write_reports_the_adapters_error() {
        let dir = crate::testutil::tmp();
        let p = dir.join("adapter");
        std::fs::write(&p, "#!/bin/sh\ncase \"$1\" in version) echo '{\"contract\":2}' ;; *) cat > /dev/null; echo 'exists' >&2; exit 1 ;; esac\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        let a = Adapter::from_config("x", &remote(&p, true)).unwrap();
        let e = a.write("a", "/x", &mut &b"data"[..]).unwrap_err().to_string();
        assert_eq!(e, "exists");
    }

    #[test]
    fn stderr_lines_are_the_error_and_progress_is_not() {
        let dir = crate::testutil::tmp();
        let p = fake(&dir, 1);
        let a = Adapter::from_config("x", &remote(&p, false)).unwrap();
        let cmd = a.command("bogus", &[], || unreachable!()).unwrap();
        let e = a.capture("bogus", cmd, None, &mut |_| {}).unwrap_err().to_string();
        assert_eq!(e, "first problem\nunknown verb bogus");
    }

    #[test]
    fn a_missing_program_and_a_timeout_are_errors() {
        let dir = crate::testutil::tmp();
        let missing = remote(&dir.join("nope"), false);
        let e = Adapter::from_config("x", &missing).unwrap().list(None).unwrap_err().to_string();
        assert!(e.contains("cannot run adapter"), "{e}");
        let slow = dir.join("slow");
        // `sleep` holds the output pipe: the call returns only once the whole group is killed.
        std::fs::write(&slow, "#!/bin/sh\nsleep 100000\n").unwrap();
        std::fs::set_permissions(&slow, std::fs::Permissions::from_mode(0o755)).unwrap();
        let e = Adapter::from_config("x", &remote(&slow, false))
            .unwrap()
            .list(Some(Duration::from_millis(300)))
            .unwrap_err();
        assert!(e.to_string().contains("timed out"), "{e}");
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

    fn fake_ssh(dir: &std::path::Path, body: &str) -> String {
        let log = dir.join("argv");
        let p = dir.join("ssh");
        std::fs::write(&p, format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\n{body}\n", log.display())).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p.to_string_lossy().into_owned()
    }

    fn devbox() -> Remote {
        Remote { adapter: "ssh".into(), host: Some("devbox".into()), ..Default::default() }
    }

    #[test]
    fn ssh_runs_mu_on_the_host_without_prompting() {
        let dir = crate::testutil::tmp();
        let ssh = fake_ssh(
            &dir,
            r#"for last; do :; done; case "$last" in *list*) echo '{"id":"z"}' ;; *) echo '{"session":"s9","socket":"/x"}' ;; esac"#,
        );
        let trusted = Remote { trusted: true, ..devbox() };
        let a = Adapter::from_config("devbox", &trusted).unwrap().with_ssh_program(&ssh);
        assert_eq!(a.version(None).unwrap(), 2);
        let argv = |dir: &std::path::Path| {
            std::fs::read_to_string(dir.join("argv")).unwrap().lines().map(str::to_string).collect::<Vec<_>>()
        };
        let ssh_argv = |remote: &str| crate::ssh::argv("devbox", remote);
        let s = StartAgent { dir: Some("/w x".into()), ..Default::default() };
        assert_eq!(a.start(&Start::Agent(s), &mut |_| {}).unwrap(), "s9");
        assert_eq!(argv(&dir), ssh_argv("cd '/w x' && mu agent --detach"));
        assert_eq!(a.list(None).unwrap()[0].id, "z");
        assert_eq!(argv(&dir), ssh_argv("mu agent list --json"));
        let mut c = a.connect("a'b").unwrap();
        c.wait().unwrap();
        assert_eq!(argv(&dir), ssh_argv(r"mu-remote bridge 'a'\''b'"));
        let opts = argv(&dir);
        assert!(opts.contains(&"BatchMode=yes".to_string()) && opts.contains(&"ControlMaster=auto".to_string()));
        a.forward("a", 3000, 4001, None).unwrap();
        let last = argv(&dir);
        assert_eq!(last[last.len() - 5..], ["-O", "forward", "-L", "127.0.0.1:4001:localhost:3000", "devbox"]);
        a.write("a", "/x y", &mut &b"data"[..]).unwrap();
        assert_eq!(argv(&dir), ssh_argv(&crate::ssh::write("/x y")));
        a.read("a", "/x y", &mut Vec::new()).unwrap();
        assert_eq!(argv(&dir), ssh_argv("cat -- '/x y'"));
        let w = Start::Worker { launch: "l".into(), bundle: "/b".into(), dir: "/d".into() };
        assert!(a.start(&w, &mut |_| {}).unwrap_err().to_string().contains("cannot run workers"));
    }

    #[test]
    fn ssh_unforward_does_not_spawn_when_its_budget_is_exhausted() {
        let dir = crate::testutil::tmp();
        let ssh = fake_ssh(&dir, "exit 1");
        let trusted = Remote { trusted: true, ..devbox() };
        let a = Adapter::from_config("devbox", &trusted).unwrap().with_ssh_program(&ssh);
        let err = a.unforward("a", 3000, 4001, Some(Duration::ZERO)).unwrap_err();
        assert!(err.to_string().contains("timed out"), "{err}");
        assert!(!dir.join("argv").exists(), "ssh ran after the timeout expired");
    }
    #[test]
    fn ssh_password_hosts_fail_with_an_agent_hint() {
        let dir = crate::testutil::tmp();
        let ssh = fake_ssh(&dir, "echo 'devbox: Permission denied (publickey,password).' >&2; exit 255");
        let a = Adapter::from_config("devbox", &devbox()).unwrap().with_ssh_program(&ssh);
        let e = a.list(None).unwrap_err().to_string();
        assert!(e.contains("Permission denied") && e.contains("ssh-agent"), "{e}");
    }
}
