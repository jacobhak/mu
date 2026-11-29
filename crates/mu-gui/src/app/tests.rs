//! Quitting, end to end over a fake `mu`: the agents are listed, stopped and forgotten, the alert is asked when one
//! is busy, and `done` (what ends the app) runs once, whichever way the user answers.

use super::*;
use gpui::{Context, IntoElement, Render, TestAppContext, VisualTestContext};
use std::cell::Cell;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

struct Blank;

impl Render for Blank {
    fn render(&mut self, _: &mut gpui::Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::div()
    }
}

/// A `mu` that lists `rows` (one JSON object a line) and says the id of each agent it is told to stop on the pipe
/// `up`: the quit does not wait for a stop, so a test reads `up` (blocking until the stop runs) to know it was asked.
fn fake_mu(dir: &Path, rows: &str) -> PathBuf {
    let mu = dir.join("mu");
    let script = format!(
        "#!/bin/sh\ncase \"$2\" in\n  list) cat <<'ROWS'\n{rows}\nROWS\n  ;;\n  stop) echo \"$3\" > \"{}/up\" ;;\nesac\n",
        dir.display()
    );
    std::fs::write(&mu, script).unwrap();
    std::fs::set_permissions(&mu, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(std::process::Command::new("mkfifo").arg(dir.join("up")).status().unwrap().success());
    mu
}

/// The id the next stop of the fake `mu` says. Blocks until one runs.
fn stop_asked(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("up")).unwrap().trim().to_string()
}

fn row(id: &str, running: bool) -> String {
    format!(r#"{{"id":"{id}","cwd":"/w","started":1,"running":{running},"waiting":false}}"#)
}

fn window(cx: &mut TestAppContext) -> &mut VisualTestContext {
    cx.update(gpui_component::init);
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let blank = cx.new(|_| Blank);
        Root::new(blank, window, cx)
    });
    vcx
}

/// Runs the quit over `rows` with the agents in `started`; returns how often the app was told to end.
fn quit(vcx: &mut VisualTestContext, dir: &Path, rows: &str, started: &[&str], answer: Option<&str>) -> usize {
    let (mu, file) = (fake_mu(dir, rows), dir.join("started.json"));
    for id in started {
        Started::add(&file, id).unwrap();
    }
    let ended = Rc::new(Cell::new(0));
    let count = ended.clone();
    vcx.executor().allow_parking();
    vcx.update(|_, cx| quit_with(cx, mu, file, Rc::new(move |_| count.set(count.get() + 1))));
    vcx.run_until_parked();
    if let Some(button) = answer {
        assert!(vcx.has_pending_prompt(), "the alert is asked");
        vcx.simulate_prompt_answer(button);
    } else {
        assert!(!vcx.has_pending_prompt(), "no alert when nothing is busy");
    }
    vcx.run_until_parked();
    ended.get()
}

#[gpui::test]
fn with_no_agent_the_app_ends_at_once(cx: &mut TestAppContext) {
    let vcx = window(cx);
    let dir = mu_testutil::tmp();
    assert_eq!(quit(vcx, dir.path(), "", &[], None), 1);
}

#[gpui::test]
fn an_idle_agent_the_app_started_is_stopped_and_forgotten_then_the_app_ends(cx: &mut TestAppContext) {
    let vcx = window(cx);
    let dir = mu_testutil::tmp();
    let rows = format!("{}\n{}", row("mine", false), row("theirs", false));
    assert_eq!(quit(vcx, dir.path(), &rows, &["mine"], None), 1);
    assert_eq!(stop_asked(dir.path()), "mine", "only its own");
    assert!(!Started::load(&dir.path().join("started.json")).contains("mine"));
}

#[gpui::test]
fn a_busy_agent_asks_and_stop_agents_and_quit_stops_it_then_ends(cx: &mut TestAppContext) {
    let vcx = window(cx);
    let dir = mu_testutil::tmp();
    assert_eq!(quit(vcx, dir.path(), &row("mine", true), &["mine"], Some("Stop Agents and Quit")), 1);
    assert_eq!(stop_asked(dir.path()), "mine");
}

#[gpui::test]
fn a_busy_agent_asks_and_leave_running_ends_without_stopping(cx: &mut TestAppContext) {
    let vcx = window(cx);
    let dir = mu_testutil::tmp();
    assert_eq!(quit(vcx, dir.path(), &row("mine", true), &["mine"], Some("Leave Running")), 1);
    assert!(Started::load(&dir.path().join("started.json")).contains("mine"), "not stopped, so still listed");
}

#[gpui::test]
fn cancel_keeps_the_app_open(cx: &mut TestAppContext) {
    let vcx = window(cx);
    let dir = mu_testutil::tmp();
    assert_eq!(quit(vcx, dir.path(), &row("mine", true), &["mine"], Some("Cancel")), 0);
    assert!(Started::load(&dir.path().join("started.json")).contains("mine"));
}
