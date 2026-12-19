//! Scenes of the dock area (`mu-gui --shots`): the requests (approvals, questions, plans and reports), the
//! connection's states and the passphrase. Each state is a mu-front state the session would hold, with keys sent
//! through the same methods the key layer uses.
use super::{Build, Scene, fixtures};
use crate::session::SessionView;
use crate::theme::{Theme, metrics};
use crate::views::dock::{ConnState, Dock, ReviewDock, SecretState, SecretStatus};
use crate::views::request::{self};
use crate::views::{ViewCtx, dim, meta, ui};
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, App, Div, Window, div};
use mu_base::config::AskLayout;
use mu_base::events::{
    ActionInput, ActionSpec, AgentEvent, Artifact, AskOption, AskQuestion, PreviewKind, ReviewRequest,
};
use mu_base::permissions::{ApprovalRequest, Grant, GrantWidth, ModelChoice};
use mu_front::approve::ApproveState;
use mu_front::ask::AskState;
use mu_front::attach::SecretAsk;
use mu_front::dialogs::Dialogs;
use mu_front::host::models::Tier;
use mu_front::keymap::Keymap;
use mu_front::keys::{Key, KeyCode};
use mu_front::review::Review;
use std::path::PathBuf;
use std::rc::Rc;
use tokio::sync::oneshot;

const AREA: &str = "Dock";

pub fn scenes() -> Vec<Scene> {
    let s = |name: &'static str, height: f32, light: bool, build: Build| Scene {
        area: AREA,
        name,
        width: 560.0,
        height,
        light,
        build,
    };
    vec![
        s("question, session history", 600., true, session_history),
        s("command secret", 280.0, false, command_secret_scene),
        s("approval, bash with a grant", 300.0, true, approval_push),
        s("approval, typed pattern", 300.0, false, approval_pattern),
        s("approval, note on a choice", 340.0, false, approval_note),
        s("approval, from a subagent", 340.0, false, approval_subagent),
        s("approval, model choice", 320.0, false, approval_models),
        s("approval, where to remember", 300.0, false, approval_scope),
        s("approval, in an unfocused tile", 390.0, false, approval_unfocused),
        s("approval, one of three waiting", 300.0, false, approval_queued),
        s("question, single with previews", 420.0, false, question_single),
        s("question, several answers", 440.0, false, question_several),
        s("question, yes or no", 340.0, false, question_confirm),
        s("question, typed answer", 400.0, false, question_typed),
        s("question, note on an option", 400.0, false, question_note),
        s("questions, review of the answers", 300.0, false, question_review),
        s("plan review, document in the dock", 560.0, false, plan_in_dock),
        s("plan review, document in its tile", 300.0, false, plan_in_tile),
        s("review report", 560.0, false, report),
        s("connection, reconnecting", 120.0, false, reconnecting),
        s("connection, starting an agent", 120.0, false, starting),
        s("connection, restarting an agent", 120.0, false, restarting),
        s("connection, the agent did not start", 120.0, false, start_failed),
        s("connection, exited", 120.0, false, exited),
        s("connection, detached", 120.0, false, detached),
        s("passphrase, first try", 240.0, false, passphrase_first),
        s("passphrase, refused", 260.0, false, passphrase_refused),
        Scene {
            area: AREA,
            name: "request in a floating panel",
            width: 680.0,
            height: 420.0,
            light: false,
            build: floating_panel,
        },
        artifact_scene("ask artifact: A, a picture", artifact_a_picture),
        artifact_scene("ask artifact: A, a document", artifact_a_document),
        artifact_scene("ask artifact: A, a page opened", artifact_a_page),
        artifact_scene("ask artifact: B, a picture", artifact_b_picture),
    ]
}

fn artifact_scene(name: &'static str, build: Build) -> Scene {
    Scene { area: AREA, name, width: 1280.0, height: 800.0, light: false, build }
}

// ---------------------------------------------------------------- helpers

/// The dock the session shows: one dialog, on screen.
fn shown(d: Dock) -> Dialogs<Dock> {
    let mut ds = Dialogs::default();
    ds.open(d);
    ds
}

/// A tile with the dock at its foot.
fn frame(t: &Theme, d: &Dialogs<Dock>, focused: bool, dimmed: bool) -> AnyElement {
    let c = ViewCtx { t, focused, dimmed, hints: super::hints() };
    div().size_full().bg(t.window).children(request::dock(&c, d, &Keymap::defaults(), None)).into_any_element()
}

/// The transcript above a dock, in the look of the rest of a tile.
fn transcript(t: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(pt(metrics::STACK))
        .p(pt(metrics::PAD))
        .child(ui(t).child("$ cargo test -p mu --test agent reconnect"))
        .child(meta(t).child("✓ 0 · 41s"))
        .child(ui(t).child("The reconnect tests pass on Linux; the Mac job is next."))
}

fn approve_keys(mut a: ApproveState, codes: &[KeyCode]) -> ApproveState {
    let km = Keymap::defaults();
    for c in codes {
        a = a.key(Key::plain(*c), &km).0.expect("the dialog stays open");
    }
    a
}

fn ask_keys(mut a: AskState, codes: &[KeyCode]) -> AskState {
    let km = Keymap::defaults();
    for c in codes {
        a = a.key(Key::plain(*c), &km).0.expect("the ask stays open");
    }
    a
}

fn typed(s: &str) -> Vec<KeyCode> {
    s.chars().map(KeyCode::Char).collect()
}

fn request(
    tool: &str,
    title: &str,
    body: &str,
    from: Option<&str>,
    wider: &[(&str, &str)],
    models: Vec<ModelChoice>,
) -> ApprovalRequest {
    ApprovalRequest {
        tool: tool.into(),
        call_id: "call-1".into(),
        title: title.into(),
        reason: "not covered by your rules (mode: ask)".into(),
        body: body.into(),
        from: from.map(Into::into),
        grant: Some(Grant {
            tool: tool.into(),
            patterns: vec![body.into()],
            wider: wider
                .iter()
                .map(|(label, pattern)| GrantWidth { label: (*label).into(), patterns: vec![(*pattern).into()] })
                .collect(),
        }),
        models,
        secret: None,
    }
}

fn push_request() -> ApprovalRequest {
    request(
        "bash",
        "bash: git push origin HEAD:refs/heads/gui-design",
        "git push origin HEAD:refs/heads/gui-design",
        None,
        &[("git push", "git push *")],
        Vec::new(),
    )
}

fn opt(label: &str, desc: Option<&str>, preview: Option<&str>) -> AskOption {
    AskOption {
        label: label.into(),
        description: desc.map(Into::into),
        preview: preview.map(Into::into),
        kind: preview.map(|_| PreviewKind::Code),
        artifact: None,
    }
}

fn question(header: &str, text: &str, context: Option<&str>, options: Vec<AskOption>) -> AskQuestion {
    AskQuestion {
        question: text.into(),
        context: context.map(Into::into),
        header: Some(header.into()),
        options,
        multi: false,
        recommended: None,
        confirm: false,
        skippable: false,
    }
}

// ---------------------------------------------------------------- approvals

fn approval_push(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let (tx, _rx) = oneshot::channel();
    let a = ApproveState::new(push_request(), tx);
    frame(t, &shown(Dock::Approve(Box::new(a))), true, false)
}

fn approval_pattern(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let (tx, _rx) = oneshot::channel();
    let a = approve_keys(ApproveState::new(push_request(), tx), &[KeyCode::Char('e')]);
    frame(t, &shown(Dock::Approve(Box::new(a))), true, false)
}

fn approval_note(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let (tx, _rx) = oneshot::channel();
    let mut codes = vec![KeyCode::Down, KeyCode::Tab];
    codes.extend(typed("after the Mac job is green"));
    let a = approve_keys(ApproveState::new(push_request(), tx), &codes);
    frame(t, &shown(Dock::Approve(Box::new(a))), true, false)
}

fn approval_subagent(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let (tx, _rx) = oneshot::channel();
    let req = request(
        "edit",
        "edit: src/run/serve.rs",
        "{\n  \"path\": \"src/run/serve.rs\",\n  \"edits\": 1\n}",
        Some("FixClippy"),
        &[("src/run/*", "src/run/*")],
        Vec::new(),
    );
    frame(t, &shown(Dock::Approve(Box::new(ApproveState::new(req, tx)))), true, false)
}

fn approval_models(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let (tx, _rx) = oneshot::channel();
    let models =
        vec![ModelChoice { label: "Yes, on @cheap".into(), detail: "haiku-5-5".into(), selector: "@cheap".into() }];
    let req = request(
        "bash",
        "bash: cargo update -p serde",
        "cargo update -p serde",
        None,
        &[("cargo update", "cargo update *")],
        models,
    );
    frame(t, &shown(Dock::Approve(Box::new(ApproveState::new(req, tx)))), true, false)
}

fn approval_scope(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let (tx, _rx) = oneshot::channel();
    let a = approve_keys(ApproveState::new(push_request(), tx), &[KeyCode::Down, KeyCode::Down, KeyCode::Enter]);
    frame(t, &shown(Dock::Approve(Box::new(a))), true, false)
}

fn approval_unfocused(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let (tx, _rx) = oneshot::channel();
    let a = ApproveState::new(push_request(), tx);
    let c = ViewCtx { t, focused: false, dimmed: true, hints: super::hints() };
    let d = shown(Dock::Approve(Box::new(a)));
    let km = Keymap::defaults();
    div()
        .size_full()
        .bg(t.window)
        .child(dim(&c, transcript(t)))
        .children(request::dock(&c, &d, &km, None))
        .into_any_element()
}

fn approval_queued(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let mut d: Dialogs<Dock> = Dialogs::default();
    // The receivers stay alive: a dropped one would close its request.
    let mut replies = Vec::new();
    for title in ["bash: brew audit --strict mu-pod", "bash: cargo test -p mu", "bash: git push origin HEAD"] {
        let (tx, rx) = oneshot::channel();
        replies.push(rx);
        let req = request("bash", title, title.trim_start_matches("bash: "), None, &[], Vec::new());
        d.start_approve(req, tx);
    }
    frame(t, &d, true, false)
}

// ---------------------------------------------------------------- questions

fn session_history(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let mut q = question(
        "Session history",
        "What should happen to older messages?",
        Some(
            "Opening a long session on the phone can take several seconds. Most of that time goes into loading messages you can’t see yet. The full history is still available on the host.",
        ),
        vec![
            opt(
                "Load as you scroll",
                Some("Open the latest 50 messages immediately. Scrolling back needs a connection to the host."),
                None,
            ),
            opt(
                "Download in the background",
                Some("Start with the latest 50, then fetch the rest. You can read offline once the download finishes."),
                None,
            ),
            opt(
                "Load everything up front",
                Some("Keep the current delay, but make the entire session searchable as soon as it opens."),
                None,
            ),
        ],
    );
    q.recommended = Some(0);
    q.skippable = true;
    let (tx, _) = oneshot::channel();
    frame(t, &shown(Dock::Ask(Box::new(AskState::new(vec![q], tx)))), true, false)
}

fn question_single(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let (tx, _rx) = oneshot::channel();
    let mut first = question(
        "Desktop app",
        "How does a connection become an observer?",
        Some("The agent accepts one client today; a cockpit needs more."),
        vec![
            opt(
                "Role in hello",
                Some("Explicit; old semantics kept"),
                Some("{\"hello\": {\n  \"role\": \"observe\"\n}}"),
            ),
            opt("Observer by default", Some("Busy disappears"), Some("{\"hello\": {\n  \"control\": false\n}}")),
        ],
    );
    first.recommended = Some(0);
    let qs = vec![
        first,
        question("Mac job", "Which checks does the Mac job run?", None, vec![opt("Clippy", None, None)]),
        question("Wire bump", "Keep the old hello?", None, vec![opt("Yes", None, None)]),
    ];
    frame(t, &shown(Dock::Ask(Box::new(AskState::new(qs, tx)))), true, false)
}

fn question_several(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let (tx, _rx) = oneshot::channel();
    let mut first = question(
        "Mac job",
        "Which checks does the Mac job run?",
        Some("The macOS job runs what you pick, after the Linux one."),
        vec![
            opt("Attach tests", Some("The reconnect tests"), None),
            opt("Full workspace tests", Some("About nine minutes on the Mac"), None),
            opt("Clippy", None, None),
            opt("Benchmarks", Some("Slow; run by hand"), None),
        ],
    );
    first.multi = true;
    let qs = vec![first, question("Wire bump", "Keep the old hello?", None, vec![opt("Yes", None, None)])];
    // Space marks a row; Down moves to the next.
    let a = ask_keys(AskState::new(qs, tx), &[KeyCode::Char(' '), KeyCode::Down, KeyCode::Char(' ')]);
    frame(t, &shown(Dock::Ask(Box::new(a))), true, false)
}

fn question_confirm(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let (tx, _rx) = oneshot::channel();
    let mut last = question(
        "Wire bump",
        "Keep the old hello semantics for one release?",
        Some("Clients built before the bump send hello without a role."),
        vec![opt("Yes", Some("Old clients keep working"), None), opt("No", Some("Clients must update together"), None)],
    );
    last.confirm = true;
    let qs = vec![
        question("Desktop app", "Which app?", None, vec![opt("Desktop", None, None)]),
        question("Approvals", "Who may answer?", None, vec![opt("Any", None, None)]),
        last,
    ];
    let a = ask_keys(AskState::new(qs, tx), &[KeyCode::Char('1'), KeyCode::Char('1')]);
    frame(t, &shown(Dock::Ask(Box::new(a))), true, false)
}

fn question_typed(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let (tx, _rx) = oneshot::channel();
    let mut second = question(
        "Approvals",
        "Who may answer an approval?",
        Some("A cockpit needs more than one client."),
        vec![
            opt("Any connection", Some("The first answer wins"), None),
            opt("Only the controlling one", Some("Observers wait"), None),
        ],
    );
    second.skippable = true;
    let qs = vec![
        question("Desktop app", "Which app?", None, vec![opt("Desktop", None, None)]),
        second,
        question("Wire bump", "Keep it?", None, vec![opt("Yes", None, None)]),
    ];
    let mut codes = vec![KeyCode::Char('1'), KeyCode::Down, KeyCode::Down, KeyCode::Enter];
    codes.extend(typed("the laptop, when it controls"));
    let a = ask_keys(AskState::new(qs, tx), &codes);
    frame(t, &shown(Dock::Ask(Box::new(a))), true, false)
}

fn question_note(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let (tx, _rx) = oneshot::channel();
    let mut first = question(
        "Desktop app",
        "How does a connection become an observer?",
        Some("The agent accepts one client today; a cockpit needs more."),
        vec![
            opt(
                "Role in hello",
                Some("Explicit; old semantics kept"),
                Some("{\"hello\": {\n  \"role\": \"observe\"\n}}"),
            ),
            opt("Observer by default", Some("Busy disappears"), Some("{\"hello\": {\n  \"control\": false\n}}")),
        ],
    );
    first.recommended = Some(0);
    let qs = vec![
        first,
        question("Mac job", "Which checks?", None, vec![opt("Clippy", None, None)]),
        question("Wire bump", "Keep it?", None, vec![opt("Yes", None, None)]),
    ];
    let mut codes = vec![KeyCode::Tab];
    // Long enough to wrap; the caret is moved back into the text to show it sits at the cursor.
    codes.extend(typed(
        "Keep the socket open for the Mac app, and let a second client join as an Observer until it asks for control",
    ));
    codes.extend([KeyCode::Left; 12]);
    let a = ask_keys(AskState::new(qs, tx), &codes);
    frame(t, &shown(Dock::Ask(Box::new(a))), true, false)
}

fn question_review(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let (tx, _rx) = oneshot::channel();
    let qs = vec![
        question("Desktop app", "Which app?", None, vec![opt("Desktop", None, None), opt("Terminal", None, None)]),
        question(
            "Approvals",
            "Who may answer?",
            None,
            vec![opt("Any connection", None, None), opt("Only the controlling one", None, None)],
        ),
    ];
    // Answering each question in turn leaves the review of the answers on screen.
    let a = ask_keys(AskState::new(qs, tx), &[KeyCode::Char('1'), KeyCode::Char('2')]);
    frame(t, &shown(Dock::Ask(Box::new(a))), true, false)
}

// ---------------------------------------------------------------- plans and reports

const PLAN: &str = "## Plan\n\n1. Add `/login` for gateway providers.\n2. Reuse the ChatGPT sign-in screens.\n3. Read the provider list from `providers.toml`.\n\nNothing is written until the plan is approved.";

const REPORT: &str = "## Review: NEEDS FIXES\n\nA second client with a different id is now refused with the wrong error.\n\n\
### Findings\n\n1. **[P1] An empty client id takes over** — `src/run/serve.rs:373`\n\n\
The new branch compares the ids before checking that the id is not empty, so an `hello` without a client takes the session.\n\n\
2. **[P2] The refusal names the removed flag** — `src/run/attach.rs:512`\n\n\
It still tells the user to pass `--reconnect`.\n\n\
### Minor (not sent by default)\n\n- [P3] Test name does not say which client holds the session — `tests/agent.rs:91`";

fn action(id: &str, label: &str, input: ActionInput, approves: bool) -> ActionSpec {
    ActionSpec { id: id.into(), label: label.into(), disabled: false, input, keeps_context: false, approves }
}

fn review_request(
    header: &str,
    title: &str,
    content: &str,
    actions: Vec<ActionSpec>,
    models: bool,
    note: Option<&str>,
) -> ReviewRequest {
    ReviewRequest {
        header: header.into(),
        title: title.into(),
        uri: None,
        file: None,
        content: content.into(),
        note: note.map(Into::into),
        actions,
        default: 0,
        models,
        cancel_turn: false,
        cancel_notice: String::new(),
    }
}

fn tiers() -> Vec<Tier> {
    vec![
        Tier { role: "smol".into(), detail: "fast".into(), model: Some("@smol".into()) },
        Tier { role: "default".into(), detail: "the session's".into(), model: None },
    ]
}

fn plan_review(in_tile: bool) -> Dialogs<Dock> {
    let (tx, _rx) = oneshot::channel();
    let actions = vec![
        action("execute", "Approve and execute", ActionInput::None, true),
        action("compact", "Approve and compact context", ActionInput::None, true),
        action("keep", "Approve and keep context", ActionInput::None, true),
        action("park", "Park plan", ActionInput::None, false),
        action("refine", "Refine plan", ActionInput::Required, false),
    ];
    let review =
        Review::new(review_request("Plan review", "Gateway sign-in", PLAN, actions, true, None), None, tiers());
    shown(Dock::Review(Box::new(ReviewDock::new(review, tx, in_tile))))
}

fn plan_in_dock(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    frame(t, &plan_review(false), true, false)
}

fn plan_in_tile(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    frame(t, &plan_review(true), true, false)
}

fn report(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let (tx, _rx) = oneshot::channel();
    let actions = vec![
        action("send-blocking", "Send 1 blocking finding", ActionInput::None, false),
        action("send-all", "Send all 2 findings", ActionInput::None, false),
        action("choose", "Choose findings…", ActionInput::None, false),
        action("dismiss", "Dismiss", ActionInput::None, false),
    ];
    let req =
        review_request("Review", "2 findings, 1 blocking", REPORT, actions, false, Some("the error text can wait"));
    let review = Review::new(req, None, Vec::new());
    frame(t, &shown(Dock::Review(Box::new(ReviewDock::new(review, tx, false)))), true, false)
}

// ---------------------------------------------------------------- connection and passphrase

fn connection(t: &Theme, state: ConnState) -> AnyElement {
    frame(t, &shown(Dock::Connection(state, crate::ux::buttons::ButtonFocus::default())), true, false)
}

fn reconnecting(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    connection(t, ConnState::Reconnecting { host: "test-cluster".into(), secs: 8, can_restart: true })
}

fn starting(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    connection(t, ConnState::Starting { host: "devbox".into() })
}

fn restarting(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    connection(t, ConnState::Restarting { host: "build-pod-3".into() })
}

fn start_failed(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    connection(t, ConnState::StartFailed { host: "devbox".into(), why: "cannot create the session file".into() })
}

fn exited(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    connection(t, ConnState::Exited { host: "build-pod-3".into(), can_restart: true })
}

fn detached(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    connection(t, ConnState::Detached { host: "devbox".into() })
}

fn command_secret_scene(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let (tx, _rx) = oneshot::channel();
    let secret = mu_base::permissions::SecretRequest {
        label: "GitHub token".into(),
        env: "GH_TOKEN".into(),
        cwd: "~/code/web".into(),
        host: "This Mac".into(),
    };
    let req = ApprovalRequest {
        tool: "bash".into(),
        call_id: "c1".into(),
        title: "bash: gh pr checks 482 --repo acme/web".into(),
        reason: "Pass GitHub token as GH_TOKEN for this run only".into(),
        body: "gh pr checks 482 --repo acme/web".into(),
        from: None,
        grant: None,
        models: Vec::new(),
        secret: Some(Box::new(secret.clone())),
    };
    let mut state = crate::views::dock::CommandSecretState::new(req, secret, tx);
    state.text.push_str("ghp_exampletoken");
    frame(t, &shown(Dock::CommandSecret(Box::new(state))), true, false)
}
fn passphrase(t: &Theme, status: SecretStatus) -> AnyElement {
    let (tx, _rx) = oneshot::channel();
    let ask = SecretAsk { prompt: "passphrase for ~/.ssh/id_ed25519:".into(), reply: tx };
    let secret = SecretState {
        ask,
        text: crate::ux::secret::Secret::default(),
        status,
        buttons: crate::ux::buttons::ButtonFocus::default(),
    };
    frame(t, &shown(Dock::Secret(Box::new(secret))), true, false)
}

fn passphrase_first(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    passphrase(t, SecretStatus::First)
}

fn passphrase_refused(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    passphrase(t, SecretStatus::Refused)
}

// ---------------------------------------------------------------- a request in a floating panel

fn floating_panel(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let (tx, _rx) = oneshot::channel();
    let d = shown(Dock::Approve(Box::new(ApproveState::new(push_request(), tx))));
    let c = ViewCtx { t, focused: true, dimmed: false, hints: super::hints() };
    request::in_panel(&c, &d, &Keymap::defaults(), transcript(t)).unwrap_or_else(|| div().into_any_element())
}

// ---------------------------------------------------------------- a question whose options carry artifacts

const CONTEXT: &str = "Each option is a rendered sketch of the same screen.";
const QUESTION: &str = "Which sketch option should we build?";
const LABELS: [&str; 3] = ["Sidebar and list", "Tile grid", "Chat and panel"];
const URLS: [&str; 3] = [
    "https://mu.example/sketches/ask-decision-strip/a",
    "https://mu.example/sketches/ask-decision-strip/b",
    "https://mu.example/sketches/ask-decision-strip/c",
];
/// A mock is drawn on a 480x300 grid, at this many pixels to a unit.
const MOCK_SCALE: u32 = 3;

fn paint(pic: &mut image::RgbaImage, x: u32, y: u32, w: u32, h: u32, c: [u8; 3]) {
    let s = MOCK_SCALE;
    for yy in y * s..((y + h) * s).min(pic.height()) {
        for xx in x * s..((x + w) * s).min(pic.width()) {
            pic.put_pixel(xx, yy, image::Rgba([c[0], c[1], c[2], 255]));
        }
    }
}

/// Where the scenes keep the files their artifacts name.
fn files_dir() -> &'static std::path::Path {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("mu-scenes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a directory for the scenes' files");
        dir
    })
}

/// A 1440x900 mock of an app window, a different layout for each `n`, as an image artifact.
fn mock(n: usize) -> Artifact {
    let mut p = image::RgbaImage::new(480 * MOCK_SCALE, 300 * MOCK_SCALE);
    match n {
        0 => {
            paint(&mut p, 0, 0, 480, 300, [246, 246, 248]);
            paint(&mut p, 0, 0, 480, 28, [226, 226, 230]);
            for (i, c) in [[255, 95, 87], [254, 188, 46], [40, 200, 64]].into_iter().enumerate() {
                paint(&mut p, 10 + i as u32 * 16, 10, 8, 8, c);
            }
            paint(&mut p, 0, 28, 120, 272, [232, 232, 237]);
            for i in 0..7 {
                let c = if i == 2 { [60, 120, 230] } else { [200, 200, 208] };
                paint(&mut p, 12, 44 + i * 26, 96, 16, c);
            }
            paint(&mut p, 140, 44, 200, 14, [60, 60, 70]);
            for i in 0..5 {
                paint(&mut p, 140, 76 + i * 44, 324, 36, [255, 255, 255]);
                paint(&mut p, 152, 88 + i * 44, 150 - i * 12, 10, [120, 120, 134]);
                paint(&mut p, 420, 88 + i * 44, 32, 10, [60, 120, 230]);
            }
        }
        1 => {
            paint(&mut p, 0, 0, 480, 300, [28, 30, 36]);
            paint(&mut p, 0, 0, 480, 28, [40, 43, 52]);
            let accents = [[80, 200, 140], [240, 170, 60], [90, 150, 240], [220, 90, 110]];
            for (i, a) in accents.into_iter().enumerate() {
                let (x, y) = (16 + (i as u32 % 2) * 232, 44 + (i as u32 / 2) * 128);
                paint(&mut p, x, y, 216, 116, [46, 50, 60]);
                paint(&mut p, x + 10, y + 10, 70, 12, a);
                for l in 0..4 {
                    paint(&mut p, x + 10, y + 34 + l * 18, 196 - l * 40, 8, [84, 90, 106]);
                }
            }
        }
        _ => {
            paint(&mut p, 0, 0, 480, 300, [252, 247, 240]);
            paint(&mut p, 0, 0, 480, 28, [240, 232, 220]);
            paint(&mut p, 130, 44, 150, 30, [235, 150, 70]);
            for i in 0..6 {
                paint(&mut p, 16, 90 + i * 24, 250 - (i % 3) * 50, 10, [200, 190, 180]);
            }
            paint(&mut p, 16, 252, 270, 32, [255, 255, 255]);
            paint(&mut p, 300, 40, 164, 244, [255, 255, 255]);
            paint(&mut p, 300, 40, 164, 22, [235, 150, 70]);
            paint(&mut p, 312, 76, 140, 100, [240, 230, 215]);
            for i in 0..4 {
                paint(&mut p, 312, 190 + i * 20, 140 - i * 24, 8, [200, 190, 180]);
            }
        }
    }
    let path = files_dir().join(format!("sketch-{n}.png"));
    p.save(&path).expect("write a mock");
    mu_base::artifact::load(&path.to_string_lossy(), |p| PathBuf::from(p)).expect("a mock artifact")
}

const NOTES: &str = "# Sketch {n}\n\nA short read of what this layout does for the person using it.\n\n\
## What it keeps\n\n- the sidebar of agents, as it is now\n- the transcript in the middle\n- the composer under it\n\n\
## What changes\n\nThe request moves out of the transcript and into a **decision strip**: the question, the options \
with their keys, and the two buttons. The artifact has the room the transcript had.\n\n\
```text\n1 pick  ·  ←→ move  ·  Tab note  ·  Esc cancel\n```\n\n\
## Trade-offs\n\n1. The transcript is out of sight while a question is up.\n2. A long document pages in parts.\n";

/// A markdown document artifact for sketch `n`.
fn notes(n: usize) -> Artifact {
    let path = files_dir().join(format!("sketch-{n}.md"));
    std::fs::write(&path, NOTES.replace("{n}", &(n + 1).to_string())).expect("write the notes");
    mu_base::artifact::load(&path.to_string_lossy(), |p| PathBuf::from(p)).expect("a document artifact")
}

/// A page the app hands to the browser, for sketch `n`.
fn page(n: usize) -> Artifact {
    mu_base::artifact::load(URLS[n], |p| PathBuf::from(p)).expect("a link artifact")
}

/// What a scene of a question with artifacts shows: the preference, the artifact of each option, which option is
/// highlighted, and the page the user already sent to the browser.
#[derive(Clone, Copy)]
struct Case {
    id: &'static str,
    layout: AskLayout,
    artifacts: fn() -> Vec<Artifact>,
    at: usize,
    opened: Option<usize>,
}

/// A tile asking about the case's artifacts, one for each option: what the session builds from the question.
fn ask_tile(t: &Theme, window: &mut Window, cx: &mut App, case: Case) -> AnyElement {
    let t = t.clone();
    // Made once: a scene is drawn again until it settles, and a new view each time would never settle.
    let view = window.use_keyed_state(case.id, cx, move |window, cx| {
        let home = mu_common::paths::Home::from_env();
        let mut v = SessionView::new(fixtures::view(Vec::new()), Rc::new(Keymap::defaults()), t, home, window, cx);
        v.still = true;
        v.set_ask_layout(case.layout, cx);
        let artifacts = (case.artifacts)();
        let options = LABELS
            .iter()
            .zip(&artifacts)
            .map(|(label, a)| AskOption { artifact: Some(a.clone()), ..opt(label, None, None) })
            .collect();
        let mut q = question("Layout", QUESTION, Some(CONTEXT), options);
        q.recommended = Some(0);
        let (reply, answer) = oneshot::channel();
        // The scene keeps the question open: a dropped answer would close the dock.
        std::mem::forget(answer);
        let events = [
            AgentEvent::Status(super::session::status()),
            AgentEvent::UserPrompt {
                text: "Draw the ask dialog so an option can be a full-size image, a document or a page.".into(),
                images: Vec::new(),
                command: None,
            },
            AgentEvent::Text("I drew three layouts as scenes. Each option carries an artifact.".into()),
            AgentEvent::BlockEnd,
            AgentEvent::Ask { questions: vec![q], reply },
        ];
        for e in events {
            v.on_out(crate::bridge::SessionOut::Event(e), window, cx);
        }
        v.highlight_option(case.at, window, cx);
        if let Some(i) = case.opened {
            v.scene_opened(&artifacts[i].target, cx);
        }
        v
    });
    div().size_full().child(view).into_any_element()
}

fn pictures() -> Vec<Artifact> {
    (0..3).map(mock).collect()
}

fn documents() -> Vec<Artifact> {
    (0..3).map(notes).collect()
}

fn pages() -> Vec<Artifact> {
    (0..3).map(page).collect()
}

fn artifact_a_picture(t: &Theme, window: &mut Window, cx: &mut App) -> AnyElement {
    let case = Case { id: "scene-artifact-a", layout: AskLayout::Tile, artifacts: pictures, at: 1, opened: None };
    ask_tile(t, window, cx, case)
}

fn artifact_a_document(t: &Theme, window: &mut Window, cx: &mut App) -> AnyElement {
    let case = Case { id: "scene-artifact-a-doc", layout: AskLayout::Tile, artifacts: documents, at: 1, opened: None };
    ask_tile(t, window, cx, case)
}

fn artifact_a_page(t: &Theme, window: &mut Window, cx: &mut App) -> AnyElement {
    let case = Case { id: "scene-artifact-a-page", layout: AskLayout::Tile, artifacts: pages, at: 1, opened: Some(1) };
    ask_tile(t, window, cx, case)
}

fn artifact_b_picture(t: &Theme, window: &mut Window, cx: &mut App) -> AnyElement {
    let case = Case { id: "scene-artifact-b", layout: AskLayout::Beside, artifacts: pictures, at: 1, opened: None };
    ask_tile(t, window, cx, case)
}
