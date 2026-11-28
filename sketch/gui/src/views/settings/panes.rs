//! The Settings panes' contents (gui-wireframes 7f). Each pane is grouped forms (owner: forms are grouped forms); a
//! row that opens a flow shows a chevron, and a row that is a value or a switch is edited in place. A pane that
//! stores data on a host starts with the host picker.
use super::Pane;
use crate::theme::{Theme, metrics};
use crate::views::setup::{buttons, group, hints, value};
use crate::views::{
    ViewCtx, button, card, form_row, meta, popup_button, row, row_fg, separator, shortcut, small, switch, text_field,
    titled_group, ui,
};
use gpui::prelude::*;
use gpui::{AnyElement, Div, div, px};

/// The pane's column: a form at most `PALETTE_W` wide, centred in the window.
pub fn view(c: &ViewCtx, pane: Pane) -> AnyElement {
    let t = c.t;
    let body = match pane {
        Pane::Accounts => accounts(t),
        Pane::Models => models(t),
        Pane::WebSearch => web_search(t),
        Pane::Mcp => mcp(t),
        Pane::Memory => memory(t),
        Pane::Appearance => appearance(t),
        Pane::Transcript => transcript(t),
        Pane::Notifications => notifications(t),
        Pane::Keys => keys(t),
        Pane::Status => status(t),
    };
    let body = if pane.stores_on_host() { column().child(host_picker(t)).child(body) } else { body };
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

/// The host picker: which host the pane edits, a pop-up button at the top.
fn host_picker(t: &Theme) -> Div {
    group(t, vec![form_row(t, "Host", popup_button(t, "local"))])
}

/// A row whose value is text and whose chevron says it opens a flow.
fn open(t: &Theme, label: &'static str, v: &'static str) -> Div {
    form_row(t, label, value(t, v, true))
}

/// A row with a value and no chevron: a fact.
fn fact(t: &Theme, label: &'static str, v: &'static str) -> Div {
    form_row(t, label, value(t, v, false))
}

fn toggle(t: &Theme, label: &'static str, on: bool) -> Div {
    form_row(t, label, switch(t, on))
}

/// A group under its title.
fn titled(t: &Theme, s: &'static str, g: Div) -> Div {
    titled_group(t, s, g)
}

fn note(t: &Theme, s: &'static str) -> Div {
    meta(t).px(px(metrics::PAD)).child(s)
}

fn accounts(t: &Theme) -> Div {
    column()
        .child(group(
            t,
            vec![
                open(t, "ChatGPT", "me@example.com"),
                open(t, "Anthropic (omp)", "sign in with the gateway"),
                open(t, "API key: Anthropic", "key saved · chat"),
                open(t, "API key: OpenAI", "$OPENAI_API_KEY is set"),
                open(t, "API key: Exa (web search)", "not set"),
                open(t, "Custom endpoint: Lab", "address, key, models, reasoning"),
            ],
        ))
        .child(group(t, vec![open(t, "Add a custom endpoint…", "guided: address, key, models")]))
        .child(buttons(t, &["Log Out…"], Some("Log In…")))
}

fn models(t: &Theme) -> Div {
    column()
        .child(titled(
            t,
            "Model Roles",
            group(
                t,
                vec![
                    open(t, "@default", "opus-5 · high"),
                    open(t, "@task", "sonnet-5 · medium"),
                    open(t, "@scout", "haiku-5 · off"),
                    open(t, "@review", "opus-5 · high · fallback @default"),
                ],
            ),
        ))
        .child(titled(
            t,
            "Model Sets",
            group(
                t,
                vec![open(t, "Sets", "main · active"), form_row(t, "Import from omp", button(t, "Import", false))],
            ),
        ))
}

fn web_search(t: &Theme) -> Div {
    column()
        .child(group(t, vec![open(t, "Backend", "Parallel (no key)")]))
        .child(note(t, "Nothing is contacted until you choose."))
        .child(group(t, vec![fact(t, "Approved", "2026-11-28")]))
}

fn mcp(t: &Theme) -> Div {
    column()
        .child(group(
            t,
            vec![
                open(t, "github", "command · user · connected"),
                open(t, "filesystem", "command · project · off"),
                open(t, "linear", "http · user · needs login"),
            ],
        ))
        .child(group(
            t,
            vec![
                open(t, "Add a server…", "guided: discovered, popular or custom"),
                open(t, "Import from other tools…", "2 found: Claude Code, Cursor"),
            ],
        ))
        .child(group(t, vec![form_row(t, "Project servers", button(t, "Trust…", false))]))
        .child(note(t, "Servers in .omp/mcp.json start once you trust them."))
}

fn memory(t: &Theme) -> Div {
    column()
        .child(group(t, vec![open(t, "User memory", "1204/8000"), open(t, "This repository", "3390/8000")]))
        .child(titled(
            t,
            "Notes",
            group(t, vec![open(t, "gui-design-decisions", "How to work on the mu desktop app design")]),
        ))
        .child(group(t, vec![open(t, "History", "last 50 commits")]))
}

fn appearance(t: &Theme) -> Div {
    column().child(titled(
        t,
        "Theme",
        group(
            t,
            vec![
                fact(t, "catppuccin", "dark · current"),
                fact(t, "tokyo-night", "dark"),
                fact(t, "catppuccin-latte", "light"),
                fact(t, "flexoki-light", "light"),
                fact(t, "solarized-dark", "dark · ~/.mu/themes"),
            ],
        ),
    ))
}

fn transcript(t: &Theme) -> Div {
    column()
        .child(group(
            t,
            vec![
                toggle(t, "Fold tool output by default", false),
                toggle(t, "Hide thinking blocks by default", true),
                toggle(t, "Smooth streaming", true),
            ],
        ))
        .child(titled(
            t,
            "Cut Lengths",
            group(
                t,
                vec![
                    fact(t, "Bash output", "10 lines"),
                    fact(t, "Diff lines", "40 lines"),
                    fact(t, "Tool output", "10 lines"),
                ],
            ),
        ))
}

fn notifications(t: &Theme) -> Div {
    column()
        .child(group(
            t,
            vec![
                toggle(t, "A request needs you", true),
                toggle(t, "A turn you started finished", true),
                toggle(t, "A turn failed", false),
                toggle(t, "A background job finished", false),
                toggle(t, "A sealed agent needs unlocking", false),
            ],
        ))
        .child(note(t, "A notification leads with the session: its title, then its host."))
}

/// The keys table: a search field, the columns, the rows. The highlighted row is recording a new binding.
fn keys(t: &Theme) -> Div {
    const ROWS: [(&str, &str, &str); 14] = [
        ("Quit", "app", "s-q"),
        ("Queue follow-up", "chat", "C-q"),
        ("Abort turn", "chat", "Esc"),
        ("Cycle thinking", "chat", "S-Tab"),
        ("Toggle thinking", "chat", "C-t"),
        ("Toggle expanded output", "chat", "C-o"),
        ("Model picker", "chat", "M-m"),
        ("Edit prompt in editor", "chat", "C-g"),
        ("Reply picker", "chat", "C-r"),
        ("Complete", "chat", "Tab"),
        ("Submit", "editor", "RET"),
        ("Kill to end of line", "editor", "C-k"),
        ("Close", "jobs", "Esc"),
        ("Kill job", "jobs", "x"),
    ];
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
    let mut table = div().flex().flex_col().gap(px(metrics::GRID));
    for (i, (action, ctx, binding)) in ROWS.into_iter().enumerate() {
        let on = i == 2;
        let fg = |c| row_fg(t, on, true, c);
        let bind = if on {
            ui(t).text_color(fg(t.on_selection)).child("Press new keys…")
        } else {
            shortcut(t, binding).text_color(fg(t.secondary))
        };
        table = table.child(
            row(t, on, true)
                .py(px(metrics::GRID))
                .child(div().flex_1().min_w_0().truncate().child(action))
                .child(small(t).w(context_w).text_color(fg(t.secondary)).child(ctx))
                .child(div().flex_none().w(binding_w).child(bind)),
        );
    }
    column()
        .child(text_field(t, "", "Search keys", false, false))
        .child(card(t).py(px(metrics::GRID)).gap(px(metrics::GRID)).child(header).child(separator(t)).child(table))
        .child(buttons(t, &["Reset to Default"], None))
        .child(hints(t, &[("↩", "Record"), ("Esc", "Cancel")]))
}

fn status(t: &Theme) -> Div {
    column()
        .child(group(t, vec![fact(t, "Warn at", "50% of the window"), fact(t, "Warn at tokens", "270,000")]))
        .child(group(t, vec![fact(t, "Error at", "70% of the window"), fact(t, "Error at tokens", "500,000")]))
        .child(note(t, "A level is reached at its percent or its token count, whichever is lower."))
        .child(group(t, vec![toggle(t, "Wrap the footer", false)]))
}
