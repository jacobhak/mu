use super::{Area, PrDiff, Scope, received, side_line};
use crate::pr_act::{self, Reply, ReviewWrite};
use crate::ux::{self, Confirmed, Outcome, Refusal};
use crate::views::composer::input::{self, Input};
use gpui::{App, Context, EventEmitter, FocusHandle, Window};
use mu_front::keymap::Action;
use mu_front::text::diffview::Address;
use mu_github::{DiffSide, PendingComment, PrDetail, ReviewEvent, ReviewLine};

pub(crate) struct ReviewUpdated(pub(crate) PrDetail);
impl EventEmitter<ReviewUpdated> for PrDiff {}

pub(super) enum DraftKind {
    Line { anchor: ReviewLine, row: usize, single: bool },
    File { path: String, single: bool },
    EditPending { id: String, row: usize },
    Reply { thread: String, row: usize, author: String },
    Submit(ReviewEvent),
}

impl DraftKind {
    pub(super) fn row(&self) -> Option<usize> {
        match self {
            Self::Line { row, .. } | Self::Reply { row, .. } | Self::EditPending { row, .. } => Some(*row),
            Self::File { .. } | Self::Submit(_) => None,
        }
    }
}

pub(super) struct Draft {
    pub(super) kind: DraftKind,
    pub(super) body: Input,
    pub(super) controls: FocusHandle,
    pub(super) control_at: usize,
}

fn event_reason(own_pr: bool, writing: bool, event: &ReviewEvent) -> Option<&'static str> {
    if own_pr && !matches!(event, ReviewEvent::Comment) {
        Some("You can only leave a comment on your own pull request")
    } else {
        writing.then_some("A GitHub write is in progress")
    }
}

impl PrDiff {
    pub(crate) fn writing_focused(&self, window: &Window, cx: &App) -> bool {
        self.draft.as_ref().is_some_and(|d| d.body.focused(window, cx) || d.controls.is_focused(window))
            || self.filter_input.as_ref().is_some_and(|line| line.read(cx).focused(window, cx))
            || self.find_input.as_ref().is_some_and(|line| line.read(cx).focused(window, cx))
    }

    pub(crate) fn focus_review_input(&self, window: &mut Window, cx: &mut App) -> bool {
        let Some(draft) = &self.draft else { return false };
        if !self.writing_focused(window, cx) {
            draft.body.focus(window, cx);
        }
        true
    }

    pub(super) fn pending_comments(&self) -> &[PendingComment] {
        self.detail.pending_review.as_ref().map_or(&[], |review| review.comments.as_slice())
    }

    pub(super) fn clear_range(&mut self) -> bool {
        self.range_mode = false;
        self.range.take().is_some()
    }

    pub(super) fn is_commentable(&self, row: usize) -> bool {
        self.patch.rows.as_ref().is_some_and(|rows| rows.is_commentable(row))
    }

    pub(super) fn line_reason(&self) -> Option<&'static str> {
        if self.scope != Scope::Whole {
            Some("Line comments are only available in Whole PR")
        } else if self.area != Area::Patch || self.line.is_none_or(|row| self.address(row).is_none()) {
            Some("Select a numbered diff line first")
        } else if self.line.is_some_and(|row| !self.is_commentable(row)) {
            Some("Line comments are only available on lines in the diff")
        } else {
            None
        }
    }

    fn address(&self, row: usize) -> Option<Address> {
        self.patch.rows.as_ref()?.address(row).filter(|at| at.left.is_some() || at.right.is_some())
    }

    pub(super) fn range_endpoints(&self, start: usize, end: usize) -> Option<(DiffSide, u32, u32)> {
        let (lo, hi) = (start.min(end), start.max(end));
        if !self.is_commentable(lo) || !self.is_commentable(hi) {
            return None;
        }
        let a = self.address(lo)?;
        let b = self.address(hi)?;
        [DiffSide::Right, DiffSide::Left].into_iter().find_map(|side| {
            let first = side_line(a, &side)?;
            let last = side_line(b, &side)?;
            if first > u32::MAX as usize || last > u32::MAX as usize {
                return None;
            }
            let (first, last) = (first as u32, last as u32);
            Some((side, first, last))
        })
    }

    pub(super) fn line_anchor(&self) -> Outcome<ReviewLine> {
        if let Some(reason) = self.line_reason() {
            return Err(Refusal::new(reason));
        }
        let (Some(row), Some(file)) = (self.line, self.selected_file()) else {
            return Err(Refusal::new("Select a numbered diff line first"));
        };
        let (side, first, line) = self
            .range_endpoints(self.range.unwrap_or(row), row)
            .ok_or_else(|| Refusal::new("Select a range on one side of a single hunk"))?;
        Ok(ReviewLine { path: file.filename.clone(), line, side, start: (first != line).then_some((first, side)) })
    }

    pub(super) fn extend_range(&mut self, forward: bool) -> Outcome {
        if let Some(reason) = self.line_reason() {
            return Err(Refusal::new(reason));
        }
        let row = self.line.expect("line_reason requires a line");
        let start = *self.range.get_or_insert(row);
        // Skip opposite-side lines, but stop at non-numbered rows so a range never crosses a hunk break.
        let mut candidate = row;
        while let Some(next) = if forward { candidate.checked_add(1) } else { candidate.checked_sub(1) } {
            if self.address(next).is_none() || !self.is_commentable(next) {
                break;
            }
            if self.range_endpoints(start, next).is_some() {
                self.select_line(next, None);
                break;
            }
            candidate = next;
        }
        Ok(())
    }

    pub(super) fn range_selects(&self, row: usize) -> bool {
        self.range.zip(self.line).is_some_and(|(start, end)| {
            (start.min(end)..=start.max(end)).contains(&row)
                && self
                    .range_endpoints(start, end)
                    .is_some_and(|(side, _, _)| self.address(row).and_then(|at| side_line(at, &side)).is_some())
        })
    }

    pub(super) fn write_reason(&self) -> Option<&'static str> {
        if self.writing { Some("A GitHub write is in progress") } else { None }
    }

    pub(super) fn event_reason(&self, event: &ReviewEvent) -> Option<&'static str> {
        event_reason(self.detail.viewer_is_author, self.writing, event)
    }

    pub(super) fn selected_thread(&self) -> Option<usize> {
        if self.area != Area::Patch || self.pending_selected.is_some() {
            return None;
        }
        self.thread.or_else(|| self.patch.inline.get(&self.line?)?.first().copied())
    }

    fn selected_pending(&self) -> Option<usize> {
        if self.area != Area::Patch || self.thread.is_some() {
            return None;
        }
        self.pending_selected.or_else(|| self.patch.pending.get(&self.line?)?.first().copied())
    }

    pub(super) fn open_draft(&mut self, kind: DraftKind, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        self.idle_editor()?;
        input::sync_theme(&self.t, cx);
        super::form::install_keys(cx);
        let body = Input::new(window, cx);
        body.set_placeholder(
            match kind {
                DraftKind::Line { .. } => "Write a comment",
                DraftKind::File { .. } => "Write a comment on this file",
                DraftKind::EditPending { .. } => "Edit pending comment",
                DraftKind::Reply { .. } => "Write a reply",
                DraftKind::Submit(_) => "Add a summary",
            },
            window,
            cx,
        );
        body.focus(window, cx);
        if let Some(row) = kind.row() {
            let vis = self.visual_index_for_row(row);
            self.patch_list.remeasure_items(vis..vis + 1);
            super::reveal(&self.patch_list, vis);
        }
        self.draft = Some(Draft { kind, body, controls: cx.focus_handle(), control_at: 0 });
        self.write_error = None;
        cx.notify();
        Ok(())
    }

    fn close_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.writing_focused(window, cx);
        if let Some(draft) = self.draft.take() {
            if let Some(row) = draft.kind.row() {
                let vis = self.visual_index_for_row(row);
                self.patch_list.remeasure_items(vis..vis + 1);
            }
            if focused {
                self.focus.focus(window, cx);
            }
        }
        self.write_error = None;
    }

    fn send_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        let draft = self.draft.as_mut().ok_or_else(|| Refusal::new("No review editor is open"))?;
        if draft.body.composing(window, cx) {
            return Ok(());
        }
        let text = draft.body.text(cx);
        let body = text.trim().to_owned();
        let request = match &draft.kind {
            DraftKind::Line { anchor, single, .. } if !body.is_empty() => ReviewWrite::Line {
                anchor: anchor.clone(),
                body,
                head: self.detail.summary.head_sha.clone(),
                pending: !*single,
            },
            DraftKind::File { path, single } if !body.is_empty() => ReviewWrite::File {
                path: path.clone(),
                body,
                head: self.detail.summary.head_sha.clone(),
                pending: !*single,
            },
            DraftKind::EditPending { id, .. } if !body.is_empty() => ReviewWrite::EditPending { id: id.clone(), body },
            DraftKind::Reply { thread, .. } if !body.is_empty() => ReviewWrite::Reply { thread: thread.clone(), body },
            DraftKind::Line { .. }
            | DraftKind::File { .. }
            | DraftKind::EditPending { .. }
            | DraftKind::Reply { .. } => return Err(Refusal::new("Write a comment first")),
            DraftKind::Submit(event) => {
                if let Some(reason) = event_reason(self.detail.viewer_is_author, self.writing, event) {
                    return Err(Refusal::new(reason));
                }
                if matches!(event, ReviewEvent::RequestChanges) && body.is_empty() {
                    return Err(Refusal::new("Add a summary explaining the requested changes"));
                }
                if matches!(event, ReviewEvent::Comment) && self.detail.pending_review.is_none() && body.is_empty() {
                    return Err(Refusal::new("Add a summary or a line comment first"));
                }
                ReviewWrite::Submit { event: *event, body }
            }
        };
        self.send_review(request, window, cx)
    }

    pub(super) fn review_action(
        &mut self,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Outcome> {
        use Action::*;
        Some(match action {
            PrDiffComment => self.line_anchor().and_then(|anchor| {
                self.open_draft(
                    DraftKind::Line { anchor, row: self.line.expect("anchor needs a line"), single: false },
                    window,
                    cx,
                )
            }),
            PrDiffFileComment => self.open_file_comment(window, cx),
            PrDiffEditComment => self.open_edit_pending(window, cx),
            PrDiffRange | PrDiffRangeUp | PrDiffRangeDown if self.draft.is_some() => {
                Err(Refusal::new("Finish or cancel the current editor first"))
            }
            PrDiffRange if self.range_mode => {
                self.clear_range();
                Ok(())
            }
            PrDiffRange => match self.line_reason() {
                Some(reason) => Err(Refusal::new(reason)),
                None => {
                    self.range = self.line;
                    self.range_mode = true;
                    Ok(())
                }
            },
            PrDiffRangeUp | PrDiffRangeDown => self.extend_range(action == PrDiffRangeDown),
            PrDiffReply => self.open_reply(window, cx),
            PrDiffResolve => self.resolve_thread(window, cx),
            PrDiffReview => self.open_draft(DraftKind::Submit(ReviewEvent::Comment), window, cx),
            PrDiffApprove => self.select_event(ReviewEvent::Approve, window, cx),
            PrDiffRequestChanges => self.select_event(ReviewEvent::RequestChanges, window, cx),
            PrDiffReviewComment => self.select_event(ReviewEvent::Comment, window, cx),
            PrDiffDiscard => self.confirm_discard(window, cx),
            PrDiffDeleteComment => self.confirm_delete(window, cx),
            PrDiffWrite => self.send_draft(window, cx),
            PrDiffCancelWrite if self.draft.is_some() => match self.write_reason() {
                Some(reason) => Err(Refusal::new(reason)),
                None => {
                    self.close_draft(window, cx);
                    Ok(())
                }
            },
            PrDiffCancelWrite if self.find_open => {
                self.find_open = false;
                self.find_query.clear();
                self.find_matches.clear();
                self.focus.focus(window, cx);
                Ok(())
            }
            PrDiffCancelWrite if self.filter_input.as_ref().is_some_and(|l| l.read(cx).focused(window, cx)) => {
                self.focus.focus(window, cx);
                Ok(())
            }
            PrDiffCancelWrite if self.clear_range() => Ok(()),
            PrDiffCancelWrite => Err(Refusal::new("No review editor is open")),
            _ => return None,
        })
    }

    fn select_event(&mut self, event: ReviewEvent, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        if let Some(reason) = self.event_reason(&event) {
            return Err(Refusal::new(reason));
        }
        if let Some(Draft { kind: DraftKind::Submit(selected), .. }) = &mut self.draft {
            *selected = event;
            self.write_error = None;
            Ok(())
        } else {
            self.open_draft(DraftKind::Submit(event), window, cx)
        }
    }

    pub(super) fn file_comment_reason(&self) -> Option<&'static str> {
        if self.scope != Scope::Whole {
            Some("File comments are only available in Whole PR")
        } else if self.selected_file().is_none() {
            Some("Select a file first")
        } else {
            None
        }
    }

    fn open_file_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        if let Some(reason) = self.file_comment_reason() {
            return Err(Refusal::new(reason));
        }
        let path = self.selected_file().expect("checked above").filename.clone();
        self.open_draft(DraftKind::File { path, single: false }, window, cx)
    }

    fn open_edit_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        let i = self.selected_pending().ok_or_else(|| Refusal::new("Select a pending comment first"))?;
        let comment = &self.pending_comments()[i];
        let id = comment.id.clone();
        let existing = comment.body.clone();
        let row = self.line.unwrap_or(0);
        self.open_draft(DraftKind::EditPending { id, row }, window, cx)?;
        if let Some(draft) = &self.draft {
            draft.body.set_text(&existing, window, cx);
        }
        Ok(())
    }

    pub(super) fn toggle_draft_single(&mut self, cx: &mut Context<Self>) {
        if let Some(draft) = &mut self.draft {
            match &mut draft.kind {
                DraftKind::Line { single, .. } | DraftKind::File { single, .. } => {
                    *single = !*single;
                    cx.notify();
                }
                _ => {}
            }
        }
    }

    pub(super) fn insert_suggestion(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rows) = &self.patch.rows else { return };
        let Some(draft) = &self.draft else { return };
        let DraftKind::Line { row, .. } = &draft.kind else { return };
        let (lo, hi) = match self.range {
            Some(start) => (start.min(*row), start.max(*row)),
            None => (*row, *row),
        };
        let code: Vec<String> = (lo..=hi).filter_map(|r| rows.code_text(r)).collect();
        let mut current = draft.body.text(cx);
        if !current.is_empty() && !current.ends_with('\n') {
            current.push('\n');
        }
        current.push_str("```suggestion\n");
        current.push_str(&code.join("\n"));
        current.push_str("\n```\n");
        draft.body.set_text(&current, window, cx);
        draft.body.focus(window, cx);
        cx.notify();
    }

    fn open_reply(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        let i = self.selected_thread().ok_or_else(|| Refusal::new("Select a review thread first"))?;
        let row = self.line.expect("a selected thread has a row");
        let thread = &self.detail.threads[i];
        let author = thread.comments.first().map_or(String::new(), |comment| comment.author.clone());
        let kind = DraftKind::Reply { thread: thread.id.clone(), row, author };
        self.open_draft(kind, window, cx)?;
        self.thread = Some(i);
        self.folded.remove(&i);
        Ok(())
    }

    fn idle_editor(&self) -> Outcome {
        if let Some(reason) = self.write_reason() {
            Err(Refusal::new(reason))
        } else if self.draft.is_some() {
            Err(Refusal::new("Finish or cancel the current editor first"))
        } else {
            Ok(())
        }
    }

    fn resolve_thread(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        self.idle_editor()?;
        let i = self.selected_thread().ok_or_else(|| Refusal::new("Select a review thread first"))?;
        let thread = &self.detail.threads[i];
        self.send_review(ReviewWrite::toggle_resolution(thread), window, cx)
    }

    fn confirm_discard(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        self.idle_editor()?;
        let id = self
            .detail
            .pending_review
            .as_ref()
            .map(|review| review.id.clone())
            .ok_or_else(|| Refusal::new("There is no pending review"))?;
        let alert = ux::Alert::new(
            "Discard pending review?",
            "GitHub will delete all comments in this pending review.",
            "Discard Review",
        );
        ux::confirm(window, cx, alert, move |tile, yes, window, cx| tile.discard_pending(id, yes, window, cx));
        Ok(())
    }

    fn discard_pending(&mut self, id: String, yes: Confirmed, window: &mut Window, cx: &mut Context<Self>) {
        if self.idle_editor().is_ok() && self.detail.pending_review.as_ref().is_some_and(|review| review.id == id) {
            let reply = pr_act::discard_review(&self.service, self.repo.clone(), self.detail.summary.number, id, yes);
            self.await_review(reply, window, cx);
        }
    }

    fn confirm_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        self.idle_editor()?;
        let id = self
            .selected_pending()
            .and_then(|i| self.pending_comments().get(i))
            .map(|c| c.id.clone())
            .ok_or_else(|| Refusal::new("Select a pending comment first"))?;
        let alert = ux::Alert::new(
            "Delete pending comment?",
            "This comment will be removed from your pending review.",
            "Delete Comment",
        );
        ux::confirm(window, cx, alert, move |tile, yes, window, cx| tile.delete_pending(id, yes, window, cx));
        Ok(())
    }

    fn delete_pending(&mut self, id: String, yes: Confirmed, window: &mut Window, cx: &mut Context<Self>) {
        if self.idle_editor().is_ok() && self.pending_comments().iter().any(|comment| comment.id == id) {
            let reply =
                pr_act::delete_review_comment(&self.service, self.repo.clone(), self.detail.summary.number, id, yes);
            self.await_review(reply, window, cx);
        }
    }

    fn send_review(&mut self, request: ReviewWrite, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        if let Some(reason) = self.write_reason() {
            return Err(Refusal::new(reason));
        }
        let reply = pr_act::review_write(&self.service, self.repo.clone(), self.detail.summary.number, request);
        self.await_review(reply, window, cx);
        Ok(())
    }

    fn await_review(&mut self, reply: Reply<PrDetail>, window: &mut Window, cx: &mut Context<Self>) {
        self.writing = true;
        self.write_error = None;
        self._write = Some(cx.spawn_in(window, async move |this, cx| {
            let result = received(reply).await;
            ux::gone::update_in(&this, cx, move |tile, window, cx| {
                tile.writing = false;
                match result {
                    Ok(detail) => {
                        tile.close_draft(window, cx);
                        tile.apply_review(detail, cx);
                    }
                    Err(note) => tile.write_error = Some(note),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn apply_review(&mut self, detail: PrDetail, cx: &mut Context<Self>) {
        let head_changed = self.detail.summary.head_sha != detail.summary.head_sha;
        let base_changed = self.detail.last_review_commit != detail.last_review_commit;
        let old_line = self.line;
        let old_thread = self.thread.map(|i| self.detail.threads[i].id.clone());
        let old_folded = self
            .detail
            .threads
            .iter()
            .enumerate()
            .map(|(i, thread)| (thread.id.as_str(), (self.folded.contains(&i), thread.is_resolved)))
            .collect::<std::collections::HashMap<_, _>>();
        self.folded = detail
            .threads
            .iter()
            .enumerate()
            .filter_map(|(i, thread)| {
                let folded = match old_folded.get(thread.id.as_str()) {
                    Some(&(folded, resolved)) if resolved == thread.is_resolved => folded,
                    _ => thread.is_resolved || thread.is_outdated,
                };
                folded.then_some(i)
            })
            .collect();
        self.commit = self
            .detail
            .commits
            .get(self.commit)
            .and_then(|old| detail.commits.iter().position(|c| c.sha == old.sha))
            .unwrap_or_else(|| detail.commits.len().saturating_sub(1));
        self.detail = detail;
        cx.emit(ReviewUpdated(self.detail.clone()));
        if self.scope_reason(self.scope).is_some() {
            self.select_scope(Scope::Whole, cx);
        } else if head_changed || (base_changed && self.scope == Scope::SinceReview) {
            self.load_files(cx);
        } else {
            self.rebuild_patch();
            if let Some((row, i)) = old_thread
                .as_ref()
                .and_then(|id| self.patch.threads.iter().find(|&&(_, i)| self.detail.threads[i].id == *id).copied())
            {
                self.select_line(row, Some(i));
            } else if let Some(row) = old_line.filter(|&row| self.address(row).is_some()) {
                self.select_line(row, None);
            }
        }
    }
}
