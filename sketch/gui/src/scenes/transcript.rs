//! Scenes for the Transcript area of docs/design/gui-sketch.md, "Not sketched yet": folding, the transcript cursor,
//! the embedded terminal, images, states not in the core fake data, and subagent groups. Session ids start at `BASE`.
use crate::data::{
    AgentState, Bash, Block, Body, DiffKind, DiffLine, Fold, Md, Pic, Pty, Session, SessionId, Span, SpanStyle, Sub,
    SubState, Subagents, TodoItem, Tool, TranscriptState, session,
};
use crate::shell::{Focus, Place, Scene, Tab, View};
use crate::views::{reply, transcript};

pub const BASE: SessionId = 200;

/// A turn with every foldable kind (folded in one scene, expanded in the other).
const FOLDED: SessionId = BASE;
const EXPANDED: SessionId = BASE + 1;
/// Calls whose arguments stream in, for the typed kinds.
const ARGS_FILES: SessionId = BASE + 2;
const ARGS_OTHER: SessionId = BASE + 3;
/// A turn with a background job, a subagent waiting for its cost, a parked plan and an abort.
const JOBS: SessionId = BASE + 4;
/// A turn with a compaction running.
const COMPACT: SessionId = BASE + 5;
/// The reply transcript, with the cursor in three places and a quote and a copy.
const CURSOR: SessionId = BASE + 6;
const SELECT: SessionId = BASE + 7;
const MARKS: SessionId = BASE + 8;
const QUOTE: SessionId = BASE + 9;
const COPIED: SessionId = BASE + 10;
/// A parent with a subagent group and a search's output; the subagent's own transcript; the picture in its tile.
const PARENT: SessionId = BASE + 11;
const CHILD: SessionId = BASE + 12;
const PICS: SessionId = BASE + 13;
/// A terminal running, beside another session; the same terminal taking keys; a finished one.
const PTY_RUN: SessionId = BASE + 14;
const PTY_PEER: SessionId = BASE + 15;
const PTY_KEYS: SessionId = BASE + 16;
const PTY_DONE: SessionId = BASE + 17;
/// The expanded turn's second half: the bottom-anchored transcript shows one half per tab.
const EXPANDED_END: SessionId = BASE + 18;

pub fn scenes() -> Vec<Scene> {
    vec![
        Scene::new("Transcript: folded", vec![Tab::single("Folded", View::Session(FOLDED))]),
        Scene::new(
            "Transcript: expanded",
            vec![Tab::single("Reading", View::Session(EXPANDED)), Tab::single("Results", View::Session(EXPANDED_END))],
        ),
        Scene::new(
            "Transcript: streaming arguments",
            vec![
                Tab::single("Files and shell", View::Session(ARGS_FILES)),
                Tab::single("Other tools", View::Session(ARGS_OTHER)),
            ],
        ),
        Scene::new(
            "Transcript: turn states",
            vec![
                Tab::single("Jobs, plan and abort", View::Session(JOBS)),
                Tab::single("Compacting", View::Session(COMPACT)),
            ],
        ),
        Scene::new(
            "Transcript: cursor",
            vec![
                Tab::single("Sentence", View::custom(reply::tile, CURSOR)),
                Tab::single("Selection", View::custom(reply::tile, SELECT)),
                Tab::single("Marks", View::custom(reply::tile, MARKS)),
            ],
        ),
        Scene::new(
            "Transcript: quote and copy",
            vec![Tab::single("Quote", View::Session(QUOTE)), Tab::single("Copied", View::custom(reply::tile, COPIED))],
        ),
        Scene::new(
            "Transcript: block beside the session",
            vec![
                Tab::pair("Subagent", View::Session(PARENT), View::custom(transcript::sub_tile, CHILD))
                    .focused(Focus::Tile(1)),
                Tab::pair("Full output", View::Session(PARENT), View::custom(transcript::output_tile, PARENT))
                    .focused(Focus::Tile(1)),
            ],
        ),
        Scene::new("Transcript: images", vec![Tab::single("Thumbnails", View::Session(PICS))]),
        Scene::new("Transcript: picture open", vec![Tab::single("Picture", View::Session(PICS))]).with_overlay(
            transcript::picture,
            PICS,
            Place::Centre,
        ),
        Scene::new(
            "Transcript: terminal",
            vec![
                Tab::pair("Running, unfocused", View::Session(PTY_RUN), View::Session(PTY_PEER))
                    .focused(Focus::Tile(1)),
                Tab::single("Taking keys", View::custom(reply::tile, PTY_KEYS)),
                Tab::single("Finished", View::Session(PTY_DONE)),
            ],
        ),
    ]
}

pub fn sessions() -> Vec<Session> {
    let mut folded = turn_session(FOLDED, Fold::Folded);
    // The pointer rests on the Read of serve.rs: its chevron shows.
    folded.transcript.hover = Some(2);
    vec![
        folded,
        expanded_half(EXPANDED, ..6),
        expanded_half(EXPANDED_END, 6..),
        args_files(),
        args_other(),
        jobs(),
        compacting(),
        reply_session(CURSOR, TranscriptState { cursor: Some(4), ..Default::default() }, vec![]),
        reply_session(SELECT, TranscriptState { anchor: Some(5), cursor: Some(9), ..Default::default() }, vec![]),
        reply_session(MARKS, TranscriptState { cursor: Some(13), marks: vec![1, 7], ..Default::default() }, vec![]),
        quote(),
        reply_session(
            COPIED,
            TranscriptState { anchor: Some(4), cursor: Some(5), ..Default::default() },
            vec![Block::Notice("copied 2 sentences")],
        ),
        parent(),
        child(),
        pictures(),
        terminal(PTY_RUN, false),
        peer(),
        terminal(PTY_KEYS, true),
        terminal_done(),
    ]
}

// ---------------------------------------------------------------- helpers

fn p(text: &'static str) -> Span {
    Span { text, style: SpanStyle::Plain }
}
fn c(text: &'static str) -> Span {
    Span { text, style: SpanStyle::Code }
}
fn b(text: &'static str) -> Span {
    Span { text, style: SpanStyle::Bold }
}

fn tool(verb: &'static str, target: &'static str, facts: &'static str) -> Tool {
    Tool {
        verb,
        target,
        facts,
        streaming: false,
        error: vec![],
        fold: Fold::Folded,
        output: vec![],
        body: Body::None,
        images: vec![],
    }
}

fn streaming(verb: &'static str, target: &'static str) -> Block {
    Block::Tool(Tool { streaming: true, ..tool(verb, target, "") })
}

fn screenshot() -> Pic {
    Pic { label: "image 1", size: "212 KB", file: "images/screenshot.png" }
}

fn sub(
    name: &'static str,
    kind: &'static str,
    time: &'static str,
    cost: &'static str,
    summary: &'static str,
    state: SubState,
) -> Sub {
    Sub { name, kind, time, cost, summary, state }
}

fn bash(command: &'static str, exit: Option<i32>, time: &'static str, tail: Vec<&'static str>, fold: Fold) -> Bash {
    Bash { command, exit, time, tail, hidden: 0, fold }
}

fn turn_session(id: SessionId, fold: Fold) -> Session {
    let mut s = session(id, "Attach reconnect", "local", "fix/attach-reconnect", AgentState::Idle);
    s.blocks = turn(fold);
    s.cost = "$0.84";
    s
}

fn expanded_half(id: SessionId, part: impl std::slice::SliceIndex<[Block], Output = [Block]>) -> Session {
    let mut s = turn_session(id, Fold::Expanded);
    s.blocks = s.blocks[part].to_vec();
    s
}

/// The turn the folding scenes show. Each block is what the core transcript shows, with its output and its body.
fn turn(fold: Fold) -> Vec<Block> {
    let mut diff = crate::data::serve_diff();
    diff.fold = fold;
    let mut serve_read = tool("Read", "src/run/serve.rs", "L340-400");
    serve_read.fold = fold;
    serve_read.output = vec![
        "    if let Some(old) = &self.client {",
        "        if old.who == hello.client && !hello.client.is_empty() {",
        "            self.take_over(hello);",
        "        }",
    ];
    let mut grep = tool("Grep", "reconnect in src/", "12 matches");
    grep.fold = fold;
    grep.output = vec![
        "src/run/serve.rs:370:    if let Some(old) = &self.client {",
        "src/run/serve.rs:371:        if old.who == hello.client && !hello.client.is_empty() {",
        "src/run/serve.rs:388:    // reconnect is no longer read; the client id decides",
        "src/run/attach.rs:142:    reconnect: bool,",
        "src/run/attach.rs:158:    if self.reconnect {",
        "src/run/attach.rs:161:        self.join(hello.with_take())",
        "tests/agent.rs:90:fn attach_reconnect() {",
        "tests/agent.rs:96:    let first = connect(\"laptop\", reconnect = true);",
        "tests/agent.rs:101:    assert!(second.is_ok(), \"reconnect with the same id\");",
        "tests/agent.rs:118:fn attach_busy() {",
        "tests/agent.rs:122:    assert_eq!(err, Busy);",
        "docs/remote-contracts.md:44:`reconnect` is removed",
    ];
    let mut glob = tool("Glob", "**/*.rs", "34 files");
    glob.fold = fold;
    glob.output = vec!["src/run/serve.rs", "src/run/attach.rs", "tests/agent.rs"];
    let mut old = tool("Read", "src/run/old_attach.rs", "");
    old.fold = fold;
    old.error = vec!["No such file or directory (os error 2)", "  it moved in the last commit"];
    vec![
        Block::User {
            text: "make attach reconnect without asking when the client id is the same, and add a test",
            image: Some(screenshot()),
        },
        Block::Thinking {
            time: "14s",
            text: "The reconnect flag is sent but serve.rs never reads it, so the fix belongs in join(). I'll make the same client id take over and test it with two connections.",
            live: false,
            fold,
        },
        Block::Tool(serve_read),
        Block::Tool(tool("Read", "src/run/attach.rs", "142 lines")),
        Block::Tool(grep),
        Block::Tool(glob),
        Block::Prose(vec![
            Md::Heading(2, "Where the flag is lost"),
            Md::Para(vec![
                p("The agent already ignores "),
                c("reconnect"),
                p(". It matches the hello with the same id. I'll make it take over without "),
                c("Busy"),
                p("."),
            ]),
        ]),
        Block::Diff(diff),
        Block::Bash(bash(
            "cargo test -p mu --test agent reconnect",
            Some(0),
            "41s",
            vec!["running 2 tests", "test result: ok. 2 passed; 0 failed"],
            fold,
        )),
        Block::Bash(Bash {
            command: "cargo clippy -p mu -- -D warnings",
            exit: Some(101),
            time: "18s",
            tail: vec![
                "error: this `if` has identical blocks",
                "   --> src/run/serve.rs:373:9",
                "    |",
                "373 |         if same {",
                "    = note: `-D clippy::if-same-then-else` implied by `-D warnings`",
                "error: could not compile `mu` (bin \"mu\") due to 1 previous error",
            ],
            hidden: 0,
            fold,
        }),
        Block::Tool(old),
        Block::Subagents(Subagents {
            fold,
            subs: vec![
                sub(
                    "ReviewDiff",
                    "scout",
                    "1m 12s",
                    "$0.22",
                    "No issues; one nit on the error message in take_over()",
                    SubState::Done,
                ),
                sub(
                    "CheckMacOS",
                    "task",
                    "3m 40s",
                    "$0.38",
                    "Builds and passes on the Mac; the attach tests took 2m",
                    SubState::Done,
                ),
                sub("AuditLicenses", "scout", "52s", "$0.04", "provider: 529 overloaded_error", SubState::Failed),
            ],
        }),
        Block::Prose(vec![Md::Para(vec![
            p("Done: a hello with the same client id now takes over silently, and "),
            c("tests/agent.rs"),
            p(" covers it."),
        ])]),
    ]
}

fn args_files() -> Session {
    let mut s = session(ARGS_FILES, "Attach reconnect", "local", "fix/attach-reconnect", AgentState::Running);
    s.turn_timer = Some("12s");
    s.blocks = vec![
        Block::User { text: "change the reconnect test to cover the new rule", image: None },
        Block::Thinking {
            time: "2s",
            text: "I need the test file first, then the content of the note.",
            live: true,
            fold: Fold::Folded,
        },
        streaming("Read", "tests/agent.rs"),
        Block::Tool(Tool {
            body: Body::Text(vec![
                "# Desktop app: design",
                "",
                "Status: design only, decided 2026-11-27.",
                "A native desktop app for mu, with no web engine or runtime.",
                "",
                "## Scope and relation to the TUI",
                "The TUI keeps its own layout and reads the same blocks.",
            ]),
            ..tool("Write", "docs/design/gui.md", "")
        }),
        Block::Tool(Tool {
            streaming: true,
            body: Body::Lines(vec![
                DiffLine {
                    no: None,
                    kind: DiffKind::Del,
                    text: "        if old.who == hello.client && !hello.client.is_empty() {",
                    changed: None,
                },
                DiffLine {
                    no: None,
                    kind: DiffKind::Add,
                    text: "        let same = !hello.client.is_empty() && old.who == hello.client;",
                    changed: None,
                },
            ]),
            ..tool("Edit", "src/run/serve.rs", "")
        }),
        Block::Bash(bash("cargo test -p mu --test agent reconnect", None, "0s", vec![], Fold::Folded)),
        streaming("Grep", "take_over in src/"),
        streaming("Glob", "**/*.rs"),
    ];
    s
}

fn args_other() -> Session {
    let mut s = session(ARGS_OTHER, "Attach reconnect", "local", "fix/attach-reconnect", AgentState::Running);
    s.turn_timer = Some("4s");
    s.blocks = vec![
        Block::User { text: "ask me what the rule is, then plan it", image: None },
        Block::Todo(vec![
            TodoItem { text: "Compare the client id in join()", state: 2 },
            TodoItem { text: "Test with two connections", state: 3 },
        ]),
        Block::Tool(Tool { streaming: true, ..tool("Ask", "Which transport carries observers?", "") }),
        Block::Tool(Tool { streaming: true, ..tool("Chart", "Tokens per turn", "") }),
        Block::Tool(Tool { streaming: true, ..tool("Review", "branch since main", "") }),
        Block::Tool(Tool { streaming: true, ..tool("Task", "ReviewDiff", "") }),
        Block::Tool(Tool { streaming: true, ..tool("web_search", "tokio cancellation safety", "") }),
    ];
    s
}

fn jobs() -> Session {
    let mut s = session(JOBS, "Attach reconnect", "local", "fix/attach-reconnect", AgentState::Running);
    s.blocks = vec![
        Block::User { text: "run the Mac check and park the plan", image: None },
        Block::Woken { text: "Background job finished: cargo test --workspace (ok, 3m 40s)" },
        Block::Tool(tool("Bash", "npm run dev", "started job")),
        Block::Subagents(Subagents {
            fold: Fold::Expanded,
            subs: vec![
                sub(
                    "ReviewDiff",
                    "scout",
                    "1m 12s",
                    "$0.22",
                    "No issues; one nit on the error message in take_over()",
                    SubState::Done,
                ),
                sub(
                    "CheckMacOS",
                    "task",
                    "3m 40s",
                    "",
                    "Builds and passes on the Mac; the attach tests took 2m",
                    SubState::Reading,
                ),
                sub("FindCallers", "scout", "12s", "$0.03", "Read tests/agent.rs", SubState::Running),
            ],
        }),
        Block::Job {
            name: "vite dev",
            bash: bash(
                "npm run dev",
                Some(0),
                "2m 40s",
                vec!["  VITE v7.0.0  ready in 412 ms", "  ➜  Local:   http://localhost:5173/"],
                Fold::Expanded,
            ),
        },
        Block::Plan("plan parked: gateway-login"),
        Block::Aborted,
    ];
    s
}

fn compacting() -> Session {
    let mut s = session(COMPACT, "Attach reconnect", "local", "fix/attach-reconnect", AgentState::Running);
    s.turn_timer = Some("2m 10s");
    s.blocks = vec![
        Block::User { text: "keep going on the reconnect fix", image: None },
        Block::Compaction("Compacted 38 messages · saved 41k tokens"),
        Block::Prose(vec![Md::Para(vec![p("The context is smaller now. Rerunning the attach tests.")])]),
        Block::Compacting,
    ];
    s
}

/// The transcript the cursor scenes walk over, with these units (counted from 0):
/// 0-1 the prompt's two sentences; 2 the Read; 3 a heading; 4-6 the paragraph's sentences; 7-9 three list items;
/// 10-12 three code lines; 13 the bash card; 14-15 the quote's two sentences.
fn cursor_turn() -> Vec<Block> {
    vec![
        Block::User { text: "Why does the second attach get Busy? It should take over.", image: None },
        Block::Tool(tool("Read", "src/run/serve.rs", "L340-400")),
        Block::Prose(vec![
            Md::Heading(2, "Where the flag is lost"),
            Md::Para(vec![
                p("The agent already ignores "),
                c("reconnect"),
                p(". It matches the hello with the same id. I'll make it take over without "),
                c("Busy"),
                p("."),
            ]),
            Md::List {
                ordered: true,
                items: vec![
                    vec![b("serve.rs"), p(": compare the client id before refusing")],
                    vec![b("attach.rs"), p(": send the id it already keeps in "), c("ClientAdapter")],
                    vec![b("tests/agent.rs"), p(": two connections, the second with the same id")],
                ],
            },
            Md::Code { lang: "rust", lines: vec!["if same {", "    self.take_over(hello);", "    return Ok(());"] },
        ]),
        Block::Bash(bash(
            "cargo test -p mu --test agent reconnect",
            Some(0),
            "41s",
            vec!["running 2 tests", "test result: ok. 2 passed; 0 failed"],
            Fold::Folded,
        )),
        Block::Prose(vec![Md::Quote(vec![
            p("Only the "),
            b("client id"),
            p(" decides. The "),
            c("take"),
            p(" flag is for a different client."),
        ])]),
    ]
}

fn reply_session(id: SessionId, transcript: TranscriptState, extra: Vec<Block>) -> Session {
    let mut s = session(id, "Attach reconnect", "local", "fix/attach-reconnect", AgentState::Idle);
    s.blocks = cursor_turn();
    s.blocks.extend(extra);
    s.transcript = transcript;
    s
}

fn quote() -> Session {
    let mut s = session(QUOTE, "Attach reconnect", "local", "fix/attach-reconnect", AgentState::Idle);
    s.blocks = cursor_turn();
    // The quote the reply picker put into the composer, as markdown blockquote lines.
    s.composer.before = "> The agent already ignores reconnect. It matches the hello with the same id.\n>\n> Only the client id decides.";
    s.composer.placeholder = "";
    s
}

fn parent() -> Session {
    let mut s = session(PARENT, "Attach reconnect", "local", "fix/attach-reconnect", AgentState::Running);
    let mut grep = tool("Grep", "reconnect in src/", "14 matches");
    grep.fold = Fold::Expanded;
    grep.output = vec![
        "src/run/serve.rs:370:    if let Some(old) = &self.client {",
        "src/run/serve.rs:371:        if old.who == hello.client && !hello.client.is_empty() {",
        "src/run/serve.rs:388:    // reconnect is no longer read; the client id decides",
        "src/run/attach.rs:142:    reconnect: bool,",
        "src/run/attach.rs:158:    if self.reconnect {",
        "src/run/attach.rs:161:        self.join(hello.with_take())",
        "tests/agent.rs:90:fn attach_reconnect() {",
        "tests/agent.rs:96:    let first = connect(\"laptop\", reconnect = true);",
        "tests/agent.rs:101:    assert!(second.is_ok(), \"reconnect with the same id\");",
        "tests/agent.rs:118:fn attach_busy() {",
        "tests/agent.rs:122:    assert_eq!(err, Busy);",
        "docs/remote-contracts.md:44:`reconnect` is removed",
        "docs/remote-contracts.md:57:a second client with the same id is a takeover",
        "CHANGELOG.md:12:drop the reconnect flag",
    ];
    s.blocks = vec![
        Block::User { text: "check the reconnect fix with a review and the Mac job", image: None },
        Block::Subagents(Subagents {
            fold: Fold::Expanded,
            subs: vec![
                sub(
                    "ReviewDiff",
                    "scout",
                    "1m 12s",
                    "$0.22",
                    "No issues; one nit on the error message in take_over()",
                    SubState::Done,
                ),
                sub(
                    "CheckMacOS",
                    "task",
                    "3m 40s",
                    "$0.38",
                    "Builds and passes on the Mac; the attach tests took 2m",
                    SubState::Done,
                ),
                sub("FindCallers", "scout", "12s", "$0.03", "Read tests/agent.rs", SubState::Running),
            ],
        }),
        Block::Tool(grep),
        Block::Prose(vec![Md::Para(vec![p("The grep is the only caller left; the old flag is gone.")])]),
    ];
    s
}

fn child() -> Session {
    let mut s = session(CHILD, "ReviewDiff", "scout · 1m 12s", "", AgentState::Idle);
    s.blocks = vec![
        Block::User { text: "Review the diff of the branch against main and report only real problems.", image: None },
        Block::Tool(tool("Read", "src/run/serve.rs", "L370-380")),
        Block::Tool(tool("Grep", "take_over in src/", "3 matches")),
        Block::Prose(vec![Md::Para(vec![p(
            "No issues. One nit: the error message in take_over() says Busy, but the client is taking over.",
        )])]),
    ];
    s
}

fn pictures() -> Session {
    let mut s = session(PICS, "Attach reconnect", "local", "fix/attach-reconnect", AgentState::Idle);
    let mut read = tool("Read", "screenshots/busy.png", "image");
    read.images = vec![Pic { label: "screenshots/busy.png", size: "96 KB", file: "images/layout.png" }];
    s.blocks = vec![
        Block::User { text: "the second attach still says Busy, see the screenshot", image: Some(screenshot()) },
        Block::Prose(vec![Md::Para(vec![p("I can see it: the second client is refused before the hello is read.")])]),
        Block::Tool(read),
        Block::Prose(vec![Md::Para(vec![p("The refusal is in "), c("join()"), p("; the fix goes there.")])]),
    ];
    s
}

const SCREEN: &[&str] = &[
    "pick 3f1a2c9 Compare the client id in join()",
    "pick 9b07d4e Test with two connections",
    "pick c41e0aa Document the new rule",
    "",
    "# Rebase 7d2e1f0..c41e0aa onto 7d2e1f0 (3 commands)",
    "#",
    "# Commands:",
    "# p, pick <commit> = use commit",
    "# r, reword <commit> = use commit, but edit the message",
];

fn rebase_turn(id: SessionId, keys: bool, title: &'static str) -> Session {
    let mut s = session(id, title, "local", "fix/attach-reconnect", AgentState::Running);
    s.blocks = vec![
        Block::User { text: "squash the three attach commits", image: None },
        Block::Pty(Pty { command: "git rebase -i HEAD~3", screen: SCREEN.to_vec(), keys, time: "12s" }),
    ];
    s
}

fn terminal(id: SessionId, keys: bool) -> Session {
    rebase_turn(id, keys, "Attach reconnect")
}

fn terminal_done() -> Session {
    let mut s = session(PTY_DONE, "Attach reconnect", "local", "fix/attach-reconnect", AgentState::Idle);
    s.blocks = vec![
        Block::User { text: "squash the three attach commits", image: None },
        Block::Bash(bash(
            "git rebase -i HEAD~3",
            Some(0),
            "9s",
            vec!["Successfully rebased and updated refs/heads/fix/attach-reconnect."],
            Fold::Expanded,
        )),
    ];
    s
}

fn peer() -> Session {
    let mut s = session(PTY_PEER, "Attach tests", "local", "gui-design", AgentState::Running);
    s.blocks = vec![
        Block::User { text: "run the attach tests", image: None },
        Block::Tool(tool("Read", "tests/agent.rs", "212 lines")),
    ];
    s
}
