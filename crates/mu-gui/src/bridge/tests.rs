//! The bridge against a scripted agent: a shell script on the other end of the link that says what the
//! agent's lines are, as `mu_front::attach`'s own tests do, so no `mu` binary is needed.

use super::*;
use mu_base::events::{Answer, AskOption, AskQuestion};
use mu_base::wire::{AgentLine, WIRE, WireEvent, to_line};
use mu_common::paths::Home;
use mu_front::host::startup::DETACH;
use serde_json::json;
use std::future::Future;
use std::path::Path;
use std::time::Duration;

fn block<F: Future>(f: F) -> F::Output {
    mu_base::runtime::current_thread_runtime().unwrap().block_on(f)
}

fn line(l: &AgentLine) -> String {
    format!("{}\n", to_line(l))
}

fn hello() -> AgentLine {
    let host = json!({"home": "/h", "profile_home": "/p", "tmp": "/t", "cwd": "/work"});
    AgentLine::Hello { wire: WIRE, min_wire: None, version: "x".into(), host }
}

fn event(e: AgentEvent) -> AgentLine {
    AgentLine::Event(WireEvent::Event(e))
}

/// The id `settle_state`'s first host call carries (`HostCalls` counts down from `u64::MAX`).
const SETTLE_ID: u64 = u64::MAX - 1;

fn reply(id: u64, result: Reply) -> AgentLine {
    AgentLine::HostReply { id, result }
}

fn write(dir: &Path, name: &str, text: String) {
    std::fs::write(dir.join(name), text).unwrap();
}

/// A link to a script: it answers the hello, settles the state (an agent without the call), then runs
/// `rest` with the files of `dir` at hand.
fn script(dir: &Path, rest: &str) -> Link {
    let settle = reply(SETTLE_ID, Err("no such call".into()));
    script_settling(dir, settle, None, rest)
}

/// `script`, with the reply to the state status call and the client's state key.
fn script_settling(dir: &Path, settle: AgentLine, key: Option<&Path>, rest: &str) -> Link {
    write(dir, "hello", line(&hello()));
    write(dir, "settle", line(&settle));
    let body = format!("cd '{}'; read _h; cat hello; read _s; cat settle; {rest}", dir.display());
    Link::new(&Home::from_env(), body, key.map(Path::to_path_buf))
}

/// A link whose first run is answered `Busy` (and the hello it got kept in `first`), and whose later runs
/// are `script`s (the hello of the second kept in `second`).
fn busy_first(dir: &Path, rest: &str) -> Link {
    write(dir, "busy", line(&AgentLine::Busy { host: "laptop".into(), since: 7 }));
    write(dir, "hello", line(&hello()));
    write(dir, "settle", line(&reply(SETTLE_ID, Err("no such call".into()))));
    let body = format!(
        "cd '{}'; read h; if [ -e taken ]; then echo \"$h\" > second; cat hello; read _s; cat settle; {rest}; \
         else echo \"$h\" > first; touch taken; cat busy; fi",
        dir.display()
    );
    Link::new(&Home::from_env(), body, None)
}

async fn next(session: &mut Session) -> SessionOut {
    tokio::time::timeout(Duration::from_secs(20), session.output.recv())
        .await
        .expect("the session said nothing in time")
        .expect("the session's output closed")
}

/// Messages until `pick` returns something; the others are dropped.
async fn until<T>(session: &mut Session, mut pick: impl FnMut(SessionOut) -> Option<T>) -> T {
    loop {
        let message = next(session).await;
        assert!(!matches!(message, SessionOut::Ended(_)), "the session ended first");
        if let Some(t) = pick(message) {
            return t;
        }
    }
}

fn connected(m: SessionOut) -> Option<()> {
    matches!(m, SessionOut::Connected(_)).then_some(())
}

fn exited(m: SessionOut) -> Option<()> {
    matches!(m, SessionOut::Event(AgentEvent::Exit)).then_some(())
}

#[test]
fn a_busy_agent_is_asked_about_and_taken_over_when_the_user_says_so() {
    block(async {
        let dir = mu_testutil::tmp();
        let d = dir.path();
        let mut session = Session::start(busy_first(d, "cat /dev/null")).unwrap();
        let reply = until(&mut session, |m| match m {
            SessionOut::Event(AgentEvent::Ask { questions, reply }) => {
                assert!(
                    questions[0].question.starts_with("laptop has this session since"),
                    "{}",
                    questions[0].question
                );
                Some(reply)
            }
            _ => None,
        })
        .await;
        reply.send(Some(vec![Answer::Options(vec!["Take it over".into()])])).unwrap();
        until(&mut session, connected).await;
        let (first, second) = (read(d, "first"), read(d, "second"));
        assert!(first.contains("\"take\":false"), "{first}");
        assert!(second.contains("\"take\":true"), "{second}");
        let first: serde_json::Value = serde_json::from_str(&first).unwrap();
        let second: serde_json::Value = serde_json::from_str(&second).unwrap();
        let id = session.client_id().unwrap();
        assert_eq!(first["hello"]["client"], id);
        assert_eq!(second["hello"]["client"], id, "the bridge keeps its id when retrying");
        let other_dir = mu_testutil::tmp();
        let mut other = Session::start(script(other_dir.path(), "cat >/dev/null")).unwrap();
        until(&mut other, connected).await;
        assert_ne!(other.client_id(), Some(id), "a separate bridge has a separate id");
    });
}

#[test]
fn a_busy_agent_is_left_alone_when_the_user_quits() {
    block(async {
        let dir = mu_testutil::tmp();
        let mut session = Session::start(busy_first(dir.path(), "cat /dev/null")).unwrap();
        let reply = until(&mut session, |m| match m {
            SessionOut::Event(AgentEvent::Ask { reply, .. }) => Some(reply),
            _ => None,
        })
        .await;
        reply.send(Some(vec![Answer::Options(vec!["Quit".into()])])).unwrap();
        assert!(matches!(next(&mut session).await, SessionOut::Ended(Ended::Over)));
        assert!(!dir.path().join("second").exists(), "no second connection was made");
    });
}

#[test]
fn an_agent_without_a_state_key_asks_in_the_dialog_before_setting_one_up() {
    block(async {
        let dir = mu_testutil::tmp();
        let d = dir.path();
        std::fs::write(d.join("id"), "private").unwrap();
        std::fs::write(d.join("id.pub"), "ssh-ed25519 AAAA test@laptop\n").unwrap();
        let status = json!({"enabled": true, "initialised": false, "locked": false, "kind": null});
        let settle = reply(SETTLE_ID, Ok(status));
        // The agent would read a `state_init` call after a yes; after a no nothing more is sent.
        let link = script_settling(d, settle, Some(&d.join("id")), "cat /dev/null");
        let mut session = Session::start(link).unwrap();
        let reply = until(&mut session, |m| match m {
            SessionOut::Event(AgentEvent::Ask { questions, reply }) => {
                assert!(
                    questions[0].question.starts_with("Encrypt the agent's credentials"),
                    "{}",
                    questions[0].question
                );
                assert!(!questions[0].question.contains("[y/N]"));
                assert!(questions[0].confirm);
                Some(reply)
            }
            _ => None,
        })
        .await;
        reply.send(Some(vec![Answer::Options(vec!["No".into()])])).unwrap();
        until(&mut session, connected).await;
    });
}

fn read(dir: &Path, name: &str) -> String {
    std::fs::read_to_string(dir.join(name)).unwrap()
}

#[test]
fn a_link_that_is_no_agent_fails_the_session_with_why() {
    block(async {
        let link = Link::new(&Home::from_env(), "echo 'no route to the host' >&2; exit 1".into(), None);
        let mut session = Session::start(link).unwrap();
        let SessionOut::Ended(Ended::Failed(why)) = next(&mut session).await else { panic!("not a failure") };
        assert!(why.contains("no route to the host"), "{why}");
    });
}

#[test]
fn events_pushes_host_calls_and_answers_cross_the_bridge_and_an_exit_ends_it() {
    block(async {
        let dir = mu_testutil::tmp();
        let d = dir.path();
        write(d, "pong", line(&reply(1, Ok(json!("pong")))));
        let option =
            |l: &str| AskOption { label: l.into(), description: None, preview: None, kind: None, artifact: None };
        let ask = AskQuestion {
            question: "Go on?".into(),
            context: None,
            header: None,
            options: vec![option("Yes"), option("No")],
            multi: false,
            recommended: None,
            confirm: true,
            skippable: false,
        };
        let mut events = line(&event(AgentEvent::Notice("hello".into())));
        events += &line(&AgentLine::Pushed { name: "tail".into(), data: json!([1]) });
        events += &line(&AgentLine::Event(WireEvent::Ask { id: 7, questions: vec![ask] }));
        write(d, "events", events);
        write(d, "exit", line(&event(AgentEvent::Exit)));
        // The call is read before anything else is sent, so the test knows its reply can be waited for.
        let rest =
            "read call; echo \"$call\" > call; cat pong; cat events; read answer; echo \"$answer\" > answer; cat exit";
        let mut session = Session::start(script(d, rest)).unwrap();

        let info = until(&mut session, |m| if let SessionOut::Connected(i) = m { Some(i) } else { None }).await;
        assert_eq!(info.cwd, Path::new("/work"));

        let answer = session.host().call("ping", json!({"n": 1})).await;
        assert_eq!(answer, Ok(json!("pong")));
        let sent = std::fs::read_to_string(d.join("call")).unwrap();
        assert!(sent.contains("\"ping\"") && sent.contains("\"n\":1"), "{sent}");

        // Events and pushes travel on different channels, so only each one's own order is fixed.
        let (mut noticed, mut pushed, mut asked, mut exited) = (false, None, false, false);
        loop {
            match next(&mut session).await {
                SessionOut::Event(AgentEvent::Notice(t)) => noticed = t == "hello",
                SessionOut::Pushed(p) => pushed = Some((p.name, p.data)),
                SessionOut::Event(AgentEvent::Ask { questions, reply }) => {
                    assert_eq!(questions[0].question, "Go on?");
                    assert!(noticed, "the notice came first");
                    asked = true;
                    reply.send(Some(vec![Answer::Options(vec!["Yes".into()])])).unwrap();
                }
                SessionOut::Event(AgentEvent::Exit) => exited = true,
                SessionOut::Ended(e) => {
                    assert!(matches!(e, Ended::Over));
                    break;
                }
                _ => {}
            }
        }
        assert!(asked && exited);
        assert_eq!(pushed, Some(("tail".to_string(), json!([1]))), "a push is not lost to the end");
        let got = std::fs::read_to_string(d.join("answer")).unwrap();
        assert!(got.contains("Answer") && got.contains("\"id\":7") && got.contains("Yes"), "{got}");
    });
}

#[test]
fn a_command_reaches_the_agent_as_a_line() {
    block(async {
        let dir = mu_testutil::tmp();
        let d = dir.path();
        write(d, "exit", line(&event(AgentEvent::Exit)));
        let mut session = Session::start(script(d, "read command; echo \"$command\" > command; cat exit")).unwrap();
        until(&mut session, connected).await;
        assert!(session.send(Command::Prompt("hi there".to_string().into())));
        until(&mut session, exited).await;
        let got = std::fs::read_to_string(d.join("command")).unwrap();
        assert!(got.contains("hi there"), "{got}");
    });
}

#[test]
fn a_detach_leaves_the_agent_and_ends_the_session() {
    block(async {
        let dir = mu_testutil::tmp();
        let d = dir.path();
        // The agent reads the detach line and closes the stream, as the real one does.
        let mut session = Session::start(script(d, "read detach; echo \"$detach\" > detach")).unwrap();
        until(&mut session, connected).await;
        assert_eq!(session.host().call(DETACH, json!(null)).await, Ok(json!(null)));
        until(&mut session, exited).await;
        assert!(matches!(next(&mut session).await, SessionOut::Ended(Ended::Over)));
        assert!(std::fs::read_to_string(d.join("detach")).unwrap().contains("detach"));
    });
}

#[test]
fn an_observer_says_so_in_its_hello_sees_the_events_and_ends_when_the_agent_exits() {
    block(async {
        let dir = mu_testutil::tmp();
        let d = dir.path();
        write(d, "hello", line(&hello()));
        write(d, "settle", line(&reply(SETTLE_ID, Err("no such call".into()))));
        let events = line(&event(AgentEvent::Notice("watched".into()))) + &line(&event(AgentEvent::Exit));
        write(d, "events", events);
        let body =
            format!("cd '{}'; read h; echo \"$h\" > seen; cat hello; read _s; cat settle; cat events", d.display());
        let mut session = Session::start_as(Link::new(&Home::from_env(), body, None), Role::Observe).unwrap();
        until(&mut session, connected).await;
        let notice = until(&mut session, |m| match m {
            SessionOut::Event(AgentEvent::Notice(text)) => Some(text),
            _ => None,
        })
        .await;
        assert_eq!(notice, "watched");
        loop {
            if let SessionOut::Ended(end) = next(&mut session).await {
                assert!(matches!(end, Ended::Over), "the agent's exit is a normal end");
                break;
            }
        }
        let hello = read(d, "seen");
        assert!(hello.contains("\"role\":\"observe\""), "{hello}");
    });
}

#[test]
fn a_host_call_after_the_session_ended_fails_at_once() {
    block(async {
        let mut session = Session::start(Link::new(&Home::from_env(), "exit 1".into(), None)).unwrap();
        let host = session.host();
        assert!(matches!(next(&mut session).await, SessionOut::Ended(Ended::Failed(_))));
        assert_eq!(host.call("x", json!(null)).await, Err(GONE.to_string()));
    });
}
