//! The bridge against a scripted agent: a shell script on the other end of the link that says what the
//! agent's lines are, as `mu_front::attach`'s own tests do, so no `mu` binary is needed.

use super::*;
use mu_base::events::{Answer, AskOption, AskQuestion};
use mu_base::wire::{AgentLine, WIRE, WireEvent, to_line};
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
    AgentLine::Hello { wire: WIRE, version: "x".into(), host }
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
    write(dir, "hello", line(&hello()));
    write(dir, "settle", line(&reply(SETTLE_ID, Err("no such call".into()))));
    let body = format!("cd '{}'; read _h; cat hello; read _s; cat settle; {rest}", dir.display());
    Link::new(body, None)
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
fn a_busy_agent_ends_the_session_with_who_has_it() {
    block(async {
        let dir = mu_testutil::tmp();
        write(dir.path(), "busy", line(&AgentLine::Busy { host: "laptop".into(), since: 7 }));
        let mut session =
            Session::start(Link::new(format!("read _h; cat '{}/busy'", dir.path().display()), None)).unwrap();
        assert!(
            matches!(next(&mut session).await, SessionOut::Ended(Ended::Busy { host, since: 7 }) if host == "laptop")
        );
    });
}

#[test]
fn a_link_that_is_no_agent_fails_the_session_with_why() {
    block(async {
        let mut session = Session::start(Link::new("echo 'no route to the host' >&2; exit 1".into(), None)).unwrap();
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
        let option = |l: &str| AskOption { label: l.into(), description: None, preview: None, kind: None };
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

        until(&mut session, |m| matches!(m, SessionOut::Event(AgentEvent::Notice(t)) if t == "hello").then_some(()))
            .await;
        let pushed = until(&mut session, |m| if let SessionOut::Pushed(p) = m { Some(p) } else { None }).await;
        assert_eq!((pushed.name.as_str(), pushed.data), ("tail", json!([1])));

        let reply = until(&mut session, |m| match m {
            SessionOut::Event(AgentEvent::Ask { questions, reply }) => {
                assert_eq!(questions[0].question, "Go on?");
                Some(reply)
            }
            _ => None,
        })
        .await;
        reply.send(Some(vec![Answer::Options(vec!["Yes".into()])])).unwrap();

        until(&mut session, exited).await;
        assert!(matches!(next(&mut session).await, SessionOut::Ended(Ended::Over)));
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
fn a_host_call_after_the_session_ended_fails_at_once() {
    block(async {
        let mut session = Session::start(Link::new("exit 1".into(), None)).unwrap();
        let host = session.host();
        assert!(matches!(next(&mut session).await, SessionOut::Ended(Ended::Failed(_))));
        assert_eq!(host.call("x", json!(null)).await, Err(GONE.to_string()));
    });
}
