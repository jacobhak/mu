//! Destinations behind the SSH host: the agents that its `[sessions] sources` (contract D) reach. The sources, and
//! their `new` and action commands, run on the SSH host inside `mu host --stdio --sources`, and a source's `attach`
//! command runs there over SSH. Nothing here touches the SSH host's own agents or files when a destination is
//! selected.

use std::collections::BTreeSet;

use anyhow::{Context, Result, anyhow, bail};
use mu_front::host::sessions::{
    LIVE_SESSIONS, Live, LiveArgs, LiveRow, NEW_AGENT, NewAgentArgs, REMOTE_ACTION, RemoteActionArgs,
};
use serde_json::Value;

use crate::lifecycle::{AgentStatus, Overview, gateway_calls, gateway_calls_on};
use crate::{Agent, Host, MobileClient, MobileError, Route, failed, ssh};

/// A place agents can be listed, opened and (when `can_start`) started.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Destination {
    /// The source's remote name; empty for the SSH host itself. Pass it to `select_destination`.
    pub name: String,
    pub label: String,
    pub agents: u32,
    /// The gateway advertises a command that starts agents here.
    pub can_start: bool,
    /// What is missing, when something is; empty otherwise.
    pub note: String,
}

/// The error for something a destination's sources cannot do.
pub(crate) fn unsupported(name: &str, what: &str) -> MobileError {
    failed(format!(
        "{what} is not available through {name}: its session source offers no such operation. \
         Use a terminal on {name}, or select the SSH host's own agents."
    ))
}

fn direct_rows(live: &Live) -> impl Iterator<Item = &LiveRow> {
    live.rows.iter().filter(|r| r.host.is_none())
}

fn rows_at<'a>(live: &'a Live, name: &'a str) -> impl Iterator<Item = &'a LiveRow> {
    live.rows.iter().filter(move |r| r.host.as_deref() == Some(name))
}

/// The SSH host first, then every remote the sources name, by what they list or advertise.
pub(crate) fn destinations(live: &Live) -> Vec<Destination> {
    let mut names: BTreeSet<&str> = live.targets.iter().map(String::as_str).collect();
    names.extend(live.rows.iter().filter_map(|r| r.host.as_deref()));
    let mut all = vec![Destination {
        name: String::new(),
        label: "This host".into(),
        agents: direct_rows(live).count() as u32,
        can_start: true,
        note: String::new(),
    }];
    all.extend(names.into_iter().map(|name| {
        let can_start = live.targets.iter().any(|t| t == name);
        Destination {
            name: name.into(),
            label: name.into(),
            agents: rows_at(live, name).count() as u32,
            can_start,
            note: if can_start {
                String::new()
            } else {
                "Starting agents is not offered here: the source advertised no start command, \
                 or the remote did not answer."
                    .into()
            },
        }
    }));
    all
}

fn status(row: &LiveRow) -> AgentStatus {
    let l = &row.live;
    let state = if l.waiting {
        "waiting"
    } else if l.running {
        "running"
    } else if l.locked {
        "locked"
    } else {
        "idle"
    };
    let note = if l.locked {
        "The agent's state is locked; unlock it from a client on the destination (not supported through a gateway here)."
            .to_owned()
    } else if row.host.is_some() && row.attach.is_none() {
        row.hint
            .clone()
            .map_or_else(|| "The source gave no way to open this agent.".into(), |h| format!("Open it with: {h}"))
    } else {
        String::new()
    };
    AgentStatus {
        id: row.agent_id(),
        title: row.title.clone().unwrap_or_default(),
        cwd: l.cwd.as_ref().map(|p| p.display().to_string()).unwrap_or_default(),
        started: 0,
        state: state.into(),
        controller: l.client.as_ref().map(|c| c.host.clone()).unwrap_or_default(),
        observers: l.clients.iter().filter(|c| c.observer).count() as u32,
        actions: row
            .actions
            .iter()
            .filter(|a| row.host.is_some() && matches!(a.as_str(), "cancel" | "stop"))
            .cloned()
            .collect(),
        note,
    }
}

/// Whether the sources know `name` at all: an unknown name is unavailable, not empty.
fn known(live: &Live, name: &str) -> bool {
    live.targets.iter().any(|t| t == name) || rows_at(live, name).next().is_some()
}

fn agents_at(live: &Live, name: &str) -> Result<Vec<AgentStatus>> {
    if !known(live, name) {
        bail!(
            "{name} is not offered by the gateway right now: its source may be unreachable, untrusted or no \
             longer configured. The agents last shown are kept; refresh to retry."
        );
    }
    Ok(rows_at(live, name).map(status).collect())
}

/// The command the SSH host runs to open the agent `id` of `name`, from a fresh listing.
pub(crate) fn attach_target(live: &Live, name: &str, id: &str) -> Result<String> {
    let row = rows_at(live, name)
        .find(|r| r.agent_id() == id)
        .ok_or_else(|| anyhow!("{id} is not listed by {name} (it may have exited); refresh the list"))?;
    let s = status(row);
    match &row.attach {
        Some(command) if !row.live.locked => Ok(command.clone()),
        _ => bail!("{id} on {name} cannot be opened: {}", s.note),
    }
}

fn split(mut answers: Vec<Value>) -> Result<(Live, Vec<Value>)> {
    anyhow::ensure!(!answers.is_empty(), "the gateway answered nothing");
    let live = serde_json::from_value(answers.remove(0)).context("unreadable session list from the gateway")?;
    Ok((live, answers))
}

fn terminals(live: &Live) -> Vec<AgentStatus> {
    direct_rows(live).filter(|r| r.live.kind.as_deref() == Some("tui")).map(status).collect()
}

pub(crate) async fn local_terminals(host: &Host) -> Result<Vec<AgentStatus>> {
    use crate::lifecycle::{Via, exchange_many, exchange_with_info};
    use mu_front::host::sessions::SESSION_EXISTS;

    let conn = host.connect().await?;
    let stream = conn.host_stream(&host.profile, None).await?;
    let (info, mut answers) = exchange_with_info(stream, Via::Host, vec![live_call()?]).await?;
    let mut rows = terminals(&serde_json::from_value(answers.remove(0))?);
    if rows.is_empty() {
        return Ok(rows);
    }
    // Older terminals have owner records but no socket. Check without opening a connection to each session.
    let home = info["profile_home"].as_str().context("missing profile directory")?;
    let checks =
        rows.iter().map(|r| (SESSION_EXISTS.to_owned(), Value::String(format!("{home}/run/{}.sock", r.id)))).collect();
    let stream = conn.host_stream(&host.profile, None).await?;
    let mut sockets = exchange_many(stream, Via::Host, checks).await?.into_iter();
    rows.retain(|_| sockets.next().is_some_and(|s| s["exists"] == true));
    Ok(rows)
}

fn live_call() -> Result<(String, Value)> {
    Ok((LIVE_SESSIONS.to_owned(), serde_json::to_value(LiveArgs::default())?))
}

/// The gateway's session list, then `more` calls on the same host process, which remembers that list.
async fn listing(host: &Host, more: Vec<(String, Value)>) -> Result<(Live, Vec<Value>)> {
    let mut calls = vec![live_call()?];
    calls.extend(more);
    split(gateway_calls(host, calls).await?)
}

pub(crate) async fn overview(host: &Host, name: &str) -> Result<Overview> {
    let (live, _) = listing(host, Vec::new()).await?;
    Ok(Overview {
        agents: agents_at(&live, name)?,
        ended: Vec::new(),
        warnings: vec![format!("{name}: ended sessions are not listed through a gateway; only live agents are shown")],
    })
}

/// `dir` for the source's `new` command: absolute on the destination, or none to let it choose.
fn dir_args(name: &str, dir: &str) -> Result<Vec<String>> {
    let dir = dir.trim();
    if dir.is_empty() {
        return Ok(Vec::new());
    }
    if !dir.starts_with('/') || dir.chars().any(char::is_control) {
        bail!("Enter an absolute directory on {name}, or leave it empty: a gateway does not expand ~ there");
    }
    Ok(vec!["--dir".into(), dir.into()])
}

pub(crate) async fn start(host: &Host, name: &str, dir: &str) -> Result<Agent> {
    let args = NewAgentArgs { remote: name.into(), args: dir_args(name, dir)? };
    let call = (NEW_AGENT.to_owned(), serde_json::to_value(args)?);
    let (_, mut answers) = listing(host, vec![call]).await?;
    let row: LiveRow = serde_json::from_value(answers.remove(0)).context("unreadable agent row from the gateway")?;
    anyhow::ensure!(
        row.host.as_deref() == Some(name),
        "{name} started an agent that its source reports on {}; it cannot be opened here",
        row.host_label()
    );
    let cwd = match dir.trim() {
        "" => row.live.cwd.as_ref().map(|p| p.display().to_string()).unwrap_or_default(),
        dir => dir.to_owned(),
    };
    Ok(Agent { id: row.agent_id(), title: row.title.clone().unwrap_or_default(), cwd })
}

/// Runs the row's own `cancel` or `stop` command, where the source ran it.
pub(crate) async fn act(host: &Host, name: &str, id: &str, action: &str) -> Result<()> {
    anyhow::ensure!(matches!(action, "cancel" | "stop"), "unsupported action {action}");
    let args = RemoteActionArgs { host: name.into(), id: id.into(), action: action.into(), text: None };
    let call = (REMOTE_ACTION.to_owned(), serde_json::to_value(args)?);
    listing(host, vec![call]).await.map(drop).with_context(|| format!("{action} on {name}"))
}

/// The attach command of agent `id` at `name`, from a listing taken on `connection`.
pub(crate) async fn attach_command(
    connection: &ssh::Connection,
    profile: &str,
    name: &str,
    id: &str,
) -> Result<String> {
    let (live, _) = split(gateway_calls_on(connection, profile, vec![live_call()?]).await?)?;
    attach_target(&live, name, id)
}

impl MobileClient {
    /// The attach command of the open session; inspection runs through it, on the destination.
    pub(crate) fn attached_command(&self, name: &str) -> Result<String, MobileError> {
        let state = self.state.lock().unwrap();
        state.session.as_ref().and_then(|s| s.attach.lock().unwrap().clone()).ok_or_else(|| {
            failed(format!(
                "Open an agent on {name} first: inspection reads files and diffs through the attached agent, \
                 never the SSH host's own files."
            ))
        })
    }

    fn listing(&self) -> Result<Live, MobileError> {
        let host = self.host()?;
        self.block(async { listing(&host, Vec::new()).await.map(|l| l.0) })
    }
}

#[uniffi::export]
impl MobileClient {
    /// The SSH host and the remotes its sources reach, as the gateway reports them now.
    pub fn destinations(&self) -> Result<Vec<Destination>, MobileError> {
        self.listing().map(|live| destinations(&live))
    }

    /// Where agents are listed, started and opened until the next selection: empty for the SSH host itself.
    pub fn destination(&self) -> String {
        match self.host().map(|h| h.route.clone()) {
            Ok(Route::Remote(name)) => name,
            _ => String::new(),
        }
    }

    /// Switches to `name` (empty: the SSH host itself) and drops the open session. A name the gateway does not
    /// list is an error.
    pub fn select_destination(&self, name: String) -> Result<Destination, MobileError> {
        let host = self.host()?;
        let all = self.listing().map(|live| destinations(&live))?;
        let chosen = all
            .into_iter()
            .find(|d| d.name == name)
            .ok_or_else(|| failed(format!("{name} is not offered by the gateway right now")))?;
        let route = if name.is_empty() { Route::Direct } else { Route::Remote(name) };
        let mut state = self.state.lock().unwrap();
        state.session = None;
        state.host = Some(std::sync::Arc::new(host.at(route)));
        Ok(chosen)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use mu_base::events::AgentEvent;
    use mu_base::wire::{AgentLine, ClientLine, MIN_WIRE, Role, WIRE, WireEvent, event_line, from_line, to_line};
    use mu_testutil::wait_until;
    use russh::keys::{Algorithm, HashAlg, PrivateKey};
    use russh::server::{self, Auth, Server as _, Session, VerifiedPublicKey};
    use russh::{Channel, ChannelId};
    use serde_json::json;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, duplex};
    use tokio::net::TcpListener;
    use tokio::sync::mpsc;

    use super::*;
    use crate::lifecycle::{Via, exchange_many};

    fn row(host: Option<&str>, id: &str, extra: Value) -> Value {
        let mut live = json!({
            "path": id, "pid": 0, "print_run": false, "inbox": false, "started": "", "abort": false,
            "waiting": false, "locked": false, "running": false, "cwd": "/srv/app", "clients": [], "kind": null,
            "agent": null, "parent": null,
            "client": null,
        });
        let mut row = json!({
            "live": live.clone(), "parent": null, "modified": null, "title": null, "host": host,
            "hint": null, "attach": null, "helper": null, "state_key": null, "actions": [],
        });
        for (k, v) in extra.as_object().unwrap() {
            if let Some(slot) = live.get_mut(k) {
                *slot = v.clone();
                row["live"][k] = v.clone();
            } else {
                row[k] = v.clone();
            }
        }
        row
    }

    fn listing_of(rows: Vec<Value>, targets: &[&str]) -> Live {
        serde_json::from_value(json!({"rows": rows, "canon": [], "notice": null, "targets": targets})).unwrap()
    }

    #[test]
    fn direct_terminals_open_by_id_without_detached_agent_actions() {
        let live = listing_of(
            vec![
                row(None, "/s/time_ab-cd.jsonl", json!({"kind":"tui", "waiting":true, "actions":["stop"]})),
                row(None, "other", json!({"kind":"agent"})),
                row(None, "print", json!({"kind":"print"})),
                row(Some("remote"), "elsewhere", json!({"kind":"tui"})),
            ],
            &[],
        );
        let found = terminals(&live);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "ab-cd");
        assert_eq!(found[0].state, "waiting");
        assert!(found[0].note.is_empty() && found[0].actions.is_empty());
    }

    fn gateway() -> Live {
        listing_of(
            vec![
                row(None, "local1", json!({})),
                row(
                    Some("devbox"),
                    "gw1",
                    json!({"attach": "gw-open devbox gw1", "actions": ["stop", "cancel", "notify"], "running": true, "title": "Fix"}),
                ),
                row(Some("devbox"), "gw-locked", json!({"attach": "gw-open devbox gw-locked", "locked": true})),
                row(Some("island"), "i1", json!({"hint": "ssh island"})),
                row(Some("elsewhere"), "gw1", json!({"attach": "gw-open elsewhere gw1"})),
            ],
            &["devbox", "quiet"],
        )
    }

    #[test]
    fn destinations_name_the_host_then_each_remote_with_what_it_can_do() {
        let all: Vec<_> =
            destinations(&gateway()).into_iter().map(|d| (d.name, d.agents, d.can_start, d.note.is_empty())).collect();
        let expect = |n: &str, a, s, ok| (n.to_owned(), a, s, ok);
        assert_eq!(
            all,
            [
                expect("", 1, true, true),
                expect("devbox", 2, true, true),
                expect("elsewhere", 1, false, false),
                expect("island", 1, false, false),
                expect("quiet", 0, true, true),
            ]
        );
    }

    #[test]
    fn an_unlisted_destination_is_unavailable_but_a_started_one_without_agents_is_empty() {
        let live = gateway();
        assert!(agents_at(&live, "quiet").unwrap().is_empty());
        let e = agents_at(&live, "gone").unwrap_err().to_string();
        assert!(e.contains("gone") && e.contains("unreachable"), "{e}");
    }

    #[test]
    fn rows_keep_their_destination_and_offer_only_what_the_source_advertised() {
        let live = gateway();
        let rows = agents_at(&live, "devbox").unwrap();
        let shape: Vec<_> = rows.iter().map(|r| (r.id.as_str(), r.state.as_str(), r.actions.clone())).collect();
        assert_eq!(
            shape,
            [("gw1", "running", vec!["stop".to_owned(), "cancel".into()]), ("gw-locked", "locked", Vec::new())]
        );
        assert_eq!(rows[0].title, "Fix");
        assert!(rows[0].note.is_empty());
        assert!(rows[1].note.contains("locked"));
        let island = agents_at(&live, "island").unwrap();
        assert_eq!(island[0].note, "Open it with: ssh island");
    }

    #[test]
    fn attaching_uses_the_rows_own_command_for_its_own_destination_only() {
        let live = gateway();
        assert_eq!(attach_target(&live, "devbox", "gw1").unwrap(), "gw-open devbox gw1");
        assert_eq!(attach_target(&live, "elsewhere", "gw1").unwrap(), "gw-open elsewhere gw1");
        for (name, id) in [("devbox", "local1"), ("devbox", "i1"), ("gone", "gw1"), ("", "gw1")] {
            let e = attach_target(&live, name, id).unwrap_err().to_string();
            assert!(e.contains("not listed"), "{name} {id}: {e}");
        }
        assert!(attach_target(&live, "devbox", "gw-locked").unwrap_err().to_string().contains("locked"));
        assert!(attach_target(&live, "island", "i1").unwrap_err().to_string().contains("ssh island"));
    }

    #[test]
    fn a_directory_is_absolute_on_the_destination_or_left_to_it() {
        assert_eq!(dir_args("d", " /srv/a b ").unwrap(), ["--dir", "/srv/a b"]);
        assert!(dir_args("d", "").unwrap().is_empty());
        for bad in ["~/x", "x", "/a\nb", "-r"] {
            assert!(dir_args("d", bad).is_err(), "{bad:?}");
        }
    }

    /// The host side of a stream: one hello, then each call answered by id; returns the lines read.
    async fn peer(server: tokio::io::DuplexStream, via: Via) -> Vec<String> {
        let (r, mut w) = tokio::io::split(server);
        let mut lines = BufReader::new(r).lines();
        let ClientLine::Hello { role, host_only, .. } = from_line(&lines.next_line().await.unwrap().unwrap()).unwrap()
        else {
            panic!("not a hello")
        };
        assert_eq!((role, host_only), if via == Via::Host { (Role::Control, true) } else { (Role::Observe, false) });
        let hello = AgentLine::Hello { wire: WIRE, min_wire: Some(MIN_WIRE), version: "t".into(), host: json!({}) };
        w.write_all(format!("{}\n", to_line(&hello)).as_bytes()).await.unwrap();
        let mut seen = Vec::new();
        while let Some(line) = lines.next_line().await.unwrap() {
            if let Ok(ClientLine::Host { id, call, .. }) = from_line(&line) {
                seen.push(call.clone());
                // A stale reply for an earlier id must not satisfy the call being waited for.
                let stale = AgentLine::HostReply { id: id + 100, result: Ok(json!("stale")) };
                let reply = AgentLine::HostReply { id, result: Ok(json!(call)) };
                w.write_all(format!("{}\n{}\n", to_line(&stale), to_line(&reply)).as_bytes()).await.unwrap();
            } else {
                seen.push("end".into());
            }
        }
        seen
    }

    #[tokio::test]
    async fn calls_run_in_order_on_one_stream_and_each_waits_for_its_own_reply() {
        for via in [Via::Host, Via::Observer] {
            let (client, server) = duplex(1 << 16);
            let peer = tokio::spawn(peer(server, via));
            let calls = vec![("live_sessions".to_owned(), Value::Null), ("new_agent".to_owned(), json!({}))];
            let answers = exchange_many(client, via, calls).await.unwrap();
            assert_eq!(answers, [json!("live_sessions"), json!("new_agent")]);
            assert_eq!(peer.await.unwrap(), ["live_sessions", "new_agent", "end"]);
        }
    }

    #[derive(Default)]
    struct Log {
        commands: Vec<String>,
        /// (command of the stream, call, arguments)
        calls: Vec<(String, String, Value)>,
    }

    #[derive(Clone)]
    struct Gateway {
        log: Arc<Mutex<Log>>,
        live: Arc<Mutex<Value>>,
    }

    impl server::Server for Gateway {
        type Handler = Conn;
        fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Conn {
            Conn { gateway: self.clone(), stdin: HashMap::new() }
        }
    }

    struct Conn {
        gateway: Gateway,
        stdin: HashMap<ChannelId, mpsc::Sender<Vec<u8>>>,
    }

    impl server::Handler for Conn {
        type Error = russh::Error;

        async fn auth_publickey(&mut self, user: &str, _: VerifiedPublicKey<'_>) -> Result<Auth, Self::Error> {
            Ok(if user == "tester" { Auth::Accept } else { Auth::reject() })
        }

        async fn channel_open_session(
            &mut self,
            _: Channel<server::Msg>,
            reply: server::ChannelOpenHandle,
            _: &mut Session,
        ) -> Result<(), Self::Error> {
            reply.accept().await;
            Ok(())
        }

        async fn exec_request(
            &mut self,
            channel: ChannelId,
            data: &[u8],
            session: &mut Session,
        ) -> Result<(), Self::Error> {
            let command = String::from_utf8_lossy(data).into_owned();
            self.gateway.log.lock().unwrap().commands.push(command.clone());
            let handle = session.handle();
            if command.contains(" agent ") {
                session.channel_success(channel)?;
                tokio::spawn(async move {
                    let _ = handle.exit_status_request(channel, 0).await;
                    let _ = handle.eof(channel).await;
                    let _ = handle.close(channel).await;
                });
                return Ok(());
            }
            if !(command.contains("host --stdio") || command.starts_with("gw-open ")) {
                session.channel_failure(channel)?;
                return Ok(());
            }
            session.channel_success(channel)?;
            let (tx, rx) = mpsc::channel(16);
            self.stdin.insert(channel, tx);
            let gateway = self.gateway.clone();
            tokio::spawn(async move {
                let _ = serve(rx, &handle, channel, &command, gateway).await;
                let _ = handle.eof(channel).await;
                let _ = handle.close(channel).await;
            });
            Ok(())
        }

        async fn data(&mut self, channel: ChannelId, data: &[u8], _: &mut Session) -> Result<(), Self::Error> {
            if let Some(tx) = self.stdin.get(&channel) {
                let _ = tx.send(data.to_vec()).await;
            }
            Ok(())
        }

        async fn channel_eof(&mut self, channel: ChannelId, _: &mut Session) -> Result<(), Self::Error> {
            self.stdin.remove(&channel);
            Ok(())
        }
    }

    async fn serve(
        mut rx: mpsc::Receiver<Vec<u8>>,
        handle: &server::Handle,
        channel: ChannelId,
        command: &str,
        gateway: Gateway,
    ) -> anyhow::Result<()> {
        let send = |line: String| async move { handle.data(channel, format!("{line}\n").into_bytes()).await };
        let mut buf = Vec::new();
        let mut first = true;
        while let Some(chunk) = rx.recv().await {
            buf.extend(chunk);
            while let Some(i) = buf.iter().position(|b| *b == b'\n') {
                let line = String::from_utf8(buf.drain(..=i).collect())?;
                match from_line::<ClientLine>(line.trim_end())? {
                    ClientLine::Hello { role, host_only, .. } if first => {
                        first = false;
                        let hello = AgentLine::Hello {
                            wire: WIRE,
                            min_wire: Some(MIN_WIRE),
                            version: "t".into(),
                            host: json!({"profile_home":"/home/tester/.mu/profiles/p"}),
                        };
                        let _ = send(to_line(&hello)).await;
                        if role == Role::Control && !host_only {
                            let _ = send(event_line(WireEvent::Event(AgentEvent::Role {
                                control: true,
                                controller: None,
                            })))
                            .await;
                            let _ = send(event_line(WireEvent::CaughtUp)).await;
                        }
                    }
                    ClientLine::Host { id, call, args } => {
                        gateway.log.lock().unwrap().calls.push((command.to_owned(), call.clone(), args.clone()));
                        let result = match call.as_str() {
                            "live_sessions" if command.ends_with("host --stdio") => json!({
                                "rows": [
                                    row(None, "s_old.jsonl", json!({"kind":"tui"})),
                                    row(None, "s_new.jsonl", json!({"kind":"tui"})),
                                ],
                                "canon": [],
                            }),
                            "session_exists" => json!({"exists":args == "/home/tester/.mu/profiles/p/run/new.sock"}),
                            "live_sessions" => gateway.live.lock().unwrap().clone(),
                            "new_agent" => row(Some("devbox"), "gw2", json!({"attach": "gw-open devbox gw2"})),
                            "remote_action" => json!("done"),
                            "complete_dirs" => json!(["/home/tester/code/"]),
                            "read_bytes" => json!({"size": 5, "data_b64": "aGVsbG8="}),
                            "review_diff" => json!({"scope": "Uncommitted changes", "files": [{
                                "path": "README.md", "plus": 1, "minus": 1, "diff": "@@ -1 +1 @@\n-old\n+hello\n"
                            }]}),
                            _ => json!(null),
                        };
                        let _ = send(to_line(&AgentLine::HostReply { id, result: Ok(result) })).await;
                    }
                    ClientLine::Detach => return Ok(()),
                    _ => {}
                }
            }
        }
        Ok(())
    }

    #[test]
    fn a_destination_is_listed_started_opened_acted_on_and_inspected_where_its_source_runs_them() {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let host_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let pin = host_key.public_key().fingerprint(HashAlg::Sha256).to_string();
        let config = Arc::new(server::Config {
            keys: vec![host_key],
            auth_rejection_time: Duration::from_millis(1),
            auth_rejection_time_initial: Some(Duration::ZERO),
            ..Default::default()
        });
        let listener = rt.block_on(TcpListener::bind(("127.0.0.1", 0))).unwrap();
        let port = listener.local_addr().unwrap().port();
        let live = serde_json::to_value(gateway()).unwrap();
        let mut server = Gateway { log: Arc::default(), live: Arc::new(Mutex::new(live)) };
        let log = server.log.clone();
        let service = rt.spawn(async move {
            let _ = server.run_on_socket(config, &listener).await;
        });
        let wait = |what: &str, ready: &mut dyn FnMut() -> bool| rt.block_on(wait_until(what, ready));

        let client = crate::MobileClient::new().unwrap();
        client.connect("127.0.0.1".into(), port, "tester".into(), pin, "p".into()).unwrap();
        // `agent list` prints nothing: the SSH host's own list is empty, which is not an error.
        assert_eq!(client.destination(), "");
        let names: Vec<_> = client.destinations().unwrap().into_iter().map(|d| d.name).collect();
        assert_eq!(names, ["", "devbox", "elsewhere", "island", "quiet"]);
        assert!(client.select_destination("nowhere".into()).unwrap_err().to_string().contains("not offered"));
        assert_eq!(client.destination(), "");

        client.select_destination("devbox".into()).unwrap();
        assert_eq!(client.destination(), "devbox");
        let overview = client.agent_overview(vec!["/ignored".into()]).unwrap();
        assert_eq!(overview.agents.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["gw1", "gw-locked"]);
        assert!(overview.ended.is_empty() && overview.warnings[0].contains("ended sessions"));

        for refused in [
            client.complete_directories("/srv".into()).map(drop),
            client.resume_session("/s/x_1.jsonl".into(), "/srv".into()).map(drop),
            client.restart_agent("gw1".into()),
            client.start_agent("~/code".into()).map(drop),
            client.review("/srv/app".into()).map(drop),
            client.read_file("/srv/app/README.md".into()).map(drop),
        ] {
            let e = refused.unwrap_err().to_string();
            assert!(e.contains("devbox"), "{e}");
        }
        let before = log.lock().unwrap().calls.len();
        assert!(log.lock().unwrap().calls.iter().all(|(_, call, _)| call == "live_sessions"));

        let started = client.start_agent("/srv/app".into()).unwrap();
        assert_eq!((started.id.as_str(), started.cwd.as_str()), ("gw2", "/srv/app"));
        {
            let log = log.lock().unwrap();
            let (stream, call, args) = &log.calls[before + 1];
            assert_eq!((stream.as_str(), call.as_str()), ("mu --profile 'p' host --stdio --sources", "new_agent"));
            assert_eq!(args, &json!({"remote": "devbox", "args": ["--dir", "/srv/app"]}));
        }

        client.attach("gw1".into(), false).unwrap();
        wait("control through the gateway", &mut || {
            let s = client.snapshot();
            s.ready && s.control
        });
        assert!(log.lock().unwrap().commands.iter().any(|c| c == "gw-open devbox gw1"));
        let review = client.review("/srv/app".into()).unwrap();
        assert_eq!(review.files[0].path, "README.md");
        assert!(client.read_file("/srv/app/README.md".into()).is_ok());
        {
            let log = log.lock().unwrap();
            let on_agent: Vec<_> =
                log.calls.iter().filter(|c| c.0 == "gw-open devbox gw1").map(|c| c.1.as_str()).collect();
            assert_eq!(on_agent, ["review_diff", "read_bytes"]);
        }

        client.stop_agent("gw1".into()).unwrap();
        client.cancel_agent("gw1".into()).unwrap();
        let log_now = log.lock().unwrap();
        let actions: Vec<_> = log_now.calls.iter().filter(|c| c.1 == "remote_action").map(|c| c.2.clone()).collect();
        assert_eq!(
            actions,
            [
                json!({"host": "devbox", "id": "gw1", "action": "stop", "text": null}),
                json!({"host": "devbox", "id": "gw1", "action": "cancel", "text": null}),
            ]
        );
        assert!(
            !log_now
                .commands
                .iter()
                .any(|c| c.contains("attach --stdio") || c.contains(" agent ") && !c.contains("list"))
        );
        drop(log_now);

        // Back on the SSH host: its own commands and its own filesystem again.
        client.select_destination(String::new()).unwrap();
        let local = client.agent_overview(vec![]).unwrap();
        assert!(local.warnings.is_empty(), "{:?}", local.warnings);
        assert_eq!(local.agents.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["new"]);
        assert_eq!(client.complete_directories("/home".into()).unwrap(), ["/home/tester/code/"]);
        client.stop_agent("local1".into()).unwrap();
        assert_eq!(log.lock().unwrap().commands.last().unwrap(), "mu --profile 'p' agent stop 'local1'");
        let log = log.lock().unwrap();
        let direct: Vec<_> = log.calls.iter().filter(|c| c.1 == "complete_dirs").map(|c| c.0.as_str()).collect();
        assert_eq!(direct, ["mu --profile 'p' host --stdio"], "the SSH host's own calls never ask for sources");
        service.abort();
    }
}
