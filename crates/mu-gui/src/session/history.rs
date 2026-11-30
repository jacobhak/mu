//! A session's transcript is a window onto the stored conversation (DESIGN.md, "Memory discipline"): the view lets go
//! of the oldest turns when it holds more than `WINDOW_CAP_BYTES` (`Retention::Window`), and reads earlier pages from
//! the host (`history_page`) when the reader gets near the top. This keeps what the reader is looking at in place
//! while either happens above it.

use super::SessionView;
use gpui::{Context, point, px};
use mu_front::agent_view::Change;
use mu_front::block::Block;
use mu_front::host::history::{HISTORY_PAGE, Page, PageArgs};
use mu_front::host::{decode, encode};
use mu_front::limits::{BROWSING_FACTOR, PAGE_BYTES, WINDOW_CAP_BYTES, WINDOW_SCREENS};

/// How many frames a scroll anchor waits for the layout to show the change before it gives up.
const ANCHOR_FRAMES: u8 = 8;

/// The scroll view as it stood when content above the reader changed size: once the next layout says by how much,
/// the offset moves by the same, and the reader's block stays where it was.
pub(super) struct Anchor {
    max: f32,
    off: f32,
    frames: u8,
}

impl SessionView {
    /// Takes what the view reports (`take_changes`, which also lets go of what the window no longer holds) and tells
    /// it whether the reader is browsing. A reader who is not at the end keeps their place when content above
    /// them is added or let go.
    pub(super) fn sync_history(&mut self) {
        for change in self.agent.take_changes() {
            if matches!(change, Change::Evicted(_) | Change::Prepended { .. }) && !self.follow && self.anchor.is_none()
            {
                self.anchor = Some(Anchor {
                    max: f32::from(self.scroll.max_offset().y),
                    off: f32::from(self.scroll.offset().y),
                    frames: 0,
                });
            }
        }
        self.agent.set_browsing(!self.follow);
    }

    /// Moves the scroll offset by what the layout says the content above the reader grew by. Returns whether it
    /// took the frame (the follow logic then skips it).
    pub(super) fn hold_anchor(&mut self) -> bool {
        let Some(a) = self.anchor.as_mut() else { return false };
        let max = f32::from(self.scroll.max_offset().y);
        if (max - a.max).abs() > 0.5 {
            let off = (a.off - (max - a.max)).min(0.0);
            self.scroll.set_offset(point(self.scroll.offset().x, px(off)));
            self.last_offset = off;
            self.anchor = None;
            return true;
        }
        a.frames += 1;
        if a.frames > ANCHOR_FRAMES {
            self.anchor = None;
        }
        false
    }

    /// The reader is within `WINDOW_SCREENS` viewport heights of the top and the stored conversation goes further
    /// back: reads the page before the first turn held, and puts it in front. The window grows up to
    /// `BROWSING_FACTOR` times its size while the reader browses; past that it stops, and the reader goes on from
    /// the end again.
    pub(super) fn page_if_needed(&mut self, cx: &mut Context<Self>) {
        if self.paging || self.agent.catching_up || self.draft.is_some() {
            return;
        }
        let Some(upto) = self.agent.earlier().map(str::to_string) else { return };
        let (Some(session), Some(host)) = (self.agent.status.session_path.clone(), self.host.clone()) else { return };
        let view = f32::from(self.scroll.bounds().size.height);
        let scrolled = -f32::from(self.scroll.offset().y);
        if view <= 0.0 || scrolled > view * WINDOW_SCREENS as f32 {
            return;
        }
        if self.agent.held_bytes() >= WINDOW_CAP_BYTES.saturating_mul(BROWSING_FACTOR) {
            return;
        }
        self.paging = true;
        let args = PageArgs { session: session.into(), upto: Some(upto.clone()), budget: PAGE_BYTES };
        cx.spawn(async move |this, cx| {
            let reply = host.call(HISTORY_PAGE, encode(&args)).await;
            let _ = this.update(cx, |this, cx| {
                this.paging = false;
                match decode::<Page>(reply) {
                    // The view started afresh meanwhile (a replay): the page is not for it.
                    Ok(page) if this.agent.earlier() == Some(upto.as_str()) => {
                        this.agent.prepend(page.events, page.earlier);
                        this.sync_history();
                    }
                    Ok(_) => {}
                    Err(why) => {
                        this.agent.give_up_earlier();
                        this.agent.local(Block::Error { text: format!("cannot read earlier history: {why}") });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
