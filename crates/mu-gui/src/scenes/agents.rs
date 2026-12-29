//! Scenes of the agent list (`mu-gui --shots`): the list as a tile and in a bar, flat and under project folders,
//! with a row in each state, the find field, a message under a row, and the empty list.
//! The rows go through `Listing::of`, as the app's do, so the order is the one the app shows.
use super::pr_kit::mark;
use super::{Build, Scene};
use crate::theme::{Theme, metrics, ty};
use crate::views::AgentState;
use crate::views::ViewCtx;
use crate::views::agents::{self, Listing, Mode, Row, State};
use crate::views::pr::PrMark;
use crate::views::{Icon, icon, popover, row as list_row, small, ui};
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, App, Div, Window, div};
use mu_front::github::{ChecksRollup, PrState, ReviewDecision};
use std::time::{Duration, Instant};

const W: f32 = 760.0;
const H: f32 = 560.0;
const NARROW: f32 = 330.0;

pub fn scenes() -> Vec<Scene> {
    vec![
        scene("agents, as a tile", W, true, tile),
        scene("agents, in a bar", NARROW, true, bar),
        scene("agents, in a bar, pointer on an idle row", NARROW, true, bar_hover),
        scene("agents, as a tile, pointer on a working row", W, false, tile_hover),
        scene("agents, in a bar, grouped", NARROW, false, bar_grouped),
        scene("agents, in a bar, grouped, folded and cut, numbers held", NARROW, true, bar_shaped),
        scene("agents, find", W, false, find),
        scene("agents, a message under a row", W, false, message),
        scene("agents, empty", W, false, empty),
        Scene {
            area: "Agents",
            name: "Agents: PR indicator",
            width: NARROW,
            height: 600.0,
            light: true,
            build: pr_list,
        },
        scene("agents, updates available", W, true, updates),
        scene("agents, in a bar, updates available", NARROW, true, bar_updates),
        scene("agents, in a bar, an update running", NARROW, false, bar_updating),
        Scene {
            area: "Agents",
            name: "Agents: a new remote agent",
            width: 3.0 * NARROW + 4.0 * metrics::PAD,
            height: 260.0,
            light: false,
            build: new_remote,
        },
    ]
}

/// What a row of a bar says of an agent started on a remote that has had no message: today's card, and two ways to
/// say it. A keeps the host whole and puts the state in the status slot; B puts the host in a pill and the state
/// where the title would be.
fn new_remote(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let project = "~/code/private/mu-gui";
    let mut fresh = row("new", "New session", project, "dev-vm", "2m", "", AgentState::Idle, 9_500);
    fresh.attached = "—".into();
    fresh.fresh = true;
    let others = [
        row("omp", "Bump omp to 0.46", "~/code/private/mu", "here", "3h", "$0.20", AgentState::Idle, 6_000),
        row("flaky", "Fix flaky attach test", "~/code/private/mu", "dev-vm", "12m", "$1.20", AgentState::Idle, 9_300),
    ];
    let today = agents::view(
        &ctx(t),
        false,
        &Listing::of(vec![fresh, others[1].clone(), others[0].clone()]),
        &State { at: 0, ..State::default() },
        None,
        None,
        &agents::Extras::default(),
    );
    let titled = |label: &'static str, body: AnyElement| {
        div()
            .flex()
            .flex_col()
            .w(pt(NARROW))
            .gap(pt(metrics::GRID))
            .child(small(t).px(pt(metrics::PAD)).child(label))
            .child(div().flex_1().min_h_0().child(body))
    };
    let option = |pill: bool, fresh_title: &'static str, fresh_status: AnyElement| {
        let fresh_row = card(t, "mu-gui", "dev-vm", pill, fresh_status, fresh_title, true);
        div()
            .flex()
            .flex_col()
            .p(pt(metrics::PAD))
            .child(fresh_row)
            .child(card(t, "mu", "dev-vm", pill, facts(t, "12m · $1.20"), "Fix flaky attach test", false))
            .child(card(t, "mu", "here", pill, facts(t, "3h · $0.20"), "Bump omp to 0.46", false))
            .into_any_element()
    };
    let ready = small(t)
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(metrics::GRID))
        .whitespace_nowrap()
        .child(icon(Icon::CircleDashed, ty::SUBHEADLINE, t.tertiary))
        .child("Ready")
        .into_any_element();
    div()
        .size_full()
        .flex()
        .gap(pt(metrics::PAD))
        .p(pt(metrics::PAD))
        .child(titled("Today", today))
        .child(titled("A: state in the status slot", option(false, "New session", ready)))
        .child(titled(
            "B: host pill, state in the title",
            option(true, "Waiting for the first message", facts(t, "2m")),
        ))
        .into_any_element()
}

// ---------------------------------------------------------------- PR indicator

/// A bar card says its session's pull request with a leading glyph in the state's colour, the stack as `+2` after
/// the title; the cards of sessions with none keep the glyph's slot, so the titles line up. The selected card's
/// glyph is the one the tooltip is drawn for.
fn pr_listing() -> Listing {
    use AgentState::Idle;
    use ChecksRollup as C;
    use PrState::{Draft, Merged, Open};
    use ReviewDecision as R;
    let mu = "~/code/private/mu";
    let mut rows = Vec::new();
    let mut card = |key: &str, title: &str, host: &str, ran: &str, cost: &str, pr: Option<PrMark>| {
        let started = 9_000 - rows.len() as i64;
        let mut r = row(key, title, mu, host, ran, cost, Idle, started);
        r.pr = pr;
        rows.push(r);
    };
    let (changes, none) = (R::ChangesRequested, R::None);
    card("omp", "Bump omp to 0.46", "here", "3h", "$0.20", None);
    card("flaky", "Fix flaky attach test", "here", "12m", "$1.20", Some(mark(219, Open, C::Failing, changes, &[219])));
    let stack = mark(214, Open, C::Failing, changes, &[212, 214, 215]);
    card("list", "Show a session's PRs in the sidebar", "here", "2m", "$3.10", Some(stack));
    let draft = mark(222, Draft, C::Pending, R::ReviewRequired, &[222]);
    card("panel", "Sketch the PR panel", "dev-vm", "40m", "$0.84", Some(draft));
    card(
        "retry",
        "Retry the poll after a 403",
        "here",
        "1h",
        "$0.62",
        Some(mark(217, Open, C::Passing, R::Approved, &[217])),
    );
    let merged = mark(209, Merged, C::Passing, none, &[209]);
    card("notes", "Release notes for 0.46", "here", "1d", "$2.31", Some(merged));
    let mut l = Listing::of(rows);
    l.shape.group = mu_base::config::AgentGroup::None;
    l.shape.scope = mu_base::config::AgentScope::All;
    l
}

pub fn pr_list(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let l = pr_listing();
    let tip = match l.rows.iter().find_map(|r| r.pr.as_ref().filter(|m| m.extra() > 0)) {
        Some(m) => m.tip(),
        None => String::new(),
    };
    let mut lines = tip.lines();
    let head = lines.next().map_or_else(String::new, str::to_string);
    let tooltip = div()
        .flex()
        .flex_col()
        .gap(pt(metrics::GRID))
        .p(pt(metrics::PAD))
        .child(small(t).text_color(t.tertiary).child("Hover on the glyph of a card"))
        .child(
            popover(t).w(pt(260.0)).child(
                div()
                    .flex()
                    .flex_col()
                    .gap(pt(metrics::GRID))
                    .p(pt(metrics::GRID))
                    .child(ui(t).font_weight(ty::BODY.emphasized).child(head))
                    .children(lines.map(|line| small(t).child(line.to_string()))),
            ),
        );
    let st = State { at: 2, ..State::default() };
    let list = agents::view(&ctx(t), false, &l, &st, None, None, &agents::Extras::default());
    div().size_full().flex().flex_col().child(div().flex_1().min_h_0().child(list)).child(tooltip).into_any_element()
}

fn facts(t: &Theme, text: &'static str) -> AnyElement {
    small(t).flex_none().whitespace_nowrap().text_color(t.secondary).child(text).into_any_element()
}

/// A bar's card as the sketch draws it: the folder, the host (a pill in B, never cut), the status; then the title.
/// `fresh` titles are drawn in the quiet colour a placeholder has.
fn card(
    t: &Theme,
    project: &'static str,
    host: &'static str,
    pill: bool,
    status: AnyElement,
    title: &'static str,
    fresh: bool,
) -> Div {
    let host_label = if pill {
        small(t).flex_none().px(pt(metrics::GRID)).rounded(pt(metrics::RADIUS)).bg(t.fill).child(host)
    } else {
        small(t).flex_none().text_color(t.tertiary).child(host)
    };
    let (leading, trailing) = if pill { (Some(host_label), None) } else { (None, Some(host_label)) };
    let top = small(t)
        .flex()
        .items_center()
        .gap(pt(metrics::GRID))
        .min_w_0()
        .children(leading)
        .child(icon(Icon::Folder, ty::SUBHEADLINE, t.tertiary))
        .child(div().min_w_0().truncate().child(project))
        .children(trailing)
        .child(div().flex_1())
        .child(status);
    let title = ui(t).truncate().when(fresh && pill, |d| d.text_color(t.tertiary)).child(title);
    list_row(t, false, true)
        .px(pt(metrics::STACK))
        .py(pt(metrics::GRID))
        .flex_col()
        .items_stretch()
        .gap(pt(0.))
        .child(top)
        .child(title)
}

fn scene(name: &'static str, width: f32, light: bool, build: Build) -> Scene {
    Scene { area: "Agents", name, width, height: H, light, build }
}

fn ctx(t: &Theme) -> ViewCtx<'_> {
    ViewCtx { t, focused: true, dimmed: false, hints: super::hints() }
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
        began: started,
        waiting_since: None,
        archived: false,
        dormant: false,
        pending: false,
        fresh: false,
        pr: None,
    }
}

/// The rows of the sketch's list: a running agent, two that wait (one on another machine), idle ones in three
/// projects (two named `mu`), and archived sessions, all in one list.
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
        (r.archived, r.dormant) = (true, true);
        r
    };
    let reconnect = past("a", "Attach reconnect fix", mu, "3d", 2_000);
    let pod = past("b", "Pod adapter test", "~/code/private/pod-adapter", "4d", 1_500);
    let slow = past("c", "Why is the transcript slow", mu, "9d", 500);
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

/// The list with the pointer on its first row in `state`, which shows the row's Archive button.
fn hovered(t: &Theme, wide: bool, state: AgentState) -> AnyElement {
    let l = listing();
    let key = l.shown("").into_iter().find(|r| r.state == state).map(|r| r.key.clone());
    let noop: agents::OnArchive = std::rc::Rc::new(|_, _, _| {});
    let extras = agents::Extras { archive: Some(&noop), hovered: key.as_deref(), ..Default::default() };
    agents::view(&ctx(t), wide, &l, &State::default(), None, None, &extras)
}

fn bar_hover(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    hovered(t, false, AgentState::Idle)
}

fn tile_hover(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    hovered(t, true, AgentState::Running)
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
    let extras = agents::Extras { head: Some(&noop), numbers: &numbers, ..Default::default() };
    agents::view(&ctx(t), false, &l, &State::default(), None, None, &extras)
}

/// The list with the Updates card: two remotes with agents on an older build.
fn with_updates(running: bool) -> Listing {
    let mut l = listing();
    let update =
        |remote: &str, what: &str, running| agents::Update { remote: remote.into(), what: what.into(), running };
    l.software = 2;
    l.updates = vec![
        update("buildbox", "1 agent on an older build", false),
        update("devbox", "2 agents on an older build", running),
    ];
    l
}

fn draw_updates(t: &Theme, wide: bool, running: bool) -> AnyElement {
    let noop: agents::OnHead = std::rc::Rc::new(|_, _, _| {});
    let extras = agents::Extras { head: Some(&noop), numbers: &[], ..Default::default() };
    agents::view(&ctx(t), wide, &with_updates(running), &State::default(), None, None, &extras)
}

fn updates(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    draw_updates(t, true, false)
}

fn bar_updates(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    draw_updates(t, false, false)
}

fn bar_updating(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    draw_updates(t, false, true)
}

fn find(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    draw(t, true, &State { at: 0, mode: Mode::Find("attach".into()) })
}

fn message(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let st = State { at: 0, mode: Mode::Message { key: "design".into(), text: "run the attach tests again".into() } };
    draw(t, true, &st)
}

fn empty(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    agents::view(&ctx(t), true, &Listing::default(), &State::default(), None, None, &agents::Extras::default())
}
