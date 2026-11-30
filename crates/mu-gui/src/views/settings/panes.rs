//! The Settings panes' contents (gui-wireframes 7f). Each pane is grouped forms (the owner: forms are grouped forms). A
//! row that opens a setup flow shows a chevron; a row that is a value or a switch is edited in place: a switch
//! toggles on a click, a number becomes a field on a click, a theme applies on a click. A pane that stores data on a
//! host starts with the host picker, and its rows are the host's data.
use super::{Ask, Model, Pane, press};
use crate::settings::model::{At, BASH_TAIL, DIFF_CUT, Field, Loaded, Msg, Row, Switch, TEXT_CUT};
use crate::theme::{Theme, metrics, ty};
use crate::views::{
    Icon, ViewCtx, button, card, form_group, icon, meta, popup_button, row, row_fg, scroll_list, separator, shortcut,
    small, switch, text_field, titled_group, ui,
};
use gpui::prelude::*;
use gpui::{AnyElement, Div, Hsla, MouseButton, SharedString, div, px};
use mu_base::config::NotifyKind;
use mu_base::custom::KeyState;
use mu_base::web_search;
use mu_front::host::keys::{ChatgptLabel, CustomRow, KeyRow};

/// The pane's column: a form at most `PALETTE_W` wide, centred in the window.
pub fn view(c: &ViewCtx, m: &Model, ask: &Ask) -> AnyElement {
    let t = c.t;
    let body = match m.pane {
        Pane::Accounts => accounts(t, m, ask),
        Pane::Models => models(t, m, ask),
        Pane::WebSearch => web_search_pane(t, m, ask),
        Pane::Mcp => mcp(t, m, ask),
        Pane::Memory => memory(t, m, ask),
        Pane::Appearance => appearance(t, m, ask),
        Pane::Transcript => transcript(t, m, ask),
        Pane::Notifications => notifications(t, m, ask),
        Pane::Keys => keys(t, m, ask),
        Pane::Status => status(t, m, ask),
    };
    let body = if m.pane.stores_on_host() { column().child(host_picker(t, m, ask)).child(body) } else { body };
    let body = body.children(m.note.filter(|n| n.at.is_none()).map(|n| note(t, &n.text)));
    div()
        .flex()
        .justify_center()
        .px(px(metrics::PAD_WIDE))
        .py(px(metrics::PAD_WIDE))
        .child(div().w(px(metrics::PALETTE_W)).flex_none().child(body))
        .into_any_element()
}

fn column() -> Div {
    div().flex().flex_col().gap(px(metrics::PAD))
}

/// A grouped form's group, from rows.
fn group(t: &Theme, rows: Vec<Div>) -> Div {
    form_group(t, rows.into_iter().map(|r| r.into_any_element()).collect())
}

/// A form row: the label leading, its control trailing (as `views::form_row`, for labels that come from the host).
fn row_of(t: &Theme, label: impl Into<SharedString>, control: impl IntoElement) -> Div {
    ui(t)
        .flex()
        .items_center()
        .gap(px(metrics::STACK))
        .min_h(px(metrics::CONTROL_H))
        .px(px(metrics::PAD))
        .py(px(metrics::GRID))
        .child(div().flex_1().min_w_0().child(label.into()))
        .child(div().flex_none().flex().items_center().gap(px(metrics::GRID)).child(control))
}

/// A form row's trailing value: text in `secondary`, then the chevron of a row that opens a flow.
fn value(t: &Theme, v: &str, chevron: bool) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(metrics::GRID))
        .child(ui(t).text_color(t.secondary).child(v.to_string()))
        .when(chevron, |d| d.child(icon(Icon::ChevronRight, ty::SUBHEADLINE, t.tertiary)))
}

/// A row that opens a flow: its value and a chevron; a click starts the flow.
fn open(t: &Theme, ask: &Ask, m: &Model, row: Row, label: impl Into<SharedString>, v: &str) -> Div {
    let at = At::Open(row, None);
    noted(
        t,
        m,
        at,
        row_of(t, label, value(t, v, true))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, press(ask, Msg::Open(row))),
    )
}

/// `row`, with the note under it when the last click that left a note was on it.
fn noted(t: &Theme, m: &Model, at: At, row: Div) -> Div {
    match m.note.filter(|n| n.at.as_ref() == Some(&at)) {
        Some(n) => column().child(row).child(note(t, &n.text)),
        None => row,
    }
}

/// A row of one item: the flow opens on the row of the picker whose label begins with `item`.
fn open_item(t: &Theme, ask: &Ask, m: &Model, row: Row, item: String, label: impl Into<SharedString>, v: &str) -> Div {
    let at = At::Open(row, Some(item.clone()));
    let line = row_of(t, label, value(t, v, true))
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, press(ask, Msg::OpenAt(row, item)));
    noted(t, m, at, line)
}

/// A push button that starts a flow on a click.
fn action(t: &Theme, ask: &Ask, row: Row, label: &'static str, primary: bool) -> Div {
    button(t, label, primary).cursor_pointer().on_mouse_down(MouseButton::Left, press(ask, Msg::Open(row)))
}

/// A row with a value and no chevron: a fact.
fn fact(t: &Theme, label: impl Into<SharedString>, v: &str) -> Div {
    row_of(t, label, value(t, v, false))
}

/// A row that toggles a switch on a click.
fn switch_row(ask: &Ask, t: &Theme, m: &Model, label: impl Into<SharedString>, on: bool, sw: Switch) -> Div {
    let line =
        row_of(t, label, switch(t, on)).cursor_pointer().on_mouse_down(MouseButton::Left, press(ask, Msg::Toggle(sw)));
    noted(t, m, At::Switch(sw), line)
}

/// A number edited in place: a click makes it a field; Enter writes it, Esc cancels, and a refused value keeps the
/// field open with the validator's message under it.
fn number(t: &Theme, ask: &Ask, m: &Model, label: &'static str, field: Field, shown: String) -> Div {
    match m.editing.filter(|e| e.field == field) {
        Some(e) => column()
            .child(row_of(t, label, text_field(t, &e.draft, "", true, false)))
            .children(e.error.as_deref().map(|why| alert(t, Icon::CircleAlert, t.err, why))),
        None => row_of(t, label, value(t, &shown, false))
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, press(ask, Msg::Begin(field))),
    }
}

fn note(t: &Theme, s: &str) -> Div {
    meta(t).px(px(metrics::PAD)).child(s.to_string())
}

/// One line with an icon in `color`: a refused value, a config warning.
fn alert(t: &Theme, i: Icon, color: Hsla, why: &str) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(metrics::GRID))
        .px(px(metrics::PAD))
        .child(icon(i, ty::CALLOUT, color))
        .child(meta(t).flex_1().min_w_0().text_color(color).child(why.to_string()))
}

/// The dialog's buttons, trailing: the leading ones, then the primary one.
fn buttons(t: &Theme, ask: &Ask, leading: (Row, &'static str), primary: (Row, &'static str)) -> Div {
    div()
        .flex()
        .flex_none()
        .justify_end()
        .gap(px(metrics::STACK))
        .child(action(t, ask, leading.0, leading.1, false))
        .child(action(t, ask, primary.0, primary.1, true))
}

/// Key hints under a list, as the palette's footer draws them.
fn hints(t: &Theme, keys: &[(&'static str, &'static str)]) -> Div {
    div().flex().flex_none().items_center().gap(px(metrics::STACK)).children(keys.iter().map(|(k, what)| {
        div()
            .flex()
            .items_center()
            .gap(px(metrics::GRID))
            .child(shortcut(t, k).text_color(t.secondary))
            .child(small(t).text_color(t.secondary).child(*what))
    }))
}

/// A host-data pane's body: a line while its read is out, the host's error, or the rows.
fn loaded<'a, T>(t: &Theme, l: &'a Loaded<T>, body: impl FnOnce(&'a T) -> Div) -> Div {
    match l {
        None => column().child(note(t, "Loading…")),
        Some(Err(why)) => column().child(alert(t, Icon::TriangleAlert, t.warn, why)),
        Some(Ok(v)) => body(v),
    }
}

/// The host picker: which host the pane edits. A click moves to the next one.
fn host_picker(t: &Theme, m: &Model, ask: &Ask) -> Div {
    let name = match m.hosts.get(m.host) {
        Some(h) if *h == mu_common::host::name() => "local".to_string(),
        Some(h) => h.clone(),
        None => "none".to_string(),
    };
    group(
        t,
        vec![row_of(
            t,
            "Host",
            popup_button(t, &name).cursor_pointer().on_mouse_down(MouseButton::Left, press(ask, Msg::NextHost)),
        )],
    )
}

fn accounts(t: &Theme, m: &Model, ask: &Ask) -> Div {
    loaded(t, &m.facts.keys, |k| {
        let mut first = vec![open(t, ask, m, Row::ChatGpt, "ChatGPT", &chatgpt(k.chatgpt.as_ref()))];
        first.extend(k.rows.iter().map(|r| {
            let label = format!("API key: {}", r.label);
            open_item(t, ask, m, Row::ApiKey, label.clone(), label, &key_value(r))
        }));
        first.extend(k.customs.iter().map(|c| {
            let item = format!("Edit custom endpoint: {}", c.label);
            open_item(t, ask, m, Row::Custom, item, format!("Custom endpoint: {}", c.label), custom_value(c))
        }));
        let mut second =
            vec![open(t, ask, m, Row::AddCustom, "Add a custom endpoint…", "guided: address, key, models")];
        // What omp or pi has that can be copied, when the host found something.
        if let Some(Ok(s)) = &m.facts.startup {
            let found: Vec<&str> =
                s.import_offer.iter().chain(s.pi_import_offer.iter()).map(|o| o.source.as_str()).collect();
            if !found.is_empty() {
                second.push(open(
                    t,
                    ask,
                    m,
                    Row::ImportOffer,
                    "Import from other tools…",
                    &format!("{} has models to copy", found.join(", ")),
                ));
            }
        }
        column().child(group(t, first)).child(group(t, second)).child(buttons(
            t,
            ask,
            (Row::LogOut, "Log Out…"),
            (Row::LogIn, "Log In…"),
        ))
    })
}

fn chatgpt(c: Option<&ChatgptLabel>) -> String {
    match c {
        Some(c) if c.signed_in => c.label.clone(),
        _ => "not signed in".into(),
    }
}

fn key_value(r: &KeyRow) -> String {
    if r.stored {
        if r.routes_chat { "key saved · chat".into() } else { "key saved".into() }
    } else if r.env_set {
        format!("${} is set", r.env_hint.trim_start_matches('$'))
    } else {
        "not set".into()
    }
}

fn custom_value(c: &CustomRow) -> &'static str {
    if c.keyless {
        return "no key needed";
    }
    match c.state {
        KeyState::NotNeeded => "no key needed",
        KeyState::Saved => "key saved",
        KeyState::Disabled => "key saved · not for chat",
        KeyState::Missing => "no key",
    }
}

fn models(t: &Theme, m: &Model, ask: &Ask) -> Div {
    let roles = loaded(t, &m.facts.roles, |r| {
        group(
            t,
            r.roles
                .iter()
                .map(|role| {
                    let label = format!("@{}", role.name);
                    open_item(t, ask, m, Row::Role, label.clone(), label, role.value.as_deref().unwrap_or("not set"))
                })
                .collect(),
        )
    });
    let sets = loaded(t, &m.facts.sets, |s| {
        let active =
            s.sets.iter().find(|r| r.active).map_or("none active".to_string(), |r| format!("{} · active", r.name));
        group(t, vec![open(t, ask, m, Row::Sets, "Sets", &active)])
    });
    column().child(titled_group(t, "Model Roles", roles)).child(titled_group(t, "Model Sets", sets))
}

fn web_search_pane(t: &Theme, m: &Model, ask: &Ask) -> Div {
    loaded(t, &m.facts.web, |w| {
        let (backend, approved) = match &w.current {
            Some(c) => (web_search::label(c.backend, c.keyless).to_string(), c.approved.clone()),
            None => ("Off".to_string(), None),
        };
        let mut out = column()
            .child(group(t, vec![open(t, ask, m, Row::WebBackend, "Backend", &backend)]))
            .child(note(t, "Nothing is contacted until you choose."));
        if let Some(a) = approved {
            out = out.child(group(t, vec![fact(t, "Approved", a.get(..10).unwrap_or(a.as_str()))]));
        }
        out
    })
}

fn mcp(t: &Theme, m: &Model, ask: &Ask) -> Div {
    loaded(t, &m.facts.mcp, |s| {
        let mut out = column();
        if !s.servers.is_empty() {
            let rows = s
                .servers
                .iter()
                .map(|r| {
                    let state = if r.enabled { r.state.as_str() } else { "off" };
                    let detail = format!("{} · {} · {state}", r.kind_label, r.level);
                    open_item(t, ask, m, Row::McpServer, r.name.clone(), r.name.clone(), &detail)
                })
                .collect();
            out = out.child(group(t, rows));
        }
        let found = {
            let mut tools: Vec<&str> = s.found.iter().map(|f| f.tool.as_str()).collect();
            tools.sort_unstable();
            tools.dedup();
            if tools.is_empty() {
                "none found".to_string()
            } else {
                format!("{} found: {}", s.found.len(), tools.join(", "))
            }
        };
        let mut tools = vec![
            open(t, ask, m, Row::McpAdd, "Add a server…", "guided: discovered, popular or custom"),
            open(t, ask, m, Row::McpImport, "Import from other tools…", &found),
        ];
        // Servers this project's files declare, which wait for trust.
        if let Some(Ok(s)) = &m.facts.startup {
            let waiting: usize = s.untrusted_mcp.iter().map(|f| f.servers.len()).sum();
            if waiting > 0 {
                tools.push(open(
                    t,
                    ask,
                    m,
                    Row::TrustOffer,
                    "Trust this project's servers…",
                    &format!("{waiting} waiting for your approval"),
                ));
            }
        }
        out = out.child(group(t, tools));
        for w in &s.warnings {
            out = out.child(alert(t, Icon::TriangleAlert, t.warn, w));
        }
        out
    })
}

fn memory(t: &Theme, m: &Model, ask: &Ask) -> Div {
    loaded(t, &m.facts.memory, |files| {
        let mut out = column();
        if !files.is_empty() {
            let rows = files
                .iter()
                .map(|f| {
                    let detail = format!("{}/{}", f.size, f.cap);
                    open_item(t, ask, m, Row::MemoryFile, f.label.clone(), f.label.clone(), &detail)
                })
                .collect();
            out = out.child(group(t, rows));
        }
        out.child(group(t, vec![open(t, ask, m, Row::MemoryHistory, "History", "last 50 commits")]))
    })
}

fn appearance(t: &Theme, m: &Model, ask: &Ask) -> Div {
    let rows = m
        .themes
        .iter()
        .map(|name| {
            let current = if *name == m.prefs.theme { "current" } else { "" };
            row_of(t, *name, value(t, current, false))
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, press(ask, Msg::Theme(name)))
        })
        .collect();
    column().child(titled_group(t, "Theme", group(t, rows)))
}

fn transcript(t: &Theme, m: &Model, ask: &Ask) -> Div {
    let p = m.prefs;
    column()
        .child(group(
            t,
            vec![
                switch_row(ask, t, m, "Fold tool output by default", p.folded(), Switch::Fold),
                switch_row(ask, t, m, "Hide thinking blocks by default", p.hide_thinking, Switch::HideThinking),
                switch_row(ask, t, m, "Smooth streaming", p.smooth, Switch::Smooth),
            ],
        ))
        .child(titled_group(
            t,
            "Cut Lengths",
            group(
                t,
                vec![
                    number(t, ask, m, "Bash output", Field::BashTail, lines(p.display.bash_tail.unwrap_or(BASH_TAIL))),
                    number(t, ask, m, "Diff lines", Field::DiffCut, lines(p.display.diff_cut.unwrap_or(DIFF_CUT))),
                    number(t, ask, m, "Tool output", Field::TextCut, lines(p.display.text_cut.unwrap_or(TEXT_CUT))),
                ],
            ),
        ))
}

fn lines(n: usize) -> String {
    format!("{n} lines")
}

fn notifications(t: &Theme, m: &Model, ask: &Ask) -> Div {
    let rows = [
        ("A request needs you", NotifyKind::Request),
        ("A turn you started finished", NotifyKind::TurnEnd),
        ("A turn failed", NotifyKind::TurnFailed),
        ("A background job finished", NotifyKind::JobDone),
        ("A sealed agent needs unlocking", NotifyKind::Locked),
    ]
    .into_iter()
    .map(|(label, k)| switch_row(ask, t, m, label, m.prefs.notify.wants(k), Switch::Notify(k)))
    .collect();
    column().child(group(t, rows)).child(note(t, "A notification leads with the session: its title, then its host."))
}

/// The keys table: a search field, the columns, the rows. The highlighted row is recording a new binding while
/// `recording` is set. Each row's binding is the one in use; an overridden one shows its default beside it.
fn keys(t: &Theme, m: &Model, ask: &Ask) -> Div {
    let k = m.keys;
    let rows = k.rows();
    let selected = k.selected();
    let recording = k.recording();
    let context_w = px(metrics::PALETTE_W / 5.0);
    let binding_w = px(metrics::PALETTE_W / 4.0);
    let header = div()
        .flex()
        .items_center()
        .gap(px(metrics::COLUMN))
        .px(px(metrics::PAD))
        .child(small(t).flex_1().min_w_0().child("Action"))
        .child(small(t).w(context_w).child("Context"))
        .child(small(t).w(binding_w).child("Binding"));
    let shown: Vec<usize> = k.shown().into_iter().collect();
    // The table scrolls to the selected row as the keys move it.
    let mut table = scroll_list("settings-keys", shown.iter().position(|i| selected == Some(*i)))
        .max_h(px(metrics::ROW_H * 14.0))
        .gap(px(metrics::GRID));
    if shown.is_empty() {
        table = table.child(note(t, "No action matches the search."));
    }
    for i in shown {
        let r = &rows[i];
        let on = selected == Some(i);
        let fg = |c: Hsla| row_fg(t, on, true, c);
        let bind = if on && recording {
            ui(t).text_color(fg(t.on_selection)).child("Press new keys…")
        } else {
            div()
                .flex()
                .items_center()
                .gap(px(metrics::GRID))
                .child(shortcut(t, &r.label).text_color(fg(t.secondary)))
                .children(
                    r.overridden.then(|| small(t).text_color(fg(t.tertiary)).child(format!("default {}", r.default))),
                )
        };
        table = table.child(
            row(t, on, true)
                .py(px(metrics::GRID))
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, press(ask, Msg::Record(i)))
                .child(div().flex_1().min_w_0().truncate().child(r.name.replace('_', " ")))
                .child(small(t).w(context_w).text_color(fg(t.secondary)).child(r.ctx))
                .child(div().flex_none().w(binding_w).child(bind)),
        );
    }
    let search = div().on_mouse_down(MouseButton::Left, press(ask, Msg::Search)).child(text_field(
        t,
        k.query(),
        "Search keys",
        m.searching,
        false,
    ));
    let reset = div().flex().justify_end().child(
        button(t, "Reset to Default", false).cursor_pointer().on_mouse_down(MouseButton::Left, press(ask, Msg::Reset)),
    );
    column()
        .child(search)
        .child(card(t).py(px(metrics::GRID)).gap(px(metrics::GRID)).child(header).child(separator(t)).child(table))
        .children(k.warnings.iter().map(|w| alert(t, Icon::TriangleAlert, t.warn, w)))
        .child(reset)
        .child(if recording {
            hints(t, &[("Esc", "Cancel")])
        } else {
            hints(t, &[("↩", "Record"), ("Esc", "Cancel")])
        })
}

fn status(t: &Theme, m: &Model, ask: &Ask) -> Div {
    let p = m.prefs;
    column()
        .child(group(
            t,
            vec![
                number(t, ask, m, "Warn at", Field::WarnPercent, format!("{}% of the window", p.status.warn_percent)),
                number(t, ask, m, "Warn at tokens", Field::WarnTokens, grouped(p.status.warn_tokens)),
            ],
        ))
        .child(group(
            t,
            vec![
                number(t, ask, m, "Error at", Field::ErrPercent, format!("{}% of the window", p.status.err_percent)),
                number(t, ask, m, "Error at tokens", Field::ErrTokens, grouped(p.status.err_tokens)),
            ],
        ))
        .child(note(t, "A level is reached at its percent or its token count, whichever is lower."))
        .child(group(t, vec![switch_row(ask, t, m, "Wrap the footer", p.status.wrap, Switch::StatusWrap)]))
}

/// A token count with thousands separators: `270,000`.
pub fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::grouped;

    #[test]
    fn token_counts_group_by_thousands() {
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(1000), "1,000");
        assert_eq!(grouped(270_000), "270,000");
        assert_eq!(grouped(1_234_567), "1,234,567");
    }
}
