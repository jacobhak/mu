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
}

impl PrMark {
    /// The featured PR of a session's set; `None` when it has none.
    pub fn of(p: &SessionPrs) -> Option<PrMark> {
        let cur = p.current()?;
        let mut stack: Vec<u64> = match p.current_stack() {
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
        })
    }

    /// How many other PRs the featured one is stacked with: the card's `+N`.
    pub fn extra(&self) -> usize {
        self.stack.len().saturating_sub(1)
    }

    /// The card's and the bar's tooltip: `#214 · Open`, the checks and the review, the stack.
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
    let id = ("pr-badge", 0usize);
    let frag: AnyElement = match open {
        Some(open) => press::tip(
            press::pressable_link(
                id,
                frag,
                press::KeyRoute::Nav("the palette's Pull request view opens the same panel"),
                move |_, window, cx| open(window, cx),
            ),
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
    fn a_lone_pr_has_no_stack_line_and_a_merged_one_no_checks_line() {
        let m = PrMark::of(&SessionPrs::new(vec![summary(7, "x", "main", PrState::Merged)])).expect("a mark");
        assert_eq!((m.extra(), m.stack.clone()), (0, vec![7]));
        assert_eq!(m.tip(), "#7 · Merged");
        assert!(PrMark::of(&SessionPrs::new(Vec::new())).is_none());
    }
}
