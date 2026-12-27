//! A session's transcript is a window onto the stored conversation (DESIGN.md, "Memory discipline"): the view lets go
//! of the oldest turns when it holds more than `WINDOW_CAP_BYTES` (`Retention::Window`), and reads earlier pages from
//! the host (`history_page`) when the reader gets near the top. The list that draws the units keeps its place by unit,
//! so what the reader is looking at stays where it is while either happens above it (`SessionView::sync_units`).
//! (`let _ = this.update(..)`: the error is the session having closed while the page was read.)

use super::SessionView;
use crate::bridge::HostProxy;
use crate::cursor;
use crate::ux;
use crate::views::context::Press;
use gpui::{Context, Window};
use mu_base::tool::ToolOutput;
use mu_front::agent_view::{Body, Fetch};
use mu_front::block::{Block, BlockId};
use mu_front::host::history::{HISTORY_PAGE, Page, PageArgs};
use mu_front::host::{decode, encode};
use mu_front::limits::{BODY_FETCHES, BROWSING_FACTOR, PAGE_BYTES, WINDOW_CAP_BYTES, WINDOW_SCREENS};
use std::path::PathBuf;

/// What a reader asked for that waits for stored outputs to be read again (`SessionView::after_bodies`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Later {
    /// A transcript cursor command, run again once the outputs are here.
    Cursor(&'static str),
    /// A context menu item for a block.
    Menu(BlockId, Press),
    /// Copying the pointer's selection.
    CopySelection,
}

/// The results an action waits for, and the action.
pub(super) struct Reading {
    ids: Vec<BlockId>,
    then: Later,
}

impl SessionView {
    /// Whether any transcript entries changed, including evictions from the history window.
    pub(super) fn sync_history(&mut self) -> bool {
        // Browsing first: taking is what lets go of what the window no longer holds, and how much it may hold
        // follows the reader's place. A reader back at the end must release what browsing kept in this call, since
        // nothing calls it again until the next event or page. The list reads the entries, not the changes.
        self.agent.set_browsing(!self.list.is_following_tail());
        !self.agent.take_changes().is_empty()
    }

    /// The rows the reader has open, and the results an action waits for (`after_bodies`), keep their output; one that
    /// holds only its stub has the output read from the host again (at most `BODY_FETCHES` at once, what an action
    /// waits for first, then the newest open row).
    pub(super) fn sync_bodies(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open: Vec<_> = self.unit_keys.iter().filter_map(|k| k.open_tool()).collect();
        let waited: Vec<_> = self.reading.iter().flat_map(|r| r.ids.iter().copied()).collect();
        self.shown_outputs.retain(|(tile, _)| tile.upgrade().is_some());
        let shown: Vec<_> = self.shown_outputs.iter().map(|(_, id)| *id).collect();
        self.agent.set_pinned(open.iter().chain(&waited).chain(&shown).copied());
        let from = self.agent.status.session_path.clone().zip(self.host.clone());
        for id in waited.into_iter().chain(shown).chain(open.into_iter().rev()) {
            if self.body_fetches >= BODY_FETCHES {
                break;
            }
            let Some(fetch) = self.agent.want_body(id) else { continue };
            match &from {
                _ if fetch.token.starts_with("snapshot:") => {
                    self.agent.body_failed(id, &fetch.token, "The output is no longer stored.".into());
                }
                Some((session, host)) => self.fetch_body(fetch, PathBuf::from(session), host.clone(), window, cx),
                None => self.agent.body_failed(id, &fetch.token, "The session's files cannot be reached.".into()),
            }
        }
        self.finish_reading(window, cx);
    }

    /// Which replay generation the current transcript's `BlockId`s belong to.
    pub(crate) fn replay_epoch(&self) -> u64 {
        self.replay_epoch
    }

    /// Cancels any deferred action waiting on stored outputs (for example on a keystroke).
    pub(super) fn cancel_reading(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.reading.take().is_some() {
            self.sync_bodies(window, cx);
            cx.notify();
        }
    }

    /// An output tile shows the result `block`: its output is kept, and read again if only its stub is held, for as
    /// long as the tile exists.
    pub(crate) fn show_output(
        &mut self,
        tile: gpui::WeakEntity<crate::tile_views::TileView>,
        block: BlockId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.shown_outputs.iter().any(|(t, b)| *t == tile && *b == block) {
            return;
        }
        self.shown_outputs.retain(|(t, _)| *t != tile);
        self.shown_outputs.push((tile, block));
        self.sync_bodies(window, cx);
        cx.notify();
    }

    /// Reads one result's output from the host: `history_page` with the entry that stores it and the call.
    fn fetch_body(
        &mut self,
        fetch: Fetch,
        session: PathBuf,
        host: HostProxy,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let args = PageArgs {
            session,
            upto: Some(fetch.token.clone()),
            budget: PAGE_BYTES,
            usage: false,
            compact: false,
            tool: Some(fetch.call.clone()),
        };
        self.body_fetches += 1;
        let generation = self.history_generation;
        cx.spawn_in(window, async move |this, cx| {
            let reply = host.call(HISTORY_PAGE, encode(&args)).await;
            ux::gone::update_in(&this, cx, |this, window, cx| {
                this.body_fetches = this.body_fetches.saturating_sub(1);
                // The view started afresh meanwhile (a replay): the block ids are not the ones asked about.
                if this.history_generation == generation {
                    match decode::<ToolOutput>(reply) {
                        Ok(output) => {
                            this.agent.install_body(fetch.block, &fetch.token, &output);
                        }
                        Err(why) => this.agent.body_failed(fetch.block, &fetch.token, why),
                    }
                }
                this.sync_history();
                this.sync_units();
                this.sync_bodies(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Runs `later` once the outputs of those of `ids` that are stubbed are read again: asks for them and gives
    /// `true`. `false` when every output is here and the action goes on at once. `ids` are all the results the action
    /// uses: the window keeps the ones it holds as well until the action is done or cancelled (`self.reading = None`).
    pub(super) fn after_bodies(
        &mut self,
        ids: Vec<BlockId>,
        later: Later,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let ids = cursor::output_sources(&self.agent, &ids);
        if !cursor::lacks_output(&self.agent, &ids) {
            return false;
        }
        self.reading = Some(Reading { ids, then: later });
        self.sync_bodies(window, cx);
        cx.notify();
        true
    }

    /// The action `after_bodies` holds goes on once its outputs are here, or says why it will not.
    fn finish_reading(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(reading) = &self.reading else { return };
        if reading
            .ids
            .iter()
            .any(|id| self.agent.entry(*id).is_none() || matches!(self.agent.body(*id), Some(Body::Failed(_))))
        {
            self.reading = None;
            let note = ux::Refusal::failed("The output could not be read, so the action did not happen.").note();
            self.error(&note.text);
            return;
        }
        if reading.ids.iter().any(|id| self.agent.needs_body(*id)) {
            return;
        }
        let Some(Reading { then, .. }) = self.reading.take() else { return };
        match then {
            Later::Cursor(name) => self.cursor_run(name, window, cx),
            Later::Menu(block, press) => self.menu_action(block, press, window, cx),
            Later::CopySelection => {
                self.copy_selected(window, cx);
            }
        }
    }

    /// How many units the viewport shows, as the last frame laid them out.
    fn units_in_view(&self) -> usize {
        let view = self.list.viewport_bounds();
        let top = self.list.logical_scroll_top().item_ix;
        let mut n = 0;
        while let Some(b) = self.list.bounds_for_item(top + n) {
            if b.top() >= view.bottom() {
                break;
            }
            n += 1;
        }
        n
    }

    /// The reader is within `WINDOW_SCREENS` screens of the top and the stored conversation goes further back: reads
    /// the page before the first turn held, and puts it in front. The window grows up to `BROWSING_FACTOR` times its
    /// size while the reader browses; past that it stops, and the reader goes on from the end again.
    pub(super) fn page_if_needed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.paging || self.agent.catching_up || self.conn.is_some() || self.draft.is_some() {
            return;
        }
        let Some(upto) = self.agent.earlier().map(str::to_string) else { return };
        let (Some(session), Some(host)) = (self.agent.status.session_path.clone(), self.host.clone()) else { return };
        // The screens are counted in units, as the last layout shows them: the pixels above the reader are not all
        // known, for units that are not measured have no height yet.
        let seen = self.units_in_view().max(1);
        if self.list.logical_scroll_top().item_ix > seen * WINDOW_SCREENS {
            return;
        }
        if self.agent.held_bytes() >= WINDOW_CAP_BYTES.saturating_mul(BROWSING_FACTOR) {
            return;
        }
        self.paging = true;
        let generation = self.history_generation;
        let args = PageArgs {
            session: session.into(),
            upto: Some(upto.clone()),
            budget: PAGE_BYTES,
            usage: true,
            compact: true,
            tool: None,
        };
        cx.spawn_in(window, async move |this, cx| {
            let reply = host.call(HISTORY_PAGE, encode(&args)).await;
            ux::gone::update_in(&this, cx, |this, window, cx| {
                if this.history_generation != generation {
                    return;
                }
                this.paging = false;
                match decode::<Page>(reply) {
                    // The view started afresh meanwhile (a replay): the page is not for it.
                    Ok(page) if this.agent.earlier() == Some(upto.as_str()) => {
                        this.agent.prepend(page.events, page.earlier);
                        this.sync_history();
                    }
                    Ok(_) => {}
                    Err(why) if mu_front::host::remote::connection_gone(&why) => {}
                    Err(why) => {
                        this.agent.give_up_earlier();
                        this.agent.local(Block::Error { text: format!("cannot read earlier history: {why}") });
                    }
                }
                this.sync_units();
                // The rows the page brought may be open already: their outputs are asked for.
                this.sync_bodies(window, cx);
                cx.notify();
            });
        })
        .detach();
    }
}
