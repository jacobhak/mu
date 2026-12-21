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
    pub sources: bool,
    pub ended: Vec<EndedSession>,
    /// Directories whose history could not be read. The live list is complete when this is nonempty.
    pub warnings: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Listing {
    sources: bool,
    agents: Vec<ListRow>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListRow {
    id: String,
    kind: String,
    title: Option<String>,
    cwd: String,
    #[serde(default)]
    started: i64,
    state: String,
    #[serde(default)]
    controller: String,
}

pub(crate) fn parse_agents(text: &str) -> Result<Overview> {
    let listing: Listing = serde_json::from_str(text).context("unreadable agent list; update mu on the host")?;
    let agents = listing
        .agents
        .into_iter()
        .map(|r| {
            let actions: &[&str] = match (r.kind.as_str(), r.state.as_str()) {
                ("agent", "running" | "waiting") => &["cancel", "restart", "stop"],
                ("agent", _) => &["restart", "stop"],
                _ => &[],
            };
            AgentStatus {
                actions: actions.iter().map(|a| (*a).to_owned()).collect(),
                note: String::new(),
                id: r.id,
                title: r.title.unwrap_or_default(),
                cwd: r.cwd,
                started: r.started,
                state: r.state,
                controller: r.controller,
            }
        })
        .collect();
    Ok(Overview { agents, sources: listing.sources, ..Overview::default() })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Watch {
    agents: Vec<WatchRow>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WatchRow {
    id: String,
    title: Option<String>,
    cwd: String,
    state: String,
    #[serde(default)]
    note: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HistoryReply {
    ended: Vec<Recent>,
    warnings: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recent {
    path: String,
    title: String,
    modified: i64,
    cwd: String,
}

/// The session id a session file name carries: `<timestamp>_<id>.jsonl`.
fn id_of(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    let stem = name.strip_suffix(".jsonl").unwrap_or(name);
    stem.rsplit_once('_').map_or(stem, |(_, id)| id).to_owned()
}

fn parse_recent(live: Overview, value: Value) -> Result<Overview> {
    let reply: HistoryReply = serde_json::from_value(value).context("unreadable session history")?;
    let ended = reply
        .ended
        .into_iter()
        .map(|r| EndedSession { id: id_of(&r.path), title: r.title, cwd: r.cwd, modified: r.modified, path: r.path })
        .collect();
    Ok(Overview { ended, warnings: reply.warnings, ..live })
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
        ..overview
    }
}

fn parse_started(out: &str) -> Result<Agent> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Printed {
        id: String,
        cwd: String,
    }
    let line = out.lines().find(|l| !l.trim().is_empty()).unwrap_or_default();
    let printed: Printed =
        serde_json::from_str(line).map_err(|e| anyhow!("mu agent --detach did not print an id ({e}): {line}"))?;
    ssh::check_id(&printed.id)?;
    Ok(Agent { id: printed.id, title: String::new(), cwd: printed.cwd })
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

/// One `mu host --stdio` call in the login directory.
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
        let stream = host.connection.host_stream(&host.profile, cwd).await?;
        exchange_many(stream, Via::Host, calls).await
    })
    .await
    .map_err(|_| anyhow!("{name} timed out after {}s", CALL_TIMEOUT.as_secs()))?
}

/// Several calls in order on one `mu host --stdio --sources` process, which also runs the host's session sources.
pub(crate) async fn gateway_calls(host: &Host, calls: Vec<(String, Value)>) -> Result<Vec<Value>> {
    timeout(Duration::from_secs(60), gateway_calls_on(&host.connection, &host.profile, calls))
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
        let stream = host.connection.command_stream(command).await?;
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
        history_checkpoint: None,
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
    match next().await? {
        AgentLine::Hello { wire, min_wire, .. } => {
            let (min, max) = hello_range(wire, min_wire);
            negotiate_wire(min, max, MIN_WIRE, WIRE).map_err(|m| anyhow!("{m}"))?;
        }
        AgentLine::Error(e) => bail!("the host process refused the connection: {e}"),
        _ => bail!("the stream is not from a mu host process"),
    }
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
    Ok(answers)
}

async fn command(host: &Host, command: String) -> Result<String> {
    let run = async {
        let out = host.connection.run(&command).await?;
        String::from_utf8(out).context("command output is not UTF-8")
    };
    timeout(COMMAND_TIMEOUT, run)
        .await
        .map_err(|_| anyhow!("the command timed out after {}s", COMMAND_TIMEOUT.as_secs()))?
}

async fn start(host: &Host, cwd: &str, resume: Option<&str>) -> Result<Agent> {
    let out = command(host, ssh::start_command(&host.profile, cwd, resume)?).await?;
    parse_started(&out)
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
    /// Live rows only. History is requested separately when expanded or searched.
    pub fn agent_overview(&self) -> Result<Overview, MobileError> {
        let host = self.host()?;
        match &host.route {
            Route::Direct => self.block(host.connection.list(&host.profile)),
            Route::Remote(name) => self.block(gateway::overview(&host, name)),
        }
    }

    /// The workspace switcher needs neither agent actions nor discovery metadata.
    pub fn workspace_agents(&self) -> Result<Vec<AgentStatus>, MobileError> {
        let host = self.host()?;
        let watch: Watch = self.block(async {
            match &host.route {
                Route::Direct => {
                    let cmd = format!("{} --watch-states", ssh::list_command(&host.profile)?);
                    serde_json::from_str(&command(&host, cmd).await?).context("unreadable workspace states")
                }
                Route::Remote(name) => gateway::ask(&host, json!({"op":"watch", "remote":name})).await,
            }
        })?;
        Ok(watch
            .agents
            .into_iter()
            .map(|r| AgentStatus {
                id: r.id,
                title: r.title.unwrap_or_default(),
                cwd: r.cwd,
                state: r.state,
                note: r.note,
                actions: Vec::new(),
                started: 0,
                controller: String::new(),
            })
            .collect())
    }

    /// Refresh history after showing the live list, without listing agents again.
    pub fn with_recent(&self, overview: Overview, dirs: Vec<String>) -> Result<Overview, MobileError> {
        let host = self.host()?;
        if host.route != Route::Direct {
            return Ok(overview);
        }
        let mut unique = Vec::new();
        for dir in dirs {
            if !dir.trim().is_empty() && !unique.contains(&dir) {
                unique.push(dir);
                if unique.len() == MAX_DIRS {
                    break;
                }
            }
        }
        if unique.is_empty() {
            return Ok(overview);
        }
        self.block(async {
            let ids: Vec<_> = overview.agents.iter().map(|a| &a.id).collect();
            let rows = host_call(&host, "mobile_recent", json!({"dirs": unique, "live": ids})).await?;
            parse_recent(overview, rows)
        })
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
        self.block(start(&host, &cwd, Some(&path)))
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

    #[test]
    fn mobile_listing_is_limited_to_fields_used_by_the_screen() {
        let mut data = json!({"sources":true,"agents":[
            {"id":"a","kind":"agent","cwd":"/a","state":"running","controller":"laptop","started":123},
            {"id":"b","kind":"tui","cwd":"/b","state":"waiting"}
        ]});
        let result = parse_agents(&data.to_string()).unwrap();
        assert!(result.sources);
        let rows = result.agents;
        assert_eq!(rows[0].controller, "laptop");
        assert_eq!(rows[0].actions, ["cancel", "restart", "stop"]);
        assert_eq!(rows[1].state, "waiting");
        assert!(rows[1].actions.is_empty());
        for field in ["clients", "repo", "prs", "version", "owner"] {
            data["agents"][0][field] = json!([]);
            assert!(parse_agents(&data.to_string()).is_err(), "unexpected data: {field}");
            data["agents"][0].as_object_mut().unwrap().remove(field);
        }
        assert!(parse_agents("Welcome to host").is_err());
    }

    #[test]
    fn session_ids_come_from_the_file_name() {
        assert_eq!(id_of("/h/.mu/sessions/x/2026-11-14T10-00-00-000Z_0192abcd-ef.jsonl"), "0192abcd-ef");
        assert_eq!(id_of("plain.jsonl"), "plain");
    }

    #[test]
    fn search_matches_every_word_in_live_and_ended_sessions() {
        let live = parse_agents(
            r#"{"sources":false,"agents":[{"id":"a1","kind":"agent","cwd":"/code/mu","title":"Fix Parser","state":"waiting"}]}"#,
        )
        .unwrap();
        let o = parse_recent(
            live,
            json!({"ended":[{"path":"/s/t_b2.jsonl","title":"parser docs","cwd":"/code/web","modified":1}],"warnings":["warn"]}),
        )
        .unwrap();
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
        let a = parse_started("\n{\"id\":\"abc123\",\"cwd\":\"/w\"}\n").unwrap();
        assert_eq!((a.id.as_str(), a.cwd.as_str(), a.title.as_str()), ("abc123", "/w", ""));
        for bad in ["", "no json", r#"{"id":"-x","cwd":"/"}"#, r#"{"id":"a b","cwd":"/"}"#, r#"{"id":"x"}"#] {
            assert!(parse_started(bad).is_err(), "{bad:?}");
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
