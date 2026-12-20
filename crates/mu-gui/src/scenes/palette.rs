//! Scenes of the palette area (`mu-gui --shots`): the agent palette, the full palette (its sections, a filtered
//! list, no result), and the palettes narrowed to one list (`/resume`, `/copy`, the view picker, saving a layout).
use super::{Build, Scene};
use crate::launch::AgentRow;
use crate::palette::{self, Item, Kind, Mode, Palette, RecentSession};
use crate::theme::{Theme, metrics};
use crate::views::ViewCtx;
use crate::views::palette as palette_view;
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, App, Window, div};
use mu_base::live::ClientInfo;
use mu_front::keymap::Keymap;
use std::time::{Duration, SystemTime};

const AREA: &str = "Palette";

pub fn scenes() -> Vec<Scene> {
    let s = |name: &'static str, height: f32, light: bool, build: Build| Scene {
        area: AREA,
        name,
        width: 720.0,
        height,
        light,
        build,
    };
    vec![
        s("agent palette", 320.0, false, agent),
        s("full palette, sections", 800.0, false, full_sections),
        s("full palette, filtered", 420.0, true, full_filtered),
        s("full palette, no result", 220.0, false, full_none),
        s("resume", 320.0, false, resume),
        s("copy, replies and commands", 340.0, true, copy),
        s("views picker", 260.0, false, views),
        s("save layout under a new name", 260.0, false, save_layout),
    ]
}

// ---------------------------------------------------------------- states

fn agent(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    frame(t, &Palette::new(Mode::Agent, palette::agents(&agent_rows())))
}

fn full_sections(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let km = crate::keys::defaults();
    let mut items: Vec<Item> = palette::actions(&km, crate::keys::mac())
        .into_iter()
        .filter(|i| matches!(i, Item::Action { name, .. } if name.starts_with("split") || name.starts_with("focus_")))
        .collect();
    items.extend(palette::commands(&commands()));
    items.extend(palette::agents(&agent_rows()).into_iter().take(2));
    items.extend(palette::layouts(&layouts()));
    items.extend(palette::views());
    frame(t, &Palette::new(Mode::Full, items))
}

fn full_filtered(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let mut p = full(&Keymap::defaults());
    p.type_text("focus");
    p.on_action("palette", "next");
    frame(t, &p)
}

fn full_none(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let mut p = full(&Keymap::defaults());
    p.type_text("zzz");
    frame(t, &p)
}

fn resume(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let now = SystemTime::now();
    let ago = |s: u64| now - Duration::from_secs(s);
    let list = [
        RecentSession {
            path: "/s/desktop.jsonl".into(),
            title: Some("Desktop app design".into()),
            first_prompt: "let's work through the design".into(),
            modified: ago(180),
        },
        RecentSession {
            path: "/s/omp.jsonl".into(),
            title: Some("Bump omp to 0.46".into()),
            first_prompt: "bump omp".into(),
            modified: ago(3 * 3600),
        },
        RecentSession {
            path: "/s/ci.jsonl".into(),
            title: None,
            first_prompt: "is the release notes job still green".into(),
            modified: ago(86400),
        },
    ];
    frame(t, &Palette::new(Mode::Narrow(Kind::Resume), palette::sessions(&list)))
}

fn copy(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let replies = [
        "The tests pass. I'll push the branch so the Mac job can pick it up.".to_string(),
        "Done: a hello with the same client id now takes over silently.\n\n```rust\nenum Pushed {\n    Yes,\n}\n```"
            .to_string(),
    ];
    let commands = ["cargo clippy -p mu -- -D warnings".to_string()];
    frame(t, &Palette::new(Mode::Narrow(Kind::Copy), palette::copy(&replies, &commands)))
}

fn views(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let mut p = Palette::new(Mode::Narrow(Kind::Views), palette::views());
    p.on_action("palette", "next");
    p.on_action("palette", "next");
    frame(t, &p)
}

fn save_layout(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let mut p = Palette::new(Mode::Narrow(Kind::SaveLayout), palette::layouts(&layouts()));
    p.type_text("work");
    frame(t, &p)
}

// ---------------------------------------------------------------- helpers

/// The full palette over every action, command, agent, layout and view, as the app builds it.
fn full(km: &Keymap) -> Palette {
    let mut items = palette::actions(km, crate::keys::mac());
    items.extend(palette::commands(&commands()));
    items.extend(palette::agents(&agent_rows()));
    items.extend(palette::layouts(&layouts()));
    items.extend(palette::views());
    Palette::new(Mode::Full, items)
}

/// The palette where a window would put it: centred, near the top.
fn frame(t: &Theme, p: &Palette) -> AnyElement {
    let c = ViewCtx { t, focused: true, dimmed: false, hints: super::hints() };
    div()
        .size_full()
        .bg(t.window)
        .flex()
        .justify_center()
        .pt(pt(metrics::PAD_WIDE))
        .child(palette_view::view(&c, p, None, None))
        .into_any_element()
}

fn now_secs() -> i64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

fn agent_rows() -> Vec<AgentRow> {
    let n = now_secs();
    let client = |host: &str| Some(ClientInfo { host: host.into(), since: n - 900, client_id: None, observer: false });
    vec![
        AgentRow {
            id: "a1".into(),
            modified: None,
            first_prompt: None,
            repo: None,
            prs: Vec::new(),
            cwd: "/Users/me/code/private/mu".into(),
            started: n - 180,
            title: Some("Desktop app design".into()),
            owner: None,
            client: None,
            clients: Vec::new(),
            running: true,
            waiting: false,
            locked: false,
        },
        AgentRow {
            id: "a2".into(),
            modified: None,
            first_prompt: None,
            repo: None,
            prs: Vec::new(),
            cwd: "/Users/me/code/pod-adapter".into(),
            started: n - 900,
            title: Some("Deploy pod adapter".into()),
            owner: None,
            client: client("test-cluster"),
            clients: Vec::new(),
            running: false,
            waiting: true,
            locked: false,
        },
        AgentRow {
            id: "a3".into(),
            modified: None,
            first_prompt: None,
            repo: None,
            prs: Vec::new(),
            cwd: "/Users/me/code/private/mu".into(),
            started: n - 3 * 3600,
            title: Some("Fix flaky attach test".into()),
            owner: None,
            client: None,
            clients: Vec::new(),
            running: false,
            waiting: false,
            locked: false,
        },
        AgentRow {
            id: "a4".into(),
            modified: None,
            first_prompt: None,
            repo: None,
            prs: Vec::new(),
            cwd: "/Users/me/code/private/mu".into(),
            started: n - 86400,
            title: Some("Release notes".into()),
            owner: None,
            client: None,
            clients: Vec::new(),
            running: false,
            waiting: false,
            locked: false,
        },
    ]
}

fn commands() -> Vec<mu_front::host::complete::Entry> {
    let entry = |name: &str, desc: &str, needs_arg: bool| mu_front::host::complete::Entry {
        name: name.into(),
        desc: desc.into(),
        needs_arg,
        args: vec![],
        arg_descs: vec![],
        paths: false,
        sub: vec![],
    };
    vec![
        entry("compact", "Compact the conversation", false),
        entry("rename", "Rename this session", true),
        entry("roles", "Edit saved model roles [@role]", false),
    ]
}

fn layouts() -> Vec<(String, String)> {
    [("review", "3 tiles"), ("cockpit", "agent list and 2 tiles"), ("tiles", "2 tiles, no bars")]
        .map(|(n, d)| (n.to_string(), d.to_string()))
        .to_vec()
}
