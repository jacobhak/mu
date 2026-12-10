//! The PR detail panel's column: the PR's header and actions, its checks, reviews, comments, commits and, when it is in
//! a stack, the stack. A pure view of a `Model`; `pr_panel.rs` owns the state, the loads and the actions.
use super::markdown::{self, Style};
use super::pr::{checks_glyph, pr_colour, pr_glyph, pr_word, review_colour, review_glyph};
use super::{Icon, button, card, icon, meta, mono, row as list_row, separator, small, text, ui};
use crate::theme::{Theme, metrics, ty};
use crate::ux::{copy, press};
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, App, Div, ElementId, Window, div};
use mu_front::text::markdown::Markdown;
use mu_github::{
    CheckConclusion, CheckItem, ChecksRollup, Comment, Mergeable, PrDetail, PrState, ReviewDecision, ReviewVerdict,
};
use std::rc::Rc;

/// What a press in the panel asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    Merge,
    Close,
    Ready,
    Rerun,
    /// A page of GitHub: the PR, or a check's log.
    Open(String),
    SendCheck(usize),
    SendComment(usize),
    MergeStack,
    RebaseStack,
    TogglePassing,
}

pub type Press = Rc<dyn Fn(Act, &mut Window, &mut App)>;

/// A PR of the stack the panel's PR is in, as its row draws it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StackRow {
    pub number: u64,
    pub title: String,
    pub state: PrState,
    pub mergeable: Mergeable,
    pub checks: ChecksRollup,
    pub review: ReviewDecision,
    pub head: String,
    pub base: String,
    pub depth: usize,
    pub current: bool,
}

/// What the panel has of its PR.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status<'a> {
    /// The session has no PR.
    NoPr,
    Loading,
    Failed(&'a str),
    Ready,
}

pub struct Model<'a> {
    pub status: Status<'a>,
    /// The PR as last read; kept on screen while it is read again.
    pub detail: Option<&'a PrDetail>,
    pub stack: &'a [StackRow],
    pub passing_open: bool,
    /// What is in flight (`Merging…`): the buttons wait for it.
    pub busy: Option<&'a str>,
}

fn dot() -> Div {
    div().flex_none().child("·")
}

const KEYS: press::KeyRoute = press::KeyRoute::Nav("pointer only: the agent takes the same asks as a message");

/// The panel's top line: its name and who it follows.
pub fn head(t: &Theme) -> Div {
    let heading = super::plan::heading(t, "Pull request", &super::plan::Scope::Following);
    div().flex().flex_none().items_center().p(pt(metrics::PAD)).child(heading)
}

fn pill(t: &Theme, label: &'static str, ink: gpui::Hsla, fill: gpui::Hsla) -> Div {
    small(t).px(pt(metrics::GRID)).rounded(pt(metrics::RADIUS)).bg(fill).text_color(ink).child(label)
}

/// A small push button: the small control height, `fill`, with an optional leading icon.
fn small_button(t: &Theme, label: &'static str, lead: Option<Icon>) -> Div {
    small(t)
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(metrics::GRID))
        .h(pt(metrics::CONTROL_H_SM))
        .px(pt(metrics::STACK))
        .rounded(pt(metrics::RADIUS))
        .bg(t.fill)
        .text_color(t.label)
        .whitespace_nowrap()
        .children(lead.map(|i| icon(i, ty::SUBHEADLINE, t.secondary)))
        .child(label)
}

/// One of the panel's action buttons.
fn action(t: &Theme, label: &'static str, primary: bool) -> Div {
    // gate: allow(raw-button) the panel takes no keys (pointer only) and its actions are not a choice
    button(t, label, primary)
}

/// `el` as a control that asks `act`; with no `press` it is only drawn, and while something is `busy` it waits.
/// `hover` is the fill under the pointer: `None` for the primary button, whose accent fill a faint one would replace.
fn control(
    t: &Theme,
    id: impl Into<ElementId>,
    el: Div,
    hover: Option<gpui::Hsla>,
    act: Act,
    press: Option<&Press>,
    busy: Option<&str>,
) -> AnyElement {
    let id: ElementId = id.into();
    let selector = id.to_string();
    let el = el.debug_selector(move || selector.clone());
    match (press, busy) {
        (None, _) => el.into_any_element(),
        (Some(_), Some(what)) => press::tip(press::disabled(t, id, el), format!("Wait: {what}")).into_any_element(),
        (Some(p), None) => {
            let p = p.clone();
            press::pressable_fill(id, el, hover, KEYS, move |_, window, cx| p(act.clone(), window, cx))
                .into_any_element()
        }
    }
}

fn section(t: &Theme, title: &'static str, trailing: Option<String>, rows: Vec<AnyElement>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(pt(metrics::GRID))
        .p(pt(metrics::PAD))
        .child(
            div()
                .flex()
                .items_center()
                .gap(pt(metrics::GRID))
                .child(small(t).font_weight(ty::SUBHEADLINE.emphasized).child(title))
                .child(div().flex_1())
                .children(trailing.map(|s| small(t).child(s))),
        )
        .children(rows)
}

fn plain_row(t: &Theme) -> Div {
    list_row(t, false, false).px(pt(0.))
}

/// The date of an ISO-8601 timestamp.
fn day(iso: &str) -> &str {
    iso.get(..10).unwrap_or(iso)
}

/// The whole column below the heading, as one element.
pub fn body(t: &Theme, m: &Model, press: Option<&Press>) -> AnyElement {
    let mut parts: Vec<Div> = Vec::new();
    match (m.detail, m.status) {
        (Some(d), _) => {
            parts.push(header(t, d, m, press));
            if !d.checks.is_empty() {
                parts.push(checks(t, d, m, press));
            }
            parts.push(reviews(t, d));
            if !d.comments.is_empty() {
                parts.push(comments(t, d, m.busy, press));
            }
            if !d.commits.is_empty() {
                parts.push(commits(t, d));
            }
            if m.stack.len() > 1 {
                parts.push(stack(t, m, press));
            }
        }
        (None, Status::Failed(why)) => parts.push(message(t, why, true)),
        (None, Status::Loading) => parts.push(message(t, "Reading the pull request from GitHub", false)),
        (None, _) => parts.push(message(t, "This session has no pull request", false)),
    }
    let n = parts.len();
    let mut out = Vec::new();
    for (i, p) in parts.into_iter().enumerate() {
        out.push(p.into_any_element());
        if i + 1 < n {
            out.push(separator(t).into_any_element());
        }
    }
    div().flex().flex_col().children(out).into_any_element()
}

fn message(t: &Theme, text: &str, error: bool) -> Div {
    let line = meta(t).child(text.to_string());
    div().p(pt(metrics::PAD)).child(if error { line.text_color(t.err) } else { line })
}

fn header(t: &Theme, d: &PrDetail, m: &Model, press: Option<&Press>) -> Div {
    let s = &d.summary;
    let (ink, fill) = match s.state {
        PrState::Open => (t.ok, t.ok_soft),
        other => (pr_colour(t, other), t.fill),
    };
    let merge = match s.mergeable {
        _ if !s.state.is_live() => None,
        Mergeable::Conflicts => Some((Icon::TriangleAlert, t.err, format!("Conflicts with {}", s.base_ref))),
        Mergeable::Behind => Some((Icon::TriangleAlert, t.warn, format!("Behind {}", s.base_ref))),
        Mergeable::Clean => Some((Icon::Check, t.ok, format!("No conflicts with {}", s.base_ref))),
        Mergeable::Unknown => None,
    };
    let failed = d.checks.iter().any(|c| c.conclusion.is_failure());
    let mut actions: Vec<AnyElement> = Vec::new();
    if s.state.is_live() {
        actions.push(control(t, "pr-merge", action(t, "Merge", true), None, Act::Merge, press, m.busy));
        actions.push(control(t, "pr-close", action(t, "Close", false), Some(t.fill_faint), Act::Close, press, m.busy));
        if s.state == PrState::Draft {
            actions.push(control(
                t,
                "pr-ready",
                action(t, "Ready for review", false),
                Some(t.fill_faint),
                Act::Ready,
                press,
                m.busy,
            ));
        }
        if failed {
            actions.push(control(
                t,
                "pr-rerun",
                action(t, "Re-run failed checks", false),
                Some(t.fill_faint),
                Act::Rerun,
                press,
                m.busy,
            ));
        }
    }
    // Not held back while an action runs: it changes nothing.
    actions.push(control(
        t,
        "pr-open",
        action(t, "Open on GitHub", false),
        Some(t.fill_faint),
        Act::Open(s.url.clone()),
        press,
        None,
    ));
    div()
        .flex()
        .flex_col()
        .gap(pt(metrics::STACK))
        .p(pt(metrics::PAD))
        .child(
            div()
                .flex()
                .items_start()
                .gap(pt(metrics::GRID))
                .child(pr_glyph(t, s.state, ty::HEADLINE))
                .child(text(t, ty::HEADLINE).flex_1().min_w_0().child(s.title.clone())),
        )
        .child(
            meta(t)
                .flex()
                .flex_wrap()
                .items_center()
                .gap(pt(metrics::GRID))
                .child(format!("#{}", s.number))
                .child(pill(t, pr_word(s.state), ink, fill))
                .child(dot())
                .child(mono(t).text_color(t.secondary).child(format!("{} → {}", s.head_ref, s.base_ref))),
        )
        .children(merge.map(|(i, hue, line)| {
            meta(t).flex().items_center().gap(pt(metrics::GRID)).child(icon(i, ty::CALLOUT, hue)).child(line)
        }))
        .child(div().flex().flex_wrap().gap(pt(metrics::STACK)).children(actions))
}

/// A glyph that opens `url`, with `tip` saying where.
fn link(t: &Theme, id: ElementId, glyph: Div, url: &str, press: Option<&Press>, tip: &'static str) -> AnyElement {
    let selector = id.to_string();
    let glyph = glyph.debug_selector(move || selector.clone());
    let Some(p) = press else { return glyph.into_any_element() };
    let (p, act) = (p.clone(), Act::Open(url.to_string()));
    let hit =
        press::pressable_fill(id, glyph, Some(t.fill_faint), KEYS, move |_, window, cx| p(act.clone(), window, cx));
    press::tip(hit, tip).into_any_element()
}

fn is_passing(c: CheckConclusion) -> bool {
    matches!(c, CheckConclusion::Success | CheckConclusion::Neutral | CheckConclusion::Skipped)
}

fn check_name(c: &CheckItem) -> String {
    match &c.workflow {
        Some(w) => format!("{w} / {}", c.name),
        None => c.name.clone(),
    }
}

fn checks(t: &Theme, d: &PrDetail, m: &Model, press: Option<&Press>) -> Div {
    let failing = d.checks.iter().filter(|c| c.conclusion.is_failure()).count();
    let running = d.checks.iter().filter(|c| c.conclusion == CheckConclusion::Pending).count();
    let passing = d.checks.iter().filter(|c| is_passing(c.conclusion)).count();
    let mut facts = Vec::new();
    if failing > 0 {
        facts.push(format!("{failing} failing"));
    }
    if running > 0 {
        facts.push(format!("{running} running"));
    }
    if passing > 0 {
        facts.push(format!("{passing} passing"));
    }
    let mut rows: Vec<AnyElement> = Vec::new();
    for (i, c) in d.checks.iter().enumerate().filter(|(_, c)| !is_passing(c.conclusion)) {
        let (rollup, word) = if c.conclusion.is_failure() {
            (ChecksRollup::Failing, None)
        } else {
            (ChecksRollup::Pending, Some("running"))
        };
        let name = check_name(c);
        let mut line = plain_row(t)
            .children(checks_glyph(t, rollup, ty::BODY))
            .child(press::truncated(press::item_id("pr-check", i), ui(t).flex_1(), name.clone()).child(name))
            .children(word.map(|w| small(t).child(w)));
        if let Some(url) = &c.url {
            let glyph = div().flex_none().child(icon(Icon::ExternalLink, ty::BODY, t.tertiary));
            line = line.child(link(t, press::item_id("pr-log", i), glyph, url, press, "Open the log on GitHub"));
        }
        if c.conclusion.is_failure() {
            line = line.child(control(
                t,
                press::item_id("pr-send-check", i),
                small_button(t, "Send to agent", Some(Icon::Bot)),
                Some(t.fill_faint),
                Act::SendCheck(i),
                press,
                m.busy,
            ));
        }
        let mut col = div().flex().flex_col().child(line);
        if c.conclusion.is_failure() && !c.summary.is_empty() {
            col = col.child(
                press::truncated(
                    press::item_id("pr-check-why", i),
                    small(t).pl(pt(ty::BODY.line + metrics::GRID)),
                    c.summary.clone(),
                )
                .child(c.summary.clone()),
            );
        }
        rows.push(col.into_any_element());
    }
    if passing > 0 {
        let chevron = if m.passing_open { Icon::ChevronDown } else { Icon::ChevronRight };
        let head = plain_row(t)
            .child(icon(chevron, ty::BODY, t.tertiary))
            .children(checks_glyph(t, ChecksRollup::Passing, ty::BODY))
            .child(ui(t).child(format!("{passing} passing")));
        rows.push(control(t, "pr-passing", head, Some(t.fill_faint), Act::TogglePassing, press, None));
        if m.passing_open {
            for (i, c) in d.checks.iter().enumerate().filter(|(_, c)| is_passing(c.conclusion)) {
                let name = check_name(c);
                rows.push(
                    plain_row(t)
                        .pl(pt(ty::BODY.line + metrics::STACK))
                        .child(small(t).flex_1().min_w_0().child(name))
                        .children(c.url.as_ref().map(|u| {
                            let glyph = div().flex_none().child(icon(Icon::ExternalLink, ty::SUBHEADLINE, t.tertiary));
                            link(t, press::item_id("pr-log", i), glyph, u, press, "Open the log on GitHub")
                        }))
                        .into_any_element(),
                );
            }
        }
    }
    section(t, "Checks", Some(facts.join(" · ")).filter(|s| !s.is_empty()), rows)
}

/// A reviewer's glyph, the colour of their verdict and its word.
fn verdict(t: &Theme, v: ReviewVerdict) -> (AnyElement, gpui::Hsla, &'static str) {
    let (i, hue, word) = match v {
        ReviewVerdict::Approved => (Icon::Check, review_colour(t, ReviewDecision::Approved), "approved"),
        ReviewVerdict::ChangesRequested => {
            (Icon::CircleAlert, review_colour(t, ReviewDecision::ChangesRequested), "changes requested")
        }
        ReviewVerdict::Commented => (Icon::Info, t.secondary, "commented"),
        ReviewVerdict::Dismissed => (Icon::CircleSlash, t.tertiary, "dismissed"),
    };
    (icon(i, ty::BODY, hue).into_any_element(), hue, word)
}

fn reviews(t: &Theme, d: &PrDetail) -> Div {
    let mut rows: Vec<AnyElement> = d
        .reviews
        .iter()
        .map(|r| {
            let (glyph, hue, word) = verdict(t, r.verdict);
            plain_row(t)
                .child(glyph)
                .child(ui(t).child(r.author.clone()))
                .child(small(t).text_color(hue).child(word))
                .child(div().flex_1())
                .child(small(t).child(day(&r.submitted_at).to_string()))
                .into_any_element()
        })
        .collect();
    rows.extend(d.requested_reviewers.iter().map(|who| {
        plain_row(t)
            .child(icon(Icon::Clock, ty::BODY, t.tertiary))
            .child(ui(t).child(who.clone()))
            .child(small(t).child("review requested"))
            .into_any_element()
    }));
    if rows.is_empty() {
        rows.push(small(t).child("No reviews yet").into_any_element());
    }
    section(t, "Reviews", None, rows)
}

fn comment(t: &Theme, i: usize, c: &Comment, busy: Option<&str>, press: Option<&Press>) -> AnyElement {
    let at = match (&c.path, c.line) {
        (Some(p), Some(l)) => format!("on {p}:{l}"),
        (Some(p), None) => format!("on {p}"),
        _ => String::new(),
    };
    card(t)
        .gap(pt(metrics::GRID))
        .p(pt(metrics::STACK))
        .child(
            small(t)
                .flex()
                .items_center()
                .gap(pt(metrics::GRID))
                .child(
                    div()
                        .flex_none()
                        .font_weight(ty::SUBHEADLINE.emphasized)
                        .text_color(t.label)
                        .child(c.author.clone()),
                )
                .child(div().flex_none().child(day(&c.created_at).to_string()))
                .child(press::truncated(press::item_id("pr-at", i), div().flex_1(), at.clone()).child(at)),
        )
        .child(markdown::view(t, &Markdown::new(c.body.clone()), Style { linked: true, muted: false, refs: None }))
        .child(div().flex().child(control(
            t,
            press::item_id("pr-send-comment", i),
            small_button(t, "Send to agent", Some(Icon::Bot)),
            Some(t.fill_faint),
            Act::SendComment(i),
            press,
            busy,
        )))
        .into_any_element()
}

fn comments(t: &Theme, d: &PrDetail, busy: Option<&str>, press: Option<&Press>) -> Div {
    let rows = d.comments.iter().enumerate().map(|(i, c)| comment(t, i, c, busy, press)).collect();
    section(t, "Comments", Some(d.comments.len().to_string()), rows)
}

fn commits(t: &Theme, d: &PrDetail) -> Div {
    let rows = d
        .commits
        .iter()
        .map(|c| {
            plain_row(t)
                .child(icon(Icon::Commit, ty::BODY, t.secondary))
                .child(mono(t).flex_none().text_color(t.secondary).child(c.sha.chars().take(7).collect::<String>()))
                .child(
                    press::truncated(press::child_id("pr-commit", c.sha.clone()), ui(t).flex_1(), c.headline.clone())
                        .child(c.headline.clone()),
                )
                .into_any_element()
        })
        .collect();
    section(t, "Commits", Some(d.commits.len().to_string()), rows)
}

fn merge_word(t: &Theme, r: &StackRow) -> (&'static str, gpui::Hsla) {
    match (r.state, r.mergeable) {
        (PrState::Merged, _) => ("merged", t.merged),
        (PrState::Closed, _) => ("closed", t.err),
        (_, Mergeable::Clean) => ("clean", t.ok),
        (_, Mergeable::Behind) => ("behind base", t.warn),
        (_, Mergeable::Conflicts) => ("conflicts", t.err),
        (_, Mergeable::Unknown) => ("checking", t.tertiary),
    }
}

fn stack(t: &Theme, m: &Model, press: Option<&Press>) -> Div {
    let rows: Vec<AnyElement> = m
        .stack
        .iter()
        .map(|r| {
            let (word, hue) = merge_word(t, r);
            plain_row(t)
                .when(r.current, |d| d.bg(t.fill_faint))
                .items_start()
                .px(pt(metrics::GRID))
                .pl(pt(metrics::GRID + r.depth as f32 * metrics::INDENT))
                .py(pt(metrics::GRID))
                .child(pr_glyph(t, r.state, ty::BODY))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .gap(pt(metrics::GRID))
                                .child(div().flex_none().text_color(t.secondary).child(format!("#{}", r.number)))
                                .child(
                                    press::truncated(
                                        press::item_id("pr-stack-title", r.number as usize),
                                        div().min_w_0(),
                                        r.title.clone(),
                                    )
                                    .child(r.title.clone()),
                                ),
                        )
                        .child(
                            small(t)
                                .flex()
                                .items_center()
                                .gap(pt(metrics::GRID))
                                .child(div().text_color(hue).child(word))
                                .child(dot())
                                .children(checks_glyph(t, r.checks, ty::SUBHEADLINE))
                                .children(review_glyph(t, r.review, ty::SUBHEADLINE))
                                .child(dot())
                                .child(
                                    press::truncated(
                                        press::item_id("pr-stack-head", r.number as usize),
                                        div().min_w_0(),
                                        r.head.clone(),
                                    )
                                    .child(r.head.clone()),
                                ),
                        ),
                )
                .into_any_element()
        })
        .collect();
    let buttons = div()
        .flex()
        .flex_wrap()
        .gap(pt(metrics::STACK))
        .child(control(
            t,
            "pr-merge-stack",
            action(t, "Merge stack", false),
            Some(t.fill_faint),
            Act::MergeStack,
            press,
            m.busy,
        ))
        .child(control(
            t,
            "pr-rebase-stack",
            action(t, "Rebase stack", false),
            Some(t.fill_faint),
            Act::RebaseStack,
            press,
            m.busy,
        ));
    section(
        t,
        "Stack",
        Some(copy::count(m.stack.len(), "PR", "PRs")),
        vec![div().flex().flex_col().children(rows).into_any_element(), buttons.into_any_element()],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_is_the_date_of_the_timestamp() {
        assert_eq!(day("2026-01-02T03:04:05Z"), "2026-01-02");
        assert_eq!(day("soon"), "soon");
    }
}
