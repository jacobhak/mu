//! Destinations behind the SSH host: the agents that its `[sessions] sources` (contract D) reach. The sources, and
//! their `new` and action commands, run on the SSH host inside `mu host --stdio --sources`, and a source's `attach`
//! command runs there over SSH. Each call asks the host only for what it shows. Nothing here touches the SSH host's
//! own agents or files when a destination is selected.

use std::sync::Arc;

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::lifecycle::{AgentStatus, Overview, gateway_calls, gateway_calls_on};
use crate::{Agent, Host, MobileClient, MobileError, Route, failed, ssh};

/// The host call behind every gateway operation.
const MOBILE_GATEWAY: &str = "mobile_gateway";

/// A place agents can be listed, opened and (when `can_start`) started.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Destination {
    /// The source's remote name; empty for the SSH host itself. Pass it to `select_destination`.
    pub name: String,
    pub label: String,
    /// The gateway advertises a command that starts agents here.
    pub can_start: bool,
    /// What is missing, when something is; empty otherwise.
    pub note: String,
}

#[derive(Deserialize)]
struct Remote {
    name: String,
    can_start: bool,
}

#[derive(Deserialize)]
struct Listing {
    agents: Vec<Row>,
}

#[derive(Deserialize)]
struct Row {
    id: String,
    title: String,
    cwd: String,
    state: String,
    controller: String,
    actions: Vec<String>,
    note: String,
}

impl From<Row> for AgentStatus {
    fn from(r: Row) -> Self {
        AgentStatus {
            id: r.id,
            title: r.title,
            cwd: r.cwd,
            started: 0,
            state: r.state,
            controller: r.controller,
            actions: r.actions,
            note: r.note,
        }
    }
}

/// The error for something a destination's sources cannot do.
pub(crate) fn unsupported(name: &str, what: &str) -> MobileError {
    failed(format!(
        "{what} is not available through {name}: its session source offers no such operation. \
         Use a terminal on {name}, or select the SSH host's own agents."
    ))
}

fn call(request: Value) -> Vec<(String, Value)> {
    vec![(MOBILE_GATEWAY.to_owned(), request)]
}

fn answer<T: DeserializeOwned>(answers: Vec<Value>) -> Result<T> {
    let value = answers.into_iter().next().context("the gateway answered nothing")?;
    serde_json::from_value(value).context("unreadable answer from the gateway")
}

pub(crate) async fn ask<T: DeserializeOwned>(host: &Host, request: Value) -> Result<T> {
    answer(gateway_calls(host, call(request)).await?)
}

pub(crate) async fn overview(host: &Host, name: &str) -> Result<Overview> {
    let listing: Listing = ask(host, json!({"op": "overview", "remote": name})).await?;
    Ok(Overview {
        agents: listing.agents.into_iter().map(AgentStatus::from).collect(),
        sources: true,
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
    #[derive(Deserialize)]
    struct Started {
        id: String,
        title: String,
        cwd: String,
    }
    let request = json!({"op": "start", "remote": name, "args": dir_args(name, dir)?});
    let started: Started = ask(host, request).await?;
    let cwd = match dir.trim() {
        "" => started.cwd,
        dir => dir.to_owned(),
    };
    Ok(Agent { id: started.id, title: started.title, cwd })
}

/// Runs the row's own `cancel` or `stop` command, where the source ran it.
pub(crate) async fn act(host: &Host, name: &str, id: &str, action: &str) -> Result<()> {
    let request = json!({"op": "act", "remote": name, "id": id, "action": action});
    ask(host, request).await.with_context(|| format!("{action} on {name}"))
}

/// The command the SSH host runs to open the agent `id` of `name`, from a fresh listing on `connection`.
pub(crate) async fn attach_command(
    connection: &ssh::Connection,
    profile: &str,
    name: &str,
    id: &str,
) -> Result<String> {
    let request = json!({"op": "attach", "remote": name, "id": id});
    answer(gateway_calls_on(connection, profile, call(request)).await?)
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
}

#[uniffi::export]
impl MobileClient {
    /// The SSH host and the remotes its sources reach, as the gateway reports them now.
    pub fn destinations(&self) -> Result<Vec<Destination>, MobileError> {
        let host = self.host()?;
        let remotes: Vec<Remote> = self.block(ask(&host, json!({"op": "destinations"})))?;
        let this = Destination { name: String::new(), label: "This host".into(), can_start: true, note: String::new() };
        let remotes = remotes.into_iter().map(|r| Destination {
            label: r.name.clone(),
            note: if r.can_start {
                String::new()
            } else {
                "Starting agents is not offered here: the source advertised no start command, \
                 or the remote did not answer."
                    .into()
            },
            name: r.name,
            can_start: r.can_start,
        });
        Ok(std::iter::once(this).chain(remotes).collect())
    }

    /// Where agents are listed, started and opened until the next selection: empty for the SSH host itself.
    pub fn destination(&self) -> String {
        match self.host().map(|h| h.route.clone()) {
            Ok(Route::Remote(name)) => name,
            _ => String::new(),
        }
    }

    /// Switches to `name` (empty: the SSH host itself), drops the open session and returns its live agents. A name
    /// the gateway does not list is an error.
    pub fn select_destination(&self, name: String) -> Result<Overview, MobileError> {
        let route = if name.is_empty() { Route::Direct } else { Route::Remote(name) };
        let host = self.host()?.at(route);
        let shown = self.block(async {
            match &host.route {
                Route::Direct => host.connection.list(&host.profile).await,
                Route::Remote(name) => overview(&host, name).await,
            }
        })?;
        let mut state = self.state.lock().unwrap();
        state.session = None;
        state.host = Some(Arc::new(host));
        Ok(shown)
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
                let listing = command == "mu --profile 'p' agent list --json --mobile";
                tokio::spawn(async move {
                    if listing {
                        let row = json!({"id": "new", "kind": "tui", "cwd": "/srv/app", "state": "idle"});
                        let out = format!("{}\n", json!({"sources": true, "agents": [row]}));
                        let _ = handle.data(channel, out.into_bytes()).await;
                    }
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
    fn answer(call: &str, args: &Value) -> Result<Value, String> {
        let row = |id: &str, state: &str, actions: Value, note: &str| {
            json!({"id": id, "title": "", "cwd": "/srv/app", "state": state, "controller": "", "actions": actions,
                "note": note})
        };
        Ok(match (call, args["op"].as_str()) {
            ("mobile_gateway", Some("destinations")) => {
                json!([{"name": "devbox", "can_start": true}, {"name": "elsewhere", "can_start": false}])
            }
            ("mobile_gateway", Some("overview")) if args["remote"] == "devbox" => json!({"agents": [
                row("gw1", "running", json!(["stop", "cancel"]), ""),
                row("gw-locked", "locked", json!([]), "locked"),
            ]}),
            ("mobile_gateway", Some("overview")) => return Err("nowhere is not offered".into()),
            ("mobile_gateway", Some("watch")) => json!({"agents": [
                {"id":"gw-locked", "title":"", "cwd":"/srv/app", "state":"locked", "note":"locked"}
            ]}),
            ("mobile_gateway", Some("attach")) => json!("gw-open devbox gw1"),
            ("mobile_gateway", Some("start")) => json!({"id": "gw2", "title": "", "cwd": ""}),
            ("mobile_recent", _) => json!({
                "ended": [
                    {"path": "/s/t_b.jsonl", "title": "b", "cwd": "/b", "modified": 2},
                    {"path": "/s/t_a.jsonl", "title": "a", "cwd": "/a", "modified": 1},
                ],
                "warnings": ["/bad: unreadable"],
            }),
            ("complete_dirs", _) => json!(["/home/tester/code/"]),
            ("read_bytes", _) => json!({"size": 5, "data_b64": "aGVsbG8="}),
            ("review_diff", _) => json!({"scope": "Uncommitted changes", "files": [{
                "path": "README.md", "plus": 1, "minus": 1, "diff": "@@ -1 +1 @@\n-old\n+hello\n"
            }]}),
            _ => Value::Null,
        })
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
                        let _ = send(to_line(&AgentLine::HostReply { id, result: answer(&call, &args) })).await;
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
        let mut server = Gateway { log: Arc::default() };
        let log = server.log.clone();
        let service = rt.spawn(async move {
            let _ = server.run_on_socket(config, &listener).await;
        });
        let wait = |what: &str, ready: &mut dyn FnMut() -> bool| rt.block_on(wait_until(what, ready));
        let commands_since = |n: usize| log.lock().unwrap().commands[n..].to_vec();
        let calls_since = |n: usize| log.lock().unwrap().calls[n..].to_vec();
        let ids = |o: &Overview| o.agents.iter().map(|a| a.id.clone()).collect::<Vec<_>>();
        let list = "mu --profile 'p' agent list --json --mobile";

        let client = crate::MobileClient::new().unwrap();
        client.connect("127.0.0.1".into(), port, "tester".into(), pin, "p".into()).unwrap();
        assert_eq!(client.destination(), "");
        assert_eq!(commands_since(0), [list]);

        let all: Vec<_> = client.destinations().unwrap().into_iter().map(|d| (d.name, d.can_start)).collect();
        assert_eq!(all, [(String::new(), true), ("devbox".into(), true), ("elsewhere".into(), false)]);
        assert!(client.select_destination("nowhere".into()).unwrap_err().to_string().contains("not offered"));
        assert_eq!(client.destination(), "");

        let shown = client.select_destination("devbox".into()).unwrap();
        assert_eq!(client.destination(), "devbox");
        assert_eq!(ids(&shown), ["gw1", "gw-locked"]);
        assert!(shown.ended.is_empty() && shown.warnings[0].contains("ended sessions"));
        assert_eq!(client.agent_overview().unwrap(), shown);
        assert_eq!(client.workspace_agents().unwrap()[0].note, "locked");
        assert_eq!(client.with_recent(shown.clone(), vec!["/a".into()]).unwrap(), shown);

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

        let started = client.start_agent("/srv/app".into()).unwrap();
        assert_eq!((started.id.as_str(), started.cwd.as_str()), ("gw2", "/srv/app"));

        client.attach("gw1".into(), false).unwrap();
        wait("control through the gateway", &mut || {
            let s = client.snapshot();
            s.ready && s.control
        });
        assert!(commands_since(0).iter().any(|c| c == "gw-open devbox gw1"));
        let review = client.review("/srv/app".into()).unwrap();
        assert_eq!(review.files[0].path, "README.md");
        assert!(client.read_file("/srv/app/README.md".into()).is_ok());
        let on_agent: Vec<_> =
            calls_since(0).into_iter().filter(|c| c.0 == "gw-open devbox gw1").map(|c| c.1).collect();
        assert_eq!(on_agent, ["review_diff", "read_bytes"]);

        client.stop_agent("gw1".into()).unwrap();
        client.cancel_agent("gw1".into()).unwrap();
        let asked: Vec<_> = calls_since(0)
            .into_iter()
            .filter(|c| c.0 == "mu --profile 'p' host --stdio --sources")
            .map(|c| (c.1, c.2))
            .collect();
        let expected = [
            json!({"op": "destinations"}),
            json!({"op": "overview", "remote": "nowhere"}),
            json!({"op": "overview", "remote": "devbox"}),
            json!({"op": "overview", "remote": "devbox"}),
            json!({"op": "watch", "remote": "devbox"}),
            json!({"op": "start", "remote": "devbox", "args": ["--dir", "/srv/app"]}),
            json!({"op": "attach", "remote": "devbox", "id": "gw1"}),
            json!({"op": "act", "remote": "devbox", "id": "gw1", "action": "stop"}),
            json!({"op": "act", "remote": "devbox", "id": "gw1", "action": "cancel"}),
        ]
        .map(|args| ("mobile_gateway".to_owned(), args));
        assert_eq!(asked, expected);
        assert!(commands_since(1).iter().all(|c| c.ends_with("host --stdio --sources") || c.starts_with("gw-open ")));

        // Back on the SSH host: one listing, then its own commands and filesystem.
        let (commands, calls) = (commands_since(0).len(), calls_since(0).len());
        let local = client.select_destination(String::new()).unwrap();
        assert_eq!(ids(&local), ["new"]);
        assert!(local.agents[0].actions.is_empty() && local.ended.is_empty() && local.warnings.is_empty());
        assert_eq!(commands_since(commands), [list]);
        assert!(calls_since(calls).is_empty());

        let enriched = client.with_recent(local.clone(), vec!["/a".into(), "/b".into()]).unwrap();
        assert_eq!(enriched.agents, local.agents);
        assert_eq!(enriched.ended.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["b", "a"]);
        assert_eq!(enriched.warnings, ["/bad: unreadable"]);
        assert_eq!(commands_since(commands + 1), ["mu --profile 'p' host --stdio"]);
        assert_eq!(
            calls_since(calls),
            [(
                "mu --profile 'p' host --stdio".to_owned(),
                "mobile_recent".to_owned(),
                json!({"dirs": ["/a", "/b"], "live": ["new"]})
            )]
        );
        assert_eq!(client.complete_directories("/home".into()).unwrap(), ["/home/tester/code/"]);
        client.stop_agent("local1".into()).unwrap();
        assert_eq!(commands_since(0).last().unwrap(), "mu --profile 'p' agent stop 'local1'");
        service.abort();
    }
}
