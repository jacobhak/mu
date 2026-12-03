//! Scenes of the agent list (`mu-gui --shots`): the list as a tile and in a bar, flat and under project folders,
//! with a row in each state, the find field, a message under a row, a terminate asking first, and the empty list.
//! The rows go through `Listing::of`, as the app's do, so the order is the one the app shows.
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
        scene("agents, in a bar, light", NARROW, true, bar),
        scene("agents, in a bar, grouped", NARROW, false, bar_grouped),
        scene("agents, in a bar, grouped, folded and cut, numbers held", NARROW, true, bar_shaped),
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

#[allow(clippy::too_many_arguments)]
fn row(
    key: &str,
    title: &str,
    project: &str,
    host: &str,
    ran: &str,
    cost: &str,
    state: AgentState,
    started: i64,
) -> Row {
    Row {
        key: key.into(),
        title: title.into(),
        host: host.into(),
        attached: "—".into(),
        ran: ran.into(),
        cost: cost.into(),
        state,
        project: project.into(),
        started,
        waiting_since: None,
        recent: false,
    }
}

/// The rows of the sketch's list: a running agent, two that wait (one on another machine), idle ones in three
/// projects (two named `mu`), and ended sessions, all in one list.
pub(super) fn listing() -> Listing {
    let waited = |secs: u64| Instant::now().checked_sub(Duration::from_secs(secs));
    use AgentState::{Idle, NeedsYou, Running};
    let mu = "~/code/private/mu";
    let design = row("design", "Desktop app design", mu, "here", "2m", "$3.10", Running, 9_900);
    let mut flaky = row("flaky", "Fix flaky attach test", mu, "devbox", "12m", "$1.20", NeedsYou, 9_300);
    flaky.waiting_since = waited(60);
    let mut deploy =
        row("pod", "Deploy pod adapter", "~/code/private/pod-adapter", "test-cluster", "1h", "", NeedsYou, 8_000);
    deploy.waiting_since = waited(240);
    let omp = row("omp", "Bump omp to 0.46", mu, "here", "3h", "$0.20", Idle, 6_000);
    let billing = row("billing", "Review the billing export", "~/code/work/mu", "here", "5h", "$1.84", Idle, 5_000);
    let notes = row("notes", "Release notes", mu, "here", "1d", "$0.08", Idle, 4_000);
    let audit = row(
        "audit",
        "Read-only audit of the brewery formula pipeline and its unit conversions",
        "~/code/private/brewery",
        "here",
        "2d",
        "",
        Idle,
        3_000,
    );
    let past = |key: &str, title: &str, project: &str, ago: &str, started: i64| {
        let mut r = row(key, title, project, "here", ago, "", Idle, started);
        r.recent = true;
        r
    };
    let reconnect = past("recent:a", "Attach reconnect fix", mu, "3d", 2_000);
    let pod = past("recent:b", "Pod adapter test", "~/code/private/pod-adapter", "4d", 1_500);
    let slow = past("recent:c", "Why is the transcript slow", mu, "9d", 500);
    Listing::of(vec![design, flaky, deploy, omp, billing, notes, audit, reconnect, pod, slow])
}

fn draw(t: &Theme, wide: bool, st: &State) -> AnyElement {
    agents::view(&ctx(t), wide, &listing(), st, None, None, &agents::Extras::default())
}

fn tile(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    draw(t, true, &State::default())
}

fn bar(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    draw(t, false, &State { at: 3, ..State::default() })
}

fn bar_grouped(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let mut l = listing();
    l.shape.group = mu_base::config::AgentGroup::Project;
    agents::view(&ctx(t), false, &l, &State { at: 1, ..State::default() }, None, None, &agents::Extras::default())
}

/// The grouped bar as `[gui]` shapes it: `brewery` folded, `mu` cut at three rows with "Show more", and the number
/// keys' modifier held, so the rows they reach show their numbers.
fn bar_shaped(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let mut l = listing();
    l.shape.group = mu_base::config::AgentGroup::Project;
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
    let st = State { at: 0, mode: Mode::Message { key: "design".into(), text: "run the attach tests again".into() } };
    draw(t, true, &st)
}

fn terminate(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    draw(t, true, &State { at: 3, mode: Mode::Confirm("omp".into()) })
}

fn empty(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    agents::view(&ctx(t), true, &Listing::default(), &State::default(), None, None, &agents::Extras::default())
}
