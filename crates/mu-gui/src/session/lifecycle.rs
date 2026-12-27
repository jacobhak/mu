//! A tile's side of the session lifecycle: the state its agent pushes (or its window reads), the strip over the
//! composer, and a session that is only read. Such a tile shows the stored conversation and starts no agent until a
//! message is sent.

use super::{First, SessionEvent, SessionView};
use crate::bridge::HostProxy;
use crate::lifecycle;
use crate::theme::{metrics, ty};
use crate::ux;
use crate::ux::press::{self, KeyRoute};
use crate::views::dock::ConnState;
use crate::views::{ViewCtx, button, ui};
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{Context, Div, WeakEntity, Window, div};
use mu_base::lifecycle::{Request, RowState, SessionRow};
use mu_base::message::UserInput;
use mu_front::host::history::{HISTORY_PAGE, Page, PageArgs};
use mu_front::host::{decode, encode};
use mu_front::limits::CATCHUP_BYTES;
use mu_session::session::list::id_of;
use std::path::PathBuf;
use std::time::Instant;

/// The stored session a tile reads.
pub(super) struct Cold {
    path: PathBuf,
    cwd: PathBuf,
    id: String,
    /// A listing of agents asked for before this says nothing of who runs the session now.
    since: Instant,
}

impl SessionView {
    /// The session on screen, by id: the one read, else the agent's.
    pub(crate) fn session_id(&self) -> Option<String> {
        if let Some(cold) = &self.cold {
            return Some(cold.id.clone());
        }
        self.agent.status.session_path.as_deref().map(|p| id_of(std::path::Path::new(p)))
    }

    /// When the tile began to read its session.
    pub(crate) fn reading_since(&self) -> Option<Instant> {
        self.cold.as_ref().map(|c| c.since)
    }

    /// The file and folder of the session being read, when no agent has been started for it.
    pub(crate) fn read_session(&self) -> Option<(PathBuf, PathBuf)> {
        self.cold.as_ref().map(|c| (c.path.clone(), c.cwd.clone()))
    }

    /// The host's row of the session on screen.
    pub(crate) fn membership(&self) -> Option<&SessionRow> {
        let id = self.session_id()?;
        self.membership.as_ref().filter(|row| row.id.0 == id)
    }

    pub(crate) fn set_membership(&mut self, row: SessionRow, cx: &mut Context<Self>) {
        if self.membership.as_ref() != Some(&row) {
            self.membership = Some(row);
            cx.notify();
        }
    }

    /// Makes this tile read `row`'s stored conversation through `host`: nothing is started or locked.
    pub(crate) fn read_stored(
        &mut self,
        row: &SessionRow,
        host: HostProxy,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cwd = PathBuf::from(&row.cwd);
        let path = row.path.display().to_string();
        self.cold =
            Some(Cold { path: row.path.clone(), cwd: cwd.clone(), id: row.id.0.clone(), since: Instant::now() });
        self.conn = None;
        // A saved layout's row says nothing of the state: the window reads it.
        self.membership = lifecycle::state(row).is_ok().then(|| row.clone());
        let status = &mut self.agent.status;
        status.session_path = Some(path);
        status.title = (!row.title.is_empty()).then(|| row.title.clone());
        // The composer's router refuses a message with no model; the agent that is started chooses it.
        status.model_id = "default".into();
        status.model_name = "Default".into();
        self.agent.set_home(Some(mu_common::paths::home().display().to_string()));
        self.agent.set_source_cwd(&cwd);
        self.composer.update(cx, |c, _| c.set_cwd(&cwd));
        self.cwd = cwd.clone();
        self.set_resume_target(row.path.clone(), Some(cwd));
        self.host = Some(host.clone());
        self.forget_lists(window, cx);
        let (generation, id) = (self.history_generation, row.id.0.clone());
        let args = PageArgs {
            session: row.path.clone(),
            upto: None,
            budget: CATCHUP_BYTES,
            usage: true,
            compact: true,
            tool: None,
        };
        cx.spawn_in(window, async move |this, cx| {
            let reply = host.call(HISTORY_PAGE, encode(&args)).await;
            ux::gone::update_in(&this, cx, |this, window, cx| {
                if this.history_generation != generation || this.cold.as_ref().is_none_or(|c| c.id != id) {
                    return;
                }
                match decode::<Page>(reply) {
                    Ok(page) => this.agent.prepend(page.events, page.earlier),
                    Err(why) => this.error(&format!("Cannot read the session: {why}")),
                }
                this.settle(window, cx);
                this.jump_to_end();
                cx.notify();
            });
        })
        .detach();
        self.settle(window, cx);
    }

    /// The first message to a session being read: it shows at once, and an agent starts for it.
    pub(super) fn send_to_read(&mut self, input: UserInput, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, cwd)) = self.read_session() else { return };
        if matches!(self.conn, Some(ConnState::Starting { .. })) {
            self.notice("Still opening this session: not sent");
            self.restore(vec![input], window, cx);
            return;
        }
        let shown = self.show_sending(&input);
        self.first = Some(First { input, shown: Some(shown), sent: false, before: Vec::new() });
        self.conn = Some(ConnState::Starting { host: self.host_name.clone() });
        cx.emit(SessionEvent::ResumeRead { path, cwd });
        self.settle(window, cx);
    }

    /// The line over the composer: the agent's offer to archive, or that the session is archived.
    pub(super) fn membership_strip(&self, c: &ViewCtx, cx: &mut Context<Self>) -> Option<Div> {
        if self.agent.running || self.needs_you() {
            return None;
        }
        let row = self.membership()?;
        let (text, label, request, route, selector) = match lifecycle::state(row) {
            Ok(RowState::Idle { offer: Some(offer), .. }) => (
                None,
                "Archive Session",
                Request::Accept { offer: offer.clone() },
                KeyRoute::Command("/archive"),
                "strip-archive",
            ),
            Ok(RowState::Archived { archive, .. }) => (
                Some("Archived. Sending a message restores it."),
                "Unarchive",
                Request::Unarchive { archive: *archive },
                KeyRoute::Command("/unarchive"),
                "strip-unarchive",
            ),
            _ => return None,
        };
        let weak: WeakEntity<Self> = cx.weak_entity();
        let act = press::pressable_fill(
            selector,
            // gate: allow(raw-button) a lone button
            button(c.t, label, false).debug_selector(move || selector.to_string()),
            Some(c.t.fill),
            route,
            move |_, _, cx| {
                ux::gone::update(&weak, cx, |_, cx| cx.emit(SessionEvent::LifecycleRequest(request.clone())));
            },
        );
        Some(
            div()
                .flex()
                .flex_none()
                .w_full()
                .max_w(pt(metrics::PROSE_MAX_W + 2.0 * metrics::PAD))
                .mx_auto()
                .items_center()
                .justify_end()
                .gap(pt(metrics::STACK))
                .px(pt(metrics::PAD))
                .pb(pt(metrics::GRID))
                .children(text.map(|s| {
                    ui(c.t).flex_1().min_w_0().text_color(c.t.secondary).text_size(pt(ty::CALLOUT.size)).child(s)
                }))
                .child(act),
        )
    }
}
