//! Agent lifecycle over SSH: refresh, directory completion, start, resume, cancel, stop and restart. Everything
//! runs as one-shot commands (`mu agent …`) or one `mu host --stdio` exchange; nothing needs a terminal.

use std::future::Future;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use mu_base::wire::{
    AgentLine, ClientLine, Decoded, History, MIN_WIRE, Role, WIRE, decode_line, hello_range, negotiate_wire, to_line,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::time::timeout;

use crate::{Agent, Host, MobileClient, MobileError, Route, failed, gateway, ssh};

const CALL_TIMEOUT: Duration = Duration::from_secs(20);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(60);
/// Seconds `mu agent restart` waits for a busy turn before reporting failure.
const RESTART_WAIT: u32 = 30;
const REPLY_MAX_BYTES: u64 = 8 << 20;
const MAX_DIRS: usize = 5;
const MAX_ENDED: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct AgentStatus {
    pub id: String,
    pub title: String,
    pub cwd: String,
    /// Unix seconds; 0 when the host did not say.
    pub started: i64,
    /// `waiting` (a request needs an answer), `running` (a turn runs), `locked` or `idle`.
    pub state: String,
    /// The host name of the connection that controls the agent; empty when none does.
    pub controller: String,
    pub observers: u32,
    /// What the destination offers for this agent, from `cancel`, `restart` and `stop`.
    pub actions: Vec<String>,
    /// Why the agent cannot be opened; empty when it can.
    pub note: String,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct EndedSession {
    /// Session file on the host: pass to `resume_session`.
    pub path: String,
    pub id: String,
    pub title: String,
    pub cwd: String,
    /// Unix seconds.
    pub modified: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, uniffi::Record)]
pub struct Overview {
    pub agents: Vec<AgentStatus>,
    pub ended: Vec<EndedSession>,
    /// Directories whose history could not be read. The live list is complete when this is nonempty.
    pub warnings: Vec<String>,
}

#[derive(Deserialize)]
struct Peer {
    host: String,
    #[serde(default)]
    observer: bool,
}

#[derive(Deserialize)]
struct ListRow {
    id: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    cwd: String,
    #[serde(default)]
    started: i64,
    #[serde(default)]
    running: bool,
    #[serde(default)]
    waiting: bool,
    #[serde(default)]
    locked: bool,
    #[serde(default)]
    client: Option<Peer>,
    #[serde(default)]
    clients: Vec<Peer>,
}

pub(crate) fn parse_agents(text: &str) -> Result<Vec<AgentStatus>> {
    text.lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
        .map(|(n, line)| {
            let r: ListRow = serde_json::from_str(line).map_err(|e| {
                anyhow!("agent list row {} is unreadable ({e}); is mu on the host a compatible version?", n + 1)
            })?;
            let state = if r.locked {
                "locked"
            } else if r.waiting {
                "waiting"
            } else if r.running {
                "running"
            } else {
                "idle"
            };
            let actions = if matches!(state, "running" | "waiting") { vec!["cancel"] } else { Vec::new() };
            Ok(AgentStatus {
                actions: actions.into_iter().chain(["restart", "stop"]).map(String::from).collect(),
                note: String::new(),
                id: r.id,
                title: r.title.unwrap_or_default(),
                cwd: r.cwd,
                started: r.started,
                state: state.into(),
                controller: r.client.map(|c| c.host).unwrap_or_default(),
                observers: r.clients.iter().filter(|c| c.observer).count() as u32,
            })
        })
        .collect()
}

#[derive(Deserialize)]
struct Epoch {
    secs_since_epoch: i64,
}

#[derive(Deserialize)]
struct Recent {
    path: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    first_prompt: String,
    #[serde(default)]
    modified: Option<Epoch>,
    #[serde(default)]
    cwd: Option<String>,
}

/// The session id a session file name carries: `<timestamp>_<id>.jsonl`.
fn id_of(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    let stem = name.strip_suffix(".jsonl").unwrap_or(name);
    stem.rsplit_once('_').map_or(stem, |(_, id)| id).to_owned()
}

fn parse_recent(value: Value, dir: &str) -> Result<Vec<EndedSession>> {
    let rows: Vec<Recent> = serde_json::from_value(value).context("unreadable session history")?;
    Ok(rows
        .into_iter()
        .map(|r| EndedSession {
            id: id_of(&r.path),
            title: r.title.filter(|t| !t.trim().is_empty()).unwrap_or_else(|| first_line(&r.first_prompt)),
            cwd: r.cwd.unwrap_or_else(|| dir.to_owned()),
            modified: r.modified.map_or(0, |m| m.secs_since_epoch),
            path: r.path,
        })
        .collect())
}

fn first_line(s: &str) -> String {
    s.lines().find(|l| !l.trim().is_empty()).unwrap_or_default().trim().chars().take(120).collect()
}

/// Live agents plus the ended sessions that no live agent holds, newest first, once each.
pub(crate) fn merge(agents: Vec<AgentStatus>, mut ended: Vec<EndedSession>, warnings: Vec<String>) -> Overview {
    ended.retain(|s| !agents.iter().any(|a| a.id == s.id));
    ended.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.path.cmp(&b.path)));
    ended.dedup_by(|a, b| a.path == b.path);
    ended.truncate(MAX_ENDED);
    Overview { agents, ended, warnings }
}

/// Keeps the sessions in which every whitespace-separated word of `query` occurs (case-insensitively) in the id,
/// title or directory. An empty query keeps everything.
#[uniffi::export]
pub fn search_overview(overview: Overview, query: String) -> Overview {
    let terms: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let hit = |fields: &[&str]| {
        let hay = fields.join("\n").to_lowercase();
        terms.iter().all(|t| hay.contains(t))
    };
    Overview {
        agents: overview.agents.into_iter().filter(|a| hit(&[&a.id, &a.title, &a.cwd, &a.state])).collect(),
        ended: overview.ended.into_iter().filter(|s| hit(&[&s.id, &s.title, &s.cwd])).collect(),
        warnings: overview.warnings,
    }
}

/// `mu agent --detach` prints `{"id":ID}`.
fn parse_started(out: &str, cwd: &str) -> Result<Agent> {
    #[derive(Deserialize)]
    struct Printed {
        id: String,
    }
    let line = out.lines().find(|l| !l.trim().is_empty()).unwrap_or_default();
    let printed: Printed =
        serde_json::from_str(line).map_err(|e| anyhow!("mu agent --detach did not print an id ({e}): {line}"))?;
    ssh::check_id(&printed.id)?;
    Ok(Agent { id: printed.id, title: String::new(), cwd: cwd.to_owned() })
}

/// `mu agent restart ID --json` prints one `{id,status,reason}` row; only `restarted` is success.
fn parse_restart(out: &str) -> Result<()> {
    #[derive(Deserialize)]
    struct Row {
        status: String,
        #[serde(default)]
        reason: Option<String>,
    }
    let row = out
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(serde_json::from_str::<Row>)
        .next()
        .ok_or_else(|| anyhow!("mu agent restart printed nothing"))?
        .context("unreadable restart result")?;
    match row.status.as_str() {
        "restarted" => Ok(()),
        "skipped_waiting" => bail!("the agent waits for an answer; answer it first"),
        status => bail!("restart {status}: {}", row.reason.unwrap_or_default()),
    }
}

/// What a `complete_dirs` query for the typed text is: a bare name is relative to the home directory.
fn dir_query(typed: &str) -> String {
    let t = typed.trim();
    if t.is_empty() || t == "~" {
        "~/".into()
    } else if t.starts_with('/') || t.starts_with('~') {
        t.into()
    } else {
        format!("~/{t}")
    }
}

/// One `mu host --stdio` call on a fresh connection. The host process starts in the login directory.
pub(crate) async fn host_call(host: &Host, call: &str, args: Value) -> Result<Value> {
    host_call_in(host, None, call, args).await
}

async fn host_call_in(host: &Host, cwd: Option<&str>, call: &str, args: Value) -> Result<Value> {
    let mut answers = host_calls(host, cwd, vec![(call.to_owned(), args)]).await?;
    Ok(answers.remove(0))
}

/// Several calls in order on one `mu host --stdio` process: the host remembers what an earlier call listed.
pub(crate) async fn host_calls(host: &Host, cwd: Option<&str>, calls: Vec<(String, Value)>) -> Result<Vec<Value>> {
    let name = calls.first().map(|c| c.0.clone()).unwrap_or_default();
    timeout(CALL_TIMEOUT * calls.len().max(1) as u32, async {
        let connection = host.connect().await?;
        let stream = connection.host_stream(&host.profile, cwd).await?;
        exchange_many(stream, Via::Host, calls).await
    })
    .await
    .map_err(|_| anyhow!("{name} timed out after {}s", CALL_TIMEOUT.as_secs()))?
}

/// Several calls in order on one `mu host --stdio --sources` process, which also runs the host's session sources.
pub(crate) async fn gateway_calls(host: &Host, calls: Vec<(String, Value)>) -> Result<Vec<Value>> {
    timeout(Duration::from_secs(60), async {
        let connection = host.connect().await?;
        gateway_calls_on(&connection, &host.profile, calls).await
    })
    .await
    .map_err(|_| anyhow!("the gateway's session sources did not answer in time"))?
}

/// `gateway_calls` on a connection that is already open.
pub(crate) async fn gateway_calls_on(
    connection: &ssh::Connection,
    profile: &str,
    calls: Vec<(String, Value)>,
) -> Result<Vec<Value>> {
    let stream = connection.gateway_stream(profile).await?;
    exchange_many(stream, Via::Host, calls).await.map_err(|e| {
        if format!("{e:#}").contains("closed the connection before answering") {
            e.context("the SSH host's mu may be too old to act as a gateway (it needs `mu host --stdio --sources`)")
        } else {
            e
        }
    })
}

/// One host call answered by the agent an attach `command` reaches: the agent's machine, not the SSH host.
pub(crate) async fn observer_call(host: &Host, command: &str, call: &str, args: Value) -> Result<Value> {
    timeout(CALL_TIMEOUT, async {
        let connection = host.connect().await?;
        let stream = connection.command_stream(command).await?;
        Ok(exchange_many(stream, Via::Observer, vec![(call.to_owned(), args)]).await?.remove(0))
    })
    .await
    .map_err(|_| anyhow!("{call} timed out after {}s", CALL_TIMEOUT.as_secs()))?
}

async fn send<W: AsyncWrite + Unpin>(w: &mut W, line: &ClientLine) -> Result<()> {
    let mut text = to_line(line);
    text.push('\n');
    w.write_all(text.as_bytes()).await.context("writing to the host process")?;
    w.flush().await.context("writing to the host process")
}

/// How the hello presents the client: to a host process, or as a non-attending observer of an agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Via {
    Host,
    Observer,
}

#[cfg(test)]
async fn exchange<S: AsyncRead + AsyncWrite + Unpin>(stream: S, call: &str, args: Value) -> Result<Value> {
    Ok(exchange_many(stream, Via::Host, vec![(call.to_owned(), args)]).await?.remove(0))
}

pub(crate) async fn exchange_many<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    via: Via,
    calls: Vec<(String, Value)>,
) -> Result<Vec<Value>> {
    Ok(exchange_with_info(stream, via, calls).await?.1)
}

pub(crate) async fn exchange_with_info<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    via: Via,
    calls: Vec<(String, Value)>,
) -> Result<(Value, Vec<Value>)> {
    let (reader, mut writer) = tokio::io::split(stream);
    let mut lines = BufReader::new(reader.take(REPLY_MAX_BYTES)).lines();
    let hello = ClientLine::Hello {
        wire: WIRE,
        min_wire: Some(MIN_WIRE),
        version: format!("mu-ios-spike {}", env!("CARGO_PKG_VERSION")),
        reconnect: false,
        host: "mu-ios".into(),
        client: uuid::Uuid::new_v4().to_string(),
        take: false,
        role: if via == Via::Host { Role::Control } else { Role::Observe },
        attend: false,
        host_only: via == Via::Host,
        history: History::None,
        snapshot: false,
    };
    send(&mut writer, &hello).await?;
    let mut next = async || -> Result<AgentLine> {
        loop {
            let line = lines.next_line().await.context("reading from the host process")?;
            let line = line.ok_or_else(|| anyhow!("the host process closed the connection before answering"))?;
            if line.trim().is_empty() {
                continue;
            }
            let value: Value = serde_json::from_str(&line).context("the host process sent an unreadable line")?;
            match decode_line::<AgentLine>(value) {
                Decoded::Line(l) => return Ok(l),
                Decoded::Unknown | Decoded::Malformed(_) => {}
            }
        }
    };
    let info = match next().await? {
        AgentLine::Hello { wire, min_wire, host, .. } => {
            let (min, max) = hello_range(wire, min_wire);
            negotiate_wire(min, max, MIN_WIRE, WIRE).map_err(|m| anyhow!("{m}"))?;
            host
        }
        AgentLine::Error(e) => bail!("the host process refused the connection: {e}"),
        _ => bail!("the stream is not from a mu host process"),
    };
    let mut answers = Vec::new();
    for (n, (call, args)) in calls.into_iter().enumerate() {
        let id = n as u64 + 1;
        send(&mut writer, &ClientLine::Host { id, call: call.clone(), args }).await?;
        let result = loop {
            if let AgentLine::HostReply { id: got, result } = next().await?
                && got == id
            {
                break result;
            }
        };
        answers.push(result.map_err(|e| anyhow!("{call}: {e}"))?);
    }
    // Best effort: the process also ends when the channel closes.
    let _ = send(&mut writer, &ClientLine::Detach).await;
    Ok((info, answers))
}

async fn command(host: &Host, command: String) -> Result<String> {
    let run = async {
        let out = host.connect().await?.run(&command).await?;
        String::from_utf8(out).context("command output is not UTF-8")
    };
    timeout(COMMAND_TIMEOUT, run)
        .await
        .map_err(|_| anyhow!("the command timed out after {}s", COMMAND_TIMEOUT.as_secs()))?
}

async fn list(host: &Host) -> Result<Vec<AgentStatus>> {
    parse_agents(&command(host, ssh::list_command(&host.profile)?).await?)
}

async fn recent(host: &Host, dir: &str) -> Result<Vec<EndedSession>> {
    parse_recent(host_call_in(host, Some(dir), "recent_sessions", Value::Null).await?, dir)
}

async fn overview(host: &Host, dirs: Vec<String>) -> Result<Overview> {
    let terminals = timeout(CALL_TIMEOUT, gateway::local_terminals(host));
    let (agents, terminals) = tokio::join!(list(host), terminals);
    let mut agents = agents?;
    let (mut ended, mut warnings) = (Vec::new(), Vec::new());
    match terminals.context("listing terminals timed out").and_then(|result| result) {
        Ok(rows) => {
            for row in rows {
                if !agents.iter().any(|a| a.id == row.id) {
                    agents.push(row);
                }
            }
        }
        Err(e) => warnings.push(format!("Terminal sessions: {e:#}")),
    }
    let mut seen: Vec<&String> = Vec::new();
    for dir in dirs.iter().filter(|d| !d.trim().is_empty()) {
        if seen.contains(&dir) || seen.len() == MAX_DIRS {
            continue;
        }
        seen.push(dir);
        match recent(host, dir).await {
            Ok(mut rows) => ended.append(&mut rows),
            Err(e) => warnings.push(format!("{dir}: {e:#}")),
        }
    }
    Ok(merge(agents, ended, warnings))
}

async fn start(host: &Host, cwd: &str, resume: Option<&str>) -> Result<Agent> {
    let out = command(host, ssh::start_command(&host.profile, cwd, resume)?).await?;
    let mut agent = parse_started(&out, cwd)?;
    if !cwd.starts_with('/') {
        // Host file APIs take paths, not shell expressions. Never retry a successful launch.
        agent.cwd = list(host)
            .await
            .unwrap_or_default()
            .into_iter()
            .find(|row| row.id == agent.id)
            .map(|row| row.cwd)
            .unwrap_or_default();
    }
    Ok(agent)
}

async fn resume(host: &Host, path: &str, cwd: &str) -> Result<Agent> {
    // A session file has one holder: attach to the agent that has it rather than starting a second.
    let id = id_of(path);
    if let Some(a) = list(host).await?.into_iter().find(|a| a.id == id) {
        return Ok(Agent { id: a.id, title: a.title, cwd: a.cwd });
    }
    start(host, cwd, Some(path)).await
}

fn done<T>(r: Result<T>) -> Result<T, MobileError> {
    r.map_err(|e| failed(format!("{e:#}")))
}

impl MobileClient {
    pub(crate) fn block<T>(&self, f: impl Future<Output = Result<T>>) -> Result<T, MobileError> {
        done(self.runtime.block_on(f))
    }
}

#[uniffi::export]
impl MobileClient {
    /// Live agents, plus the ended sessions of each of `dirs` (at most five are read). The live list is an error
    /// when the host cannot be reached; a directory whose history fails becomes a warning.
    pub fn agent_overview(&self, dirs: Vec<String>) -> Result<Overview, MobileError> {
        let host = self.host()?;
        match &host.route {
            Route::Direct => self.block(overview(&host, dirs)),
            Route::Remote(name) => self.block(gateway::overview(&host, name)),
        }
    }

    /// Directories on the host that continue what was typed; a bare name is relative to the home directory.
    pub fn complete_directories(&self, partial: String) -> Result<Vec<String>, MobileError> {
        let host = self.host()?;
        if let Route::Remote(name) = &host.route {
            return Err(gateway::unsupported(name, "Directory completion"));
        }
        self.block(async {
            let value = host_call(&host, "complete_dirs", json!(dir_query(&partial))).await?;
            serde_json::from_value(value).context("unreadable directory list")
        })
    }

    /// Starts a new detached agent in `cwd` (`~` and `~/…` expand on the host).
    pub fn start_agent(&self, cwd: String) -> Result<Agent, MobileError> {
        let host = self.host()?;
        match &host.route {
            Route::Direct => self.block(start(&host, &cwd, None)),
            Route::Remote(name) => self.block(gateway::start(&host, name, &cwd)),
        }
    }

    /// Resumes the ended session file `path` in `cwd`, or returns the live agent that already holds it.
    pub fn resume_session(&self, path: String, cwd: String) -> Result<Agent, MobileError> {
        let host = self.host()?;
        if let Route::Remote(name) = &host.route {
            return Err(gateway::unsupported(name, "Resuming an ended session"));
        }
        self.block(resume(&host, &path, &cwd))
    }

    /// Cancels the running turn; the agent stays.
    pub fn cancel_agent(&self, id: String) -> Result<(), MobileError> {
        let host = self.host()?;
        if let Route::Remote(name) = &host.route {
            return self.block(gateway::act(&host, name, &id, "cancel"));
        }
        self.block(async { command(&host, ssh::agent_command(&host.profile, "cancel", &id)?).await.map(drop) })
    }

    /// Ends the agent process.
    pub fn stop_agent(&self, id: String) -> Result<(), MobileError> {
        let host = self.host()?;
        if let Route::Remote(name) = &host.route {
            return self.block(gateway::act(&host, name, &id, "stop"));
        }
        self.block(async { command(&host, ssh::agent_command(&host.profile, "stop", &id)?).await.map(drop) })
    }

    /// Replaces the agent process with one from the installed `mu`, keeping its session.
    pub fn restart_agent(&self, id: String) -> Result<(), MobileError> {
        let host = self.host()?;
        if let Route::Remote(name) = &host.route {
            return Err(gateway::unsupported(name, "Restart"));
        }
        self.block(async {
            let out = command(&host, ssh::restart_command(&host.profile, &id, RESTART_WAIT)?).await?;
            parse_restart(&out)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{DuplexStream, duplex};

    const FULL: &str = r#"{"id":"0192-aa","kind":"agent","cwd":"/work","started":1796032800,"title":"A title","owner":"gui:4242","client":{"host":"laptop","since":1700000000},"clients":[{"host":"laptop","since":1700000000},{"host":"phone","since":1700000001,"observer":true}],"running":true,"waiting":false,"locked":false,"version":"1.2.3"}"#;

    #[test]
    fn list_rows_become_statuses_with_one_badge_state_each() {
        let text = format!(
            "{FULL}\n\n{}\n{}\n{}\n{{\"id\":\"min\",\"cwd\":\"/m\",\"title\":null}}\n",
            r#"{"id":"w","cwd":"/w","running":true,"waiting":true,"clients":[]}"#,
            r#"{"id":"l","cwd":"/l","locked":true,"waiting":true,"clients":[]}"#,
            r#"{"id":"i","cwd":"/i","clients":[]}"#,
        );
        let rows = parse_agents(&text).unwrap();
        let states: Vec<_> = rows.iter().map(|r| (r.id.as_str(), r.state.as_str())).collect();
        assert_eq!(states, [("0192-aa", "running"), ("w", "waiting"), ("l", "locked"), ("i", "idle"), ("min", "idle")]);
        assert_eq!((rows[0].title.as_str(), rows[0].controller.as_str(), rows[0].observers), ("A title", "laptop", 1));
        assert_eq!((rows[4].title.as_str(), rows[4].started, rows[4].controller.as_str()), ("", 0, ""));
        assert!(parse_agents("").unwrap().is_empty());
    }

    #[test]
    fn unreadable_list_output_names_the_row() {
        for bad in ["Welcome to host\n", "{\"cwd\":\"/x\"}\n", "{\"id\":\"a\",\"running\":\"yes\"}\n"] {
            let e = parse_agents(&format!("{{\"id\":\"ok\"}}\n{bad}")).unwrap_err().to_string();
            assert!(e.contains("row 2") && e.contains("compatible"), "{e}");
        }
    }

    #[test]
    fn ended_sessions_exclude_live_ones_and_order_newest_first() {
        let rows = json!([
            {"path":"/s/2026-01-01T00-00-00Z_live1.jsonl","title":null,"first_prompt":"x","modified":{"secs_since_epoch":5,"nanos_since_epoch":0},"cwd":"/w"},
            {"path":"/s/2026-01-02T00-00-00Z_old1.jsonl","title":"Fix it","first_prompt":"p","modified":{"secs_since_epoch":10,"nanos_since_epoch":0},"cwd":"/w"},
            {"path":"/s/2026-01-03T00-00-00Z_new1.jsonl","title":" ","first_prompt":"\n  first line\nsecond","modified":{"secs_since_epoch":20,"nanos_since_epoch":0}},
        ]);
        let ended = parse_recent(rows, "/d").unwrap();
        assert_eq!(ended[2].title, "first line");
        assert_eq!(ended[2].cwd, "/d");
        let live = parse_agents("{\"id\":\"live1\",\"cwd\":\"/w\"}").unwrap();
        let mut twice = ended.clone();
        twice.extend(ended);
        let o = merge(live, twice, vec!["w".into()]);
        let ids: Vec<_> = o.ended.iter().map(|s| (s.id.as_str(), s.title.as_str(), s.modified)).collect();
        assert_eq!(ids, [("new1", "first line", 20), ("old1", "Fix it", 10)]);
        assert_eq!(o.warnings, ["w"]);
        assert!(parse_recent(json!({"not":"a list"}), "/d").is_err());
    }

    #[test]
    fn session_ids_come_from_the_file_name() {
        assert_eq!(id_of("/h/.mu/sessions/x/2026-11-14T10-00-00-000Z_0192abcd-ef.jsonl"), "0192abcd-ef");
        assert_eq!(id_of("plain.jsonl"), "plain");
    }

    #[test]
    fn search_matches_every_word_in_live_and_ended_sessions() {
        let o = merge(
            parse_agents("{\"id\":\"a1\",\"cwd\":\"/code/mu\",\"title\":\"Fix Parser\",\"waiting\":true}").unwrap(),
            vec![EndedSession {
                path: "/s/t_b2.jsonl".into(),
                id: "b2".into(),
                title: "parser docs".into(),
                cwd: "/code/web".into(),
                modified: 1,
            }],
            vec!["warn".into()],
        );
        let found = |q: &str| {
            let r = search_overview(o.clone(), q.into());
            (r.agents.len(), r.ended.len(), r.warnings.len())
        };
        assert_eq!(found(""), (1, 1, 1));
        assert_eq!(found("PARSER"), (1, 1, 1));
        assert_eq!(found("parser mu"), (1, 0, 1));
        assert_eq!(found("waiting"), (1, 0, 1));
        assert_eq!(found("nothing"), (0, 0, 1));
    }

    #[test]
    fn started_agent_must_print_a_safe_id() {
        let a = parse_started("\n{\"id\":\"abc123\"}\n", "/w").unwrap();
        assert_eq!((a.id.as_str(), a.cwd.as_str(), a.title.as_str()), ("abc123", "/w", ""));
        for bad in ["", "no json", "{\"id\":\"-x\"}", "{\"id\":\"a b\"}", "{\"nope\":1}"] {
            assert!(parse_started(bad, "/w").is_err(), "{bad:?}");
        }
    }

    #[test]
    fn only_a_restarted_agent_is_success() {
        parse_restart("{\"id\":\"a\",\"status\":\"restarted\"}\n").unwrap();
        let e = parse_restart("{\"id\":\"a\",\"status\":\"skipped_waiting\"}").unwrap_err().to_string();
        assert!(e.contains("waits for an answer"), "{e}");
        let e =
            parse_restart("{\"id\":\"a\",\"status\":\"failed\",\"reason\":\"still busy\"}").unwrap_err().to_string();
        assert!(e.contains("failed") && e.contains("still busy"), "{e}");
        assert!(parse_restart("").is_err());
        assert!(parse_restart("garbage").is_err());
    }

    #[test]
    fn typed_directories_become_host_queries() {
        for (typed, query) in [("", "~/"), (" ~ ", "~/"), ("/srv/a", "/srv/a"), ("~/c", "~/c"), ("code/m", "~/code/m")]
        {
            assert_eq!(dir_query(typed), query);
        }
    }

    /// A host process that answers one call: asserts the hello, replies with `reply`, then returns what followed.
    async fn peer(server: DuplexStream, reply: Result<Value, String>, hello: Option<AgentLine>) -> Vec<String> {
        let (r, mut w) = tokio::io::split(server);
        let mut lines = BufReader::new(r).lines();
        let first: ClientLine = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        let ClientLine::Hello { host_only, history, wire, .. } = first else { panic!("not a hello") };
        assert!(host_only && history == History::None && wire == WIRE);
        let hello = hello.unwrap_or(AgentLine::Hello {
            wire: WIRE,
            min_wire: Some(MIN_WIRE),
            version: "t".into(),
            host: json!({}),
        });
        let refused = matches!(hello, AgentLine::Error(_));
        w.write_all(format!("{}\n", to_line(&hello)).as_bytes()).await.unwrap();
        if refused {
            return Vec::new();
        }
        let Some(line) = lines.next_line().await.unwrap() else { return Vec::new() };
        let ClientLine::Host { id, call, args } = serde_json::from_str(&line).unwrap() else {
            panic!("not a host call")
        };
        let push = AgentLine::Pushed { name: "n".into(), data: Value::Null };
        let reply = AgentLine::HostReply { id, result: reply };
        let out = format!("{}\n{}\n", to_line(&push), to_line(&reply));
        w.write_all(out.as_bytes()).await.unwrap();
        let mut rest = vec![format!("{call} {args}")];
        while let Some(l) = lines.next_line().await.unwrap() {
            rest.push(l);
        }
        rest
    }

    #[tokio::test]
    async fn a_host_call_sends_hello_then_call_then_detach_and_returns_the_reply() {
        let (client, server) = duplex(1 << 16);
        let peer = tokio::spawn(peer(server, Ok(json!(["~/code/"])), None));
        let value = exchange(client, "complete_dirs", json!("~/c")).await.unwrap();
        assert_eq!(value, json!(["~/code/"]));
        let rest = peer.await.unwrap();
        assert_eq!(rest[0], "complete_dirs \"~/c\"");
        assert!(rest[1].contains("detach"), "{rest:?}");
    }

    #[tokio::test]
    async fn host_call_errors_name_the_call_the_refusal_or_the_lost_connection() {
        let (client, server) = duplex(1 << 16);
        let peer1 = tokio::spawn(peer(server, Err("no such thing".into()), None));
        let e = exchange(client, "bogus", Value::Null).await.unwrap_err().to_string();
        assert_eq!(e, "bogus: no such thing");
        peer1.await.unwrap();

        let (client, server) = duplex(1 << 16);
        let peer2 = tokio::spawn(peer(server, Ok(Value::Null), Some(AgentLine::Error("go away".into()))));
        let e = exchange(client, "x", Value::Null).await.unwrap_err().to_string();
        assert!(e.contains("refused") && e.contains("go away"), "{e}");
        peer2.await.unwrap();

        let (client, server) = duplex(1 << 16);
        let old = AgentLine::Hello { wire: 1, min_wire: Some(1), version: "old".into(), host: json!({}) };
        let peer3 = tokio::spawn(peer(server, Ok(Value::Null), Some(old)));
        assert!(exchange(client, "x", Value::Null).await.is_err());
        peer3.await.unwrap();

        let (client, server) = duplex(1 << 16);
        drop(server);
        assert!(exchange(client, "x", Value::Null).await.is_err());
    }
}
