//! A session's transcript is a window onto the stored conversation (DESIGN.md, "Memory discipline"): the view lets go
//! of the oldest turns when it holds more than `WINDOW_CAP_BYTES` (`Retention::Window`), and reads earlier pages from
//! the host (`history_page`) when the reader gets near the top. The list that draws the units keeps its place by unit,
//! so what the reader is looking at stays where it is while either happens above it (`SessionView::sync_units`).
//! (`let _ = this.update(..)`: the error is the session having closed while the page was read.)

use super::SessionView;
use crate::ux;
use gpui::Context;
use mu_front::block::Block;
use mu_front::host::history::{HISTORY_PAGE, Page, PageArgs};
use mu_front::host::{decode, encode};
use mu_front::limits::{BROWSING_FACTOR, PAGE_BYTES, WINDOW_CAP_BYTES, WINDOW_SCREENS};

impl SessionView {
    /// Whether any transcript entries changed, including evictions from the history window.
    pub(super) fn sync_history(&mut self) -> bool {
        // Browsing first: taking is what lets go of what the window no longer holds, and how much it may hold
        // follows the reader's place. A reader back at the end must release what browsing kept in this call, since
        // nothing calls it again until the next event or page. The list reads the entries, not the changes.
        self.agent.set_browsing(!self.list.is_following_tail());
        !self.agent.take_changes().is_empty()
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
    pub(super) fn page_if_needed(&mut self, cx: &mut Context<Self>) {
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
        let args = PageArgs { session: session.into(), upto: Some(upto.clone()), budget: PAGE_BYTES, usage: true };
        cx.spawn(async move |this, cx| {
            let reply = host.call(HISTORY_PAGE, encode(&args)).await;
            ux::gone::update(&this, cx, |this, cx| {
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
                cx.notify();
            });
        })
        .detach();
    }
}
