//! The session lifecycle in the window: the list's `Archived` section beside a session whose agent offers to archive it.

use super::{Scene, fixtures};
use crate::bridge::SessionOut;
use crate::session::SessionView;
use crate::shell::{SessionKey, Shell, ViewKind};
use crate::theme::Theme;
use crate::tiling::{Bar, Focus, Tab};
use crate::views::AgentState;
use crate::views::agents::{Listing, Row};
use gpui::prelude::*;
use gpui::{AnyElement, App, Window, div};
use mu_base::config::{AgentGroup, AgentScope};
use mu_base::events::{AgentEvent, StatusSnapshot};
use mu_base::lifecycle::{Group, Observation, OfferToken, Quiet, Revision, RowState, SessionRow};
use mu_front::keymap::Keymap;
use std::collections::BTreeMap;
use std::rc::Rc;

const TITLE: &str = "Attach reconnect fix";

pub fn scenes() -> Vec<Scene> {
    vec![Scene { area: "Archive", name: "Archive: offer", width: 1100.0, height: 680.0, light: false, build: offer }]
}

fn listing() -> Listing {
    use AgentState::{Idle, NeedsYou, Running};
    let row = |key: &str, title: &str, host: &str, ran: &str, cost: &str, state, started, archived| Row {
        key: key.into(),
        title: title.into(),
        host: host.into(),
        attached: "—".into(),
        ran: ran.into(),
        cost: cost.into(),
        state,
        project: "~/code/private/mu".into(),
        started,
        began: started,
        waiting_since: None,
        archived,
        dormant: archived,
        pending: false,
        fresh: false,
        pr: None,
    };
    let mut listing = Listing::of(vec![
        row("this", TITLE, "here", "now", "$1.20", Idle, 9_900, false),
        row("flaky", "Fix flaky attach test", "devbox", "12m", "$1.20", NeedsYou, 9_300, false),
        row("design", "Desktop app design", "here", "2m", "$3.10", Running, 9_000, false),
        row("omp", "Bump omp to 0.46", "here", "3h", "$0.20", Idle, 6_000, false),
        row("notes", "Release notes", "here", "1d", "$0.08", Idle, 4_000, true),
        row("slow", "Why is the transcript slow", "here", "9d", "", Idle, 500, true),
    ]);
    listing.shape.scope = AgentScope::All;
    listing.shape.group = AgentGroup::State;
    listing.focused = Some("this".into());
    listing
}

fn offer(t: &Theme, window: &mut Window, cx: &mut App) -> AnyElement {
    let (km, t) = (Rc::new(Keymap::defaults()), t.clone());
    // Made once: a scene is drawn again until it settles.
    let shell = window.use_keyed_state("scene-archive", cx, move |window, cx| {
        let home = mu_common::paths::Home::from_env();
        let view = cx.new(|cx| {
            SessionView::new(fixtures::view(Vec::<AgentEvent>::new()), km.clone(), t.clone(), home, window, cx)
        });
        view.update(cx, |v, cx| {
            v.still = true;
            v.set_host_name("Mac.home".into());
            let status = StatusSnapshot {
                title: Some(TITLE.into()),
                session_path: Some("/s/2026-01-01T00-00-00-000Z_this.jsonl".into()),
                ..super::session::status()
            };
            let ask = "make attach reconnect without asking when the client id is the same, and add a test";
            for e in [
                AgentEvent::Status(status),
                AgentEvent::user_prompt(ask),
                AgentEvent::Text(
                    "A hello with the same client id now takes over without `Busy`. A test with two connections \
                     covers it, and it passes."
                        .into(),
                ),
                AgentEvent::BlockEnd,
            ] {
                v.on_out(SessionOut::Event(e), window, cx);
            }
            let revision = Revision(1);
            v.set_membership(
                SessionRow {
                    id: "this".into(),
                    path: "/s/2026-01-01T00-00-00-000Z_this.jsonl".into(),
                    title: TITLE.into(),
                    cwd: "/home/me/code/private/mu".into(),
                    modified: 9_900,
                    group: Group::Idle,
                    observation: Observation::Current {
                        row: RowState::Idle {
                            revision,
                            holder: Quiet::Dormant,
                            offer: Some(OfferToken { revision, reply: "reply".into() }),
                        },
                    },
                },
                cx,
            );
        });
        let key = SessionKey(0);
        let mut tab = Tab::new(ViewKind::Session(key));
        tab.left = Some(Bar::one(ViewKind::Agents));
        tab.left_on = true;
        tab.set_focus(Focus::Tile(0));
        let mut shell = Shell::scene(km, t, BTreeMap::from([(key, view)]), vec![tab], window, cx);
        shell.scene_rows(listing(), cx);
        shell
    });
    div().size_full().child(shell).into_any_element()
}
