//! Scenes for the remediation plan's sketch round (docs/design/gui-remediation-plan.md, Phase S): a tile with no
//! session until its first message (two places for its directory and host), its start and failures, the pointer's
//! text selection and how it is copied, and the split divider under the pointer. Session ids start at `BASE`.
use crate::data::{
    AgentState, Attach, AttachState, Block, CopyLook, Draft, DraftLook, Md, Request, Session, SessionId, Span,
    SpanStyle, session, sid,
};
use crate::shell::{DividerLook, Scene, Tab, View};

pub const BASE: SessionId = 700;

const BAR: SessionId = BASE;
const BAR_FOLDER: SessionId = BASE + 1;
const BAR_HOST: SessionId = BASE + 2;
const BAR_FAILED: SessionId = BASE + 3;
const BAR_UNREACHABLE: SessionId = BASE + 4;
const HEAD: SessionId = BASE + 5;
const HEAD_FOLDER: SessionId = BASE + 6;
const HEAD_HOST: SessionId = BASE + 7;
const HEAD_FAILED: SessionId = BASE + 8;
const HEAD_UNREACHABLE: SessionId = BASE + 9;
const STARTING: SessionId = BASE + 10;
const SELECTED: SessionId = BASE + 11;
const SEL_MENU: SessionId = BASE + 12;
const SEL_BUTTON: SessionId = BASE + 13;
const SEL_COPIED: SessionId = BASE + 14;

const PROMPT: &str = "make attach reconnect without asking when the client id is the same";

pub fn scenes() -> Vec<Scene> {
    let drafts = |look: &'static str, ids: [SessionId; 5]| {
        let [new, folder, host, failed, unreachable] = ids;
        Scene::new(
            look,
            vec![
                Tab::single("New tile", View::Session(new)),
                Tab::single("Directory picker", View::Session(folder)),
                Tab::single("Host picker", View::Session(host)),
                Tab::single("Starting after Send", View::Session(STARTING)),
                Tab::single("Did not start", View::Session(failed)),
                Tab::single("Host unreachable", View::Session(unreachable)),
            ],
        )
    };
    vec![
        drafts(
            "Remediation: draft A, directory and host in the bar",
            [BAR, BAR_FOLDER, BAR_HOST, BAR_FAILED, BAR_UNREACHABLE],
        ),
        drafts(
            "Remediation: draft B, directory and host in the header",
            [HEAD, HEAD_FOLDER, HEAD_HOST, HEAD_FAILED, HEAD_UNREACHABLE],
        ),
        Scene::new(
            "Remediation: pointer selection",
            vec![
                Tab::single("Selected text", View::Session(SELECTED)),
                Tab::single("A: context menu", View::Session(SEL_MENU)),
                Tab::single("B: copy button on hover", View::Session(SEL_BUTTON)),
                Tab::single("B: copied", View::Session(SEL_COPIED)),
            ],
        ),
        Scene::new(
            "Remediation: split divider",
            vec![
                Tab::pair("At rest", View::Session(sid::DESIGN), View::Session(sid::FLAKY)),
                Tab::pair("A: pointer only", View::Session(sid::DESIGN), View::Session(sid::FLAKY))
                    .with_divider(DividerLook::Pointer),
                Tab::pair("B: highlighted", View::Session(sid::DESIGN), View::Session(sid::FLAKY))
                    .with_divider(DividerLook::Highlight),
            ],
        ),
    ]
}

pub fn sessions() -> Vec<Session> {
    let bar = |folder, host| Draft { look: DraftLook::Bar, folder_open: folder, host_open: host };
    let head = |folder, host| Draft { look: DraftLook::Header, folder_open: folder, host_open: host };
    vec![
        draft(BAR, "Mac.home", bar(false, false)),
        draft(BAR_FOLDER, "Mac.home", bar(true, false)),
        draft(BAR_HOST, "Mac.home", bar(false, true)),
        failed(BAR_FAILED, bar(false, false)),
        unreachable(BAR_UNREACHABLE, bar(false, false)),
        draft(HEAD, "Mac.home", head(false, false)),
        draft(HEAD_FOLDER, "Mac.home", head(true, false)),
        draft(HEAD_HOST, "Mac.home", head(false, true)),
        failed(HEAD_FAILED, head(false, false)),
        unreachable(HEAD_UNREACHABLE, head(false, false)),
        starting(),
        selection(SELECTED, CopyLook::None),
        selection(SEL_MENU, CopyLook::Menu),
        selection(SEL_BUTTON, CopyLook::Button),
        selection(SEL_COPIED, CopyLook::Copied),
    ]
}

/// A tile before its first message: no transcript, no cost, the context window unused; the settings it will start
/// with are its chips, its directory and its host.
fn draft(id: SessionId, host: &'static str, d: Draft) -> Session {
    let mut s = session(id, "mu-gui-design", host, "docs/gui-design", AgentState::Idle);
    s.draft = Some(d);
    s.cost = "";
    s.context.used = 0;
    s
}

/// Send was pressed: the prompt shows at once, and the agent starts in the dock's place.
fn starting() -> Session {
    let mut s = session(STARTING, "mu-gui-design", "Mac.home", "docs/gui-design", AgentState::Idle);
    s.cost = "";
    s.context.used = 0;
    s.blocks = vec![Block::User { text: PROMPT, image: None }];
    s.request =
        Some(Request::Attach(Attach { state: AttachState::Starting, line: "Starting an agent on Mac.home…" }));
    s
}

/// The agent did not start: the prompt is back in the composer, and the tile is still a draft.
fn failed(id: SessionId, d: Draft) -> Session {
    let mut s = draft(id, "Mac.home", d);
    s.composer.before = PROMPT;
    s.request = Some(Request::Attach(Attach {
        state: AttachState::StartFailed,
        line: "The agent did not start: cannot create the session file",
    }));
    s
}

/// A draft on a host the app cannot reach yet: its settings are the last ones the host gave.
fn unreachable(id: SessionId, d: Draft) -> Session {
    let mut s = draft(id, "devbox", d);
    s.branch = "main";
    s.request = Some(Request::Attach(Attach {
        state: AttachState::Unreachable,
        line: "devbox cannot be reached · retrying in 8s",
    }));
    s
}

fn plain(text: &'static str) -> Span {
    Span { text, style: SpanStyle::Plain }
}

fn code(text: &'static str) -> Span {
    Span { text, style: SpanStyle::Code }
}

fn selected(text: &'static str) -> Span {
    Span { text, style: SpanStyle::Selected }
}

/// A reply with a pointer selection that starts inside one paragraph and ends inside the next.
fn selection(id: SessionId, copy: CopyLook) -> Session {
    let mut s = session(id, "Attach reconnect", "Mac.home", "fix/attach-reconnect", AgentState::Idle);
    s.blocks = vec![
        Block::User { text: "why does attach ask about Busy when I reconnect?", image: None },
        Block::Prose(vec![
            Md::Para(vec![
                plain("The agent compares the client id in the hello with the one that holds the session. "),
                selected("A reconnect from the same client takes over at once,"),
            ]),
            Md::Para(vec![
                selected("so "),
                Span { text: "Busy", style: SpanStyle::Selected },
                selected(" only shows for a different client."),
                plain(" The "),
                code("take"),
                plain(" flag forces it for another client."),
            ]),
            Md::Code { lang: "rust", lines: vec!["if hello.client == holder.client {", "    return Join::Take;", "}"] },
        ]),
    ];
    s.copy = copy;
    if matches!(copy, CopyLook::Button | CopyLook::Copied) {
        s.transcript.hover = Some(1);
    }
    s
}
