//! The jobs view: the agent's background jobs as a table, with the selected one's details below it; in a bar, a list
//! with the same details. `o` shows a running job's forwarded port. The keys are the TUI's `jobs` context
//! (`keymap/jobs.rs`); `on_action` turns them into an `Outcome` for the caller to carry out, since a kill or a port
//! belongs to the session, not to the view.
use super::{
    Icon, ViewCtx, card, dim, icon, meta, mono, row, row_fg, scroll_list, separator, shortcut, small, text, ui,
};
use crate::theme::{Theme, metrics, ty};
use crate::ux::{self, Refusal, copy, press};
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, Div, ElementId, Hsla, SharedString, Stateful, div};
use mu_base::events::{JobKind, SubagentState, SubagentStatus};
use mu_front::agent_view::AgentView;
use mu_front::keymap::{self, Bind};
use std::time::SystemTime;

/// The fixed-width columns; "Last activity" takes what is left, so the name keeps room.
const HEADERS: [&str; 5] = ["Agent", "Tools", "Elapsed", "Cost", "Ports"];
/// How many rows a page moves the selection.
const PAGE: usize = 10;
/// The jobs the wide table shows before it scrolls.
const TABLE_ROWS: f32 = 8.0;

/// A job as the view shows it: a snapshot of `SubagentStatus` with its cost, its output and its keys' facts.
#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    pub name: String,
    pub agent: String,
    pub kind: JobKind,
    pub state: SubagentState,
    pub tools: u32,
    pub elapsed: String,
    pub cost: String,
    pub ports: Vec<u16>,
    pub last: String,
    pub task: String,
    pub note: Option<String>,
    /// The job's output so far (a bash job), one entry per line.
    pub output: Vec<String>,
    /// A subagent with a session file has a transcript to open.
    pub has_session: bool,
}

impl Job {
    /// `status` as the view shows it at `now`. `cost` is what the job's session has cost, when it is known.
    pub fn of(status: &SubagentStatus, cost: Option<f64>, output: Option<&str>, now: SystemTime) -> Job {
        let secs = status.ended.unwrap_or(now).duration_since(status.started).map(|d| d.as_secs()).unwrap_or(0);
        Job {
            name: status.name.clone(),
            agent: status.agent.clone(),
            kind: status.kind,
            state: status.state.clone(),
            tools: status.tools,
            elapsed: copy::duration(std::time::Duration::from_secs(secs)),
            // gate: allow(swallowed-error) a job without a cost shows none: an empty string
            cost: cost.map(|c| format!("${c:.2}")).unwrap_or_default(),
            ports: status.ports.clone(),
            last: status.last.clone(),
            task: status.task.clone(),
            note: status.note.clone().filter(|n| !n.is_empty()),
            // gate: allow(swallowed-error) a job without output shows none: an empty list
            output: output.map(|o| o.lines().map(str::to_string).collect()).unwrap_or_default(),
            has_session: status.session.is_some(),
        }
    }

    fn running(&self) -> bool {
        self.state.is_active()
    }
}

/// Every job of a session, from its view: the cost of each subagent's session and the output of each bash job.
pub fn rows(v: &AgentView, now: SystemTime) -> Vec<Job> {
    v.jobs
        .iter()
        .map(|j| {
            let cost = j.session.as_ref().and_then(|s| v.child_costs.get(s).copied());
            Job::of(j, cost, v.job_out.get(&j.name).map(String::as_str), now)
        })
        .collect()
}

/// Which part of the selected job the card below the table shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// The job's output.
    #[default]
    Plain,
    /// The port the job listens on is forwarded to this machine.
    Forwarded,
}

/// What the view keeps between frames: the selection and the mode it shows the selected job in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub at: usize,
    pub mode: Mode,
}

impl State {
    /// Moves the selection; a mode belongs to the job it was asked for, so it goes too.
    fn select(&mut self, to: usize) {
        if to != self.at {
            self.at = to;
            self.mode = Mode::Plain;
        }
    }

    /// The port is forwarded (`o`): the card shows the forwarding line.
    pub fn forwarded(&mut self) {
        self.mode = Mode::Forwarded;
    }
}

/// What a key asks the session to do. The view changes nothing else on its own.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// The tile closes (`q`, Esc).
    Close,
    /// Enter: open the selected job, a subagent's transcript or a bash job's output, in a tile of its own.
    Open(usize),
    /// `x`: cancel the job of this name.
    Kill(String),
    /// `X`: cancel every running job, once the platform's alert says so. `running` is how many would stop.
    KillAll { running: usize },
    /// `o`: forward these ports of the running job to this machine.
    OpenPorts { job: String, ports: Vec<u16> },
}

/// What a key of the `jobs` context did: it asks the session for `Some(Outcome)`, changes the view alone (`None`), or
/// is refused with the reason.
pub type Reply = ux::Outcome<Option<Outcome>>;

/// The keys of the `jobs` context, by the action names `keymap/jobs.rs` gives them. Any other action changes nothing.
pub fn on_action(s: &mut State, jobs: &[Job], ctx: &str, name: &str) -> Reply {
    if ctx != "jobs" {
        return Ok(None);
    }
    let last = jobs.len().saturating_sub(1);
    let selected = jobs.get(s.at);
    let pick = || selected.ok_or_else(|| Refusal::new("No job is selected."));
    let ask = |o: Outcome| Ok(Some(o));
    match name {
        "close" => return ask(Outcome::Close),
        "down" => s.select((s.at + 1).min(last)),
        "up" => s.select(s.at.saturating_sub(1)),
        "top" => s.select(0),
        "bottom" => s.select(last),
        "page_down" => s.select((s.at + PAGE).min(last)),
        "page_up" => s.select(s.at.saturating_sub(PAGE)),
        "open" => {
            pick()?;
            return ask(Outcome::Open(s.at));
        }
        "kill" => {
            let j = pick()?;
            if !j.running() {
                return Err(Refusal::new(format!("{} is not running.", j.name)));
            }
            return ask(Outcome::Kill(j.name.clone()));
        }
        "kill_all" => {
            let running = running_count(jobs);
            if running == 0 {
                return Err(Refusal::new("No job is running."));
            }
            return ask(Outcome::KillAll { running });
        }
        "open_port" => {
            let j = pick()?;
            if !j.running() {
                return Err(Refusal::new(format!("{} is not running.", j.name)));
            }
            if j.ports.is_empty() {
                return Err(Refusal::new(format!("{} listens on no port.", j.name)));
            }
            return ask(Outcome::OpenPorts { job: j.name.clone(), ports: j.ports.clone() });
        }
        _ => {}
    }
    Ok(None)
}

fn running_count(jobs: &[Job]) -> usize {
    jobs.iter().filter(|j| j.running()).count()
}

#[cfg(feature = "shots")]
pub fn view(c: &ViewCtx, wide: bool, jobs: &[Job], st: &State) -> AnyElement {
    view_with(c, wide, jobs, st, None)
}

pub fn view_with(c: &ViewCtx, wide: bool, jobs: &[Job], st: &State, scroll: Option<&gpui::ScrollHandle>) -> AnyElement {
    if wide { wide_view(c, jobs, st, scroll) } else { narrow_view(c, jobs, st, scroll) }
}

/// The state icon: a running job spins in accent, a finished one is ok, a failed one err.
fn job_icon(t: &Theme, s: &SubagentState) -> (Icon, Hsla) {
    match s {
        SubagentState::Queued => (Icon::Loader, t.tertiary),
        SubagentState::Running => (Icon::Loader, t.accent),
        SubagentState::Done => (Icon::CircleCheck, t.ok),
        SubagentState::Failed => (Icon::CircleX, t.err),
    }
}

/// Where the job listens, as the TUI's jobs panel prints it after the cost.
fn port_list(ports: &[u16]) -> String {
    ports.iter().map(|p| format!(":{p}")).collect::<Vec<_>>().join(" ")
}

fn cell(id: impl Into<ElementId>, d: Div, w: f32, text: impl Into<SharedString>) -> Stateful<Div> {
    let text: SharedString = text.into();
    press::truncated(id, d.w(pt(w)).flex_none().child(text.clone()), text)
}

fn name_cell() -> Div {
    div().flex().items_center().gap(pt(metrics::GRID)).flex_1().min_w_0()
}

/// Each fixed column's width: its widest cell (or header) in characters, at the small style's size.
#[derive(Clone, Copy)]
struct Widths {
    agent: f32,
    tools: f32,
    elapsed: f32,
    cost: f32,
    ports: f32,
}

fn widths(jobs: &[Job]) -> Widths {
    let mut n = [0usize; 5];
    for (w, h) in n.iter_mut().zip(HEADERS) {
        *w = h.chars().count();
    }
    for j in jobs {
        let cells = [
            j.agent.chars().count(),
            j.tools.to_string().chars().count(),
            j.elapsed.chars().count(),
            j.cost.chars().count(),
            port_list(&j.ports).chars().count(),
        ];
        for (w, k) in n.iter_mut().zip(cells) {
            *w = (*w).max(k);
        }
    }
    let em = |i: usize| n[i] as f32 * ty::SUBHEADLINE.size;
    Widths { agent: em(0), tools: em(1), elapsed: em(2), cost: em(3), ports: em(4) }
}

/// The header's counts: running, and the rest.
fn counts(jobs: &[Job]) -> (usize, usize) {
    let running = running_count(jobs);
    (running, jobs.len() - running)
}

fn wide_view(c: &ViewCtx, jobs: &[Job], st: &State, scroll: Option<&gpui::ScrollHandle>) -> AnyElement {
    let t = c.t;
    let (running, finished) = counts(jobs);
    let header = div()
        .flex()
        .items_center()
        .gap(pt(metrics::STACK))
        .p(pt(metrics::PAD))
        .child(ui(t).flex_none().font_weight(ty::BODY.emphasized).child("Jobs"))
        .child(small(t).child(format!("{running} running · {finished} finished")));

    let w = widths(jobs);
    let rows = scroll_list("jobs-table", Some(st.at))
        .max_h(pt(metrics::ROW_H * TABLE_ROWS))
        .children(jobs.iter().enumerate().map(|(i, j)| job_row(c, j, w, i, i == st.at)));
    let table =
        div().flex().flex_col().flex_none().px(pt(metrics::PAD)).pb(pt(metrics::PAD)).child(head_row(t, w)).child(rows);

    let mut root = div().flex().flex_col().size_full().child(header).child(table);
    if let Some(j) = jobs.get(st.at) {
        root = root.child(separator(t)).child(details(c, j, st, scroll));
    }
    root = root.child(separator(t)).child(footer(c, jobs.get(st.at), running > 0));
    dim(c, root).into_any_element()
}

/// In a bar: the jobs as a list above the selected job's details, which scroll rather than clip.
fn narrow_view(c: &ViewCtx, jobs: &[Job], st: &State, scroll: Option<&gpui::ScrollHandle>) -> AnyElement {
    let t = c.t;
    let (running, finished) = counts(jobs);
    let list = scroll_list("jobs-list", Some(st.at))
        .flex_1()
        .min_h_0()
        .px(pt(metrics::PAD))
        .pb(pt(metrics::GRID))
        .children(jobs.iter().enumerate().map(|(i, j)| narrow_row(c, j, i, i == st.at)));
    let mut root = div()
        .flex()
        .flex_col()
        .size_full()
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(pt(metrics::STACK))
                .p(pt(metrics::PAD))
                .child(ui(t).flex_none().font_weight(ty::BODY.emphasized).child("Jobs"))
                .child(press::truncated(
                    "jobs-count",
                    small(t).child(format!("{running} running · {finished} finished")),
                    format!("{running} running · {finished} finished"),
                )),
        )
        .child(list);
    if let Some(j) = jobs.get(st.at) {
        root = root.child(separator(t)).child(
            div()
                .id("jobs-details")
                .flex_shrink(1.0)
                .min_h_0()
                .overflow_y_scroll()
                .when_some(scroll, |d, h| d.track_scroll(h))
                .child(details(c, j, st, None)),
        );
    }
    dim(c, root).into_any_element()
}

/// A job in the bar: its state icon and name, then a meta line (agent, elapsed, cost).
fn narrow_row(c: &ViewCtx, j: &Job, at: usize, selected: bool) -> Div {
    let t = c.t;
    let (i, color) = job_icon(t, &j.state);
    let (sel, foc) = (selected, c.focused);
    let title = press::truncated(
        press::item_id("job-title", at),
        ui(t).text_color(row_fg(t, sel, foc, t.label)).child(j.name.clone()),
        j.name.clone(),
    );
    let facts: Vec<&str> = [j.elapsed.as_str(), j.cost.as_str()].into_iter().filter(|s| !s.is_empty()).collect();
    let detail = meta(t)
        .flex()
        .min_w_0()
        .text_color(row_fg(t, sel, foc, t.secondary))
        .child(press::truncated(press::item_id("job-agent", at), div().child(j.agent.clone()), j.agent.clone()))
        .child(
            div().flex_none().whitespace_nowrap().child(facts.iter().map(|f| format!(" · {f}")).collect::<String>()),
        );
    row(t, sel, foc)
        .items_start()
        .py(pt(metrics::GRID))
        .child(icon(i, ty::BODY, row_fg(t, sel, foc, color)))
        .child(div().flex_1().min_w_0().child(title).child(detail))
}

/// The keys that apply to the selected job, in the platform's shortcuts.
fn footer(c: &ViewCtx, j: Option<&Job>, any_running: bool) -> Div {
    let t = c.t;
    // With shortcut hints on, a key is the keymap's own (so `[keys.jobs]` shows); else the TUI's default.
    let key = |b: &Bind, fallback: &str, what: &str| match c.hint_label(b) {
        Some(label) => hint_row(t, super::key_hint_inline(t, &label), what),
        None => key_hint(t, fallback, what),
    };
    let running = j.is_some_and(Job::running);
    div()
        .flex_none()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(pt(metrics::STACK))
        .px(pt(metrics::PAD))
        .py(pt(metrics::GRID))
        .children(j.is_some().then(|| key(&keymap::JOBS_OPEN, "Enter", "Open")))
        .children(running.then(|| key(&keymap::JOBS_KILL, "x", "Cancel")))
        .children(any_running.then(|| key(&keymap::JOBS_KILL_ALL, "X", "Cancel all")))
        .children(j.is_some_and(|j| running && !j.ports.is_empty()).then(|| key(&keymap::JOBS_OPEN_PORT, "o", "Ports")))
}

/// A key and what it does, as the menus draw a shortcut, then its name in small print.
fn key_hint(t: &Theme, keys: &str, what: &str) -> Div {
    hint_row(t, shortcut(t, keys), what)
}

fn hint_row(t: &Theme, key: Div, what: &str) -> Div {
    div().flex().items_center().gap(pt(metrics::GRID)).child(key).child(small(t).child(what.to_string()))
}

fn head_row(t: &Theme, w: Widths) -> Div {
    small(t)
        .flex()
        .items_center()
        .gap(pt(metrics::COLUMN))
        .min_h(pt(metrics::ROW_H))
        .px(pt(metrics::GRID))
        .child(name_cell().child(div().w(pt(ty::BODY.line)).flex_none()).child(press::truncated(
            "head-name",
            small(t).child("Name"),
            "Name",
        )))
        .child(cell("head-agent", small(t), w.agent, "Agent"))
        .child(cell("head-tools", small(t), w.tools, "Tools").text_right())
        .child(cell("head-elapsed", small(t), w.elapsed, "Elapsed").text_right())
        .child(cell("head-cost", small(t), w.cost, "Cost").text_right())
        .child(cell("head-ports", small(t), w.ports, "Ports"))
        .child(press::truncated("head-last", small(t).flex_1().child("Last activity"), "Last activity"))
}

fn job_row(c: &ViewCtx, j: &Job, w: Widths, at: usize, selected: bool) -> Div {
    let t = c.t;
    let (i, color) = job_icon(t, &j.state);
    let label = row_fg(t, selected, c.focused, t.label);
    let muted = row_fg(t, selected, c.focused, t.secondary);
    let id = |col: &'static str| press::child_id(press::item_id("job", at), col);
    row(t, selected, c.focused)
        .gap(pt(metrics::COLUMN))
        .child(name_cell().child(icon(i, ty::BODY, row_fg(t, selected, c.focused, color))).child(press::truncated(
            id("name"),
            ui(t).text_color(label).child(j.name.clone()),
            j.name.clone(),
        )))
        .child(cell(id("agent"), small(t).text_color(muted), w.agent, j.agent.clone()))
        .child(cell(id("tools"), small(t).text_color(muted), w.tools, j.tools.to_string()).text_right())
        .child(cell(id("elapsed"), small(t).text_color(muted), w.elapsed, j.elapsed.clone()).text_right())
        .child(cell(id("cost"), small(t).text_color(muted), w.cost, j.cost.clone()).text_right())
        .child(cell(id("ports"), small(t).text_color(muted), w.ports, port_list(&j.ports)))
        .child(press::truncated(id("last"), small(t).flex_1().text_color(muted).child(j.last.clone()), j.last.clone()))
}

/// The selected job: its name with the state icon, label and value pairs, then its card: the forwarded port's line
/// and the output, which takes the rest of the height.
fn details(c: &ViewCtx, j: &Job, st: &State, scroll: Option<&gpui::ScrollHandle>) -> Div {
    let t = c.t;
    let (i, color) = job_icon(t, &j.state);
    let ports = port_list(&j.ports);
    let mut pairs: Vec<(&'static str, String)> = vec![
        ("Task", j.task.clone()),
        ("Agent", j.agent.clone()),
        ("Tools", j.tools.to_string()),
        ("Elapsed", j.elapsed.clone()),
        ("Cost", j.cost.clone()),
        ("Last activity", j.last.clone()),
    ];
    if let Some(n) = &j.note {
        pairs.push(("Note", n.clone()));
    }
    if !ports.is_empty() {
        pairs.push(("Ports", ports));
    }
    let label_w = pairs.iter().map(|(l, _)| l.chars().count()).max().unwrap_or(0) as f32 * ty::SUBHEADLINE.size;
    let mut rows = div().flex().flex_col().gap(pt(metrics::GRID));
    for (i, (label, value)) in pairs.into_iter().enumerate() {
        rows = rows.child(
            div()
                .flex()
                .items_center()
                .gap(pt(metrics::GRID))
                .child(cell(press::item_id("job-label", i), small(t), label_w, label).text_right())
                .child(press::truncated(press::item_id("job-value", i), ui(t).flex_1().child(value.clone()), value)),
        );
    }

    let name = text(t, ty::HEADLINE)
        .flex()
        .items_center()
        .gap(pt(metrics::GRID))
        .child(icon(i, ty::HEADLINE, color))
        .child(j.name.clone());

    let forwarded = match (st.mode, j.ports.first()) {
        (Mode::Forwarded, Some(p)) => Some(
            meta(t)
                .flex()
                .items_center()
                .gap(pt(metrics::GRID))
                .child(icon(Icon::ExternalLink, ty::CALLOUT, t.secondary))
                .child(format!("forwarded :{p} → localhost:{p}")),
        ),
        _ => None,
    };

    let body = output_card(c, j.output.iter().map(String::as_str).collect(), "jobs-output", "(no output yet)", scroll);

    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .gap(pt(metrics::STACK))
        .p(pt(metrics::PAD))
        .child(name)
        .child(rows)
        .children(forwarded)
        .child(body)
}

/// A card of mono lines that scrolls; `empty` is said when there are none.
fn output_card(
    c: &ViewCtx,
    lines: Vec<&str>,
    id: &'static str,
    empty: &'static str,
    scroll: Option<&gpui::ScrollHandle>,
) -> AnyElement {
    let t = c.t;
    let mut body = mono(t).flex().flex_col();
    if lines.is_empty() {
        body = body.text_color(t.tertiary).child(empty);
    }
    for l in lines {
        body = body.child(div().min_w_0().child(if l.is_empty() { " ".to_string() } else { l.to_string() }));
    }
    card(t)
        .id(id)
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .when_some(scroll, |d, h| d.track_scroll(h))
        .p(pt(metrics::PAD))
        .child(body)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::Duration;

    fn job(name: &str, state: SubagentState) -> Job {
        Job {
            name: name.into(),
            agent: "task".into(),
            kind: JobKind::Subagent,
            state,
            tools: 1,
            elapsed: "1s".into(),
            cost: String::new(),
            ports: vec![],
            last: String::new(),
            task: String::new(),
            note: None,
            output: vec![],
            has_session: false,
        }
    }

    fn ported(name: &str) -> Job {
        Job { kind: JobKind::Bash, ports: vec![5173], ..job(name, SubagentState::Running) }
    }

    fn act(s: &mut State, jobs: &[Job], name: &str) -> Reply {
        on_action(s, jobs, "jobs", name)
    }

    fn why(r: Reply) -> String {
        r.expect_err("the key is refused").to_string()
    }

    #[test]
    fn selection_moves_and_stops_at_the_ends_and_a_move_drops_the_mode() {
        let jobs = [job("a", SubagentState::Done), job("b", SubagentState::Running), job("c", SubagentState::Done)];
        let mut s = State { mode: Mode::Forwarded, ..State::default() };
        assert_eq!(act(&mut s, &jobs, "down"), Ok(None));
        assert_eq!((s.at, s.mode), (1, Mode::Plain));
        assert_eq!(act(&mut s, &jobs, "bottom"), Ok(None));
        assert_eq!(act(&mut s, &jobs, "down"), Ok(None));
        assert_eq!(s.at, 2);
        assert_eq!(act(&mut s, &jobs, "top"), Ok(None));
        assert_eq!(act(&mut s, &jobs, "up"), Ok(None));
        assert_eq!(s.at, 0);
        assert_eq!(act(&mut s, &jobs, "page_down"), Ok(None));
        assert_eq!(s.at, 2);
    }

    /// A key that is not a cursor move (which at an end of the list stays put, as every list's does) asks the
    /// session for something or says why it cannot, wherever the selection is.
    #[test]
    fn a_job_key_that_cannot_apply_says_why() {
        let lists: [(&str, Vec<Job>); 3] = [
            ("an empty list", vec![]),
            ("a finished job", vec![job("plain", SubagentState::Done)]),
            ("a running job with no port", vec![job("quiet", SubagentState::Running)]),
        ];
        for (what, jobs) in lists {
            for name in ["open", "kill", "kill_all", "open_port"] {
                let mut s = State::default();
                let before = s.clone();
                let reply = act(&mut s, &jobs, name);
                assert!(
                    matches!(reply, Ok(Some(_)) | Err(_)) || s != before,
                    "{name} on {what} did nothing and said nothing"
                );
            }
        }
    }

    #[test]
    fn keys_of_other_contexts_and_actions_are_not_taken() {
        let mut s = State::default();
        assert_eq!(on_action(&mut s, &[], "chat", "down"), Ok(None));
        assert_eq!(act(&mut s, &[], "frobnicate"), Ok(None));
        assert_eq!(why(act(&mut s, &[], "open")), "No job is selected.", "nothing to open in an empty list");
    }

    #[test]
    fn kill_is_for_a_running_job_and_kill_all_counts_them_for_the_alert() {
        let jobs = [job("done", SubagentState::Done), ported("dev")];
        let mut s = State::default();
        assert_eq!(why(act(&mut s, &jobs, "kill")), "done is not running.");
        s.at = 1;
        assert_eq!(act(&mut s, &jobs, "kill"), Ok(Some(Outcome::Kill("dev".into()))));
        assert_eq!(act(&mut s, &jobs, "kill_all"), Ok(Some(Outcome::KillAll { running: 1 })));
        assert_eq!(why(act(&mut s, &[job("x", SubagentState::Done)], "kill_all")), "No job is running.");
    }

    #[test]
    fn ports_are_forwarded_for_a_running_job_that_listens() {
        let jobs = [job("sub", SubagentState::Running), ported("dev"), job("bash", SubagentState::Done)];
        let mut s = State { at: 1, ..State::default() };
        assert_eq!(
            act(&mut s, &jobs, "open_port"),
            Ok(Some(Outcome::OpenPorts { job: "dev".into(), ports: vec![5173] }))
        );
        s.at = 0;
        assert_eq!(why(act(&mut s, &jobs, "open_port")), "sub listens on no port.");
        s.at = 2;
        assert_eq!(why(act(&mut s, &jobs, "open_port")), "bash is not running.");
    }

    #[test]
    fn a_port_shows_as_a_forward() {
        let mut s = State::default();
        s.forwarded();
        assert_eq!(s.mode, Mode::Forwarded);
    }

    #[test]
    fn a_status_becomes_a_row_with_its_cost_and_its_output() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1000);
        let status = SubagentStatus {
            name: "dev".into(),
            agent: "bash".into(),
            tools: 0,
            last: "vite ready".into(),
            state: SubagentState::Running,
            kind: JobKind::Bash,
            cwd: PathBuf::from("/repo"),
            task: "npm run dev".into(),
            started: now - Duration::from_secs(160),
            ended: None,
            delivered: false,
            note: Some(String::new()),
            session: None,
            model: None,
            ports: vec![5173],
            call: None,
            result_line: None,
        };
        let j = Job::of(&status, Some(0.2), Some("VITE\nready"), now);
        assert_eq!((j.elapsed.as_str(), j.cost.as_str(), j.note.is_none()), ("2m 40s", "$0.20", true));
        assert_eq!(j.output, ["VITE", "ready"]);
        assert!(!j.has_session);
    }
}
