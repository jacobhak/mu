//! Session lists and the jobs panel's sources (table rows "/resume, session picker" and "Jobs panel
//! and Sessions tab"): recent sessions, who owns one, the live sessions, a session file followed from
//! an offset, what sessions cost, and messages to or signals for another session.

use super::local::{Local, Registry};
use super::{Answer, pending, ready};
use mu_common::paths::Home;
use mu_front::host::sessions::{
    ACTION_WAIT, Actions, Maintain, Remote, maintain, remote_rows, run_action, start_on_remote,
};
use mu_session::session::control;
use mu_session::session::inbox;
use mu_session::session::list;
use mu_session::session::owner::{self, Owner};
use mu_session::session::runs::{RunDir, SessionSource};
use mu_session::session::tail::Tail;
use mu_session::session::tree_cost::{self, TreeCost};
use mu_tools::tools::changes;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub use mu_front::host::sessions::{
    AttachTarget, Exists, LIVE_SESSIONS, Live, LiveArgs, LiveRow, MaintainArgs, MaintainResult, MessageArgs, NEW_AGENT,
    NewAgentArgs, RECENT_SESSIONS, REMOTE_ACTION, REMOTE_MAINTAIN, RemoteActionArgs, SEND_MESSAGE, SESSION_COST,
    SESSION_EXISTS, SESSION_OWNER, STOP_SESSION, Spend, StopArgs, SubagentRef, TAIL_READ, TERMINATE_SESSION, TREE_COST,
    TailArgs, TailDelta, TerminateArgs, TreeArgs,
};

/// Most sessions the resume picker lists.
const RECENT_MAX: usize = 200;

/// A phone's view of the session sources: each call reads them afresh and answers only what was asked.
const MOBILE_GATEWAY: &str = "mobile_gateway";

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum MobileArgs {
    /// The remotes by name, with whether each can start an agent.
    Destinations,
    /// One remote's agents.
    Overview { remote: String },
    /// One remote's agents, with only what polling their states needs.
    Watch { remote: String },
    /// The command that opens one agent.
    Attach { remote: String, id: String },
    /// Runs a remote's `new` command with `args`.
    Start { remote: String, args: Vec<String> },
    /// Runs a row's `cancel` or `stop` command.
    Act { remote: String, id: String, action: String },
}

#[derive(Serialize)]
struct MobileRow {
    id: String,
    title: String,
    cwd: String,
    state: &'static str,
    controller: String,
    actions: Vec<String>,
    /// Why the agent cannot be opened; empty when it can.
    note: String,
}

fn mobile_row(row: LiveRow) -> MobileRow {
    let id = row.agent_id();
    let l = row.live;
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
    } else if row.attach.is_none() {
        row.hint.map_or_else(|| "The source gave no way to open this agent.".into(), |h| format!("Open it with: {h}"))
    } else {
        String::new()
    };
    MobileRow {
        id,
        title: row.title.unwrap_or_default(),
        cwd: l.cwd.map(|p| p.display().to_string()).unwrap_or_default(),
        state,
        controller: l.client.map(|c| c.host).unwrap_or_default(),
        actions: row.actions.into_iter().filter(|a| matches!(a.as_str(), "cancel" | "stop")).collect(),
        note,
    }
}

fn mobile_agents(mut found: Remote, remote: &str) -> Result<Vec<MobileRow>, String> {
    found.rows.retain(|r| r.host.as_deref() == Some(remote));
    if found.rows.is_empty() && !found.targets.contains_key(remote) {
        return Err(format!(
            "{remote} is not offered by the gateway right now: its source may be unreachable, untrusted or no longer \
             configured. The agents last shown are kept; refresh to retry."
        ));
    }
    Ok(found.rows.into_iter().map(mobile_row).collect())
}

async fn mobile(home: &Home, sources: &[Vec<String>], dir: &Path, args: MobileArgs) -> Result<Value, String> {
    let mut found = remote_rows(home, sources).await;
    match args {
        MobileArgs::Destinations => {
            let mut names: BTreeSet<&str> = found.targets.keys().map(String::as_str).collect();
            names.extend(found.rows.iter().filter_map(|r| r.host.as_deref()));
            Ok(names
                .into_iter()
                .map(|name| json!({"name": name, "can_start": found.targets.contains_key(name)}))
                .collect())
        }
        MobileArgs::Overview { remote } => Ok(json!({"agents": mobile_agents(found, &remote)?})),
        MobileArgs::Watch { remote } => {
            let agents: Vec<_> = mobile_agents(found, &remote)?
                .into_iter()
                .map(|r| json!({"id": r.id, "title": r.title, "cwd": r.cwd, "state": r.state, "note": r.note}))
                .collect();
            Ok(json!({"agents": agents}))
        }
        MobileArgs::Attach { remote, id } => {
            let mut row = found
                .rows
                .into_iter()
                .find(|r| r.host.as_deref() == Some(remote.as_str()) && r.agent_id() == id)
                .ok_or_else(|| format!("{id} is not listed by {remote} (it may have exited); refresh the list"))?;
            match row.attach.take() {
                Some(command) if !row.live.locked => Ok(json!(command)),
                command => {
                    row.attach = command;
                    Err(format!("{id} on {remote} cannot be opened: {}", mobile_row(row).note))
                }
            }
        }
        MobileArgs::Start { remote, args } => {
            let argv = found.targets.remove(&remote);
            let (row, _) = start_on_remote(home, argv, NewAgentArgs { remote: remote.clone(), args }, dir).await?;
            if row.host.as_deref() != Some(remote.as_str()) {
                return Err(format!(
                    "{remote} started an agent that its source reports on {}; it cannot be opened here",
                    row.host_label()
                ));
            }
            let row = mobile_row(row);
            Ok(json!({"id": row.id, "title": row.title, "cwd": row.cwd}))
        }
        MobileArgs::Act { remote, id, action } => {
            let argv = found
                .actions
                .get(&(remote, id))
                .filter(|_| matches!(action.as_str(), "cancel" | "stop"))
                .and_then(|a| a.argv(&action));
            let Some(argv) = argv else {
                return Err(format!("this row offers no {action}; the list may be out of date"));
            };
            run_action(home, argv, None, None, ACTION_WAIT).await?;
            Ok(Value::Null)
        }
    }
}

/// What one host keeps between calls about sessions.
pub(super) struct Held {
    /// Commands that list agents on other machines (`[sessions] sources`), listed beside this host's.
    /// Fixed at construction; they block, so they run off the UI thread.
    sources: Vec<Vec<String>>,
    /// The commands of the rows of the last refresh, by (host, id).
    actions: RefCell<HashMap<(String, String), Actions>>,
    /// The `new` commands of the last refresh, by the remote's name.
    targets: RefCell<HashMap<String, Vec<String>>>,
    /// The `update` and `status` commands of the last refresh, by the remote's name.
    maintain: RefCell<HashMap<String, Maintain>>,
    /// The reader of the subagents' session files: its state lives on the host between calls.
    spend: RefCell<Option<TreeCost>>,
}

impl Held {
    pub(super) fn new(sources: Vec<Vec<String>>) -> Self {
        Self {
            sources: sources.into_iter().filter(|s| !s.is_empty()).collect(),
            actions: RefCell::default(),
            targets: RefCell::default(),
            maintain: RefCell::default(),
            spend: RefCell::new(Some(TreeCost::default())),
        }
    }
}

pub(super) fn register(r: &mut Registry) {
    r.add(RECENT_SESSIONS, recent_sessions);
    r.add(SESSION_OWNER, session_owner);
    r.add(SESSION_EXISTS, session_exists);
    r.add(LIVE_SESSIONS, live_sessions);
    r.add(TAIL_READ, tail_read);
    r.add(SESSION_COST, session_cost);
    r.add(TREE_COST, tree_cost);
    r.add(SEND_MESSAGE, send_message);
    r.add(STOP_SESSION, stop_session);
    r.add(TERMINATE_SESSION, terminate_session);
    r.add(REMOTE_ACTION, remote_action);
    r.add(NEW_AGENT, new_agent);
    r.add(REMOTE_MAINTAIN, remote_maintain);
    r.add(MOBILE_GATEWAY, mobile_gateway);
    r.add("mobile_recent", super::mobile_recent::mobile_recent);
}

fn mobile_gateway(l: &Rc<Local>, args: Value) -> Answer {
    let l = l.clone();
    pending(args, |a: MobileArgs| {
        let dir = l.cwd();
        async move { mobile(&Home::from_env(), &l.sessions.sources, &dir, a).await }
    })
}

thread_local! {
    /// Where the live sessions come from in a test, instead of this profile's run directory.
    #[cfg(test)]
    pub(crate) static TEST_SOURCE: RefCell<Option<Rc<dyn SessionSource>>> = const { RefCell::new(None) };
}

fn recent_sessions(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    pending(args, |(): ()| {
        let cwd = l.cwd();
        async move {
            Ok(tokio::task::spawn_blocking(move || list::list_recent(&cwd, Some(&cwd), RECENT_MAX))
                .await
                .unwrap_or_default())
        }
    })
}

fn session_owner(_: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |p: PathBuf| Ok::<Owner, String>(owner::owner(&p)))
}

fn session_exists(_: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |p: PathBuf| Ok::<_, String>(Exists { exists: p.exists(), profile_flag: list::profile_flag() }))
}

fn canon(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// The live sessions of `source` other than the process `me`, with their titles (unless known) and
/// modification times.
fn live_rows(source: &dyn SessionSource, me: u32, a: LiveArgs) -> Live {
    let rows = source
        .live_sessions()
        .into_iter()
        .filter(|l| l.pid != me)
        .map(|l| LiveRow {
            parent: l.parent.as_deref().map(canon),
            modified: std::fs::metadata(&l.path).and_then(|m| m.modified()).ok(),
            title: if a.titled.contains(&l.path) { None } else { source.title(&l.path) },
            host: None,
            hint: None,
            attach: None,
            helper: None,
            state_key: None,
            actions: Vec::new(),
            live: l,
        })
        .collect();
    Live {
        rows,
        canon: a.canon.into_iter().map(|p| (p.clone(), canon(&p))).collect(),
        notice: None,
        targets: Vec::new(),
    }
}

fn live_sessions(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    let local = |a: LiveArgs| {
        let me = std::process::id();
        #[cfg(test)]
        if let Some(s) = TEST_SOURCE.with(|s| s.borrow().clone()) {
            return live_rows(s.as_ref(), me, a);
        }
        let mut live = live_rows(&RunDir::profile(), me, a);
        live.notice = changes::unapplied_notice(&l.cwd(), changes::KEPT_AFTER);
        live
    };
    if l.sessions.sources.is_empty() {
        return ready(args, |a: LiveArgs| Ok::<_, String>(local(a)));
    }
    let l = l.clone();
    pending(args, |a: LiveArgs| {
        let mut live = local(a);
        async move {
            let remote = remote_rows(&mu_common::paths::Home::from_env(), &l.sessions.sources).await;
            let mut names: Vec<String> = remote.targets.keys().cloned().collect();
            names.sort();
            live.rows.extend(remote.rows);
            live.targets = names;
            *l.sessions.actions.borrow_mut() = remote.actions;
            *l.sessions.targets.borrow_mut() = remote.targets;
            *l.sessions.maintain.borrow_mut() = remote.maintain;
            Ok::<_, String>(live)
        }
    })
}

pub(crate) fn read_tail(a: TailArgs) -> TailDelta {
    let keep = if a.messages { usize::MAX } else { 0 };
    let mut t = Tail::resume(a.path, keep, a.offset, a.caught_up);
    t.poll();
    TailDelta {
        from: a.offset,
        reset: t.was_reset(),
        messages: t.messages().to_vec(),
        offset: t.offset(),
        cost: t.cost(),
        tokens: t.tokens(),
        context: t.context(),
        caught_up: t.caught_up(),
    }
}

fn tail_read(_: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |a: TailArgs| Ok::<_, String>(read_tail(a)))
}

fn session_cost(_: &Rc<Local>, args: serde_json::Value) -> Answer {
    pending(args, |p: PathBuf| async move {
        tokio::task::spawn_blocking(move || tree_cost::session_cost(&p)).await.map_err(|e| e.to_string())
    })
}

fn spend_of(t: &TreeCost) -> Spend {
    Spend { total: t.total(), costs: t.costs().into_iter().collect() }
}

/// Answers at once when the reader has nothing to do; otherwise reads on a blocking thread.
fn tree_cost(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    let a: TreeArgs = match serde_json::from_value(args) {
        Ok(a) => a,
        Err(e) => return Answer::Ready(Err(format!("bad arguments: {e}"))),
    };
    let Some(mut t) = l.sessions.spend.borrow_mut().take() else {
        return Answer::Ready(Err("the subagent cost reader is busy".into()));
    };
    let children: Vec<_> = a.children.into_iter().map(|c| (c.path, c.running)).collect();
    if !t.due(a.root.as_deref(), &children) {
        let out = spend_of(&t);
        *l.sessions.spend.borrow_mut() = Some(t);
        return Answer::Ready(serde_json::to_value(out).map_err(|e| e.to_string()));
    }
    let l = l.clone();
    Answer::Pending(Box::pin(async move {
        let t = tokio::task::spawn_blocking(move || {
            t.poll(a.root.as_deref(), &children);
            t
        })
        .await
        .unwrap_or_default();
        let out = spend_of(&t);
        *l.sessions.spend.borrow_mut() = Some(t);
        serde_json::to_value(out).map_err(|e| e.to_string())
    }))
}

fn send_message(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |a: MessageArgs| inbox::send(&a.session, Some("mu jobs panel"), &a.text, &l.cwd()))
}

fn stop_session(_: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |a: StopArgs| control::stop_session(&a.session, a.pid, &a.started, &a.kind).map_err(|e| e.to_string()))
}

fn terminate_session(_: &Rc<Local>, args: serde_json::Value) -> Answer {
    ready(args, |a: TerminateArgs| control::terminate_session(&a.session, a.pid, &a.started).map_err(|e| e.to_string()))
}

fn remote_action(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    pending(args, |a: RemoteActionArgs| {
        let argv =
            l.sessions.actions.borrow().get(&(a.host.clone(), a.id.clone())).and_then(|x| x.argv(&a.action).cloned());
        async move {
            let Some(argv) = argv else {
                return Err(format!("this row offers no {}; the list may be out of date", a.action));
            };
            let stdin = (a.action == "notify").then(|| a.text.unwrap_or_default());
            run_action(&mu_common::paths::Home::from_env(), &argv, stdin, None, ACTION_WAIT).await
        }
    })
}

/// Starts an agent on a remote with the source's `new` command (run in this session's directory, with the
/// user's words appended). The first line it prints is a source row for the new agent, which comes back
/// so that the caller can attach to it.
fn new_agent(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    pending(args, |a: NewAgentArgs| {
        let argv = l.sessions.targets.borrow().get(&a.remote).cloned();
        let dir = l.cwd();
        let l = l.clone();
        async move {
            let (row, actions) = start_on_remote(&mu_common::paths::Home::from_env(), argv, a, &dir).await?;
            if let Some(host) = row.host.clone() {
                let id = row.live.path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                l.sessions.actions.borrow_mut().insert((host, id), actions);
            }
            Ok(row)
        }
    })
}

/// Runs the `update` or `status` command the sources offer for a remote (or every remote).
fn remote_maintain(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    pending(args, |a: MaintainArgs| {
        let known = l.sessions.maintain.borrow().clone();
        async move { maintain(&mu_common::paths::Home::from_env(), known, a).await }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_session::session::owner::LiveSession;
    use serde::Serialize;
    use serde::de::DeserializeOwned;
    use serde_json::json;
    use std::time::SystemTime;

    fn round<T: Serialize + DeserializeOwned>(v: T) {
        let sent = serde_json::to_value(&v).unwrap();
        let back: T = serde_json::from_value(sent.clone()).unwrap();
        assert_eq!(serde_json::to_value(&back).unwrap(), sent);
    }

    fn live(path: &str) -> LiveSession {
        LiveSession {
            path: PathBuf::from(path),
            pid: 77,
            print_run: true,
            inbox: false,
            started: "2026-01-01T00:00:00Z".into(),
            kind: Some("print".into()),
            agent: None,
            cwd: Some(PathBuf::from("/work")),
            parent: Some(PathBuf::from("/s/p.jsonl")),
            abort: false,
            waiting: false,
            locked: false,
            client: None,
            clients: Vec::new(),
            running: false,
        }
    }

    #[test]
    fn the_reply_types_survive_the_wire() {
        round(Exists { exists: true, profile_flag: "--profile x ".into() });
        round(Live {
            rows: vec![LiveRow {
                live: live("/s/a.jsonl"),
                parent: Some("/s/p.jsonl".into()),
                modified: Some(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(5)),
                title: Some("t".into()),
                host: Some("cluster".into()),
                hint: Some("mu-remote cluster".into()),
                attach: Some("mu-remote connect cluster a".into()),
                helper: Some("mu-remote helper cluster a".into()),
                state_key: Some("/k".into()),
                actions: vec!["stop".into()],
            }],
            canon: vec![("/a".into(), "/b".into())],
            notice: Some("n".into()),
            targets: vec!["cluster".into()],
        });
        round(TailDelta {
            from: 3,
            reset: true,
            messages: vec![],
            offset: 9,
            cost: 0.5,
            tokens: 12,
            context: Some(10),
            caught_up: true,
        });
        round(Spend { total: 0.75, costs: vec![("/s/k.jsonl".into(), 0.75)] });
        round(TreeArgs { root: None, children: vec![SubagentRef { path: "/s/k.jsonl".into(), running: true }] });
        round(Owner::Live { pid: 1, print_run: true, inbox: false, started: "s".into() });
        round(Owner::Unknown);
    }

    #[test]
    fn a_tail_delta_from_an_older_host_has_no_context() {
        let delta: TailDelta = serde_json::from_value(json!({
            "from": 0, "reset": false, "messages": [], "offset": 9, "cost": 0.5, "tokens": 12, "caught_up": true
        }))
        .unwrap();
        assert_eq!(delta.context, None);
    }

    #[test]
    fn a_tail_delta_reports_latest_context_without_messages() {
        let p = std::env::temp_dir().join(format!("mu-host-tail-{}.jsonl", uuid::Uuid::new_v4()));
        let assistant = |input, cache_read, cache_write, output| {
            json!({
                "type": "message",
                "message": {
                    "role": "assistant", "api": "a", "provider": "p", "model": "m", "timestamp": 1,
                    "content": [], "stopReason": "stop",
                    "usage": {"input": input, "cacheRead": cache_read, "cacheWrite": cache_write, "output": output}
                }
            })
        };
        let log = format!("{}\n{}\n", assistant(200, 0, 0, 10), assistant(5, 30, 50, 20));
        let args = |offset, messages| TailArgs { path: p.clone(), offset, caught_up: offset > 0, messages };
        std::fs::write(&p, &log).unwrap();
        let usage = read_tail(args(0, false));
        assert!(usage.messages.is_empty());
        assert_eq!((usage.context, usage.tokens), (Some(85), 315));
        let with_messages = read_tail(args(0, true));
        assert_eq!(with_messages.messages.len(), 2);
        assert_eq!(with_messages.context, usage.context);

        let user = r#"{"type":"message","message":{"role":"user","content":"hi","timestamp":2}}"#;
        std::fs::write(&p, format!("{log}{user}\n")).unwrap();
        let next = read_tail(args(usage.offset, false));
        assert!(next.offset > usage.offset && !next.reset);
        assert_eq!((next.context, next.tokens), (None, 0));
        std::fs::remove_file(p).unwrap();
    }

    #[test]
    fn a_tail_delta_carries_messages_and_resumes_from_its_offset() {
        let d = std::env::temp_dir().join(format!("mu-host-tail-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("s.jsonl");
        let user = |t: &str| {
            format!(
                "{}\n",
                json!({"type":"message","id":"u","parentId":null,"message":{"role":"user","content":t,"timestamp":1}})
            )
        };
        std::fs::write(&p, user("one")).unwrap();
        let args = |offset, caught_up, messages| TailArgs { path: p.clone(), offset, caught_up, messages };
        let first = read_tail(args(0, false, true));
        assert_eq!((first.messages.len(), first.caught_up, first.reset), (1, true, false));
        std::fs::write(&p, format!("{}{}", user("one"), user("two"))).unwrap();
        let next = read_tail(args(first.offset, true, true));
        assert_eq!((next.from, next.messages.len()), (first.offset, 1));
        assert!(read_tail(args(0, false, false)).messages.is_empty(), "totals only");
        std::fs::write(&p, user("x")).unwrap();
        let shrunk = read_tail(args(next.offset, true, true));
        assert!(shrunk.reset && shrunk.messages.len() == 1, "{shrunk:?}");
    }

    #[tokio::test]
    async fn a_phone_gets_only_what_it_asked_of_the_sources() {
        let tmp = mu_testutil::tmp();
        let (source, log) = (tmp.path().join("source.sh"), tmp.path().join("ran"));
        let ran = format!("echo \"$@\" >> '{}'", log.display());
        let new = tmp.path().join("new.sh");
        mu_testutil::write_executable(&new, format!("#!/bin/sh\n{ran}\necho '{{\"id\":\"n1\",\"cwd\":\"/n\"}}'\n"));
        let rows = [
            json!({"id": "a1", "host": "devbox", "cwd": "/w", "title": "Fix", "running": true, "attach": "open a1",
                "client": {"host": "laptop", "since": 1}, "stop": ["sh", "-c", ran, "sh", "stop-a1"],
                "notify": ["true"]}),
            json!({"id": "l1", "host": "devbox", "locked": true, "attach": "open l1"}),
            json!({"id": "h1", "host": "island", "hint": "ssh island"}),
            json!({"remote": "devbox", "new": [new]}),
            json!({"remote": "quiet", "new": [new]}),
        ];
        let body: String =
            rows.iter().map(|r| format!("echo {}\n", mu_common::text::sh_quote(&r.to_string()))).collect();
        mu_testutil::write_executable(&source, format!("#!/bin/sh\n{body}"));
        let sources = vec![vec![source.display().to_string()]];
        let ask = async |args: Value| {
            let args = serde_json::from_value(args).map_err(|e| e.to_string())?;
            mobile(&Home::from_env(), &sources, tmp.path(), args).await
        };

        assert_eq!(
            ask(json!({"op": "destinations"})).await.unwrap(),
            json!([
                {"name": "devbox", "can_start": true},
                {"name": "island", "can_start": false},
                {"name": "quiet", "can_start": true},
            ])
        );
        assert_eq!(
            ask(json!({"op": "overview", "remote": "devbox"})).await.unwrap(),
            json!({"agents": [
                {"id": "a1", "title": "Fix", "cwd": "/w", "state": "running", "controller": "laptop",
                    "actions": ["stop"], "note": ""},
                {"id": "l1", "title": "", "cwd": "", "state": "locked", "controller": "", "actions": [],
                    "note": "The agent's state is locked; unlock it from a client on the destination \
                             (not supported through a gateway here)."},
            ]})
        );
        assert_eq!(ask(json!({"op": "overview", "remote": "quiet"})).await.unwrap(), json!({"agents": []}));
        assert!(ask(json!({"op": "overview", "remote": "gone"})).await.unwrap_err().contains("not offered"));
        assert_eq!(
            ask(json!({"op": "watch", "remote": "devbox"})).await.unwrap(),
            json!({"agents": [
                {"id": "a1", "title": "Fix", "cwd": "/w", "state": "running", "note": ""},
                {"id": "l1", "title": "", "cwd": "", "state": "locked",
                    "note": "The agent's state is locked; unlock it from a client on the destination \
                             (not supported through a gateway here)."},
            ]})
        );
        assert_eq!(ask(json!({"op": "watch", "remote": "quiet"})).await.unwrap(), json!({"agents": []}));
        assert!(ask(json!({"op": "watch", "remote": "gone"})).await.unwrap_err().contains("not offered"));

        assert_eq!(ask(json!({"op": "attach", "remote": "devbox", "id": "a1"})).await.unwrap(), json!("open a1"));
        for (remote, id, why) in
            [("devbox", "l1", "locked"), ("island", "h1", "ssh island"), ("island", "a1", "not listed")]
        {
            let e = ask(json!({"op": "attach", "remote": remote, "id": id})).await.unwrap_err();
            assert!(e.contains(why), "{remote} {id}: {e}");
        }

        for (id, action) in [("a1", "cancel"), ("a1", "notify"), ("h1", "stop")] {
            let e = ask(json!({"op": "act", "remote": "devbox", "id": id, "action": action})).await.unwrap_err();
            assert!(e.contains("offers no"), "{id} {action}: {e}");
        }
        assert!(!log.exists(), "nothing ran for a refused action or a read");
        let stop = json!({"op": "act", "remote": "devbox", "id": "a1", "action": "stop"});
        assert_eq!(ask(stop).await.unwrap(), Value::Null);
        let start = json!({"op": "start", "remote": "devbox", "args": ["--dir", "/srv"]});
        assert_eq!(ask(start).await.unwrap(), json!({"id": "n1", "title": "", "cwd": "/n"}));
        assert!(ask(json!({"op": "start", "remote": "island", "args": []})).await.unwrap_err().contains("not offer"));
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "stop-a1\n--dir /srv\n");
    }

    #[test]
    fn the_live_list_leaves_out_this_process_and_reads_titles_once() {
        struct Fixed(Vec<LiveSession>);
        impl SessionSource for Fixed {
            fn live_sessions(&self) -> Vec<LiveSession> {
                self.0.clone()
            }
            fn title(&self, s: &Path) -> Option<String> {
                Some(format!("title of {}", s.display()))
            }
        }
        let (mut me, other, known) = (live("/s/me.jsonl"), live("/s/other.jsonl"), live("/s/known.jsonl"));
        me.pid = 5;
        let src = Fixed(vec![me, other, known]);
        let out =
            live_rows(&src, 5, LiveArgs { titled: vec!["/s/known.jsonl".into()], canon: vec!["/no/such/path".into()] });
        let got: Vec<_> = out.rows.iter().map(|r| (r.live.path.display().to_string(), r.title.clone())).collect();
        assert_eq!(
            got,
            [
                ("/s/other.jsonl".to_string(), Some("title of /s/other.jsonl".to_string())),
                ("/s/known.jsonl".to_string(), None)
            ]
        );
        assert_eq!(out.canon, [(PathBuf::from("/no/such/path"), PathBuf::from("/no/such/path"))]);
        assert_eq!(out.rows[0].parent, Some(PathBuf::from("/s/p.jsonl")));
    }
}
