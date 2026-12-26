//! Scenes of the composer area: the field's states, the `/` menu, the queue, the session bar and its pickers, and
//! the states a request or an external editor puts it in. Each is the real `ComposerView` fed the way the session
//! feeds it.
use super::pr_kit::mark;
use super::{Scene, fixtures};
use crate::theme::{Theme, metrics};
use crate::views::ViewCtx;
use crate::views::composer::{Chip, Choices, ComposerView, render_composer, session_bar};
use crate::views::pr::PrMark;
use crate::views::small;
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, App, Div, Window, div};
use mu_base::events::{GitInfo, QueueState};
use mu_base::message::{Image, UserInput};
use mu_base::permissions::PermissionMode;
use mu_front::agent_view::AgentView;
use mu_front::github::{ChecksRollup, PrState, ReviewDecision};
use mu_front::host::complete::Entry;
use mu_front::host::models::{ModelKind, ModelRow, ModelRows};
use mu_front::keymap::Keymap;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// What a scene's composer is in: the text and the state the session would put it in.
#[derive(Default)]
struct Spec {
    text: &'static str,
    /// A paste, as the engine's paste handler gives it to the composer.
    paste: Option<&'static str>,
    /// How many pictures are attached.
    images: usize,
    receded: bool,
    observed_by: Option<&'static str>,
    attaching: Option<&'static str>,
    masked: bool,
    editing: Option<&'static str>,
    grown: bool,
    chip: Option<Chip>,
    commands: bool,
    running: bool,
    queue: bool,
    /// The model takes `persistent`, which is the level chosen.
    persistent: bool,
    /// The host can hide models and hides two; `true` has the picker on its visibility list.
    visibility: Option<bool>,
}

pub fn scenes() -> Vec<Scene> {
    vec![
        Scene { area: "Composer", name: "empty", width: 480.0, height: 120.0, light: false, build: empty },
        Scene { area: "Composer", name: "typed", width: 480.0, height: 120.0, light: true, build: typed },
        Scene { area: "Composer", name: "grown", width: 480.0, height: 320.0, light: false, build: grown },
        Scene { area: "Composer", name: "slash menu", width: 480.0, height: 200.0, light: false, build: slash_menu },
        Scene {
            area: "Composer",
            name: "handoff command",
            width: 480.0,
            height: 200.0,
            light: false,
            build: handoff_command,
        },
        Scene {
            area: "Composer",
            name: "paste token and image",
            width: 480.0,
            height: 220.0,
            light: false,
            build: paste,
        },
        Scene {
            area: "Composer",
            name: "attached pictures",
            width: 480.0,
            height: 220.0,
            light: true,
            build: pictures,
        },
        Scene { area: "Composer", name: "queue", width: 480.0, height: 200.0, light: true, build: queue },
        Scene {
            area: "Composer",
            name: "session bar running",
            width: 480.0,
            height: 120.0,
            light: false,
            build: running,
        },
        Scene { area: "Composer", name: "receded", width: 480.0, height: 120.0, light: false, build: receded },
        Scene { area: "Composer", name: "observer", width: 480.0, height: 120.0, light: false, build: observer },
        Scene { area: "Composer", name: "attaching", width: 480.0, height: 120.0, light: false, build: attaching },
        Scene { area: "Composer", name: "masked", width: 480.0, height: 120.0, light: false, build: masked },
        Scene { area: "Composer", name: "editing", width: 480.0, height: 120.0, light: false, build: editing },
        Scene {
            area: "Composer",
            name: "model picker",
            width: 480.0,
            height: 260.0,
            light: false,
            build: model_picker,
        },
        Scene {
            area: "Composer",
            name: "model visibility",
            width: 960.0,
            height: 440.0,
            light: false,
            build: model_visibility,
        },
        Scene { area: "Composer", name: "mode picker", width: 480.0, height: 200.0, light: false, build: mode_picker },
        Scene {
            area: "Composer",
            name: "thinking picker persistent",
            width: 480.0,
            height: 280.0,
            light: false,
            build: thinking_picker,
        },
        Scene {
            area: "Composer",
            name: "Session bar PR badge",
            width: 760.0,
            height: 460.0,
            light: false,
            build: badge,
        },
    ]
}

// ---------------------------------------------------------------- PR badge in the session bar

/// The real session bar, on the branch `jh/pr-chips`, with `pr` after the branch. `compact` has a stack collapsed, as
/// the app does when it measures the bar too short for it.
fn bar_row(t: &Theme, w: &mut Window, cx: &mut App, label: &'static str, pr: Option<PrMark>, compact: bool) -> Div {
    let mut agent = agent(&Spec::default());
    agent.status.model_name = "Opus 5".into();
    agent.status.git =
        Some(GitInfo { branch: Some("jh/pr-chips".into()), dirty: 0, staged: 0, untracked: 0, ahead: 0, behind: 0 });
    let view = cx.new(|cx| ComposerView::new(Rc::new(Keymap::defaults()), t, crate::history::Store::new(None), w, cx));
    view.update(cx, |v, cx| {
        v.sync(&agent, false, None, None, w, cx);
        v.set_pr(pr, cx);
        v.set_compact(compact);
    });
    let bar =
        session_bar(&ViewCtx { t, focused: true, dimmed: false, hints: super::hints() }, view.read(cx), &agent, None);
    div().flex().flex_col().gap(pt(metrics::GRID)).child(small(t).text_color(t.tertiary).child(label)).child(bar)
}

/// The states of the badge, each in its own bar.
fn badge(t: &Theme, w: &mut Window, cx: &mut App) -> AnyElement {
    use ChecksRollup::{Failing, Passing, Pending};
    let open = mark(214, PrState::Open, Failing, ReviewDecision::ChangesRequested, &[214]);
    let draft = mark(215, PrState::Draft, Pending, ReviewDecision::ReviewRequired, &[215]);
    let merged = mark(209, PrState::Merged, Passing, ReviewDecision::Approved, &[209]);
    let stack = mark(214, PrState::Open, Failing, ReviewDecision::ChangesRequested, &[212, 214, 215]);
    let mut multi = mark(214, PrState::Open, Passing, ReviewDecision::Approved, &[214]);
    multi.other = 2;
    multi.other_prs = vec!["#218 (Open)".into(), "widget#5 (Draft)".into()];
    let rows = [
        ("Open, checks failing, changes requested", Some(open), false, 560.0),
        ("Draft, checks running", Some(draft), false, 560.0),
        ("Merged", Some(merged), false, 560.0),
        ("Multiple unstacked PRs (+2 live)", Some(multi), false, 560.0),
        ("Stack of 3, this branch is the middle one", Some(stack.clone()), false, 720.0),
        ("The same stack in a narrower tile: the other numbers collapse", Some(stack), true, 680.0),
        ("No PR for the branch", None, false, 560.0),
    ];
    let bars = rows.into_iter().map(|(label, pr, compact, width)| bar_row(t, w, cx, label, pr, compact).w(pt(width)));
    div().size_full().flex().flex_col().gap(pt(metrics::PAD)).p(pt(metrics::PAD)).children(bars).into_any_element()
}

fn empty(t: &Theme, w: &mut Window, cx: &mut App) -> AnyElement {
    show(t, w, cx, Spec::default())
}

fn typed(t: &Theme, w: &mut Window, cx: &mut App) -> AnyElement {
    show(t, w, cx, Spec { text: "run the attach tests again on both platforms and push", ..Spec::default() })
}

fn grown(t: &Theme, w: &mut Window, cx: &mut App) -> AnyElement {
    let text = "Rewrite section 5 of the plan with these changes:\n- lead each agent row with its client id\n- show the take-over card under the selected row\n- keep the jobs footer to the keys the TUI has\n\nThen check the narrow form in a bar and the wide table in a tile.";
    show(t, w, cx, Spec { text, grown: true, ..Spec::default() })
}

fn slash_menu(t: &Theme, w: &mut Window, cx: &mut App) -> AnyElement {
    show(t, w, cx, Spec { text: "/m", commands: true, ..Spec::default() })
}

fn handoff_command(t: &Theme, w: &mut Window, cx: &mut App) -> AnyElement {
    show(t, w, cx, Spec { text: "/handoff ", commands: true, ..Spec::default() })
}

fn paste(t: &Theme, w: &mut Window, cx: &mut App) -> AnyElement {
    let pasted = "fn main() {\n    let a = 1;\n    let b = 2;\n    let c = a + b;\n    println!(\"{c}\");\n    for i in 0..c {\n        println!(\"{i}\");\n    }\n    assert_eq!(c, 3);\n    drop(a);\n    drop(b);\n    done();\n}";
    show(t, w, cx, Spec { text: "review this and ", paste: Some(pasted), images: 1, ..Spec::default() })
}

fn pictures(t: &Theme, w: &mut Window, cx: &mut App) -> AnyElement {
    show(t, w, cx, Spec { text: "why does the second one render blurry?", images: 2, ..Spec::default() })
}

fn queue(t: &Theme, w: &mut Window, cx: &mut App) -> AnyElement {
    show(t, w, cx, Spec { text: "", queue: true, ..Spec::default() })
}

fn running(t: &Theme, w: &mut Window, cx: &mut App) -> AnyElement {
    show(t, w, cx, Spec { running: true, ..Spec::default() })
}

fn receded(t: &Theme, w: &mut Window, cx: &mut App) -> AnyElement {
    show(t, w, cx, Spec { text: "after the answer, run the tests", receded: true, ..Spec::default() })
}

fn attaching(t: &Theme, w: &mut Window, cx: &mut App) -> AnyElement {
    show(t, w, cx, Spec { attaching: Some("Mac.home"), ..Spec::default() })
}

fn observer(t: &Theme, w: &mut Window, cx: &mut App) -> AnyElement {
    show(t, w, cx, Spec { observed_by: Some("laptop"), ..Spec::default() })
}

fn masked(t: &Theme, w: &mut Window, cx: &mut App) -> AnyElement {
    show(t, w, cx, Spec { text: "sk-ant-api03-7fQ2xK9", masked: true, ..Spec::default() })
}

fn editing(t: &Theme, w: &mut Window, cx: &mut App) -> AnyElement {
    show(t, w, cx, Spec { editing: Some("TextEdit"), ..Spec::default() })
}

fn model_picker(t: &Theme, w: &mut Window, cx: &mut App) -> AnyElement {
    show(t, w, cx, Spec { chip: Some(Chip::Model), ..Spec::default() })
}

// ---------------------------------------------------------------- the model picker's visible models

/// Picking with two models hidden, beside the visibility list.
fn model_visibility(t: &Theme, w: &mut Window, cx: &mut App) -> AnyElement {
    let columns = [false, true].map(|managing| {
        let spec = Spec { chip: Some(Chip::Model), visibility: Some(managing), ..Spec::default() };
        div().w(pt(480.0)).h_full().child(show(t, w, cx, spec))
    });
    div().size_full().flex().children(columns).into_any_element()
}

fn model_rows() -> ModelRows {
    let role = |name| {
        let mut r = mu_base::roles::unsaved(name);
        r.value = Some("anthropic/haiku-5.5".into());
        r
    };
    let hidden = ["codex/gpt-6.1-terra", "google/gemini-4-neon"];
    let shown = ["anthropic/opus-5", "anthropic/haiku-5.5", "anthropic/sonnet-5.5", "codex/gpt-6.3-astra"];
    ModelRows {
        excluded: Some(hidden.map(String::from).to_vec()),
        roles: vec![role("smol"), role("fast")],
        rows: shown.iter().chain(&hidden).map(|id| ModelRow { id: (*id).into(), kind: ModelKind::Listed }).collect(),
        error: None,
        persistent: Vec::new(),
    }
}

fn mode_picker(t: &Theme, w: &mut Window, cx: &mut App) -> AnyElement {
    show(t, w, cx, Spec { chip: Some(Chip::Mode), ..Spec::default() })
}

fn thinking_picker(t: &Theme, w: &mut Window, cx: &mut App) -> AnyElement {
    show(t, w, cx, Spec { chip: Some(Chip::Thinking), persistent: true, ..Spec::default() })
}

/// The composer in the state `spec` describes, as the session shows it in a tile.
fn show(t: &Theme, window: &mut Window, cx: &mut App, spec: Spec) -> AnyElement {
    let agent = agent(&spec);
    let view =
        cx.new(|cx| ComposerView::new(Rc::new(Keymap::defaults()), t, crate::history::Store::new(None), window, cx));
    view.update(cx, |v, cx| {
        v.set_choices(choices());
        if spec.visibility.is_some() {
            v.set_models(&model_rows());
        }
        v.set_commands(commands(&spec), window, cx);
        v.sync(&agent, spec.receded, spec.observed_by, spec.attaching, window, cx);
        if let Some(app) = spec.editing {
            v.set_editing(Some(app), cx);
        }
        if spec.masked {
            v.set_masked(true, window, cx);
        }
        if !spec.text.is_empty() {
            v.set_text(spec.text, window, cx);
        }
        if let Some(pasted) = spec.paste {
            v.paste(pasted, window, cx);
        }
        for n in 0..spec.images {
            v.attach_image(image(n), window, cx);
        }
        if spec.grown {
            v.toggle_grow(cx);
        }
        v.open_chip(spec.chip, cx);
        if spec.visibility == Some(true) {
            v.set_managing(true, cx);
        }
    });
    // A tile gives the composer its height and its room above for the pickers: the scene does the same.
    let el = render_composer(
        &ViewCtx { t, focused: true, dimmed: false, hints: super::hints() },
        view.read(cx),
        &agent,
        None,
    );
    div().size_full().flex().flex_col().justify_end().child(el).into_any_element()
}

/// The session the composer reads: a model, git counts, some context used, and the queue or a running turn.
fn agent(spec: &Spec) -> AgentView {
    let mut agent = fixtures::view(Vec::new());
    let (id, name, thinking) = if spec.persistent {
        ("codex/gpt-6.3-astra", "GPT-6.3 Astra", "persistent")
    } else {
        ("anthropic/haiku-5.5", "Haiku 5.5", "high")
    };
    agent.status.model_id = id.into();
    agent.status.model_name = name.into();
    agent.status.thinking = thinking.into();
    agent.status.persistent = spec.persistent;
    agent.status.permissions = PermissionMode::Ask;
    agent.status.context_window = 1_000_000;
    agent.status.context_tokens = Some(410_000);
    agent.status.cost = 3.10;
    agent.status.git =
        Some(GitInfo { branch: Some("gui-design".into()), dirty: 2, staged: 0, untracked: 0, ahead: 0, behind: 0 });
    if spec.running {
        agent.running = true;
        agent.turn_started = Some(Instant::now() - Duration::from_secs(72));
    }
    if spec.queue {
        agent.queued = QueueState {
            steer: vec![UserInput::from("also check that the macOS job is green".to_string())],
            follow_up: vec![UserInput::from("then open a PR".to_string())],
        };
    }
    agent
}

fn choices() -> Choices {
    Choices {
        models: ["@smol", "@fast", "anthropic/opus-5", "anthropic/haiku-5.5"].map(String::from).to_vec(),
        roles: 2,
        thinking: mu_base::models::Thinking::NAMES.map(String::from).to_vec(),
        modes: ["ask", "edits", "yolo"].map(String::from).to_vec(),
        persistent: false,
    }
}

fn commands(spec: &Spec) -> Vec<Entry> {
    if !spec.commands {
        return vec![];
    }
    let handoff = mu_front::commands::find("handoff").expect("built-in handoff command");
    [("model", "switch model"), ("mcp", "MCP servers"), ("memory", "memory history"), (handoff.name, handoff.desc)]
        .into_iter()
        .map(|(name, desc)| Entry {
            name: name.into(),
            desc: desc.into(),
            needs_arg: name == handoff.name,
            args: if name == handoff.name { vec!["--local".into()] } else { vec![] },
            arg_descs: vec![],
            paths: false,
            sub: vec![],
        })
        .collect()
}

/// A picture (a diagonal gradient, a different one for each `n`) in the blob store, as a paste leaves it.
fn image(n: usize) -> Image {
    let hue = [(40u32, 120u32, 220u32), (230, 120, 60), (60, 180, 110)][n % 3];
    let pic = image::RgbaImage::from_fn(160, 120, |x, y| {
        let k = (x + y) * 255 / 280;
        let mix = |c: u32| (c * (255 - k) / 255 + 235 * k / 255) as u8;
        image::Rgba([mix(hue.0), mix(hue.1), mix(hue.2), 255])
    });
    let mut png = std::io::Cursor::new(Vec::new());
    pic.write_to(&mut png, image::ImageFormat::Png).expect("encode a picture");
    mu_base::image::from_bytes_in(&mu_common::paths::Home::from_env(), png.into_inner()).expect("a picture")
}
