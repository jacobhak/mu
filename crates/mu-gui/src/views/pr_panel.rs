//! Renders pull request details without fetching or mutating them.
use super::markdown::{self, Style};
use super::pr::{
    checks_glyph, issue_colour, issue_icon, issue_word, pr_colour, pr_glyph, pr_word, review_colour, review_glyph,
};
use super::{Icon, card, icon, meta, mono, row as list_row, row_fg, separator, small, text, ui};
use crate::pr_panel::{CheckLogState, Command, FileTarget, ReviewTarget, dismissible, unresolved};
use crate::theme::{Theme, metrics, ty};
use crate::ux::{buttons, copy, press};
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, App, Bounds, Div, ElementId, Pixels, Window, div};
pub(crate) use mu_front::github::StackRow;
use mu_front::keymap;
use mu_front::text::markdown::Markdown;
use mu_github::{
    CheckConclusion, CheckItem, ChecksRollup, Comment, MergeMethod, Mergeable, PrDetail, PrState, Repo, ReviewDecision,
    ReviewVerdict, Thread,
};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::SystemTime;

/// What a press in the panel asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    Merge,
    Extra(Command),
    Close,
    Ready,
    Rerun,
    /// A GitHub page, including a check's log or a linked issue.
    Open(String),
    SendCheck(usize),
    SendComment(usize),
    SendThread(String),
    Review(Command),
    Reply(String),
    Resolve(String),
    Dismiss(u64),
    ToggleDescription,
    ToggleThread(String),
    MergeStack,
    RebaseStack,
    TogglePassing,
    Refresh,
    CopyUrl,
    Files,
    OpenFile(FileTarget),
    ToggleCheckLog(u64),
    EditComment(u64, String),
    DeleteComment(u64),
    Pin(Repo, u64),
    Back,
}

impl Act {
    fn key_route(&self) -> press::KeyRoute {
        press::KeyRoute::Bind(self.binding())
    }

    fn binding(&self) -> &'static keymap::Bind {
        match self {
            Self::Merge => &keymap::PR_MERGE,
            Self::Extra(cmd) => match cmd {
                Command::MergeOptions => &keymap::PR_MERGE_OPTIONS,
                Command::Method(MergeMethod::Squash) => &keymap::PR_METHOD_SQUASH,
                Command::Method(MergeMethod::Merge) => &keymap::PR_METHOD_MERGE,
                Command::Method(MergeMethod::Rebase) => &keymap::PR_METHOD_REBASE,
                Command::CommitTitle => &keymap::PR_COMMIT_TITLE,
                Command::CommitMessage => &keymap::PR_COMMIT_MESSAGE,
                Command::AutoMerge => &keymap::PR_AUTO_MERGE,
                Command::DeleteAfter => &keymap::PR_DELETE_AFTER,
                Command::DeleteBranch => &keymap::PR_DELETE_BRANCH,
                Command::UpdateBranch => &keymap::PR_UPDATE_BRANCH,
                Command::Reopen => &keymap::PR_REOPEN,
                Command::Draft => &keymap::PR_DRAFT,
                Command::Edit => &keymap::PR_EDIT,
                _ => unreachable!("not a header action"),
            },
            Self::Close => &keymap::PR_CLOSE,
            Self::Ready => &keymap::PR_READY,
            Self::Rerun => &keymap::PR_RERUN,
            Self::Open(_) => &keymap::PR_OPEN,
            Self::SendCheck(_) | Self::SendComment(_) | Self::SendThread(_) => &keymap::PR_SEND,
            Self::ToggleDescription | Self::ToggleThread(_) => &keymap::PR_ACTIVATE,
            Self::MergeStack => &keymap::PR_MERGE_STACK,
            Self::RebaseStack => &keymap::PR_REBASE_STACK,
            Self::TogglePassing => &keymap::PR_TOGGLE_PASSING,
            Self::Refresh => &keymap::PR_REFRESH,
            Self::CopyUrl => &keymap::PR_COPY_URL,
            Self::Files | Self::OpenFile(_) => &keymap::PR_FILES,
            Self::ToggleCheckLog(_) => &keymap::PR_CHECK_LOG,
            Self::EditComment(..) => &keymap::PR_EDIT_COMMENT,
            Self::DeleteComment(_) => &keymap::PR_DELETE_COMMENT,
            Self::Review(Command::Conversation) => &keymap::PR_CONVERSATION,
            Self::Review(Command::SendReview) => &keymap::PR_SEND_REVIEW,
            Self::Reply(_) => &keymap::PR_REPLY,
            Self::Resolve(_) => &keymap::PR_RESOLVE,
            Self::Dismiss(_) => &keymap::PR_DISMISS_REVIEW,
            Self::Review(_) => unreachable!("not a review button"),
            Self::Pin(..) => &keymap::PR_ACTIVATE,
            Self::Back => &keymap::PR_BACK,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    Action(Command),
    Check(Option<String>, String),
    Annotation(Option<String>, String, usize, String),
    Passing,
    Description,
    Review(u64),
    Thread(String),
    Issue(String),
    More(List),
    MoreReplies(String),
    Comment(String),
    Commit(String),
    Stack(Repo, u64),
}

impl Item {
    pub fn check(c: &CheckItem) -> Self {
        Self::Check(c.workflow.clone(), c.name.clone())
    }

    pub fn annotation(c: &CheckItem, index: usize) -> Self {
        Self::Annotation(c.workflow.clone(), c.name.clone(), index, c.annotations[index].url.clone())
    }

    pub fn comment(c: &Comment) -> Self {
        Self::Comment(c.id.clone())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum List {
    Comments,
    Threads,
    Commits,
    Checks,
    Reviews,
}

impl List {
    pub fn omitted(self, d: &PrDetail) -> usize {
        match self {
            Self::Comments => d.omitted.comments,
            Self::Threads => d.omitted.threads,
            Self::Commits => d.omitted.commits,
            Self::Checks => d.omitted.checks,
            Self::Reviews => d.omitted.reviews,
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Comments => "pr-more-comments",
            Self::Threads => "pr-more-threads",
            Self::Commits => "pr-more-commits",
            Self::Checks => "pr-more-checks",
            Self::Reviews => "pr-more-reviews",
        }
    }

    pub fn url(self, d: &PrDetail) -> String {
        let suffix = match self {
            Self::Comments | Self::Reviews => "",
            Self::Threads => "/files",
            Self::Commits => "/commits",
            Self::Checks => "/checks",
        };
        format!("{}{suffix}", d.summary.url.trim_end_matches('/'))
    }
}

pub type Reveal = Rc<dyn Fn(Bounds<Pixels>, &mut Window, &mut App)>;

pub type Press = Rc<dyn Fn(Act, &mut Window, &mut App)>;

/// What the panel has of its PR.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status<'a> {
    /// The session has no PR.
    NoPr,
    Loading,
    Failed(&'a str),
    Ready,
}

pub(crate) struct MergeView<'a> {
    pub method: Option<MergeMethod>,
    pub menu: bool,
    pub delete: bool,
    pub fields: Option<(&'a gpui::Entity<super::line::Line>, &'a super::composer::input::Input)>,
}

pub(crate) struct ReviewTextView<'a> {
    pub target: &'a ReviewTarget,
    pub input: &'a super::composer::input::Input,
}

pub struct Model<'a> {
    pub status: Status<'a>,
    /// The PR as last read; kept on screen while it is read again.
    pub detail: Option<&'a PrDetail>,
    pub stack: &'a [StackRow],
    /// Whether the currently viewed PR is part of a stack of more than one PR.
    pub has_stack: bool,
    pub pinned: bool,
    pub passing_open: bool,
    pub description_open: bool,
    /// IDs whose hunks and comments are visible.
    pub open_threads: &'a HashSet<String>,
    pub open_logs: &'a HashSet<u64>,
    pub check_logs: &'a HashMap<u64, CheckLogState>,
    pub now: SystemTime,
    /// What is in flight (`Merging…`): the buttons wait for it.
    pub busy: Option<&'a str>,
    pub selected: Option<&'a Item>,
    pub focused: bool,
    pub reveal: Option<&'a Reveal>,
    pub(crate) merge: Option<MergeView<'a>>,
    pub(crate) review: Option<ReviewTextView<'a>>,
}

impl Model<'_> {
    fn editor(&self, target: &ReviewTarget) -> Option<&ReviewTextView<'_>> {
        self.review.as_ref().filter(|editor| editor.target == target)
    }

    fn item(&self, t: &Theme, el: Div, item: Item) -> Div {
        if self.selected != Some(&item) {
            return el;
        }
        el.relative()
            .rounded(pt(metrics::RADIUS))
            .bg(if self.focused { t.selection } else { t.selection_unfocused })
            .when(self.focused, |el| el.text_color(t.on_selection))
            .debug_selector(|| "pr-selected".to_string())
            .children(self.reveal.map(|reveal| {
                let reveal = reveal.clone();
                gpui::canvas(move |b, window, cx| reveal(b, window, cx), |_, (), _, _| {}).absolute().inset_0()
            }))
    }
}

fn dot() -> Div {
    div().flex_none().child("·")
}

/// The panel's top line: its name and who it follows.
pub fn head(t: &Theme, dismiss: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static) -> Div {
    let heading = super::plan::heading(t, "Pull request", &super::plan::Scope::Following);
    let close = press::pressable_fill(
        "pr-panel-close",
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(pt(metrics::CONTROL_H_SM))
            .rounded(pt(metrics::RADIUS))
            .debug_selector(|| "pr-panel-close".into())
            .child(icon(Icon::X, ty::BODY, t.secondary)),
        Some(t.fill),
        press::KeyRoute::Bind(&keymap::WINDOW_CLOSE_TILE),
        dismiss,
    );
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .px(pt(metrics::PAD))
        .py(pt(metrics::STACK))
        .child(heading)
        .child(press::tip(close, "Close pull request panel"))
}

fn pill(t: &Theme, label: impl Into<gpui::SharedString>, ink: gpui::Hsla, fill: gpui::Hsla) -> Div {
    let label: gpui::SharedString = label.into();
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
            press::pressable_fill(id, el, hover, act.key_route(), move |_, window, cx| p(act.clone(), window, cx))
                .into_any_element()
        }
    }
}

fn push(
    t: &Theme,
    m: &Model,
    press: Option<&Press>,
    id: &'static str,
    label: &'static str,
    command: Command,
    act: Act,
) -> AnyElement {
    let primary = command == Command::Merge;
    crate::ux::buttons::list_control(
        t,
        label,
        primary,
        |el| m.item(t, el, Item::Action(command)),
        |el| {
            let busy = if command == Command::Open { None } else { m.busy };
            control(t, id, el, (!primary).then_some(t.fill_faint), act, press, busy)
        },
    )
}

pub fn header_actions(d: &PrDetail) -> impl Iterator<Item = (Command, &'static str, &'static str, Act)> + use<> {
    let live = d.summary.state.is_live();
    [
        (d.summary.state == PrState::Open
            && !d.is_in_merge_queue
            && (d.merge_options.requires_queue || !d.allowed_merge_methods.is_empty()))
        .then_some((
            Command::Merge,
            "pr-merge",
            if d.merge_options.requires_queue { "Add to merge queue" } else { "Merge" },
            Act::Merge,
        )),
        (live && d.summary.mergeable == Mergeable::Behind).then_some((
            Command::UpdateBranch,
            "pr-update-branch",
            "Update branch",
            Act::Extra(Command::UpdateBranch),
        )),
        (d.summary.state == PrState::Closed).then_some((
            Command::Reopen,
            "pr-reopen",
            "Reopen",
            Act::Extra(Command::Reopen),
        )),
        (d.summary.state == PrState::Open).then_some((
            Command::Draft,
            "pr-draft",
            "Convert to draft",
            Act::Extra(Command::Draft),
        )),
        (!live && d.merge_options.head_exists && d.merge_options.head_in_same_repo).then_some((
            Command::DeleteBranch,
            "pr-delete-branch",
            "Delete branch…",
            Act::Extra(Command::DeleteBranch),
        )),
        Some((Command::Edit, "pr-edit", "Edit…", Act::Extra(Command::Edit))),
        live.then_some((Command::Close, "pr-close", "Close PR", Act::Close)),
        (d.summary.state == PrState::Draft).then_some((Command::Ready, "pr-ready", "Ready for review", Act::Ready)),
        (live && d.checks.iter().any(|c| c.conclusion.is_failure())).then_some((
            Command::Rerun,
            "pr-rerun",
            "Re-run failed checks",
            Act::Rerun,
        )),
        Some((Command::Open, "pr-open", "Open on GitHub", Act::Open(d.summary.url.clone()))),
    ]
    .into_iter()
    .flatten()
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
    if m.pinned {
        parts.push(div().child(push(t, m, press, "pr-back", "Back", Command::Back, Act::Back)));
    }
    match (m.detail, m.status) {
        (Some(d), _) => {
            parts.push(header(t, d, m, press));
            if !d.body.trim().is_empty() {
                parts.push(description(t, d, m, press));
            }
            if !d.checks.is_empty() || d.omitted.checks > 0 {
                parts.push(checks(t, d, m, press));
            }
            parts.push(reviews(t, d, m, press));
            parts.push(comments(t, d, m, press));
            if !d.threads.is_empty() || d.omitted.threads > 0 {
                parts.push(threads(t, d, m, press));
            }
            if !d.commits.is_empty() || d.omitted.commits > 0 {
                parts.push(commits(t, d, m, press));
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

fn merge_status(t: &Theme, state: PrState, mergeable: Mergeable, base: &str) -> Option<(Icon, gpui::Hsla, String)> {
    if !state.is_live() {
        return None;
    }
    match mergeable {
        Mergeable::Conflicts => Some((Icon::TriangleAlert, t.err, format!("Conflicts with {base}"))),
        Mergeable::Behind => Some((Icon::TriangleAlert, t.warn, format!("Behind {base}"))),
        Mergeable::Blocked => Some((Icon::TriangleAlert, t.warn, "Blocked: required reviews or checks".to_string())),
        Mergeable::Unstable => Some((Icon::TriangleAlert, t.warn, "Checks unstable".to_string())),
        Mergeable::Clean => Some((Icon::Check, t.ok, format!("No conflicts with {base}"))),
        Mergeable::Unknown => None,
    }
}

fn header(t: &Theme, d: &PrDetail, m: &Model, press: Option<&Press>) -> Div {
    let s = &d.summary;
    let (ink, fill) = match s.state {
        PrState::Open => (t.ok, t.ok_soft),
        other => (pr_colour(t, other), t.fill),
    };
    let merge = merge_status(t, s.state, s.mergeable, &s.base_ref);
    let actions = header_actions(d).map(|(command, id, label, act)| {
        if command == Command::Merge && !d.merge_options.requires_queue {
            let method = m
                .merge
                .as_ref()
                .and_then(|v| v.method)
                .or_else(|| d.default_merge_method())
                .expect("allowed merge method");
            div()
                .flex()
                .items_center()
                .child(push(t, m, press, id, method_label(method), command, act))
                .child(control(
                    t,
                    "pr-merge-options",
                    small_button(t, "▾", None).h(pt(metrics::CONTROL_H)),
                    Some(t.fill_faint),
                    Act::Extra(Command::MergeOptions),
                    press,
                    m.busy,
                ))
                .into_any_element()
        } else {
            push(t, m, press, id, label, command, act)
        }
    });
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
        .children(merge_fields(t, d, m, press))
        .child(pr_facts(t, d, m, press))
}

pub(crate) fn method_label(m: MergeMethod) -> &'static str {
    match m {
        MergeMethod::Squash => "Squash and merge",
        MergeMethod::Merge => "Create a merge commit",
        MergeMethod::Rebase => "Rebase and merge",
    }
}

fn merge_fields(t: &Theme, d: &PrDetail, m: &Model, press: Option<&Press>) -> Option<Div> {
    if d.summary.state != PrState::Open || d.merge_options.requires_queue || d.is_in_merge_queue {
        return None;
    }
    let v = m.merge.as_ref();
    let method = v.and_then(|v| v.method).or_else(|| d.default_merge_method())?;
    let mut group = div().flex().flex_col().gap(pt(metrics::GRID));
    let row = |id, label: &'static str, value: String, cmd| {
        let el = small(t)
            .p(pt(metrics::GRID))
            .rounded(pt(metrics::RADIUS))
            .bg(t.fill)
            .child(meta(t).child(label))
            .child(div().child(value));
        control(t, id, el, Some(t.fill_faint), Act::Extra(cmd), press, m.busy)
    };
    if v.is_some_and(|v| v.menu) {
        let option = |id: &'static str, selected, title: &'static str, cmd| {
            let el = small(t)
                .px(pt(metrics::STACK))
                .py(pt(metrics::GRID))
                .rounded(pt(metrics::RADIUS))
                .child(format!("{}  {title}", if selected { "✓" } else { "  " }));
            control(t, id, el, Some(t.fill_faint), Act::Extra(cmd), press, m.busy)
        };
        let opt = &d.merge_options;
        let menu = div()
            .flex()
            .flex_col()
            .rounded(pt(metrics::RADIUS))
            .bg(t.fill)
            .p(pt(metrics::GRID))
            .children(d.allowed_merge_methods.iter().copied().map(|candidate| {
                let id = match candidate {
                    MergeMethod::Squash => "pr-method-squash",
                    MergeMethod::Merge => "pr-method-merge",
                    MergeMethod::Rebase => "pr-method-rebase",
                };
                option(id, candidate == method, method_label(candidate), Command::Method(candidate))
            }))
            .children((opt.allow_auto_merge || d.auto_merge.is_some()).then(|| {
                option(
                    "pr-auto-merge",
                    false,
                    if d.auto_merge.is_some() { "Disable auto-merge" } else { "Enable auto-merge" },
                    Command::AutoMerge,
                )
            }))
            .children((opt.head_in_same_repo && opt.head_exists).then(|| {
                option(
                    "pr-delete-after",
                    v.is_some_and(|v| v.delete),
                    "Delete branch after merge",
                    Command::DeleteAfter,
                )
            }));
        group = group.child(menu);
    }
    if method != MergeMethod::Rebase {
        group = if let Some((title, body)) = v.and_then(|v| v.fields) {
            group
                .child(meta(t).child("Commit title"))
                .child(title.clone())
                .child(meta(t).child("Commit message"))
                .child(div().rounded(pt(metrics::RADIUS)).bg(t.fill).child(body.element(
                    false,
                    |_| div(),
                    |_, _, _| false,
                )))
        } else {
            let (title, body) = d.merge_message(method);
            let body = if body.is_empty() { "Add a commit message…".into() } else { body };
            group.child(row("pr-commit-title", "Commit title", title, Command::CommitTitle)).child(row(
                "pr-commit-message",
                "Commit message",
                body,
                Command::CommitMessage,
            ))
        };
    }
    Some(group)
}

fn age(iso: &str, now: std::time::SystemTime) -> Option<String> {
    (!iso.is_empty()).then(|| copy::relative_age(iso, now).unwrap_or_else(|_| iso.to_string()))
}

fn pr_facts(t: &Theme, d: &PrDetail, m: &Model, press: Option<&Press>) -> Div {
    let author = if d.author.is_empty() { String::new() } else { format!(" by {}", d.author) };
    let opened = age(&d.created_at, m.now);
    let updated = age(&d.summary.updated_at, m.now).map(|age| format!("Updated {age}"));
    let activity = match opened {
        Some(age) => Some(format!("Opened{author} {age}")),
        None if !author.is_empty() => Some(format!("Opened{author}")),
        None => None,
    };
    let auto_merge = d.auto_merge.map(|method| {
        let method = match method {
            MergeMethod::Squash => "squash",
            MergeMethod::Merge => "merge commit",
            MergeMethod::Rebase => "rebase",
        };
        format!("Auto-merge enabled ({method})")
    });
    let facts = [
        (!d.assignees.is_empty()).then(|| format!("Assigned to {}", d.assignees.join(", "))),
        d.milestone.as_ref().map(|name| format!("Milestone: {name}")),
        auto_merge,
        d.is_in_merge_queue.then(|| "In merge queue".to_string()),
    ];
    let wrap = || div().flex().flex_wrap().items_center().gap(pt(metrics::GRID));
    div()
        .flex()
        .flex_col()
        .gap(pt(metrics::GRID))
        .children(activity.into_iter().chain(updated).map(|line| meta(t).child(line)))
        .child(wrap().child(mono(t).child(format!("+{} −{}", d.additions, d.deletions))))
        .child(control(
            t,
            "pr-files",
            plain_row(t)
                .when(m.selected == Some(&Item::Action(Command::Files)), |row| row.bg(t.fill))
                .child(ui(t).child(format!("Files changed · {}", d.changed_files))),
            Some(t.fill),
            Act::Files,
            press,
            None,
        ))
        .when(!d.labels.is_empty(), |el| {
            el.child(wrap().children(d.labels.iter().map(|l| pill(t, l.name.clone(), t.secondary, t.fill))))
        })
        .children(facts.into_iter().flatten().map(|line| meta(t).child(line)))
        .children(d.closing_issues.iter().map(|issue| {
            let title = format!("Closes #{} {}", issue.number, issue.title);
            let row = plain_row(t)
                .child(icon(issue_icon(issue.state), ty::BODY, issue_colour(t, issue.state)))
                .child(
                    press::truncated(
                        press::child_id("pr-issue-title", issue.url.clone()),
                        ui(t).flex_1(),
                        title.clone(),
                    )
                    .child(title),
                )
                .child(small(t).child(issue_word(issue.state)))
                .child(icon(Icon::ExternalLink, ty::SUBHEADLINE, t.tertiary));
            control(
                t,
                press::child_id("pr-issue", issue.url.clone()),
                m.item(t, row, Item::Issue(issue.url.clone())),
                Some(t.fill_faint),
                Act::Open(issue.url.clone()),
                press,
                None,
            )
        }))
}

fn prose(t: &Theme, source: &str, linked: bool) -> AnyElement {
    let md = Markdown::new(source.to_owned());
    if linked {
        markdown::view_web_only(t, &md)
    } else {
        markdown::view(t, &md, Style { linked: false, muted: false, refs: None })
    }
}

fn disclosure(t: &Theme, open: bool) -> super::Glyph {
    icon(if open { Icon::ChevronDown } else { Icon::ChevronRight }, ty::BODY, t.tertiary)
}

fn description_preview(body: &str) -> String {
    const PREVIEW_CHARS: usize = 90;
    let body = body.trim();
    let first = body.lines().next().unwrap_or("").trim_end();
    if let Some((limit, next)) = first.char_indices().nth(PREVIEW_CHARS) {
        let prefix = &first[..limit];
        let end = if next.is_whitespace() {
            prefix
        } else {
            prefix.rsplit_once(char::is_whitespace).map_or(prefix, |(whole, _)| whole)
        };
        format!("{}…", end.trim_end())
    } else if first.len() < body.len() {
        format!("{first}…")
    } else {
        first.to_owned()
    }
}

fn description(t: &Theme, d: &PrDetail, m: &Model, press: Option<&Press>) -> Div {
    let selected = m.selected == Some(&Item::Description);
    let ink = |normal| row_fg(t, selected, m.focused, normal);
    let label = || small(t).text_color(ink(t.secondary));
    let head = plain_row(t)
        .child(disclosure(t, m.description_open).text_color(ink(t.tertiary)))
        .child(label().font_weight(ty::SUBHEADLINE.emphasized).flex_1().child("Description"))
        .child(label().child(if m.description_open { "Show less" } else { "Show more" }));
    let head = m.item(t, head, Item::Description);
    let content =
        if m.description_open { prose(t, &d.body, true) } else { prose(t, &description_preview(&d.body), false) };
    div()
        .flex()
        .flex_col()
        .gap(pt(metrics::GRID))
        .p(pt(metrics::PAD))
        .child(control(
            t,
            "pr-description",
            head,
            (!selected).then_some(t.fill_faint),
            Act::ToggleDescription,
            press,
            None,
        ))
        .child(content)
}

/// A glyph that opens `url`, with `tip` saying where.
fn link(t: &Theme, id: ElementId, glyph: Div, url: &str, press: Option<&Press>, tip: &'static str) -> AnyElement {
    let selector = id.to_string();
    let glyph = glyph.debug_selector(move || selector.clone());
    let Some(p) = press else { return glyph.into_any_element() };
    let (p, act) = (p.clone(), Act::Open(url.to_string()));
    let hit = press::pressable_fill(
        id,
        glyph,
        Some(t.fill_faint),
        press::KeyRoute::Bind(act.binding()),
        move |_, window, cx| p(act.clone(), window, cx),
    );
    press::tip(hit, tip).into_any_element()
}

fn more(t: &Theme, d: &PrDetail, m: &Model, list: List, press: Option<&Press>) -> Option<AnyElement> {
    let n = list.omitted(d);
    (n > 0).then(|| {
        let row = plain_row(t)
            .child(icon(Icon::ExternalLink, ty::SUBHEADLINE, t.tertiary))
            .child(small(t).child(format!("{n} more on GitHub")));
        control(t, list.id(), m.item(t, row, Item::More(list)), Some(t.fill_faint), Act::Open(list.url(d)), press, None)
    })
}

pub fn is_passing(c: CheckConclusion) -> bool {
    matches!(c, CheckConclusion::Success | CheckConclusion::Neutral | CheckConclusion::Skipped)
}

fn check_name(c: &CheckItem) -> String {
    match &c.workflow {
        Some(w) => format!("{w} / {}", c.name),
        None => c.name.clone(),
    }
}

fn check_facts(t: &Theme, c: &CheckItem) -> impl Iterator<Item = Div> {
    let duration = copy::elapsed(&c.started_at, &c.completed_at)
        .map_or_else(|_| Some("Duration unavailable".to_string()), |duration| duration.map(copy::duration));
    [c.required.then(|| pill(t, "Required", t.secondary, t.fill)), duration.map(|s| small(t).child(s))]
        .into_iter()
        .flatten()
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
            .children(word.map(|w| small(t).child(w)))
            .children(check_facts(t, c));
        if let Some(url) = &c.url {
            let glyph = div().flex_none().child(icon(Icon::ExternalLink, ty::BODY, t.tertiary));
            line = line.child(link(t, press::item_id("pr-log", i), glyph, url, press, "Open the log on GitHub"));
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
        if c.conclusion.is_failure() {
            let job_id = c.actions_job_id();
            let log_open = job_id.is_some_and(|id| m.open_logs.contains(&id));
            col = col.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(pt(metrics::GRID))
                    .pl(pt(ty::BODY.line + metrics::GRID))
                    .child(control(
                        t,
                        press::item_id("pr-send-check", i),
                        small_button(t, "Send to agent", Some(Icon::Bot)),
                        Some(t.fill_faint),
                        Act::SendCheck(i),
                        press,
                        m.busy,
                    ))
                    .children(job_id.map(|id| {
                        control(
                            t,
                            press::item_id("pr-check-log", i),
                            small_button(t, if log_open { "Hide log" } else { "View log" }, None),
                            Some(t.fill_faint),
                            Act::ToggleCheckLog(id),
                            press,
                            None,
                        )
                    })),
            );
            if let Some(id) = job_id
                && log_open
            {
                let content = match m.check_logs.get(&id) {
                    Some(CheckLogState::Loaded(log)) if log.trim().is_empty() => {
                        small(t).child("Log is empty").into_any_element()
                    }
                    Some(CheckLogState::Loaded(log)) => mono(t).child(log.clone()).into_any_element(),
                    Some(CheckLogState::Failed(err)) => {
                        small(t).text_color(t.err).child(err.clone()).into_any_element()
                    }
                    Some(CheckLogState::Loading) | None => small(t).child("Loading check log…").into_any_element(),
                };
                col = col.child(
                    div().pl(pt(ty::BODY.line + metrics::GRID)).pt(pt(metrics::GRID)).child(
                        card(t)
                            .id(press::item_id("pr-check-log-well", i))
                            .p(pt(metrics::STACK))
                            .max_h(pt(ty::CODE.line * 14.))
                            .overflow_y_scroll()
                            .child(content),
                    ),
                );
            }
        }
        rows.push(m.item(t, col, Item::check(c)).into_any_element());
        if c.conclusion.is_failure() {
            for (j, annotation) in c.annotations.iter().enumerate() {
                let target = FileTarget {
                    path: annotation.path.clone(),
                    line: Some(annotation.line as usize),
                    side: Some(mu_github::DiffSide::Right),
                };
                let row = plain_row(t)
                    .pl(pt(ty::BODY.line + metrics::GRID))
                    .child(div().flex_none().child(icon(Icon::FileText, ty::SUBHEADLINE, t.tertiary)))
                    .child(small(t).min_w_0().flex_1().child(annotation.label()));
                rows.push(control(
                    t,
                    press::item_id2("pr-check-annotation", i, j),
                    m.item(t, row, Item::annotation(c, j)),
                    Some(t.fill_faint),
                    Act::OpenFile(target),
                    press,
                    None,
                ));
            }
        }
    }
    if passing > 0 {
        let chevron = if m.passing_open { Icon::ChevronDown } else { Icon::ChevronRight };
        let head = plain_row(t)
            .child(icon(chevron, ty::BODY, t.tertiary))
            .children(checks_glyph(t, ChecksRollup::Passing, ty::BODY))
            .child(ui(t).child(format!("{passing} passing")));
        let head = m.item(t, head, Item::Passing);
        rows.push(control(t, "pr-passing", head, Some(t.fill_faint), Act::TogglePassing, press, None));
        if m.passing_open {
            for (i, c) in d.checks.iter().enumerate().filter(|(_, c)| is_passing(c.conclusion)) {
                let name = check_name(c);
                rows.push(
                    m.item(
                        t,
                        plain_row(t)
                            .pl(pt(ty::BODY.line + metrics::STACK))
                            .child(small(t).flex_1().min_w_0().child(name))
                            .children(check_facts(t, c))
                            .children(c.url.as_ref().map(|u| {
                                let glyph =
                                    div().flex_none().child(icon(Icon::ExternalLink, ty::SUBHEADLINE, t.tertiary));
                                link(t, press::item_id("pr-log", i), glyph, u, press, "Open the log on GitHub")
                            })),
                        Item::check(c),
                    )
                    .into_any_element(),
                );
            }
        }
    }
    rows.extend(more(t, d, m, List::Checks, press));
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

fn review_editor(
    t: &Theme,
    m: &Model,
    press: Option<&Press>,
    editor: &ReviewTextView<'_>,
    label: &'static str,
    submit: &'static str,
    item: Item,
) -> Div {
    let buttons = buttons::row(
        t,
        m.focused,
        buttons::ButtonFocus::default(),
        vec![
            buttons::ButtonItem {
                label: "Cancel".into(),
                action: Act::Review(Command::CancelReviewText),
                id: ("pr-review-text-button", 0),
                selector: Some("pr-review-text-cancel".into()),
                key: press::KeyRoute::Bind(&keymap::PR_CANCEL_REVIEW_TEXT),
            },
            buttons::ButtonItem {
                label: submit.into(),
                action: Act::Review(Command::WriteReviewText),
                id: ("pr-review-text-button", 1),
                selector: Some("pr-review-text-submit".into()),
                key: press::KeyRoute::Bind(&keymap::PR_WRITE_REVIEW_TEXT),
            },
        ],
        press.filter(|_| m.busy.is_none()),
    );
    m.item(t, div(), item).child(
        card(t)
            .id("pr-review-text")
            .key_context("pr_write")
            .debug_selector(|| "pr-review-text".into())
            .gap(pt(metrics::GRID))
            .p(pt(metrics::STACK))
            .child(small(t).child(label))
            .child(editor.input.element(false, |_| div(), |_, _, _| false))
            .child(buttons),
    )
}

fn reviews(t: &Theme, d: &PrDetail, m: &Model, press: Option<&Press>) -> Div {
    let mut rows: Vec<AnyElement> = d
        .reviews
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let (glyph, hue, word) = verdict(t, r.verdict);
            let row = div()
                .flex()
                .flex_col()
                .gap(pt(metrics::GRID))
                .child(
                    plain_row(t)
                        .child(glyph)
                        .child(ui(t).child(r.author.clone()))
                        .child(small(t).text_color(hue).child(word))
                        .child(div().flex_1())
                        .child(small(t).child(day(&r.submitted_at).to_string())),
                )
                .children((!r.body.trim().is_empty()).then(|| prose(t, &r.body, true)));
            if let Some(id) = dismissible(r) {
                if let Some(editor) = m.editor(&ReviewTarget::Dismiss(id)) {
                    row.child(review_editor(t, m, press, editor, "Dismiss review", "Continue", Item::Review(id)))
                } else {
                    m.item(t, row, Item::Review(id)).child(div().flex().child(control(
                        t,
                        press::item_id("pr-dismiss-review", i),
                        small_button(t, "Dismiss review", None),
                        Some(t.fill_faint),
                        Act::Dismiss(id),
                        press,
                        m.busy,
                    )))
                }
            } else {
                row
            }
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
    rows.extend(more(t, d, m, List::Reviews, press));
    if rows.is_empty() && d.pending_review.is_none() {
        rows.push(small(t).child("No reviews yet").into_any_element());
    }
    if let Some(pending) = &d.pending_review {
        rows.push(
            small(t)
                .debug_selector(|| "pr-pending-review".into())
                .child(format!("Pending review · {}", copy::count(pending.comments.len(), "comment", "comments"),))
                .into_any_element(),
        );
    }
    section(t, "Reviews", None, rows)
}

fn comment_text(t: &Theme, c: &Comment) -> Div {
    card(t)
        .gap(pt(metrics::GRID))
        .p(pt(metrics::STACK))
        .child(
            small(t)
                .flex()
                .flex_wrap()
                .items_center()
                .gap(pt(metrics::GRID))
                .child(div().font_weight(ty::SUBHEADLINE.emphasized).text_color(t.label).child(c.author.clone()))
                .child(day(&c.created_at).to_string())
                .children(c.is_outdated.then(|| pill(t, "Outdated", t.secondary, t.fill))),
        )
        .child(prose(t, &c.body, true))
}

fn comment(t: &Theme, m: &Model, i: usize, c: &Comment, press: Option<&Press>) -> AnyElement {
    if let Some(id) = c.database_id
        && let Some(editor) = m.editor(&ReviewTarget::EditConversation(id))
    {
        return review_editor(t, m, press, editor, "Edit comment", "Save", Item::comment(c)).into_any_element();
    }
    let actions = div()
        .flex()
        .flex_wrap()
        .gap(pt(metrics::GRID))
        .child(control(
            t,
            press::item_id("pr-send-comment", i),
            small_button(t, "Send to agent", Some(Icon::Bot)),
            Some(t.fill_faint),
            Act::SendComment(i),
            press,
            m.busy,
        ))
        .children(c.database_id.filter(|_| c.viewer_can_update).map(|id| {
            control(
                t,
                press::item_id("pr-edit-comment", i),
                small_button(t, "Edit", None),
                Some(t.fill_faint),
                Act::EditComment(id, c.body.clone()),
                press,
                m.busy,
            )
        }))
        .children(c.database_id.filter(|_| c.viewer_can_delete).map(|id| {
            control(
                t,
                press::item_id("pr-delete-comment", i),
                small_button(t, "Delete", None),
                Some(t.fill_faint),
                Act::DeleteComment(id),
                press,
                m.busy,
            )
        }));
    let el = comment_text(t, c).child(actions);
    m.item(t, el, Item::comment(c)).into_any_element()
}

fn comments(t: &Theme, d: &PrDetail, m: &Model, press: Option<&Press>) -> Div {
    let mut rows: Vec<_> = d.comments.iter().enumerate().map(|(i, c)| comment(t, m, i, c, press)).collect();
    rows.extend(more(t, d, m, List::Comments, press));
    let command = Command::Conversation;
    if let Some(editor) = m.editor(&ReviewTarget::Conversation) {
        rows.push(
            review_editor(t, m, press, editor, "Conversation comment", "Post comment", Item::Action(command))
                .into_any_element(),
        );
    } else {
        rows.push(push(t, m, press, "pr-conversation", "Add comment", command, Act::Review(command)));
    }
    section(t, "Conversation", Some(d.comments.len().to_string()), rows)
}

fn hunk_tail(hunk: &str) -> impl Iterator<Item = &str> {
    const HUNK_LINES: usize = 6;
    let skip = hunk.lines().count().saturating_sub(HUNK_LINES);
    hunk.lines().skip(skip)
}

fn thread(t: &Theme, d: &PrDetail, th: &Thread, m: &Model, press: Option<&Press>) -> AnyElement {
    let open = m.open_threads.contains(&th.id);
    let at = th.line.or(th.original_line).map_or_else(|| th.path.clone(), |line| format!("{}:{line}", th.path));
    let head = plain_row(t).child(disclosure(t, open)).child(
        press::truncated(press::child_id("pr-thread-path", th.id.clone()), mono(t).flex_1(), at.clone()).child(at),
    );
    let editor = m.editor(&ReviewTarget::Reply(th.id.clone()));
    let head = if editor.is_some() { head } else { m.item(t, head, Item::Thread(th.id.clone())) };
    let toggle = control(
        t,
        press::child_id("pr-thread", th.id.clone()),
        head,
        Some(t.fill_faint),
        Act::ToggleThread(th.id.clone()),
        press,
        None,
    );
    let send = control(
        t,
        press::child_id("pr-send-thread", th.id.clone()),
        small_button(t, "Send to agent", Some(Icon::Bot)),
        Some(t.fill_faint),
        Act::SendThread(th.id.clone()),
        press,
        m.busy,
    );
    div()
        .flex()
        .flex_col()
        .gap(pt(metrics::GRID))
        .child(toggle)
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(pt(metrics::GRID))
                .pl(pt(ty::BODY.line + metrics::GRID))
                .child(pill(t, if th.is_resolved { "Resolved" } else { "Unresolved" }, t.secondary, t.fill))
                .children(th.is_outdated.then(|| pill(t, "Outdated", t.secondary, t.fill)))
                .child(div().flex_1())
                .child(control(
                    t,
                    press::child_id("pr-thread-diff", th.id.clone()),
                    small_button(t, "Open in diff", None),
                    Some(t.fill_faint),
                    Act::OpenFile(FileTarget {
                        path: th.path.clone(),
                        line: th.line.or(th.original_line).map(|l| l as usize),
                        side: Some(th.side),
                    }),
                    press,
                    None,
                ))
                .child(send)
                .child(control(
                    t,
                    press::child_id("pr-thread-reply", th.id.clone()),
                    small_button(t, "Reply", None),
                    Some(t.fill_faint),
                    Act::Reply(th.id.clone()),
                    press,
                    m.busy,
                ))
                .child(control(
                    t,
                    press::child_id("pr-thread-resolve", th.id.clone()),
                    small_button(t, if th.is_resolved { "Unresolve" } else { "Resolve" }, None),
                    Some(t.fill_faint),
                    Act::Resolve(th.id.clone()),
                    press,
                    m.busy,
                )),
        )
        .when(open, |el| {
            el.children((!th.diff_hunk.is_empty()).then(|| {
                card(t).p(pt(metrics::STACK)).children(hunk_tail(&th.diff_hunk).enumerate().map(|(i, line)| {
                    let id = press::item_id("pr-hunk-line", i);
                    press::truncated(press::child_id(id, th.id.clone()), mono(t), line.to_string())
                        .child(line.to_string())
                }))
            }))
            .children(th.comments.iter().map(|c| comment_text(t, c)))
            .children((th.omitted_comments > 0).then(|| {
                let row = plain_row(t)
                    .child(icon(Icon::ExternalLink, ty::SUBHEADLINE, t.tertiary))
                    .child(small(t).child(format!("{} more on GitHub", th.omitted_comments)));
                control(
                    t,
                    press::child_id("pr-more-replies", th.id.clone()),
                    m.item(t, row, Item::MoreReplies(th.id.clone())),
                    Some(t.fill_faint),
                    Act::Open(List::Threads.url(d)),
                    press,
                    None,
                )
            }))
        })
        .children(editor.map(|editor| {
            review_editor(t, m, press, editor, "Thread reply", "Post reply", Item::Thread(th.id.clone()))
        }))
        .into_any_element()
}

fn threads(t: &Theme, d: &PrDetail, m: &Model, press: Option<&Press>) -> Div {
    let mut rows: Vec<_> = d.threads.iter().map(|th| thread(t, d, th, m, press)).collect();
    rows.extend(more(t, d, m, List::Threads, press));
    if d.threads.iter().any(unresolved) {
        let cmd = Command::SendReview;
        rows.push(push(t, m, press, "pr-send-review", "Send unresolved threads to agent", cmd, Act::Review(cmd)));
    }
    section(t, "Review threads", Some(d.threads.len().to_string()), rows)
}

fn commits(t: &Theme, d: &PrDetail, m: &Model, press: Option<&Press>) -> Div {
    let mut rows: Vec<_> = d
        .commits
        .iter()
        .map(|c| {
            let caption = (!c.author.is_empty())
                .then(|| c.author.clone())
                .into_iter()
                .chain(age(&c.committed_at, m.now))
                .collect::<Vec<_>>()
                .join(" · ");
            let row = plain_row(t)
                .child(icon(Icon::Commit, ty::BODY, t.secondary))
                .child(mono(t).flex_none().text_color(t.secondary).child(c.sha.chars().take(7).collect::<String>()))
                .child(
                    press::truncated(press::child_id("pr-commit", c.sha.clone()), ui(t).flex_1(), c.headline.clone())
                        .child(c.headline.clone()),
                )
                .children(checks_glyph(t, c.checks, ty::SUBHEADLINE));
            m.item(
                t,
                div().flex().flex_col().child(row).children(
                    (!caption.is_empty()).then(|| small(t).pl(pt(ty::BODY.line + metrics::GRID)).child(caption)),
                ),
                Item::Commit(c.sha.clone()),
            )
            .into_any_element()
        })
        .collect();
    rows.extend(more(t, d, m, List::Commits, press));
    section(t, "Commits", Some(d.commits.len().to_string()), rows)
}

fn merge_word(t: &Theme, r: &StackRow) -> (&'static str, gpui::Hsla) {
    match (r.state, r.mergeable) {
        (PrState::Merged, _) => ("merged", t.merged),
        (PrState::Closed, _) => ("closed", t.err),
        (_, Mergeable::Clean) => ("clean", t.ok),
        (_, Mergeable::Behind) => ("behind base", t.warn),
        (_, Mergeable::Blocked) => ("blocked", t.warn),
        (_, Mergeable::Unstable) => ("unstable", t.warn),
        (_, Mergeable::Conflicts) => ("conflicts", t.err),
        (_, Mergeable::Unknown) => ("checking", t.tertiary),
    }
}

fn stack(t: &Theme, m: &Model, press: Option<&Press>) -> Div {
    let rows: Vec<AnyElement> = m
        .stack
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let (word, hue) = merge_word(t, r);
            let id_label = if r.show_repo { format!("{}#{}", r.repo.name, r.number) } else { format!("#{}", r.number) };
            let el = plain_row(t)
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
                                .child(div().flex_none().text_color(t.secondary).child(id_label))
                                .child(
                                    press::truncated(
                                        press::item_id("pr-stack-title", i),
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
                                        press::item_id("pr-stack-head", i),
                                        div().min_w_0(),
                                        r.head.clone(),
                                    )
                                    .child(r.head.clone()),
                                ),
                        ),
                );
            let el = m.item(t, el, Item::Stack(r.repo.clone(), r.number));
            if let Some(run) = press.cloned() {
                let (repo, number) = (r.repo.clone(), r.number);
                press::pressable_fill(
                    press::item_id("pr-stack", i),
                    el,
                    Some(t.fill_faint),
                    press::KeyRoute::Bind(&keymap::PR_ACTIVATE),
                    move |_, window, cx| run(Act::Pin(repo.clone(), number), window, cx),
                )
                .into_any_element()
            } else {
                el.into_any_element()
            }
        })
        .collect();
    let mut children = vec![div().flex().flex_col().children(rows).into_any_element()];
    if m.has_stack {
        let buttons = div()
            .flex()
            .flex_wrap()
            .gap(pt(metrics::STACK))
            .child(push(t, m, press, "pr-merge-stack", "Merge stack", Command::MergeStack, Act::MergeStack))
            .child(push(t, m, press, "pr-rebase-stack", "Rebase stack", Command::RebaseStack, Act::RebaseStack));
        children.push(buttons.into_any_element());
    }
    section(t, "Pull requests", Some(copy::count(m.stack.len(), "PR", "PRs")), children)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collapsed_description_marks_omitted_text_without_splitting_words() {
        assert_eq!(description_preview("Short description.\n"), "Short description.");
        assert_eq!(description_preview("First paragraph.\n\nSecond paragraph."), "First paragraph.…");
        let prefix = "é".repeat(85);
        assert_eq!(description_preview(&format!("{prefix} unfinished")), format!("{prefix}…"));
    }

    #[test]
    fn blocked_merge_is_not_shown_as_no_conflicts() {
        let t = Theme::build(0);
        let status = |mergeable| merge_status(&t, PrState::Open, mergeable, "main").unwrap().2;
        assert_eq!(status(Mergeable::Blocked), "Blocked: required reviews or checks");
        assert_eq!(status(Mergeable::Clean), "No conflicts with main");
    }

    #[test]
    fn a_day_is_the_date_of_the_timestamp() {
        assert_eq!(day("2026-01-02T03:04:05Z"), "2026-01-02");
        assert_eq!(day("soon"), "soon");
    }
}
