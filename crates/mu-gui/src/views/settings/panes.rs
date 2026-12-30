//! The Settings panes' contents. Each pane is grouped forms (the owner: forms are grouped forms). A
//! row that opens a setup flow shows a chevron; a row that is a value or a switch is edited in place: a switch
//! toggles on a click, a number becomes a field on a click, a theme applies on a click. A pane that stores data on a
//! host starts with the host picker, and its rows are the host's data.
use super::{Ask, Model, Pane, press, pressed};
use crate::settings::model::{At, BASH_TAIL, Choice, DIFF_CUT, Field, Loaded, Msg, Row, Switch, TEXT_CUT};
use crate::theme::{Theme, metrics, ty};
use crate::ux::buttons::{ButtonFocus, ButtonItem};
use crate::ux::press::KeyRoute;
use crate::views::{
    Icon, ViewCtx, button, card, form_group, icon, key_hint_inline, meta, popup_button, row, row_fg, scroll_list,
    separator, shortcut, small, switch, text_field, titled_group, ui,
};
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, Div, Hsla, SharedString, div};
use mu_base::config::NotifyKind;
use mu_base::custom::KeyState;
use mu_base::web_search;
use mu_front::host::keys::{ChatgptLabel, CustomRow, KeyRow};

/// Tracks the sequential index of interactive controls on a pane so keyboard focus and `actions()` stay in lockstep.
struct RowCursor {
    idx: usize,
    selected: Option<usize>,
}

impl RowCursor {
    fn new(selected: Option<usize>) -> Self {
        Self { idx: 0, selected }
    }

    fn next_selected(&mut self) -> bool {
        let on = self.selected == Some(self.idx);
        self.idx += 1;
        on
    }
}

/// Returns the ordered interactive `Msg`s for the current non-Keys pane (in exact visual order).
pub fn actions(m: &Model) -> Vec<Msg> {
    let mut out = Vec::new();
    if m.pane.stores_on_host() {
        out.push(Msg::NextHost);
    }
    match m.pane {
        Pane::Accounts => {
            if let Some(Ok(k)) = &m.facts.keys {
                out.push(Msg::Open(Row::ChatGpt));
                for r in &k.rows {
                    let label = format!("API key: {}", r.label);
                    out.push(Msg::OpenAt(Row::ApiKey, label));
                }
                for c in &k.customs {
                    let item = format!("Edit custom endpoint: {}", c.label);
                    out.push(Msg::OpenAt(Row::Custom, item));
                }
                out.push(Msg::Open(Row::AddCustom));
                out.push(Msg::Open(Row::Dependencies));
                if let Some(Ok(s)) = &m.facts.startup {
                    let any = s.import_offer.is_some() || s.pi_import_offer.is_some();
                    if any {
                        out.push(Msg::Open(Row::ImportOffer));
                    }
                }
                out.push(Msg::Open(Row::LogOut));
                out.push(Msg::Open(Row::LogIn));
            }
        }
        Pane::Models => {
            if let Some(Ok(r)) = &m.facts.roles {
                for role in &r.roles {
                    out.push(Msg::OpenAt(Row::Role, format!("@{}", role.name)));
                }
            }
            if let Some(Ok(_)) = &m.facts.sets {
                out.push(Msg::Open(Row::Sets));
            }
        }
        Pane::WebSearch => {
            if let Some(Ok(_)) = &m.facts.web {
                out.push(Msg::Open(Row::WebBackend));
            }
        }
        Pane::Mcp => {
            if let Some(Ok(s)) = &m.facts.mcp {
                for r in &s.servers {
                    out.push(Msg::OpenAt(Row::McpServer, r.name.clone()));
                }
                out.push(Msg::Open(Row::McpAdd));
                out.push(Msg::Open(Row::McpImport));
                if let Some(Ok(st)) = &m.facts.startup {
                    let waiting: usize = st.untrusted_mcp.iter().map(|f| f.servers.len()).sum();
                    if waiting > 0 {
                        out.push(Msg::Open(Row::TrustOffer));
                    }
                }
            }
        }
        Pane::Memory => {
            if let Some(Ok(files)) = &m.facts.memory {
                for f in files {
                    out.push(Msg::OpenAt(Row::MemoryFile, f.label.clone()));
                }
                out.push(Msg::Open(Row::MemoryHistory));
            }
        }
        Pane::Appearance => {
            for name in &m.themes {
                out.push(Msg::Theme(name));
            }
            out.extend([
                Msg::Begin(Field::Zoom),
                Msg::Cycle(Choice::AgentList),
                Msg::Cycle(Choice::AgentGroup),
                Msg::Begin(Field::ProjectRows),
                Msg::Cycle(Choice::JumpCounts),
                Msg::Toggle(Switch::NumberHints),
                Msg::Toggle(Switch::ShortcutHints),
                Msg::Cycle(Choice::OpenSession),
                Msg::Begin(Field::MinTileWidth),
                Msg::Cycle(Choice::CloseAgent),
                Msg::Toggle(Switch::CloseTileOnStop),
                Msg::Cycle(Choice::AskLayout),
            ]);
        }
        Pane::Transcript => {
            out.extend([
                Msg::Toggle(Switch::Fold),
                Msg::Toggle(Switch::HideThinking),
                Msg::Toggle(Switch::Smooth),
                Msg::Begin(Field::BashTail),
                Msg::Begin(Field::DiffCut),
                Msg::Begin(Field::TextCut),
            ]);
        }
        Pane::Notifications => {
            for k in [
                NotifyKind::Request,
                NotifyKind::TurnEnd,
                NotifyKind::TurnFailed,
                NotifyKind::JobDone,
                NotifyKind::Locked,
            ] {
                out.push(Msg::Toggle(Switch::Notify(k)));
            }
        }
        Pane::Status => {
            out.extend([
                Msg::Begin(Field::WarnPercent),
                Msg::Begin(Field::WarnTokens),
                Msg::Begin(Field::ErrPercent),
                Msg::Begin(Field::ErrTokens),
                Msg::Toggle(Switch::StatusWrap),
            ]);
        }
        Pane::Keys => {}
    }
    out
}

/// The pane's column: a form at most `PALETTE_W` wide, centred in the window.
pub fn view(c: &ViewCtx, m: &Model, ask: &Ask) -> AnyElement {
    let t = c.t;
    let mut cur = RowCursor::new(m.selected);
    let host = m.pane.stores_on_host().then(|| host_picker(t, m, ask, cur.next_selected()));
    let body = match m.pane {
        Pane::Accounts => accounts(t, m, ask, &mut cur),
        Pane::Models => models(t, m, ask, &mut cur),
        Pane::WebSearch => web_search_pane(t, m, ask, &mut cur),
        Pane::Mcp => mcp(t, m, ask, &mut cur),
        Pane::Memory => memory(t, m, ask, &mut cur),
        Pane::Appearance => appearance(t, m, ask, &mut cur),
        Pane::Transcript => transcript(t, m, ask, &mut cur),
        Pane::Notifications => notifications(t, m, ask, &mut cur),
        Pane::Keys => keys(t, m, ask),
        Pane::Status => status(t, m, ask, &mut cur),
    };
    let body = match host {
        Some(h) => column().child(h).child(body),
        None => body,
    };
    let body = body.children(m.note.filter(|n| n.at.is_none()).map(|n| crate::ux::note_line(t, &n.note)));
    let body = if m.pane != Pane::Keys {
        let keys: &[(&'static str, &'static str)] = if m.editing.is_some() {
            &[("Enter", "Save"), ("Esc", "Discard")]
        } else {
            &[("↑↓", "Move"), ("Enter", "Select"), ("C-Tab", "Pane"), ("Esc", "Close")]
        };
        body.child(hints(t, keys))
    } else {
        body
    };
    div()
        .flex()
        .justify_center()
        .px(pt(metrics::PAD_WIDE))
        .py(pt(metrics::PAD_WIDE))
        .child(div().w(pt(metrics::PALETTE_W)).flex_none().child(body))
        .into_any_element()
}

fn column() -> Div {
    div().flex().flex_col().gap(pt(metrics::PAD))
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
        .gap(pt(metrics::STACK))
        .min_h(pt(metrics::CONTROL_H))
        .px(pt(metrics::PAD))
        .py(pt(metrics::GRID))
        .child(div().flex_1().min_w_0().child(label.into()))
        .child(div().flex_none().flex().items_center().gap(pt(metrics::GRID)).child(control))
}

/// A form row's trailing value: text in `secondary`, then the chevron of a row that opens a flow.
fn value(t: &Theme, v: &str, chevron: bool) -> Div {
    div()
        .flex()
        .items_center()
        .gap(pt(metrics::GRID))
        .child(ui(t).text_color(t.secondary).child(v.to_string()))
        .when(chevron, |d| d.child(icon(Icon::ChevronRight, ty::SUBHEADLINE, t.tertiary)))
}

fn focus_row(t: &Theme, on: bool, el: Div) -> Div {
    el.when(on, |d| d.bg(t.fill))
}

/// A row that opens a flow: its value and a chevron; a click starts the flow.
fn open(t: &Theme, ask: &Ask, m: &Model, row: Row, label: impl Into<SharedString>, v: &str, on: bool) -> Div {
    let at = At::Open(row, None);
    noted(t, m, at, focus_row(t, on, pressed(row_of(t, label, value(t, v, true)), ask, Msg::Open(row))))
}

/// `row`, with the note under it when the last click that left a note was on it.
fn noted(t: &Theme, m: &Model, at: At, row: Div) -> Div {
    match m.note.filter(|n| n.at.as_ref() == Some(&at)) {
        Some(n) => column().child(row).child(crate::ux::note_line(t, &n.note)),
        None => row,
    }
}

/// A row of one item: the flow opens on the row of the picker whose label begins with `item`.
#[allow(clippy::too_many_arguments)]
fn open_item(
    t: &Theme,
    ask: &Ask,
    m: &Model,
    row: Row,
    item: String,
    label: impl Into<SharedString>,
    v: &str,
    on: bool,
) -> Div {
    let at = At::Open(row, Some(item.clone()));
    let line = focus_row(t, on, pressed(row_of(t, label, value(t, v, true)), ask, Msg::OpenAt(row, item)));
    noted(t, m, at, line)
}

/// A row with a value and no chevron: a fact.
fn fact(t: &Theme, label: impl Into<SharedString>, v: &str) -> Div {
    row_of(t, label, value(t, v, false))
}

/// A row that toggles a switch on a click.
fn switch_row(
    ask: &Ask,
    t: &Theme,
    m: &Model,
    label: impl Into<SharedString>,
    on_val: bool,
    sw: Switch,
    sel: bool,
) -> Div {
    let line = focus_row(t, sel, pressed(row_of(t, label, switch(t, on_val)), ask, Msg::Toggle(sw)));
    noted(t, m, At::Switch(sw), line)
}

/// A number edited in place: a click makes it a field; Enter writes it, Esc cancels, and a refused value keeps the
/// field open with the validator's message under it.
fn number(t: &Theme, ask: &Ask, m: &Model, label: &'static str, field: Field, shown: String, on: bool) -> Div {
    match m.editing.filter(|e| e.field == field) {
        Some(e) => column()
            .child(row_of(t, label, text_field(t, &e.draft, "", true)))
            .children(e.error.as_deref().map(|why| alert(t, Icon::CircleAlert, t.err, why))),
        None => focus_row(t, on, pressed(row_of(t, label, value(t, &shown, false)), ask, Msg::Begin(field))),
    }
}

fn note(t: &Theme, s: &str) -> Div {
    meta(t).px(pt(metrics::PAD)).child(s.to_string())
}

/// One line with an icon in `color`: a refused value, a config warning.
fn alert(t: &Theme, i: Icon, color: Hsla, why: &str) -> Div {
    div()
        .flex()
        .items_center()
        .gap(pt(metrics::GRID))
        .px(pt(metrics::PAD))
        .child(icon(i, ty::CALLOUT, color))
        .child(meta(t).flex_1().min_w_0().text_color(color).child(why.to_string()))
}

/// The dialog's buttons, trailing: the leading one, then the primary one.
fn buttons(
    t: &Theme,
    ask: &Ask,
    leading: (Row, &'static str),
    primary: (Row, &'static str),
    cur: &mut RowCursor,
) -> Div {
    let on_lead = cur.next_selected();
    let _on_prim = cur.next_selected();
    let focus = if on_lead { ButtonFocus::at(0) } else { ButtonFocus::default() };
    let key = KeyRoute::Nav("Tab + arrows + Enter in Settings");
    let items = vec![
        ButtonItem {
            label: leading.1.into(),
            action: Msg::Open(leading.0),
            id: ("settings-button", 0),
            selector: None,
            key,
        },
        ButtonItem {
            label: primary.1.into(),
            action: Msg::Open(primary.0),
            id: ("settings-button", 1),
            selector: None,
            key,
        },
    ];
    crate::ux::buttons::row(t, true, focus, items, Some(ask))
}

/// Key hints under a list, as the palette's footer draws them.
fn hints(t: &Theme, keys: &[(&'static str, &'static str)]) -> Div {
    div().flex().flex_none().items_center().gap(pt(metrics::STACK)).children(keys.iter().map(|(k, what)| {
        div()
            .flex()
            .items_center()
            .gap(pt(metrics::GRID))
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
fn host_picker(t: &Theme, m: &Model, ask: &Ask, on: bool) -> Div {
    let name = match m.hosts.get(m.host) {
        Some(h) if *h == mu_common::host::name() => "local".to_string(),
        Some(h) => h.clone(),
        None => "none".to_string(),
    };
    group(t, vec![focus_row(t, on, row_of(t, "Host", pressed(popup_button(t, &name), ask, Msg::NextHost)))])
}

fn accounts(t: &Theme, m: &Model, ask: &Ask, cur: &mut RowCursor) -> Div {
    loaded(t, &m.facts.keys, |k| {
        let mut first =
            vec![open(t, ask, m, Row::ChatGpt, "ChatGPT", &chatgpt(k.chatgpt.as_ref()), cur.next_selected())];
        first.extend(k.rows.iter().map(|r| {
            let label = format!("API key: {}", r.label);
            open_item(t, ask, m, Row::ApiKey, label.clone(), label, &key_value(r), cur.next_selected())
        }));
        first.extend(k.customs.iter().map(|c| {
            let item = format!("Edit custom endpoint: {}", c.label);
            open_item(
                t,
                ask,
                m,
                Row::Custom,
                item,
                format!("Custom endpoint: {}", c.label),
                custom_value(c),
                cur.next_selected(),
            )
        }));
        let mut second = vec![open(
            t,
            ask,
            m,
            Row::AddCustom,
            "Add a custom endpoint…",
            "guided: address, key, models",
            cur.next_selected(),
        )];
        second.push(open(
            t,
            ask,
            m,
            Row::Dependencies,
            "Optional dependencies…",
            "runtime CLIs, gateways and prediction data",
            cur.next_selected(),
        ));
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
                    cur.next_selected(),
                ));
            }
        }
        column().child(group(t, first)).child(group(t, second)).child(buttons(
            t,
            ask,
            (Row::LogOut, "Log Out…"),
            (Row::LogIn, "Log In…"),
            cur,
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

fn models(t: &Theme, m: &Model, ask: &Ask, cur: &mut RowCursor) -> Div {
    let roles = loaded(t, &m.facts.roles, |r| {
        group(
            t,
            r.roles
                .iter()
                .map(|role| {
                    let label = format!("@{}", role.name);
                    open_item(
                        t,
                        ask,
                        m,
                        Row::Role,
                        label.clone(),
                        label,
                        role.value.as_deref().unwrap_or("not set"),
                        cur.next_selected(),
                    )
                })
                .collect(),
        )
    });
    let sets = loaded(t, &m.facts.sets, |s| {
        let active =
            s.sets.iter().find(|r| r.active).map_or("none active".to_string(), |r| format!("{} · active", r.name));
        group(t, vec![open(t, ask, m, Row::Sets, "Sets", &active, cur.next_selected())])
    });
    column().child(titled_group(t, "Model Roles", roles)).child(titled_group(t, "Model Sets", sets))
}

fn web_search_pane(t: &Theme, m: &Model, ask: &Ask, cur: &mut RowCursor) -> Div {
    loaded(t, &m.facts.web, |w| {
        let (backend, approved) = match &w.current {
            Some(c) => (web_search::label(c.backend, c.keyless).to_string(), c.approved.clone()),
            None => ("Not configured".to_string(), None),
        };
        let mut out = column()
            .child(group(t, vec![open(t, ask, m, Row::WebBackend, "Backend", &backend, cur.next_selected())]))
            .child(note(t, "Claude Code, Codex CLI and Antigravity use their own search regardless of this setting."));
        if let Some(a) = approved {
            out = out.child(group(t, vec![fact(t, "Approved", a.get(..10).unwrap_or(a.as_str()))]));
        }
        out
    })
}

fn mcp(t: &Theme, m: &Model, ask: &Ask, cur: &mut RowCursor) -> Div {
    loaded(t, &m.facts.mcp, |s| {
        let mut out = column();
        if !s.servers.is_empty() {
            let rows = s
                .servers
                .iter()
                .map(|r| {
                    let state = if r.enabled { r.state.as_str() } else { "off" };
                    let detail = format!("{} · {} · {state}", r.kind_label, r.level);
                    open_item(t, ask, m, Row::McpServer, r.name.clone(), r.name.clone(), &detail, cur.next_selected())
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
            open(t, ask, m, Row::McpAdd, "Add a server…", "guided: discovered, popular or custom", cur.next_selected()),
            open(t, ask, m, Row::McpImport, "Import from other tools…", &found, cur.next_selected()),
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
                    cur.next_selected(),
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

fn memory(t: &Theme, m: &Model, ask: &Ask, cur: &mut RowCursor) -> Div {
    loaded(t, &m.facts.memory, |files| {
        let mut out = column();
        if !files.is_empty() {
            let rows = files
                .iter()
                .map(|f| {
                    let detail = format!("{}/{}", f.size, f.cap);
                    open_item(
                        t,
                        ask,
                        m,
                        Row::MemoryFile,
                        f.label.clone(),
                        f.label.clone(),
                        &detail,
                        cur.next_selected(),
                    )
                })
                .collect();
            out = out.child(group(t, rows));
        }
        out.child(group(
            t,
            vec![open(t, ask, m, Row::MemoryHistory, "History", "last 50 commits", cur.next_selected())],
        ))
    })
}

fn appearance(t: &Theme, m: &Model, ask: &Ask, cur: &mut RowCursor) -> Div {
    let rows = m
        .themes
        .iter()
        .map(|name| {
            let current = if *name == m.prefs.theme { "current" } else { "" };
            focus_row(
                t,
                cur.next_selected(),
                pressed(row_of(t, *name, value(t, current, false)), ask, Msg::Theme(name)),
            )
        })
        .collect();
    let p = m.prefs;
    let per_project = if p.gui.project_rows == 0 { "All".to_string() } else { p.gui.project_rows.to_string() };
    let hints =
        if crate::keys::mac() { "Show numbers while ⌘ is held" } else { "Show numbers while Ctrl+Shift is held" };
    column()
        .child(titled_group(t, "Theme", group(t, rows)))
        .child(titled_group(
            t,
            "Size",
            group(
                t,
                vec![number(t, ask, m, "Zoom (percent)", Field::Zoom, p.gui.zoom.to_string(), cur.next_selected())],
            ),
        ))
        .child(titled_group(
            t,
            "Agent List",
            group(
                t,
                vec![
                    choice(t, ask, m, "Agents listed", Choice::AgentList, cur.next_selected()),
                    choice(t, ask, m, "Group agents", Choice::AgentGroup, cur.next_selected()),
                    number(
                        t,
                        ask,
                        m,
                        "Agents per project (grouped)",
                        Field::ProjectRows,
                        per_project,
                        cur.next_selected(),
                    ),
                    choice(t, ask, m, "Number keys count", Choice::JumpCounts, cur.next_selected()),
                    switch_row(ask, t, m, hints, p.gui.number_hints, Switch::NumberHints, cur.next_selected()),
                    switch_row(
                        ask,
                        t,
                        m,
                        "Show shortcut hints",
                        p.gui.shortcut_hints,
                        Switch::ShortcutHints,
                        cur.next_selected(),
                    ),
                ],
            ),
        ))
        .child(titled_group(
            t,
            "Opening Sessions",
            group(
                t,
                vec![
                    choice(t, ask, m, "Open a session", Choice::OpenSession, cur.next_selected()),
                    number(
                        t,
                        ask,
                        m,
                        "Narrowest tile (points)",
                        Field::MinTileWidth,
                        p.gui.min_tile_width.to_string(),
                        cur.next_selected(),
                    ),
                    choice(t, ask, m, "Closing an idle agent's tile", Choice::CloseAgent, cur.next_selected()),
                    switch_row(
                        ask,
                        t,
                        m,
                        "Stop Agent closes its tile",
                        p.gui.close_tile_on_stop,
                        Switch::CloseTileOnStop,
                        cur.next_selected(),
                    ),
                ],
            ),
        ))
        .child(titled_group(
            t,
            "Questions",
            group(t, vec![choice(t, ask, m, "Show a picture or document", Choice::AskLayout, cur.next_selected())]),
        ))
}

/// A setting of a few words: its word as a pop-up button; a click steps to the next and saves it.
fn choice(t: &Theme, ask: &Ask, m: &Model, label: &'static str, c: Choice, on: bool) -> Div {
    let word = c.label(m.prefs.word(c));
    focus_row(t, on, pressed(row_of(t, label, popup_button(t, word)), ask, Msg::Cycle(c)))
}

fn transcript(t: &Theme, m: &Model, ask: &Ask, cur: &mut RowCursor) -> Div {
    let p = m.prefs;
    column()
        .child(group(
            t,
            vec![
                switch_row(ask, t, m, "Fold tool output by default", p.folded(), Switch::Fold, cur.next_selected()),
                switch_row(
                    ask,
                    t,
                    m,
                    "Hide thinking blocks by default",
                    p.hide_thinking,
                    Switch::HideThinking,
                    cur.next_selected(),
                ),
                switch_row(ask, t, m, "Smooth streaming", p.smooth, Switch::Smooth, cur.next_selected()),
            ],
        ))
        .child(titled_group(
            t,
            "Cut Lengths",
            group(
                t,
                vec![
                    number(
                        t,
                        ask,
                        m,
                        "Bash output",
                        Field::BashTail,
                        lines(p.display.bash_tail.unwrap_or(BASH_TAIL)),
                        cur.next_selected(),
                    ),
                    number(
                        t,
                        ask,
                        m,
                        "Diff lines",
                        Field::DiffCut,
                        lines(p.display.diff_cut.unwrap_or(DIFF_CUT)),
                        cur.next_selected(),
                    ),
                    number(
                        t,
                        ask,
                        m,
                        "Tool output",
                        Field::TextCut,
                        lines(p.display.text_cut.unwrap_or(TEXT_CUT)),
                        cur.next_selected(),
                    ),
                ],
            ),
        ))
}

fn lines(n: usize) -> String {
    crate::ux::copy::count(n, "line", "lines")
}

fn notifications(t: &Theme, m: &Model, ask: &Ask, cur: &mut RowCursor) -> Div {
    let rows = [
        ("A request needs you", NotifyKind::Request),
        ("A turn you started finished", NotifyKind::TurnEnd),
        ("A turn failed", NotifyKind::TurnFailed),
        ("A background job finished", NotifyKind::JobDone),
        ("A sealed agent needs unlocking", NotifyKind::Locked),
    ]
    .into_iter()
    .map(|(label, k)| switch_row(ask, t, m, label, m.prefs.notify.wants(k), Switch::Notify(k), cur.next_selected()))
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
    let context_w = pt(metrics::PALETTE_W / 5.0);
    let binding_w = pt(metrics::PALETTE_W / 4.0);
    let header = div()
        .flex()
        .items_center()
        .gap(pt(metrics::COLUMN))
        .px(pt(metrics::PAD))
        .child(small(t).flex_1().min_w_0().child("Action"))
        .child(small(t).w(context_w).child("Context"))
        .child(small(t).w(binding_w).child("Binding"));
    let shown: Vec<usize> = k.shown().into_iter().collect();
    // The table scrolls to the selected row as the keys move it.
    let mut table = scroll_list("settings-keys", shown.iter().position(|i| selected == Some(*i)))
        .max_h(pt(metrics::ROW_H * 14.0))
        .gap(pt(metrics::GRID));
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
                .gap(pt(metrics::GRID))
                .child(key_hint_inline(t, &r.label).text_color(fg(t.secondary)))
                .children(
                    r.overridden.then(|| small(t).text_color(fg(t.tertiary)).child(format!("default {}", r.default))),
                )
        };
        table = table.child(pressed(
            row(t, on, true)
                .py(pt(metrics::GRID))
                .child(crate::ux::press::truncated(
                    crate::ux::press::item_id("key-name", i),
                    div().flex_1().child(r.name.replace('_', " ")),
                    r.name.replace('_', " "),
                ))
                .child(small(t).w(context_w).text_color(fg(t.secondary)).child(r.ctx))
                .child(div().flex_none().w(binding_w).child(bind)),
            ask,
            Msg::Record(i),
        ));
    }
    let search = crate::ux::press::surface_down(div(), press(ask, Msg::Search)).child(text_field(
        t,
        k.query(),
        "Search keys",
        m.searching,
    ));
    let reset = div().flex().justify_end().child(match k.resettable() {
        // gate: allow(raw-button) lone reset button in the Keys pane
        Ok(r) => pressed(button(t, format!("Reset {} to Default", r.name.replace('_', " ")), false), ask, Msg::Reset),
        Err(why) => div().child(crate::ux::press::tip(
            // gate: allow(raw-button) lone reset button in the Keys pane (disabled)
            crate::ux::press::disabled(t, "settings-keys-reset", button(t, "Reset to Default", false)),
            why.reason().to_string(),
        )),
    });
    column()
        .child(search)
        .child(card(t).py(pt(metrics::GRID)).gap(pt(metrics::GRID)).child(header).child(separator(t)).child(table))
        .children(k.warnings.iter().map(|w| alert(t, Icon::TriangleAlert, t.warn, w)))
        .child(reset)
        .child(if recording {
            hints(t, &[("Esc", "Cancel")])
        } else {
            hints(t, &[("Enter", "Record"), ("Delete", "Reset"), ("Esc", "Close")])
        })
}

fn status(t: &Theme, m: &Model, ask: &Ask, cur: &mut RowCursor) -> Div {
    let p = m.prefs;
    column()
        .child(group(
            t,
            vec![
                number(
                    t,
                    ask,
                    m,
                    "Warn at",
                    Field::WarnPercent,
                    format!("{}% of the window", p.status.warn_percent),
                    cur.next_selected(),
                ),
                number(
                    t,
                    ask,
                    m,
                    "Warn at tokens",
                    Field::WarnTokens,
                    grouped(p.status.warn_tokens),
                    cur.next_selected(),
                ),
            ],
        ))
        .child(group(
            t,
            vec![
                number(
                    t,
                    ask,
                    m,
                    "Error at",
                    Field::ErrPercent,
                    format!("{}% of the window", p.status.err_percent),
                    cur.next_selected(),
                ),
                number(
                    t,
                    ask,
                    m,
                    "Error at tokens",
                    Field::ErrTokens,
                    grouped(p.status.err_tokens),
                    cur.next_selected(),
                ),
            ],
        ))
        .child(note(t, "A level is reached at its percent or its token count, whichever is lower."))
        .child(group(
            t,
            vec![switch_row(ask, t, m, "Wrap the footer", p.status.wrap, Switch::StatusWrap, cur.next_selected())],
        ))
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
