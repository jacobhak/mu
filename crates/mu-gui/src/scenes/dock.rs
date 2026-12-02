//! Scenes of the dock area (`mu-gui --shots`): the requests (approvals, questions, plans and reports), the
//! connection's states and the passphrase. Each state is a mu-front state the session would hold, with keys sent
//! through the same methods the key layer uses.
use super::{Build, Scene};
use crate::theme::{Theme, metrics};
use crate::views::dock::{ConnState, Dock, ReviewDock, SecretState, SecretStatus};
use crate::views::request::{self};
use crate::views::{ViewCtx, dim, meta, ui};
use gpui::prelude::*;
use gpui::{AnyElement, App, Div, Window, div, px};
use mu_base::events::{ActionInput, ActionSpec, AskOption, AskQuestion, PreviewKind, ReviewRequest};
use mu_base::permissions::{ApprovalRequest, Grant, GrantWidth, ModelChoice};
use mu_front::approve::ApproveState;
use mu_front::ask::AskState;
use mu_front::attach::SecretAsk;
use mu_front::dialogs::Dialogs;
use mu_front::host::models::Tier;
use mu_front::keymap::Keymap;
use mu_front::keys::{Key, KeyCode};
use mu_front::review::Review;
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
        s("approval, bash with a grant", 300.0, true, approval_push),
        s("approval, typed pattern", 300.0, false, approval_pattern),
        s("approval, note on a choice", 340.0, false, approval_note),
        s("approval, from a subagent", 340.0, false, approval_subagent),
        s("approval, model choice", 320.0, false, approval_models),
        s("approval, where to remember", 300.0, false, approval_scope),
        s("approval, in an unfocused tile", 390.0, false, approval_unfocused),
        s("approval, one of three waiting", 300.0, false, approval_queued),
        s("question, single with previews", 420.0, false, question_single),
        s("question, several answers", 340.0, false, question_several),
        s("question, yes or no", 300.0, false, question_confirm),
        s("question, typed answer", 340.0, false, question_typed),
        s("question, note on an option", 400.0, false, question_note),
        s("questions, review of the answers", 300.0, false, question_review),
        s("plan review, document in the dock", 560.0, false, plan_in_dock),
        s("plan review, document in its tile", 300.0, false, plan_in_tile),
        s("review report", 560.0, false, report),
        s("connection, reconnecting", 120.0, false, reconnecting),
        s("connection, starting an agent", 120.0, false, starting),
        s("connection, the agent did not start", 120.0, false, start_failed),
        s("connection, exited", 120.0, false, exited),
        s("connection, detached", 120.0, false, detached),
        s("connection, busy", 120.0, false, busy),
        s("connection, locked", 120.0, true, locked),
        s("connection, take control", 120.0, false, take_control),
        s("passphrase, first try", 240.0, false, passphrase_first),
        s("passphrase, wrong", 260.0, false, passphrase_wrong),
        s("passphrase, refused", 260.0, false, passphrase_refused),
        Scene {
            area: AREA,
            name: "request in a floating panel",
            width: 680.0,
            height: 420.0,
            light: false,
            build: floating_panel,
        },
    ]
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
    let c = ViewCtx { t, focused, dimmed };
    div().size_full().bg(t.window).children(request::dock(&c, d, &Keymap::defaults(), None)).into_any_element()
}

/// The transcript above a dock, in the look of the rest of a tile.
fn transcript(t: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(metrics::STACK))
        .p(px(metrics::PAD))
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
    let c = ViewCtx { t, focused: false, dimmed: true };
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
    frame(t, &shown(Dock::Connection(state)), true, false)
}

fn reconnecting(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    connection(t, ConnState::Reconnecting { host: "test-cluster".into(), secs: 8 })
}

fn starting(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    connection(t, ConnState::Starting { host: "devbox".into() })
}

fn start_failed(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    connection(t, ConnState::StartFailed { host: "devbox".into(), why: "cannot create the session file".into() })
}

fn exited(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    connection(t, ConnState::Exited { host: "build-pod-3".into() })
}

fn detached(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    connection(t, ConnState::Detached { host: "devbox".into() })
}

fn busy(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    connection(t, ConnState::Busy { host: "laptop".into(), since: "14:02".into() })
}

fn locked(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    connection(t, ConnState::Locked)
}

fn take_control(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    connection(t, ConnState::Controlled { host: "laptop".into() })
}

fn passphrase(t: &Theme, status: SecretStatus) -> AnyElement {
    let (tx, _rx) = oneshot::channel();
    let ask = SecretAsk { prompt: "passphrase for ~/.ssh/id_ed25519:".into(), reply: tx };
    let secret = SecretState { ask, text: String::new(), status };
    frame(t, &shown(Dock::Secret(Box::new(secret))), true, false)
}

fn passphrase_first(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    passphrase(t, SecretStatus::First)
}

fn passphrase_wrong(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    passphrase(t, SecretStatus::Wrong { tries_left: 2 })
}

fn passphrase_refused(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    passphrase(t, SecretStatus::Refused)
}

// ---------------------------------------------------------------- a request in a floating panel

fn floating_panel(t: &Theme, _: &mut Window, _: &mut App) -> AnyElement {
    let (tx, _rx) = oneshot::channel();
    let d = shown(Dock::Approve(Box::new(ApproveState::new(push_request(), tx))));
    let c = ViewCtx { t, focused: true, dimmed: false };
    request::in_panel(&c, &d, &Keymap::defaults(), transcript(t)).unwrap_or_else(|| div().into_any_element())
}
