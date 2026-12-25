use super::*;
use crate::session::file::SessionFile;
use mu_base::lifecycle::*;
use mu_common::paths::Home;
use mu_testutil::TempDir;
use std::io::Write as _;
use std::path::{Path, PathBuf};

struct Rig {
    _dir: TempDir,
    store: Store,
    home: PathBuf,
}

fn rig() -> Rig {
    let dir = mu_testutil::tmp();
    let home = dir.path().to_path_buf();
    let store = Store::new(Home::at(&home));
    Rig { _dir: dir, store, home }
}

impl Rig {
    /// A stored conversation whose name starts with `stamp`.
    fn session(&self, stamp: &str, id: &str, prompt: &str) -> PathBuf {
        let bucket = self.store.home().profile_home().join("sessions/p");
        std::fs::create_dir_all(&bucket).unwrap();
        let path = bucket.join(format!("{stamp}_{id}.jsonl"));
        let mut file = std::fs::File::create(&path).unwrap();
        writeln!(file, r#"{{"type":"session","version":3,"id":"{id}","cwd":"/work"}}"#).unwrap();
        writeln!(
            file,
            r#"{{"type":"message","id":"m","parentId":null,"message":{{"role":"user","content":[{{"type":"text","text":"{prompt}"}}],"timestamp":1}}}}"#
        )
        .unwrap();
        path
    }

    fn old(&self, id: &str) -> PathBuf {
        self.session("2000-01-01T00-00-00-000Z", id, "old work")
    }

    fn new_one(&self, id: &str) -> PathBuf {
        self.session("9999-01-01T00-00-00-000Z", id, "new work")
    }

    fn ids(&self, scope: Scope) -> Vec<String> {
        let page = self.store.list(&ListArgs { scope, ..Default::default() }).unwrap();
        page.rows.into_iter().map(|r| r.id.0).collect()
    }

    fn act(&self, id: &str, op: &str, request: Request) -> ActionReply {
        self.store.act(&ActionArgs { session: id.into(), operation: op.into(), request }, 5)
    }
}

fn hold(path: &Path) -> std::fs::File {
    let file = std::fs::File::open(path).unwrap();
    mu_base::process::try_flock(&file, libc::LOCK_EX).unwrap();
    file
}

#[test]
fn the_first_use_keeps_held_sessions_active_and_imports_the_rest_once() {
    let r = rig();
    let held = r.old("held");
    r.old("done");
    let lock = hold(&held);
    r.store.initialize().unwrap();
    drop(lock);
    r.old("later-copy");
    r.new_one("fresh");
    let mut active = r.ids(Scope::Active);
    active.sort();
    assert_eq!(active, ["fresh", "held"]);
    let mut archived = r.ids(Scope::Archived);
    archived.sort();
    assert_eq!(archived, ["done", "later-copy"]);
    assert_eq!(r.ids(Scope::All).len(), 4);
}

#[test]
fn active_search_finds_an_unarchived_import_behind_pages_of_older_history() {
    let r = rig();
    r.old("restore");
    for i in 0..110 {
        r.old(&format!("other-{i}"));
    }
    r.store.initialize().unwrap();
    let undo = Request::Unarchive { archive: ArchiveToken(Revision(0)) };
    assert!(matches!(r.act("restore", "op", undo), ActionReply::Done { .. }));
    let page = r.store.list(&ListArgs { scope: Scope::Active, query: "old work".into(), cursor: None }).unwrap();
    assert_eq!(page.rows.len(), 1);
    assert_eq!(page.rows[0].id.0, "restore");
    assert_eq!(page.next_cursor, None);
}

#[test]
fn a_session_called_boundary_does_not_collide_with_the_boundary_file() {
    let r = rig();
    r.old("boundary");
    r.store.initialize().unwrap();
    let undo = Request::Unarchive { archive: ArchiveToken(Revision(0)) };
    assert!(matches!(r.act("boundary", "op", undo), ActionReply::Done { .. }));
    r.old("other");
    assert_eq!(r.ids(Scope::Archived), ["other"]);
    assert_eq!(r.ids(Scope::Active), ["boundary"]);
}

#[test]
fn a_dormant_action_is_durable_retried_once_and_refused_when_stale() {
    let r = rig();
    r.store.initialize().unwrap();
    let path = r.new_one("a");
    let archive = Request::ArchiveNow { revision: Revision(0) };
    let ActionReply::Done { row } = r.act("a", "op1", archive.clone()) else { panic!("refused") };
    assert_eq!(row.group, Group::Archived);
    assert!(matches!(r.act("a", "op1", archive.clone()), ActionReply::Done { .. }));
    let ActionReply::Refused { refusal, .. } = r.act("a", "op2", archive) else { panic!("applied") };
    assert_eq!(refusal, Refusal::Changed);
    let reopened = Store::new(Home::at(&r.home));
    assert_eq!(reopened.load(&path).unwrap().0.revision, Revision(1));
    let undo = Request::Unarchive { archive: ArchiveToken(Revision(1)) };
    assert!(matches!(r.act("a", "op3", undo), ActionReply::Done { .. }));
    assert_eq!(r.ids(Scope::Active), ["a"]);
}

#[test]
fn a_held_session_is_not_changed_from_outside() {
    let r = rig();
    r.store.initialize().unwrap();
    let path = r.new_one("a");
    let _lock = hold(&path);
    let reply = r.act("a", "op", Request::ArchiveNow { revision: Revision(0) });
    assert!(matches!(reply, ActionReply::Refused { refusal: Refusal::Unavailable, .. }), "{reply:?}");
    let rows = r.store.list(&ListArgs::default()).unwrap().rows;
    assert_eq!(rows[0].observation, Observation::Unavailable { reason: Refusal::Unavailable });
}

#[test]
fn a_corrupt_or_newer_record_is_visible_and_never_overwritten() {
    let r = rig();
    r.store.initialize().unwrap();
    r.old("a");
    let record = r.store.home().profile_home().join("session-state/a.json");
    for bytes in ["{", r#"{"version":2,"revision":1,"membership":{"state":"active","offer":null}}"#] {
        std::fs::write(&record, bytes).unwrap();
        let rows = r.store.list(&ListArgs::default()).unwrap().rows;
        assert_eq!(rows[0].observation, Observation::Unavailable { reason: Refusal::Unavailable });
        let reply = r.act("a", "op", Request::ArchiveNow { revision: Revision(0) });
        assert!(matches!(reply, ActionReply::Refused { refusal: Refusal::Unavailable, .. }), "{reply:?}");
        assert_eq!(std::fs::read_to_string(&record).unwrap(), bytes);
    }
}

#[test]
fn listing_pages_after_filtering_and_skips_drafts_subagents_and_duplicates() {
    let r = rig();
    r.store.initialize().unwrap();
    for i in 0..45 {
        r.old(&format!("old{i:02}"));
    }
    r.new_one("kept");
    let child = r.new_one("child");
    let text = std::fs::read_to_string(&child).unwrap().replace(r#""cwd""#, r#""parentSession":"/p","cwd""#);
    std::fs::write(&child, text).unwrap();
    let draft = r.new_one("draft");
    std::fs::write(&draft, r#"{"type":"session","version":3,"id":"draft","cwd":"/work"}"#).unwrap();
    assert_eq!(r.ids(Scope::Active), ["kept"]);
    let args = ListArgs { scope: Scope::Archived, ..Default::default() };
    let first = r.store.list(&args).unwrap();
    let rest = r.store.list(&ListArgs { cursor: first.next_cursor.clone(), ..args }).unwrap();
    assert_eq!((first.rows.len(), rest.rows.len(), rest.next_cursor), (40, 5, None));
    let found = r.store.list(&ListArgs { scope: Scope::All, query: "new work".into(), cursor: None }).unwrap();
    assert_eq!(found.rows.len(), 1);
}

#[test]
fn profiles_do_not_share_records() {
    let r = rig();
    let other = Store::new(Home::at(&r.home).with_profile(Some("work".into())));
    r.store.initialize().unwrap();
    other.initialize().unwrap();
    r.new_one("a");
    assert!(matches!(r.act("a", "op", Request::ArchiveNow { revision: Revision(0) }), ActionReply::Done { .. }));
    assert!(other.list(&ListArgs { scope: Scope::All, ..Default::default() }).unwrap().rows.is_empty());
}

#[test]
fn a_coordinator_settles_only_a_quiet_durable_reply() {
    let r = rig();
    let path = r.new_one("a");
    let mut file = SessionFile::open_append(&path).unwrap();
    let reply = file.message(&mu_base::message::Message::user("reply")).unwrap();
    let mut owner = Coordinator::open(r.store.clone(), &file.writer().unwrap(), &path).unwrap();
    let receipt = owner.accept_input().unwrap();
    let work = receipt.work().clone();
    let token = match owner.row_state().1 {
        Observation::Current { row: RowState::Working { work, .. } } => work,
        other => panic!("{other:?}"),
    };
    owner.request(&"op".into(), &Request::ArchiveAfter { work: token }, 1).unwrap();
    let quiet = Unfinished {
        abnormal_stop: false,
        approval_or_question: false,
        queued_input: false,
        continuation: false,
        jobs: false,
        child_results: false,
        wakes: false,
    };
    assert!(file.finalize("missing").is_err());
    let busy = Unfinished { jobs: true, ..quiet };
    assert!(SettledReply::check(work.clone(), busy, file.finalize(&reply).unwrap()).is_none());
    assert!(!owner.record().is_archived());
    let settled = SettledReply::check(work, quiet, file.finalize(&reply).unwrap()).unwrap();
    owner.settle(settled, 9).unwrap();
    assert_eq!(owner.row_state().0, Group::Archived);
    assert!(r.store.load(&path).unwrap().0.is_archived());
    assert!(Writer::dormant(&path).is_err(), "the holder is the only writer");
}

#[test]
fn a_retried_archive_after_its_cancel_is_refused_by_the_holder() {
    let r = rig();
    let path = r.new_one("a");
    let file = SessionFile::open_append(&path).unwrap();
    let mut owner = Coordinator::open(r.store.clone(), &file.writer().unwrap(), &path).unwrap();
    owner.accept_input().unwrap();
    let working = |owner: &Coordinator| match owner.row_state().1 {
        Observation::Current { row: RowState::Working { work, pending } } => (work, pending),
        other => panic!("{other:?}"),
    };
    let ask = Request::ArchiveAfter { work: working(&owner).0 };
    owner.request(&"a".into(), &ask, 1).unwrap();
    let (pending, _) = working(&owner).1.unwrap();
    owner.request(&"b".into(), &Request::CancelArchive { pending }, 1).unwrap();
    assert_eq!(owner.request(&"a".into(), &ask, 1), Err(Refusal::Changed));
    assert_eq!(working(&owner).1, None);
}

#[test]
fn an_offer_the_conversation_moved_past_cannot_be_accepted() {
    let r = rig();
    r.store.initialize().unwrap();
    let path = r.new_one("a");
    let offer = |reply: &str| Request::Accept { offer: OfferToken { revision: Revision(1), reply: reply.into() } };
    let mut file = SessionFile::open_append(&path).unwrap();
    let reply = file.message(&assistant("done")).unwrap();
    let mut owner = Coordinator::open(r.store.clone(), &file.writer().unwrap(), &path).unwrap();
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
    // An older mu appends a reply without touching the record.
    file.message(&assistant("more")).unwrap();
    drop((owner, file));
    let ActionReply::Refused { refusal, .. } = r.act("a", "op", offer(&reply)) else { panic!("accepted") };
    assert_eq!(refusal, Refusal::Changed);
}

fn assistant(text: &str) -> mu_base::message::Message {
    mu_base::message::Message::Assistant {
        content: vec![mu_base::message::Block::text(text)],
        api: mu_base::models::Api::AnthropicMessages.as_str().into(),
        provider: "p".into(),
        model: "m".into(),
        usage: Default::default(),
        stop_reason: mu_base::message::StopReason::Stop,
        timestamp: 0,
        response_id: None,
        error_message: None,
    }
}

#[test]
fn a_print_run_session_is_not_listed_until_it_is_used_interactively() {
    let r = rig();
    r.store.initialize().unwrap();
    let path = r.new_one("a");
    let mut file = SessionFile::open_append(&path).unwrap();
    r.store.mark_transient(&file.writer().unwrap()).unwrap();
    assert!(r.ids(Scope::All).is_empty());
    let mut owner = Coordinator::open(r.store.clone(), &file.writer().unwrap(), &path).unwrap();
    assert!(r.ids(Scope::All).is_empty());
    owner.accept_input().unwrap();
    assert_eq!(r.ids(Scope::All), ["a"]);
    drop((owner, &mut file));
}

#[test]
fn a_fork_of_an_archived_session_starts_active() {
    let r = rig();
    r.store.initialize().unwrap();
    r.old("a");
    let fork = r.session("9999-01-01T00-00-00-000Z", "b", "old work");
    assert!(!r.store.load(&fork).unwrap().0.is_archived());
}
