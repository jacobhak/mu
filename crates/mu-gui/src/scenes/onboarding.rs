//! First-run setup (`mu-gui --shots`): the built checklist and sheets over a draft with a message typed.
use super::{Build, Scene};
use crate::places::{DraftHost, Places};
use crate::session::{DraftSettings, SessionView};
use crate::shell::{SessionKey, Shell, ViewKind};
use crate::theme::Theme;
use crate::tiling::{Bar, Tab};
use crate::views::onboarding::Step;
use gpui::prelude::*;
use gpui::{AnyElement, App, Window, div};
use mu_front::host::mcp::FoundRow;
use mu_front::host::onboarding::{ModelReadiness, Readiness};
use mu_front::host::startup::ImportOffer;
use mu_front::keymap::Keymap;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;

const HOST: &str = "Mac.home";
const DIR: &str = "/Users/alex/code/acme";
const PROMPT: &str = "Add a retry to the upload client and test it";

fn s(name: &'static str, width: f32, build: Build) -> Scene {
    Scene { area: "Onboarding", name, width, height: 720.0, light: false, build }
}

pub fn scenes() -> Vec<Scene> {
    vec![
        s("1 checklist", 1100.0, |t, w, cx| frame(t, w, cx, None)),
        s("2 checklist, narrow", 640.0, |t, w, cx| frame(t, w, cx, None)),
        s("3 permissions", 1100.0, |t, w, cx| frame(t, w, cx, Some(Step::Permissions))),
        s("4 import", 1100.0, |t, w, cx| frame(t, w, cx, Some(Step::Import))),
    ]
}

/// The window as it first opens, with the sheet of `step` over it.
fn frame(t: &Theme, window: &mut Window, cx: &mut App, step: Option<Step>) -> AnyElement {
    let theme = t.clone();
    // Made once: a scene is drawn again until it settles.
    let shell = window.use_keyed_state("scene-onboarding", cx, move |window, cx| {
        let km = Rc::new(Keymap::defaults());
        let view = cx.new(|cx| {
            let home = mu_common::paths::Home::from_env();
            let agent = super::fixtures::view(Vec::new());
            let mut v = SessionView::new(agent, km.clone(), theme.clone(), home, window, cx);
            v.still = true;
            v.set_host_name(HOST.into());
            v.make_draft(
                DraftSettings {
                    model_label: "no model".into(),
                    thinking_label: "default".into(),
                    ..DraftSettings::default()
                },
                None,
                window,
                cx,
            );
            let places = Places::stamped(vec!["dev-vm".into()], vec![(1, PathBuf::from(DIR))], Vec::new());
            v.scene_place(DraftHost::Local, DIR.into(), places, None, None, cx);
            v.scene_text(PROMPT, window, cx);
            v
        });
        let mut tab = Tab::new(ViewKind::Session(SessionKey(0)));
        tab.left = Some(Bar::one(ViewKind::Agents));
        tab.left_on = true;
        let mut shell = Shell::scene(km, theme, BTreeMap::from([(SessionKey(0), view)]), vec![tab], window, cx);
        let readiness = Readiness {
            new_profile: true,
            permission_required: true,
            permissions_flag: None,
            saved_permission: None,
            default_model: None,
            model: ModelReadiness::NoModel,
        };
        let offer = |source: &str, line: &str| ImportOffer {
            source: source.into(),
            lines: vec![line.into()],
            models_path: PathBuf::new(),
            preview: None,
        };
        let offers = vec![offer("claude-code", "default: claude-opus-5 · high"), offer("codex", "default: gpt-6")];
        let servers = vec![FoundRow {
            tool: "Claude Code".into(),
            name: "linear".into(),
            kind: "http".into(),
            target: "https://mcp.linear.app".into(),
            secrets: 0,
        }];
        shell.scene_setup(SessionKey(0), readiness, offers, servers, step, window, cx);
        shell
    });
    div().size_full().child(shell).into_any_element()
}
