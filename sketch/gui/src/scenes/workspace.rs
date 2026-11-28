//! Scenes for this area of docs/design/gui-sketch.md, "Not sketched yet": the plan and files views, bars holding
//! several views, tab rename, layouts, the view picker, the agent list's and the jobs view's keys, the composer's
//! states, the chip pickers and the menu button. Session ids start at `BASE`.
//!
//! Keys with no screen here: `S` and `X` (terminate, cancel all) open the platform's alert when pressed, and cannot be
//! captured in a screenshot; `Ctrl+G` (grow) is not bound, as it clashes with the palette's cancel.
use crate::data::{self, AgentState, Block, Chip, Composer, Md, Session, SessionId, Span, SpanStyle, sid};
use crate::shell::{Bar, BarMode, Focus, Place, Scene, Side, Tab, View};
use crate::views::agents::ListMode;
use crate::views::{ViewCtx, composer, palette};
use gpui::AnyElement;

pub const BASE: SessionId = 500;
/// A chat whose composer shows one chip's picker open.
const MODEL: SessionId = BASE;
const THINKING: SessionId = BASE + 1;
const MODE: SessionId = BASE + 2;
/// Composer states.
const EDITING: SessionId = BASE + 3;
const MASKED: SessionId = BASE + 4;
const QUOTE: SessionId = BASE + 5;
const DROPPED: SessionId = BASE + 6;
const GROWN: SessionId = BASE + 7;

pub fn scenes() -> Vec<Scene> {
    let plan_and_files = vec![
        Tab::pair("Plan", View::Session(sid::PLAN), View::Plan { follow: sid::PLAN, pinned: false }),
        Tab::pair("Plan pinned", View::Session(sid::DESIGN), View::Plan { follow: sid::PLAN, pinned: true }),
        Tab::pair("Files", View::Session(sid::DESIGN), View::Files { follow: sid::DESIGN, pinned: false }),
        Tab::pair("Files pinned", View::Session(sid::DESIGN), View::Files { follow: sid::REST, pinned: true }),
    ];
    let bars = vec![
        Tab::pair("Stacked", View::Session(sid::DESIGN), View::Session(sid::FLAKY))
            .with_bar(Side::Left, Bar { views: vec![View::Agents, View::Jobs], mode: BarMode::Stacked, selected: 0 })
            .focused(Focus::Bar(Side::Left)),
        Tab::pair("Tabbed", View::Session(sid::DESIGN), View::Session(sid::FLAKY))
            .with_bar(
                Side::Left,
                Bar {
                    views: vec![View::Agents, View::Jobs, View::Files { follow: sid::DESIGN, pinned: false }],
                    mode: BarMode::Tabbed,
                    selected: 1,
                },
            )
            .focused(Focus::Bar(Side::Left)),
    ];
    let rename =
        vec![Tab::single("Design", View::Session(sid::DESIGN)).renaming(), Tab::single("Release", View::Agents)];
    let agent_actions = vec![
        Tab::single("Message", View::Agents).with_list_mode(ListMode::Message),
        Tab::single("Find", View::Agents).with_list_mode(ListMode::Find("attach")),
        Tab::pair("Message in bar", View::Session(sid::DESIGN), View::Session(sid::FLAKY))
            .with_left(View::Agents)
            .focused(Focus::Bar(Side::Left))
            .with_list_mode(ListMode::Message),
    ];
    let jobs_actions = vec![
        Tab::single("Diff", View::Jobs).with_list_mode(ListMode::Diff(6)),
        Tab::single("Ports", View::Jobs).with_list_mode(ListMode::Forwarded(5)),
    ];
    let composer_states = vec![
        Tab::single("Grown", View::custom(composer::grown, GROWN)),
        Tab::single("Editing", View::Session(EDITING)),
        Tab::single("Masked", View::Session(MASKED)),
        Tab::single("Quote", View::Session(QUOTE)),
        Tab::single("Dropped file", View::Session(DROPPED)),
    ];
    let menu_tab = || vec![Tab::single("Menu", View::Session(sid::DESIGN))];
    vec![
        Scene::new("Plan and files", plan_and_files),
        Scene::new("Bars", bars),
        Scene::new("Tab rename", rename),
        Scene::new("View picker", vec![Tab::single("View", View::Session(sid::DESIGN))]).with_overlay(
            view_picker,
            sid::DESIGN,
            Place::Top,
        ),
        Scene::new("Save layout", vec![Tab::single("Layout", View::Session(sid::DESIGN))]).with_overlay(
            save_layout,
            sid::DESIGN,
            Place::Top,
        ),
        Scene::new("Switch layout", vec![Tab::single("Layout", View::Session(sid::DESIGN))]).with_overlay(
            switch_layout,
            sid::DESIGN,
            Place::Top,
        ),
        Scene::new("Agent list actions", agent_actions),
        Scene::new("Jobs actions", jobs_actions),
        Scene::new("Composer states", composer_states),
        Scene::new("Model picker", vec![Tab::single("Model", View::Session(MODEL))]),
        Scene::new("Thinking picker", vec![Tab::single("Thinking", View::Session(THINKING))]),
        Scene::new("Mode picker", vec![Tab::single("Mode", View::Session(MODE))]),
        Scene::new("Menu", menu_tab()).with_menu_button().with_overlay(menu_top, sid::DESIGN, Place::Free),
        Scene::new("Menu submenu", menu_tab()).with_menu_button().with_overlay(menu_sub, sid::DESIGN, Place::Free),
    ]
}

pub fn sessions() -> Vec<Session> {
    let typing =
        |before: &'static str| Composer { before, placeholder: "Message mu — / for commands", ..Default::default() };
    vec![
        chat(MODEL, "Attach tests", Composer { chip: Some(Chip::Model), ..typing("") }),
        chat(THINKING, "Attach tests", Composer { chip: Some(Chip::Thinking), ..typing("") }),
        chat(MODE, "Attach tests", Composer { chip: Some(Chip::Mode), ..typing("") }),
        chat(EDITING, "Release notes", Composer { editing: Some("TextEdit"), ..typing("") }),
        chat(
            MASKED,
            "Login key",
            Composer {
                before: "sk-ant-api03-7fQ2xK9",
                masked: true,
                placeholder: "Paste the API key",
                ..Default::default()
            },
        ),
        chat(
            QUOTE,
            "Review feedback",
            typing(
                "> Only the client id decides. The take flag is for a different client.\n\
                 > A second client with the same id is a takeover, not a Busy.\n\n",
            ),
        ),
        chat(DROPPED, "Docs pass", typing("review '~/My Notes/plan v2.md' and ")),
        chat(
            GROWN,
            "Wireframes",
            typing(
                "Rewrite section 5 of the wireframes with these changes:\n\
                 - lead each agent row with its client id\n\
                 - show the take-over card under the selected row\n\
                 - keep the jobs footer to the keys the TUI has\n\n\
                 Then check the narrow form in a bar and the wide table in a tile.",
            ),
        ),
    ]
}

/// A chat with one prompt and its reply, and the given composer.
fn chat(id: SessionId, title: &'static str, composer: Composer) -> Session {
    let mut s = data::session(id, title, "local", "gui-design", AgentState::Idle);
    s.blocks = vec![
        Block::User { text: "run the attach tests", image: None },
        Block::Prose(vec![Md::Para(vec![Span { text: "All 14 pass on this machine.", style: SpanStyle::Plain }])]),
    ];
    s.composer = composer;
    s
}

// Overlays of the scenes that open a palette or a menu over the core layout.

fn view_picker(c: &ViewCtx) -> AnyElement {
    palette::views_picker(c.t, 0)
}

fn save_layout(c: &ViewCtx) -> AnyElement {
    palette::layouts_picker(c.t, c.data, 0, "work", true)
}

fn switch_layout(c: &ViewCtx) -> AnyElement {
    palette::layouts_picker(c.t, c.data, 1, "", false)
}

/// The menu button's menu with the Session submenu open (the fifth menu).
fn menu_top(c: &ViewCtx) -> AnyElement {
    palette::menu_popovers(c.t, Some(4), None)
}

/// The Session submenu with "Thinking Level…" highlighted.
fn menu_sub(c: &ViewCtx) -> AnyElement {
    palette::menu_popovers(c.t, Some(4), Some(3))
}
