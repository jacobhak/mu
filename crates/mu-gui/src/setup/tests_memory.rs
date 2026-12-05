//! `/memory` over a fake host (the memory plugin's replies as the TUI reads them).
use super::tests::{answer, calls, driver, only_call};
use super::*;
use crate::views::setup::Panel;
use mu_front::host::memory::PLUGIN_REQUEST;
use serde_json::json;
use std::path::Path;

fn say(acts: &[Act], text: &str) -> bool {
    acts.iter().any(|a| matches!(a, Act::Say(t) if t.contains(text)))
}

fn failed(acts: &[Act], text: &str) -> bool {
    acts.iter().any(|a| matches!(a, Act::Fail(t) if t.contains(text)))
}

fn files() -> Value {
    json!({
        "history": true, "review": true, "queue": 2,
        "files": [
            {"label": "User", "path": "/m/user.md", "size": 120, "cap": 4000},
            {"label": "This repository", "path": "/m/p.md", "size": 0, "cap": 8000},
        ],
        "notes": [{"slug": "rust", "path": "/m/notes/rust.md", "description": "Build notes", "type": "note"}],
    })
}

fn log() -> Value {
    json!({"history": true, "commits": [
        {"sha": "0123456789abcdef", "time": "2026-11-06 10:00", "message": "manual edit\n\nbody", "files": ["user.md", "notes/rust.md"]},
        {"sha": "fedcba9876543210", "time": "2026-11-05 09:00", "message": "note", "files": ["p.md"]},
    ]})
}

const SHOWN: &str = "manual edit\n2026-11-06T10:00:00+00:00\n\n user.md | 3 ++-\n 1 file changed, 2 insertions(+), 1 deletion(-)\n\ndiff --git a/user.md b/user.md\nindex 1..2 100644\n--- a/user.md\n+++ b/user.md\n@@ -1 +1,2 @@\n-a\n+b\n+c\n";

fn rows(s: &Setup) -> Vec<(String, String)> {
    match s.panel() {
        Some(Panel::List(l)) => l.rows.iter().map(|r| (r.label.clone(), r.detail.clone())).collect(),
        other => panic!("not a list: {other:?}"),
    }
}

fn plugin(acts: &[Act], method: &str) -> Value {
    let (_, name, args) = only_call(acts);
    assert_eq!(name, PLUGIN_REQUEST);
    assert_eq!((args["plugin"].clone(), args["method"].clone()), (json!("memory"), json!(method)), "{args}");
    assert_eq!(args["timeout_secs"], json!(10));
    args["params"].clone()
}

fn open(s: &mut Setup) {
    let acts = s.start(Start::Memory, Some("laptop".into()), Path::new("/w"));
    assert_eq!(plugin(&acts, "memory/files"), json!({"cwd": "/w"}));
    assert!(answer(s, &acts, files()).is_empty());
}

fn history(s: &mut Setup) {
    open(s);
    let acts = s.choose(Some(3));
    assert_eq!(plugin(&acts, "memory/log"), json!({"limit": 50}));
    assert!(answer(s, &acts, log()).is_empty());
}

#[test]
fn the_picker_lists_the_files_the_notes_and_history_with_the_review_state() {
    let mut s = driver();
    open(&mut s);
    assert_eq!(
        rows(&s),
        [
            ("User".to_string(), "120/4000".to_string()),
            ("This repository".to_string(), "0/8000".to_string()),
            ("rust".to_string(), "Build notes".to_string()),
            ("History".to_string(), "last 50 commits".to_string()),
        ]
    );
    let Some(Panel::List(l)) = s.panel() else { panic!() };
    assert_eq!(
        (l.common.notes.clone(), l.common.host.as_deref()),
        (vec!["review on · 2 queued".to_string()], Some("laptop"))
    );
}

#[test]
fn a_file_or_note_opens_in_the_editor_and_closes_the_panel() {
    let mut s = driver();
    open(&mut s);
    let acts = s.choose(Some(2));
    assert!(matches!(acts.as_slice(), [Act::OpenMemory(p)] if p == Path::new("/m/notes/rust.md")), "{acts:?}");
    assert!(!s.open());
}

#[test]
fn a_failed_read_says_why_and_a_late_one_after_esc_opens_nothing() {
    let mut s = driver();
    let acts = s.start(Start::Memory, Some("laptop".into()), Path::new("/w"));
    let (tag, _, _) = only_call(&acts);
    let acts = s.reply(tag, Err("no plugin memory".into()));
    assert!(failed(&acts, "memory: no plugin memory"), "{acts:?}");
    assert!(!s.open());

    let acts = s.start(Start::Memory, Some("laptop".into()), Path::new("/w"));
    let (tag, _, _) = only_call(&acts);
    s.cancel();
    assert!(s.reply(tag, Ok(files())).is_empty());
    assert!(!s.open());
}

#[test]
fn history_lists_the_commits_newest_first_under_a_title_that_counts_them() {
    let mut s = driver();
    history(&mut s);
    assert_eq!(
        rows(&s),
        [
            ("0123456 manual edit".to_string(), "2026-11-06 10:00 · user.md, notes/rust.md".to_string()),
            ("fedcba9 note".to_string(), "2026-11-05 09:00 · p.md".to_string()),
        ]
    );
    let Some(Panel::List(l)) = s.panel() else { panic!() };
    assert_eq!(l.common.title, "Memory history (2 commits)");
}

#[test]
fn no_history_is_said_not_shown() {
    let mut s = driver();
    open(&mut s);
    let acts = s.choose(Some(3));
    let acts = answer(&mut s, &acts, json!({"history": false, "commits": []}));
    assert!(say(&acts, "no memory history yet: nothing has been written, or git is missing"), "{acts:?}");
    let mut s = driver();
    open(&mut s);
    let acts = s.choose(Some(3));
    let acts = answer(&mut s, &acts, json!({"history": true, "commits": []}));
    assert!(say(&acts, "no memory history yet") && !s.open());
}

#[test]
fn a_commit_shows_its_stat_and_diff_and_done_goes_back_to_the_commits() {
    let mut s = driver();
    history(&mut s);
    let acts = s.choose(Some(0));
    assert_eq!(plugin(&acts, "memory/show"), json!({"sha": "0123456789abcdef"}));
    assert!(answer(&mut s, &acts, json!({"text": SHOWN})).is_empty());
    let Some(Panel::Diff(d)) = s.panel() else { panic!("the diff: {:?}", s.panel()) };
    assert_eq!(d.common.title, "0123456 manual edit");
    assert_eq!(d.stat, "1 file changed, 2 insertions, 1 deletion");
    assert_eq!(d.name, "user.md");
    assert!(d.diff.starts_with("--- a/user.md\n+++ b/user.md\n@@ -1 +1,2 @@\n"), "{}", d.diff);
    assert_eq!((d.buttons.leading.clone(), d.buttons.primary), (vec!["Revert"], Some("Done")));

    let acts = s.choose(None);
    assert_eq!(plugin(&acts, "memory/log"), json!({"limit": 50}), "Done is the commits again");
}

/// `r`, then the alert's yes.
fn revert(s: &mut Setup) -> Vec<Act> {
    let acts = s.type_text(Some("r"));
    assert!(matches!(acts.as_slice(), [Act::Confirm { ok: "Revert", .. }]), "{acts:?}");
    s.confirmed(Some(Confirmed::yes()))
}

#[test]
fn a_revert_the_alert_declines_calls_nothing() {
    let mut s = driver();
    history(&mut s);
    let acts = s.type_text(Some("r"));
    let [Act::Confirm { title, .. }] = acts.as_slice() else { panic!("{acts:?}") };
    assert_eq!(title, "Revert commit 0123456?");
    assert!(s.confirmed(None).is_empty());
    assert!(s.open(), "the history stays");
}

#[test]
fn r_reverts_the_highlighted_commit_then_reads_the_log_again() {
    let mut s = driver();
    history(&mut s);
    s.step(1);
    let acts = revert(&mut s);
    assert_eq!(plugin(&acts, "memory/revert"), json!({"sha": "fedcba9876543210"}));
    let acts = answer(&mut s, &acts, json!({"ok": true}));
    assert!(say(&acts, "reverted commit fedcba9"), "{acts:?}");
    assert_eq!(plugin(&acts, "memory/log"), json!({"limit": 50}));
}

#[test]
fn a_revert_that_conflicts_says_so_and_other_keys_do_nothing() {
    let mut s = driver();
    history(&mut s);
    assert!(s.type_text(Some("x")).is_empty());
    let acts = revert(&mut s);
    let (tag, _, _) = only_call(&acts);
    let acts = s.reply(tag, Err("cannot revert 0123456: conflict".into()));
    assert!(failed(&acts, "memory: could not revert 0123456: cannot revert 0123456: conflict"), "{acts:?}");
    assert!(calls(&acts).is_empty());
}

#[test]
fn r_in_a_diff_reverts_that_commit_and_esc_goes_back_a_screen_at_a_time() {
    let mut s = driver();
    history(&mut s);
    let acts = s.choose(Some(0));
    answer(&mut s, &acts, json!({"text": SHOWN}));
    let acts = revert(&mut s);
    assert_eq!(plugin(&acts, "memory/revert"), json!({"sha": "0123456789abcdef"}));

    let mut s = driver();
    history(&mut s);
    let acts = s.choose(Some(0));
    answer(&mut s, &acts, json!({"text": SHOWN}));
    let acts = s.cancel();
    assert_eq!(plugin(&acts, "memory/log"), json!({"limit": 50}), "Esc on a diff is the commits");
    answer(&mut s, &acts, log());
    let acts = s.cancel();
    assert_eq!(plugin(&acts, "memory/files"), json!({"cwd": "/w"}), "Esc on the commits is the files");
    answer(&mut s, &acts, files());
    assert!(s.cancel().is_empty() && !s.open(), "Esc on the files closes");
}
