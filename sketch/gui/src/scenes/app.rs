//! Scenes for this area of docs/design/gui-sketch.md, "Not sketched yet": the first window, the observer mark and the
//! `⋯` menu of a session tile, the notification banners, the pickers the palette narrows to, and the outputs of
//! commands. Session ids start at `BASE`.
use crate::data::{self, AgentState, Block, Composer, Session, SessionId, sid};
use crate::shell::{Focus, Place, Scene, Side, Tab, View};
use crate::views::notify::{self, Banner};
use crate::views::palette::{self, PickerRow};
use crate::views::{Icon, ViewCtx, agents};
use gpui::AnyElement;

pub const BASE: SessionId = 600;
const FIRST: SessionId = BASE;
const OBSERVED: SessionId = BASE + 1;
const MENU: SessionId = BASE + 2;
const NOTICES: SessionId = BASE + 3;
const FORK: SessionId = BASE + 4;
const SEALED: SessionId = BASE + 5;
const UPLOAD: SessionId = BASE + 6;

pub fn scenes() -> Vec<Scene> {
    let rest = || Tab::single("Attach reconnect", View::Session(sid::REST));
    vec![
        Scene::new(
            "App: first window",
            vec![Tab::single("First window", View::Session(FIRST)).with_left(View::custom(empty_agents, FIRST))],
        )
        .with_empty_status(),
        Scene::new(
            "App: observer mark",
            vec![Tab::pair("Observer", View::Session(OBSERVED), View::Session(sid::DESIGN))],
        ),
        Scene::new("App: tile menu", vec![Tab::pair("Tile menu", View::Session(MENU), View::Session(sid::REST))]),
        Scene::new(
            "App: notification banners as mock OS banners",
            vec![Tab::pair("Notifications", View::Session(sid::DESIGN), View::Session(sid::DEPLOY))],
        )
        .with_overlay(banners, sid::DESIGN, Place::Free),
        Scene::new("App: resume picker", vec![rest()]).with_overlay(resume, sid::REST, Place::Top),
        Scene::new("App: plans picker", vec![rest()]).with_overlay(plans, sid::REST, Place::Top),
        Scene::new("App: rewind picker", vec![rest()]).with_overlay(rewind, sid::REST, Place::Top),
        Scene::new("App: copy picker", vec![rest()]).with_overlay(copy, sid::REST, Place::Top),
        Scene::new("App: open picker", vec![rest()]).with_overlay(open, sid::REST, Place::Top),
        Scene::new(
            "App: quit while busy",
            vec![Tab::pair("Busy", View::Session(sid::DESIGN), View::Session(sid::STREAM))],
        ),
        Scene::new(
            "App: agents focuses the agent list",
            vec![
                Tab::single("Desktop app design", View::Session(sid::DESIGN))
                    .with_left(View::Agents)
                    .focused(Focus::Bar(Side::Left)),
            ],
        ),
        Scene::new("App: fork switches the tile", vec![Tab::single("Desktop app design", View::Session(FORK))]),
        Scene::new("App: upload chooser", vec![Tab::single("Attach reconnect", View::Session(UPLOAD))]),
        Scene::new("App: command notices", vec![Tab::single("Desktop app design", View::Session(NOTICES))]),
    ]
}

pub fn sessions() -> Vec<Session> {
    let mut first = data::session(FIRST, "New session", "local", "main", AgentState::Idle);
    first.context.used = 0;
    first.cost = "";

    // The numbers of the core sessions these stand in for (data.rs), so a session reads the same in every scene.
    let as_design = |s: &mut Session| {
        s.context.used = 410_000;
        s.cost = "$3.10";
    };
    let mut observed = data::session(OBSERVED, "Fix flaky attach test", "devbox", "fix/attach", AgentState::Running);
    observed.model = "sonnet-5";
    observed.mode = "ask";
    observed.context.used = 220_000;
    observed.cost = "$1.20";
    observed.blocks = vec![
        Block::User { text: "the attach test is flaky on CI, find out why", image: None },
        tool("Grep", "attach_busy in tests/", "3 matches"),
        Block::Thinking {
            time: "6s",
            text: "Two connections race on take(); checking the order of the hello …",
            live: true,
            fold: data::Fold::Expanded,
        },
    ];
    observed.controlled_by = Some("laptop");
    observed.turn_timer = Some("38s");
    observed.composer.placeholder = "Message mu — laptop controls this session";

    let mut menu = data::session(MENU, "Desktop app design", "local", "gui-design", AgentState::Running);
    menu.blocks = vec![
        Block::User { text: "let's work through the design", image: None },
        tool("Read", "docs/remote-contracts.md", "210 lines"),
    ];
    menu.turn_timer = Some("2m 03s");
    menu.header_menu = true;
    as_design(&mut menu);

    let mut notices = data::session(NOTICES, "Desktop app design", "local", "gui-design", AgentState::Idle);
    notices.blocks = notice_blocks();
    as_design(&mut notices);

    // A fork carries the original's transcript, so its context share is the original's.
    let mut fork = data::session(FORK, "Desktop app design", "local", "gui-design", AgentState::Idle);
    as_design(&mut fork);
    fork.blocks = vec![
        Block::Notice("forked: continuing in ~/.mu/sessions/mu-4f1c2a.jsonl"),
        Block::Notice("the original stays at ~/.mu/sessions/mu-9d2e07.jsonl"),
    ];

    let sealed = data::session(SEALED, "Formula audit", "build-pod-3", "main", AgentState::Idle);

    let mut upload = data::session(UPLOAD, "Attach reconnect", "local", "fix/attach-reconnect", AgentState::Idle);
    upload.cost = "$0.84";
    upload.composer = Composer { before: "/upload", placeholder: "", ..data::base_composer() };

    vec![first, observed, menu, notices, fork, sealed, upload]
}

fn tool(verb: &'static str, target: &'static str, facts: &'static str) -> Block {
    data::tool(verb, target, facts)
}

/// `/session`, `/skills`, `/plugins`, `/schedule list` and `/cd`, each typed and then answered as the TUI prints it.
fn notice_blocks() -> Vec<Block> {
    vec![
        Block::User { text: "/session", image: None },
        Block::Notice("~/.mu/sessions/mu-4f1c2a.jsonl"),
        Block::Notice("Desktop app design"),
        Block::Notice("local://  /Users/jacobhakansson/.mu/local/4f1c2a"),
        Block::Notice("Prompt cache: last reply read 91% from cache (41K of 45K input tokens)"),
        Block::Notice("Next message: likely cached"),
        Block::User { text: "/skills", image: None },
        Block::Notice("commit: Write a commit message from the staged changes"),
        Block::Notice("release-notes: Draft notes from the merged pull requests"),
        Block::User { text: "/plugins", image: None },
        Block::Notice("remote · Remote agents · running · test-cluster, devbox"),
        Block::Notice("gateway · Gateway sign-in · stopped"),
        Block::User { text: "/schedule list", image: None },
        Block::Notice("1 · in 9m 30s · run the attach tests again"),
        Block::Notice("2 · waiting for the turn to end · then open a PR"),
        Block::User { text: "/cd", image: None },
        Block::Notice("/Users/jacobhakansson/code/private/mu"),
    ]
}

/// The agent list with no agents: the first window's bar. The owner's empty-state rule: it shows nothing.
fn empty_agents(c: &ViewCtx) -> AnyElement {
    let none = data::empty();
    agents::view_mode(
        &ViewCtx {
            t: c.t,
            data: &none,
            session: c.session,
            focused: c.focused,
            wide: c.wide,
            pinned: c.pinned,
            dimmed: c.dimmed,
        },
        agents::ListMode::Plain,
    )
}

/// The four mock banners, one per `[notify]` event the owner's defaults turn on, newest first.
fn banners(c: &ViewCtx) -> AnyElement {
    notify::stack(
        c,
        &[
            Banner {
                session: sid::APPROVAL,
                body: "Approve bash: git push origin HEAD:refs/heads/fix/attach-reconnect",
            },
            Banner { session: sid::QUESTIONS, body: "Question: How does a connection become an observer?" },
            Banner { session: sid::PLAN, body: "Plan ready for review" },
            Banner { session: sid::REST, body: "Finished in 4m 12s · $0.84" },
        ],
    )
}

/// The footer of a picker whose Enter does `verb`.
fn hints(verb: &'static str) -> [(&'static str, &'static str); 3] {
    [("Up Down", "Move"), ("RET", verb), ("Esc", "Close")]
}

/// `/resume`: this directory's sessions, most recent first.
fn resume(c: &ViewCtx) -> AnyElement {
    let rows = [
        PickerRow::new(None, "Desktop app design", "3m ago"),
        PickerRow::new(None, "Bump omp to 0.46", "3h ago"),
        PickerRow::new(None, "is the release notes job still green", "1d ago"),
        PickerRow::new(None, "Attach reconnect fix", "2d ago"),
        PickerRow::new(None, "Pod adapter test", "4d ago"),
    ];
    palette::picker(c.t, "", "Resume session", &rows, 0, &hints("Resume"))
}

/// `/plans`: the parked plans of this repository.
fn plans(c: &ViewCtx) -> AnyElement {
    let rows = [
        PickerRow::new(None, "Sign in to gateway providers from /login", "7f3a2c · 2026-11-27"),
        PickerRow::new(None, "Persist the observer role", "b04e19 · 2026-11-20 · edits"),
    ];
    palette::picker(c.t, "", "Parked plans", &rows, 0, &hints("Open"))
}

/// `/rewind`: the prompts and replies to go back to, the newest first.
fn rewind(c: &ViewCtx) -> AnyElement {
    let rows = [
        PickerRow::new(None, "agent: The tests pass. I'll push the branch so the Mac job can pick it up.", "last"),
        PickerRow::new(None, "you: run the attach tests again", "1 back"),
        PickerRow::new(None, "agent: Done: a hello with the same client id now takes over silently.", "2 back"),
        PickerRow::new(None, "you: make attach reconnect without asking when the client id is the same", "3 back"),
    ];
    palette::picker(
        c.t,
        "",
        "Rewind to before a prompt (you) or after a reply (agent) (4); files stay as they are",
        &rows,
        0,
        &hints("Rewind"),
    )
}

/// `/copy`: replies, code blocks and commands, the newest first.
fn copy(c: &ViewCtx) -> AnyElement {
    let rows = [
        PickerRow::new(
            Some(Icon::Bot),
            "Reply: Done: a hello with the same client id now takes over silently",
            "14 lines",
        ),
        PickerRow::new(Some(Icon::FileText), "Code rust: enum Pushed {", "3 lines"),
        PickerRow::new(
            Some(Icon::Bot),
            "Reply: The tests pass. I'll push the branch so the Mac job can pick it up.",
            "1 line",
        ),
        PickerRow::new(Some(Icon::Terminal), "Command: cargo test -p mu --test agent reconnect", "1 line"),
        PickerRow::new(Some(Icon::Terminal), "Command: cargo clippy -p mu -- -D warnings", "1 line"),
    ];
    palette::picker(c.t, "", "Copy", &rows, 0, &hints("Copy"))
}

/// `/open` with no path: the files the agent touched or mentioned, the newest first.
fn open(c: &ViewCtx) -> AnyElement {
    let rows = [
        PickerRow::new(Some(Icon::File), "src/run/serve.rs", ""),
        PickerRow::new(Some(Icon::File), "src/run/attach.rs", ""),
        PickerRow::new(Some(Icon::File), "tests/agent.rs", ""),
        PickerRow::new(Some(Icon::File), "docs/remote-contracts.md", ""),
    ];
    palette::picker(c.t, "", "Open a file", &rows, 0, &hints("Open"))
}
