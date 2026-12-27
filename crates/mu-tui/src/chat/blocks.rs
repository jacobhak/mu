//! Transcript blocks as the terminal draws them: mu-front lays a block out as neutral lines, and
//! this adapter gives it the TUI's width, syntax cache, charts and theme, and returns styled lines.
use crate::keymap::Keymap;
use crate::text::chart;
use crate::text::diagram;
use crate::text::highlight::syntax;
use crate::text::line::{Line, to_lines};
use crate::theme;
use mu_base::chart::Chart;
use mu_base::config::Cards;
use mu_base::events::{JobKind, SubagentStatus};
#[cfg(test)]
use mu_base::tool::ToolOutput;
use mu_front::block::layout::{self, FOCUSED_JOB_HINTS};
use mu_front::block::{Block, BlockId, Call, CallState, Entry, JobBlock, ToolBlock};
use mu_front::github::{RefScope, RefSource};
use mu_front::layout::{LayoutCx, Limits};
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;

fn draw_chart(c: &Chart, width: usize) -> Vec<mu_front::style::Line> {
    chart::render(c, width)
}

fn draw_diagram(source: &str, width: usize) -> Option<Vec<mu_front::style::Line>> {
    diagram::render(source, width)
}

static LIMITS: std::sync::OnceLock<Limits> = std::sync::OnceLock::new();

/// Sets where blocks are cut off (`[display]`), once at start-up; later calls change nothing.
pub fn set_limits(limits: Limits) {
    let _ = LIMITS.set(limits);
}

/// Where this terminal cuts blocks off.
pub fn limits() -> Limits {
    LIMITS.get().copied().unwrap_or_default()
}

static REFS: std::sync::OnceLock<std::sync::Arc<RefScope>> = std::sync::OnceLock::new();

/// Where references (`#12`, a commit) in the assistant's text are resolved, once at start-up; later calls change nothing.
pub fn set_refs(scope: std::sync::Arc<RefScope>) {
    let _ = REFS.set(scope);
}

/// The layout context of the TUI: its syntax cache, whether cards are filled, charts, cut-offs and references.
fn cx<'a>(width: usize) -> LayoutCx<'a> {
    LayoutCx::new(width, syntax())
        .limits(limits())
        .filled_cards(theme::get().cards() == Cards::Filled)
        .chart(&draw_chart)
        .diagram(&draw_diagram)
        .refs(REFS.get().map(|r| &**r as &dyn RefSource))
}

fn styled(lines: &[mu_front::style::Line]) -> Vec<Line> {
    to_lines(lines, theme::get())
}

/// `block` laid out at `width` columns.
pub fn block_lines(block: &Block, width: usize) -> Vec<Line> {
    styled(&block.layout(&cx(width)))
}

/// What the reducer committed, laid out at `width` columns; `home` shows a skill's path under `~`.
pub fn entry_lines(e: &Entry, width: usize, home: Option<&str>) -> Vec<Line> {
    styled(&e.layout(&cx(width).home(home)))
}

/// `user` block: see `layout::user_prompt`.
#[cfg(test)]
pub fn user_prompt(text: &str, width: usize, home: Option<&str>) -> Vec<Line> {
    styled(&layout::user_prompt(text, &[], &cx(width).home(home)))
}

/// The result of a finished `bash` job: its command, the newest of its output and a footer with
/// its run time and how it ended.
#[cfg(test)]
pub fn bash_job_result(r: &SubagentStatus, out: Option<&str>, expanded: bool, width: usize) -> Vec<Line> {
    let b = JobBlock::bash_result(r, out, std::time::SystemTime::now());
    styled(&layout::job(&b, &cx(width).expanded(expanded)))
}

/// Committed result of one tool call: header plus whatever box or summary the tool uses.
#[cfg(test)]
pub fn tool_result(name: &str, args: &Value, out: &ToolOutput, expanded: bool, width: usize) -> Vec<Line> {
    styled(&layout::tool(&ToolBlock::result(name, args, out), &cx(width).expanded(expanded)))
}

/// Stands in for the spinner glyph in a cached card.
const SPIN_MARK: char = '\u{e000}';

/// Tells layouts made under different themes apart.
pub fn theme_key() -> usize {
    std::ptr::from_ref(theme::get()) as usize
}

/// `(entry generation, width, elapsed seconds, theme)`.
type CallKey = (u64, usize, u64, usize);

/// An expanded job's rows around the one with its run time, and what they were laid out from.
struct JobCard {
    width: usize,
    theme: usize,
    task: String,
    agent: String,
    kind: JobKind,
    cwd: PathBuf,
    last: String,
    out: Option<String>,
    before: Vec<Line>,
    after: Vec<Line>,
}

/// Layouts of the running tool and job cards, kept across spinner ticks.
#[derive(Default)]
pub struct LiveCards {
    calls: HashMap<BlockId, (CallKey, Vec<Line>)>,
    jobs: HashMap<String, JobCard>,
}

impl LiveCards {
    /// Forgets the calls and jobs that are gone.
    pub fn retain(&mut self, call: impl Fn(BlockId) -> bool, job: impl Fn(&str) -> bool) {
        self.calls.retain(|id, _| call(*id));
        self.jobs.retain(|name, _| job(name));
    }

    /// Viewport rows for an open call: running, or with its arguments still streaming.
    pub fn call(&mut self, e: &Entry, c: &Call, spin: char, width: usize) -> Vec<Line> {
        let elapsed = if c.state == CallState::Running { c.started.elapsed().as_secs() } else { 0 };
        let key = (e.generation, width, elapsed, theme_key());
        let render = || {
            let block = c.live_block(limits().bash_tail);
            styled(&layout::tool(&[block], &cx(width).spin(SPIN_MARK)))
        };
        let cached = self.calls.entry(e.id).or_insert_with(|| (key, render()));
        if cached.0 != key {
            *cached = (key, render());
        }
        let mut lines = cached.1.clone();
        // Only the header's icon: the rest is the call's own text.
        if let Some(icon) = lines.first_mut().and_then(|l| l.first_mut())
            && icon.text.starts_with(SPIN_MARK)
        {
            icon.text = icon.text.replacen(SPIN_MARK, spin.encode_utf8(&mut [0; 4]), 1);
        }
        lines
    }

    /// `job_details`, laying out again only the run time's row while the rest is unchanged.
    pub fn job_details(
        &mut self,
        r: &SubagentStatus,
        now: std::time::SystemTime,
        out: Option<&str>,
        width: usize,
    ) -> Vec<Line> {
        let theme = theme_key();
        let part = |task: Vec<String>, last: Option<String>, output_tail: Option<Vec<String>>| {
            let mut b = JobBlock::details(r, now, None, 0);
            if let JobBlock::Details { task: t, last: l, output_tail: o, .. } = &mut b {
                (*t, *l, *o) = (task, last, output_tail);
            }
            styled(&layout::job(&b, &cx(width)))
        };
        let meta = part(Vec::new(), None, None);
        let hit = self.jobs.get(&r.name).is_some_and(|c| {
            c.width == width
                && c.theme == theme
                && c.task == r.task
                && c.agent == r.agent
                && c.kind == r.kind
                && c.cwd == r.cwd
                && c.last == r.last
                && c.out.as_deref() == out
        });
        if !hit {
            let JobBlock::Details { task, last, output_tail, .. } = JobBlock::details(r, now, out, limits().job_tail)
            else {
                return Vec::new();
            };
            let mut before = part(task, None, None);
            before.truncate(before.len() - meta.len());
            let mut after = part(Vec::new(), last, output_tail);
            after.drain(..meta.len());
            let card = JobCard {
                width,
                theme,
                task: r.task.clone(),
                agent: r.agent.clone(),
                kind: r.kind,
                cwd: r.cwd.clone(),
                last: r.last.clone(),
                out: out.map(str::to_string),
                before,
                after,
            };
            self.jobs.insert(r.name.clone(), card);
        }
        let c = &self.jobs[&r.name];
        [c.before.as_slice(), &meta, &c.after].concat()
    }
}

/// Live bash card around an embedded terminal screen. Returns the lines and the cursor `(row, col)` within them.
pub fn pty_live(
    args: &Value,
    rows: &[String],
    cursor: (usize, usize),
    elapsed: u64,
    waiting: bool,
    width: usize,
) -> (Vec<Line>, Option<(usize, usize)>) {
    let b = ToolBlock::Pty { args: args.clone(), rows: rows.to_vec(), cursor, elapsed, waiting };
    let (lines, cur) = layout::pty(&b, &cx(width));
    (styled(&lines), cur)
}

/// Subagent rows: state mark, name, tool count, cost and the last activity. `cost` says what a row's
/// session has spent; none, or nothing yet, leaves the figure out (omp does the same).
#[cfg(test)]
pub fn subagent_rows(
    rows: &[SubagentStatus],
    now: std::time::SystemTime,
    spin: char,
    cost: impl Fn(&SubagentStatus) -> Option<f64>,
) -> Vec<Line> {
    job_rows(rows, now, spin, cost, true)
}

/// `subagent_rows`; `with_last: false` leaves the last activity out, for a caller that shows it in full below.
#[cfg(test)]
pub fn job_rows(
    rows: &[SubagentStatus],
    now: std::time::SystemTime,
    spin: char,
    cost: impl Fn(&SubagentStatus) -> Option<f64>,
    with_last: bool,
) -> Vec<Line> {
    let cx = cx(0).spin(spin);
    let rows: Vec<_> = rows.iter().map(|r| layout::job_row(&JobBlock::row(r, now, cost(r)), &cx, with_last)).collect();
    styled(&rows)
}

/// A running job's row, with the inline marker and the keys that act on it in a row of its own when
/// `focused` (the keys as `km` binds them).
pub fn job_live(
    r: &SubagentStatus,
    now: std::time::SystemTime,
    spin: char,
    cost: Option<f64>,
    with_last: bool,
    focused: Option<&Keymap>,
    width: usize,
) -> Vec<Line> {
    let row = layout::job_row(&JobBlock::row(r, now, cost), &cx(width).spin(spin), with_last);
    match focused {
        Some(km) => styled(&layout::focused_job(row, &job_hints(km), width)),
        None => styled(&[row]),
    }
}

/// The marked job's key hints, resolved through `km`: arrows read as glyphs.
fn job_hints(km: &Keymap) -> Vec<(String, &'static str)> {
    let glyph = |l: String| match l.rsplit_once('+') {
        Some((mods, "Up")) => format!("{mods}+↑"),
        Some((mods, "Down")) => format!("{mods}+↓"),
        _ if l == "Up" => "↑".to_string(),
        _ if l == "Down" => "↓".to_string(),
        _ => l,
    };
    FOCUSED_JOB_HINTS.iter().map(|(b, label)| (glyph(km.label(b)), *label)).collect()
}

/// Rows under a job's row when expanded: its whole task, agent, run time and directory, the full
/// last activity and, for a bash job, the tail of its output. Long lines wrap, none is cut.
#[cfg(test)]
pub fn job_details(r: &SubagentStatus, now: std::time::SystemTime, out: Option<&str>, width: usize) -> Vec<Line> {
    styled(&layout::job(&JobBlock::details(r, now, out, limits().job_tail), &cx(width)))
}

/// Live thinking marker in the viewport.
pub fn thinking_live(spin: char, secs: u64) -> Line {
    to_lines(&[layout::thinking_live(spin, secs)], theme::get()).remove(0)
}

/// Gutter-only row joining separately committed thinking chunks.
pub fn thinking_gap() -> Line {
    to_lines(&[layout::thinking_gap()], theme::get()).remove(0)
}

/// Viewport rows for a tool call whose arguments are still streaming.
#[cfg(test)]
pub fn tool_streaming(name: &str, args: &Value, spin: char, width: usize) -> Vec<Line> {
    let b = ToolBlock::Streaming { name: name.to_string(), args: args.clone() };
    styled(&layout::tool(&[b], &cx(width).spin(spin)))
}

#[cfg(test)]
mod tests {
    use super::limits;
    use super::*;
    use crate::text::line::{self, line_text as text_of};
    use crate::theme::Role;
    use crossterm::style::{Attribute, Color, ContentStyle};
    use mu_base::events::SubagentState;
    use mu_base::tool::{BashMeta, FileMeta, ToolMeta};
    use mu_front::block::layout::CHART_WIDTH;
    use serde_json::json;

    fn tfg(role: Role) -> ContentStyle {
        theme::get().fg(role)
    }

    fn bold(mut s: ContentStyle) -> ContentStyle {
        s.attributes.set(Attribute::Bold);
        s
    }

    fn card_bg() -> Option<Color> {
        (theme::get().cards() == Cards::Filled).then(|| theme::get().color(Role::Surface)).flatten()
    }

    #[test]
    fn job_details_show_task_and_the_output_tail() {
        let r = SubagentStatus {
            name: "b1".into(),
            agent: "bash".into(),
            tools: 0,
            last: String::new(),
            state: SubagentState::Running,
            kind: JobKind::Bash,
            cwd: "/w".into(),
            task: "build it".into(),
            started: std::time::SystemTime::now(),
            ended: None,
            delivered: false,
            note: None,
            session: None,
            model: None,
            ports: Vec::new(),
            call: None,
            result_line: None,
        };
        let out: String = (0..20).map(|i| format!("l{i}\n")).collect();
        let text: Vec<String> =
            job_details(&r, std::time::SystemTime::now(), Some(&out), 80).iter().map(text_of).collect();
        assert!(text[0].contains("build it"));
        assert!(text[1].contains("/w"));
        assert_eq!(text.len(), 2 + limits().job_tail);
        assert!(text.last().unwrap().contains("l19"));
        assert!(!text.iter().any(|l| l.contains("l11")));
    }

    fn entry(generation: u64, state: CallState, args: Value) -> (Entry, Call) {
        let call = Call {
            id: "c".into(),
            name: "read".into(),
            args,
            builtin: true,
            kind: mu_front::block::ToolKind::from_call("read", true, &json!({})),
            state,
            started: std::time::Instant::now(),
            live: Default::default(),
        };
        let entry = Entry {
            id: BlockId(7),
            origin: mu_front::block::Origin::Agent,
            state: mu_front::block::State::Open,
            key: None,
            fold: mu_front::block::Fold::Folded,
            block: Block::Call(call.clone()),
            source_cwd: None,
            generation,
        };
        (entry, call)
    }

    #[test]
    fn a_live_card_is_laid_out_again_only_when_its_entry_or_width_changes() {
        let mut cards = LiveCards::default();
        let (e, c) = entry(1, CallState::Streaming, json!({"path": "a.rs"}));
        let first = |cards: &mut LiveCards, e: &Entry, c: &Call, spin, w| text_of(&cards.call(e, c, spin, w)[0]);
        assert!(first(&mut cards, &e, &c, '⠋', 80).starts_with("⠋ Read a.rs"));
        assert!(first(&mut cards, &e, &c, '⠙', 80).starts_with("⠙ Read a.rs"), "the spinner still turns");
        cards.calls.get_mut(&e.id).unwrap().1 = vec![line::styled("cached", |s| s)];
        assert_eq!(first(&mut cards, &e, &c, '⠋', 80), "cached");
        assert!(first(&mut cards, &e, &c, '⠋', 60).contains("a.rs"), "another width");
        let (e, c) = entry(2, CallState::Streaming, json!({"path": "b.rs"}));
        assert!(first(&mut cards, &e, &c, '⠋', 60).contains("b.rs"), "a changed entry");
        cards.retain(|_| false, |_| true);
        assert!(cards.calls.is_empty());
    }

    #[test]
    fn cached_job_details_match_a_fresh_layout_as_time_and_output_move() {
        let mut cards = LiveCards::default();
        let mut r = bash_job(SubagentState::Running, 0.0);
        r.task = format!("cd /w && {}\nsecond line", "x".repeat(100));
        let later = fixed_now() + std::time::Duration::from_secs(75);
        for (now, out) in [(fixed_now(), None), (later, None), (later, Some("one\ntwo\n")), (later, Some("three"))] {
            assert_eq!(cards.job_details(&r, now, out, 40), job_details(&r, now, out, 40));
        }
        cards.jobs.get_mut(&r.name).unwrap().before = vec![line::styled("cached", |s| s)];
        assert_eq!(text_of(&cards.job_details(&r, fixed_now(), Some("three"), 40)[0]), "cached");
        r.task = "new task".into();
        assert!(text_of(&cards.job_details(&r, fixed_now(), Some("three"), 40)[0]).contains("new task"));
    }

    #[test]
    fn job_details_wrap_a_long_task_whole_and_every_task_line() {
        let mut r = bash_job(SubagentState::Running, 0.0);
        r.task = format!("cd /w && {}\nsecond line", "x".repeat(100));
        let text: Vec<String> = job_details(&r, fixed_now(), None, 40).iter().map(text_of).collect();
        assert!(
            text.iter().all(|l| l.starts_with("    │ ") && !l.contains('…') && l.chars().count() <= 40),
            "{text:?}"
        );
        let task: String =
            text.iter().take_while(|l| !l.contains("second")).map(|l| &l[l.find('│').unwrap() + 4..]).collect();
        assert_eq!(task, r.task.lines().next().unwrap());
        assert!(text.iter().any(|l| l.contains("second line")));
        let row = |with_last| text_of(&job_rows(&[r.clone()], fixed_now(), '⠋', |_| None, with_last)[0]);
        assert_eq!(row(false), "  ⠋ bg_1 · 0.0s");
    }

    #[test]
    fn subagent_rows_show_their_cost_only_when_there_is_some() {
        let row = |state| SubagentStatus {
            name: "scout-1".into(),
            agent: "scout".into(),
            tools: 4,
            last: "read a.rs".into(),
            state,
            kind: mu_base::events::JobKind::Subagent,
            cwd: std::path::PathBuf::new(),
            task: String::new(),
            started: std::time::SystemTime::UNIX_EPOCH,
            ended: None,
            delivered: false,
            note: None,
            session: None,
            model: Some("scout · anthropic/haiku".into()),
            ports: Vec::new(),
            call: None,
            result_line: None,
        };
        let text = |cost: Option<f64>, state| text_of(&subagent_rows(&[row(state)], fixed_now(), '⠋', |_| cost)[0]);
        assert_eq!(
            text(Some(0.123), SubagentState::Running),
            "  ⠋ scout-1 · scout · anthropic/haiku · 4 tools · $0.12 · read a.rs"
        );
        assert_eq!(
            text(Some(0.5), SubagentState::Done),
            "  ✓ scout-1 · scout · anthropic/haiku · 4 tools · $0.50 · read a.rs"
        );
        let plain = "  ⠋ scout-1 · scout · anthropic/haiku · 4 tools · read a.rs";
        assert_eq!(text(None, SubagentState::Running), plain, "no session, no figure");
        assert_eq!(text(Some(0.0), SubagentState::Running), plain, "unpriced is not free: no `$0.00`");
    }

    /// The clock every row is rendered at: no real time passes between building a job and showing it.
    fn fixed_now() -> std::time::SystemTime {
        std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000)
    }

    /// A `bash` job that has been running, or ran, for `secs` seconds at `fixed_now`.
    fn bash_job(state: SubagentState, secs: f64) -> SubagentStatus {
        let elapsed = std::time::Duration::from_secs_f64(secs);
        let running = state.is_active();
        let now = fixed_now();
        let started = if running { now - elapsed } else { std::time::SystemTime::UNIX_EPOCH };
        let ended = (!running).then(|| started + elapsed);
        SubagentStatus {
            name: "bg_1".into(),
            agent: "bash".into(),
            tools: 0,
            last: "cargo build".into(),
            state,
            kind: JobKind::Bash,
            cwd: "/w".into(),
            task: "cargo build".into(),
            started,
            ended,
            delivered: true,
            note: Some("exit 0".into()),
            session: None,
            model: None,
            ports: Vec::new(),
            call: None,
            result_line: None,
        }
    }

    #[test]
    fn an_async_task_call_is_one_line() {
        let text = "Started 1 background job(s): Phase3RemoteFleet (task)\nWhen each finishes, mu automatically starts your next turn with its result; use `wait` to block on results now.";
        let out = ToolOutput::ok(text).with_display("");
        let t = texts(&tool_result(
            "task",
            &json!({"tasks": [{"name": "Phase3RemoteFleet", "task": "audit"}]}),
            &out,
            false,
            40,
        ));
        assert_eq!(t, ["● Task 1 subagent"]);
    }

    #[test]
    fn a_bash_job_row_says_how_long_it_has_run() {
        let row = |state, secs| text_of(&subagent_rows(&[bash_job(state, secs)], fixed_now(), '⠋', |_| None)[0]);
        assert_eq!(row(SubagentState::Running, 0.0), "  ⠋ bg_1 · 0.0s · cargo build", "no tool count");
        assert_eq!(row(SubagentState::Running, 12.5), "  ⠋ bg_1 · 12.5s · cargo build");
        assert_eq!(row(SubagentState::Done, 3.4), "  ✓ bg_1 · 3.4s · cargo build");
        let long = bash_job(SubagentState::Done, 184.0);
        assert_eq!(text_of(&subagent_rows(&[long], fixed_now(), '⠋', |_| None)[0]), "  ✓ bg_1 · 3m04s · cargo build");
    }

    #[test]
    fn a_finished_bash_job_is_a_bash_card_with_its_run_time() {
        let out = "Compiling mu\nFinished dev profile";
        let t = texts(&bash_job_result(&bash_job(SubagentState::Done, 3.4), Some(out), false, 40));
        assert!(t[0].starts_with('╭') && t[0].ends_with('╮'), "{t:?}");
        assert!(t[1].starts_with("│ $ cargo build") && t[1].ends_with(" │"), "{t:?}");
        assert!(t[2].starts_with("├─ Output ") && t[2].ends_with('┤'), "{t:?}");
        assert!(t[3].starts_with("│ Compiling mu") && t[4].starts_with("│ Finished dev"), "{t:?}");
        assert!(t[5].starts_with("╰─ Wall: 3.4s ") && t[5].ends_with('╯'), "{}", t[5]);
        assert!(!t[5].contains("Exit"), "a clean exit says nothing: {}", t[5]);
        assert!(t.iter().all(|l| unicode_width_of(l) == 40), "every row is full width: {t:?}");
    }

    #[test]
    fn a_failed_bash_job_keeps_its_exit_and_its_output() {
        let mut r = bash_job(SubagentState::Failed, 1.5);
        r.note = Some("exit 2".into());
        let rows = bash_job_result(&r, Some("boom"), false, 30);
        let t = texts(&rows);
        let last = t.last().unwrap();
        assert!(last.contains("Wall: 1.5s") && last.contains("Exit: 2"), "{last}");
        assert!(t.iter().any(|l| l.contains("boom")), "{t:?}");
        assert_eq!(rows[0][0].style.foreground_color, theme::get().color(Role::ErrSoft));
        let exit = rows.last().unwrap().iter().find(|s| s.text == "Exit: 2").unwrap();
        assert_eq!(exit.style.foreground_color, theme::get().color(Role::Err));
        r.note = Some("timed out".into());
        assert!(texts(&bash_job_result(&r, None, false, 30)).last().unwrap().contains("timed out"));
    }

    #[test]
    fn pty_live_cursor() {
        let (lines, cur) =
            pty_live(&json!({"command":"sudo ls"}), &["[sudo] password: ".into()], (0, 17), 1, false, 40);
        let t: Vec<String> = lines.iter().map(text_of).collect();
        let cur = cur.expect("output rows exist");
        assert!(t[cur.0].starts_with("│ [sudo] password:"), "{t:?}");
        assert_eq!(cur.1, 19);
        let (_, none) = pty_live(&json!({"command":"x"}), &[], (0, 0), 1, false, 40);
        assert_eq!(none, None, "no output rows: the cursor is hidden");
        let (lines, _) = pty_live(&json!({"command":"sudo ls"}), &["[sudo] password: ".into()], (0, 17), 1, true, 60);
        assert!(lines.iter().map(text_of).any(|l| l.contains("waiting for input")));
    }

    #[test]
    fn streaming_write_tail() {
        let content: String = (1..=20).map(|i| format!("{i}\n")).collect();
        let t: Vec<String> = tool_streaming("write", &json!({"path": "/tmp/x", "content": content}), '⠋', 60)
            .iter()
            .map(text_of)
            .collect();
        assert!(t[0].contains("Write"));
        assert!(t.iter().any(|l| l.contains("… 8 more lines")));
        assert!(t.iter().any(|l| l.contains(" 9 ")));
        assert!(t.iter().any(|l| l.contains(" 20 ")));
        assert!(t.iter().any(|l| l.contains("20 lines")));
        assert!(!t.iter().any(|l| l.trim_matches(|c: char| !c.is_alphanumeric()) == "8"));
    }

    #[test]
    fn streaming_bash_shows_command() {
        let t: Vec<String> =
            tool_streaming("bash", &json!({"command": "echo hi"}), '⠋', 60).iter().map(text_of).collect();
        assert!(t.iter().any(|l| l.contains("$ echo hi")));
    }

    fn texts(lines: &[Line]) -> Vec<String> {
        lines.iter().map(text_of).collect()
    }

    #[test]
    fn plan_write_is_one_line() {
        let mut out = ToolOutput::ok("ok");
        out.display = Some("+a\n+b\n+c".into());
        out.meta =
            Some(ToolMeta::File(FileMeta { path: "local://x-plan.md".into(), plan: true, ..Default::default() }));
        let args = json!({"path": "local://x-plan.md", "content": "a\nb\nc\n"});
        assert_eq!(texts(&tool_result("write", &args, &out, false, 60)), ["● Write local://x-plan.md · 3 lines"]);
    }

    #[test]
    fn todo_result_is_a_checklist() {
        let mut out = ToolOutput::ok("Remaining items (1): ...");
        out.details = Some(json!({"op": "done", "phases": [{"name": "Tasks", "tasks": [
            {"content": "one", "status": "completed"},
            {"content": "two", "status": "in_progress"},
            {"content": "three", "status": "blocked", "blocker": "waiting"},
            {"content": "four", "status": "pending"}]}]}));
        let t = texts(&tool_result("todo", &json!({"op": "done"}), &out, false, 40));
        assert_eq!(t, ["● Todo · 1/4", "  ✓ one", "  ▸ two", "  ! three (waiting)", "  ○ four"], "{t:?}");
        let mut cleared = ToolOutput::ok("Todo list cleared.");
        cleared.details = Some(json!({"op": "rm", "phases": []}));
        let t = texts(&tool_result("todo", &json!({"op": "rm"}), &cleared, false, 40));
        assert_eq!(t, ["● Todo", "  Todo list cleared."], "{t:?}");
    }

    #[test]
    fn chart_result_is_a_card_drawn_at_the_width_and_capped() {
        let args = json!({"kind": "bar", "title": "Weekly", "height": 6,
            "bars": [{"label": "mon", "value": 3}, {"label": "tue", "value": 9}]});
        let out = ToolOutput::ok("Chart shown");
        let rows = tool_result("chart", &args, &out, false, 40);
        let t = texts(&rows);
        assert_eq!(t[0], "● Chart Weekly");
        assert!(t[1].starts_with('╭') && t.last().unwrap().starts_with('╰'), "{t:?}");
        assert_eq!(t.len(), 1 + 6 + 2, "header, card rules and the chart's rows: {t:?}");
        assert!(rows.iter().all(|r| line::line_width(r) <= 40));
        assert!(t.iter().any(|r| r.contains("tue")), "{t:?}");
        let wide = tool_result("chart", &args, &out, false, 300);
        assert!(wide.iter().all(|r| line::line_width(r) <= CHART_WIDTH + 2), "capped");
        let bad = tool_result("chart", &json!({"kind": "bar"}), &ToolOutput::ok("fell back"), false, 40);
        assert_eq!(texts(&bad)[1], "  fell back");
    }

    #[test]
    fn diagram_result_is_a_card_and_mermaid_fences_render_or_fall_back() {
        let args = json!({"title": "Auth", "source": "flowchart LR\n  A[Client] --> B[API]"});
        let rows = tool_result("diagram", &args, &ToolOutput::ok("Diagram shown"), false, 80);
        let t = texts(&rows);
        assert_eq!(t[0], "● Diagram Auth");
        assert!(t[1].starts_with('╭') && t.last().unwrap().starts_with('╰'), "{t:?}");
        assert!(t.iter().any(|r| r.contains("Client")) && t.iter().any(|r| r.contains("API")), "{t:?}");

        let md = "```mermaid\nflowchart LR\n  A[One] --> B[Two]\n```";
        let rendered =
            texts(&block_lines(&Block::Prose { md: mu_front::text::markdown::Markdown::new(md), linked: false }, 80));
        assert!(rendered.iter().any(|r| r.contains("One") && r.contains("Two")), "{rendered:?}");
        assert!(!rendered.iter().any(|r| r.contains("```mermaid")), "rendered diagram omits code fence: {rendered:?}");

        let bad_md = "```mermaid\nnot a valid mermaid diagram\n```";
        let fallback = texts(&block_lines(
            &Block::Prose { md: mu_front::text::markdown::Markdown::new(bad_md), linked: false },
            80,
        ));
        assert!(
            fallback.iter().any(|r| r.contains("```mermaid")),
            "invalid mermaid falls back to code frame: {fallback:?}"
        );
    }

    #[test]
    fn answered_ask_shows_each_question_above_its_answer() {
        let args = json!({"questions": [
            {"id": "approve", "question": "Deploy the canary now?\nstatus: 3 services green", "header": "Release", "options": []},
            {"id": "tests", "question": "Which suite?", "options": []}
        ]});
        let out = ToolOutput::ok("User answers:\napprove: yes\ntests: \"custom text\"");
        let t = texts(&tool_result("ask", &args, &out, false, 24));
        assert_eq!(
            t[1..],
            [
                "  Release: Deploy the",
                "  canary now?",
                "  status: 3 services",
                "  green",
                "  approve: yes",
                "  Which suite?",
                "  tests: \"custom text\"",
            ],
            "{t:?}"
        );
        assert!(t.iter().all(|l| l.chars().count() <= 24), "{t:?}");
    }

    #[test]
    fn answered_ask_shows_its_context_above_the_question() {
        let args = json!({"questions": [
            {"id": "api", "question": "Keep it?", "context": "Three callers still use it.", "options": []}
        ]});
        let out = ToolOutput::ok("User answers:\napi: Keep");
        let rows = tool_result("ask", &args, &out, false, 40);
        let t = texts(&rows);
        assert_eq!(t[1..], ["  Three callers still use it.", "  Keep it?", "  api: Keep"], "{t:?}");
        assert_eq!(rows[1][1].style, ContentStyle::default());
        assert_eq!(rows[2][1].style, bold(ContentStyle::default()));
        assert_eq!(rows[3][1].style, tfg(Role::Muted));
    }

    #[test]
    fn noted_answer_wraps_so_the_note_stays_visible() {
        let args = json!({"questions": [{"id": "skip", "question": "Run the tests?", "options": []}]});
        let out =
            ToolOutput::ok("User answers:\nskip: Skip — note: \"skip the tests for now, I will run them tomorrow\"");
        let t = texts(&tool_result("ask", &args, &out, false, 30));
        assert!(t.iter().any(|l| l.contains("tomorrow")), "{t:?}");
        assert!(t.iter().any(|l| l.contains("note")), "{t:?}");
        assert!(t.iter().all(|l| l.chars().count() <= 30), "{t:?}");
    }

    #[test]
    fn multi_line_answers_stay_under_their_question() {
        let args = json!({"questions": [
            {"id": "why", "question": "Why?", "options": []},
            {"id": "next", "question": "Next?", "options": []}
        ]});
        let out = ToolOutput::ok("User answers:\nwhy: \"first line\nsecond line\"\nnext: Skip — note: \"a\nb\"");
        let t = texts(&tool_result("ask", &args, &out, false, 30));
        let at = |s: &str| t.iter().position(|l| l.contains(s)).unwrap_or_else(|| panic!("{s}: {t:?}"));
        assert!(at("first line") < at("second line\""), "{t:?}");
        assert!(at("second line\"") < at("Next?"), "the answer's last line stays with its question: {t:?}");
        assert!(at("b\"") > at("Next?"), "{t:?}");
        assert!(t.iter().all(|l| l.chars().count() <= 30), "{t:?}");
    }

    #[test]
    fn bash_box_tails_and_footer() {
        let body: String = (1..=30).map(|i| format!("row{i}\n")).collect();
        let mut out = ToolOutput::ok(format!("{body}\nWall time: 2.0 seconds\n\nCommand exited with code 0"));
        out.meta =
            Some(ToolMeta::Bash(BashMeta { output_end: body.len(), wall_secs: Some(2.0), ..Default::default() }));
        let args = json!({"command": "seq 30", "timeout": 60});
        let t = texts(&tool_result("bash", &args, &out, false, 40));
        assert_eq!(t.len(), 15);
        assert!(t[0].starts_with('╭') && t[0].ends_with('╮'));
        assert!(t[1].starts_with("│ $ seq 30") && t[1].ends_with(" │"));
        assert!(t[2].starts_with("├─ Output ") && t[2].ends_with('┤'));
        assert!(t[3].starts_with("│ … 20 more lines"));
        assert!(t[4].starts_with("│ row21") && t[13].starts_with("│ row30"));
        assert!(t[14].starts_with("╰─ Wall: 2.0s · Timeout: 60s ") && t[14].ends_with('╯'), "{}", t[14]);
        assert!(t.iter().all(|l| unicode_width_of(l) == 40), "every row is full width");
        assert_eq!(tool_result("bash", &args, &out, true, 40).len(), 1 + 1 + 1 + 30 + 1);
    }

    #[test]
    fn failed_bash_calls_use_ordinary_card_and_footer_colors() {
        let args = json!({"command": "check"});
        let body = (1..=12).map(|i| format!("row{i}\n")).collect::<String>();
        let result = |meta: BashMeta, expanded| {
            let mut out = ToolOutput::ok(&body);
            out.meta = Some(ToolMeta::Bash(BashMeta { output_end: body.len(), ..meta }));
            tool_result("bash", &args, &out, expanded, 40)
        };
        for expanded in [false, true] {
            let ordinary = result(BashMeta::default(), expanded);
            for (meta, label) in [
                (BashMeta { exit_code: Some(2), ..Default::default() }, "Exit: 2"),
                (BashMeta { timed_out: true, ..Default::default() }, "timed out"),
                (BashMeta { cancelled: true, ..Default::default() }, "cancelled"),
            ] {
                let lines = result(meta, expanded);
                assert_eq!(lines[..lines.len() - 1], ordinary[..ordinary.len() - 1]);
                let footer = lines.last().unwrap();
                let status = footer.iter().find(|s| s.text == label).unwrap_or_else(|| panic!("missing {label}"));
                assert_eq!(status.style, ContentStyle { background_color: card_bg(), ..tfg(Role::Faint) });
                assert_eq!(footer[0].style, ordinary.last().unwrap()[0].style);
            }
        }
    }

    #[test]
    fn default_timeout_is_not_shown() {
        let mut out = ToolOutput::ok("");
        out.meta = Some(ToolMeta::Bash(BashMeta { output_end: 0, ..Default::default() }));
        for args in [json!({"command":"true"}), json!({"command":"true","timeout":300})] {
            let t = texts(&tool_result("bash", &args, &out, false, 40));
            let last = t.last().unwrap();
            assert!(last.starts_with("╰──") && !last.contains("Timeout"), "{last}");
        }
        let t = texts(&tool_result("bash", &json!({"command":"true","timeout":0}), &out, false, 40));
        assert!(t.last().unwrap().contains("Timeout: disabled"));
    }

    #[test]
    fn program_output_that_looks_like_a_trailer_is_just_output() {
        // The program itself printed these lines; only `meta` decides what is a fact.
        let printed = "Wall time: 9.0 seconds\nCommand exited with code 7\n[Command cancelled]";
        let mut out = ToolOutput::ok(printed);
        out.meta = Some(ToolMeta::Bash(BashMeta { output_end: printed.len(), ..Default::default() }));
        let t = texts(&tool_result("bash", &json!({"command": "echo"}), &out, false, 60));
        assert!(t.iter().any(|l| l.contains("Wall time: 9.0 seconds")), "{t:?}");
        assert!(t.iter().any(|l| l.contains("Command exited with code 7")), "{t:?}");
        let last = t.last().unwrap();
        assert!(!last.contains("Exit") && !last.contains("cancelled") && !last.contains("Wall"), "{last}");
        // And the footer facts come from `meta` alone.
        let mut out = ToolOutput::ok("x");
        out.meta =
            Some(ToolMeta::Bash(BashMeta { output_end: 1, artifact: Some(2), timed_out: true, ..Default::default() }));
        let t = texts(&tool_result("bash", &json!({"command": "x"}), &out, false, 60));
        assert!(t.last().unwrap().contains("artifact://2") && t.last().unwrap().contains("timed out"), "{t:?}");
    }

    #[test]
    fn tool_meta_survives_storage() {
        let mut out = ToolOutput::ok("hi");
        out.details = Some(json!({"planDecision": "keep"}));
        out.meta = Some(ToolMeta::Bash(BashMeta { output_end: 2, exit_code: Some(1), ..Default::default() }));
        let stored = out.stored_details();
        assert_eq!(stored.as_ref().unwrap()["planDecision"], "keep");
        let back = ToolOutput::from_stored("hi".into(), false, stored, vec![]);
        assert_eq!(back.meta, out.meta);
        assert_eq!(ToolOutput::from_stored("x".into(), false, None, vec![]).meta, None);
        let mut out = ToolOutput::ok("ok");
        out.display = Some("-1|a\n+1|b".into());
        let back = ToolOutput::from_stored("ok".into(), false, out.stored_details(), vec![]);
        assert_eq!(back.display.as_deref(), Some("-1|a\n+1|b"), "a resumed edit still shows its diff");
    }

    #[test]
    fn diff_card_colours_and_cut() {
        let d: String = "-1|old\n".to_string() + &(1..=50).map(|i| format!("+{i}|l{i}\n")).collect::<String>();
        let mut out = ToolOutput::ok("done");
        out.display = Some(d);
        let l = tool_result("edit", &json!({"input":"[a.txt#AAAA]"}), &out, false, 40);
        // top rule (title), 40 diff rows, "more" row, bottom rule
        assert_eq!(l.len(), 1 + 40 + 1 + 1);
        assert!(text_of(&l[41]).starts_with("│ … 11 more lines"), "{}", text_of(&l[41]));
        assert_eq!(l[1][1].text, "- 1");
        assert_eq!(l[1][1].style.foreground_color, theme::get().color(Role::Err));
        assert_eq!(l[1][1].style.background_color, card_bg(), "fill applies the card surface (none when outlined)");
        assert!(text_of(&l[0]).contains("Edit: a.txt ⟦+50/-1⟧"), "{}", text_of(&l[0]));
    }

    #[test]
    fn a_tool_error_uses_ordinary_colors_and_keeps_its_message() {
        let body = format!("no such file\n{}", "detail\n".repeat(11));
        let args = json!({"path":"x"});
        let error = ToolOutput::err(body);
        for expanded in [false, true] {
            let rows = tool_result("read", &args, &error, expanded, 30);
            let ordinary = tool_result("read", &args, &ToolOutput::ok("x"), expanded, 30);
            let t = texts(&rows);
            assert_eq!(t[0], "✗ Read x");
            assert_eq!(rows[0][0].style, ordinary[0][0].style);
            let empty = tool_result("read", &args, &ToolOutput::err(""), expanded, 30);
            assert_eq!(empty, rows[..1]);
            assert!(t[1].starts_with('╭') && t[1].ends_with('╮'));
            assert_eq!(rows[1][0].style, ContentStyle { background_color: card_bg(), ..tfg(Role::Border) });
            assert_eq!(rows[2][1].text, "no such file");
            assert_eq!(rows[2][1].style, ContentStyle { background_color: card_bg(), ..tfg(Role::Muted) });
            assert!(t.iter().any(|l| l.contains("… 2 more lines")));
            assert!(t.last().unwrap().starts_with('╰'));
        }
    }

    #[test]
    fn edit_header_shows_path_only() {
        let l = tool_result("edit", &json!({"input": "[src/a.rs#B6C1]\n@@"}), &ToolOutput::ok("ok"), false, 40);
        assert_eq!(text_of(&l[0]), "● Edit src/a.rs");
    }

    #[test]
    fn user_prompt_renders_markdown() {
        let l = user_prompt("use `x` and [l](http://u)", 40, None);
        let row = text_of(&l[1]);
        assert!(row.starts_with("▎use x and l (http://u)"), "{row}");
        assert!(!row.contains('`'));
    }

    #[test]
    fn a_comment_right_under_a_quote_is_not_part_of_it() {
        let rows: Vec<String> = user_prompt("> quoted\ncool", 30, None).iter().map(text_of).collect();
        assert!(rows.iter().any(|r| r.contains("▏ quoted")), "{rows:?}");
        assert!(rows.iter().any(|r| r.starts_with("▎cool")), "{rows:?}");
    }

    #[test]
    fn skill_invocation_renders_one_header_and_args() {
        let body: String = (0..40).map(|i| format!("step {i}\n")).collect();
        let text =
            format!("<skill name=\"steward\" path=\"/opt/sk/steward/SKILL.md\">\n{body}</skill>\n\nnext keyboard");
        let l = user_prompt(&text, 60, None);
        let rows: Vec<String> = l.iter().map(text_of).collect();
        assert_eq!(rows.len(), 4, "{rows:?}");
        assert!(rows[1].starts_with("▎/skill:steward · /opt/sk/steward/SKILL.md"), "{rows:?}");
        assert!(rows[2].starts_with("▎next keyboard"), "{rows:?}");
        assert!(l.iter().all(|r| line::line_width(r) == 60));
        assert!(!rows.iter().any(|r| r.contains("step")));
    }

    #[test]
    fn skill_header_truncates_to_the_band() {
        let text = "<skill name=\"s\" path=\"/opt/a/very/long/path/that/keeps/going/SKILL.md\">\nb\n</skill>";
        let l = user_prompt(text, 30, None);
        assert_eq!(l.len(), 3);
        assert!(l.iter().all(|r| line::line_width(r) == 30));
    }

    fn unicode_width_of(l: &str) -> usize {
        use unicode_width::UnicodeWidthStr;
        l.width()
    }
}
