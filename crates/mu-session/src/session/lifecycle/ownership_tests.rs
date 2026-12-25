//! Who may change a record, and when an offer is stale.

use super::Store;
use crate::session::file::SessionFile;
use crate::session::lifecycle::{Coordinator, SettledReply, Unfinished, Writer};
use mu_base::lifecycle::*;
use mu_base::message::{Block, Message, StopReason};
use mu_common::paths::Home;
use mu_testutil::TempDir;
use std::io::Write as _;
use std::path::{Path, PathBuf};

const NAME: &str = "9999-01-01T00-00-00-000Z_a.jsonl";

fn rig() -> (TempDir, Store, PathBuf) {
    let dir = mu_testutil::tmp();
    let store = Store::new(Home::at(dir.path()));
    store.initialize().unwrap();
    let path = transcript(&dir.path().join(".mu/sessions/p"));
    (dir, store, path)
}

fn transcript(bucket: &Path) -> PathBuf {
    std::fs::create_dir_all(bucket).unwrap();
    let path = bucket.join(NAME);
    let mut file = std::fs::File::create(&path).unwrap();
    writeln!(file, r#"{{"type":"session","version":3,"id":"a","cwd":"/work"}}"#).unwrap();
    path
}

fn open(store: &Store, file: &SessionFile) -> std::io::Result<Coordinator> {
    Coordinator::open(store.clone(), &file.writer().unwrap(), &file.path)
}

#[test]
fn a_holder_that_lost_its_lock_changes_nothing() {
    let (_dir, store, path) = rig();
    let mut file = SessionFile::open_append(&path).unwrap();
    file.on_error = Some(Box::new(|_| {}));
    let mut owner = open(&store, &file).unwrap();
    file.break_writes();
    while file.writer().is_some() {
        assert!(file.message(&Message::user("lost")).is_none());
    }
    // Another process takes the session and files it.
    let writer = Writer::dormant(&path).unwrap();
    let filed = Record::imported();
    store.write(&writer, &filed, None).unwrap();

    assert!(owner.accept_input().is_err());
    assert!(owner.wake().is_err());
    let archive = Request::ArchiveNow { revision: owner.record().revision };
    assert_eq!(owner.request(&"op".into(), &archive, 1), Err(Refusal::Unavailable));
    assert_eq!(store.load(&path).unwrap().0, filed);
}

#[test]
fn a_reopened_handle_keeps_its_holder_writing_until_it_is_dropped() {
    let (_dir, store, path) = rig();
    let mut old = SessionFile::open_append(&path).unwrap();
    let mut owner = open(&store, &old).unwrap();
    let new = old.reopen().unwrap();
    drop(old);
    owner.accept_input().unwrap();
    drop(new);
    assert!(owner.accept_input().is_err());
}

#[test]
fn a_copy_never_changes_the_original_sessions_record() {
    let (dir, store, path) = rig();
    let outside = transcript(&dir.path().join("elsewhere"));
    let copy = SessionFile::open_append(&outside).unwrap();
    assert!(open(&store, &copy).is_err());
    drop(copy);

    let second = transcript(&dir.path().join(".mu/sessions/q"));
    for held in [&path, &second] {
        let file = SessionFile::open_append(held).unwrap();
        assert!(open(&store, &file).is_err(), "{}", held.display());
    }
    assert!(store.recorded(&path).unwrap().is_none());
}

fn assistant(text: &str) -> Message {
    Message::Assistant {
        content: vec![Block::text(text)],
        api: mu_base::models::Api::AnthropicMessages.as_str().into(),
        provider: "p".into(),
        model: "m".into(),
        usage: Default::default(),
        stop_reason: StopReason::Stop,
        timestamp: 0,
        response_id: None,
        error_message: None,
    }
}

/// Offers to archive, then lets `later` be appended without the record being touched, and accepts.
fn accept_after(later: Option<Message>) -> ActionReply {
    let (_dir, store, path) = rig();
    let mut file = SessionFile::open_append(&path).unwrap();
    file.message(&Message::user("do it")).unwrap();
    let reply = file.message(&assistant("done")).unwrap();
    let mut owner = open(&store, &file).unwrap();
    owner.accept_input().unwrap();
    owner.agent_archive(AgentAction::Offer).unwrap();
    let quiet = Unfinished {
        abnormal_stop: false,
        approval_or_question: false,
        queued_input: false,
        continuation: false,
        jobs: false,
        child_results: false,
        wakes: false,
    };
    let work = owner.work().unwrap().clone();
    owner.settle(SettledReply::check(work, quiet, file.finalize(&reply).unwrap()).unwrap(), 9).unwrap();
    let revision = owner.record().revision;
    if let Some(later) = later {
        file.message(&later).unwrap();
    }
    drop((owner, file));
    let request = Request::Accept { offer: OfferToken { revision, reply: reply.as_str().into() } };
    store.act(&ActionArgs { session: "a".into(), operation: "op".into(), request }, 10)
}

#[test]
fn user_input_after_the_reply_makes_its_offer_stale() {
    let stale = accept_after(Some(Message::user("one more thing")));
    assert!(matches!(stale, ActionReply::Refused { refusal: Refusal::Changed, .. }), "{stale:?}");
    for later in [None, Some(Message::synthetic_user("mu's own reminder"))] {
        let reply = accept_after(later);
        assert!(matches!(reply, ActionReply::Done { .. }), "{reply:?}");
    }
}
