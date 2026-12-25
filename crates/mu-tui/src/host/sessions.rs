//! Session lists and the jobs panel's sources (table rows "/resume, session picker" and "Jobs panel
//! and Sessions tab"): recent sessions, who owns one, the live sessions, a session file followed from
//! an offset, what sessions cost, and messages to or signals for another session.

use super::local::{Local, Registry};
use super::{Answer, pending, ready};
use mu_front::host::sessions::{ACTION_WAIT, Actions, Maintain, maintain, remote_rows, run_action, start_on_remote};
use mu_session::session::control;
use mu_session::session::inbox;
use mu_session::session::lifecycle::Store;
use mu_session::session::list;
use mu_session::session::owner::{self, Owner};
use mu_session::session::runs::{RunDir, SessionSource};
use mu_session::session::tail::Tail;
use mu_session::session::tree_cost::{self, TreeCost};
use std::cell::RefCell;
use std::collections::HashMap;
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
    r.add("mobile_recent", super::mobile_recent::mobile_recent);
    r.add(mu_front::host::sessions::SESSION_ARCHIVE, session_archive);
    r.add(mu_base::lifecycle::SESSION_LIST, session_list);
    r.add(mu_base::lifecycle::SESSION_ACTION, session_action);
}

fn lifecycle_store() -> Store {
    Store::new(mu_common::paths::Home::from_env())
}

fn session_list(_: &Rc<Local>, args: serde_json::Value) -> Answer {
    pending(args, |args: mu_base::lifecycle::ListArgs| async move {
        tokio::task::spawn_blocking(move || lifecycle_store().list(&args))
            .await
            .map_err(|e| format!("cannot list the sessions: {e}"))?
    })
}

fn session_action(_: &Rc<Local>, args: serde_json::Value) -> Answer {
    pending(args, |args: mu_base::lifecycle::ActionArgs| async move {
        if mu_base::lifecycle::tool_invoked() {
            return Err(mu_base::lifecycle::TOOL_REFUSAL.into());
        }
        tokio::task::spawn_blocking(move || lifecycle_store().act(&args, jiff::Timestamp::now().as_second()))
            .await
            .map_err(|e| format!("cannot change the session: {e}"))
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

fn session_archive(_: &Rc<Local>, args: serde_json::Value) -> Answer {
    use mu_front::host::sessions::{ArchiveArgs, session_archive};

    pending(args, |args: ArchiveArgs| async move {
        tokio::task::spawn_blocking(move || {
            session_archive(&mu_common::paths::Home::from_env(), args, |path| {
                let info = list::info(Path::new(path))?;
                let title = info.title.filter(|title| !title.trim().is_empty()).unwrap_or(info.first_prompt);
                Some((title, info.cwd?.to_str()?.to_owned()))
            })
        })
        .await
        .map_err(|e| format!("cannot read the session archive: {e}"))?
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
    Live { rows, canon: a.canon.into_iter().map(|p| (p.clone(), canon(&p))).collect(), targets: Vec::new() }
}

fn live_sessions(l: &Rc<Local>, args: serde_json::Value) -> Answer {
    let local = |a: LiveArgs| {
        let me = std::process::id();
        #[cfg(test)]
        if let Some(s) = TEST_SOURCE.with(|s| s.borrow().clone()) {
            return live_rows(s.as_ref(), me, a);
        }
        live_rows(&RunDir::profile(), me, a)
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
                hint: Some("mu remote open cluster".into()),
                attach: Some("mu remote connect cluster a".into()),
                helper: Some("mu remote helper cluster a".into()),
                state_key: Some("/k".into()),
                actions: vec!["stop".into()],
            }],
            canon: vec![("/a".into(), "/b".into())],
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
