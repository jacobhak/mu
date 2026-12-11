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

/// A `mu` that lists `rows` (one JSON object a line) and writes the id of each agent it is told to stop to `stops`.
/// An id in `ignoring` does not stop: its `mu agent stop` runs on, as one does for an agent that ignores SIGTERM.
fn fake_mu(dir: &Path, rows: &str, ignoring: &[&str]) -> PathBuf {
    let mu = dir.join("mu");
    let script = format!(
        "#!/bin/sh\ncase \"$2\" in\n  list) cat <<'ROWS'\n{rows}\nROWS\n  ;;\n  stop) echo \"$3\" >> \"{d}/stops\"; case \" {ignoring} \" in *\" $3 \"*) sleep 30 ;; esac ;;\nesac\n",
        d = dir.display(),
        ignoring = ignoring.join(" "),
    );
    std::fs::write(&mu, script).unwrap();
    std::fs::set_permissions(&mu, std::fs::Permissions::from_mode(0o755)).unwrap();
    mu
}

/// A `mu` whose listing fails.
fn failing_mu(dir: &Path) -> PathBuf {
    let mu = dir.join("mu");
    std::fs::write(&mu, "#!/bin/sh\necho 'cannot read the run directory' >&2\nexit 1\n").unwrap();
    std::fs::set_permissions(&mu, std::fs::Permissions::from_mode(0o755)).unwrap();
    mu
}

/// The ids the fake `mu` was told to stop, in order.
fn stops(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("stops")).unwrap_or_default().lines().map(String::from).collect()
}

fn row(id: &str, running: bool) -> String {
    format!(r#"{{"id":"{id}","cwd":"/w","started":1,"running":{running},"waiting":false,"locked":false,"clients":[]}}"#)
}

fn window(cx: &mut TestAppContext) -> &mut VisualTestContext {
    cx.update(gpui_component::init);
    let (_root, vcx) = cx.add_window_view(|window, cx| {
        let blank = cx.new(|_| Blank);
        Root::new(blank, window, cx)
    });
    vcx
}

const WAIT: Duration = Duration::from_millis(300);

/// Runs the quit with `mu` and the agents in `started`; returns how often the app was told to end.
fn quit_with_mu(vcx: &mut VisualTestContext, dir: &Path, mu: PathBuf, started: &[&str], answer: Option<&str>) -> usize {
    let file = dir.join("started.json");
    for id in started {
        Started::add(&file, id).unwrap();
    }
    let ended = Rc::new(Cell::new(0));
    let count = ended.clone();
    vcx.executor().allow_parking();
    let mu = launch::Mu::with_bin(mu, &Home::from_env());
    vcx.update(|_, cx| {
        quit_with(cx, vec![Target { mu, path: file }], WAIT, Rc::new(move |_| count.set(count.get() + 1)))
    });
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

/// Runs the quit over `rows` with the agents in `started`.
fn quit(vcx: &mut VisualTestContext, dir: &Path, rows: &str, started: &[&str], answer: Option<&str>) -> usize {
    quit_with_mu(vcx, dir, fake_mu(dir, rows, &[]), started, answer)
}

fn started_ids(dir: &Path) -> Vec<String> {
    Started::load(&dir.join("started.json")).ids().to_vec()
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
    assert_eq!(stops(dir.path()), ["mine"], "only its own");
    assert!(!started_ids(dir.path()).contains(&"mine".to_string()));
}

#[gpui::test]
fn a_busy_agent_asks_and_stop_agents_and_quit_stops_it_then_ends(cx: &mut TestAppContext) {
    let vcx = window(cx);
    let dir = mu_testutil::tmp();
    assert_eq!(quit(vcx, dir.path(), &row("mine", true), &["mine"], Some("Stop Agents and Quit")), 1);
    assert_eq!(stops(dir.path()), ["mine"]);
    assert!(started_ids(dir.path()).is_empty(), "gone, so forgotten");
}

#[gpui::test]
fn a_busy_agent_asks_and_leave_running_ends_without_stopping(cx: &mut TestAppContext) {
    let vcx = window(cx);
    let dir = mu_testutil::tmp();
    assert_eq!(quit(vcx, dir.path(), &row("mine", true), &["mine"], Some("Leave Running")), 1);
    assert!(started_ids(dir.path()).contains(&"mine".to_string()), "not stopped, so still listed");
    assert!(stops(dir.path()).is_empty());
}

#[gpui::test]
fn cancel_keeps_the_app_open(cx: &mut TestAppContext) {
    let vcx = window(cx);
    let dir = mu_testutil::tmp();
    assert_eq!(quit(vcx, dir.path(), &row("mine", true), &["mine"], Some("Cancel")), 0);
    assert!(started_ids(dir.path()).contains(&"mine".to_string()));
}

#[gpui::test]
fn a_listing_that_fails_stops_and_forgets_nothing_and_the_alert_says_so(cx: &mut TestAppContext) {
    let vcx = window(cx);
    let dir = mu_testutil::tmp();
    let mu = failing_mu(dir.path());
    assert_eq!(quit_with_mu(vcx, dir.path(), mu.clone(), &["mine"], Some("Cancel")), 0, "Cancel keeps the app open");
    assert_eq!(started_ids(dir.path()), ["mine"]);
    assert_eq!(quit_with_mu(vcx, dir.path(), mu, &[], Some("Quit Anyway")), 1);
    assert_eq!(started_ids(dir.path()), ["mine"], "still listed for the next start");
    assert!(stops(dir.path()).is_empty());
}

#[gpui::test]
fn an_agent_that_ignores_the_stop_stays_listed_when_the_app_ends(cx: &mut TestAppContext) {
    let vcx = window(cx);
    let dir = mu_testutil::tmp();
    let rows = format!("{}\n{}", row("stubborn", false), row("polite", false));
    let mu = fake_mu(dir.path(), &rows, &["stubborn"]);
    assert_eq!(quit_with_mu(vcx, dir.path(), mu, &["stubborn", "polite"], None), 1);
    assert_eq!(started_ids(dir.path()), ["stubborn"]);
}

/// Runs `stop_and_quit` over no agents with `done`; returns whether the windows' files were being written while `done`
/// ran and once everything had settled.
fn writes_around_a_quit(vcx: &mut VisualTestContext, done: impl Fn(&mut App) + 'static) -> (Option<bool>, bool) {
    let dir = mu_testutil::tmp();
    let file = dir.path().join("started.json");
    let mu = launch::Mu::with_bin(fake_mu(dir.path(), "", &[]), &Home::from_env());
    let during = Rc::new(Cell::new(None));
    let record = during.clone();
    vcx.executor().allow_parking();
    vcx.update(|_, cx| {
        windows::started(cx);
        let plan = quit::plan(&Started::load(&file), &[]);
        let done: Done = Rc::new(move |cx| {
            record.set(Some(windows::writing(cx)));
            done(cx);
        });
        stop_and_quit(cx, vec![(Target { mu, path: file }, plan)], WAIT, done);
        assert!(!windows::writing(cx), "nothing is written while the agents stop");
    });
    vcx.run_until_parked();
    (during.get(), vcx.update(|_, cx| windows::writing(cx)))
}

#[gpui::test]
fn a_quit_that_does_not_end_the_app_lets_the_windows_files_follow_the_windows_again(cx: &mut TestAppContext) {
    let vcx = window(cx);
    let (during, after) = writes_around_a_quit(vcx, |_| {});
    assert_eq!(during, Some(false), "nothing is written while the quit is deciding the app's end");
    assert!(after, "the app is still there: the files follow its windows again");
}

#[gpui::test]
fn a_quit_that_ends_the_app_writes_nothing_more(cx: &mut TestAppContext) {
    let vcx = window(cx);
    let (during, after) = writes_around_a_quit(vcx, windows::quitting);
    assert_eq!(during, Some(false));
    assert!(!after, "the app is ending: what stopping the agents leaves is not written");
}

#[gpui::test]
fn a_started_agent_that_is_no_longer_listed_is_forgotten(cx: &mut TestAppContext) {
    let vcx = window(cx);
    let dir = mu_testutil::tmp();
    assert_eq!(quit(vcx, dir.path(), &row("other", false), &["exited"], None), 1);
    assert!(started_ids(dir.path()).is_empty());
}
