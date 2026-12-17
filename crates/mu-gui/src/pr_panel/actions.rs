use super::edit::{EditEvent, EditForm};
use super::*;
use crate::views::{
    composer::input::Input,
    line::Line,
    pr_panel::{MergeView, ReviewTextView},
};
use gpui::{App, Entity, FocusHandle, Global, Subscription};
use mu_front::composer::Field;
use mu_github::{AutoMerge, Mergeable, PrEdit, Review, ReviewVerdict, Thread};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Methods(HashMap<Repo, MergeMethod>);

impl Global for Methods {}

#[derive(Default)]
pub(super) struct State {
    menu: bool,
    delete: Option<bool>,
    fields: Option<(MergeMethod, Entity<Line>, Input)>,
    pub(super) editor: Option<Entity<EditForm>>,
    edit_focus: Option<FocusHandle>,
    merge_focus: Option<FocusHandle>,
    _edit: Option<Subscription>,
    review_text: Option<ReviewText>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ReviewTarget {
    Conversation,
    EditConversation(u64),
    Reply(String),
    Dismiss(u64),
}

struct ReviewText {
    target: ReviewTarget,
    input: Input,
    previous: Option<FocusHandle>,
}

pub(crate) fn dismissible(review: &Review) -> Option<u64> {
    (review.viewer_can_dismiss && review.verdict != ReviewVerdict::Dismissed).then_some(review.database_id).flatten()
}

pub(crate) fn unresolved(thread: &Thread) -> bool {
    !thread.is_resolved && !thread.comments.is_empty()
}

impl State {
    pub(super) fn reset(&mut self) {
        self.menu = false;
        self.delete = None;
        self.merge_focus = None;
        self.fields = None;
        self.editor = None;
        self.edit_focus = None;
        self._edit = None;
        self.review_text = None;
    }

    pub(super) fn sync(&mut self, old: Option<&PrDetail>, new: &PrDetail) {
        if old.is_some_and(|d| d.summary.head_sha != new.summary.head_sha || d.summary.state != new.summary.state) {
            self.fields = None;
            self.menu = false;
        }
    }

    pub(super) fn method(d: &PrDetail, cx: &App) -> Option<MergeMethod> {
        cx.try_global::<Methods>()
            .and_then(|methods| methods.0.get(&d.summary.repo))
            .copied()
            .filter(|m| d.allowed_merge_methods.contains(m))
            .or_else(|| d.default_merge_method())
    }

    pub(super) fn delete_after(&self, d: &PrDetail) -> bool {
        d.merge_options.head_in_same_repo
            && d.merge_options.head_exists
            && self.delete.unwrap_or(d.merge_options.delete_branch_on_merge)
    }

    pub(super) fn message(&self, d: &PrDetail, method: MergeMethod, cx: &App) -> (Option<String>, Option<String>) {
        if method == MergeMethod::Rebase {
            return (None, None);
        }
        let (title, body) = match &self.fields {
            Some((m, title, body)) if *m == method => (title.read(cx).text(cx), body.text(cx)),
            _ => d.merge_message(method),
        };
        (Some(title), Some(body))
    }

    pub(super) fn merge_focused(&self, window: &Window, cx: &App) -> bool {
        self.fields
            .as_ref()
            .is_some_and(|(_, title, body)| title.read(cx).focused(window, cx) || body.focused(window, cx))
    }

    pub(super) fn review_focused(&self, window: &Window, cx: &App) -> bool {
        self.review_text.as_ref().is_some_and(|text| text.input.focused(window, cx))
    }

    pub(super) fn review_view(&self) -> Option<ReviewTextView<'_>> {
        let text = self.review_text.as_ref()?;
        Some(ReviewTextView { target: &text.target, input: &text.input })
    }

    pub(super) fn view(&self, d: &PrDetail, cx: &App) -> MergeView<'_> {
        let method = Self::method(d, cx);
        MergeView {
            method,
            menu: self.menu,
            delete: self.delete_after(d),
            fields: self.fields.as_ref().filter(|(m, ..)| Some(*m) == method).map(|(_, title, body)| (title, body)),
        }
    }
}

impl PrPanel {
    pub(super) fn done_typing_merge(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(focus) = self.actions.merge_focus.take() {
            focus.focus(window, cx);
        }
    }

    pub(super) fn extra(&mut self, cmd: Command, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        let d = self.loaded_detail()?;
        let opt = &d.merge_options;
        let s = &d.summary;
        match cmd {
            Command::MergeOptions if s.state == PrState::Open && !opt.requires_queue => {
                self.actions.menu = !self.actions.menu;
            }
            Command::Method(method) if s.state == PrState::Open && !opt.requires_queue => {
                if !d.allowed_merge_methods.contains(&method) {
                    return Err(Refusal::new("That merge method is disabled in this repository"));
                }
                let repo = s.repo.clone();
                cx.update_global::<Methods, _>(|methods, _| {
                    methods.0.insert(repo, method);
                });
                cx.emit(PrEvent::MergeOptionsChanged);
                if self.actions.fields.as_ref().is_some_and(|(m, ..)| *m != method) {
                    self.actions.fields = None;
                }
                self.actions.menu = false;
            }
            Command::CommitTitle | Command::CommitMessage if s.state == PrState::Open && !opt.requires_queue => {
                let method = State::method(d, cx)
                    .filter(|m| *m != MergeMethod::Rebase)
                    .ok_or_else(|| Refusal::new("This merge method does not take a commit message"))?;
                if self.actions.fields.as_ref().is_none_or(|(m, ..)| *m != method) {
                    let (title, body) = d.merge_message(method);
                    let title = cx.new(|cx| Line::new(&self.t, "Commit title", &title, window, cx));
                    let mut input = Input::new(window, cx);
                    input.set_placeholder("Commit message", window, cx);
                    input.with_field(window, cx, |field| field.set(&body));
                    self.actions.fields = Some((method, title, input));
                }
                if let Some((_, title, message)) = &self.actions.fields {
                    if !self.actions.merge_focused(window, cx) {
                        self.actions.merge_focus = window.focused(cx);
                    }
                    if cmd == Command::CommitTitle {
                        title.read(cx).focus_handle(cx).focus(window, cx);
                    } else {
                        message.focus_handle(cx).focus(window, cx);
                    }
                }
            }
            Command::DeleteAfter
                if s.state == PrState::Open && !opt.requires_queue && opt.head_in_same_repo && opt.head_exists =>
            {
                self.actions.delete = Some(!self.actions.delete_after(d))
            }
            Command::AutoMerge if s.state == PrState::Open && (opt.allow_auto_merge || d.auto_merge.is_some()) => {
                return self.auto_merge(cx);
            }
            Command::UpdateBranch if s.state.is_live() && s.mergeable == Mergeable::Behind => {
                let (repo, n, sha) = (s.repo.clone(), s.number, s.head_sha.clone());
                return self.perform(
                    "updating the branch",
                    "Requested a branch update",
                    move |c| async move { c.update_branch(&repo, n, &sha).await },
                    cx,
                );
            }
            Command::Reopen if s.state == PrState::Closed => {
                let (repo, n) = (s.repo.clone(), s.number);
                return self.perform(
                    "reopening",
                    "Reopened the pull request",
                    move |c| async move { c.reopen(&repo, n).await },
                    cx,
                );
            }
            Command::Draft if s.state == PrState::Open => {
                let id = opt.node_id.clone();
                return self.perform(
                    "converting to draft",
                    "Converted to draft",
                    move |c| async move { c.convert_to_draft(&id).await },
                    cx,
                );
            }
            Command::DeleteBranch if !s.state.is_live() && opt.head_exists && opt.head_in_same_repo => {
                let (repo, branch, sha) = (s.repo.clone(), s.head_ref.clone(), s.head_sha.clone());
                let alert =
                    Alert::new(format!("Delete {branch}?"), "This removes the branch from GitHub.", "Delete Branch");
                ux::confirm(window, cx, alert, move |this, yes, _, cx| {
                    let done = this.delete_branch(repo, branch, sha, yes, cx);
                    this.refused(done, cx);
                });
            }
            Command::Edit => return self.open_editor(window, cx),
            _ => return Err(Refusal::new("That action is not available for this pull request")),
        }
        Ok(())
    }

    pub(super) fn review_command(&mut self, cmd: Command, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        match cmd {
            Command::Conversation => self.open_review_text(ReviewTarget::Conversation, window, cx),
            Command::Reply | Command::Resolve => {
                let Some(Item::Thread(id) | Item::MoreReplies(id)) = self.selected.clone() else {
                    return Err(Refusal::new("Select a review thread first"));
                };
                if cmd == Command::Reply {
                    self.open_review_text(ReviewTarget::Reply(id), window, cx)
                } else {
                    self.resolve_thread(&id, window, cx)
                }
            }
            Command::DismissReview => {
                let Some(Item::Review(id)) = self.selected else {
                    return Err(Refusal::new("Select a review you can dismiss first"));
                };
                self.open_review_text(ReviewTarget::Dismiss(id), window, cx)
            }
            Command::WriteReviewText => self.write_review_text(window, cx),
            Command::CancelReviewText => {
                self.leave_review_text(window, cx);
                Ok(())
            }
            Command::SendReview => self.send_review(cx),
            _ => unreachable!("not a review command"),
        }
    }

    pub(super) fn open_review_text(
        &mut self,
        target: ReviewTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Outcome {
        let detail = self.loaded_detail()?;
        let (hint, item) = match &target {
            ReviewTarget::Conversation => ("Write a comment", Item::Action(Command::Conversation)),
            ReviewTarget::EditConversation(id) => {
                let comment = detail
                    .comments
                    .iter()
                    .find(|c| c.database_id == Some(*id) && c.viewer_can_update)
                    .ok_or_else(|| Refusal::new("You cannot edit that comment"))?;
                ("Edit comment", Item::comment(comment))
            }
            ReviewTarget::Reply(id) => {
                Self::review_thread(detail, id)?;
                ("Write a reply", Item::Thread(id.clone()))
            }
            ReviewTarget::Dismiss(id) => {
                Self::check_dismiss(detail, *id)?;
                ("Why are you dismissing this review?", Item::Review(*id))
            }
        };
        if let Some(text) = &self.actions.review_text {
            if text.target != target {
                return Err(Refusal::new("Post or cancel the open review editor first"));
            }
            text.input.focus(window, cx);
        } else {
            crate::views::composer::input::sync_theme(&self.t, cx);
            let input = Input::new(window, cx);
            input.set_placeholder(hint, window, cx);
            let previous = window.focused(cx);
            input.focus(window, cx);
            self.actions.review_text = Some(ReviewText { target: target.clone(), input, previous });
        }
        if let ReviewTarget::Reply(id) = target {
            self.open_threads.insert(id);
        }
        self.selected = Some(item);
        self.reveal = true;
        Ok(())
    }

    fn leave_review_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.actions.review_text.take()
            && text.input.focused(window, cx)
            && let Some(previous) = text.previous
        {
            previous.focus(window, cx);
        }
    }

    fn review_thread<'a>(detail: &'a PrDetail, id: &str) -> Outcome<&'a Thread> {
        detail.threads.iter().find(|thread| thread.id == id).ok_or_else(|| Refusal::new("That thread is gone"))
    }

    fn check_dismiss(detail: &PrDetail, id: u64) -> Outcome {
        if detail.reviews.iter().any(|r| dismissible(r) == Some(id)) {
            Ok(())
        } else {
            Err(Refusal::new("You cannot dismiss that review"))
        }
    }

    pub(super) fn resolve_thread(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        let thread = Self::review_thread(self.loaded_detail()?, id)?;
        let (busy, success) = if !thread.is_resolved {
            ("resolving the thread", "Resolved the thread")
        } else {
            ("reopening the thread", "Reopened the thread")
        };
        self.review_write(pr_act::ReviewWrite::toggle_resolution(thread), busy, success, false, window, cx)
    }

    fn write_review_text(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        use pr_act::ReviewWrite;
        let text = self.actions.review_text.as_ref().ok_or_else(|| Refusal::new("There is no review editor open"))?;
        let body = text.input.text(cx);
        if body.trim().is_empty() {
            return Err(Refusal::new(match text.target {
                ReviewTarget::Conversation | ReviewTarget::EditConversation(_) => "Enter a comment",
                ReviewTarget::Reply(_) => "Enter a reply",
                ReviewTarget::Dismiss(_) => "Enter a reason for dismissing the review",
            }));
        }
        match &text.target {
            ReviewTarget::Conversation => self.review_write(
                ReviewWrite::Conversation(body),
                "posting the comment",
                "Posted the comment",
                true,
                window,
                cx,
            ),
            ReviewTarget::EditConversation(id) => self.review_write(
                ReviewWrite::EditConversation { id: *id, body },
                "updating the comment",
                "Updated the comment",
                true,
                window,
                cx,
            ),
            ReviewTarget::Reply(id) => {
                Self::review_thread(self.loaded_detail()?, id)?;
                self.review_write(
                    ReviewWrite::Reply { thread: id.clone(), body },
                    "posting the reply",
                    "Posted the reply",
                    true,
                    window,
                    cx,
                )
            }
            ReviewTarget::Dismiss(id) => {
                let id = *id;
                let detail = self.loaded_detail()?;
                Self::check_dismiss(detail, id)?;
                let followed = self.followed;
                let alert = Alert::new(
                    format!("Dismiss the review on #{}?", detail.summary.number),
                    "This removes the review’s effect on the pull request’s approval status.",
                    "Dismiss Review",
                );
                ux::confirm(window, cx, alert, move |this, yes, window, cx| {
                    let done = if this.followed == followed {
                        this.dismiss_review(id, body, yes, window, cx)
                    } else {
                        Err(Refusal::new("The panel is showing a different pull request"))
                    };
                    this.refused(done, cx);
                });
                Ok(())
            }
        }
    }

    pub(super) fn open_edit_comment(
        &mut self,
        id: u64,
        body: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Outcome {
        self.open_review_text(ReviewTarget::EditConversation(id), window, cx)?;
        if let Some(text) = &self.actions.review_text {
            text.input.set_text(body, window, cx);
        }
        Ok(())
    }

    pub(super) fn ask_delete_comment(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        let d = self.loaded_detail()?;
        if !d.comments.iter().any(|c| c.database_id == Some(id) && c.viewer_can_delete) {
            return Err(Refusal::new("You cannot delete that comment"));
        }
        let followed = self.followed;
        let alert = Alert::new(
            format!("Delete comment on #{}?", d.summary.number),
            "This deletes the conversation comment on GitHub.",
            "Delete Comment",
        );
        ux::confirm(window, cx, alert, move |this, yes, window, cx| {
            let done = if this.followed == followed {
                this.delete_comment(id, yes, window, cx)
            } else {
                Err(Refusal::new("The panel is showing a different pull request"))
            };
            this.refused(done, cx);
        });
        Ok(())
    }

    fn delete_comment(&mut self, id: u64, yes: Confirmed, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        if self.busy.is_some() {
            return Err(Refusal::new("Wait for the action that is running"));
        }
        let d = self.loaded_detail()?;
        let src = self.source.as_ref().ok_or_else(|| Refusal::new("There is no pull request"))?;
        let rx = pr_act::delete_conversation_comment(&src.service, d.summary.repo.clone(), d.summary.number, id, yes)
            .ok_or_else(|| Refusal::failed("GitHub cannot be reached: there is no token"))?;
        let followed = self.followed;
        self.busy = Some("deleting the comment");
        self.note = Some(Note::info("Deleting the comment…"));
        self._act = Some(cx.spawn_in(window, async move |this, cx| {
            let got = rx.await;
            ux::gone::update_in(&this, cx, |this, _, cx| {
                this.busy = None;
                if this.followed != followed {
                    cx.notify();
                    return;
                }
                this.note = Some(match got {
                    Ok(Ok(detail)) => {
                        this.generation += 1;
                        this._load = None;
                        this.loading = false;
                        this.failed = None;
                        this.set_detail(detail);
                        this.keep_selection();
                        cx.emit(PrEvent::MergeOptionsChanged);
                        Note::info("Deleted the comment")
                    }
                    Ok(Err(err)) => error_note(&err),
                    Err(gone) => unanswered(gone),
                });
                cx.notify();
            });
        }));
        Ok(())
    }

    fn dismiss_review(
        &mut self,
        review: u64,
        message: String,
        _: Confirmed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Outcome {
        Self::check_dismiss(self.loaded_detail()?, review)?;
        self.review_write(
            pr_act::ReviewWrite::Dismiss { review, message },
            "dismissing the review",
            "Dismissed the review",
            true,
            window,
            cx,
        )
    }

    fn review_write(
        &mut self,
        write: pr_act::ReviewWrite,
        busy: &'static str,
        success: &'static str,
        close_text: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Outcome {
        if self.busy.is_some() {
            return Err(Refusal::new("Wait for the action that is running"));
        }
        let d = self.loaded_detail()?;
        let src = self.source.as_ref().ok_or_else(|| Refusal::new("There is no pull request"))?;
        let rx = pr_act::review_write(&src.service, d.summary.repo.clone(), d.summary.number, write)
            .ok_or_else(|| Refusal::failed("GitHub cannot be reached: there is no token"))?;
        let followed = self.followed;
        self.busy = Some(busy);
        self.note = Some(Note::info(format!("{}…", copy::sentence(busy))));
        self._act = Some(cx.spawn_in(window, async move |this, cx| {
            let got = rx.await;
            ux::gone::update_in(&this, cx, |this, window, cx| {
                this.busy = None;
                if this.followed != followed {
                    cx.notify();
                    return;
                }
                this.note = Some(match got {
                    Ok(Ok(detail)) => {
                        // The service already reread after writing. A read begun before the write must not replace it.
                        this.generation += 1;
                        this._load = None;
                        this.loading = false;
                        this.failed = None;
                        this.set_detail(detail);
                        if close_text {
                            this.leave_review_text(window, cx);
                        }
                        this.keep_selection();
                        cx.emit(PrEvent::MergeOptionsChanged);
                        Note::info(success)
                    }
                    Ok(Err(err)) => error_note(&err),
                    Err(gone) => unanswered(gone),
                });
                cx.notify();
            });
        }));
        Ok(())
    }

    fn send_review(&self, cx: &mut Context<Self>) -> Outcome {
        let d = self.loaded_detail()?;
        let mut threads = d.threads.iter().filter(|thread| unresolved(thread)).peekable();
        if threads.peek().is_none() {
            return Err(Refusal::new("No unresolved review threads are loaded"));
        }
        use std::fmt::Write as _;
        let mut prompt = format!(
            "Please address the unresolved review threads on pull request #{} ({}):\n{}",
            d.summary.number, d.summary.title, d.summary.url,
        );
        for thread in threads {
            let location = thread
                .line
                .or(thread.original_line)
                .map_or_else(|| thread.path.clone(), |line| format!("{}:{line}", thread.path));
            let outdated = if thread.is_outdated { " (outdated)" } else { "" };
            write!(prompt, "\n\nReview thread on {location}{outdated}:").expect("writing to a string");
            for comment in &thread.comments {
                write!(prompt, "\n\n{}:\n\n{}", comment.author, comment.body).expect("writing to a string");
            }
            if thread.omitted_comments > 0 {
                prompt.push_str("\n\nSee GitHub for the remaining replies in this thread.");
            }
        }
        if d.omitted.threads > 0 {
            prompt.push_str("\n\nSome review threads were not loaded. Check GitHub for other unresolved threads.");
        }
        cx.emit(PrEvent::Send(prompt));
        Ok(())
    }

    fn perform<F, Fut>(&mut self, busy: &'static str, success: &'static str, f: F, cx: &mut Context<Self>) -> Outcome
    where
        F: FnOnce(mu_github::Client) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = mu_github::Result<()>> + 'static,
    {
        let src = self.source.as_ref().ok_or_else(|| Refusal::new("There is no pull request"))?;
        self.run(busy, src.service.run(f), move |()| Note::info(success), cx)
    }

    fn delete_branch(
        &mut self,
        repo: Repo,
        branch: String,
        sha: String,
        _: Confirmed,
        cx: &mut Context<Self>,
    ) -> Outcome {
        let src = self.source.as_ref().ok_or_else(|| Refusal::new("There is no pull request"))?;
        let reply = pr_act::delete_branch(&src.service, repo, branch, sha);
        self.run("deleting the branch", reply, |()| Note::info("Deleted the branch"), cx)
    }

    pub(super) fn queue(&mut self, cx: &mut Context<Self>) -> Outcome {
        let d = self.loaded_detail()?;
        if d.summary.state != PrState::Open || d.is_in_merge_queue {
            return Err(Refusal::new("The pull request must be open and outside the queue"));
        }
        let (id, sha) = (d.merge_options.node_id.clone(), d.summary.head_sha.clone());
        self.perform(
            "adding to the merge queue",
            "Added to the merge queue",
            move |c| async move { c.enqueue(&id, &sha).await },
            cx,
        )
    }

    fn auto_merge(&mut self, cx: &mut Context<Self>) -> Outcome {
        let d = self.loaded_detail()?;
        let id = d.merge_options.node_id.clone();
        let plan = if d.auto_merge.is_some() { None } else { Some(self.plan_merge(cx)?.0) };
        let success = if plan.is_some() { "Enabled auto-merge" } else { "Disabled auto-merge" };
        self.actions.menu = false;
        self.perform(
            "changing auto-merge",
            success,
            move |c| async move {
                c.set_auto_merge(
                    &id,
                    plan.as_ref().map(|p| AutoMerge {
                        method: p.method,
                        title: p.title.as_deref(),
                        message: p.message.as_deref(),
                        head_sha: &p.sha,
                    }),
                )
                .await
            },
            cx,
        )
    }

    fn open_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        if let Some(editor) = &self.actions.editor {
            editor.update(cx, |e, cx| e.focus(window, cx));
            return Ok(());
        }
        let d = self.loaded_detail()?;
        let before = PrEdit::from(d);
        let (repo, number) = (d.summary.repo.clone(), d.summary.number);
        let src = self.source.as_ref().ok_or_else(|| Refusal::new("There is no pull request"))?;
        let service = src.service.clone();
        let choices_repo = repo.clone();
        let editor = cx.new(|cx| EditForm::new(before.clone(), self.t.clone(), window, cx));
        self.actions.edit_focus = self.actions.merge_focus.clone().or_else(|| window.focused(cx));
        self.actions._edit = Some(cx.subscribe_in(&editor, window, move |this, e, ev, window, cx| match ev {
            EditEvent::Cancel if this.busy.is_none() => this.leave_editor(window, cx),
            EditEvent::Save if this.busy.is_none() => {
                let after = e.read(cx).value(cx);
                let done = this.save_editor(repo.clone(), number, before.clone(), after, window, cx);
                this.refused(done, cx);
            }
            _ => {}
        }));
        self.actions.editor = Some(editor.clone());
        editor.update(cx, |e, cx| e.focus(window, cx));
        if let Some(rx) = service.run(move |c| async move { c.edit_choices(&choices_repo).await }) {
            let weak = editor.downgrade();
            cx.spawn(async move |this, cx| {
                let result = rx.await;
                match result {
                    Ok(Ok(choices)) => ux::gone::update(&weak, cx, |e, cx| e.set_choices(choices, cx)),
                    result => ux::gone::update(&this, cx, |p, cx| {
                        if p.actions.editor.as_ref().is_some_and(|e| e.downgrade() == weak) {
                            p.told(
                                match result {
                                    Ok(Err(e)) => error_note(&e),
                                    Err(e) => unanswered(e),
                                    Ok(Ok(_)) => unreachable!(),
                                },
                                cx,
                            );
                        }
                    }),
                }
            })
            .detach();
        }
        Ok(())
    }

    fn leave_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.actions.editor = None;
        self.actions._edit = None;
        if let Some(focus) = self.actions.edit_focus.take() {
            focus.focus(window, cx);
        }
        cx.notify();
    }

    fn save_editor(
        &mut self,
        repo: Repo,
        number: u64,
        before: PrEdit,
        after: PrEdit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Outcome {
        if after.title.trim().is_empty() {
            return Err(Refusal::new("Enter a pull request title"));
        }
        if before == after {
            self.leave_editor(window, cx);
            return Ok(());
        }
        let src = self.source.as_ref().ok_or_else(|| Refusal::new("There is no pull request"))?;
        let rx = src
            .service
            .run(move |c| async move { c.edit_pr(&repo, number, &before, &after).await })
            .ok_or_else(|| Refusal::failed("GitHub cannot be reached: there is no token"))?;
        let handle = window.window_handle();
        self.busy = Some("saving the pull request");
        self.note = Some(Note::info("Saving changes…"));
        self._act = Some(cx.spawn(async move |weak, cx| {
            let got = rx.await;
            ux::gone::update(&weak, cx, |this, cx| {
                this.busy = None;
                this.note = Some(match got {
                    Ok(Ok(())) => {
                        let weak = cx.weak_entity();
                        cx.defer(move |cx| {
                            ux::gone::any_window(handle, cx, |_, window, cx| {
                                ux::gone::update(&weak, cx, |p, cx| p.leave_editor(window, cx));
                            })
                        });
                        Note::info("Saved pull request changes")
                    }
                    Ok(Err(e)) => error_note(&e),
                    Err(e) => unanswered(e),
                });
                this.changed(cx);
            });
        }));
        cx.notify();
        Ok(())
    }
}
