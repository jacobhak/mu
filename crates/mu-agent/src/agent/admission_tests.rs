//! What is recorded before anything runs: prompts, user commands, resumed directories and locks.

use super::*;
use crate::testing::{agent_in, assistant, drain, long_turn, tmp_dir};
use mu_base::config::Configs;
use mu_base::events::{LifecycleCall, SubmitCall};
use mu_base::lifecycle::{ActionArgs, Membership, OperationId, Refusal, Request, Revision, SessionId};
use mu_base::message::Block;
use mu_provider::provider::types::ProviderError;
use mu_session::session::lifecycle::Store;
use mu_testutil::block_on_local as run;
use std::path::Path;
use tokio::sync::{mpsc::unbounded_channel, oneshot};

type Script = Vec<Result<Message, ProviderError>>;

fn reply() -> Result<Message, ProviderError> {
    Ok(assistant(vec![Block::text("done")], StopReason::Stop))
}

fn interactive(script: Script, cwd: &Path) -> (Agent, UnboundedReceiver<AgentEvent>) {
    let (mut a, rx) = agent_in(script, Configs::default(), RunConfig::default(), cwd);
    a.enable_lifecycle();
    (a, rx)
}

fn queue(a: &Agent) -> Queue {
    let (_tx, rx) = unbounded_channel();
    Queue {
        rx,
        inbox: a.ports.inbox.clone(),
        backlog: Default::default(),
        jobs: None,
        events: a.ports.events.clone(),
        live: a.model.live_thinking.clone(),
        persistent: a.model.live_persistent.clone(),
        perms: a.tools.permissions.clone(),
        reload: None,
        config_changes: None,
        lifecycle: a.lifecycle.clone(),
    }
}

fn submit(command: Command) -> (Command, oneshot::Receiver<bool>) {
    let (reply, outcome) = oneshot::channel();
    (Command::Submit(Box::new(SubmitCall { command, reply })), outcome)
}

fn session_path(a: &Agent) -> PathBuf {
    a.session.as_ref().unwrap().path.clone()
}

fn record(path: &Path) -> mu_base::lifecycle::Record {
    Store::new(Home::from_env()).load(path).unwrap().0
}

fn corrupt_record(path: &Path) {
    let id = mu_session::session::list::id_of(path);
    let file = mu_common::paths::profile_home().join("session-state").join(format!("{id}.json"));
    std::fs::write(file, "not json").unwrap();
}

fn act(a: &Agent, operation: &str, request: Request) -> Result<(), Refusal> {
    let args = ActionArgs {
        session: SessionId(mu_session::session::list::id_of(&session_path(a))),
        operation: OperationId(operation.into()),
        request,
    };
    let (reply, mut outcome) = oneshot::channel();
    a.lifecycle.apply(LifecycleCall { args, reply });
    outcome.try_recv().unwrap()
}

fn archive(a: &Agent, operation: &str) -> Result<(), Refusal> {
    let revision: Revision = record(&session_path(a)).revision;
    act(a, operation, Request::ArchiveNow { revision })
}

/// A session whose state cannot be read, opened by a new agent.
async fn with_broken_state(cwd: &Path) -> (Agent, UnboundedReceiver<AgentEvent>) {
    let (mut a, _rx) = interactive(vec![reply()], cwd);
    a.turn(Some("hi".into())).await;
    let path = session_path(&a);
    drop(a);
    corrupt_record(&path);
    let (mut b, rx) = interactive(vec![], cwd);
    assert!(b.load_session(&path).await);
    (b, rx)
}

#[test]
fn a_prompt_is_refused_while_the_state_cannot_be_opened() {
    run(async {
        let (mut a, mut rx) = with_broken_state(&tmp_dir()).await;
        let mut q = queue(&a);
        let before = a.messages.len();
        drain(&mut rx);
        let (cmd, mut outcome) = submit(Command::Prompt("again".into()));
        assert!(a.command(cmd, &mut q).await);
        assert!(!outcome.try_recv().unwrap());
        assert_eq!(a.messages.len(), before);
        assert!(drain(&mut rx).iter().any(|e| matches!(e, AgentEvent::TurnEnd { aborted: true })));
    });
}

#[test]
fn input_that_cannot_be_recorded_mid_turn_is_not_queued() {
    run(async {
        let (a, _rx) = with_broken_state(&tmp_dir()).await;
        let (tx, rx) = unbounded_channel();
        let mut q = queue(&a);
        q.rx = rx;
        let (cmd, mut outcome) = submit(Command::FollowUp("more".into()));
        tx.send(cmd).unwrap();
        drive(long_turn(), &mut q).await;
        assert!(!outcome.try_recv().unwrap());
        assert!(q.backlog.is_empty() && a.ports.inbox.borrow().follow_up.is_empty());
    });
}

#[test]
fn a_prompt_with_no_model_is_refused_without_creating_a_session() {
    run(async {
        let (mut a, _rx) = interactive(vec![], &tmp_dir());
        a.model.model = ModelSpec::unselected();
        let mut q = queue(&a);
        let (cmd, mut outcome) = submit(Command::Prompt("hi".into()));
        a.command(cmd, &mut q).await;
        assert!(!outcome.try_recv().unwrap());
        assert!(a.session.is_none());
    });
}

#[test]
fn a_recorded_prompt_is_acknowledged_and_runs() {
    run(async {
        let (mut a, _rx) = interactive(vec![reply()], &tmp_dir());
        let mut q = queue(&a);
        let (cmd, mut outcome) = submit(Command::Prompt("hi".into()));
        a.command(cmd, &mut q).await;
        assert!(outcome.try_recv().unwrap());
        assert_eq!(a.messages.len(), 2);
    });
}

#[test]
fn a_user_command_reactivates_the_session_and_keeps_it_busy_until_it_ends() {
    run(async {
        let (mut a, _rx) = interactive(vec![reply()], &tmp_dir());
        a.turn(Some("hi".into())).await;
        archive(&a, "first").unwrap();
        assert!(a.begin_work().await);
        assert!(matches!(record(&session_path(&a)).membership, Membership::Active { offer: None }));
        assert_eq!(archive(&a, "busy"), Err(Refusal::Busy));
        a.finish_work();
        archive(&a, "after").unwrap();

        let mut q = queue(&a);
        a.command(Command::Bash { cmd: "true".into(), include: false }, &mut q).await;
        assert!(matches!(record(&session_path(&a)).membership, Membership::Active { .. }));
        archive(&a, "settled").unwrap();
    });
}

#[test]
fn a_locked_state_refuses_every_action_until_unlocked() {
    run(async {
        let (mut a, _rx) = interactive(vec![reply()], &tmp_dir());
        a.turn(Some("hi".into())).await;
        a.lifecycle.attention(Some(LOCKED_REQUEST.into()));
        a.lifecycle.accept().unwrap();
        a.lifecycle.interrupted(Interruption::Stopped);
        assert_eq!(archive(&a, "one"), Err(Refusal::NeedsInput));
        a.lifecycle.attention(None);
        archive(&a, "two").unwrap();
    });
}

#[test]
fn a_cold_message_runs_in_the_session_directory_or_not_at_all() {
    run(async {
        let (first, elsewhere) = (tmp_dir(), tmp_dir());
        let (mut a, _rx) = interactive(vec![reply()], &first);
        a.turn(Some("hi".into())).await;
        let path = session_path(&a);
        drop(a);

        let (mut b, _rx) = interactive(vec![], &elsewhere);
        assert!(b.claim(&path, "go on".into()).await.is_some());
        assert_eq!(b.cwd, first);
        drop(b);

        std::fs::remove_dir_all(&first).unwrap();
        let (mut c, _rx) = interactive(vec![], &elsewhere);
        assert!(c.claim(&path, "go on".into()).await.is_none());
        assert!(c.session.is_none());
        assert!(c.load_session(&path).await, "it can still be read");
    });
}
