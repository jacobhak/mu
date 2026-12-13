//! Edit Pull Request form state and controls.

use crate::theme::{Theme, metrics as m, ty};
use crate::ux::{buttons, press};
use crate::views::composer::input::Input;
use crate::views::line::{Line, LineEvent};
use crate::views::{
    Icon, checkbox, form_group, form_row, icon, popover, row, row_fg, separator, small, text, titled_group, ui,
};
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{
    Action, AnyElement, App, Context, Div, Entity, EventEmitter, FocusHandle, Global, KeyBinding, Render, ScrollHandle,
    Subscription, Window, div, point, px,
};
use mu_front::composer::Field;
use mu_github::{EditChoices, PrEdit};
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EditEvent {
    Save,
    Cancel,
}

pub(super) struct EditForm {
    theme: Theme,
    draft: PrEdit,
    title: Entity<Line>,
    body: Input,
    choices: Option<EditChoices>,
    metadata_focus: [FocusHandle; 4],
    actions_focus: FocusHandle,
    button: buttons::ButtonFocus,
    picker: Option<Picker>,
    query: Entity<Line>,
    _query_sub: Subscription,
}

impl EventEmitter<EditEvent> for EditForm {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Metadata {
    Base,
    Reviewers,
    Labels,
    Assignees,
}

impl Metadata {
    const ALL: [Self; 4] = [Self::Base, Self::Reviewers, Self::Labels, Self::Assignees];

    fn label(self) -> &'static str {
        match self {
            Self::Base => "Base branch",
            Self::Reviewers => "Reviewers",
            Self::Labels => "Labels",
            Self::Assignees => "Assignees",
        }
    }

    fn selected(self, draft: &PrEdit) -> &[String] {
        match self {
            Self::Base => std::slice::from_ref(&draft.base),
            Self::Reviewers => &draft.reviewers,
            Self::Labels => &draft.labels,
            Self::Assignees => &draft.assignees,
        }
    }

    fn available(self, choices: &EditChoices) -> &[String] {
        match self {
            Self::Base => &choices.branches,
            Self::Labels => &choices.labels,
            Self::Reviewers | Self::Assignees => &choices.users,
        }
    }

    fn toggle(self, draft: &mut PrEdit, choice: String) {
        let values = match self {
            Self::Base => {
                draft.base = choice;
                return;
            }
            Self::Reviewers => &mut draft.reviewers,
            Self::Labels => &mut draft.labels,
            Self::Assignees => &mut draft.assignees,
        };
        if let Some(i) = values.iter().position(|v| v == &choice) {
            values.remove(i);
        } else {
            values.push(choice);
        }
    }

    fn name(self, value: &str) -> String {
        match self {
            Self::Reviewers | Self::Assignees => format!("@{value}"),
            _ => value.to_owned(),
        }
    }
}

struct Picker {
    field: Metadata,
    at: usize,
    scroll: ScrollHandle,
}

#[derive(Clone, Copy, PartialEq, Action)]
#[action(namespace = pr_edit, no_json)]
struct EditKey(Command);

#[derive(Clone, Copy, PartialEq)]
enum Command {
    Step(isize),
    Select,
    Move(isize),
    Button(isize),
    Save,
    Dismiss,
}

struct KeysInstalled;
impl Global for KeysInstalled {}

fn install_keys(cx: &mut App) {
    if cx.has_global::<KeysInstalled>() {
        return;
    }
    cx.set_global(KeysInstalled);
    // Match at Input's depth so its stock indent, Escape and secondary Enter bindings don't take these keys first.
    let mut bindings = Vec::new();
    for scope in ["PrEditForm", "PrEditForm > Input", "PrEditPicker > Input"] {
        bindings.extend([
            KeyBinding::new("tab", EditKey(Command::Step(1)), Some(scope)),
            KeyBinding::new("shift-tab", EditKey(Command::Step(-1)), Some(scope)),
            KeyBinding::new("escape", EditKey(Command::Dismiss), Some(scope)),
            KeyBinding::new("cmd-enter", EditKey(Command::Save), Some(scope)),
            KeyBinding::new("ctrl-enter", EditKey(Command::Save), Some(scope)),
        ]);
    }
    for scope in ["PrEditControl", "PrEditPicker > Input"] {
        bindings.extend([
            KeyBinding::new("enter", EditKey(Command::Select), Some(scope)),
            KeyBinding::new("up", EditKey(Command::Move(-1)), Some(scope)),
            KeyBinding::new("down", EditKey(Command::Move(1)), Some(scope)),
        ]);
    }
    bindings.extend([
        KeyBinding::new("space", EditKey(Command::Select), Some("PrEditControl")),
        KeyBinding::new("left", EditKey(Command::Button(-1)), Some("PrEditControl")),
        KeyBinding::new("right", EditKey(Command::Button(1)), Some("PrEditControl")),
    ]);
    cx.bind_keys(bindings);
}

impl EditForm {
    pub(super) fn new(initial: PrEdit, theme: Theme, window: &mut Window, cx: &mut Context<Self>) -> Self {
        install_keys(cx);
        crate::views::composer::input::sync_theme(&theme, cx);
        let title = cx.new(|cx| Line::new(&theme, "Pull request title", &initial.title, window, cx));
        let mut body = Input::new(window, cx);
        body.set_placeholder("Describe this change", window, cx);
        body.with_field(window, cx, |field| {
            field.set(&initial.body);
            field.set_cursor(0, 0);
        });
        let query = cx.new(|cx| Line::new(&theme, "Filter choices", "", window, cx));
        let _query_sub = cx.subscribe(&query, |this, _, event, cx| {
            if let (LineEvent::Changed(_), Some(picker)) = (event, this.picker.as_mut()) {
                picker.at = 0;
                picker.scroll.set_offset(point(px(0.), px(0.)));
                cx.notify();
            }
        });
        Self {
            theme,
            draft: initial,
            title,
            body,
            choices: None,
            metadata_focus: std::array::from_fn(|_| cx.focus_handle()),
            actions_focus: cx.focus_handle(),
            button: buttons::ButtonFocus::default(),
            picker: None,
            query,
            _query_sub,
        }
    }

    pub(super) fn set_choices(&mut self, mut choices: EditChoices, cx: &mut Context<Self>) {
        for values in [&mut choices.branches, &mut choices.labels, &mut choices.users] {
            values.sort_unstable();
            values.dedup();
        }
        self.choices = Some(choices);
        if let Some(picker) = self.picker.as_mut() {
            picker.at = 0;
            picker.scroll.set_offset(point(px(0.), px(0.)));
        }
        cx.notify();
    }

    pub(super) fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.title.read(cx).focus_handle(cx).focus(window, cx);
    }

    pub(super) fn value(&self, cx: &App) -> PrEdit {
        PrEdit {
            title: self.title.read(cx).text(cx),
            body: self.body.text(cx),
            base: self.draft.base.clone(),
            reviewers: self.draft.reviewers.clone(),
            labels: self.draft.labels.clone(),
            assignees: self.draft.assignees.clone(),
        }
    }

    fn matching(&self, field: Metadata, cx: &App) -> Vec<&str> {
        let query = self.query.read(cx).text(cx).to_lowercase();
        let query = if matches!(field, Metadata::Reviewers | Metadata::Assignees) {
            query.trim().trim_start_matches('@')
        } else {
            query.trim()
        };
        let available = self.choices.as_ref().map_or(&[][..], |options| field.available(options));
        // Existing selections must survive an incomplete list of GitHub choices.
        available
            .iter()
            .chain(field.selected(&self.draft).iter().filter(|name| available.binary_search(name).is_err()))
            .map(String::as_str)
            .filter(|name| query.is_empty() || name.to_lowercase().contains(query))
            .collect()
    }

    fn toggle_picker(&mut self, field: Metadata, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker.as_ref().is_some_and(|p| p.field == field) {
            self.close_picker(window, cx);
            return;
        }
        self.query.update(cx, |line, cx| line.set_text("", window, cx));
        self.picker = Some(Picker { field, at: 0, scroll: ScrollHandle::new() });
        self.query.read(cx).focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(picker) = self.picker.take() {
            self.metadata_focus[picker.field as usize].focus(window, cx);
            cx.notify();
        }
    }

    fn choose(&mut self, field: Metadata, at: usize, choice: String, window: &mut Window, cx: &mut Context<Self>) {
        field.toggle(&mut self.draft, choice);
        if matches!(field, Metadata::Base) {
            self.close_picker(window, cx);
        } else if let Some(picker) = self.picker.as_mut() {
            picker.at = at;
            self.query.read(cx).focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    fn step_focus(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.title.read(cx).focus_handle(cx);
        let body = self.body.focus_handle(cx);
        let handles = [
            &title,
            &body,
            &self.metadata_focus[0],
            &self.metadata_focus[1],
            &self.metadata_focus[2],
            &self.metadata_focus[3],
            &self.actions_focus,
            &self.actions_focus,
        ];
        let picker = self.picker.take();
        let at = if self.actions_focus.is_focused(window) {
            6 + self.button.active(2).unwrap_or(1)
        } else if let Some(picker) = picker.filter(|_| self.query.read(cx).focused(window, cx)) {
            2 + picker.field as usize
        } else {
            handles.iter().position(|h| h.is_focused(window)).unwrap_or(0)
        };
        let next = (at as isize + step).rem_euclid(handles.len() as isize) as usize;
        self.button = if next >= 6 { buttons::ButtonFocus::at(next - 6) } else { buttons::ButtonFocus::default() };
        handles[next].focus(window, cx);
        cx.notify();
    }

    fn key(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        let in_picker = self.query.read(cx).focused(window, cx);
        let field = Metadata::ALL.into_iter().find(|f| self.metadata_focus[*f as usize].is_focused(window));
        match command {
            Command::Step(step) => self.step_focus(step, window, cx),
            Command::Dismiss if in_picker => self.close_picker(window, cx),
            Command::Dismiss => cx.emit(EditEvent::Cancel),
            Command::Save => cx.emit(EditEvent::Save),
            Command::Select if in_picker => {
                if let Some(picker) = self.picker.as_ref() {
                    let (field, at) = (picker.field, picker.at);
                    if let Some(choice) = self.matching(field, cx).get(at).map(|name| (*name).to_owned()) {
                        self.choose(field, at, choice, window, cx);
                    }
                }
            }
            Command::Select if self.actions_focus.is_focused(window) => {
                cx.emit(if self.button.active(2) == Some(0) { EditEvent::Cancel } else { EditEvent::Save });
            }
            Command::Select | Command::Move(_) if field.is_some() => {
                if let Some(field) = field {
                    self.toggle_picker(field, window, cx);
                }
            }
            Command::Move(delta) if in_picker => {
                if let Some(field) = self.picker.as_ref().map(|p| p.field) {
                    let len = self.matching(field, cx).len();
                    if len > 0
                        && let Some(picker) = self.picker.as_mut()
                    {
                        picker.at = (picker.at as isize + delta).rem_euclid(len as isize) as usize;
                        picker.scroll.scroll_to_item(picker.at);
                        cx.notify();
                    }
                }
            }
            Command::Button(delta) if self.actions_focus.is_focused(window) && self.button.step(delta, 2) => {
                cx.notify();
            }
            _ => {}
        }
    }

    fn metadata_row(&self, field: Metadata, window: &Window, cx: &mut Context<Self>) -> Div {
        let t = &self.theme;
        let i = field as usize;
        let focus = &self.metadata_focus[i];
        let opened = self.picker.as_ref().is_some_and(|p| p.field as usize == i);
        let value = field.selected(&self.draft).iter().map(|name| field.name(name)).collect::<Vec<_>>().join(", ");
        let value = if value.is_empty() { "None".to_owned() } else { value };
        let control = div()
            .flex()
            .items_center()
            .gap(pt(m::GRID))
            .h(pt(m::CONTROL_H))
            .px(pt(m::STACK))
            .rounded(pt(m::RADIUS))
            .bg(t.fill)
            .border_1()
            .border_color(if focus.is_focused(window) || opened { t.focus_ring } else { gpui::transparent_black() })
            .child(
                press::truncated(("pr-edit-summary", i), ui(t).max_w(pt(m::PALETTE_W / 3.)), value.clone())
                    .child(value),
            )
            .child(icon(Icon::ChevronDown, ty::SUBHEADLINE, t.secondary));
        let control = press::pressable_fill(
            ("pr-edit-metadata", i),
            control,
            Some(t.fill_faint),
            press::KeyRoute::Nav("Tab to the field, then Return, Space or Down"),
            cx.listener(move |this, _, window, cx| this.toggle_picker(field, window, cx)),
        )
        .track_focus(focus)
        .key_context("PrEditControl");
        form_row(t, field.label(), control)
    }

    fn picker(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let picker = self.picker.as_ref()?;
        let t = &self.theme;
        let field = picker.field;
        let query_focused = self.query.read(cx).focused(window, cx);
        let choices = self.matching(field, cx);
        let selected = field.selected(&self.draft);
        let mut list = div()
            .id("pr-edit-choices")
            .flex()
            .flex_col()
            .max_h(pt(5. * m::CONTROL_H))
            .overflow_y_scroll()
            .track_scroll(&picker.scroll);
        if choices.is_empty() {
            list = list.child(small(t).p(pt(m::GRID)).child(if self.choices.is_none() {
                "Choices not loaded"
            } else {
                "No matching choices"
            }));
        }
        for (i, choice) in choices.into_iter().enumerate() {
            let active = i == picker.at && query_focused;
            let checked = selected.iter().any(|name| name == choice);
            let label = field.name(choice);
            let row = row(t, active, true).h(pt(m::CONTROL_H)).flex_none().child(checkbox(t, checked, active)).child(
                press::truncated(
                    ("pr-edit-choice-label", i),
                    ui(t).text_color(row_fg(t, active, true, t.label)),
                    label.clone(),
                )
                .child(label),
            );
            let choice = choice.to_owned();
            list = list.child(press::pressable_fill(
                ("pr-edit-choice", i),
                row,
                Some(t.fill_faint),
                press::KeyRoute::Nav("Up and Down to move, Return to choose"),
                cx.listener(move |this, _, window, cx| this.choose(field, i, choice.clone(), window, cx)),
            ));
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap(pt(m::GRID))
                .px(pt(m::PAD))
                .pb(pt(m::GRID))
                .child(div().key_context("PrEditPicker").child(self.query.clone()))
                .child(list),
        )
    }
}

fn field(t: &Theme, label: &'static str, control: impl IntoElement) -> AnyElement {
    div().flex().flex_col().gap(pt(m::GRID)).p(pt(m::STACK)).child(ui(t).child(label)).child(control).into_any_element()
}

impl Render for EditForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = &self.theme;
        let description = div()
            .rounded(pt(m::RADIUS))
            .bg(t.fill)
            .border_1()
            .border_color(if self.body.focused(window, cx) { t.focus_ring } else { gpui::transparent_black() })
            .overflow_hidden()
            .child(self.body.element(false, |_| div(), |_, _, _| false));
        let details = form_group(t, vec![field(t, "Title", self.title.clone()), field(t, "Description", description)]);
        let metadata = form_group(
            t,
            Metadata::ALL
                .into_iter()
                .map(|f| {
                    div()
                        .child(self.metadata_row(f, window, cx))
                        .when(self.picker.as_ref().is_some_and(|p| p.field == f), |d| {
                            d.children(self.picker(window, cx))
                        })
                        .into_any_element()
                })
                .collect(),
        );
        let entity = cx.entity().downgrade();
        let press: buttons::OnPress<EditEvent> = Rc::new(move |event, _, cx| {
            crate::ux::gone::update(&entity, cx, |_, cx| cx.emit(event));
        });
        let buttons = buttons::row(
            t,
            true,
            if self.actions_focus.is_focused(window) { self.button } else { buttons::ButtonFocus::default() },
            [(EditEvent::Cancel, "Cancel", "pr-edit-cancel"), (EditEvent::Save, "Save changes", "pr-edit-save")]
                .into_iter()
                .enumerate()
                .map(|(i, (action, label, selector))| buttons::ButtonItem {
                    label: label.into(),
                    action,
                    id: ("pr-edit-action", i),
                    selector: Some(selector.into()),
                    key: press::KeyRoute::Nav("Tab to the button, then Return or Space"),
                })
                .collect(),
            Some(&press),
        )
        .track_focus(&self.actions_focus)
        .key_context("PrEditControl");
        popover(t)
            .w_full()
            .max_w(pt(m::PALETTE_W))
            .max_h_full()
            .p(pt(m::PAD_WIDE))
            .gap(pt(m::PAD))
            .key_context("PrEditForm")
            .on_action(cx.listener(|this, action: &EditKey, window, cx| this.key(action.0, window, cx)))
            .child(text(t, ty::TITLE2).font_weight(ty::TITLE2.emphasized).child("Edit pull request"))
            .child(separator(t))
            .child(
                div()
                    .id("pr-edit-fields")
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .gap(pt(m::PAD))
                    .overflow_y_scroll()
                    .child(titled_group(t, "Description", details))
                    .child(titled_group(t, "Branch and review", metadata)),
            )
            .child(buttons)
    }
}

#[cfg(feature = "shots")]
pub(crate) fn edit_scene() -> crate::scenes::Scene {
    fn build(t: &Theme, window: &mut Window, cx: &mut App) -> AnyElement {
        let strings = |values: &[&str]| values.iter().map(|value| (*value).to_owned()).collect();
        let initial = PrEdit {
            title: "Keep queued messages across reconnects".into(),
            body: concat!(
                "Keep messages queued until the receiver ACKs them.\n\n",
                "Tested with a disconnect between send and ACK.\n\n",
                "The receiver ignores replayed messages it has already delivered.\n\n",
                "The outbox survives an app restart and resumes in order.\n\n",
                "The reconnect tests cover duplicate ACKs and multiple queued sends.\n\n",
                "Verified that closing the window doesn't clear queued messages.\n\n",
                "The status line reports messages waiting to be acknowledged."
            )
            .into(),
            base: "reconnect-backoff".into(),
            reviewers: strings(&["mira", "lee"]),
            labels: strings(&["reconnect", "reliability"]),
            assignees: strings(&["mira"]),
        };
        let theme = t.clone();
        let edit = window.use_keyed_state("scene-pr-edit", cx, move |window, cx| {
            let mut edit = EditForm::new(initial, theme, window, cx);
            edit.set_choices(
                EditChoices {
                    branches: strings(&["main", "reconnect-backoff"]),
                    labels: strings(&["reconnect", "reliability"]),
                    users: strings(&["lee", "mira", "pat"]),
                },
                cx,
            );
            edit
        });
        div()
            .size_full()
            .flex()
            .justify_center()
            .items_center()
            .p(pt(m::PAD))
            .bg(t.chrome)
            .child(edit)
            .into_any_element()
    }

    crate::scenes::Scene {
        area: "PR panel",
        name: "Edit pull request",
        width: m::PALETTE_W,
        height: 800.0,
        light: true,
        build,
    }
}
