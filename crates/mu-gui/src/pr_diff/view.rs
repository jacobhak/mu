use super::{Area, FileEntry, PrDiff, Scope, thread_line, write::DraftKind};
use crate::pane::Pane;
use crate::theme::{Theme, metrics, ty};
use crate::ux::{buttons, copy, note_line, press};
use crate::views::diff::{EXPAND_STEP, ExpandDir, GapInfo, SplitRow, render_comment_body};
use crate::views::{Icon, card, icon, mono, row, row_fg, separator, small, ui};
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, ClickEvent, Context, Div, StyleRefinement, Window, div, list};
use mu_front::keymap::Action;
use mu_github::DiffSide;

fn column() -> Div {
    div().flex().flex_col().min_w_0()
}

fn control(
    t: &Theme,
    id: &'static str,
    label: &'static str,
    selected: bool,
    reason: Option<&'static str>,
    action: Action,
    press: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    buttons::list_control(
        t,
        label,
        selected && reason.is_none(),
        |d| d.flex_none(),
        |el| match reason {
            Some(reason) => press::tip(press::disabled(t, id, el), reason).into_any_element(),
            None => press::pressable_fill(id, el, None, press::KeyRoute::Bind(action.bind()), press).into_any_element(),
        },
    )
}

impl PrDiff {
    pub(super) fn draw(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let filter_input = self.ensure_filter_input(window, cx);
        let find_input = self.find_open.then(|| self.ensure_find_input(window, cx));
        let t = &self.t;
        let summary = &self.detail.summary;
        let title = format!("#{} {}", summary.number, summary.title);
        let scope = self.scope_bar(cx);
        let actions = self.toolbar(cx);
        let submit = self.draft.as_ref().filter(|draft| matches!(draft.kind, DraftKind::Submit(_)));
        let body = column()
            .flex_1()
            .min_h_0()
            .gap(pt(metrics::GRID))
            .p(pt(metrics::PAD))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(pt(metrics::GRID))
                    .child(ui(t).flex_1().text_color(t.label).child("Files changed"))
                    .child(icon(Icon::NotebookPen, ty::BODY, t.accent))
                    .child(small(t).child(self.pending_label())),
            )
            .child(press::truncated("review-title", small(t).child(title.clone()), title))
            .child(scope)
            .children(
                self.files_error
                    .iter()
                    .chain(&self.file_error)
                    .chain(&self.viewed_error)
                    .chain(&self.write_error)
                    .chain(&self.info_note)
                    .map(|note| note_line(t, note)),
            )
            .children(self.incomplete.as_ref().map(|message| small(t).child(message.clone())))
            .children(
                (self.detail.omitted.threads > 0)
                    .then(|| small(t).child(format!("{} more review threads on GitHub", self.detail.omitted.threads))),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap(pt(metrics::PAD))
                    .children(submit.is_none().then(|| self.files_view(filter_input, cx)))
                    .child(self.patch_view(find_input, window, cx))
                    .children(submit.map(|draft| {
                        self.editor(draft, window, cx).flex_none().w(pt(metrics::PR_BAR_W)).max_w(gpui::relative(0.55))
                    })),
            )
            .child(actions)
            .children(self.hints.then(|| self.key_hints()));
        body.size_full().bg(t.window).into_any_element()
    }

    fn scope_bar(&self, cx: &mut Context<Self>) -> Div {
        let t = &self.t;
        let choices = Scope::ALL.into_iter().zip(["scope-pr", "scope-commit", "scope-review"]).map(|(scope, id)| {
            control(
                t,
                id,
                scope.label(),
                scope == self.scope,
                self.scope_reason(scope).or(self.editor_reason()),
                Action::PrDiffScope,
                cx.listener(move |tile, _, window, cx| {
                    tile.focus.focus(window, cx);
                    tile.select_scope(scope, cx);
                }),
            )
        });
        column()
            .gap(pt(metrics::GRID))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(pt(metrics::GRID))
                    .child(small(t).child("Scope"))
                    .children(choices),
            )
            .children((self.scope == Scope::Commit).then(|| {
                let c = &self.detail.commits[self.commit];
                let subject = format!("{} · {}", c.sha.chars().take(7).collect::<String>(), c.headline);
                div()
                    .flex()
                    .items_center()
                    .gap(pt(metrics::GRID))
                    .child(self.action_control(
                        "prev-commit",
                        "Previous commit",
                        Action::PrDiffPrevCommit,
                        (self.commit == 0).then_some("This is the first available commit"),
                        cx,
                    ))
                    .child(press::truncated("commit-subject", mono(t).flex_1().child(subject.clone()), subject))
                    .child(self.action_control(
                        "next-commit",
                        "Next commit",
                        Action::PrDiffNextCommit,
                        (self.commit + 1 == self.detail.commits.len()).then_some("This is the last available commit"),
                        cx,
                    ))
            }))
            .children(
                (self.scope == Scope::Commit && self.detail.omitted.commits > 0)
                    .then(|| small(t).child(format!("{} older commits are not loaded", self.detail.omitted.commits))),
            )
    }

    fn editor_reason(&self) -> Option<&'static str> {
        self.draft.is_some().then_some("Finish or cancel the current editor first")
    }

    fn action_control(
        &self,
        id: &'static str,
        label: &'static str,
        action: Action,
        reason: Option<&'static str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        control(
            &self.t,
            id,
            label,
            false,
            reason.or(self.editor_reason()),
            action,
            cx.listener(move |tile, _, window, cx| {
                tile.focus.focus(window, cx);
                tile.action(action, window, cx);
            }),
        )
    }

    fn key_hints(&self) -> Div {
        let t = &self.t;
        if self.draft.is_some() {
            let hints = [(Action::PrDiffWrite, "Save"), (Action::PrDiffCancelWrite, "Cancel")];
            return div().flex().gap(pt(metrics::PAD)).child(small(t).child("Tab  Next control")).children(
                hints.into_iter().filter_map(|(action, label)| {
                    let key = crate::keys::primary_label(&self.km, action.bind(), crate::keys::mac());
                    (!key.is_empty()).then(|| small(t).child(format!("{key}  {label}")))
                }),
            );
        }
        let hints = [
            (Action::PrDiffUp, "Move"),
            (Action::PrDiffFocus, "Files / diff"),
            (Action::PrDiffViewed, "Viewed"),
            (Action::PrDiffComment, "Line comment"),
            (Action::PrDiffRange, "Range"),
            (Action::PrDiffReview, "Review"),
            (Action::PrDiffScope, "Scope"),
            (Action::PrDiffClose, "Close"),
        ];
        div().flex().flex_wrap().gap(pt(metrics::PAD)).children(hints.into_iter().filter_map(|(action, label)| {
            let key = crate::keys::primary_label(&self.km, action.bind(), crate::keys::mac());
            (!key.is_empty()).then(|| small(t).child(format!("{key}  {label}")))
        }))
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> Div {
        let label =
            if self.selected_file().is_some_and(|file| self.is_viewed(file)) { "Mark unviewed" } else { "Mark viewed" };
        let viewed = if self.viewed_error.is_some() && self.scope == Scope::Whole {
            self.action_control("retry-viewed", "Retry viewed state", Action::PrDiffViewed, None, cx)
        } else {
            self.action_control("mark-viewed", label, Action::PrDiffViewed, self.viewed_reason(), cx)
        };
        let no_threads =
            (self.patch.threads.is_empty() && self.patch.pending.is_empty() && self.patch.unplaced_pending.is_empty())
                .then_some("No review threads in this file");
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(pt(metrics::GRID))
            .child(small(&self.t).flex_1().child(if self.area == Area::Files { "Files" } else { "Diff" }))
            .child(self.action_control("prev-thread", "Previous thread", Action::PrDiffPrevThread, no_threads, cx))
            .child(self.action_control("next-thread", "Next thread", Action::PrDiffNextThread, no_threads, cx))
            .child(viewed)
            .child(self.action_control(
                "line-comment",
                "Line comment",
                Action::PrDiffComment,
                self.line_reason().or(self.write_reason()),
                cx,
            ))
            .children(self.detail.pending_review.as_ref().map(|_| {
                self.action_control("discard-review", "Discard review", Action::PrDiffDiscard, self.write_reason(), cx)
            }))
            .child(self.action_control("submit-review", "Submit review", Action::PrDiffReview, self.write_reason(), cx))
    }

    fn files_view(&self, filter_input: gpui::Entity<crate::views::line::Line>, cx: &mut Context<Self>) -> Div {
        let t = &self.t;
        let viewed = self.viewed.as_ref().filter(|_| self.scope == Scope::Whole).map(|_| {
            let n = self.files.iter().filter(|file| self.is_viewed(file)).count();
            small(t).child(format!("{n} of {} viewed", self.files.len()))
        });
        card(t)
            .flex()
            .flex_col()
            .flex_none()
            .w(pt(metrics::LEFT_BAR_W))
            .max_w(gpui::relative(0.45))
            .min_h_0()
            .child(
                div()
                    .flex()
                    .p(pt(metrics::STACK))
                    .gap(pt(metrics::GRID))
                    .child(ui(t).flex_1().child("Files"))
                    .children(viewed),
            )
            .child(div().px(pt(metrics::STACK)).pb(pt(metrics::GRID)).child(filter_input))
            .children(self.loading.then(|| small(t).p(pt(metrics::STACK)).child("Loading files…")))
            .children(
                (!self.loading && self.files_error.is_none() && self.files.is_empty())
                    .then(|| small(t).p(pt(metrics::STACK)).child("No changed files in this scope")),
            )
            .children(
                (!self.loading && !self.files.is_empty() && self.file_entries.is_empty())
                    .then(|| small(t).p(pt(metrics::STACK)).child("No files match the filter")),
            )
            .children(
                self.files_error
                    .as_ref()
                    .map(|_| self.action_control("retry-files", "Retry files", Action::PrDiffSelect, None, cx)),
            )
            .child(list(self.file_list.clone(), cx.processor(|tile, i, _, cx| tile.file_row(i, cx))).flex_1().min_h_0())
    }

    fn file_row(&self, entry_idx: usize, cx: &mut Context<Self>) -> AnyElement {
        let _frame = crate::guard::Render::begin();
        let t = &self.t;
        let i = match self.file_entries.get(entry_idx) {
            Some(FileEntry::Dir(dir)) => {
                return div()
                    .px(pt(metrics::STACK))
                    .pt(pt(metrics::GRID))
                    .pb(pt(metrics::GRID / 2.))
                    .child(press::truncated(
                        press::item_id("review-dir", entry_idx),
                        small(t).text_color(t.tertiary).child(dir.clone()),
                        dir.clone(),
                    ))
                    .into_any_element();
            }
            Some(FileEntry::File(i)) => *i,
            None => return div().into_any_element(),
        };
        let file = &self.files[i];
        let selected = self.file == Some(i);
        let focused = self.area == Area::Files;
        let has_dir = file.filename.contains('/');
        let name = file.filename.rsplit('/').next().unwrap_or(&file.filename);
        let state = match self.viewed.as_ref().and_then(|viewed| viewed.get(&file.filename)) {
            Some(mu_github::ViewedState::Viewed) => "✓",
            Some(mu_github::ViewedState::Dismissed) => "◩",
            _ => "○",
        };
        let id = press::item_id("review-file", i);
        let file_row = row(t, selected, focused)
            .min_w_0()
            .when(has_dir, |d| d.pl(pt(metrics::PAD)))
            .children(
                (self.scope == Scope::Whole && self.viewed.is_some())
                    .then(|| small(t).text_color(row_fg(t, selected, focused, t.label)).child(state)),
            )
            .child(press::truncated(
                press::child_id(id.clone(), "name"),
                ui(t).flex_1().text_color(row_fg(t, selected, focused, t.label)).child(name.to_string()),
                file.filename.clone(),
            ))
            .child(
                small(t)
                    .flex_none()
                    .text_color(row_fg(t, selected, focused, t.ok))
                    .child(format!("+{}", file.additions)),
            )
            .child(
                small(t)
                    .flex_none()
                    .text_color(row_fg(t, selected, focused, t.err))
                    .child(format!("−{}", file.deletions)),
            );
        press::pressable_fill(
            id,
            file_row,
            None,
            press::KeyRoute::Nav("Move through changed files"),
            cx.listener(move |tile, _, window, cx| {
                if tile.focus_review_input(window, cx) {
                    return;
                }
                tile.focus.focus(window, cx);
                tile.area = Area::Files;
                if tile.file != Some(i) {
                    tile.choose_file(Some(i));
                }
                cx.notify();
            }),
        )
        .into_any_element()
    }

    fn patch_view(
        &self,
        find_input: Option<gpui::Entity<crate::views::line::Line>>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = &self.t;
        let out = card(t).flex().flex_col().flex_1().min_w_0().min_h_0().overflow_hidden();
        let Some(file) = self.selected_file() else { return out };
        let path = file
            .previous_filename
            .as_ref()
            .map_or_else(|| file.filename.clone(), |prev| format!("{prev} → {}", file.filename));
        let header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(pt(metrics::GRID))
            .p(pt(metrics::STACK))
            .child(press::truncated("patch-path", mono(t).flex_1().child(path.clone()), path))
            .child(small(t).text_color(t.ok).child(format!("+{}", file.additions)))
            .child(small(t).text_color(t.err).child(format!("−{}", file.deletions)))
            .child(self.action_control("diff-find", "Find", Action::PrDiffFind, None, cx))
            .child(self.action_control(
                "diff-copy",
                "Copy",
                Action::PrDiffCopy,
                self.line.is_none().then_some("Select a diff line first"),
                cx,
            ))
            .child(self.action_control(
                "file-comment",
                "Comment on file",
                Action::PrDiffFileComment,
                self.file_comment_reason().or(self.write_reason()),
                cx,
            ));
        let find_bar = find_input.map(|input| {
            let status = if self.find_query.trim().is_empty() {
                String::new()
            } else if self.find_matches.is_empty() {
                "No matches".into()
            } else {
                format!("{} of {}", self.find_at + 1, self.find_matches.len())
            };
            div()
                .flex()
                .items_center()
                .gap(pt(metrics::GRID))
                .px(pt(metrics::STACK))
                .py(pt(metrics::GRID))
                .bg(t.fill_faint)
                .child(div().flex_1().min_w_0().child(input))
                .children((!status.is_empty()).then(|| small(t).text_color(t.secondary).child(status)))
                .child(control(
                    t,
                    "close-find",
                    "Close",
                    false,
                    None,
                    Action::PrDiffCancelWrite,
                    cx.listener(|tile, _, window, cx| {
                        tile.find_open = false;
                        tile.find_query.clear();
                        tile.find_matches.clear();
                        tile.focus.focus(window, cx);
                        cx.notify();
                    }),
                ))
        });
        let expand = self.patch.large.then(|| {
            control(
                t,
                "load-large-patch",
                "Load large diff",
                false,
                self.editor_reason(),
                Action::PrDiffSelect,
                cx.listener(|tile, _, window, cx| {
                    tile.focus.focus(window, cx);
                    tile.area = Area::Patch;
                    if tile.expand_patch() {
                        cx.notify();
                    }
                }),
            )
        });
        let make_load_full = |cx: &mut Context<Self>| {
            let loading = self.is_loading_file(&file.filename);
            control(
                t,
                "load-full-file",
                if loading { "Loading file…" } else { "Load full file" },
                false,
                loading.then_some("Fetching file contents from GitHub").or(self.editor_reason()),
                Action::PrDiffSelect,
                cx.listener(|tile, _, window, cx| {
                    tile.focus.focus(window, cx);
                    tile.load_full_file(cx);
                }),
            )
        };
        let load_full_missing = (file.patch.is_none() && !self.patch.full_file).then(|| make_load_full(cx));
        let load_full_limited = (self.patch.limited && !self.patch.full_file).then(|| make_load_full(cx));
        let file_draft = self
            .draft
            .as_ref()
            .filter(|draft| matches!(&draft.kind, DraftKind::File { path, .. } if path == &file.filename));
        out.child(header)
            .child(separator(t))
            .children(find_bar)
            .children(
                file_draft.map(|draft| self.editor(draft, window, cx).mx(pt(metrics::STACK)).my(pt(metrics::GRID))),
            )
            .children(load_full_missing.map(|btn| {
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(pt(metrics::GRID))
                    .p(pt(metrics::STACK))
                    .child(small(t).child("Patch omitted by GitHub (large, renamed, or binary file)."))
                    .child(btn)
            }))
            .children(expand.map(|control| {
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(pt(metrics::GRID))
                    .p(pt(metrics::STACK))
                    .child(small(t).child("Preview of a large diff"))
                    .child(control)
            }))
            .children(load_full_limited.map(|btn| {
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(pt(metrics::GRID))
                    .p(pt(metrics::STACK))
                    .child(small(t).child("Only part of this diff is shown."))
                    .child(btn)
            }))
            .child(
                list(self.patch_list.clone(), cx.processor(|tile, i, window, cx| tile.patch_row(i, window, cx)))
                    .flex_1()
                    .min_h_0()
                    .bg(t.well),
            )
    }

    fn patch_row(&self, vis_i: usize, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let _frame = crate::guard::Render::begin();
        let count = self.visual_row_count();
        let pending_at = count + self.patch.unplaced.len();
        if vis_i >= pending_at {
            return column()
                .children(
                    (vis_i == pending_at)
                        .then(|| small(&self.t).p(pt(metrics::STACK)).child("File & unplaced pending comments")),
                )
                .child(self.pending_view(
                    self.patch.unplaced_pending[vis_i - pending_at],
                    self.patch.row_count() + self.patch.unplaced.len() + (vis_i - pending_at),
                    window,
                    cx,
                ))
                .into_any_element();
        }
        if vis_i >= count {
            return column()
                .children(
                    (vis_i == count)
                        .then(|| small(&self.t).p(pt(metrics::STACK)).child("File & unplaced review threads")),
                )
                .child(self.thread_view(
                    self.patch.unplaced[vis_i - count],
                    self.patch.row_count() + (vis_i - count),
                    window,
                    cx,
                ))
                .into_any_element();
        }
        let Some(rows) = &self.patch.rows else { return div().into_any_element() };
        let (primary_i, split_row) = if self.split_view {
            let Some(sr) = self.patch.split_rows.get(vis_i) else { return div().into_any_element() };
            (sr.primary_row(), Some(sr))
        } else {
            (vis_i, None)
        };
        if let Some(gap) = rows.gap(primary_i) {
            return self.gap_row(primary_i, gap, cx);
        }
        let is_selected = |r: usize| self.area == Area::Patch && (self.line == Some(r) || self.range_selects(r));
        let is_matched = |r: usize| self.find_matches.contains(&r);
        let selected = is_selected(primary_i);
        let commentable = rows.is_commentable(primary_i);
        let comment_button = commentable.then(|| self.line_comment_button(primary_i, selected, cx)).flatten();
        let row = if let Some(sr) = split_row {
            rows.render_split(&self.t, sr, is_selected, is_matched, comment_button)
        } else {
            rows.render(&self.t, primary_i, selected, is_matched(primary_i), comment_button)
        };
        let line = if rows.address(primary_i).is_some_and(|at| at.left.is_some() || at.right.is_some()) {
            press::pressable_fill(
                press::item_id("select-line", vis_i),
                div().group("diff-row").w_full().min_w_0().child(row),
                None,
                press::KeyRoute::Nav("Move through diff lines"),
                cx.listener(move |tile, ev: &ClickEvent, window, cx| {
                    if tile.focus_review_input(window, cx) {
                        return;
                    }
                    tile.focus.focus(window, cx);
                    if ev.modifiers().shift
                        && tile.area == Area::Patch
                        && let Some(anchor) = tile.range.or(tile.line)
                        && tile.range_endpoints(anchor, primary_i).is_some()
                    {
                        tile.range = Some(anchor);
                        tile.select_line(primary_i, None);
                        cx.notify();
                        return;
                    }
                    tile.area = Area::Patch;
                    tile.clear_range();
                    tile.select_line(primary_i, None);
                    if ev.click_count() >= 2
                        && commentable
                        && tile.line_reason().is_none()
                        && tile.write_reason().is_none()
                    {
                        tile.action(Action::PrDiffComment, window, cx);
                        return;
                    }
                    cx.notify();
                }),
            )
            .into_any_element()
        } else {
            row
        };
        let mut attached_rows = Vec::with_capacity(2);
        if let Some(SplitRow::Pair { left: Some(l), right: Some(r) }) = split_row {
            attached_rows.push(*l);
            attached_rows.push(*r);
        } else {
            attached_rows.push(primary_i);
        }
        let mut thread_views = Vec::new();
        let mut pending_views = Vec::new();
        for &r in &attached_rows {
            if let Some(indices) = self.patch.inline.get(&r) {
                for &thread in indices {
                    thread_views.push(self.thread_view(thread, r, window, cx));
                }
            }
            if let Some(indices) = self.patch.pending.get(&r) {
                for &pending in indices {
                    pending_views.push(self.pending_view(pending, r, window, cx));
                }
            }
        }
        column()
            .child(line)
            .children(
                self.draft
                    .as_ref()
                    .filter(|draft| matches!(draft.kind, DraftKind::Line { row, .. } if attached_rows.contains(&row)))
                    .map(|draft| self.editor(draft, window, cx).mx(pt(metrics::STACK)).my(pt(metrics::GRID))),
            )
            .children(thread_views)
            .children(pending_views)
            .into_any_element()
    }

    fn line_comment_button(&self, row: usize, selected: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = &self.t;
        let id = press::item_id("gutter-comment", row);
        if self.scope != Scope::Whole {
            if !selected {
                return None;
            }
            let badge =
                div().flex().items_center().justify_center().size(pt(18.0)).rounded(pt(metrics::RADIUS)).child(icon(
                    Icon::Plus,
                    ty::SUBHEADLINE,
                    t.tertiary,
                ));
            return Some(
                press::tip(press::disabled(t, id, badge), "Line comments are only available in Whole PR")
                    .into_any_element(),
            );
        }
        if self.draft.is_some() || self.writing {
            return None;
        }
        let badge = div()
            .flex()
            .items_center()
            .justify_center()
            .size(pt(18.0))
            .rounded(pt(metrics::RADIUS))
            .bg(t.accent)
            .opacity(if selected { 1.0 } else { 0.0 })
            .group_hover("diff-row", |s| s.opacity(1.0))
            .child(icon(Icon::Plus, ty::SUBHEADLINE, t.on_selection));
        Some(
            press::pressable_fill(
                id,
                badge,
                None,
                press::KeyRoute::Bind(Action::PrDiffComment.bind()),
                cx.listener(move |tile, _, window, cx| {
                    cx.stop_propagation();
                    if tile.focus_review_input(window, cx) {
                        return;
                    }
                    tile.focus.focus(window, cx);
                    tile.area = Area::Patch;
                    if !tile.range_selects(row) {
                        tile.clear_range();
                        tile.select_line(row, None);
                    }
                    tile.action(Action::PrDiffComment, window, cx);
                }),
            )
            .into_any_element(),
        )
    }

    fn gap_row(&self, row: usize, gap: &GapInfo, cx: &mut Context<Self>) -> AnyElement {
        let t = &self.t;
        let loading = self.selected_file().is_some_and(|f| self.is_loading_file(&f.filename));
        let gap_id = gap.id;
        let expand_btn = |suffix: &'static str, label: String, dir: ExpandDir| -> AnyElement {
            let id = press::child_id(press::item_id("expand-gap", row), suffix);
            let reason = self.editor_reason().or(loading.then_some("Loading context…"));
            let el = small(t)
                .px(pt(metrics::GRID))
                .py(pt(2.0))
                .rounded(pt(metrics::RADIUS))
                .bg(t.fill)
                .text_color(t.label)
                .child(label);
            match reason {
                Some(reason) => press::tip(press::disabled(t, id, el), reason).into_any_element(),
                None => press::pressable_fill(
                    id,
                    el,
                    Some(t.selection),
                    press::KeyRoute::Nav("Expand hidden diff context"),
                    cx.listener(move |tile, _, window, cx| {
                        tile.focus.focus(window, cx);
                        tile.expand_gap(gap_id, dir, cx);
                    }),
                )
                .into_any_element(),
            }
        };
        let mut controls = div().flex().flex_wrap().items_center().gap(pt(metrics::GRID)).flex_none();
        if loading {
            controls = controls.child(small(t).text_color(t.tertiary).child("Loading context…"));
        } else if let Some(n) = gap.hidden
            && n <= EXPAND_STEP
        {
            controls = controls.child(expand_btn(
                "all",
                format!("Show {}", copy::count(n, "hidden line", "hidden lines")),
                ExpandDir::All,
            ));
        } else {
            if gap.can_down {
                controls = controls.child(expand_btn("down", format!("↓ Expand {EXPAND_STEP}"), ExpandDir::Down));
            }
            if gap.can_up {
                controls = controls.child(expand_btn("up", format!("↑ Expand {EXPAND_STEP}"), ExpandDir::Up));
            }
            if let Some(n) = gap.hidden {
                controls = controls.child(expand_btn(
                    "all",
                    format!("Show all {}", copy::count(n, "line", "lines")),
                    ExpandDir::All,
                ));
            }
        }
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(pt(metrics::STACK))
            .w_full()
            .min_w_0()
            .bg(t.fill_faint)
            .border_y_1()
            .border_color(t.separator)
            .px(pt(metrics::STACK))
            .py(pt(metrics::GRID / 2.0))
            .child(controls)
            .children(gap.header.as_ref().map(|h| mono(t).flex_1().min_w_0().text_color(t.tertiary).child(h.clone())))
            .into_any_element()
    }

    fn thread_view(&self, i: usize, row: usize, window: &Window, cx: &mut Context<Self>) -> Div {
        let t = &self.t;
        let thread = &self.detail.threads[i];
        let status = if thread.is_outdated {
            "Outdated"
        } else if thread.is_resolved {
            "Resolved"
        } else {
            "Open"
        };
        let side = match thread.side {
            DiffSide::Left => "left",
            DiffSide::Right => "right",
        };
        let at = thread_line(thread).map_or_else(
            || "No line".into(),
            |line| {
                let label = if thread.is_outdated { "previous line" } else { "line" };
                format!("{side} {label} {line}")
            },
        );
        let author = thread.comments.first().map_or("Review thread", |c| c.author.as_str());
        let folded = self.folded.contains(&i);
        let picked = self.area == Area::Patch && self.thread == Some(i);
        let header = div()
            .flex()
            .items_center()
            .gap(pt(metrics::GRID))
            .min_w_0()
            .child(small(t).child(if folded { "▸" } else { "▾" }))
            .child(ui(t).flex_1().child(format!("{author} · {at}")))
            .child(small(t).child(status));
        card(t)
            .flex()
            .flex_col()
            .mx(pt(metrics::STACK))
            .my(pt(metrics::GRID))
            .p(pt(metrics::STACK))
            .gap(pt(metrics::GRID))
            .when(picked, |d| d.border_color(t.accent))
            .child(press::pressable_fill(
                press::item_id("inline-thread", i),
                header,
                None,
                press::KeyRoute::Bind(Action::PrDiffFold.bind()),
                cx.listener(move |tile, _, window, cx| {
                    if tile.focus_review_input(window, cx) {
                        return;
                    }
                    tile.focus.focus(window, cx);
                    tile.area = Area::Patch;
                    tile.clear_range();
                    tile.select_line(row, Some(i));
                    tile.fold_selected();
                    cx.notify();
                }),
            ))
            .children((!folded).then(|| {
                column()
                    .gap(pt(metrics::GRID))
                    .children(thread.comments.iter().map(|c| {
                        column().child(small(t).child(c.author.clone())).child(render_comment_body(t, &c.body))
                    }))
                    .children(
                        (thread.omitted_comments > 0)
                            .then(|| small(t).child(format!("{} more comments on GitHub", thread.omitted_comments))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(pt(metrics::GRID))
                            .child(self.inline_action(
                                "review-reply",
                                "Reply",
                                Action::PrDiffReply,
                                (row, false, i),
                                cx,
                            ))
                            .child(self.inline_action(
                                "review-resolve",
                                if thread.is_resolved { "Reopen" } else { "Resolve" },
                                Action::PrDiffResolve,
                                (row, false, i),
                                cx,
                            )),
                    )
                    .children(
                        self.draft
                            .as_ref()
                            .filter(
                                |draft| matches!(&draft.kind, DraftKind::Reply { thread: id, .. } if id == &thread.id),
                            )
                            .map(|draft| self.editor(draft, window, cx)),
                    )
            }))
    }

    fn pending_view(&self, i: usize, row: usize, window: &Window, cx: &mut Context<Self>) -> Div {
        let t = &self.t;
        let comment = &self.pending_comments()[i];
        let at = &comment.anchor;
        let location = if at.line == 0 {
            "Pending · file comment".to_string()
        } else {
            let side = match at.side {
                DiffSide::Left => "left",
                DiffSide::Right => "right",
            };
            let lines = at
                .start
                .as_ref()
                .map_or_else(|| format!("line {}", at.line), |(start, _)| format!("lines {start}–{}", at.line));
            format!("Pending · {side} {lines}")
        };
        let editing = self
            .draft
            .as_ref()
            .filter(|draft| matches!(&draft.kind, DraftKind::EditPending { id, .. } if id == &comment.id));
        if let Some(draft) = editing {
            return card(t)
                .flex()
                .flex_col()
                .mx(pt(metrics::STACK))
                .my(pt(metrics::GRID))
                .p(pt(metrics::STACK))
                .child(self.editor(draft, window, cx));
        }
        card(t)
            .flex()
            .flex_col()
            .mx(pt(metrics::STACK))
            .my(pt(metrics::GRID))
            .p(pt(metrics::STACK))
            .gap(pt(metrics::GRID))
            .when(self.pending_selected == Some(i), |d| d.border_color(t.accent))
            .child(small(t).child(location))
            .child(render_comment_body(t, &comment.body))
            .child(
                div()
                    .flex()
                    .gap(pt(metrics::GRID))
                    .child(self.inline_action(
                        "review-pending-edit",
                        "Edit",
                        Action::PrDiffEditComment,
                        (row, true, i),
                        cx,
                    ))
                    .child(self.inline_action(
                        "review-pending-delete",
                        "Delete",
                        Action::PrDiffDeleteComment,
                        (row, true, i),
                        cx,
                    )),
            )
    }

    fn inline_action(
        &self,
        id: &'static str,
        label: &'static str,
        action: Action,
        entry: (usize, bool, usize),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        buttons::list_control(
            &self.t,
            label,
            false,
            |d| d.flex_none(),
            |el| {
                let id = (id, entry.2);
                if let Some(reason) = self.write_reason().or(self.editor_reason()) {
                    press::tip(press::disabled(&self.t, id, el), reason).into_any_element()
                } else {
                    press::pressable_fill(
                        id,
                        el,
                        None,
                        press::KeyRoute::Bind(action.bind()),
                        cx.listener(move |tile, _, window, cx| {
                            tile.focus.focus(window, cx);
                            tile.select_thread_entry(entry);
                            tile.action(action, window, cx);
                        }),
                    )
                    .into_any_element()
                }
            },
        )
    }
}

impl Render for PrDiff {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .track_focus(&self.focus)
            .child(Pane::element(&self.pane, StyleRefinement::default().w_full().h_full()))
    }
}
