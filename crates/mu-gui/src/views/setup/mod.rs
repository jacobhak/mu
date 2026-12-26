//! The setup flows. Every flow draws in the floating setup panel, whose header names
//! the host the flow acts on. The driver (`setup.rs`) turns a flow's state into a `Panel`; this module draws it with
//! the shared view helpers. The modules are one area each: they hold the screens' fixed
//! content (the scenes pick it) and the mapping from a flow's data to the panel's rows, fields and notes.
use super::line::Line;
use super::{
    Icon, ViewCtx, form_group, form_row, icon, meta, popup_button, scroll_list, separator, shortcut, small, text, ui,
};
use crate::theme::{Theme, metrics, ty};
use crate::ux::Sentence;
use crate::ux::buttons::{ButtonFocus, ButtonItem};
use crate::ux::secret::Entry;
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, App, Div, Entity, Hsla, Window, div};
use std::rc::Rc;

pub mod custom;
pub mod login;
pub mod mcp;
pub mod memory;
pub mod models;
pub mod offers;
pub mod signin;
#[cfg(feature = "shots")]
pub mod state;
pub mod themes;
pub mod web;

/// What a click on the panel presses: a row, or one of its buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Row(usize),
    /// The leading button of this place in the row of buttons.
    Leading(usize),
    Primary,
}

pub type Click = Rc<dyn Fn(Hit, &mut Window, &mut App)>;

/// `el` as a control when the panel takes clicks: the pointing hand over it, and a click is `hit`.
pub(crate) fn pressable(el: Div, hit: Hit, click: Option<&Click>) -> AnyElement {
    let Some(click) = click else { return el.into_any_element() };
    let click = click.clone();
    let name = match hit {
        Hit::Row(i) => format!("setup-row-{i}"),
        Hit::Leading(i) => format!("setup-leading-{i}"),
        Hit::Primary => "setup-primary".to_string(),
    };
    let id = match hit {
        Hit::Row(i) => ("setup-row", i),
        Hit::Leading(i) => ("setup-leading", i),
        Hit::Primary => ("setup-primary", 0),
    };
    crate::ux::press::pressable_fill(
        id,
        el,
        None,
        crate::ux::press::KeyRoute::Nav("arrows + Enter + Esc"),
        move |_, window, cx| click(hit, window, cx),
    )
    .debug_selector(move || name.clone())
    .into_any_element()
}

/// One screen of the panel, as the driver describes it.
#[derive(Clone, Debug, PartialEq)]
pub enum Panel {
    /// A flow waits for the host's answer.
    Loading(Common),
    /// Rows to choose among, with code blocks above them when a screen shows some.
    List(List),
    /// One typed step: a field, with its buttons.
    Field(Field),
    /// A sign-in link to open, the wait, and the paste field as the fallback.
    Link(Link),
    /// Facts in a grouped form, then buttons.
    #[cfg(feature = "shots")]
    Facts(Facts),
    /// A grouped form whose rows are edited, then buttons.
    Form(Form),
    /// A commit's diff of the memory files, with its stat, then buttons.
    Diff(Diff),
}

/// What every screen shows: the title, the host the flow acts on (none for a client-only flow), a status line and
/// the notes under it.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Common {
    pub title: String,
    pub host: Option<String>,
    pub status: Option<Status>,
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub tone: Tone,
    pub line: Sentence,
}

/// A status line's icon and colour: a wait, a warning, an error, a success, or plain information.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Working,
    Warn,
    Err,
    #[cfg(feature = "shots")]
    Ok,
    Info,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub label: String,
    pub detail: String,
    pub check: bool,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct List {
    pub common: Common,
    pub rows: Vec<Row>,
    pub selected: usize,
    /// Code blocks above the rows (the offers' "Found in omp" lines).
    pub blocks: Vec<Vec<String>>,
    /// What was typed to narrow the rows; `selected` stays a place in `rows`, on one the filter holds.
    pub filter: String,
    pub hints: Vec<(&'static str, &'static str)>,
}

impl List {
    /// The places in `rows` of the rows the filter holds, as the TUI's picker matches: the label and detail hold the
    /// typed text, ignoring case.
    pub fn shown(&self) -> Vec<usize> {
        let q = self.filter.to_lowercase();
        let holds = |r: &Row| q.is_empty() || format!("{} {}", r.label, r.detail).to_lowercase().contains(&q);
        self.rows.iter().enumerate().filter(|(_, r)| holds(r)).map(|(i, _)| i).collect()
    }

    /// Moves the selection `delta` rows through the shown ones: one row wraps at the ends, a longer move (a page,
    /// Home, End) stops there. Onto the first shown row when it is on none.
    pub fn step(&mut self, delta: isize) {
        let shown = self.shown();
        let n = shown.len() as isize;
        if n == 0 {
            return;
        }
        let at = match shown.iter().position(|&i| i == self.selected) {
            Some(at) if delta.abs() <= 1 => (at as isize + delta).rem_euclid(n),
            Some(at) => (at as isize + delta).clamp(0, n - 1),
            None => 0,
        };
        self.selected = shown[at as usize];
    }

    /// The filter changed: the selection moves to the first row it holds.
    pub fn set_filter(&mut self, filter: String) {
        self.filter = filter;
        if let Some(&first) = self.shown().first() {
            self.selected = first;
        }
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Buttons {
    pub leading: Vec<&'static str>,
    pub primary: Option<&'static str>,
    /// The active button: the primary one until Tab moves it.
    pub focus: ButtonFocus,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Field {
    pub common: Common,
    pub label: String,
    /// The typed text: a hidden entry is drawn as bullets.
    pub value: Entry,
    pub placeholder: String,
    pub buttons: Buttons,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Link {
    pub common: Common,
    pub url: String,
    /// What the panel waits for, under the link.
    pub waiting: Sentence,
    /// The redirect URL typed so far, as the fallback.
    pub paste: String,
    /// The active button of Cancel and Continue.
    pub focus: ButtonFocus,
}

#[cfg(feature = "shots")]
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Facts {
    pub common: Common,
    /// Mono code blocks above the rows (a public key).
    pub blocks: Vec<Vec<String>>,
    /// The label of each row is one of a fixed set (the summary's Name, Command, ...).
    pub rows: Vec<(&'static str, String)>,
    pub buttons: Buttons,
}

/// A grouped form (the sketch's custom endpoint and role editors). The highlight runs over the rows, then the buttons
/// (leading first, then the primary one).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Form {
    pub common: Common,
    pub groups: Vec<Group>,
    pub selected: usize,
    pub buttons: Buttons,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Group {
    /// The small title above the group (a section of the form).
    pub title: Option<&'static str>,
    pub rows: Vec<FormRow>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FormRow {
    pub label: String,
    pub control: Control,
}

/// What trails a form row.
#[derive(Clone, Debug, PartialEq)]
pub enum Control {
    /// Text in secondary, with the chevron of a row that opens something.
    Value {
        text: String,
        chevron: bool,
    },
    Popup(String),
    Switch(bool),
}

impl Form {
    /// How many things the highlight visits.
    pub fn stops(&self) -> usize {
        self.groups.iter().map(|g| g.rows.len()).sum::<usize>()
            + self.buttons.leading.len()
            + self.buttons.primary.iter().count()
    }
}

/// A commit of the memory files: its stat, the diff and the buttons.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Diff {
    pub common: Common,
    pub stat: String,
    pub name: String,
    pub diff: String,
    pub buttons: Buttons,
}

/// The panel, `PALETTE_W` wide and as tall as its content up to `FLOAT_H`. Its header names the host.
pub fn panel(c: &ViewCtx, common: &Common, body: Div) -> AnyElement {
    let t = c.t;
    let head = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(pt(metrics::GRID))
        .px(pt(metrics::PAD))
        .py(pt(metrics::GRID))
        .child(crate::ux::press::truncated(
            "panel-title",
            text(t, ty::HEADLINE).flex_1().child(common.title.clone()),
            common.title.clone(),
        ))
        .children(common.host.as_ref().map(|h| {
            small(t)
                .flex_none()
                .flex()
                .items_center()
                .gap(pt(metrics::GRID))
                .child(icon(Icon::Server, ty::SUBHEADLINE, t.tertiary))
                .child(h.clone())
        }));
    div()
        .w(pt(metrics::PALETTE_W))
        .max_h(pt(metrics::FLOAT_H))
        .flex()
        .flex_col()
        .overflow_hidden()
        .bg(t.raised)
        .rounded(pt(metrics::concentric(metrics::RADIUS, metrics::GRID)))
        .shadow(t.overlay_shadow())
        .child(head)
        .child(separator(t))
        .child(
            div().flex().flex_col().gap(pt(metrics::STACK)).p(pt(metrics::PAD)).min_h_0().overflow_hidden().child(body),
        )
        .into_any_element()
}

/// The panel's body column.
pub fn body() -> Div {
    div().flex().flex_col().min_h_0().gap(pt(metrics::STACK))
}

/// How tall a list or a form is before it scrolls.
const LIST_H: f32 = metrics::ROW_H * 10.0;

/// Draws one screen of the panel; `click` is what a press on a row or a button does (none: they are not controls).
pub fn view(c: &ViewCtx, p: &Panel, click: Option<&Click>, line: Option<&Entity<Line>>) -> AnyElement {
    let t = c.t;
    match p {
        Panel::Loading(common) => {
            let mut shown = common.clone();
            shown.status.get_or_insert(Status { tone: Tone::Working, line: "Working…".into() });
            let b = head_of(t, &shown)
                .child(buttons(t, &["Cancel"], None, ButtonFocus::default(), click))
                .child(hints(t, &[("Esc", "Cancel")]));
            panel(c, common, b)
        }
        Panel::List(l) => {
            let mut b = head_of(t, &l.common);
            for block in &l.blocks {
                b = b.child(code(t, &block.iter().map(String::as_str).collect::<Vec<_>>()));
            }
            let shown = l.shown();
            if !l.filter.is_empty() {
                b = b.child(field(t, "Filter", &l.filter, "", true));
            }
            let rows = shown.iter().map(|&i| {
                let r = &l.rows[i];
                let row = choice(t, i == l.selected, r.check, &r.label, &r.detail);
                pressable(row, Hit::Row(i), click)
            });
            let at = shown.iter().position(|&i| i == l.selected);
            b = b.child(scroll_list("setup-list", at).min_h_0().max_h(pt(LIST_H)).children(rows));
            if shown.is_empty() {
                b = b.child(note(t, "No row holds what was typed."));
            }
            if !l.hints.is_empty() {
                b = b.child(hints(t, &l.hints));
            }
            panel(c, &l.common, b)
        }
        Panel::Field(f) => {
            let shown = match line {
                Some(line) if !f.value.is_hidden() => live_field(t, &f.label, line),
                _ => entry_field(t, &f.label, &f.value, &f.placeholder, true),
            };
            let b = head_of(t, &f.common).child(shown).child(buttons(
                t,
                &f.buttons.leading,
                f.buttons.primary,
                f.buttons.focus,
                click,
            ));
            panel(c, &f.common, b)
        }
        Panel::Link(l) => {
            let b = head_of(t, &l.common)
                .child(note(t, "A browser should open to sign in. If it does not, open this link:"))
                .child(link(t, &l.url))
                .child(status(t, Icon::Loader, t.accent, &l.waiting))
                .child(note(
                    t,
                    "If the browser can't reach this machine, paste the final redirect URL here and press Enter (Esc cancels).",
                ))
                .child(match line {
                    Some(line) => live_field(t, "Redirect URL", line),
                    None => field(t, "Redirect URL", &l.paste, "Paste the redirect URL", true),
                })
                .child(buttons(t, &["Cancel"], Some("Continue"), l.focus, click));
            panel(c, &l.common, b)
        }
        #[cfg(feature = "shots")]
        Panel::Facts(f) => {
            let rows = f.rows.iter().map(|&(k, ref v)| form_row(t, k, value(t, v, false))).collect();
            let mut b = head_of(t, &f.common);
            for block in &f.blocks {
                b = b.child(code(t, &block.iter().map(String::as_str).collect::<Vec<_>>()));
            }
            let b = b.children((!f.rows.is_empty()).then(|| group(t, rows))).child(buttons(
                t,
                &f.buttons.leading,
                f.buttons.primary,
                f.buttons.focus,
                click,
            ));
            panel(c, &f.common, b)
        }
        Panel::Form(f) => {
            let mut at = 0;
            let mut b = head_of(t, &f.common);
            // The groups scroll as a column, to the one the selected row is in.
            let mut shown = None;
            let mut groups = Vec::new();
            for (n, g) in f.groups.iter().enumerate() {
                let rows = g
                    .rows
                    .iter()
                    .map(|r| {
                        at += 1;
                        if at - 1 == f.selected {
                            shown = Some(n);
                        }
                        let line = form_line(t, r, at - 1 == f.selected);
                        pressable(line, Hit::Row(at - 1), click).into_any_element()
                    })
                    .collect();
                let grouped = form_group(t, rows);
                groups.push(match g.title {
                    Some(title) => section(t, title, grouped),
                    None => grouped,
                });
            }
            b = b.child(
                scroll_list("setup-form", shown)
                    .min_h_0()
                    .max_h(pt(LIST_H * 2.0))
                    .gap(pt(metrics::STACK))
                    .children(groups.into_iter().map(|g| g.flex_none())),
            );
            // The highlight runs on past the rows to the buttons; on a row, the primary button is the default.
            let focus = f.selected.checked_sub(at).map_or_else(ButtonFocus::default, ButtonFocus::at);
            panel(c, &f.common, b.child(buttons(t, &f.buttons.leading, f.buttons.primary, focus, click)))
        }
        Panel::Diff(d) => {
            let b = head_of(t, &d.common).child(note(t, &d.stat)).child(
                super::card(t)
                    .id("memory-diff")
                    .max_h(pt(metrics::ROW_H * 10.0))
                    .overflow_y_scroll()
                    .py(pt(metrics::PAD))
                    .child(super::diff::view(t, "setup-diff".into(), &d.name, "md", &d.diff, true)),
            );
            let mut leading = d.buttons.leading.clone();
            for label in &mut leading {
                if *label == "Revert" {
                    *label = "Revert (r)";
                }
            }
            panel(c, &d.common, b.child(buttons(t, &leading, d.buttons.primary, d.buttons.focus, click)))
        }
    }
}

/// The body's first lines: the status line, then the notes in secondary small type.
fn head_of(t: &Theme, common: &Common) -> Div {
    let mut b = body();
    if let Some(s) = &common.status {
        let (i, color) = match s.tone {
            Tone::Working => (Icon::Loader, t.accent),
            Tone::Warn => (Icon::TriangleAlert, t.warn),
            Tone::Err => (Icon::CircleX, t.err),
            #[cfg(feature = "shots")]
            Tone::Ok => (Icon::CircleCheck, t.ok),
            Tone::Info => (Icon::Info, t.accent),
        };
        b = b.child(status(t, i, color, &s.line));
    }
    for n in &common.notes {
        b = b.child(note(t, n));
    }
    b
}

/// The buttons of a dialog, trailing: the leading ones (Cancel), then the primary one (accent, Return), the active
/// one `focus` says.
pub fn buttons(
    t: &Theme,
    leading: &[&'static str],
    primary: Option<&'static str>,
    focus: ButtonFocus,
    click: Option<&Click>,
) -> Div {
    let item = |label: &'static str, hit: Hit| {
        let (id, selector) = match hit {
            Hit::Row(i) => (("setup-row", i), format!("setup-row-{i}")),
            Hit::Leading(i) => (("setup-leading", i), format!("setup-leading-{i}")),
            Hit::Primary => (("setup-primary", 0), "setup-primary".to_string()),
        };
        ButtonItem {
            label: label.into(),
            action: hit,
            id,
            selector: Some(selector),
            key: crate::ux::press::KeyRoute::Nav("Tab + arrows + Enter + Esc"),
        }
    };
    let items = leading
        .iter()
        .enumerate()
        .map(|(i, l)| item(l, Hit::Leading(i)))
        .chain(primary.map(|p| item(p, Hit::Primary)))
        .collect();
    crate::ux::buttons::row(t, true, focus, items, click)
}

/// A form row, with the list rows' highlight when it is the one the keys are on.
fn form_line(t: &Theme, r: &FormRow, selected: bool) -> Div {
    let fg = |c: Hsla| crate::views::row_fg(t, selected, true, c);
    let control = match &r.control {
        Control::Value { text, chevron } => div()
            .flex()
            .items_center()
            .gap(pt(metrics::GRID))
            .child(ui(t).text_color(fg(t.secondary)).child(text.clone()))
            .when(*chevron, |d| d.child(icon(Icon::ChevronRight, ty::SUBHEADLINE, fg(t.tertiary))))
            .into_any_element(),
        // The pop-up's pill would sit on the highlight: the highlighted row shows its value and arrow as the others do.
        Control::Popup(v) if selected => div()
            .flex()
            .items_center()
            .gap(pt(metrics::GRID))
            .child(ui(t).text_color(fg(t.secondary)).child(v.clone()))
            .child(icon(Icon::ChevronDown, ty::SUBHEADLINE, fg(t.secondary)))
            .into_any_element(),
        Control::Popup(v) => popup_button(t, v).into_any_element(),
        Control::Switch(on) => super::switch(t, *on).into_any_element(),
    };
    form_row(t, r.label.clone(), control)
        .when(selected, |d| d.bg(t.selection).text_color(t.on_selection).rounded(pt(metrics::RADIUS)))
}

/// Key hints under a list, as the palette's footer draws them: a key glyph, then what it does.
pub fn hints(t: &Theme, keys: &[(&'static str, &'static str)]) -> Div {
    div().flex().flex_none().items_center().gap(pt(metrics::STACK)).children(keys.iter().map(|(k, what)| {
        div()
            .flex()
            .items_center()
            .gap(pt(metrics::GRID))
            .child(shortcut(t, k).text_color(t.secondary))
            .child(small(t).text_color(t.secondary).child(*what))
    }))
}

/// A picker row: a checkmark column (when `check`), the label, the detail in secondary. The highlighted row takes
/// the accent (the panel takes the keys).
pub fn choice(t: &Theme, selected: bool, check: bool, label: &str, detail: &str) -> Div {
    let fg = |c: Hsla| crate::views::row_fg(t, selected, true, c);
    super::row(t, selected, true)
        .py(pt(metrics::GRID))
        .child(
            div()
                .flex_none()
                .size(pt(ty::BODY.line))
                .when(check, |d| d.child(icon(Icon::Check, ty::BODY, fg(t.label)))),
        )
        .child(div().flex_none().child(label.to_string()))
        .child(crate::ux::press::truncated(
            crate::ux::press::child_id("choice-detail", label.to_string()),
            meta(t).flex_1().text_color(fg(t.secondary)).when(!detail.is_empty(), |d| d.child(detail.to_string())),
            detail.to_string(),
        ))
}

/// A grouped form's group (see `views::form_group`), from rows of `form_row`.
#[cfg(feature = "shots")]
pub fn group(t: &Theme, rows: Vec<Div>) -> Div {
    form_group(t, rows.into_iter().map(|r| r.into_any_element()).collect())
}

/// A labelled text field: the label in small type above the field.
pub fn field(t: &Theme, label: &str, value: &str, placeholder: &str, focused: bool) -> Div {
    labelled(t, label, super::text_field(t, value, placeholder, focused))
}

/// A labelled field for a typed `Entry`: a hidden one draws bullets.
pub fn entry_field(t: &Theme, label: &str, value: &Entry, placeholder: &str, focused: bool) -> Div {
    labelled(t, label, super::entry_field(t, value, placeholder, focused))
}

fn labelled(t: &Theme, label: &str, input: Div) -> Div {
    div().flex().flex_col().gap(pt(metrics::GRID)).child(small(t).child(label.to_string())).child(input)
}

/// A labelled field whose text the live `line` edits (a scene, or a secret, which the panel keeps itself, draws it).
pub fn live_field(t: &Theme, label: &str, line: &Entity<Line>) -> Div {
    div().flex().flex_col().gap(pt(metrics::GRID)).child(small(t).child(label.to_string())).child(line.clone())
}

/// A form row's trailing value: text in `secondary`, then the chevron of a row that opens something.
#[cfg(feature = "shots")]
pub fn value(t: &Theme, v: &str, chevron: bool) -> Div {
    div()
        .flex()
        .items_center()
        .gap(pt(metrics::GRID))
        .child(ui(t).text_color(t.secondary).child(v.to_string()))
        .when(chevron, |d| d.child(icon(Icon::ChevronRight, ty::SUBHEADLINE, t.tertiary)))
}

/// A status line: an icon in `color`, then one line of interface text.
pub fn status(t: &Theme, i: Icon, color: Hsla, line: &Sentence) -> Div {
    div()
        .flex()
        .items_center()
        .gap(pt(metrics::GRID))
        .child(icon(i, ty::BODY, color))
        .child(ui(t).flex_1().min_w_0().child(line.to_string()))
}

/// A note under a title: meta type in secondary, with clickable bare URLs.
pub fn note(t: &Theme, line: &str) -> Div {
    if crate::views::markdown::bare_urls(line).is_empty() {
        meta(t).child(line.to_string())
    } else {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        std::hash::Hash::hash(line, &mut h);
        meta(t).child(crate::views::markdown::selectable_plain_linked(
            t,
            std::hash::Hasher::finish(&h),
            1,
            line,
            t.secondary,
            None,
        ))
    }
}

/// A URL the user can open: a link icon and the address in mono, in the accent (it is an interaction).
pub fn link(t: &Theme, url: &str) -> Div {
    div().flex().items_center().gap(pt(metrics::GRID)).child(icon(Icon::Link, ty::BODY, t.accent)).child(
        crate::ux::press::truncated(
            "link-url",
            super::mono(t).flex_1().text_color(t.accent).child(url.to_string()),
            url.to_string(),
        ),
    )
}

/// A mono block in a card: a path, a command, a public key.
pub fn code(t: &Theme, lines: &[&str]) -> Div {
    super::card(t).p(pt(metrics::PAD)).gap(pt(metrics::GRID)).children(lines.iter().enumerate().map(|(i, l)| {
        crate::ux::press::truncated(
            crate::ux::press::item_id("code-line", i),
            super::mono(t).child(l.to_string()),
            l.to_string(),
        )
    }))
}

/// A group under the panel's section title (small, emphasized).
pub fn section(t: &Theme, title: &'static str, group: Div) -> Div {
    super::titled_group(t, title, group)
}
