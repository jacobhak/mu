//! Pull requests as the window draws them: the state of a PR, an issue or a commit as a glyph and a colour, and what
//! the agent list's card and the session bar say of a session's PR (`PrMark`). A draft is the quiet colour, a merged
//! PR `Theme::merged`; the shape of the glyph says the state too.
use super::{Glyph, Icon, icon};
use crate::theme::{TextStyle, Theme, metrics, ty};
use crate::ux::press;
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, App, Div, Hsla, Window, div};
use mu_front::github::{ChecksRollup, IssueState, PrState, RefKind, ReviewDecision, SessionPrs};
use mu_front::keymap::WINDOW_SHOW_PR;
use std::rc::Rc;

pub fn pr_colour(t: &Theme, s: PrState) -> Hsla {
    match s {
        PrState::Open => t.ok,
        PrState::Draft => t.tertiary,
        PrState::Merged => t.merged,
        PrState::Closed => t.err,
    }
}

pub fn pr_word(s: PrState) -> &'static str {
    match s {
        PrState::Open => "Open",
        PrState::Draft => "Draft",
        PrState::Merged => "Merged",
        PrState::Closed => "Closed",
    }
}

pub fn pr_icon(s: PrState) -> Icon {
    match s {
        PrState::Open => Icon::PrOpen,
        PrState::Draft => Icon::PrDraft,
        PrState::Merged => Icon::Merge,
        PrState::Closed => Icon::PrClosed,
    }
}

pub fn pr_glyph(t: &Theme, s: PrState, ts: TextStyle) -> Glyph {
    icon(pr_icon(s), ts, pr_colour(t, s))
}

pub fn issue_colour(t: &Theme, s: IssueState) -> Hsla {
    match s {
        IssueState::Open => t.ok,
        IssueState::Completed => t.merged,
        IssueState::NotPlanned => t.tertiary,
    }
}

pub fn issue_word(s: IssueState) -> &'static str {
    match s {
        IssueState::Open => "Open",
        IssueState::Completed => "Closed",
        IssueState::NotPlanned => "Closed as not planned",
    }
}

pub fn issue_icon(s: IssueState) -> Icon {
    match s {
        IssueState::Open => Icon::CircleDot,
        IssueState::Completed => Icon::CircleCheck,
        IssueState::NotPlanned => Icon::CircleSlash,
    }
}

/// The colour a reference chip is drawn in; a commit is plain secondary text.
pub fn ref_colour(t: &Theme, k: RefKind) -> Hsla {
    match k {
        RefKind::Pr(s) => pr_colour(t, s),
        RefKind::Issue(s) => issue_colour(t, s),
        RefKind::Commit => t.secondary,
    }
}

pub fn ref_glyph(t: &Theme, k: RefKind, ts: TextStyle) -> Glyph {
    match k {
        RefKind::Pr(s) => pr_glyph(t, s, ts),
        RefKind::Issue(s) => icon(issue_icon(s), ts, issue_colour(t, s)),
        RefKind::Commit => icon(Icon::Commit, ts, t.secondary),
    }
}

/// What a chip's tooltip says of its target besides the title: `acme/mu #214 · Open`.
pub fn ref_word(k: RefKind) -> &'static str {
    match k {
        RefKind::Pr(s) => pr_word(s),
        RefKind::Issue(s) => issue_word(s),
        RefKind::Commit => "Commit",
    }
}

pub fn checks_colour(t: &Theme, c: ChecksRollup) -> Hsla {
    match c {
        ChecksRollup::Failing => t.err,
        ChecksRollup::Pending => t.warn,
        ChecksRollup::Passing => t.ok,
        ChecksRollup::None => t.tertiary,
    }
}

/// The checks' glyph; none when the PR has no checks.
pub fn checks_glyph(t: &Theme, c: ChecksRollup, ts: TextStyle) -> Option<Glyph> {
    let i = match c {
        ChecksRollup::Failing => Icon::CircleX,
        ChecksRollup::Pending => Icon::Clock,
        ChecksRollup::Passing => Icon::CircleCheck,
        ChecksRollup::None => return None,
    };
    Some(icon(i, ts, checks_colour(t, c)))
}

pub fn checks_word(c: ChecksRollup) -> Option<&'static str> {
    match c {
        ChecksRollup::Failing => Some("checks failing"),
        ChecksRollup::Pending => Some("checks running"),
        ChecksRollup::Passing => Some("checks passing"),
        ChecksRollup::None => None,
    }
}

pub fn review_colour(t: &Theme, r: ReviewDecision) -> Hsla {
    match r {
        ReviewDecision::Approved => t.ok,
        ReviewDecision::ChangesRequested => t.err,
        ReviewDecision::ReviewRequired | ReviewDecision::None => t.tertiary,
    }
}

/// The review's glyph; none when no review is asked for.
pub fn review_glyph(t: &Theme, r: ReviewDecision, ts: TextStyle) -> Option<Glyph> {
    let i = match r {
        ReviewDecision::Approved => Icon::Check,
        ReviewDecision::ChangesRequested => Icon::CircleAlert,
        ReviewDecision::ReviewRequired => Icon::CircleDashed,
        ReviewDecision::None => return None,
    };
    Some(icon(i, ts, review_colour(t, r)))
}

pub fn review_word(r: ReviewDecision) -> Option<&'static str> {
    match r {
        ReviewDecision::Approved => Some("approved"),
        ReviewDecision::ChangesRequested => Some("changes requested"),
        ReviewDecision::ReviewRequired => Some("review required"),
        ReviewDecision::None => None,
    }
}

/// A session's PR as the agent list and the session bar say it: the one to feature, and the stack it is in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrMark {
    pub number: u64,
    pub state: PrState,
    /// The one state the session's PRs show together (the card's glyph); the featured PR's own is `state`.
    pub badge: PrState,
    pub checks: ChecksRollup,
    pub review: ReviewDecision,
    pub title: String,
    pub url: String,
    /// The numbers of the stack the PR is in, root first (just the PR when it is in none), and its place in them.
    pub stack: Vec<u64>,
    pub at: usize,
    /// Other PRs outside `stack` counted for `+N` (live ones when any PR is live, else all others).
    pub other: usize,
    /// Short labels of all other PRs outside `stack` for the tooltip.
    pub other_prs: Vec<String>,
}

impl PrMark {
    /// The featured PR of a session's set; `None` when it has none.
    pub fn of(p: &SessionPrs) -> Option<PrMark> {
        let cur_idx = p.current?;
        let cur = p.prs.get(cur_idx)?;
        let cur_stack = p.current_stack();
        let mut stack: Vec<u64> = match cur_stack {
            Some(s) => s.iter().filter_map(|e| p.prs.get(e.index)).map(|x| x.number).collect(),
            None => Vec::new(),
        };
        let at = match stack.iter().position(|n| *n == cur.number) {
            Some(i) => i,
            None => {
                stack = vec![cur.number];
                0
            }
        };
        let mut others: Vec<_> = p
            .prs
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != cur_idx && cur_stack.is_none_or(|s| !s.iter().any(|e| e.index == *i)))
            .map(|(_, pr)| pr)
            .collect();
        others.sort_by(|a, b| (b.state.is_live(), &b.updated_at).cmp(&(a.state.is_live(), &a.updated_at)));
        let other_prs = others
            .into_iter()
            .map(|pr| {
                let label = if pr.repo.same_as(&cur.repo) {
                    format!("#{}", pr.number)
                } else {
                    format!("{}#{}", pr.repo.name, pr.number)
                };
                format!("{label} ({})", pr_word(pr.state))
            })
            .collect();
        Some(PrMark {
            number: cur.number,
            state: cur.state,
            badge: p.badge.unwrap_or(cur.state),
            checks: cur.checks,
            review: cur.review,
            title: cur.title.clone(),
            url: cur.url.clone(),
            stack,
            at,
            other: p.unstacked_extra(),
            other_prs,
        })
    }

    /// How many other PRs the session shows as `+N` on the agent card: stack siblings plus `other`.
    pub fn extra(&self) -> usize {
        self.stack.len().saturating_sub(1) + self.other
    }

    /// The card's and the bar's tooltip: `#214 · Open`, the checks and the review, the stack, and other PRs.
    pub fn tip(&self) -> String {
        let mut lines = vec![format!("#{} · {}", self.number, pr_word(self.state))];
        let facts: Vec<&str> = [checks_word(self.checks), review_word(self.review)].into_iter().flatten().collect();
        if !facts.is_empty() && self.state.is_live() {
            lines.push(facts.join(" · "));
        }
        if self.stack.len() > 1 {
            let nums: Vec<String> = self.stack.iter().map(|n| format!("#{n}")).collect();
            lines.push(format!("Stack of {}: {}", self.stack.len(), nums.join(", ")));
        }
        if !self.other_prs.is_empty() {
            const MAX_TIP_OTHERS: usize = 5;
            let shown = if self.other_prs.len() > MAX_TIP_OTHERS {
                format!(
                    "{}, +{} more",
                    self.other_prs[..MAX_TIP_OTHERS].join(", "),
                    self.other_prs.len() - MAX_TIP_OTHERS
                )
            } else {
                self.other_prs.join(", ")
            };
            lines.push(format!("Other PRs: {shown}"));
        }
        lines.join("\n")
    }
}

/// What a click on the session bar's badge does.
pub type Open = Rc<dyn Fn(&mut Window, &mut App)>;

/// The numbers of a stack the badge drops when the bar is short: the ones before the PR and the ones after it.
fn others(m: &PrMark) -> (&[u64], &[u64]) {
    (&m.stack[..m.at], &m.stack[m.at + 1..])
}

/// How much narrower the badge gets when its stack is `compact`, as the text of the numbers it drops (`#212`, `#215`)
/// and the marks that stand for them (`#…`, `…`), measured by `width`. The chevrons stay.
pub fn collapse_saves(m: &PrMark, width: impl Fn(&str) -> f32) -> f32 {
    let (before, after) = others(m);
    let full: f32 = before.iter().chain(after).map(|n| width(&format!("#{n}"))).sum();
    let marks = if before.is_empty() { 0.0 } else { width("#…") } + if after.is_empty() { 0.0 } else { width("…") };
    (full - marks).max(0.0)
}

/// Whether the badge draws its stack `compact`, given the room the bar has left over (`slack`, negative when the bar
/// overflows) and what collapsing saves. It collapses on overflow and expands only when the full chain fits, so the
/// answer does not flip while the bar's width stays the same.
pub fn compact_next(compact: bool, slack: f32, saves: f32) -> bool {
    if compact { slack < saves } else { slack < 0.0 }
}

/// The badge of the session bar: after the branch, a `·`, the PR's number in its state's colour (a stack is its chain,
/// the PR's own number coloured and the others quiet; `compact` collapses the others to `#… › #214 › …`), a word for a
/// draft or a merged PR, then the checks and the review as glyphs. A click calls `open`.
pub fn bar_badge(t: &Theme, m: &PrMark, compact: bool, open: Option<Open>) -> AnyElement {
    let ts = ty::SUBHEADLINE;
    let quiet = |s: String| div().flex_none().text_color(t.tertiary).child(s);
    let chevron = || icon(Icon::ChevronRight, ts, t.tertiary);
    let (before, after) = others(m);
    let mut frag = div().flex().flex_none().items_center().gap(pt(metrics::GRID)).whitespace_nowrap();
    if compact {
        if !before.is_empty() {
            frag = frag.child(quiet("#…".into())).child(chevron());
        }
    } else {
        for n in before {
            frag = frag.child(quiet(format!("#{n}"))).child(chevron());
        }
    }
    frag = frag.child(div().flex_none().text_color(pr_colour(t, m.state)).child(format!("#{}", m.number)));
    if compact {
        if !after.is_empty() {
            frag = frag.child(chevron()).child(quiet("…".into()));
        }
    } else {
        for n in after {
            frag = frag.child(chevron()).child(quiet(format!("#{n}")));
        }
    }
    match m.state {
        PrState::Merged => frag = frag.child(div().flex_none().text_color(pr_colour(t, m.state)).child("merged")),
        PrState::Draft => frag = frag.child(quiet("draft".into())),
        PrState::Open | PrState::Closed => {}
    }
    if m.state != PrState::Merged {
        frag = frag.children(checks_glyph(t, m.checks, ts)).children(review_glyph(t, m.review, ts));
    }
    if m.other > 0 {
        frag = frag.child(quiet(format!("+{}", m.other)));
    }
    let id = ("pr-badge", 0usize);
    let frag: AnyElement = match open {
        Some(open) => press::tip(
            press::pressable_link(id, frag, press::KeyRoute::Bind(&WINDOW_SHOW_PR), move |_, window, cx| {
                open(window, cx)
            }),
            m.tip(),
        )
        .into_any_element(),
        None => press::tip(frag.id(id), m.tip()).into_any_element(),
    };
    badge_row(t).child(frag).into_any_element()
}

/// The `·` that opens the badge, and the badge after it.
fn badge_row(t: &Theme) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(metrics::GRID))
        .child(div().flex_none().text_color(t.tertiary).child("·"))
}

pub(crate) mod pulls {
    use super::*;
    use crate::pane::Pane;
    use crate::pr_act;
    use crate::ux::{self, Note, copy, note_line};
    use crate::views::line::{Line, LineEvent};
    use crate::views::{button, card, meta, row, row_fg, small, ui};
    use gpui::{Context, Entity, EventEmitter, Render, ScrollHandle, StyleRefinement, Subscription, Task};
    use mu_front::github::{Availability, PrService};
    use mu_front::keymap;
    use mu_front::limits::PR_SEARCH_INTERVAL;
    use mu_github::PrSummary;
    use std::sync::Arc;
    use std::time::SystemTime;

    #[derive(Clone)]
    pub(crate) enum Event {
        Open(Box<PrSummary>),
        Files(Box<PrSummary>),
        Results,
    }

    impl EventEmitter<Event> for Pulls {}

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub(crate) struct Row {
        pub pr: PrSummary,
        pub owner: Option<String>,
    }

    pub(crate) struct Pulls {
        t: Theme,
        source: Option<(Arc<PrService>, Availability)>,
        visible: bool,
        rows: [Vec<Row>; 3],
        filter: usize,
        at: [usize; 3],
        query: String,
        query_input: Option<Entity<Line>>,
        _query_sub: Option<Subscription>,
        note: Option<Note>,
        loaded: bool,
        loading: bool,
        searching: bool,
        focused: bool,
        scroll: ScrollHandle,
        pane: Entity<Pane<Self>>,
        task: Option<Task<()>>,
        search_task: Option<Task<()>>,
    }

    impl Pulls {
        pub fn new(t: Theme, cx: &mut Context<Self>) -> Self {
            Self {
                t,
                source: None,
                visible: false,
                rows: Default::default(),
                filter: 0,
                at: [0; 3],
                query: String::new(),
                query_input: None,
                _query_sub: None,
                note: None,
                loaded: false,
                loading: false,
                searching: false,
                focused: false,
                scroll: ScrollHandle::new(),
                pane: Pane::new("pull-requests", &cx.entity(), Self::draw, cx),
                task: None,
                search_task: None,
            }
        }

        pub fn set_theme(&mut self, t: Theme, cx: &mut Context<Self>) {
            self.t = t.clone();
            if let Some(input) = &self.query_input {
                input.update(cx, |line, cx| line.set_theme(t, cx));
            }
            cx.notify();
        }

        pub fn query_focused(&self, window: &Window, cx: &App) -> bool {
            self.query_input.as_ref().is_some_and(|line| line.read(cx).focused(window, cx))
        }

        fn ensure_query_input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<Line> {
            if let Some(input) = &self.query_input {
                return input.clone();
            }
            let input = cx.new(|cx| {
                Line::new(
                    &self.t,
                    "Filter PRs or press 3 + Enter to search GitHub (e.g. repo:org/name)",
                    &self.query,
                    window,
                    cx,
                )
            });
            let sub = cx.subscribe_in(&input, window, |this, _, ev: &LineEvent, _, cx| match ev {
                LineEvent::Changed(text) => {
                    this.query = text.clone();
                    this.at[this.filter] = 0;
                    this.scroll.set_offset(gpui::Point::default());
                    cx.notify();
                }
                LineEvent::Enter => {
                    if this.filter != 2 && !this.query.trim().is_empty() {
                        this.filter = 2;
                    }
                    if this.filter == 2 {
                        this.run_search(cx);
                    }
                }
            });
            self.query_input = Some(input.clone());
            self._query_sub = Some(sub);
            input
        }

        fn run_search(&mut self, cx: &mut Context<Self>) {
            let Some((service, availability)) = &self.source else { return };
            if *availability == Availability::Disabled {
                self.note = Some(Note::info("GitHub integration is disabled for this profile"));
                cx.notify();
                return;
            }
            let query = self.query.trim().to_string();
            let Some(rx) = pr_act::search_prs(service, query, 30) else {
                self.note = Some(Note::info("Connect a GitHub token to search pull requests"));
                cx.notify();
                return;
            };
            self.searching = true;
            self.note = None;
            cx.notify();
            self.search_task = Some(cx.spawn(async move |this, cx| {
                let result = rx.await;
                ux::gone::update(&this, cx, move |this, cx| {
                    this.searching = false;
                    match result {
                        Ok(Ok(prs)) => {
                            this.replace_search(prs, cx);
                        }
                        Ok(Err(err)) => this.note = Some(Note::error(copy::sentence(&err.to_string()).into_owned())),
                        Err(err) => this.note = Some(Note::error(format!("GitHub search did not return: {err}"))),
                    }
                    cx.notify();
                });
            }));
        }

        fn replace_search(&mut self, prs: Vec<PrSummary>, cx: &mut Context<Self>) {
            let same = |a: &PrSummary, b: &PrSummary| a.number == b.number && a.repo.same_as(&b.repo);
            let old = &self.rows[2];
            self.rows[2] = prs
                .into_iter()
                .map(|pr| {
                    let owner = old.iter().find(|r| same(&pr, &r.pr)).and_then(|r| r.owner.clone());
                    Row { pr, owner }
                })
                .collect();
            self.at[2] = self.at[2].min(self.rows[2].len().saturating_sub(1));
            cx.emit(Event::Results);
            cx.notify();
        }

        pub fn set_note(&mut self, note: Note, cx: &mut Context<Self>) {
            self.note = Some(note);
            cx.notify();
        }

        pub fn focus(&mut self, focused: bool, cx: &mut Context<Self>) {
            if self.focused != focused {
                self.focused = focused;
                cx.notify();
            }
        }

        pub fn source(&mut self, service: Arc<PrService>, visible: bool, cx: &mut Context<Self>) {
            let available = service.available();
            let same = self.source.as_ref().is_some_and(|(a, _)| Arc::ptr_eq(a, &service));
            if same && self.visible == visible && self.source.as_ref().is_some_and(|(_, a)| *a == available) {
                return;
            }
            if !same {
                self.rows = Default::default();
                self.at = [0; 3];
                self.loaded = false;
                self.note = None;
            }
            self.source = Some((service, available));
            self.visible = visible;
            self.task = None;
            self.loading = false;
            if visible {
                self.refresh(cx);
            }
        }

        fn refresh(&mut self, cx: &mut Context<Self>) {
            let Some((service, availability)) = &self.source else { return };
            if !self.visible || self.loading {
                return;
            }
            self.task = None;
            if *availability == Availability::Disabled {
                self.note = Some(Note::info("GitHub integration is disabled for this profile"));
                cx.notify();
                return;
            }
            let Some(rx) = service.search_open_prs() else {
                let note = Note::info("Connect a GitHub token to see pull requests");
                if self.note.as_ref() != Some(&note) {
                    self.note = Some(note);
                    cx.notify();
                }
                self.schedule(cx);
                return;
            };
            self.loading = true;
            if !self.loaded {
                cx.notify();
            }
            self.task = Some(cx.spawn(async move |this, cx| {
                let result = rx.await;
                ux::gone::update(&this, cx, move |this, cx| {
                    this.loading = false;
                    let old_note = this.note.take();
                    let first_load = !this.loaded;
                    match result {
                        Ok(Ok(prs)) => {
                            this.loaded = true;
                            this.replace(prs, cx);
                        }
                        Ok(Err(err)) => this.note = Some(Note::error(copy::sentence(&err.to_string()).into_owned())),
                        Err(err) => this.note = Some(ux::Note::error(format!("GitHub search did not return: {err}"))),
                    }
                    if first_load || this.note != old_note {
                        cx.notify();
                    }
                    this.schedule(cx);
                });
            }));
        }

        fn schedule(&mut self, cx: &mut Context<Self>) {
            let timer = cx.background_executor().timer(PR_SEARCH_INTERVAL);
            self.task = Some(cx.spawn(async move |this, cx| {
                timer.await;
                ux::gone::update(&this, cx, |this, cx| this.refresh(cx));
            }));
        }

        pub(crate) fn replace(&mut self, prs: [Vec<PrSummary>; 2], cx: &mut Context<Self>) {
            let mut changed = false;
            for (i, prs) in prs.into_iter().enumerate() {
                let old = &self.rows[i];
                if old.iter().map(|r| &r.pr).eq(prs.iter()) {
                    continue;
                }
                let same = |a: &PrSummary, b: &PrSummary| a.number == b.number && a.repo.same_as(&b.repo);
                let previous = old.get(self.at[i]);
                self.at[i] = previous
                    .and_then(|r| prs.iter().position(|p| same(p, &r.pr)))
                    .unwrap_or(self.at[i].min(prs.len().saturating_sub(1)));
                self.rows[i] = prs
                    .into_iter()
                    .map(|pr| {
                        let owner = old.iter().find(|r| same(&pr, &r.pr)).and_then(|r| r.owner.clone());
                        Row { pr, owner }
                    })
                    .collect();
                changed = true;
            }
            if changed {
                cx.emit(Event::Results);
                cx.notify();
            }
        }

        pub fn rows(&self) -> &[Vec<Row>; 3] {
            &self.rows
        }

        pub fn owners(&mut self, owners: [Vec<Option<String>>; 3], cx: &mut Context<Self>) {
            let mut changed = false;
            for (rows, names) in self.rows.iter_mut().zip(owners) {
                for (row, name) in rows.iter_mut().zip(names) {
                    if row.owner != name {
                        row.owner = name;
                        changed = true;
                    }
                }
            }
            if changed {
                cx.notify();
            }
        }

        fn visible_rows(&self) -> Vec<&Row> {
            let rows = &self.rows[self.filter];
            if self.filter == 2 || self.query.trim().is_empty() {
                return rows.iter().collect();
            }
            let needle = self.query.trim().to_ascii_lowercase();
            rows.iter()
                .filter(|r| {
                    let p = &r.pr;
                    p.title.to_ascii_lowercase().contains(&needle)
                        || p.repo.slug().to_ascii_lowercase().contains(&needle)
                        || p.number.to_string().contains(&needle)
                        || p.head_ref.to_ascii_lowercase().contains(&needle)
                        || r.owner.as_deref().is_some_and(|o| o.to_ascii_lowercase().contains(&needle))
                })
                .collect()
        }

        pub(crate) fn selected(&self) -> Option<&PrSummary> {
            let visible = self.visible_rows();
            visible.get(self.at[self.filter]).map(|r| &r.pr)
        }

        fn filter(&mut self, filter: usize, cx: &mut Context<Self>) {
            if filter != self.filter {
                self.filter = filter;
                self.scroll.set_offset(gpui::Point::default());
                self.scroll.scroll_to_item(self.at[filter]);
                cx.notify();
            }
        }

        pub fn key(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
            let i = self.filter;
            match name {
                "review_requested" => self.filter(0, cx),
                "my_prs" => self.filter(1, cx),
                "search" => {
                    self.filter(2, cx);
                    let input = self.ensure_query_input(window, cx);
                    let handle = input.read(cx).focus_handle(cx);
                    handle.focus(window, cx);
                }
                "filter" => {
                    let input = self.ensure_query_input(window, cx);
                    let handle = input.read(cx).focus_handle(cx);
                    handle.focus(window, cx);
                }
                "next" => self.filter((i + 1) % 3, cx),
                "up" | "down" => {
                    let len = self.visible_rows().len();
                    let at = &mut self.at[i];
                    let next = if name == "up" { at.saturating_sub(1) } else { (*at + 1).min(len.saturating_sub(1)) };
                    if next != *at {
                        *at = next;
                        self.scroll.scroll_to_item(next);
                        cx.notify();
                    }
                }
                "refresh" => {
                    if self.filter == 2 {
                        self.run_search(cx);
                    } else {
                        self.refresh(cx);
                    }
                }
                "open" => {
                    if let Some(pr) = self.selected() {
                        cx.emit(Event::Open(Box::new(pr.clone())));
                    }
                }
                "files" => {
                    if let Some(pr) = self.selected() {
                        cx.emit(Event::Files(Box::new(pr.clone())));
                    }
                }
                "browser" => {
                    if let Some(p) = self.selected()
                        && p.url.starts_with("https://")
                    {
                        cx.open_url(&p.url);
                    }
                }
                _ => {}
            }
        }

        fn draw(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
            let query_input = self.ensure_query_input(window, cx);
            let weak = cx.weak_entity();
            let press: Press = Rc::new(move |action, window, cx| {
                ux::gone::update(&weak, cx, |this, cx| match action {
                    Pick::Filter(filter) => {
                        this.filter(filter, cx);
                        if filter == 2 && this.rows[2].is_empty() && !this.query.trim().is_empty() {
                            this.run_search(cx);
                        }
                    }
                    Pick::Open(at) => {
                        this.at[this.filter] = at;
                        this.key("open", window, cx);
                        cx.notify();
                    }
                    Pick::Files(at) => {
                        this.at[this.filter] = at;
                        this.key("files", window, cx);
                        cx.notify();
                    }
                });
            });
            let visible: Vec<Row> = self.visible_rows().into_iter().cloned().collect();
            let counts = [self.rows[0].len(), self.rows[1].len(), self.rows[2].len()];
            let note = self
                .note
                .clone()
                .or_else(|| self.searching.then(|| Note::info("Searching pull requests on GitHub")))
                .or_else(|| (!self.loaded && self.loading).then(|| Note::info("Reading pull requests from GitHub")));
            list(
                &self.t,
                &visible,
                counts,
                (self.filter, self.at[self.filter].min(visible.len().saturating_sub(1))),
                self.focused,
                note.as_ref(),
                Some(query_input),
                Some((&self.scroll, &press)),
                SystemTime::now(),
            )
        }
    }

    impl Render for Pulls {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            Pane::element(&self.pane, StyleRefinement::default().size_full()).into_any_element()
        }
    }

    #[derive(Clone, Copy)]
    enum Pick {
        Filter(usize),
        Open(usize),
        Files(usize),
    }
    type Press = Rc<dyn Fn(Pick, &mut Window, &mut App)>;

    #[allow(clippy::too_many_arguments)]
    fn list(
        t: &Theme,
        visible: &[Row],
        counts: [usize; 3],
        (filter, at): (usize, usize),
        focused: bool,
        note: Option<&Note>,
        query_input: Option<Entity<Line>>,
        controls: Option<(&ScrollHandle, &Press)>,
        now: SystemTime,
    ) -> AnyElement {
        let (scroll, press) = controls.unzip();
        let filters = ["Review requested", "My open PRs", "Search"].into_iter().enumerate().map(|(i, label)| {
            // gate: allow(raw-button) filter tabs use the list's Tab and number keys
            let control = button(t, format!("{label} · {}", counts[i]), i == filter);
            let Some(run) = press.cloned() else { return control.into_any_element() };
            let bind = match i {
                0 => &keymap::PR_LIST_REVIEW,
                1 => &keymap::PR_LIST_MINE,
                _ => &keymap::PR_LIST_SEARCH,
            };
            press::pressable_fill(
                press::item_id("pull-filter", i),
                control,
                None,
                press::KeyRoute::Bind(bind),
                move |_, window, cx| run(Pick::Filter(i), window, cx),
            )
            .into_any_element()
        });
        let rows = visible.iter().enumerate().map(|(i, r)| {
            let p = &r.pr;
            let selected = i == at;
            let fg = |ink| row_fg(t, selected, focused, ink);
            let mut detail = format!("{}/{} #{} · {}", p.repo.owner, p.repo.name, p.number, pr_word(p.state));
            match copy::relative_age(&p.updated_at, now) {
                Ok(age) => detail += &format!(" · {age}"),
                Err(_invalid_timestamp) => detail += " · Update time unavailable",
            }
            if let Some(owner) = &r.owner {
                detail += &format!(" · Session: {owner}");
            }
            let (check_icon, checks) = match p.checks {
                ChecksRollup::Passing => (Icon::CircleCheck, "Passed"),
                ChecksRollup::Failing => (Icon::CircleX, "Failed"),
                ChecksRollup::Pending => (Icon::Clock, "Running"),
                ChecksRollup::None => (Icon::CircleDashed, "No checks"),
            };
            let (review_icon, review) = match p.review {
                ReviewDecision::Approved => (Icon::Check, "Approved"),
                ReviewDecision::ChangesRequested => (Icon::CircleAlert, "Changes requested"),
                _ if filter == 0 => (Icon::UserRound, "Review requested"),
                ReviewDecision::ReviewRequired => (Icon::CircleDashed, "Review required"),
                ReviewDecision::None => (Icon::CircleDashed, "No review yet"),
            };
            let status = |glyph, label, colour| {
                div()
                    .flex()
                    .items_center()
                    .gap(pt(metrics::GRID))
                    .child(icon(glyph, ty::SUBHEADLINE, fg(colour)))
                    .child(small(t).text_color(fg(t.secondary)).child(label))
            };
            let el = row(t, selected, focused)
                .py(pt(metrics::STACK))
                .child(icon(pr_icon(p.state), ty::BODY, fg(pr_colour(t, p.state))))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(press::truncated(
                            press::item_id("pull-title", i),
                            ui(t).text_color(fg(t.label)).child(p.title.clone()),
                            p.title.clone(),
                        ))
                        .child(press::truncated(
                            press::item_id("pull-detail", i),
                            small(t).text_color(fg(t.secondary)).child(detail.clone()),
                            detail,
                        )),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_end()
                        .child(status(check_icon, checks, checks_colour(t, p.checks)))
                        .child(status(review_icon, review, review_colour(t, p.review))),
                )
                .children(press.cloned().map(|run| {
                    press::pressable_fill(
                        press::item_id("pull-files", i),
                        div()
                            .px(pt(metrics::STACK))
                            .py(pt(metrics::GRID / 2.))
                            .rounded(pt(metrics::RADIUS))
                            .bg(t.fill)
                            .child(small(t).text_color(fg(t.label)).child("Files")),
                        Some(t.fill_faint),
                        press::KeyRoute::Bind(&keymap::PR_LIST_FILES),
                        move |_, window, cx| run(Pick::Files(i), window, cx),
                    )
                }));
            let Some(run) = press.cloned() else { return el.into_any_element() };
            press::pressable_fill(
                press::item_id("pull-row", i),
                el,
                Some(t.fill_faint),
                press::KeyRoute::Bind(&keymap::PR_LIST_OPEN),
                move |_, window, cx| run(Pick::Open(i), window, cx),
            )
            .into_any_element()
        });
        let body = card(t).flex().flex_col().min_h_0().p(pt(metrics::GRID)).children(rows);
        let body = if let Some(scroll) = scroll {
            body.id("pull-requests-rows").overflow_y_scroll().track_scroll(scroll).into_any_element()
        } else {
            body.into_any_element()
        };
        let title = crate::views::text(t, ty::TITLE3).child("Pull requests");
        div()
            .flex()
            .flex_col()
            .size_full()
            .gap(pt(metrics::PAD))
            .p(pt(metrics::PAD))
            .child(title)
            .child(meta(t).child("Across all sessions and repositories"))
            .child(div().flex().flex_wrap().gap(pt(metrics::STACK)).children(filters))
            .children(query_input)
            .children(note.map(|n| note_line(t, n)))
            .when(!visible.is_empty(), |d| d.child(body))
            .child(
                meta(t).child(
                    "↑ ↓ Move   ·   Enter Open PR   ·   F Files   ·   / Filter   ·   O GitHub   ·   Tab Change tab",
                ),
            )
            .into_any_element()
    }

    #[cfg(feature = "shots")]
    pub(crate) fn scene(t: &Theme, groups: &[Vec<Row>; 2], now: SystemTime) -> AnyElement {
        list(t, &groups[0], [groups[0].len(), groups[1].len(), 0], (0, 0), true, None, None, None, now)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use mu_front::github::{Mergeable, PrSummary, Repo};

    pub fn summary(n: u64, head: &str, base: &str, state: PrState) -> PrSummary {
        PrSummary {
            repo: Repo::github("acme", "mu"),
            number: n,
            title: format!("pr {n}"),
            url: format!("https://github.com/acme/mu/pull/{n}"),
            state,
            head_ref: head.into(),
            base_ref: base.into(),
            head_sha: String::new(),
            checks: ChecksRollup::Failing,
            review: ReviewDecision::ChangesRequested,
            mergeable: Mergeable::Clean,
            updated_at: format!("2026-01-{n:02}T00:00:00Z"),
        }
    }

    #[test]
    fn the_mark_names_the_featured_pr_and_its_stack() {
        let prs = SessionPrs::new(vec![
            summary(212, "a", "main", PrState::Open),
            summary(214, "b", "a", PrState::Open),
            summary(215, "c", "b", PrState::Draft),
        ]);
        let m = PrMark::of(&prs).expect("a mark");
        assert_eq!(m.stack, [212, 214, 215]);
        assert_eq!((m.number, m.extra()), (m.stack[m.at], 2));
        let tip = m.tip();
        assert!(tip.contains("Stack of 3: #212, #214, #215"), "{tip}");
        assert!(tip.contains("checks failing · changes requested"), "{tip}");
    }

    #[test]
    fn a_stack_collapses_on_overflow_and_expands_only_when_the_whole_chain_fits() {
        let m = PrMark {
            number: 214,
            state: PrState::Open,
            badge: PrState::Open,
            checks: ChecksRollup::None,
            review: ReviewDecision::None,
            title: String::new(),
            url: String::new(),
            stack: vec![212, 214, 215],
            at: 1,
            other: 0,
            other_prs: Vec::new(),
        };
        let seven_a_char = |s: &str| s.chars().count() as f32 * 7.0;
        // `#212` and `#215` give way to `#…` and `…`: 8 characters for 3.
        let saves = collapse_saves(&m, seven_a_char);
        assert_eq!(saves, 35.0);
        let lone = PrMark::of(&SessionPrs::new(vec![summary(7, "x", "main", PrState::Open)])).expect("a mark");
        assert_eq!(collapse_saves(&lone, seven_a_char), 0.0, "a lone PR has nothing to collapse");
        assert!(!compact_next(false, 10.0, saves), "room to spare: the whole chain");
        assert!(compact_next(false, -1.0, saves), "the bar overflows: collapsed");
        assert!(compact_next(true, 10.0, saves), "collapsed, and the whole chain would not fit yet");
        assert!(!compact_next(true, 35.0, saves), "the whole chain fits again");
        // Expanding uses up the room that made it fit, so the answer does not flip at the same width.
        assert!(!compact_next(false, 40.0 - saves, saves));
    }

    #[test]
    fn the_badge_carries_the_prs_tooltip() {
        let prs = SessionPrs::new(vec![summary(214, "b", "main", PrState::Draft)]);
        let m = PrMark::of(&prs).expect("a mark");
        let t = Theme::build(0);
        let tips = press::tests::tips_of(|| drop(bar_badge(&t, &m, false, None)));
        assert_eq!(tips, [m.tip()]);
    }

    #[test]
    fn unstacked_prs_set_other_count_and_tooltip() {
        let mut cross = summary(5, "fix", "main", PrState::Open);
        cross.repo = Repo::github("acme", "widget");
        let prs = SessionPrs::new(vec![
            summary(214, "b", "main", PrState::Open),
            cross,
            summary(210, "old", "main", PrState::Merged),
        ]);
        let m = PrMark::of(&prs).expect("a mark");
        assert_eq!((m.number, m.other, m.extra()), (214, 1, 1));
        let tip = m.tip();
        assert!(tip.contains("Other PRs: widget#5 (Open), #210 (Merged)"), "{tip}");
    }
    #[test]
    fn a_lone_pr_has_no_stack_line_and_a_merged_one_no_checks_line() {
        let m = PrMark::of(&SessionPrs::new(vec![summary(7, "x", "main", PrState::Merged)])).expect("a mark");
        assert_eq!((m.extra(), m.stack.clone()), (0, vec![7]));
        assert_eq!(m.tip(), "#7 · Merged");
        assert!(PrMark::of(&SessionPrs::new(Vec::new())).is_none());
    }
}
