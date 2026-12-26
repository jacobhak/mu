//! Scenes of the Settings window (`mu-gui --shots`): each pane in a fixed state, the keys table searching, recording a
//! chord with a clash, the host picker on a second host, and a number the validator refused.
use super::{Build, Scene};
use crate::settings::keys::Table as Keys;
use crate::settings::model::{Editing, Facts, Field, Msg, Prefs};
use crate::theme::{self, Theme};
use crate::views::ViewCtx;
use crate::views::settings::{self as view, Ask, Model, Pane};
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, App, Window, div};
use mu_base::config::{KeySpec, MuDisplay, MuKeys, MuNotify, MuStatus};
use mu_base::custom::KeyState;
use mu_base::roles::RoleView;
use mu_base::web_search::{SearchBackend, WebSearch};
use mu_front::host::keys::{ChatgptLabel, CustomRow, KeyFacts, KeyRow, TargetKind};
use mu_front::host::mcp::{FoundRow, McpServers, ServerRow};
use mu_front::host::models::{RoleTable, SetRow, SetTable};
use mu_front::host::web::WebState;
use std::path::PathBuf;
use std::rc::Rc;

const AREA: &str = "Settings";

pub fn scenes() -> Vec<Scene> {
    let s = |name: &'static str, light: bool, build: Build| Scene {
        area: AREA,
        name,
        width: view::WIDTH,
        height: view::HEIGHT,
        light,
        build,
    };
    vec![
        s("Updates", false, |t, _, _| crate::updates::scene(t, false).into_any_element()),
        s("Updates busy", false, |t, _, _| crate::updates::scene(t, true).into_any_element()),
        s("accounts", false, accounts),
        s("models, second host", false, models_second_host),
        s("web search", false, web_search),
        s("mcp servers", false, mcp),
        s("memory", false, memory),
        s("appearance", true, appearance),
        s("transcript", true, transcript),
        s("notifications", false, notifications),
        s("keys, searching", false, keys_searching),
        s("keys, recording with a clash", false, keys_recording),
        s("status", false, status),
        s("status, a refused value", false, status_refused),
    ]
}

/// What a pane shows, as the window holds it.
struct State {
    hosts: Vec<String>,
    host: usize,
    prefs: Prefs,
    facts: Facts,
    keys: Keys,
    editing: Option<Editing>,
    searching: bool,
}

fn state() -> State {
    State {
        hosts: vec!["mu-mac".into()],
        host: 0,
        prefs: prefs(),
        facts: facts(),
        keys: Keys::new(&MuKeys::default()),
        editing: None,
        searching: false,
    }
}

fn prefs() -> Prefs {
    Prefs {
        display: MuDisplay::default(),
        notify: MuNotify::default(),
        status: MuStatus::default(),
        theme: "tokyo-night".into(),
        hide_thinking: true,
        smooth: true,
        gui: mu_base::config::MuGui::default(),
    }
}

fn facts() -> Facts {
    let keys = KeyFacts {
        rows: vec![
            KeyRow {
                id: "anthropic".into(),
                label: "Anthropic".into(),
                kind: TargetKind::Provider,
                env_hint: "ANTHROPIC_API_KEY".into(),
                stored: true,
                env_set: false,
                routes_chat: true,
            },
            KeyRow {
                id: "openai".into(),
                label: "OpenAI".into(),
                kind: TargetKind::Provider,
                env_hint: "OPENAI_API_KEY".into(),
                stored: false,
                env_set: true,
                routes_chat: false,
            },
            KeyRow {
                id: "exa".into(),
                label: "Exa (web search)".into(),
                kind: TargetKind::Search,
                env_hint: "EXA_API_KEY".into(),
                stored: false,
                env_set: false,
                routes_chat: false,
            },
        ],
        chatgpt: Some(ChatgptLabel {
            signed_in: true,
            plan_usage: true,
            label: "me@example.com".into(),
            added: "2026-11-01".into(),
        }),
        customs: vec![CustomRow { id: "lab".into(), label: "Lab".into(), keyless: false, state: KeyState::Saved }],
        error: None,
    };
    let roles = RoleTable {
        persistent: Vec::new(),
        set: "main".into(),
        path: PathBuf::from("models.toml"),
        roles: vec![
            role("default", Some("anthropic/opus-5:high")),
            role("task", Some("anthropic/sonnet-5:medium")),
            role("scout", Some("anthropic/haiku-5:off")),
            role("review", Some("anthropic/opus-5:high")),
        ],
        failover: Default::default(),
        wait_threshold: String::new(),
    };
    let sets = SetTable {
        sets: vec![
            SetRow { name: "main".into(), default: Some("opus-5".into()), active: true },
            SetRow { name: "cheap".into(), default: Some("haiku-5".into()), active: false },
        ],
        import_offer: true,
    };
    let web = WebState {
        current: Some(WebSearch::keyless(SearchBackend::Parallel, "2026-11-28T10:00:00Z".into())),
        keys: vec![],
    };
    let mcp = McpServers {
        servers: vec![
            server("github", "command", "user", "connected", true),
            server("filesystem", "command", "project", "off", false),
            server("linear", "http", "user", "needs login", true),
        ],
        warnings: vec![],
        found: vec![found("Claude Code", "github-tools"), found("Cursor", "filesystem-tools")],
        preview: None,
    };
    let memory = vec![memory_file("User memory", 1204, 8000), memory_file("This repository", 3390, 8000)];
    Facts {
        keys: Some(Ok(keys)),
        roles: Some(Ok(roles)),
        sets: Some(Ok(sets)),
        web: Some(Ok(web)),
        mcp: Some(Ok(mcp)),
        memory: Some(Ok(memory)),
        startup: Some(Ok(Default::default())),
    }
}

fn role(name: &str, value: Option<&str>) -> RoleView {
    RoleView {
        name: name.into(),
        purpose: String::new(),
        used_by: String::new(),
        value: value.map(str::to_string),
        fallback: None,
        unset: String::new(),
        agents: vec![],
        description: None,
        fallbacks: vec![],
        delegate: false,
        custom: false,
        other_sets: vec![],
    }
}

fn server(name: &str, kind: &str, level: &str, state: &str, enabled: bool) -> ServerRow {
    ServerRow {
        name: name.into(),
        kind_label: kind.into(),
        target: String::new(),
        level: level.into(),
        state: state.into(),
        enabled,
        needs_login: state == "needs login",
        wants_oauth: state == "needs login",
    }
}

fn found(tool: &str, name: &str) -> FoundRow {
    FoundRow { tool: tool.into(), name: name.into(), kind: "command".into(), target: String::new(), secrets: 0 }
}

fn memory_file(label: &str, size: u64, cap: u64) -> crate::views::memory::MemoryFile {
    crate::views::memory::MemoryFile { label: label.into(), path: PathBuf::from(label), size, cap }
}

/// The keys table with a clash: `toggle_thinking` takes Ctrl+O, which `toggle_expanded` has.
fn clashing_keys() -> MuKeys {
    let mut cfg = MuKeys::default();
    cfg.0.entry("chat".into()).or_default().insert("toggle_thinking".into(), KeySpec::Many(vec!["ctrl+o".into()]));
    cfg
}

fn render(t: &Theme, pane: Pane, st: &State) -> AnyElement {
    let ask: Ask = Rc::new(|_: Msg, _: &mut Window, _: &mut App| {});
    let model = Model {
        pane,
        hosts: st.hosts.clone(),
        host: st.host,
        prefs: &st.prefs,
        facts: &st.facts,
        keys: &st.keys,
        editing: st.editing.as_ref(),
        searching: st.searching,
        note: None,
        themes: theme::palette_names(),
        selected: None,
        scroll: None,
    };
    let c = ViewCtx { t, focused: true, dimmed: false, hints: super::hints() };
    div()
        .w(pt(view::WIDTH))
        .h(pt(view::HEIGHT))
        .bg(t.window)
        .text_color(t.text)
        .child(view::window(&c, &model, &ask))
        .into_any_element()
}

fn accounts(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    render(t, Pane::Accounts, &state())
}

fn models_second_host(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let mut st = state();
    st.hosts = vec!["mu-mac".into(), "devbox".into()];
    st.host = 1;
    render(t, Pane::Models, &st)
}

fn web_search(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    render(t, Pane::WebSearch, &state())
}

fn mcp(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    render(t, Pane::Mcp, &state())
}

fn memory(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    render(t, Pane::Memory, &state())
}

fn appearance(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    render(t, Pane::Appearance, &state())
}

fn transcript(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    render(t, Pane::Transcript, &state())
}

fn notifications(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    render(t, Pane::Notifications, &state())
}

fn keys_searching(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let mut st = state();
    st.searching = true;
    st.keys.set_query("think");
    render(t, Pane::Keys, &st)
}

fn keys_recording(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let mut st = state();
    st.keys = Keys::new(&clashing_keys());
    st.keys.set_query("thinking");
    st.keys.select(st.keys.rows().iter().position(|r| r.name == "toggle_thinking").unwrap_or(0));
    st.keys.start_recording();
    render(t, Pane::Keys, &st)
}

fn status(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    render(t, Pane::Status, &state())
}

fn status_refused(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let mut st = state();
    st.editing = Some(Editing {
        field: Field::ErrPercent,
        draft: "150".into(),
        error: Some("Enter a percentage above 0 and up to 100.".into()),
    });
    render(t, Pane::Status, &st)
}
