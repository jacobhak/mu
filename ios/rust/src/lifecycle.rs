//! Agent lifecycle over SSH: refresh, directory completion, start, resume, cancel, stop and restart. Everything
//! runs as one-shot commands (`mu agent …`) or one `mu host --stdio` exchange; nothing needs a terminal.

use std::future::Future;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use mu_base::wire::stream::{Direction, ReadFrame, WireReader, WireWriter};
use mu_base::wire::{
    AgentLine, CODEC_V1, ClientLine, Decoded, History, MIN_WIRE, Role, WIRE, decode_line, hello_range, negotiate_codec,
    negotiate_wire,
};
use mu_front::host::sessions::{LOCAL_NEW_AGENT_WIRE, NEW_AGENT, StartedLocalAgent};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::time::timeout;

use crate::{Agent, Host, MobileClient, MobileError, PrLinkRow, failed, ssh};

pub(crate) const CALL_TIMEOUT: Duration = Duration::from_secs(20);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(60);
/// Seconds `mu agent restart` waits for a busy turn before reporting failure.
const RESTART_WAIT: u32 = 30;
const REPLY_MAX_BYTES: u64 = 8 << 20;
/// What a link keeps of values the host pushed and nobody has taken yet. The bound is cumulative: the oldest are
/// dropped first, so a flow that never reads them cannot grow the link.
const PUSHED_MAX: usize = 256;
const PUSHED_MAX_BYTES: usize = 1 << 20;
const MAX_DIRS: usize = 5;

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct AgentStatus {
    pub id: String,
    pub title: String,
    pub cwd: String,
    /// Unix seconds; 0 when the host did not say.
    pub started: i64,
    /// Session modification time in Unix seconds; 0 on older hosts.
    pub modified: i64,
    /// `waiting` (a request needs an answer), `running` (a turn runs), `background` (jobs only), `locked` or `idle`.
    pub state: String,
    /// The host name of the connection that controls the agent; empty when none does.
    pub controller: String,
    /// Actions the host offers for this agent, from `cancel`, `restart` and `stop`.
    pub actions: Vec<String>,
    /// Linked pull requests, oldest first; empty for workspace state polls and on older hosts.
    pub pr_links: Vec<PrLinkRow>,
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
#[serde(deny_unknown_fields)]
struct Listing {
    #[serde(rename = "sources")]
    _sources: Option<serde::de::IgnoredAny>,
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
    #[serde(default)]
    modified: i64,
    state: String,
    #[serde(default)]
    controller: String,
    #[serde(default)]
    pr_links: Vec<PrLinkRow>,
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
                id: r.id,
                title: r.title.unwrap_or_default(),
                cwd: r.cwd,
                started: r.started,
                modified: r.modified,
                state: r.state,
                controller: r.controller,
                pr_links: r.pr_links,
            }
        })
        .collect();
    Ok(Overview { agents, ..Overview::default() })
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
    #[serde(default)]
    modified: i64,
    title: Option<String>,
    cwd: String,
    state: String,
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
    let line = out.lines().find(|l| !l.trim().is_empty()).unwrap_or_default();
    let printed =
        serde_json::from_str(line).map_err(|e| anyhow!("mu agent --detach did not print an id ({e}): {line}"))?;
    started_agent(printed)
}

fn started_agent(printed: StartedLocalAgent) -> Result<Agent> {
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

pub(crate) async fn host_call_in(host: &Host, cwd: Option<&str>, call: &str, args: Value) -> Result<Value> {
    timeout(CALL_TIMEOUT, async {
        let stream = host.connection.host_stream(&host.profile, cwd).await?;
        exchange(stream, Via::Host, call, args).await
    })
    .await
    .map_err(|_| anyhow!("{call} timed out after {}s", CALL_TIMEOUT.as_secs()))?
}

/// One host call answered directly by the agent over its attach stream.
pub(crate) async fn observer_call(host: &Host, command: &str, call: &str, args: Value) -> Result<Value> {
    timeout(CALL_TIMEOUT, async {
        let stream = host.connection.command_stream(command).await?;
        exchange(stream, Via::Observer, call, args).await
    })
    .await
    .map_err(|_| anyhow!("{call} timed out after {}s", CALL_TIMEOUT.as_secs()))?
}

async fn send<W: AsyncWrite + Unpin>(w: &mut WireWriter<W>, line: &ClientLine) -> Result<()> {
    w.send_client_line(line).await.context("writing to the host process")
}

/// How the hello presents the client: to a host process, or as a non-attending observer of an agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Via {
    Host,
    Observer,
}

async fn exchange<S: AsyncRead + AsyncWrite + Unpin>(stream: S, via: Via, call: &str, args: Value) -> Result<Value> {
    let mut link = HostLink::open(stream, via).await?;
    let answer = link.call(call, args).await?;
    link.close().await;
    Ok(answer)
}

/// A pushed value a host call produced, in the order it arrived.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PushedLine {
    pub name: String,
    pub data: Value,
    weight: usize,
}

/// One open host-call stream after its hello: later calls may depend on earlier answers, and the host remembers
/// what an earlier call listed or started. Never carries a command line, only call names and arguments.
pub(crate) struct HostLink<S> {
    lines: WireReader<tokio::io::ReadHalf<S>>,
    writer: WireWriter<tokio::io::WriteHalf<S>>,
    next_id: u64,
    pub(crate) pushed: Vec<PushedLine>,
    /// The stream failed (write, read or close), so it cannot carry another call. A refusal by the host does not.
    pub(crate) broken: bool,
    pub(crate) version: String,
    pub(crate) wire: u32,
    /// The host's facts from its hello (`home`, `profile`, …).
    pub(crate) host: Value,
}

impl<S: AsyncRead + AsyncWrite + Unpin> HostLink<S> {
    pub(crate) async fn open(stream: S, via: Via) -> Result<Self> {
        let (reader, writer) = tokio::io::split(stream);
        let mut lines = WireReader::new(reader, REPLY_MAX_BYTES as usize);
        let mut writer = WireWriter::new(writer);
        send(&mut writer, &hello_line(via)).await?;
        let (version, wire, host, use_deflate) = match Self::read(&mut lines).await? {
            AgentLine::Hello { wire, min_wire, version, host, codec } => {
                let (min, max) = hello_range(wire, min_wire);
                let wire = negotiate_wire(min, max, MIN_WIRE, WIRE).map_err(|m| anyhow!("{m}"))?;
                let use_deflate = negotiate_codec(wire, codec.as_deref()).as_deref() == Some(CODEC_V1);
                (version, wire, host, use_deflate)
            }
            AgentLine::Error(e) => bail!("the host process refused the connection: {e}"),
            _ => bail!("the stream is not from a mu host process"),
        };
        if use_deflate {
            lines.enable_deflate_v1(Direction::AgentToClient);
            writer.enable_deflate_v1();
        }
        Ok(Self { lines, writer, next_id: 1, pushed: Vec::new(), broken: false, version, wire, host })
    }

    async fn read(lines: &mut WireReader<tokio::io::ReadHalf<S>>) -> Result<AgentLine> {
        loop {
            match lines.next_frame().await.context("reading from the host process")? {
                ReadFrame::Eof => bail!("the host process closed the connection before answering"),
                ReadFrame::Oversized => {
                    bail!("the host process sent a reply larger than {} MiB", REPLY_MAX_BYTES >> 20)
                }
                ReadFrame::Bad(e) => bail!("the host process sent an unreadable line: {e}"),
                ReadFrame::Value(value) => match decode_line::<AgentLine>(value) {
                    Decoded::Line(l) => return Ok(l),
                    Decoded::Unknown | Decoded::Malformed(_) => {}
                },
            }
        }
    }

    /// One call and its answer; values pushed meanwhile are kept in `pushed`.
    pub(crate) async fn call(&mut self, call: &str, args: Value) -> Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        let sent = send(&mut self.writer, &ClientLine::Host { id, call: call.to_owned(), args }).await;
        self.broken |= sent.is_err();
        sent?;
        let result = loop {
            match Self::read(&mut self.lines).await {
                Ok(AgentLine::HostReply { id: got, result }) if got == id => break result,
                Ok(AgentLine::Pushed { name, data }) => self.keep(name, data),
                Ok(_) => {}
                Err(e) => {
                    self.broken = true;
                    return Err(e);
                }
            }
        };
        result.map_err(|e| anyhow!("{call}: {e}"))
    }

    /// Keeps a pushed value within `PUSHED_MAX` and `PUSHED_MAX_BYTES`, dropping the oldest first.
    fn keep(&mut self, name: String, data: Value) {
        let weight = name.len() + data.to_string().len();
        if weight > PUSHED_MAX_BYTES {
            return;
        }
        self.pushed.push(PushedLine { name, data, weight });
        let mut drop = self.pushed.len().saturating_sub(PUSHED_MAX);
        let mut bytes: usize = self.pushed[drop..].iter().map(|p| p.weight).sum();
        while bytes > PUSHED_MAX_BYTES {
            bytes -= self.pushed[drop].weight;
            drop += 1;
        }
        self.pushed.drain(..drop);
    }

    /// Waits up to `wait` for the host to push something unasked, for a flow whose steps arrive after its call
    /// answered (a sign-in). Reading is cancel-safe, so a quiet host just ends the wait; a failed stream breaks
    /// the link. The value is kept in `pushed`.
    pub(crate) async fn wait_push(&mut self, wait: Duration) -> Result<()> {
        let read = async {
            loop {
                if let AgentLine::Pushed { name, data } = Self::read(&mut self.lines).await? {
                    return anyhow::Ok((name, data));
                }
            }
        };
        match timeout(wait, read).await {
            Err(_) => Ok(()),
            Ok(Ok((name, data))) => {
                self.keep(name, data);
                Ok(())
            }
            Ok(Err(e)) => {
                self.broken = true;
                Err(e)
            }
        }
    }

    /// Best effort: the process also ends when the channel closes.
    pub(crate) async fn close(mut self) {
        let _ = send(&mut self.writer, &ClientLine::Detach).await;
    }
}

fn hello_line(via: Via) -> ClientLine {
    ClientLine::Hello {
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
        deferred_tools: false,
        codec: Some(CODEC_V1.into()),
    }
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

async fn start_with_options<S: AsyncRead + AsyncWrite + Unpin>(stream: S, options: Value) -> Result<Agent> {
    let mut link = HostLink::open(stream, Via::Host).await?;
    if link.wire < LOCAL_NEW_AGENT_WIRE {
        bail!("Update mu on the connected host to start with launch options, or choose Host Default for each option.");
    }
    let value = link.call(NEW_AGENT, json!({"local": options})).await?;
    link.close().await;
    started_agent(serde_json::from_value(value).context("unreadable launch result")?)
}

#[uniffi::export]
pub fn agent_launch_permission_modes() -> Vec<String> {
    mu_base::permissions::PermissionMode::NAMES.iter().map(|n| (*n).to_owned()).collect()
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
        self.block(host.connection.list(&host.profile))
    }

    /// The workspace switcher needs neither agent actions nor discovery metadata.
    pub fn workspace_agents(&self) -> Result<Vec<AgentStatus>, MobileError> {
        let host = self.host()?;
        let watch: Watch = self.block(async {
            let cmd = format!("{} --watch-states", ssh::list_command(&host.profile)?);
            serde_json::from_str(&command(&host, cmd).await?).context("unreadable workspace states")
        })?;
        Ok(watch
            .agents
            .into_iter()
            .map(|r| AgentStatus {
                id: r.id,
                title: r.title.unwrap_or_default(),
                cwd: r.cwd,
                state: r.state,
                actions: Vec::new(),
                started: 0,
                modified: r.modified,
                controller: String::new(),
                pr_links: Vec::new(),
            })
            .collect())
    }

    /// Refresh history after showing the live list, without listing agents again.
    pub fn with_recent(&self, overview: Overview, dirs: Vec<String>) -> Result<Overview, MobileError> {
        let host = self.host()?;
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
        self.block(async {
            let value = host_call(&host, "complete_dirs", json!(dir_query(&partial))).await?;
            serde_json::from_value(value).context("unreadable directory list")
        })
    }

    /// Starts a new detached agent in `cwd` (`~` and `~/…` expand on the host).
    pub fn start_agent(&self, cwd: String) -> Result<Agent, MobileError> {
        let host = self.host()?;
        self.block(start(&host, &cwd, None))
    }

    /// Empty overrides use the legacy launch path, including on hosts that predate typed launches.
    pub fn start_agent_with_options(
        &self,
        cwd: String,
        model: Option<String>,
        thinking: Option<String>,
        permissions: Option<String>,
    ) -> Result<Agent, MobileError> {
        if model.is_none() && thinking.is_none() && permissions.is_none() {
            return self.start_agent(cwd);
        }
        let options = json!({"model": model, "thinking": thinking, "permissions": permissions});
        let host = self.host()?;
        self.block(async {
            timeout(Duration::from_secs(70), async {
                let stream = host.connection.host_stream(&host.profile, Some(&cwd)).await?;
                start_with_options(stream, options).await
            })
            .await
            .context("launch timed out")?
        })
    }

    /// Resumes the ended session file `path` in `cwd`, or returns the live agent that already holds it.
    pub fn resume_session(&self, path: String, cwd: String) -> Result<Agent, MobileError> {
        let host = self.host()?;
        self.block(start(&host, &cwd, Some(&path)))
    }

    /// Cancels the running turn; the agent stays.
    pub fn cancel_agent(&self, id: String) -> Result<(), MobileError> {
        let host = self.host()?;
        self.block(async { command(&host, ssh::agent_command(&host.profile, "cancel", &id)?).await.map(drop) })
    }

    /// Ends the agent process.
    pub fn stop_agent(&self, id: String) -> Result<(), MobileError> {
        let host = self.host()?;
        self.block(async { command(&host, ssh::agent_command(&host.profile, "stop", &id)?).await.map(drop) })
    }

    /// Replaces the agent process with one from the installed `mu`, keeping its session.
    pub fn restart_agent(&self, id: String) -> Result<(), MobileError> {
        let host = self.host()?;
        self.block(async {
            let out = command(&host, ssh::restart_command(&host.profile, &id, RESTART_WAIT)?).await?;
            parse_restart(&out)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_base::wire::to_line;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, duplex};

    #[test]
    fn mobile_listing_is_limited_to_fields_used_by_the_screen() {
        let mut data = json!({"sources":true,"agents":[
            {"id":"a","kind":"agent","cwd":"/a","state":"running","controller":"laptop","started":123,"modified":456,
                "pr_links":[{"repo":"acme/orders","number":318,"url":"https://github.com/acme/orders/pull/318"}]},
            {"id":"b","kind":"tui","cwd":"/b","state":"waiting","started":123}
        ]});
        let rows = parse_agents(&data.to_string()).unwrap().agents;
        assert_eq!(rows[0].modified, 456);
        assert_eq!(rows[1].modified, 0);
        assert_eq!(rows[0].controller, "laptop");
        assert_eq!(rows[0].actions, ["cancel", "restart", "stop"]);
        assert_eq!(
            rows[0].pr_links,
            [PrLinkRow {
                repo: "acme/orders".into(),
                number: 318,
                url: "https://github.com/acme/orders/pull/318".into()
            }]
        );
        assert_eq!(rows[1].state, "waiting");
        assert!(rows[1].actions.is_empty());
        assert!(rows[1].pr_links.is_empty());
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
    fn a_stopped_sample_agent_moves_to_recent_and_resumes_and_a_refused_restart_keeps_the_agent() {
        let root = MobileClient::sample_workspace().unwrap();
        let live = root.agent_overview().unwrap().agents;
        let find = |id: &str| live.iter().find(|a| a.id == id).unwrap().clone();
        let (waiting, stopped) = (find("notes-sync"), find("release-docs"));

        let error = root.restart_agent(waiting.id.clone()).unwrap_err().to_string();
        assert!(error.contains("waits for an answer"), "{error}");
        assert!(root.agent_overview().unwrap().agents.contains(&waiting));

        root.stop_agent(stopped.id.clone()).unwrap();
        let listed = root.with_recent(root.agent_overview().unwrap(), vec![stopped.cwd.clone()]).unwrap();
        assert!(listed.agents.iter().all(|a| a.id != stopped.id));
        let ended = listed.ended.into_iter().find(|e| e.id == stopped.id).unwrap();
        assert_eq!(root.resume_session(ended.path, ended.cwd).unwrap().id, stopped.id);
        assert!(root.agent_overview().unwrap().agents.iter().any(|a| a.id == stopped.id && a.title == stopped.title));
    }

    #[test]
    fn the_sample_archive_finds_and_resumes_a_session_older_than_the_first_page() {
        let root = MobileClient::sample_workspace().unwrap();
        let first = root.session_archive(String::new(), None).unwrap().unwrap();
        assert!(first.next_cursor.is_some() && first.rows.iter().all(|r| r.id != "archive-ledger-v1"));
        let found = root.session_archive("reconcile ArchiveLab".into(), None).unwrap().unwrap().rows;
        assert_eq!(found.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["archive-ledger-v1"]);
        let resumed = root.resume_session(found[0].path.clone(), found[0].cwd.clone()).unwrap();
        let agents = root.agent_overview().unwrap().agents;
        assert!(agents.iter().any(|a| a.id == resumed.id && a.title == "Reconcile the archived ledger"));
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
            codec: None,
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
        let stale = AgentLine::HostReply { id: id + 1, result: Ok(Value::Null) };
        let reply = AgentLine::HostReply { id, result: reply };
        let out = format!("{}\n{}\n{}\n", to_line(&push), to_line(&stale), to_line(&reply));
        w.write_all(out.as_bytes()).await.unwrap();
        let mut rest = vec![format!("{call} {args}")];
        while let Some(l) = lines.next_line().await.unwrap() {
            rest.push(l);
        }
        rest
    }

    #[tokio::test]
    async fn launch_overrides_go_to_the_standalone_host_or_fail_before_sending_to_older_hosts() {
        let options = json!({"model": "p/m; literal", "thinking": "high", "permissions": "ask"});
        let (client, server) = duplex(1 << 16);
        let launched = json!({"id": "new-1", "cwd": "/resolved"});
        let host = tokio::spawn(peer(server, Ok(launched), None));
        let agent = start_with_options(client, options.clone()).await.unwrap();
        assert_eq!((agent.id.as_str(), agent.cwd.as_str()), ("new-1", "/resolved"));
        let sent = host.await.unwrap();
        assert_eq!(sent[0], format!("{NEW_AGENT} {}", json!({"local": options})));
        assert_eq!(sent[1], to_line(&ClientLine::Detach));

        let (client, server) = duplex(1 << 16);
        let old = AgentLine::Hello {
            wire: LOCAL_NEW_AGENT_WIRE - 1,
            min_wire: Some(MIN_WIRE),
            version: "old".into(),
            host: Value::Null,
            codec: None,
        };
        let host = tokio::spawn(peer(server, Ok(Value::Null), Some(old)));
        let error = start_with_options(client, options).await.unwrap_err();
        assert!(error.to_string().contains("Update mu on the connected host"), "{error}");
        assert!(host.await.unwrap().is_empty(), "the older host got a launch request");
    }

    #[tokio::test]
    async fn a_host_call_sends_hello_then_call_then_detach_and_returns_the_reply() {
        let (client, server) = duplex(1 << 16);
        let peer = tokio::spawn(peer(server, Ok(json!(["~/code/"])), None));
        let value = exchange(client, Via::Host, "complete_dirs", json!("~/c")).await.unwrap();
        assert_eq!(value, json!(["~/code/"]));
        let rest = peer.await.unwrap();
        assert_eq!(rest[0], "complete_dirs \"~/c\"");
        assert!(rest[1].contains("detach"), "{rest:?}");
    }

    #[tokio::test]
    async fn host_link_negotiates_deflate_v1_codec_and_exchanges_compressed_calls() {
        let (client, server) = duplex(1 << 16);
        let peer = tokio::spawn(async move {
            let (r, w) = tokio::io::split(server);
            let mut reader = WireReader::new(r, REPLY_MAX_BYTES as usize);
            let mut writer = WireWriter::new(w);
            let ReadFrame::Value(v) = reader.next_frame().await.unwrap() else { panic!("no hello") };
            let ClientLine::Hello { codec, host_only: true, .. } = serde_json::from_value(v).unwrap() else {
                panic!("not host hello")
            };
            assert_eq!(codec.as_deref(), Some(CODEC_V1));
            writer
                .send_line(&AgentLine::Hello {
                    wire: WIRE,
                    min_wire: Some(MIN_WIRE),
                    version: "t".into(),
                    host: json!({}),
                    codec: Some(CODEC_V1.into()),
                })
                .await
                .unwrap();
            writer.enable_deflate_v1();
            reader.enable_deflate_v1(Direction::ClientToAgent);
            let ReadFrame::Value(v) = reader.next_frame().await.unwrap() else { panic!("no call") };
            let ClientLine::Host { id, call, .. } = serde_json::from_value(v).unwrap() else { panic!("not host call") };
            assert_eq!(call, "complete_dirs");
            writer.send_line(&AgentLine::HostReply { id, result: Ok(json!(["~/code/mu/"])) }).await.unwrap();
            let ReadFrame::Value(v) = reader.next_frame().await.unwrap() else { panic!("no detach") };
            assert!(matches!(serde_json::from_value::<ClientLine>(v).unwrap(), ClientLine::Detach));
        });
        let value = exchange(client, Via::Host, "complete_dirs", json!("~/c")).await.unwrap();
        assert_eq!(value, json!(["~/code/mu/"]));
        peer.await.unwrap();
    }

    #[tokio::test]
    async fn one_stream_carries_dependent_calls_keeps_pushes_and_survives_a_refused_call() {
        let (client, server) = duplex(1 << 16);
        let peer = tokio::spawn(async move {
            let (r, mut w) = tokio::io::split(server);
            let mut lines = BufReader::new(r).lines();
            lines.next_line().await.unwrap().unwrap();
            let hello = AgentLine::Hello {
                wire: WIRE,
                min_wire: Some(MIN_WIRE),
                version: "9.9".into(),
                host: json!({"profile": "work"}),
                codec: None,
            };
            w.write_all(format!("{}\n", to_line(&hello)).as_bytes()).await.unwrap();
            let mut seen = Vec::new();
            while let Some(line) = lines.next_line().await.unwrap() {
                let ClientLine::Host { id, call, .. } = serde_json::from_str(&line).unwrap() else { break };
                let result = if call == "refuse" { Err("no".to_owned()) } else { Ok(json!(seen.len())) };
                seen.push(call);
                let push = AgentLine::Pushed { name: "step".into(), data: json!(id) };
                let out = format!("{}\n{}\n", to_line(&push), to_line(&AgentLine::HostReply { id, result }));
                w.write_all(out.as_bytes()).await.unwrap();
            }
            seen
        });
        let mut link = HostLink::open(client, Via::Host).await.unwrap();
        assert_eq!((link.version.as_str(), link.host["profile"].as_str()), ("9.9", Some("work")));
        assert_eq!(link.call("first", Value::Null).await.unwrap(), json!(0));
        assert!(link.call("refuse", Value::Null).await.unwrap_err().to_string().contains("refuse: no"));
        assert!(!link.broken);
        assert_eq!(link.call("third", Value::Null).await.unwrap(), json!(2));
        let pushed: Vec<_> = link.pushed.iter().map(|p| p.data.clone()).collect();
        assert_eq!(pushed, [json!(1), json!(2), json!(3)]);
        link.close().await;
        assert_eq!(peer.await.unwrap(), ["first", "refuse", "third"]);
    }

    #[tokio::test]
    async fn a_quiet_link_can_wait_again_for_pushes_and_bounds_unread_steps_across_calls() {
        let (client, mut server) = duplex(1 << 16);
        let peer = tokio::spawn(async move {
            let (r, mut w) = tokio::io::split(&mut server);
            let mut lines = BufReader::new(r).lines();
            lines.next_line().await.unwrap().unwrap();
            let hello = AgentLine::Hello {
                wire: WIRE,
                min_wire: Some(MIN_WIRE),
                version: "test".into(),
                host: Value::Null,
                codec: None,
            };
            w.write_all(format!("{}\n", to_line(&hello)).as_bytes()).await.unwrap();
            while let Some(line) = lines.next_line().await.unwrap() {
                let ClientLine::Host { id, .. } = serde_json::from_str(&line).unwrap() else { break };
                let reply = AgentLine::HostReply { id, result: Ok(Value::Null) };
                let push = AgentLine::Pushed { name: "step".into(), data: json!(id) };
                w.write_all(format!("{}\n{}\n", to_line(&reply), to_line(&push)).as_bytes()).await.unwrap();
            }
        });
        let mut link = HostLink::open(client, Via::Host).await.unwrap();
        link.wait_push(Duration::ZERO).await.unwrap();
        assert!(link.pushed.is_empty());
        for _ in 0..PUSHED_MAX + 1 {
            link.call("test", Value::Null).await.unwrap();
            link.wait_push(Duration::from_secs(2)).await.unwrap();
        }
        assert_eq!(link.pushed.len(), PUSHED_MAX);
        assert_eq!(link.pushed.first().unwrap().data, json!(2));
        assert_eq!(link.pushed.last().unwrap().data, json!(PUSHED_MAX + 1));
        link.close().await;
        peer.await.unwrap();
    }

    #[tokio::test]
    async fn a_lost_stream_marks_the_link_broken() {
        let (client, server) = duplex(1 << 16);
        let peer = tokio::spawn(peer(server, Ok(Value::Null), None));
        let mut link = HostLink::open(client, Via::Host).await.unwrap();
        link.call("a", Value::Null).await.unwrap();
        peer.abort();
        assert!(link.call("b", Value::Null).await.is_err());
        assert!(link.broken);
    }

    #[tokio::test]
    async fn host_call_errors_name_the_call_the_refusal_or_the_lost_connection() {
        let (client, server) = duplex(1 << 16);
        let peer1 = tokio::spawn(peer(server, Err("no such thing".into()), None));
        let e = exchange(client, Via::Host, "bogus", Value::Null).await.unwrap_err().to_string();
        assert_eq!(e, "bogus: no such thing");
        peer1.await.unwrap();

        let (client, server) = duplex(1 << 16);
        let peer2 = tokio::spawn(peer(server, Ok(Value::Null), Some(AgentLine::Error("go away".into()))));
        let e = exchange(client, Via::Host, "x", Value::Null).await.unwrap_err().to_string();
        assert!(e.contains("refused") && e.contains("go away"), "{e}");
        peer2.await.unwrap();

        let (client, server) = duplex(1 << 16);
        let old = AgentLine::Hello { wire: 1, min_wire: Some(1), version: "old".into(), host: json!({}), codec: None };
        let peer3 = tokio::spawn(peer(server, Ok(Value::Null), Some(old)));
        assert!(exchange(client, Via::Host, "x", Value::Null).await.is_err());
        peer3.await.unwrap();

        let (client, server) = duplex(1 << 16);
        drop(server);
        assert!(exchange(client, Via::Host, "x", Value::Null).await.is_err());
    }
}

mod archive {
    use super::*;
    use mu_front::host::sessions::{ArchiveArgs, ArchivePage, SESSION_ARCHIVE, SESSION_ARCHIVE_WIRE};

    #[derive(uniffi::Record)]
    pub struct SessionArchivePage {
        pub rows: Vec<EndedSession>,
        pub next_cursor: Option<String>,
    }

    #[uniffi::export]
    impl MobileClient {
        /// `None` means this host only offers the recent history call.
        pub fn session_archive(
            &self,
            query: String,
            cursor: Option<String>,
        ) -> Result<Option<SessionArchivePage>, MobileError> {
            let host = self.host()?;
            self.block(async {
                timeout(CALL_TIMEOUT, async {
                    let stream = host.connection.host_stream(&host.profile, None).await?;
                    exchange_archive(stream, ArchiveArgs { query, cursor }).await
                })
                .await
                .context("loading the session archive timed out")?
            })
        }
    }

    async fn exchange_archive<S: AsyncRead + AsyncWrite + Unpin>(
        stream: S,
        args: ArchiveArgs,
    ) -> Result<Option<SessionArchivePage>> {
        let mut link = HostLink::open(stream, Via::Host).await?;
        let reply = if link.wire >= SESSION_ARCHIVE_WIRE {
            link.call(SESSION_ARCHIVE, serde_json::to_value(args)?).await.map(Some)
        } else {
            Ok(None)
        };
        link.close().await;
        let Some(reply) = reply? else { return Ok(None) };
        let ArchivePage { rows, next_cursor } = serde_json::from_value(reply).context("unreadable session archive")?;
        let rows = rows
            .into_iter()
            .map(|r| EndedSession { path: r.path, id: r.id, title: r.title, cwd: r.cwd, modified: r.modified })
            .collect();
        Ok(Some(SessionArchivePage { rows, next_cursor }))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use mu_base::wire::to_line;
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, duplex};

        #[tokio::test]
        async fn the_archive_call_requires_the_negotiated_capability() {
            for (wire, has_archive) in [(SESSION_ARCHIVE_WIRE - 1, false), (WIRE, true)] {
                let (client, server) = duplex(4096);
                let peer = tokio::spawn(async move {
                    let (r, mut w) = tokio::io::split(server);
                    let mut lines = BufReader::new(r).lines();
                    let line = lines.next_line().await.unwrap().unwrap();
                    assert!(matches!(
                        serde_json::from_str::<ClientLine>(&line).unwrap(),
                        ClientLine::Hello { host_only: true, .. }
                    ));
                    let hello = AgentLine::Hello {
                        wire,
                        min_wire: Some(MIN_WIRE),
                        version: "test".into(),
                        host: Value::Null,
                        codec: None,
                    };
                    w.write_all(format!("{}\n", to_line(&hello)).as_bytes()).await.unwrap();
                    let mut line = lines.next_line().await.unwrap().unwrap();
                    if has_archive {
                        let ClientLine::Host { id, call, args } = serde_json::from_str(&line).unwrap() else {
                            panic!("expected an archive call, got {line}");
                        };
                        assert_eq!(call, SESSION_ARCHIVE);
                        assert_eq!(args, json!({"query":"saved work", "cursor":"page one"}));
                        let reply = AgentLine::HostReply {
                            id,
                            result: Ok(json!({
                                "rows": [{"id":"a", "path":"/s/t_a.jsonl", "title":"Saved work", "cwd":"/p", "modified":1}],
                                "next_cursor": "page three",
                            })),
                        };
                        w.write_all(format!("{}\n", to_line(&reply)).as_bytes()).await.unwrap();
                        line = lines.next_line().await.unwrap().unwrap();
                    }
                    assert!(matches!(serde_json::from_str::<ClientLine>(&line).unwrap(), ClientLine::Detach));
                });
                let args = ArchiveArgs { query: "saved work".into(), cursor: Some("page one".into()) };
                let page = exchange_archive(client, args).await.unwrap();
                peer.await.unwrap();
                if has_archive {
                    let page = page.unwrap();
                    assert_eq!(page.rows[0].path, "/s/t_a.jsonl");
                    assert_eq!(page.next_cursor.as_deref(), Some("page three"));
                } else {
                    assert!(page.is_none());
                }
            }
        }
    }
}
