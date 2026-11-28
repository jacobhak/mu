//! The streamed conversation as the terminal shows it: committed lines waiting to be printed, and
//! the open (uncommitted) text and thinking. mu-front's `Stream` owns the stream state and emits
//! blocks; this lays them out at the width of the moment they are committed and never re-wraps them.

use crate::chat::blocks;
use crate::text::line::Line;
use mu_front::stream::{Emit, Stream as State};

pub use mu_front::stream::Kind as Stream;

/// `((width, live generation), rendered lines)`.
type LiveCache = ((usize, u64), Vec<Line>);

pub struct Transcript {
    /// Lines committed since the last draw; the renderer prints them into scrollback.
    pub pending: Vec<Line>,
    stream: State,
    /// Rendered lines of the open (uncommitted) text.
    live_cache: std::cell::RefCell<Option<LiveCache>>,
    /// Something changed that needs a redraw; the app clears it.
    pub dirty: bool,
}

impl Transcript {
    pub fn new(show_thinking: bool, smooth: bool) -> Self {
        Self {
            pending: Vec::new(),
            stream: State::new(show_thinking, smooth),
            live_cache: Default::default(),
            dirty: false,
        }
    }

    pub fn commit(&mut self, lines: Vec<Line>) {
        self.pending.extend(lines);
        self.dirty = true;
    }

    /// Lays out what the stream committed, at width `w`.
    fn drain(&mut self, w: usize) {
        for e in self.stream.take() {
            let lines = match e {
                Emit::Block(b) => blocks::block_lines(&b, w),
                Emit::Gap => vec![vec![]],
                Emit::ThinkingGap => vec![blocks::thinking_gap()],
            };
            self.commit(lines);
        }
    }

    /// Assistant text blocks (newest last, capped), for `/copy`.
    pub fn replies(&self) -> &[String] {
        &self.stream.replies
    }

    /// Streamed text still revealing: the frame loop keeps drawing until it is shown.
    pub fn revealing(&self) -> bool {
        self.stream.revealing()
    }

    pub fn thinking_active(&self) -> bool {
        self.stream.thinking_active()
    }

    pub fn finish_thinking(&mut self, w: usize) {
        self.stream.finish_thinking();
        self.drain(w);
    }

    pub fn queue_reveal(&mut self, k: Stream, s: String, w: usize) {
        self.stream.queue_reveal(k, s);
        self.drain(w);
    }

    pub fn flush_reveal(&mut self, w: usize) {
        self.stream.flush_reveal();
        self.drain(w);
    }

    pub fn advance_reveal(&mut self, w: usize) {
        self.stream.advance_reveal();
        self.drain(w);
    }

    /// The end of an assistant text block: commit what is left and remember the block for `/copy`.
    pub fn end_block(&mut self, w: usize) {
        self.stream.end_block();
        self.drain(w);
    }

    /// A turn ended: finish thinking and commit any text still open.
    pub fn end_turn(&mut self, w: usize) {
        self.stream.end_turn();
        self.drain(w);
    }

    /// A request is being retried: drop the live text, thinking and reveal state of this attempt. Lines
    /// already committed to the scrollback stay (review B8).
    pub fn reset_stream(&mut self) {
        self.stream.reset_stream();
    }

    /// Ctrl+T: show or hide thinking. Turning it on commits what is already stable.
    pub fn toggle_thinking(&mut self, w: usize) {
        self.stream.toggle_thinking();
        self.drain(w);
    }

    /// Viewport rows for the open text and thinking. `spin` is the spinner glyph.
    pub fn live_lines(&self, w: usize, spin: char) -> Vec<Line> {
        let mut out: Vec<Line> = Vec::new();
        if self.stream.live_open() {
            // The open block is rendered (and its fence highlighted) once per change, not per frame.
            let mut cache = self.live_cache.borrow_mut();
            let key = (w, self.stream.live_gen());
            if cache.as_ref().is_none_or(|(k, _)| *k != key)
                && let Some(b) = self.stream.live_prose()
            {
                *cache = Some((key, blocks::block_lines(&b, w)));
            }
            if let Some((_, lines)) = cache.as_ref() {
                out.extend(lines.iter().cloned());
            }
        }
        if let Some(t) = self.stream.live_thinking() {
            if let Some(md) = t.md {
                if t.continued {
                    out.push(blocks::thinking_gap());
                }
                out.extend(blocks::block_lines(&mu_front::block::Block::Thinking { md, secs: None }, w));
            }
            out.push(blocks::thinking_live(spin, t.secs));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_commits_at_complete_blocks_and_ends_cleanly() {
        let mut t = Transcript::new(true, false);
        t.queue_reveal(Stream::Text, "first\n\nsecond".into(), 40);
        assert!(!t.pending.is_empty(), "the first paragraph is complete and committed");
        assert!(!t.live_lines(40, '⠋').is_empty(), "the open one is live");
        t.end_block(40);
        assert_eq!(t.replies(), ["first\n\nsecond"]);
        assert!(t.live_lines(40, '⠋').is_empty());
    }

    #[test]
    fn a_retry_drops_the_failed_attempts_text_from_copy_and_the_live_rows() {
        let mut t = Transcript::new(true, false);
        t.queue_reveal(Stream::Text, "first try".into(), 40);
        let shown = |t: &Transcript| t.live_lines(40, '⠋').iter().map(crate::text::line::line_text).collect::<String>();
        assert!(shown(&t).contains("first try"));
        t.reset_stream();
        // Same length as the dropped text: a cache keyed by length would still show the old rows.
        t.queue_reveal(Stream::Text, "retry now".into(), 40);
        assert!(shown(&t).contains("retry now") && !shown(&t).contains("first try"), "{}", shown(&t));
        t.end_block(40);
        assert_eq!(t.replies(), ["retry now"]);
    }

    #[test]
    fn smooth_reveal_paces_text_and_flush_shows_everything() {
        let mut t = Transcript::new(true, true);
        t.queue_reveal(Stream::Text, "x".repeat(40), 40);
        assert!(t.revealing());
        t.advance_reveal(40);
        assert!(t.revealing(), "a step shows only part of the backlog");
        t.flush_reveal(40);
        assert!(!t.revealing());
    }

    #[test]
    fn thinking_commits_only_at_line_ends() {
        let mut t = Transcript::new(true, false);
        t.queue_reveal(Stream::Thinking, "first\n\n".into(), 40);
        assert!(t.pending.is_empty(), "one paragraph is not yet stable");
        t.queue_reveal(Stream::Thinking, "second".into(), 40);
        assert!(t.pending.is_empty(), "a delta without a line end is not parsed");
        t.queue_reveal(Stream::Thinking, "\n".into(), 40);
        assert!(!t.pending.is_empty(), "the line end makes the first paragraph stable");
        t.finish_thinking(40);
        assert!(!t.thinking_active());
    }
}
