//! Scenes for "Requests" in docs/design/gui-sketch.md, "Not sketched yet", and the dock's waiting, failure and
//! take-control states from "App and sessions". Session ids start at `BASE`.
use crate::data::{
    AgentState, Approval, Attach, AttachState, Block, Choice, Md, QKind, QOption, Question, Request, ReviewAction,
    Session, SessionId, Span, SpanStyle, Tool, session,
};
use crate::shell::{Axis, Focus, Node, Scene, Tab, View};
use crate::views::document;

pub const BASE: SessionId = 300;

const PATTERN: SessionId = BASE;
const MODELS: SessionId = BASE + 1;
const NOTE: SessionId = BASE + 2;
const SUBAGENT: SessionId = BASE + 3;
const QUEUE: SessionId = BASE + 4;
const SEVERAL: SessionId = BASE + 5;
const CONFIRM: SessionId = BASE + 6;
const FREE: SessionId = BASE + 7;
const ANSWER_NOTE: SessionId = BASE + 8;
const PLAN_TILE: SessionId = BASE + 9;
const REVIEW: SessionId = BASE + 10;
const REVIEW_TILE: SessionId = BASE + 11;
const ATTACHING: SessionId = BASE + 12;
const RECONNECTING: SessionId = BASE + 13;
const EXITED: SessionId = BASE + 14;
const DETACHED: SessionId = BASE + 15;
const BUSY: SessionId = BASE + 16;
const LOCKED: SessionId = BASE + 17;
const TAKE: SessionId = BASE + 18;
const IDLE: SessionId = BASE + 19;

pub fn scenes() -> Vec<Scene> {
    vec![
        Scene::new(
            "Requests: approval",
            vec![
                Tab::pair("Pattern", View::Session(PATTERN), View::Session(MODELS)),
                Tab::pair("Note and subagent", View::Session(NOTE), View::Session(SUBAGENT)),
                Tab::single("Queued", View::Session(QUEUE)),
            ],
        ),
        Scene::new(
            "Requests: questions",
            vec![
                Tab::pair("Several answers", View::Session(SEVERAL), View::Session(CONFIRM)),
                Tab::pair("Typed answer and note", View::Session(FREE), View::Session(ANSWER_NOTE)),
            ],
        ),
        Scene::new(
            "Requests: document review",
            vec![
                Tab::pair("Document in tile", View::Session(PLAN_TILE), View::custom(document::view, PLAN_TILE)),
                Tab::pair("Document tile focused", View::Session(PLAN_TILE), View::custom(document::view, PLAN_TILE))
                    .focused(Focus::Tile(1)),
                Tab::single("Review report", View::Session(REVIEW)),
                Tab::pair(
                    "Review report in tile",
                    View::Session(REVIEW_TILE),
                    View::custom(document::view, REVIEW_TILE),
                ),
            ],
        ),
        Scene::new(
            "Requests: connection",
            vec![
                three(
                    "Attaching, reconnecting, exited",
                    [View::Session(ATTACHING), View::Session(RECONNECTING), View::Session(EXITED)],
                ),
                three("Detached, busy, locked", [View::Session(DETACHED), View::Session(BUSY), View::Session(LOCKED)]),
                Tab::single("Take control", View::Session(TAKE)),
                Tab::pair("Take control, unfocused", View::Session(IDLE), View::Session(TAKE)),
            ],
        ),
    ]
}

/// Three tiles side by side, the first focused: the states are compared as the owner sees them in a tab.
fn three(title: &'static str, views: [View; 3]) -> Tab {
    let root = Node::Split {
        axis: Axis::Row,
        ratio: 1.0 / 3.0,
        a: Box::new(Node::Leaf(0)),
        b: Box::new(Node::Split {
            axis: Axis::Row,
            ratio: 0.5,
            a: Box::new(Node::Leaf(1)),
            b: Box::new(Node::Leaf(2)),
        }),
    };
    Tab::new(title, views.to_vec(), root)
}

pub fn sessions() -> Vec<Session> {
    vec![
        approval_pattern(),
        approval_models(),
        approval_note(),
        approval_subagent(),
        approval_queued(),
        questions_several(),
        questions_confirm(),
        questions_free(),
        questions_note(),
        plan_in_tile(),
        review_report(REVIEW, false, Some("the error text can wait")),
        review_report(REVIEW_TILE, true, None),
        attach_state(
            ATTACHING,
            "Fix flaky attach test",
            "devbox",
            "fix/attach",
            AgentState::Idle,
            Attach { state: AttachState::Attaching, line: "Attaching to devbox and catching up on 214 messages" },
        ),
        attach_state(
            RECONNECTING,
            "Deploy pod adapter",
            "test-cluster",
            "pod-adapter",
            AgentState::Idle,
            Attach { state: AttachState::Reconnecting, line: "Connection to test-cluster lost · reconnecting in 8s" },
        ),
        attach_state(
            EXITED,
            "Formula audit",
            "build-pod-3",
            "main",
            AgentState::Idle,
            Attach { state: AttachState::Exited, line: "The agent on build-pod-3 exited" },
        ),
        attach_state(
            DETACHED,
            "Attach reconnect",
            "devbox",
            "fix/attach-reconnect",
            AgentState::Idle,
            Attach { state: AttachState::Detached, line: "Detached · the agent on devbox keeps running" },
        ),
        attach_state(
            BUSY,
            "Fix flaky attach test",
            "devbox",
            "fix/attach",
            AgentState::NeedsYou,
            Attach { state: AttachState::Busy, line: "laptop has this session since 14:02" },
        ),
        attach_state(
            LOCKED,
            "Deploy pod adapter",
            "test-cluster",
            "pod-adapter",
            AgentState::NeedsYou,
            Attach { state: AttachState::Locked, line: "The agent's state is locked" },
        ),
        take_control(),
        plain(IDLE, "Attach reconnect", "local", "fix/attach-reconnect"),
    ]
}

// ---------------------------------------------------------------- content helpers

fn plain_text(text: &'static str) -> Span {
    Span { text, style: SpanStyle::Plain }
}

fn prose(text: &'static str) -> Block {
    Block::Prose(vec![Md::Para(vec![plain_text(text)])])
}

fn user(text: &'static str) -> Block {
    Block::User { text, image: None }
}

fn tool(verb: &'static str, target: &'static str, facts: &'static str) -> Block {
    Block::Tool(Tool { verb, target, facts, streaming: false, error: vec![] })
}

/// A session that asks: its composer says the agent waits for the answer, as the other scenes' do.
fn asking(id: SessionId, title: &'static str, host: &'static str, branch: &'static str) -> Session {
    let mut s = session(id, title, host, branch, AgentState::NeedsYou);
    s.mode = "ask";
    s.composer.placeholder = "Message mu — the agent waits for your answer above";
    s
}

/// A plain session: a prompt and a reply, the composer empty.
fn plain(id: SessionId, title: &'static str, host: &'static str, branch: &'static str) -> Session {
    let mut s = session(id, title, host, branch, AgentState::Idle);
    s.blocks = vec![user("make the attach test wait for the agent's first line"), prose("Done, the test waits now.")];
    s
}

fn choice(key: &'static str, label: &'static str, detail: &'static str) -> Choice {
    Choice { key, label, detail }
}

fn approval(title: &'static str, body: &'static str, choices: Vec<Choice>) -> Approval {
    Approval {
        title,
        from: None,
        why: "not covered by your rules (mode: ask)",
        body,
        choices,
        selected: 0,
        back: false,
        pattern: None,
        note: None,
    }
}

// ---------------------------------------------------------------- approval

/// `e`: the pattern step, the prefilled pattern in a text field in place of the choices.
fn approval_pattern() -> Session {
    let mut s = asking(PATTERN, "Pod adapter tests", "test-cluster", "pod-adapter");
    s.blocks = vec![user("apply the new adapter manifest"), tool("Read", "deploy/mu-adapter.yaml", "64 lines")];
    let mut a = approval(
        "bash: kubectl apply -f deploy/mu-adapter.yaml",
        "kubectl apply -f deploy/mu-adapter.yaml --namespace mu",
        vec![
            choice("1", "Yes, just this once", ""),
            choice("2", "For what it asked for", "kubectl apply -f deploy/mu-adapter.yaml"),
            choice("3", "For kubectl apply", "kubectl apply *"),
            choice("4", "No", ""),
        ],
    );
    a.pattern = Some("kubectl apply *");
    s.request = Some(Request::Approval(a));
    s
}

/// The choices that run the call on another model come after "Yes" and before the widths.
fn approval_models() -> Session {
    let mut s = asking(MODELS, "Bump omp to 0.46", "local", "maint/omp");
    s.blocks = vec![user("bump serde and check the lockfile"), tool("Grep", "`serde` in Cargo.lock", "3 matches")];
    s.request = Some(Request::Approval(approval(
        "bash: cargo update -p serde",
        "cargo update -p serde",
        vec![
            choice("1", "Yes", ""),
            choice("2", "Yes, on @cheap", "haiku-5-5"),
            choice("3", "For what it asked for", "cargo update -p serde"),
            choice("4", "For cargo update", "cargo update *"),
            choice("5", "No", ""),
        ],
    )));
    s
}

/// Tab: a note on the highlighted choice, in a field under the choices.
fn approval_note() -> Session {
    let mut s = asking(NOTE, "Desktop app", "local", "gui-design");
    s.blocks = vec![user("push the design branch"), prose("The branch is up to date with main.")];
    let mut a = approval(
        "bash: git push origin HEAD:refs/heads/gui-design",
        "git push origin HEAD:refs/heads/gui-design",
        vec![
            choice("1", "Yes, just this once", ""),
            choice("2", "For what it asked for", "git push origin HEAD:refs/heads/gui-design"),
            choice("3", "For git push", "git push *"),
            choice("4", "No", ""),
        ],
    );
    a.note = Some("after the Mac job is green");
    s.request = Some(Request::Approval(a));
    s
}

/// A call a subagent asks for: its name is the request's `from`, shown above the reason.
fn approval_subagent() -> Session {
    let mut s = asking(SUBAGENT, "Attach reconnect", "local", "fix/attach-reconnect");
    s.blocks = vec![user("fix the clippy error in serve.rs"), tool("Read", "src/run/serve.rs", "L370-380")];
    let mut a = approval(
        "edit: src/run/serve.rs",
        "{\n  \"path\": \"src/run/serve.rs\",\n  \"edits\": 1\n}",
        vec![
            choice("1", "Yes, just this once", ""),
            choice("2", "For what it asked for", "src/run/serve.rs"),
            choice("3", "For src/run/*", "src/run/*"),
            choice("4", "No", ""),
        ],
    );
    a.from = Some("FixClippy");
    s.request = Some(Request::Approval(a));
    s
}

/// One of three requests waiting in the session: `1 of 3` on the top line.
fn approval_queued() -> Session {
    let mut s = asking(QUEUE, "Formula audit", "build-pod-3", "main");
    s.blocks = vec![user("audit the formula before the release")];
    s.request = Some(Request::Approval(approval(
        "bash: brew audit --strict mu-pod",
        "brew audit --strict mu-pod",
        vec![
            choice("1", "Yes, just this once", ""),
            choice("2", "For what it asked for", "brew audit --strict mu-pod"),
            choice("3", "For brew audit", "brew audit *"),
            choice("4", "No", ""),
        ],
    )));
    s.request_place = Some((1, 3));
    s
}

// ---------------------------------------------------------------- questions

fn qopt(label: &'static str, desc: &'static str, recommended: bool, preview: Option<&'static str>) -> QOption {
    QOption { label, desc, recommended, preview, checked: false }
}

fn question(header: &'static str, index: u8, total: u8, context: &'static str, text: &'static str) -> Question {
    Question {
        header,
        index,
        total,
        context,
        question: text,
        options: vec![],
        kind: QKind::Single,
        free: None,
        skippable: false,
        note: None,
        selected: 0,
    }
}

/// Several answers at once: checkboxes, two of them marked.
fn questions_several() -> Session {
    let mut s = asking(SEVERAL, "Desktop app", "local", "gui-design");
    s.mode = "plan";
    s.blocks = vec![user("which checks should the Mac run?"), tool("Read", ".github/workflows/ci.yml", "140 lines")];
    let mut q = question(
        "Mac job",
        1,
        2,
        "The macOS job runs what you pick, after the Linux one.",
        "Which checks does the Mac job run?",
    );
    q.kind = QKind::Multi;
    q.options = vec![
        QOption { checked: true, ..qopt("Attach tests", "The reconnect tests", false, None) },
        QOption { checked: true, ..qopt("Full workspace tests", "About nine minutes on the Mac", false, None) },
        qopt("Clippy", "", false, None),
        qopt("Benchmarks", "Slow; run by hand", false, None),
    ];
    q.selected = 1;
    s.request = Some(Request::Question(q));
    s
}

/// A yes or no question, on `y` and `n`.
fn questions_confirm() -> Session {
    let mut s = asking(CONFIRM, "Desktop app", "local", "gui-design");
    s.mode = "plan";
    s.blocks = vec![user("keep the old hello working?"), prose("The old clients send hello without a role.")];
    let mut q = question(
        "Wire bump",
        3,
        3,
        "Clients built before the bump send hello without a role.",
        "Keep the old hello semantics for one release?",
    );
    q.kind = QKind::Confirm;
    q.options = vec![
        qopt("Yes", "Old clients keep working", false, None),
        qopt("No", "Clients must update together", false, None),
    ];
    s.request = Some(Request::Question(q));
    s
}

/// The free row highlighted: a text field with the answer typed in it, and the Skip row after it.
fn questions_free() -> Session {
    let mut s = asking(FREE, "Desktop app", "local", "gui-design");
    s.mode = "plan";
    s.blocks = vec![user("settle who may answer"), prose("Two options and a free answer; I'll wait for yours.")];
    let mut q = question("Approvals", 2, 3, "A cockpit needs more than one client.", "Who may answer an approval?");
    q.options = vec![
        qopt("Any connection", "The first answer wins", true, None),
        qopt("Only the controlling one", "Observers wait", false, None),
    ];
    q.free = Some("the laptop, when it controls");
    q.skippable = true;
    q.selected = 2;
    s.request = Some(Request::Question(q));
    s
}

/// A note on the highlighted option, with the option's preview beside the list.
fn questions_note() -> Session {
    let mut s = asking(ANSWER_NOTE, "Desktop app", "local", "gui-design");
    s.mode = "plan";
    s.blocks = vec![user("settle how observers connect"), prose("I'll ask the connection question first.")];
    let mut q = question(
        "Desktop app",
        1,
        3,
        "The agent accepts one client today; a cockpit needs more.",
        "How does a connection become an observer?",
    );
    q.options = vec![
        qopt("Role in hello", "Explicit; old semantics kept", true, Some("{\"hello\": {\n  \"role\": \"observe\"\n}}")),
        qopt("Observer by default", "Busy disappears", false, Some("{\"hello\": {\n  \"control\": false\n}}")),
    ];
    q.free = Some("");
    q.skippable = true;
    q.note = Some("keeps the socket");
    s.request = Some(Request::Question(q));
    s
}

// ---------------------------------------------------------------- document review

/// The gateway plan, with its document open in a tile: the dock keeps the actions.
fn plan_in_tile() -> Session {
    let mut s = asking(PLAN_TILE, "Gateway sign-in", "local", "feat/gateway-login");
    s.mode = "plan";
    s.blocks = vec![
        user("plan how /login signs in to a gateway provider"),
        tool("Read", "plugins/gateway/src/main.rs", "310 lines"),
        Block::Plan("Plan parked: Sign in to gateway providers from /login"),
    ];
    s.request = Some(Request::Review(crate::data::plan_review(true)));
    s
}

/// The `/review` report: its verdict heading, the findings and the actions the review offers.
fn review_report(id: SessionId, in_tile: bool, note: Option<&'static str>) -> Session {
    let mut s = asking(id, "Attach reconnect", "local", "fix/attach-reconnect");
    s.blocks = vec![user("review the branch"), tool("Read", "src/run/serve.rs", "L340-400")];
    let mut review = crate::data::plan_review(in_tile);
    review.kind = "Review";
    review.title = "2 findings, 1 blocking";
    review.doc = review_doc();
    review.actions = vec![
        ReviewAction { key: "1", label: "Send 1 blocking finding", detail: "" },
        ReviewAction { key: "2", label: "Send all 2 findings", detail: "" },
        ReviewAction { key: "3", label: "Choose findings…", detail: "" },
        ReviewAction { key: "4", label: "Dismiss", detail: "" },
    ];
    review.selected = 0;
    review.models = vec![];
    review.model = 0;
    review.note = note;
    s.request = Some(Request::Review(review));
    s
}

fn review_doc() -> Vec<Md> {
    let span = |text, style| Span { text, style };
    vec![
        Md::Heading(2, "Review: NEEDS FIXES"),
        Md::Para(vec![plain_text("A second client with a different id is now refused with the wrong error.")]),
        Md::Para(vec![
            span("fix/attach-reconnect", SpanStyle::Code),
            plain_text(" · 4 files +38/−6 · reviewer opus-5"),
        ]),
        Md::Heading(3, "Findings"),
        Md::Para(vec![
            span("1. [P1] An empty client id takes over", SpanStyle::Bold),
            plain_text(" — "),
            span("src/run/serve.rs:373", SpanStyle::Code),
        ]),
        Md::Para(vec![
            plain_text("The new branch compares the ids before checking that the id is not empty, so an "),
            span("hello", SpanStyle::Code),
            plain_text(" without a client takes the session."),
        ]),
        Md::Para(vec![
            span("2. [P2] The refusal names the removed flag", SpanStyle::Bold),
            plain_text(" — "),
            span("src/run/attach.rs:512", SpanStyle::Code),
        ]),
        Md::Para(vec![
            plain_text("It still tells the user to pass "),
            span("--reconnect", SpanStyle::Code),
            plain_text("."),
        ]),
        Md::Heading(3, "Minor (not sent by default)"),
        Md::List {
            ordered: false,
            items: vec![vec![
                plain_text("[P3] Test name does not say which client holds the session — "),
                span("tests/agent.rs:91", SpanStyle::Code),
            ]],
        },
    ]
}

// ---------------------------------------------------------------- dock states and taking control

/// A session whose connection state takes the dock's place. Its prompt is in the transcript above.
fn attach_state(
    id: SessionId,
    title: &'static str,
    host: &'static str,
    branch: &'static str,
    state: AgentState,
    attach: Attach,
) -> Session {
    let mut s = session(id, title, host, branch, state);
    s.blocks = vec![user("keep the agent running while I'm away"), prose("The agent is still working on the tests.")];
    s.request = Some(Request::Attach(attach));
    s
}

/// Another connection controls the session; this one has a prompt typed, and asks to take control.
fn take_control() -> Session {
    let mut s = session(TAKE, "Desktop app", "local", "gui-design", AgentState::Idle);
    s.blocks = vec![user("settle the observer model"), prose("Waiting for the other connection to finish its turn.")];
    s.controlled_by = Some("laptop");
    s.composer.before = "run the attach tests on the Mac too";
    s.composer.placeholder = "Message mu — laptop controls this session";
    s.request = Some(Request::TakeControl);
    s
}
