//! The terminal UI as a lifecycle holder, run in a pseudo-terminal.

use super::agent::{
    MODEL, Term, dormant_session, home_with_key, mu, open_gate, session, session_rows, text_reply, tool_model,
    tool_model_replies, wait_until,
};
use mu_testutil::TempDir;
use serde_json::{Value, json};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::process::Command;

fn answering() -> TempDir {
    home_with_key(&tool_model_replies(|req| {
        text_reply(if req.contains("fold the towels") { "towels are folded" } else { "socks are sorted" })
    }))
}

fn terminal(home: &Path, cwd: &Path, args: &[&str]) -> Term {
    let mut command = mu(home, cwd);
    command.args(["--model", MODEL, "--permissions", "yolo"]).args(args);
    Term::spawn(command)
}

/// The only session's row, in whichever group it is.
fn only_row(home: &Path, cwd: &Path) -> Value {
    let mut rows = session_rows(home, cwd, &["--all"]);
    assert!(rows.len() <= 1, "{rows:?}");
    rows.pop().unwrap_or_default()
}

fn archived(home: &Path, cwd: &Path) -> Vec<Value> {
    session_rows(home, cwd, &["--archived"])
}

#[test]
fn a_terminal_archives_and_unarchives_the_session_it_holds() {
    let home = answering();
    let cwd = mu_testutil::tmp();
    let mut term = terminal(&home, &cwd, &[]);
    term.command("sort the socks");
    term.wait_for("socks are sorted");
    wait_until("the turn to settle", || only_row(&home, &cwd)["group"] == "idle");

    term.command("/archive");
    term.wait_for("/unarchive to undo");
    assert_eq!(archived(&home, &cwd).len(), 1);
    assert!(session_rows(&home, &cwd, &[]).is_empty());

    term.command("/unarchive");
    term.wait_for("Unarchived");
    assert_eq!(only_row(&home, &cwd)["group"], "idle");
    assert!(archived(&home, &cwd).is_empty());

    term.command("fold the towels");
    term.wait_for("towels are folded");
}

#[test]
fn a_busy_terminal_archives_when_its_turn_ends() {
    for typed in [false, true] {
        let home = home_with_key(&tool_model(json!({"command": "read line < gate"})));
        let cwd = mu_testutil::tmp();
        assert!(Command::new("mkfifo").arg(cwd.join("gate")).status().unwrap().success());
        let mut term = terminal(&home, &cwd, &[]);
        term.command("wait at the gate");
        term.wait_for("read line < gate");
        wait_until("the turn to run", || only_row(&home, &cwd)["group"] == "working");

        if typed {
            term.command("/archive when-finished");
            term.wait_for("when it finishes");
        } else {
            let id = only_row(&home, &cwd)["id"].as_str().unwrap().to_string();
            let (code, _, err) = session(&home, &cwd, &["archive", &id, "--when-finished"]);
            assert_eq!(code, Some(0), "{err}");
        }
        assert_eq!(only_row(&home, &cwd)["observation"]["row"]["pending"][1], "user_archive");
        assert!(archived(&home, &cwd).is_empty());

        open_gate(&cwd);
        term.wait_for("/unarchive to undo");
        assert_eq!(archived(&home, &cwd).len(), 1, "typed: {typed}");
    }
}

#[test]
fn opening_a_dormant_session_starts_nothing_until_a_message_is_sent() {
    let home = answering();
    let cwd = mu_testutil::tmp();
    let id = dormant_session(&home, &cwd);
    let path = only_row(&home, &cwd)["path"].as_str().unwrap().to_string();

    let mut term = terminal(&home, &cwd, &["session", "open", &id]);
    term.wait_for("socks are sorted");
    term.wait_for("type here");
    assert_eq!(only_row(&home, &cwd)["observation"]["row"]["holder"]["runtime"], "dormant");

    term.command("fold the towels");
    term.wait_for("towels are folded");
    wait_until("the terminal to hold the session", || {
        only_row(&home, &cwd)["observation"]["row"]["holder"]["runtime"] == "warm"
    });
    assert!(std::fs::read_to_string(&path).unwrap().contains("towels are folded"));
}

#[test]
fn a_session_opened_from_another_directory_runs_in_its_own() {
    let home = answering();
    let (project, elsewhere) = (mu_testutil::tmp(), mu_testutil::tmp());
    let id = dormant_session(&home, &project);
    home_with_model(&home, &tool_model(json!({"command": "echo ran > marker"})));

    let mut term = terminal(&home, &elsewhere, &["session", "open", &id]);
    term.wait_for("socks are sorted");
    term.command("fold the towels");
    term.wait_for("the terminal said it");
    assert!(project.join("marker").exists());
    assert!(!elsewhere.join("marker").exists());
}

#[test]
fn a_session_whose_directory_is_gone_keeps_the_draft_and_runs_nothing() {
    let home = answering();
    let (project, elsewhere) = (mu_testutil::tmp(), mu_testutil::tmp());
    let id = dormant_session(&home, &project);
    let path = only_row(&home, &elsewhere)["path"].as_str().unwrap().to_string();
    std::fs::remove_dir_all(project.path()).unwrap();
    let before = std::fs::read(&path).unwrap();

    let mut term = terminal(&home, &elsewhere, &["session", "open", &id]);
    term.wait_for("socks are sorted");
    term.command("fold the towels");
    term.wait_for("no longer exists");
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

/// Points the stored key of `home` at another fake model.
fn home_with_model(home: &Path, base: &str) {
    let store = json!({"version": 1, "providers": {"anthropic": {"key": "sk-test-key", "baseUrl": base}}});
    std::fs::write(home.join("auth.json"), store.to_string()).unwrap();
}

/// Makes the UI redraw everything by changing the terminal's width; returns what it had drawn before.
fn redraw(term: &Term) -> usize {
    let drawn = term.out.lock().unwrap().len();
    let ws = libc::winsize { ws_row: 50, ws_col: 200, ws_xpixel: 0, ws_ypixel: 0 };
    // SAFETY: the pty's master stays open in `term`, and the kernel only reads `ws`.
    assert_eq!(unsafe { libc::ioctl(term.writer.as_raw_fd(), libc::TIOCSWINSZ as _, &ws) }, 0);
    drawn
}

#[test]
fn a_message_to_a_session_locked_elsewhere_stays_a_draft() {
    let home = answering();
    let cwd = mu_testutil::tmp();
    let id = dormant_session(&home, &cwd);
    let path = only_row(&home, &cwd)["path"].as_str().unwrap().to_string();

    let mut term = terminal(&home, &cwd, &["session", "open", &id]);
    term.wait_for("socks are sorted");
    term.wait_for("type here");
    let held = std::fs::File::open(&path).unwrap();
    held.try_lock().expect("opening a dormant session does not lock it");
    let before = std::fs::read(&path).unwrap();

    term.command("fold the towels");
    // Typed after Enter: it lands behind the draft only if the composer still has it.
    term.send("qq");
    term.wait_for("qq");
    let drawn = redraw(&term);
    wait_until("the composer to show the kept draft", || {
        String::from_utf8_lossy(&term.out.lock().unwrap()[drawn..]).contains("fold the towelsqq")
    });
    assert_eq!(std::fs::read(&path).unwrap(), before);
}
