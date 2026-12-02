//! Scenes of the agent list (`mu-gui --shots`): the list as a tile and in a bar, with a row in each state, the
//! find field, a message under a row, a terminate asking first, and the empty list. The rows go through
//! `Listing::of`, as the app's do, so the grouping and the order are the ones the app shows.
use super::{Build, Scene};
use crate::theme::Theme;
use crate::views::AgentState;
use crate::views::ViewCtx;
use crate::views::agents::{self, Listing, Mode, Row, State};
use gpui::{AnyElement, App, Window};
use std::time::{Duration, Instant};

const W: f32 = 760.0;
const H: f32 = 560.0;
const NARROW: f32 = 330.0;

pub fn scenes() -> Vec<Scene> {
    vec![
        scene("agents, as a tile", W, true, tile),
        scene("agents, in a bar", NARROW, false, bar),
        scene("agents, in a bar, folded and cut, numbers held", NARROW, true, bar_shaped),
        scene("agents, find", W, false, find),
        scene("agents, a message under a row", W, false, message),
        scene("agents, terminate asks first", W, false, terminate),
        scene("agents, empty", W, false, empty),
    ]
}

fn scene(name: &'static str, width: f32, light: bool, build: Build) -> Scene {
    Scene { area: "Agents", name, width, height: H, light, build }
}

fn ctx(t: &Theme) -> ViewCtx<'_> {
    ViewCtx { t, focused: true, dimmed: false }
}

fn row(key: &str, title: &str, host: &str, attached: &str, ran: &str, cost: &str, state: AgentState) -> Row {
    Row {
        key: key.into(),
        title: title.into(),
        host: host.into(),
        attached: attached.into(),
        ran: ran.into(),
        cost: cost.into(),
        state,
        project: String::new(),
        started: 0,
        waiting_since: None,
        recent: false,
    }
}

/// The rows of the sketch's list: two waiting (one of another machine), a running, an idle and a finished agent
/// under this project, and one idle agent under another.
pub(super) fn listing() -> Listing {
    let waited = |secs: u64| Instant::now().checked_sub(Duration::from_secs(secs));
    let mut deploy = row("pod", "Deploy pod adapter", "test-cluster", "—", "4m", "", AgentState::NeedsYou);
    deploy.project = "~/code/private/pod-adapter".into();
    deploy.started = 900;
    deploy.waiting_since = waited(240);
    let mut flaky = row("flaky", "Fix flaky attach test", "devbox", "laptop", "12m", "$1.20", AgentState::NeedsYou);
    flaky.project = "~/code/private/mu".into();
    flaky.started = 720;
    flaky.waiting_since = waited(60);
    let mut design = row("design", "Desktop app design", "here", "—", "2h", "$3.10", AgentState::Running);
    design.project = "~/code/private/mu".into();
    design.started = 9_000;
    let mut omp = row("omp", "Bump omp to 0.46", "here", "—", "3h", "$0.20", AgentState::Idle);
    omp.project = "~/code/private/mu".into();
    omp.started = 4_000;
    let mut notes = row("notes", "Release notes", "here", "—", "1d", "$0.08", AgentState::Finished);
    notes.project = "~/code/private/mu".into();
    notes.started = 1_000;
    let mut audit = row("audit", "Formula audit", "build-pod-3", "—", "2d", "", AgentState::Idle);
    audit.project = "~/code/private/brewery".into();
    audit.started = 500;
    let past = |key: &str, title: &str, ago: &str, started: i64| {
        let mut r = row(key, title, "here", "—", ago, "", AgentState::Idle);
        r.project = "~/code/private/mu".into();
        r.started = started;
        r.recent = true;
        r
    };
    let reconnect = past("recent:a", "Attach reconnect fix", "2d", 600);
    let pod = past("recent:b", "Pod adapter test", "4d", 300);
    Listing::of(vec![deploy, flaky, design, omp, notes, audit, reconnect, pod])
}

fn draw(t: &Theme, wide: bool, st: &State) -> AnyElement {
    agents::view(&ctx(t), wide, &listing(), st, None, None, &agents::Extras::default())
}

fn tile(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    draw(t, true, &State::default())
}

fn bar(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    draw(t, false, &State { at: 2, ..State::default() })
}

/// The bar as `[gui]` shapes it: `brewery` folded, `mu` cut at three rows with "Show more", and the number keys'
/// modifier held, so the rows they reach show their numbers.
fn bar_shaped(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let mut l = listing();
    l.shape.folded.insert("~/code/private/brewery".into());
    l.shape.project_rows = 3;
    let numbers: Vec<String> = l.shown("").into_iter().map(|r| r.key.clone()).take(9).collect();
    let noop: agents::OnHead = std::rc::Rc::new(|_, _, _| {});
    let extras = agents::Extras { head: Some(&noop), numbers: &numbers };
    agents::view(&ctx(t), false, &l, &State::default(), None, None, &extras)
}

fn find(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    draw(t, true, &State { at: 0, mode: Mode::Find("attach".into()) })
}

fn message(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let st = State { at: 3, mode: Mode::Message { key: "design".into(), text: "run the attach tests again".into() } };
    draw(t, true, &st)
}

fn terminate(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    draw(t, true, &State { at: 3, mode: Mode::Confirm("omp".into()) })
}

fn empty(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    agents::view(&ctx(t), true, &Listing::default(), &State::default(), None, None, &agents::Extras::default())
}
