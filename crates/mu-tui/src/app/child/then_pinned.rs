//! What each `ChildThen` does once its program has exited, through `on_child_done`: the composer
//! edit reads its file back, a plan or memory edit writes the host file back, an `/open` copy goes,
//! `mu take` and `mu --attach` return to the Sessions tab, the gateway login tells the host.

use super::*;
use crate::app::keys::tests::{in_local, test_app_with_commands, transcript_text};
use crate::host::gateway_login::GATEWAY_LOGIN_DONE;
use crate::host::models::REFRESH_SOURCE;
use crate::host::{Answer, Host, HostInfo, Pushed};
use serde_json::Value;
use std::cell::RefCell;
use std::os::unix::process::ExitStatusExt;

type Calls = Rc<RefCell<Vec<(String, Value)>>>;
type Program = (fn() -> ChildThen, &'static str, &'static str, &'static str);
type Edit = (&'static str, fn(HostEdit) -> ChildThen);

/// Answers every call with `null` and records it; the Sessions tab's read never comes back.
struct Fake {
    info: HostInfo,
    calls: Calls,
}

impl Host for Fake {
    fn info(&self) -> &HostInfo {
        &self.info
    }

    fn is_remote(&self) -> bool {
        false
    }

    fn call(&self, name: &str, args: Value) -> Answer {
        self.calls.borrow_mut().push((name.to_string(), args));
        if name == crate::host::sessions::LIVE_SESSIONS {
            return Answer::Pending(Box::pin(std::future::pending()));
        }
        Answer::Ready(Ok(Value::Null))
    }

    fn pushed(&self) -> Option<tokio::sync::mpsc::UnboundedReceiver<Pushed>> {
        None
    }
}

fn fresh() -> (App, Calls) {
    let (mut app, _cmds) = test_app_with_commands(std::env::temp_dir().join("mu-child-then-history"));
    let calls = Rc::new(RefCell::new(Vec::new()));
    app.host = Rc::new(Fake { info: HostInfo::default(), calls: calls.clone() });
    app.screen.child_busy = true;
    app.screen.dirty = false;
    (app, calls)
}

fn exit(code: i32) -> Result<std::process::ExitStatus, String> {
    Ok(std::process::ExitStatus::from_raw(code << 8))
}

fn names(calls: &Calls) -> Vec<String> {
    calls.borrow().iter().map(|(n, _)| n.clone()).collect()
}

fn done(app: &mut App, then: ChildThen, status: Result<std::process::ExitStatus, String>) {
    in_local(async { app.on_child_done(then, status) });
    assert!(!app.screen.child_busy && app.screen.dirty, "the terminal is ours again and is redrawn");
}

fn host_edit(text: &str, before: &str) -> (HostEdit, PathBuf) {
    let tmp = private_temp_file(text).unwrap();
    (HostEdit { host: PathBuf::from("/host/file.md"), tmp: tmp.clone(), before: before.into() }, tmp)
}

#[test]
fn a_composer_edit_is_read_back_only_after_a_successful_exit_and_the_file_always_goes() {
    let (mut app, _) = fresh();
    app.prompt.composer.set_text("draft");
    let path = private_temp_file("edited\nover two lines\n\n").unwrap();
    done(&mut app, ChildThen::ComposerEdit(path.clone()), exit(0));
    assert_eq!(app.prompt.composer.text(), "edited\nover two lines", "trailing newlines are dropped");
    assert!(!path.exists());

    let path = private_temp_file("ignored").unwrap();
    app.screen.child_busy = true;
    done(&mut app, ChildThen::ComposerEdit(path.clone()), exit(1));
    assert_eq!(app.prompt.composer.text(), "edited\nover two lines", "a failed editor changes nothing");
    assert!(!path.exists() && !transcript_text(&app).contains("editor failed"), "and says nothing");

    let path = private_temp_file("ignored").unwrap();
    app.screen.child_busy = true;
    done(&mut app, ChildThen::ComposerEdit(path.clone()), Err("no such editor".into()));
    assert!(transcript_text(&app).contains("editor failed: no such editor"));
    assert!(!path.exists());

    let gone = std::env::temp_dir().join(format!("mu-never-written-{}", uuid::Uuid::new_v4()));
    app.screen.child_busy = true;
    done(&mut app, ChildThen::ComposerEdit(gone), exit(0));
    assert_eq!(app.prompt.composer.text(), "edited\nover two lines", "a file the editor did not leave is ignored");
}

#[test]
fn take_and_attach_report_how_the_program_ended_and_return_to_the_sessions_tab() {
    let programs: [Program; 2] = [
        (|| ChildThen::Take, "back from mu take", "mu take exited with exit status: 3", "cannot run mu take: no exe"),
        (
            || ChildThen::Attach,
            "back from the attached session",
            "mu --attach exited with exit status: 3",
            "cannot run mu --attach: no exe",
        ),
    ];
    for (then, ok, failed, cannot) in programs {
        for (status, want) in [(exit(0), ok), (exit(3), failed), (Err("no exe".to_string()), cannot)] {
            let (mut app, calls) = fresh();
            done(&mut app, then(), status);
            assert!(transcript_text(&app).contains(want), "{want}: {}", transcript_text(&app));
            assert!(
                matches!(app.dialogs.shown, Some(Overlay::Jobs { .. })),
                "the Sessions tab opens whatever happened"
            );
            assert!(names(&calls).contains(&crate::host::sessions::LIVE_SESSIONS.to_string()));
        }
    }
}

#[test]
fn an_open_copy_is_removed_and_only_a_failure_to_start_the_editor_is_reported() {
    for (status, said) in [(exit(0), false), (exit(1), false), (Err("no editor".to_string()), true)] {
        let (mut app, _) = fresh();
        let dir = std::env::temp_dir().join(format!("mu-open-copy-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("f.txt"), "x").unwrap();
        done(&mut app, ChildThen::OpenCopy(dir.clone()), status);
        assert!(!dir.exists(), "the copy and its directory go");
        assert_eq!(transcript_text(&app).contains("editor failed: no editor"), said);
    }
}

#[test]
fn a_gateway_login_tells_the_host_it_finished_and_refreshes_only_after_a_success() {
    let (mut app, calls) = fresh();
    done(&mut app, ChildThen::GatewayLogin, exit(0));
    assert_eq!(names(&calls), [GATEWAY_LOGIN_DONE, REFRESH_SOURCE]);
    assert!(transcript_text(&app).contains("signed in; /switch lists the gateway's models"));

    let (mut app, calls) = fresh();
    done(&mut app, ChildThen::GatewayLogin, exit(1));
    assert_eq!(names(&calls), [GATEWAY_LOGIN_DONE]);
    assert!(transcript_text(&app).contains("the sign-in exited with exit status: 1"));
}

#[test]
fn a_plan_or_memory_edit_is_written_back_only_when_it_changed_and_labelled_by_what_it_was() {
    let edits: [Edit; 2] = [("plan", ChildThen::DocEdit), ("memory file", ChildThen::MemoryEdit)];
    for (what, then) in edits {
        let (mut app, calls) = fresh();
        let (edit, tmp) = host_edit("after", "before");
        done(&mut app, then(edit), exit(0));
        assert!(!tmp.exists());
        let c = calls.borrow();
        assert_eq!(c.len(), 1, "{what}: {:?}", names(&calls));
        assert_eq!(c[0].0, crate::host::plans::WRITE_FILE);
        assert_eq!((c[0].1["path"].as_str(), c[0].1["text"].as_str()), (Some("/host/file.md"), Some("after")));
        drop(c);

        let (mut app, calls) = fresh();
        let (edit, _) = host_edit("same", "same");
        done(&mut app, then(edit), exit(0));
        assert!(calls.borrow().is_empty(), "{what}: an unchanged text is not written");

        let (mut app, calls) = fresh();
        let (edit, _) = host_edit("after", "before");
        done(&mut app, then(edit), exit(1));
        assert!(calls.borrow().is_empty(), "{what}: a failed editor writes nothing");

        let (mut app, _) = fresh();
        let (edit, tmp) = host_edit("after", "before");
        std::fs::remove_file(&tmp).unwrap();
        done(&mut app, then(edit), exit(0));
        assert!(transcript_text(&app).contains(&format!("cannot read {what}:")), "{}", transcript_text(&app));
    }
}
