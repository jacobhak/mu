//! The streamed conversation as blocks: assistant text and thinking arrive in deltas, become
//! blocks at stable markdown boundaries, and wait in `take` for a UI to lay them out. The open
//! (uncommitted) text and thinking are read through `live_prose` and `live_thinking`, and the
//! smooth-reveal queue paces what streamed text is shown.

use std::collections::VecDeque;
use std::time::Instant;

use crate::block::Block;
use crate::text::markdown::{self, Markdown};

const REVEAL_MIN_STEP: usize = 3;
const REVEAL_CATCHUP_FRAMES: usize = 8;
/// Assistant text blocks kept for `/copy`.
const REPLIES_KEPT: usize = 50;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Text,
    Thinking,
}

/// What the stream commits, in order.
#[derive(Clone, Debug, PartialEq)]
pub enum Emit {
    /// `Prose`, or `Thinking` (a chunk of thinking, or with `secs` the marker of thinking that is hidden).
    Block(Block),
    /// Space between blocks: a blank row in a terminal.
    Gap,
    /// Joins a thinking chunk to the one committed before it.
    ThinkingGap,
}

/// The open thinking, as the viewport shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct LiveThinking {
    /// A chunk of this thinking is already committed: the body starts after a `ThinkingGap`.
    pub continued: bool,
    /// The open text, when thinking is shown and there is some.
    pub md: Option<Markdown>,
    pub secs: u64,
}

fn reveal_step(backlog: usize) -> usize {
    backlog.div_ceil(REVEAL_CATCHUP_FRAMES).max(REVEAL_MIN_STEP)
}

pub struct Stream {
    out: Vec<Emit>,
    live_text: String,
    committed_in_block: bool,
    /// Uncommitted thinking text (stable chunks are committed while thinking is shown).
    thinking: Option<(Instant, String)>,
    /// A chunk of the current thinking block is committed: later chunks start with a gutter row, and
    /// the block ends with one blank row.
    thinking_shown: bool,
    block_text: String,
    /// Reference definitions (`[x]: url`) from text already committed in this block, prepended
    /// when later chunks are laid out so their `[x]` links still resolve.
    md_refs: String,
    /// Bumped whenever the open text or `md_refs` changes, so a cache of its layout cannot match stale text.
    live_gen: u64,
    /// Assistant text blocks (newest last, capped), for `/copy`.
    pub replies: Vec<String>,
    show_thinking: bool,
    smooth: bool,
    /// Streamed text and thinking not yet shown, oldest first.
    reveal: VecDeque<(Kind, String)>,
    /// Total `char` count of `reveal`.
    reveal_chars: usize,
}

impl Stream {
    pub fn new(show_thinking: bool, smooth: bool) -> Self {
        Self {
            out: Vec::new(),
            live_text: String::new(),
            committed_in_block: false,
            thinking: None,
            thinking_shown: false,
            block_text: String::new(),
            md_refs: String::new(),
            live_gen: 0,
            replies: Vec::new(),
            show_thinking,
            smooth,
            reveal: VecDeque::new(),
            reveal_chars: 0,
        }
    }

    /// What was committed since the last call.
    pub fn take(&mut self) -> Vec<Emit> {
        std::mem::take(&mut self.out)
    }

    /// Streamed text still revealing: a UI keeps drawing until it is shown.
    pub fn revealing(&self) -> bool {
        self.reveal_chars > 0
    }

    pub fn thinking_active(&self) -> bool {
        self.thinking.is_some()
    }

    /// Changes whenever the open text does.
    pub fn live_gen(&self) -> u64 {
        self.live_gen
    }

    /// Whether there is open text.
    pub fn live_open(&self) -> bool {
        !self.live_text.is_empty()
    }

    /// The open (uncommitted) text, with the references of the text before it, as a block.
    pub fn live_prose(&self) -> Option<Block> {
        self.live_open().then(|| Block::prose(format!("{}{}", self.md_refs, self.live_text), true))
    }

    pub fn live_thinking(&self) -> Option<LiveThinking> {
        let (start, text) = self.thinking.as_ref()?;
        let md = (self.show_thinking && !text.trim().is_empty()).then(|| Markdown::new(text.trim()));
        Some(LiveThinking { continued: self.thinking_shown, md, secs: start.elapsed().as_secs() })
    }

    /// The rows of one thinking chunk: the gutter row after earlier chunks of the block, then the body.
    fn thinking_chunk(&mut self, text: &str) {
        if self.thinking_shown {
            self.out.push(Emit::ThinkingGap);
        }
        self.out.push(Emit::Block(Block::thinking(text.trim(), None)));
    }

    pub fn finish_thinking(&mut self) {
        let Some((start, text)) = self.thinking.take() else { return };
        if self.show_thinking {
            let blank = text.trim().is_empty();
            if !blank {
                self.thinking_chunk(&text);
            }
            if self.thinking_shown || !blank {
                self.out.push(Emit::Gap);
            }
        } else {
            self.out.push(Emit::Block(Block::thinking("", Some(start.elapsed().as_secs()))));
        }
        self.thinking_shown = false;
    }

    fn commit_text(&mut self, text: &str, blank_after: bool) {
        self.out.push(Emit::Block(Block::prose(format!("{}{text}", self.md_refs), true)));
        self.md_refs.push_str(&markdown::reference_defs(text));
        self.live_gen += 1;
        if blank_after {
            self.out.push(Emit::Gap);
        }
        self.committed_in_block = true;
    }

    fn ingest_text(&mut self, s: &str) {
        self.finish_thinking();
        self.live_text.push_str(s);
        self.live_gen += 1;
        self.block_text.push_str(s);
        // A block can only become complete at a line end; skip the parse for mid-line deltas.
        if !s.contains('\n') {
            return;
        }
        let n = markdown::stable_prefix(&self.live_text);
        if n > 0 {
            let chunk: String = self.live_text.drain(..n).collect();
            self.commit_text(chunk.trim_end(), true);
        }
    }

    fn ingest_thinking(&mut self, s: &str) {
        match self.thinking.as_mut() {
            Some((_, t)) => t.push_str(s),
            None => self.thinking = Some((Instant::now(), s.to_string())),
        }
        // Like `ingest_text`, parse only at line ends; `finish_thinking` commits the rest.
        if self.show_thinking && s.contains('\n') {
            self.commit_stable_thinking();
        }
    }

    fn commit_stable_thinking(&mut self) {
        let Some((_, text)) = self.thinking.as_mut() else { return };
        let n = markdown::stable_prefix(text);
        if n == 0 {
            return;
        }
        let chunk: String = text.drain(..n).collect();
        if !chunk.trim().is_empty() {
            self.thinking_chunk(&chunk);
            self.thinking_shown = true;
        }
    }

    fn ingest(&mut self, k: Kind, s: &str) {
        match k {
            Kind::Text => self.ingest_text(s),
            Kind::Thinking => self.ingest_thinking(s),
        }
    }

    pub fn queue_reveal(&mut self, k: Kind, s: String) {
        if !self.smooth {
            self.ingest(k, &s);
            return;
        }
        self.reveal_chars += s.chars().count();
        match self.reveal.back_mut() {
            Some((bk, t)) if *bk == k => t.push_str(&s),
            _ => self.reveal.push_back((k, s)),
        }
    }

    pub fn flush_reveal(&mut self) {
        while let Some((k, s)) = self.reveal.pop_front() {
            self.ingest(k, &s);
        }
        self.reveal_chars = 0;
    }

    pub fn advance_reveal(&mut self) {
        if self.reveal_chars == 0 {
            return;
        }
        let mut n = reveal_step(self.reveal_chars);
        while n > 0 {
            let Some((k, t)) = self.reveal.front_mut() else { break };
            let k = *k;
            let end = t.char_indices().nth(n).map_or(t.len(), |(i, _)| i);
            let piece: String = t.drain(..end).collect();
            if t.is_empty() {
                self.reveal.pop_front();
            }
            let c = piece.chars().count();
            n -= c;
            self.reveal_chars -= c;
            self.ingest(k, &piece);
        }
    }

    /// The end of an assistant text block: commit what is left and remember the block for `/copy`.
    pub fn end_block(&mut self) {
        self.finish_thinking();
        if !self.live_text.trim().is_empty() {
            let t = std::mem::take(&mut self.live_text);
            self.commit_text(t.trim_end(), false);
        }
        self.live_text.clear();
        self.md_refs.clear();
        self.live_gen += 1;
        let block = std::mem::take(&mut self.block_text);
        if !block.trim().is_empty() {
            if self.replies.len() == REPLIES_KEPT {
                self.replies.remove(0);
            }
            self.replies.push(block);
        }
        if self.committed_in_block {
            self.out.push(Emit::Gap);
        }
        self.committed_in_block = false;
    }

    /// A turn ended: finish thinking and commit any text still open.
    pub fn end_turn(&mut self) {
        self.finish_thinking();
        if !self.live_text.trim().is_empty() {
            let t = std::mem::take(&mut self.live_text);
            self.commit_text(t.trim_end(), false);
        }
        self.live_text.clear();
        self.live_gen += 1;
    }

    /// A request is being retried: drop the live text, thinking and reveal state of this attempt.
    /// Blocks already committed stay (review B8).
    pub fn reset_stream(&mut self) {
        self.live_text.clear();
        self.live_gen += 1;
        self.block_text.clear();
        self.thinking = None;
        self.thinking_shown = false;
        self.reveal.clear();
        self.reveal_chars = 0;
    }

    /// Show or hide thinking. Turning it on commits what is already stable.
    pub fn toggle_thinking(&mut self) {
        self.show_thinking = !self.show_thinking;
        if self.show_thinking {
            self.commit_stable_thinking();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prose(e: &Emit) -> Option<&str> {
        match e {
            Emit::Block(Block::Prose { md, linked: true }) => Some(&md.src),
            _ => None,
        }
    }

    #[test]
    fn steps() {
        assert_eq!(reveal_step(0), 3);
        assert_eq!(reveal_step(8), 3);
        assert_eq!(reveal_step(100), 13);
        assert_eq!(reveal_step(800), 100);
    }

    #[test]
    fn text_commits_at_complete_blocks_and_ends_cleanly() {
        let mut s = Stream::new(true, false);
        s.queue_reveal(Kind::Text, "first\n\nsecond".into());
        let out = s.take();
        assert_eq!(out.iter().filter_map(prose).collect::<Vec<_>>(), ["first"]);
        assert_eq!(out.last(), Some(&Emit::Gap), "a committed chunk is followed by a gap");
        assert_eq!(s.live_prose(), Some(Block::prose("second", true)));
        s.end_block();
        let out = s.take();
        assert_eq!(out.iter().filter_map(prose).collect::<Vec<_>>(), ["second"]);
        assert_eq!(out.last(), Some(&Emit::Gap), "the block ends with a gap");
        assert_eq!(s.replies, ["first\n\nsecond"]);
        assert_eq!(s.live_prose(), None);
    }

    #[test]
    fn a_retry_drops_the_failed_attempts_text_from_copy_and_the_live_block() {
        let mut s = Stream::new(true, false);
        s.queue_reveal(Kind::Text, "first try".into());
        let before = s.live_gen();
        s.reset_stream();
        assert_ne!(s.live_gen(), before, "a cache keyed by the text alone would still match");
        s.queue_reveal(Kind::Text, "retry now".into());
        assert_eq!(s.live_prose(), Some(Block::prose("retry now", true)));
        s.end_block();
        assert_eq!(s.replies, ["retry now"]);
    }

    #[test]
    fn smooth_reveal_paces_text_and_flush_shows_everything() {
        let mut s = Stream::new(true, true);
        s.queue_reveal(Kind::Text, "x".repeat(40));
        assert!(s.revealing());
        s.advance_reveal();
        assert!(s.revealing(), "a step shows only part of the backlog");
        s.flush_reveal();
        assert!(!s.revealing());
        assert_eq!(s.live_prose(), Some(Block::prose("x".repeat(40), true)));
    }

    #[test]
    fn thinking_commits_only_at_line_ends_and_chunks_are_joined() {
        let mut s = Stream::new(true, false);
        s.queue_reveal(Kind::Thinking, "first\n\n".into());
        assert!(s.take().is_empty(), "one paragraph is not yet stable");
        s.queue_reveal(Kind::Thinking, "second".into());
        assert!(s.take().is_empty(), "a delta without a line end is not parsed");
        s.queue_reveal(Kind::Thinking, "\n".into());
        assert_eq!(s.take(), [Emit::Block(Block::thinking("first", None))]);
        let live = s.live_thinking().unwrap();
        assert!(live.continued && live.md == Some(Markdown::new("second")));
        s.finish_thinking();
        assert_eq!(s.take(), [Emit::ThinkingGap, Emit::Block(Block::thinking("second", None)), Emit::Gap]);
        assert!(!s.thinking_active());
    }

    #[test]
    fn hidden_thinking_is_one_marker() {
        let mut s = Stream::new(false, false);
        s.queue_reveal(Kind::Thinking, "pondering\n\n".into());
        assert!(s.live_thinking().unwrap().md.is_none());
        s.finish_thinking();
        assert_eq!(s.take(), [Emit::Block(Block::thinking("", Some(0)))]);
    }

    #[test]
    fn showing_thinking_commits_what_is_already_stable() {
        let mut s = Stream::new(false, false);
        s.queue_reveal(Kind::Thinking, "a\n\nb\n".into());
        s.toggle_thinking();
        assert_eq!(s.take(), [Emit::Block(Block::thinking("a", None))]);
    }
}
