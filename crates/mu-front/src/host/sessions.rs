//! Session lists and the jobs panel's sources (table rows "/resume, session picker" and "Jobs panel
//! and Sessions tab"): recent sessions, who owns one, the live sessions, a session file followed from
//! an offset, what sessions cost, and messages to or signals for another session.

use mu_base::live::{ClientInfo, LiveSession, id_of};
use mu_base::message::Message;
use mu_common::paths::Home;
use serde::{Deserialize, Serialize};
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub const RECENT_SESSIONS: &str = "recent_sessions";
pub const SESSION_OWNER: &str = "session_owner";
pub const SESSION_EXISTS: &str = "session_exists";
pub const LIVE_SESSIONS: &str = "live_sessions";
pub const TAIL_READ: &str = "tail_read";
pub const SESSION_COST: &str = "session_cost";
pub const TREE_COST: &str = "tree_cost";
pub const SEND_MESSAGE: &str = "send_message";
pub const STOP_SESSION: &str = "stop_session";
pub const TERMINATE_SESSION: &str = "terminate_session";
pub const REMOTE_ACTION: &str = "remote_action";
pub const NEW_AGENT: &str = "new_agent";
pub const REMOTE_MAINTAIN: &str = "remote_maintain";

/// The reply of `session_exists`: whether the file is there, and the `--profile` flag a resume hint needs.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Exists {
    pub exists: bool,
    pub profile_flag: String,
}

/// `live_sessions` arguments: sessions whose title the caller has (not read again), and paths to
/// canonicalise on the host.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LiveArgs {
    pub titled: Vec<PathBuf>,
    pub canon: Vec<PathBuf>,
}

/// One live session with what the Sessions tab shows of it, read on the host.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LiveRow {
    pub live: LiveSession,
    /// The spawning session's path, canonicalised.
    pub parent: Option<PathBuf>,
    /// When the session file was last written.
    pub modified: Option<SystemTime>,
    /// Its title, else its first prompt; `None` when the caller has it already or there is none.
    pub title: Option<String>,
    /// The machine it runs on, for a row that is not on this host.
    #[serde(default)]
    pub host: Option<String>,
    /// How to open a row that is not on this host, shown in the Sessions tab's status line.
    #[serde(default)]
    pub hint: Option<String>,
    /// A shell command that opens it: `mu --attach` runs it, as a take-over's nested client does.
    #[serde(default)]
    pub attach: Option<String>,
    /// A shell command line that becomes `MU_ATTACH_HELPER` for that attach.
    #[serde(default)]
    pub helper: Option<String>,
    /// The private key file passed as `--state-key` for that attach.
    #[serde(default)]
    pub state_key: Option<String>,
    /// The actions the row offers (`stop`, `cancel`, `notify`, in that order); their commands stay on the host.
    #[serde(default)]
    pub actions: Vec<String>,
}

impl LiveRow {
    /// `here` for a row of this host, else the machine's name.
    pub fn host_label(&self) -> &str {
        self.host.as_deref().unwrap_or("here")
    }

    /// The id commands take: what the source gave for a row of another machine (its file stem, whole),
    /// else the session id.
    pub fn agent_id(&self) -> String {
        match self.host {
            Some(_) => self.live.path.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
            None => id_of(&self.live.path),
        }
    }
}

/// What `mu --attach` is started with for a row of another machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachTarget {
    pub command: String,
    pub helper: Option<String>,
    pub state_key: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Live {
    pub rows: Vec<LiveRow>,
    /// Each of `LiveArgs::canon` with its canonical form.
    pub canon: Vec<(PathBuf, PathBuf)>,
    /// A line the tab shows under the list: worker results kept because nobody applied them.
    #[serde(default)]
    pub notice: Option<String>,
    /// The remotes the sources say can start an agent, sorted.
    #[serde(default)]
    pub targets: Vec<String>,
}

/// `tail_read` arguments: the session file, how far the caller has read it, and whether it was caught up.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TailArgs {
    pub path: PathBuf,
    pub offset: u64,
    pub caught_up: bool,
    /// False when only usage is wanted.
    pub messages: bool,
}

/// What was appended to a session file since `from`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TailDelta {
    /// The offset the read started from, as the caller sent it.
    pub from: u64,
    /// The file shrank: everything before is void and `messages` and the totals start from the top.
    pub reset: bool,
    pub messages: Vec<Message>,
    /// Where the next read starts.
    pub offset: u64,
    pub cost: f64,
    pub tokens: u64,
    /// Input tokens, including cache reads and writes, of the latest assistant message in this delta.
    /// None when the read saw no assistant message; independent of whether messages were requested.
    #[serde(default)]
    pub context: Option<u64>,
    pub caught_up: bool,
}

/// What the subagents of the root session have spent.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Spend {
    pub total: f64,
    pub costs: Vec<(PathBuf, f64)>,
}

/// A subagent this session started, as its jobs list knows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentRef {
    pub path: PathBuf,
    pub running: bool,
}

/// `tree_cost` arguments: the root session and the subagents it started.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TreeArgs {
    pub root: Option<PathBuf>,
    pub children: Vec<SubagentRef>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MessageArgs {
    pub session: PathBuf,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StopArgs {
    pub session: PathBuf,
    pub pid: u32,
    pub started: String,
    pub kind: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TerminateArgs {
    pub session: PathBuf,
    pub pid: u32,
    pub started: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RemoteActionArgs {
    pub host: String,
    pub id: String,
    pub action: String,
    pub text: Option<String>,
}

/// `new_agent` arguments: the remote, and the words typed after its name, which go to the source's command.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NewAgentArgs {
    pub remote: String,
    pub args: Vec<String>,
}

/// `remote_maintain` arguments: `verb` is `update` or `status`; `remote` the one it runs on (`None`: every remote
/// whose source offers the verb); `args` are appended to the source's command (`--json` is always added).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MaintainArgs {
    pub verb: String,
    pub remote: Option<String>,
    pub args: Vec<String>,
}

/// What `remote_maintain` answers for one remote: whether the command succeeded and its first line, rendered
/// as text (`describe_maintain`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MaintainResult {
    pub remote: String,
    pub ok: bool,
    pub text: String,
}

/// How long one session source may take.
pub const SOURCE_WAIT: Duration = Duration::from_secs(20);

/// How long one row action (stop, cancel, notify) may take.
pub const ACTION_WAIT: Duration = Duration::from_secs(60);

/// How long starting an agent may take (a pod may have to pull an image first).
pub const NEW_WAIT: Duration = Duration::from_secs(300);

/// How long updating a remote and restarting its agents may take.
pub const MAINTAIN_WAIT: Duration = Duration::from_secs(30 * 60);

/// A source row's commands for acting on it, as argument vectors run with no shell.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Actions {
    stop: Option<Vec<String>>,
    cancel: Option<Vec<String>>,
    notify: Option<Vec<String>>,
}

impl Actions {
    pub fn names(&self) -> Vec<String> {
        [("stop", &self.stop), ("cancel", &self.cancel), ("notify", &self.notify)]
            .into_iter()
            .filter(|(_, a)| a.is_some())
            .map(|(n, _)| n.to_string())
            .collect()
    }

    pub fn argv(&self, action: &str) -> Option<&Vec<String>> {
        match action {
            "stop" => self.stop.as_ref(),
            "cancel" => self.cancel.as_ref(),
            "notify" => self.notify.as_ref(),
            _ => None,
        }
    }
}

/// A command a source gives, as an argument vector (each word quoted for `sh`; preferred) or as a shell
/// line that is run as written.
#[derive(Deserialize)]
#[serde(untagged)]
enum Words {
    Line(String),
    Argv(Vec<String>),
}

impl Words {
    /// The shell line, or `None` for a blank one or an empty argument vector.
    fn line(self) -> Option<String> {
        let line = match self {
            Words::Line(l) => l,
            Words::Argv(v) => v.iter().map(|w| mu_common::text::sh_quote(w)).collect::<Vec<_>>().join(" "),
        };
        (!line.trim().is_empty()).then_some(line)
    }
}

/// An array of strings with a non-blank first word; anything else is no command, and not a bad row.
fn argv_or_none<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Vec<String>>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value::<Vec<String>>(v).ok().filter(|a| a.first().is_some_and(|w| !w.trim().is_empty())))
}

/// What a session source prints, a line per agent: the shape of `mu agent list --json`, plus where it
/// runs and how to open it.
#[derive(Deserialize)]
pub struct SourceRow {
    id: String,
    #[serde(default)]
    cwd: String,
    #[serde(default)]
    started: i64,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    client: Option<ClientInfo>,
    /// `None` means unknown; an empty array reports no connections.
    #[serde(default)]
    clients: Option<Vec<ClientInfo>>,
    #[serde(default)]
    waiting: bool,
    #[serde(default)]
    locked: bool,
    /// A turn runs: the row reads as running, not idle.
    #[serde(default)]
    running: bool,
    #[serde(default)]
    host: Option<String>,
    #[serde(default)]
    hint: Option<String>,
    #[serde(default)]
    attach: Option<Words>,
    #[serde(default)]
    helper: Option<Words>,
    #[serde(default)]
    state_key: Option<String>,
    #[serde(default, deserialize_with = "argv_or_none")]
    stop: Option<Vec<String>>,
    #[serde(default, deserialize_with = "argv_or_none")]
    cancel: Option<Vec<String>>,
    #[serde(default, deserialize_with = "argv_or_none")]
    notify: Option<Vec<String>>,
}

/// A line of a source that says agents can be started on a remote: no `id`, a `remote` and a `new` command.
#[derive(Deserialize)]
struct SourceTarget {
    remote: String,
    #[serde(default, deserialize_with = "argv_or_none")]
    new: Option<Vec<String>>,
    #[serde(default, deserialize_with = "argv_or_none")]
    update: Option<Vec<String>>,
    #[serde(default, deserialize_with = "argv_or_none")]
    status: Option<Vec<String>>,
    #[serde(default)]
    stale_agents: usize,
}

/// A remote's commands for keeping `mu` there up to date, from its target line, and how many of its agents run an
/// older build.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Maintain {
    pub update: Option<Vec<String>>,
    pub status: Option<Vec<String>>,
    pub stale_agents: usize,
}

impl Maintain {
    fn argv(&self, verb: &str) -> Option<&Vec<String>> {
        match verb {
            "update" => self.update.as_ref(),
            "status" => self.status.as_ref(),
            _ => None,
        }
    }
}

impl SourceRow {
    /// The list row and its actions. A row with no host of its own is the source's.
    pub fn row(self, source: &str) -> (LiveRow, Actions) {
        let host = self.host.filter(|h| !h.trim().is_empty()).unwrap_or_else(|| source.to_string());
        let started = jiff::Timestamp::from_second(self.started).map(|t| t.to_string()).unwrap_or_default();
        let actions = Actions { stop: self.stop, cancel: self.cancel, notify: self.notify };
        let row = LiveRow {
            live: LiveSession {
                path: Path::new("remote").join(&host).join(format!("{}.jsonl", self.id)),
                pid: 0,
                print_run: false,
                inbox: false,
                started,
                kind: Some("agent".into()),
                agent: None,
                cwd: Some(self.cwd.into()),
                parent: None,
                abort: false,
                waiting: self.waiting,
                locked: self.locked,
                client: self.client,
                clients: self.clients.unwrap_or_default(),
                running: self.running,
            },
            parent: None,
            modified: None,
            title: self.title,
            host: Some(host),
            hint: self.hint,
            attach: self.attach.and_then(Words::line),
            helper: self.helper.and_then(Words::line),
            state_key: self.state_key.filter(|k| !k.trim().is_empty()),
            actions: actions.names(),
        };
        (row, actions)
    }
}

#[derive(Default)]
struct SourceListing {
    rows: Vec<(LiveRow, Actions, bool)>,
    complete_hosts: HashSet<String>,
    failed_hosts: HashSet<String>,
}

fn source_listing(source: &str, out: &str) -> SourceListing {
    let mut listing = SourceListing::default();
    let mut rejected = false;
    for line in out.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if line.starts_with('{')
            && let Ok(row) = serde_json::from_str::<SourceRow>(line)
        {
            let listed = row.clients.is_some();
            let (row, actions) = row.row(source);
            listing.rows.push((row, actions, listed));
        } else if let Ok(v) = serde_json::from_str::<serde_json::Value>(line)
            && v.get("id").is_none()
            && let Some(remote) = v.get("remote")
        {
            if let Some(host) = remote.as_str().filter(|host| !host.trim().is_empty()) {
                if v.get("list_complete").and_then(serde_json::Value::as_bool) == Some(true) {
                    listing.complete_hosts.insert(host.to_string());
                } else if v.get("list_failed").and_then(serde_json::Value::as_bool) == Some(true) {
                    listing.failed_hosts.insert(host.to_string());
                }
            }
        } else {
            rejected = true;
        }
    }
    // A skipped record could be an agent covered by any marker from this source.
    if rejected {
        listing.complete_hosts.clear();
    }
    listing
}

/// The remotes a source's output says can start an agent, with the command that does.
fn source_targets(out: &str) -> Vec<(String, Vec<String>)> {
    out.lines()
        .filter_map(|l| {
            let v: serde_json::Value = serde_json::from_str(l).ok()?;
            if v.get("id").is_some() {
                return None;
            }
            let t: SourceTarget = serde_json::from_value(v).ok()?;
            let name = t.remote.trim().to_string();
            (!name.is_empty()).then_some(())?;
            Some((name, t.new?))
        })
        .collect()
}

/// The remotes a source's output offers `update` or `status` for.
fn source_maintain(out: &str) -> Vec<(String, Maintain)> {
    out.lines()
        .filter_map(|l| {
            let v: serde_json::Value = serde_json::from_str(l).ok()?;
            if v.get("id").is_some() {
                return None;
            }
            let t: SourceTarget = serde_json::from_value(v).ok()?;
            let name = t.remote.trim().to_string();
            (!name.is_empty() && (t.update.is_some() || t.status.is_some()))
                .then_some((name, Maintain { update: t.update, status: t.status, stale_agents: t.stale_agents }))
        })
        .collect()
}

fn source_hosts(out: &str) -> Vec<(String, String)> {
    out.lines()
        .filter_map(|line| {
            let v: serde_json::Value = serde_json::from_str(line).ok()?;
            if v.get("id").is_some() {
                return None;
            }
            let name = v.get("remote")?.as_str()?.trim();
            (!name.is_empty()).then_some(())?;
            let host = Words::deserialize(v.get("host")?).ok()?;
            Some((name.into(), host.line()?))
        })
        .collect()
}

/// The combined connection evidence of the source rows for one agent.
#[derive(Clone, Debug)]
pub struct ClientEvidence {
    ids: HashSet<String>,
    complete: bool,
}

impl ClientEvidence {
    fn of(row: &LiveRow, listed: bool) -> Self {
        let mut evidence = Self { ids: HashSet::new(), complete: listed };
        for client in &row.live.clients {
            match client.client_id.as_deref() {
                Some(id) if !id.is_empty() => {
                    evidence.ids.insert(id.to_string());
                }
                _ => evidence.complete = false,
            }
        }
        if let Some(client) = &row.live.client {
            match client.client_id.as_deref() {
                Some(id) if !id.is_empty() => {
                    // A complete list includes the controller as well as observers.
                    evidence.complete &= !evidence.ids.insert(id.to_string());
                }
                _ => evidence.complete = false,
            }
        }
        evidence
    }

    fn merge(&mut self, other: Self) {
        // Missing IDs are negative evidence only when every row supplies the same complete set.
        self.complete &= other.complete && self.ids == other.ids;
        self.ids.extend(other.ids);
    }

    /// Whether this exact ID was reported, or can reliably be ruled out.
    pub fn contains(&self, id: &str) -> Option<bool> {
        if self.ids.contains(id) { Some(true) } else { self.complete.then_some(false) }
    }
}

#[derive(Default)]
pub struct Remote {
    pub rows: Vec<LiveRow>,
    pub actions: HashMap<(String, String), Actions>,
    pub targets: HashMap<String, Vec<String>>,
    pub maintain: HashMap<String, Maintain>,
    /// Session-independent host streams advertised by a source.
    pub host_commands: HashMap<String, String>,
    /// Connection evidence from all rows for each (host, id).
    pub client_evidence: HashMap<(String, String), ClientEvidence>,
    /// Remotes whose complete listing was explicitly marked this poll.
    pub complete_hosts: HashSet<String>,
    /// Per-command results. A failed command maps to `None`; an empty successful listing has an empty range.
    pub sources: HashMap<Vec<String>, Option<SourcePoll>>,
}

pub struct SourcePoll {
    /// This source's slice of `Remote::rows`.
    pub rows: Range<usize>,
    /// Hosts for which this source reported failure without a complete listing.
    pub failed_hosts: HashSet<String>,
}

/// Runs every source at once and collects what they print. A source that fails or is slow adds none.
pub async fn remote_rows(home: &Home, sources: &[Vec<String>]) -> Remote {
    let mut runs = tokio::task::JoinSet::new();
    for argv in sources.iter().filter(|s| !s.is_empty()).cloned() {
        let home = home.clone();
        runs.spawn(async move {
            let mut cmd = home.tokio_command(&argv[0]);
            cmd.args(&argv[1..]).env(mu_base::contracts::SOURCES_ENV, mu_base::contracts::SOURCES.to_string());
            let out = mu_base::process::run_capture(cmd, SOURCE_WAIT).await;
            (argv, out)
        });
    }
    let mut remote = Remote::default();
    while let Some(done) = runs.join_next().await {
        let Ok((argv, out)) = done else { continue };
        let Some(out) = out else {
            remote.sources.insert(argv, None);
            continue;
        };
        let mut listing = source_listing(&argv[0], &out);
        listing.failed_hosts.retain(|host| !listing.complete_hosts.contains(host));
        remote.host_commands.extend(source_hosts(&out));
        remote.maintain.extend(source_maintain(&out));
        remote.complete_hosts.extend(listing.complete_hosts);
        let start = remote.rows.len();
        for (row, a, listed) in listing.rows {
            if let Some(host) = &row.host {
                let id = row.live.path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                let key = (host.clone(), id);
                let evidence = ClientEvidence::of(&row, listed);
                match remote.client_evidence.entry(key.clone()) {
                    Entry::Occupied(mut entry) => entry.get_mut().merge(evidence),
                    Entry::Vacant(entry) => {
                        entry.insert(evidence);
                    }
                }
                remote.actions.insert(key, a);
            }
            remote.rows.push(row);
        }
        let poll = SourcePoll { rows: start..remote.rows.len(), failed_hosts: listing.failed_hosts };
        remote.sources.insert(argv, Some(poll));
        remote.targets.extend(source_targets(&out));
    }
    remote
}

/// Runs a row action's command in `dir` (else mu's own); `stdin` is fed to it (else it reads nothing). Ok is
/// the first line it prints, Err the first line it complains with.
pub async fn run_action(
    home: &Home,
    argv: &[String],
    stdin: Option<String>,
    dir: Option<&Path>,
    wait: Duration,
) -> Result<String, String> {
    let ran = run_command(home, argv, stdin, dir, wait).await?;
    if ran.ok { Ok(ran.stdout.unwrap_or_else(|| "done".into())) } else { Err(ran.error()) }
}

/// How a command ended: whether it succeeded, and the first line of each stream.
struct Ran {
    ok: bool,
    status: std::process::ExitStatus,
    stdout: Option<String>,
    stderr: Option<String>,
}

impl Ran {
    fn error(&self) -> String {
        self.stderr.clone().unwrap_or_else(|| format!("exited with {}", self.status))
    }
}

async fn run_command(
    home: &Home,
    argv: &[String],
    stdin: Option<String>,
    dir: Option<&Path>,
    wait: Duration,
) -> Result<Ran, String> {
    use std::process::Stdio;
    use tokio::io::AsyncWriteExt;
    let mut cmd = home.tokio_command(&argv[0]);
    if let Some(dir) = dir {
        cmd.current_dir(dir);
    }
    cmd.args(&argv[1..])
        .env(mu_base::contracts::SOURCES_ENV, mu_base::contracts::SOURCES.to_string())
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    let mut child = cmd.spawn().map_err(|e| format!("{}: {e}", argv[0]))?;
    let pgid = child.id().map_or(0, |p| p as i32);
    if let (Some(text), Some(mut si)) = (stdin, child.stdin.take()) {
        let _ = si.write_all(format!("{text}\n").as_bytes()).await;
    }
    let first = |b: &[u8]| String::from_utf8_lossy(b).lines().map(str::trim).find(|l| !l.is_empty()).map(String::from);
    match tokio::time::timeout(wait, child.wait_with_output()).await {
        Ok(Ok(out)) => Ok(Ran {
            ok: out.status.success(),
            status: out.status,
            stdout: first(&out.stdout),
            stderr: first(&out.stderr),
        }),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => {
            mu_base::process::kill_group(pgid, libc::SIGKILL);
            Err(format!("{} did not finish in {wait:?}", argv[0]))
        }
    }
}

/// The line a `mu-remote update --json` or `status --json` printed, as one line of text; anything else as is.
pub fn describe_maintain(verb: &str, line: &str) -> String {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { return line.to_string() };
    let remote = v["remote"].as_str().unwrap_or("this machine");
    if verb == "status" {
        if let Some(e) = v["error"].as_str() {
            return format!("{remote}: {e}");
        }
        let wire = match (v["min_wire"].as_u64(), v["wire"].as_u64()) {
            (Some(lo), Some(hi)) if lo != hi => format!("{lo}..={hi}"),
            (_, Some(hi)) => hi.to_string(),
            _ => "?".into(),
        };
        let release = match v["update"]["status"].as_str() {
            Some("available") => format!("newer release {}", v["update"]["tag"].as_str().unwrap_or("")),
            Some("up_to_date") => "up to date".into(),
            Some(s) => s.replace('_', " "),
            None => "release unknown".into(),
        };
        let behind = |key: &str, what: &str| -> Vec<String> {
            v[key]
                .as_object()
                .into_iter()
                .flatten()
                .filter(|(_, t)| t["stale"].as_bool().unwrap_or(false))
                .map(|(n, _)| format!("{n} {what}"))
                .collect()
        };
        let mut parts = vec![format!("mu {} (wire {wire})", v["version"].as_str().unwrap_or("?")), release];
        parts.extend(behind("upstream", "behind its pin"));
        parts.extend(behind("gateway", "gateway stale"));
        if let (Some(n), Some(s)) = (v["agents"].as_u64(), v["stale_agents"].as_u64()) {
            parts.push(format!("{s} of {n} agent{} on an older build", if n == 1 { "" } else { "s" }));
        }
        return format!("{remote}: {}", parts.join(", "));
    }
    let mut s = format!("{remote}: {}", v["status"].as_str().unwrap_or("?").replace('_', " "));
    match (v["from"].as_str(), v["to"].as_str()) {
        (Some(f), Some(t)) => s.push_str(&format!(" {f} -> {t}")),
        (None, Some(t)) => s.push_str(&format!(" ({t})")),
        _ => {}
    }
    let r = &v["restart"];
    if r.is_object() {
        let n = r["restarted"].as_u64().unwrap_or(0);
        s.push_str(&format!("; restarted {n} agent{}", if n == 1 { "" } else { "s" }));
        if let Some(n) = r["skipped_waiting"].as_u64().filter(|&n| n > 0) {
            s.push_str(&format!(", {n} waiting for an answer (left paused)"));
        }
        if let Some(n) = r["failed"].as_u64().filter(|&n| n > 0) {
            s.push_str(&format!(", {n} failed"));
        }
    }
    if let Some(why) = v["reason"].as_str() {
        s.push_str(&format!(": {why}"));
    }
    s
}

/// Runs the `update` or `status` command of remote `a.remote` (every remote that offers it, in parallel, for
/// `None`) with `a.args` and `--json` appended, and describes what each printed.
pub async fn maintain(
    home: &Home,
    known: HashMap<String, Maintain>,
    a: MaintainArgs,
) -> Result<Vec<MaintainResult>, String> {
    let mut names: Vec<String> = match &a.remote {
        Some(r) => vec![r.clone()],
        None => known.iter().filter(|(_, m)| m.argv(&a.verb).is_some()).map(|(n, _)| n.clone()).collect(),
    };
    names.sort();
    if names.is_empty() {
        return Err(format!("no remote offers `{}`; the list may be out of date", a.verb));
    }
    let mut runs = tokio::task::JoinSet::new();
    for name in names {
        let argv = known.get(&name).and_then(|m| m.argv(&a.verb)).cloned();
        let (verb, args) = (a.verb.clone(), a.args.clone());
        let home = home.clone();
        runs.spawn(async move {
            let Some(mut argv) = argv else {
                let text = format!("{name} offers no `{verb}`; the list may be out of date");
                return MaintainResult { remote: name, ok: false, text };
            };
            argv.extend(args);
            if !argv.iter().any(|w| w == "--json") {
                argv.push("--json".into());
            }
            let (ok, text) = match run_command(&home, &argv, None, None, MAINTAIN_WAIT).await {
                Ok(ran) => (ran.ok, ran.stdout.as_deref().map_or_else(|| ran.error(), |l| describe_maintain(&verb, l))),
                Err(e) => (false, e),
            };
            MaintainResult { remote: name, ok, text }
        });
    }
    let mut out = Vec::new();
    while let Some(done) = runs.join_next().await {
        out.extend(done.ok());
    }
    out.sort_by(|x, y| x.remote.cmp(&y.remote));
    Ok(out)
}

/// Starts an agent on remote `a.remote` with the source's `new` command `argv` (run in `cwd`, with `a.args`
/// appended). The first line it prints is a source row for the new agent: the row comes back with the
/// commands for acting on it.
pub async fn start_on_remote(
    home: &Home,
    argv: Option<Vec<String>>,
    a: NewAgentArgs,
    cwd: &Path,
) -> Result<(LiveRow, Actions), String> {
    let Some(mut argv) = argv else {
        return Err(format!("{} does not offer to start agents; the list may be out of date", a.remote));
    };
    argv.extend(a.args);
    let line = run_action(home, &argv, None, Some(cwd), NEW_WAIT).await?;
    let row =
        serde_json::from_str::<SourceRow>(&line).map_err(|_| format!("{} printed no agent row: {line}", argv[0]))?;
    Ok(row.row(&a.remote))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home() -> Home {
        Home::from_env()
    }

    /// A script in `dir`, run with `sh`.
    fn script(dir: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let s = dir.join("act.sh");
        std::fs::write(&s, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&s, std::fs::Permissions::from_mode(0o755)).unwrap();
        s
    }

    #[test]
    fn a_session_source_line_becomes_a_remote_row_and_a_stray_line_is_skipped() {
        let out = concat!(
            "{\"id\":\"abc\",\"cwd\":\"/w\",\"started\":1700000000,\"title\":\"t\",\"waiting\":true,\"running\":true,",
            "\"client\":{\"host\":\"laptop\",\"since\":5},\"host\":\"far\",\"hint\":\"open with X\",\"attach\":\"x abc\"}\n",
            "not json\n",
            "{\"id\":\"def\"}\n",
        );
        let rows: Vec<LiveRow> = source_listing("prog", out).rows.into_iter().map(|r| r.0).collect();
        assert_eq!(rows.len(), 2);
        let first = &rows[0];
        assert_eq!(first.host.as_deref(), Some("far"));
        assert_eq!((first.hint.as_deref(), first.attach.as_deref()), (Some("open with X"), Some("x abc")));
        assert!(first.live.waiting && first.live.client.as_ref().is_some_and(|c| c.host == "laptop"));
        assert!(first.live.running && !rows[1].live.running, "a source says whether a turn runs");
        assert_eq!(first.title.as_deref(), Some("t"));
        assert_eq!(rows[1].host.as_deref(), Some("prog"), "a row with no host names the source");
        assert!(rows[1].attach.is_none());
    }

    #[test]
    fn a_row_says_whether_its_source_listed_the_connections() {
        let out = concat!(
            "{\"id\":\"a\",\"clients\":[{\"host\":\"laptop\",\"since\":5,\"observer\":true}]}\n",
            "{\"id\":\"b\",\"clients\":[]}\n",
            "{\"id\":\"c\"}\n",
        );
        let rows = source_listing("prog", out).rows;
        let listed: Vec<bool> = rows.iter().map(|r| r.2).collect();
        assert_eq!(listed, [true, true, false], "an empty list is a listing; a missing one is not");
        assert!(rows[0].0.live.clients[0].observer && rows[0].0.live.clients[0].host == "laptop");
    }

    fn printing_source(out: &str) -> Vec<String> {
        vec!["/usr/bin/printf".into(), "%s\n".into(), out.into()]
    }

    #[tokio::test]
    async fn only_an_explicit_marker_from_a_successful_source_counts_as_a_complete_host() {
        let out = r#"{"remote":"empty","new":["new"],"list_complete":true}
{"remote":"legacy","new":["new"]}
{"remote":"maintenance","status":["status"]}
{"host":"partial","id":"a"}
{"remote":"not-complete","list_complete":false}
{"remote":"not-a-boolean","list_complete":"true"}
{"remote":" ","list_complete":true}
{"remote":"not-a-marker","id":"b","list_complete":true}"#;
        let failing = r#"echo '{"remote":"failed","list_complete":true}'; exit 1"#;
        let sources = vec![printing_source(out), vec!["/bin/sh".into(), "-c".into(), failing.into()]];
        let found = remote_rows(&home(), &sources).await;
        assert_eq!(found.complete_hosts, HashSet::from(["empty".to_string()]));
        assert_eq!(found.rows.len(), 2);
        assert!(found.targets.contains_key("legacy"));
        assert!(found.maintain.contains_key("maintenance"));
    }

    #[tokio::test]
    async fn a_rejected_agent_row_cancels_only_its_sources_markers() {
        let bad = concat!(
            "{\"remote\":\"far\",\"new\":[\"new\"],\"list_complete\":true}\n",
            "{\"host\":\"far\",\"id\":\"bad\",\"clients\":[{\"host\":\"laptop\"}]}\n",
            "{\"host\":\"far\",\"id\":\"good\"}\n",
            "{\"remote\":\"also-far\",\"list_complete\":true}\n",
        );
        let clean = "{\"remote\":\"elsewhere\",\"list_complete\":true}\n \n";
        let found = remote_rows(&home(), &[printing_source(bad), printing_source(clean)]).await;
        assert_eq!(found.complete_hosts, HashSet::from(["elsewhere".to_string()]));
        assert_eq!(found.rows.len(), 1);
        assert_eq!(found.rows[0].agent_id(), "good");
        assert!(found.targets.contains_key("far"));
    }

    #[test]
    fn a_malformed_record_cannot_leave_a_source_marked_complete() {
        for malformed in
            [r#"{"host":"far","id":"truncated""#, r#"{"host":"far","id":null}"#, r#"{"host":"far","cwd":"/work"}"#]
        {
            let out = format!("{malformed}\n{{\"remote\":\"far\",\"list_complete\":true}}");
            assert!(source_listing("prog", &out).complete_hosts.is_empty(), "{malformed}");
        }
    }

    #[tokio::test]
    async fn duplicate_agent_rows_require_consistent_complete_identity_lists_to_rule_out_a_client() {
        let first = r#"{"host":"far","id":"partial","clients":[]}
{"host":"far","id":"conflict","clients":[]}
{"host":"far","id":"equal","clients":[{"host":"same","since":1,"client_id":"first"},{"host":"same","since":2,"client_id":"second"}]}
{"host":"far","id":"unidentified","clients":[]}
{"host":"far","id":"controller-only","clients":[{"host":"same","since":1,"client_id":"controller"}]}
{"host":"far","id":"empty","clients":[]}"#;
        let second = r#"{"host":"far","id":"partial","client":{"host":"same","since":1,"client_id":"controller"}}
{"host":"far","id":"conflict","clients":[{"host":"same","since":1,"client_id":"observer","observer":true}]}
{"host":"far","id":"equal","clients":[{"host":"same","since":2,"client_id":"second"},{"host":"same","since":1,"client_id":"first"}]}
{"host":"far","id":"unidentified","clients":[{"host":"same","since":1}]}
{"host":"far","id":"controller-only","client":{"host":"same","since":1,"client_id":"controller"},"clients":[]}
{"host":"far","id":"empty","clients":[]}"#;
        let found = remote_rows(&home(), &[printing_source(first), printing_source(second)]).await;
        let evidence = |id: &str| &found.client_evidence[&("far".into(), id.into())];
        assert_eq!(evidence("partial").contains("controller"), Some(true));
        assert_eq!(evidence("conflict").contains("observer"), Some(true));
        assert_eq!(evidence("equal").contains("second"), Some(true));
        assert_eq!(evidence("controller-only").contains("controller"), Some(true));
        for id in ["partial", "conflict", "unidentified", "controller-only"] {
            assert_eq!(evidence(id).contains("missing"), None, "{id}");
        }
        for id in ["equal", "empty"] {
            assert_eq!(evidence(id).contains("missing"), Some(false), "{id}");
        }
    }

    #[test]
    fn an_argv_attach_is_quoted_and_helper_and_state_key_reach_the_row() {
        let out = concat!(
            "{\"id\":\"a\",\"attach\":[\"/o pt/x\",\"a'b\"],\"helper\":[\"h\",\"1 2\"],\"state_key\":\"/k/id\"}\n",
            "{\"id\":\"b\",\"attach\":[],\"helper\":\"  \",\"state_key\":\" \"}\n",
            "{\"id\":\"c\",\"attach\":\"x $HOME\",\"helper\":\"h --flag\"}\n",
        );
        let rows: Vec<LiveRow> = source_listing("prog", out).rows.into_iter().map(|r| r.0).collect();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].attach.as_deref(), Some(r"'/o pt/x' 'a'\''b'"));
        assert_eq!(rows[0].helper.as_deref(), Some("'h' '1 2'"));
        assert_eq!(rows[0].state_key.as_deref(), Some("/k/id"));
        assert!(rows[1].attach.is_none() && rows[1].helper.is_none() && rows[1].state_key.is_none());
        assert_eq!((rows[2].attach.as_deref(), rows[2].helper.as_deref()), (Some("x $HOME"), Some("h --flag")));
    }

    #[test]
    fn a_row_lists_the_actions_it_offers_and_a_bad_command_drops_only_itself() {
        let out = concat!(
            "{\"id\":\"a\",\"stop\":[\"x\",\"stop\",\"a\"],\"cancel\":[\"x\",\"cancel\"],\"notify\":[\"x\",\"n\",\"-\"]}\n",
            "{\"id\":\"b\",\"stop\":[],\"cancel\":\"x\",\"notify\":[\" \"]}\n",
        );
        let rows = source_listing("prog", out).rows;
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0.actions, ["stop", "cancel", "notify"]);
        assert_eq!(rows[0].1.argv("cancel"), Some(&vec!["x".to_string(), "cancel".to_string()]));
        assert!(rows[1].0.actions.is_empty());
        assert_eq!(rows[1].1, Actions::default());
    }

    #[test]
    fn a_line_with_a_remote_and_a_new_command_and_no_id_is_a_target() {
        let out = concat!(
            "{\"remote\":\"far\",\"new\":[\"x\",\"new\",\"far\"]}\n",
            "{\"remote\":\"empty\",\"new\":[]}\n",
            "{\"remote\":\" \",\"new\":[\"x\"]}\n",
            "{\"remote\":\"bad\",\"new\":\"x new\"}\n",
            "{\"remote\":\"far2\"}\n",
            "{\"id\":\"a\",\"remote\":\"row\",\"new\":[\"x\"]}\n",
            "not json\n",
        );
        assert_eq!(source_targets(out), [("far".to_string(), vec!["x".to_string(), "new".into(), "far".into()])]);
        let rows = source_listing("prog", out).rows;
        assert_eq!(rows.len(), 1, "a target line is not a row");
        assert_eq!(rows[0].0.host.as_deref(), Some("prog"));
    }

    #[tokio::test]
    async fn a_new_agents_command_runs_in_the_given_directory_and_its_first_line_is_a_row() {
        let dir = mu_testutil::tmp();
        let d = dir.path();
        let s = script(
            d,
            "echo \"$@\" > \"$(dirname \"$0\")/args\"; pwd > \"$(dirname \"$0\")/cwd\"; \
             echo '{\"id\":\"n1\",\"host\":\"far\",\"attach\":[\"x\",\"n1\"],\"stop\":[\"x\",\"stop\",\"n1\"]}'",
        );
        let work = d.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let argv: Vec<String> =
            ["/bin/sh", &s.display().to_string(), "new", "far", "--model", "p/m"].map(String::from).into();
        let args = NewAgentArgs { remote: "far".into(), args: Vec::new() };
        let (row, actions) = start_on_remote(&home(), Some(argv), args, &work).await.unwrap();
        assert_eq!((row.host.as_deref(), row.attach.as_deref()), (Some("far"), Some("'x' 'n1'")));
        assert_eq!(actions.names(), ["stop"]);
        assert_eq!(std::fs::read_to_string(d.join("args")).unwrap(), "new far --model p/m\n");
        let cwd = std::fs::canonicalize(&work).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("cwd")).unwrap().trim(), cwd.display().to_string());
    }

    #[tokio::test]
    async fn maintain_runs_each_remotes_command_with_json_and_the_words_appended() {
        let dir = mu_testutil::tmp();
        let d = dir.path();
        let s = script(
            d,
            "echo \"$@\" >> \"$(dirname \"$0\")/args\"; \
             echo \"{\\\"remote\\\":\\\"$2\\\",\\\"status\\\":\\\"updated\\\",\\\"restart\\\":null}\"; [ \"$2\" != b ] || exit 1",
        );
        let cmd = |name: &str| Some(["/bin/sh", &s.display().to_string(), "update", name].map(String::from).into());
        let known: HashMap<String, Maintain> = ["b", "a"]
            .into_iter()
            .map(|n| (n.to_string(), Maintain { update: cmd(n), status: None, stale_agents: 0 }))
            .chain([("c".to_string(), Maintain { update: None, status: cmd("c"), stale_agents: 0 })])
            .collect();
        let all = MaintainArgs { verb: "update".into(), remote: None, args: vec!["--no-restart".into()] };
        let r = maintain(&home(), known.clone(), all).await.unwrap();
        let shown: Vec<_> = r.iter().map(|m| (m.remote.as_str(), m.ok, m.text.as_str())).collect();
        assert_eq!(shown, [("a", true, "a: updated"), ("b", false, "b: updated")]);
        let mut args: Vec<String> =
            std::fs::read_to_string(d.join("args")).unwrap().lines().map(String::from).collect();
        args.sort();
        assert_eq!(args, ["update a --no-restart --json", "update b --no-restart --json"]);
        let one = MaintainArgs { verb: "status".into(), remote: Some("a".into()), args: vec![] };
        let r = maintain(&home(), known.clone(), one).await.unwrap();
        assert!(!r[0].ok && r[0].text.contains("offers no `status`"), "{r:?}");
        let none = MaintainArgs { verb: "restart".into(), remote: None, args: vec![] };
        assert!(maintain(&home(), known, none).await.unwrap_err().contains("no remote offers"));
    }

    #[test]
    fn a_target_may_offer_update_and_status_commands() {
        let out = concat!(
            "{\"remote\":\"far\",\"new\":[\"x\",\"new\",\"far\"],\"update\":[\"x\",\"update\",\"far\"],",
            "\"status\":[\"x\",\"status\",\"far\",\"--json\"],\"stale_agents\":2}\n",
            "{\"remote\":\"old\",\"new\":[\"x\"]}\n",
            "{\"remote\":\"bad\",\"update\":\"x\"}\n",
        );
        let found = source_maintain(out);
        assert_eq!(found.len(), 1, "a remote that offers neither is not listed");
        assert_eq!(found[0].0, "far");
        assert_eq!(found[0].1.argv("update"), Some(&vec!["x".to_string(), "update".into(), "far".into()]));
        assert_eq!(found[0].1.argv("status").map(Vec::len), Some(4));
        assert_eq!(found[0].1.stale_agents, 2);
        assert_eq!(source_targets(out).len(), 2, "update and status do not change what `new` offers");
    }

    #[test]
    fn update_and_status_lines_read_as_one_line_of_text() {
        let up = r#"{"remote":"far","status":"updated","from":"1","to":"2","reason":null,"restart":{"restarted":2,"skipped_waiting":1,"failed":0,"agents":[]}}"#;
        assert_eq!(
            describe_maintain("update", up),
            "far: updated 1 -> 2; restarted 2 agents, 1 waiting for an answer (left paused)"
        );
        let failed = r#"{"remote":"far","status":"failed","from":null,"to":null,"reason":"no route","restart":null}"#;
        assert_eq!(describe_maintain("update", failed), "far: failed: no route");
        let st = r#"{"remote":"far","version":"1.2.3","wire":27,"min_wire":26,"update":{"status":"available","tag":"t1"},"upstream":{"omp":{"stale":true}},"gateway":null,"agents":3,"stale_agents":2}"#;
        assert_eq!(
            describe_maintain("status", st),
            "far: mu 1.2.3 (wire 26..=27), newer release t1, omp behind its pin, 2 of 3 agents on an older build"
        );
        assert_eq!(describe_maintain("status", r#"{"remote":"far","error":"no route"}"#), "far: no route");
        assert_eq!(describe_maintain("update", "plain text"), "plain text");
    }

    #[tokio::test]
    async fn starting_on_a_remote_without_a_target_or_a_row_says_why() {
        let dir = mu_testutil::tmp();
        let args = NewAgentArgs { remote: "far".into(), args: Vec::new() };
        let err = start_on_remote(&home(), None, args.clone(), dir.path()).await.unwrap_err();
        assert_eq!(err, "far does not offer to start agents; the list may be out of date");
        let s = script(dir.path(), "echo not a row");
        let argv = vec!["/bin/sh".to_string(), s.display().to_string()];
        let err = start_on_remote(&home(), Some(argv.clone()), args, dir.path()).await.unwrap_err();
        assert_eq!(err, "/bin/sh printed no agent row: not a row");
    }

    #[tokio::test]
    async fn an_action_gets_its_words_and_text_unchanged_and_reports_how_it_ended() {
        let dir = mu_testutil::tmp();
        let d = dir.path();
        let s = script(d, "d=$(dirname \"$0\"); echo \"$1|$2\" > \"$d/args\"; cat > \"$d/in\"; echo queued; echo more");
        let argv: Vec<String> = ["/bin/sh", &s.display().to_string(), "/o pt/x", "a b"].map(String::from).into();
        let line = run_action(&home(), &argv, Some("hello there".into()), None, ACTION_WAIT).await;
        assert_eq!(line, Ok("queued".to_string()));
        assert_eq!(std::fs::read_to_string(d.join("args")).unwrap(), "/o pt/x|a b\n");
        assert_eq!(std::fs::read_to_string(d.join("in")).unwrap(), "hello there\n");

        let bad_dir = d.join("bad");
        std::fs::create_dir_all(&bad_dir).unwrap();
        let bad = script(&bad_dir, "echo ' '; echo 'no such agent' >&2; echo again >&2; exit 3");
        let err = run_action(&home(), &["/bin/sh".into(), bad.display().to_string()], None, None, ACTION_WAIT).await;
        assert_eq!(err, Err("no such agent".to_string()));

        let slow_dir = d.join("slow");
        std::fs::create_dir_all(&slow_dir).unwrap();
        let slow = script(&slow_dir, "sleep 5");
        let t = std::time::Instant::now();
        let argv = ["/bin/sh".to_string(), slow.display().to_string()];
        let err = run_action(&home(), &argv, None, None, Duration::from_millis(200)).await.unwrap_err();
        assert!(err.contains("did not finish"), "{err}");
        assert!(t.elapsed() < Duration::from_secs(4));
    }
}
