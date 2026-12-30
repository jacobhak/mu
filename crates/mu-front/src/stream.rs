//! The streamed conversation as blocks: assistant text and thinking arrive in deltas, become
//! blocks at stable markdown boundaries, and wait in `take` for a UI to lay them out. The open
//! (uncommitted) text and thinking are read through `live_prose` and `live_thinking`, and the
//! smooth-reveal queue paces what streamed text is shown.

use std::collections::VecDeque;
use std::time::Instant;

use crate::block::Block;
use crate::text::markdown::{self, Markdown};

/// How often a reveal step is due, and most steps one tick makes up for.
const REVEAL_EVERY: std::time::Duration = std::time::Duration::from_millis(33);
const REVEAL_MAX_STEPS: usize = 8;
const REVEAL_MIN_STEP: usize = 3;
const REVEAL_CATCHUP_FRAMES: usize = 8;
/// Assistant text blocks kept for `/copy`.
const REPLIES_KEPT: usize = 50;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Text,
    Thinking,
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

pub(crate) fn push_bounded(text: &mut String, chunk: &str, cap: usize) {
    if text.len() <= cap {
        let end = chunk.floor_char_boundary((cap - text.len()).min(chunk.len()));
        text.push_str(&chunk[..end]);
        if end < chunk.len() {
            text.push_str("… [truncated]");
        }
    }
}

pub struct Stream {
    /// `Prose`, or `Thinking` (a chunk of thinking, or with `secs` the marker of thinking that is hidden).
    out: Vec<Block>,
    live_text: String,
    /// Uncommitted thinking text (stable chunks are committed while thinking is shown).
    thinking: Option<(Instant, String)>,
    /// A chunk of the current thinking block is committed: later chunks start with a gutter row, and
    /// the block ends with one blank row.
    thinking_shown: bool,
    block_text: String,
    block_limit: Option<usize>,
    /// Reference definitions (`[x]: url`) from text already committed in this block, prepended
    /// when later chunks are laid out so their `[x]` links still resolve.
    md_refs: String,
    /// Bumped whenever the open text or `md_refs` changes, so a cache of its layout cannot match stale text.
    live_gen: u64,
    /// The same for the open thinking text.
    thinking_gen: u64,
    /// Assistant text blocks (newest last, capped), for `/copy`.
    pub replies: Vec<String>,
    show_thinking: bool,
    smooth: bool,
    /// Streamed text and thinking not yet shown, oldest first.
    reveal: VecDeque<(Kind, String)>,
    /// Total `char` count of `reveal`.
    reveal_chars: usize,
    /// When the last step was due, while a backlog is being revealed.
    last_tick: Option<Instant>,
}

impl Stream {
    pub fn new(show_thinking: bool, smooth: bool) -> Self {
        Self {
            out: Vec::new(),
            live_text: String::new(),
            thinking: None,
            thinking_shown: false,
            block_text: String::new(),
            block_limit: None,
            md_refs: String::new(),
            live_gen: 0,
            thinking_gen: 0,
            replies: Vec::new(),
            show_thinking,
            smooth,
            reveal: VecDeque::new(),
            reveal_chars: 0,
            last_tick: None,
        }
    }

    /// What was committed since the last call.
    pub fn take(&mut self) -> Vec<Block> {
        std::mem::take(&mut self.out)
    }

    /// Streamed text still revealing: a UI keeps drawing until it is shown.
    pub fn revealing(&self) -> bool {
        self.reveal_chars > 0
    }

    pub fn thinking_active(&self) -> bool {
        self.thinking.is_some()
    }

    /// How long the open thinking has run, without building its text.
    pub fn thinking_secs(&self) -> Option<u64> {
        self.thinking.as_ref().map(|(start, _)| start.elapsed().as_secs())
    }

    /// Changes whenever the open text does.
    pub fn live_gen(&self) -> u64 {
        self.live_gen
    }

    /// Changes whenever the open thinking text does.
    pub fn thinking_gen(&self) -> u64 {
        self.thinking_gen
    }

    /// Whether there is open text.
    pub fn live_open(&self) -> bool {
        !self.live_text.is_empty()
    }

    /// The open (uncommitted) text, with the references of the text before it, as a block.
    pub fn live_prose(&self) -> Option<Block> {
        self.live_open().then(|| Block::prose_after(self.live_text.as_str(), &self.md_refs, true))
    }

    pub fn live_thinking(&self) -> Option<LiveThinking> {
        let (start, text) = self.thinking.as_ref()?;
        let md = (self.show_thinking && !text.trim().is_empty())
            .then(|| Markdown::new(if self.block_limit.is_some() { text.as_str() } else { text.trim() }));
        Some(LiveThinking { continued: self.thinking_shown, md, secs: start.elapsed().as_secs() })
    }

    /// One thinking chunk; later chunks of the same thinking follow it as blocks of their own.
    fn thinking_chunk(&mut self, text: &str) {
        self.out.push(Block::thinking(if self.block_limit.is_some() { text } else { text.trim() }, None));
    }

    /// The thinking being read took `secs`, not the time since its text began to arrive: a history
    /// replayed all at once says how long the model really thought.
    pub fn thought_for(&mut self, secs: u64) {
        if let Some((start, _)) = self.thinking.as_mut()
            && let Some(began) = Instant::now().checked_sub(std::time::Duration::from_secs(secs))
        {
            *start = began;
        }
    }

    pub fn finish_thinking(&mut self) {
        let Some((start, text)) = self.thinking.take() else { return };
        self.thinking_gen += 1;
        if self.show_thinking {
            if !text.trim().is_empty() {
                self.thinking_chunk(&text);
            }
        } else {
            // Hidden: the marker, with the text kept for a block that is expanded later.
            self.out.push(Block::thinking(text.trim(), Some(start.elapsed().as_secs())));
        }
        self.thinking_shown = false;
    }

    fn commit_text(&mut self, text: &str) {
        self.out.push(Block::prose_after(text, &self.md_refs, true));
        self.md_refs.push_str(&markdown::reference_defs(text));
        self.live_gen += 1;
    }

    pub(crate) fn set_block_limit(&mut self, limit: usize) {
        self.block_limit = Some(limit);
    }

    pub(crate) fn live_bytes(&self) -> usize {
        self.live_text.len() + self.thinking.as_ref().map_or(0, |(_, t)| t.len())
    }

    pub(crate) fn live_thinking_started(&self) -> Option<Instant> {
        self.thinking.as_ref().map(|(start, _)| *start)
    }

    fn ingest_text(&mut self, raw: &str) {
        // What is shown is made harmless here, once; `/copy` keeps what the model wrote.
        let s = &*mu_base::text::sanitize(raw);
        self.finish_thinking();
        self.live_gen += 1;
        if let Some(cap) = self.block_limit {
            push_bounded(&mut self.live_text, s, cap);
            return;
        }
        self.live_text.push_str(s);
        self.block_text.push_str(raw);
        // A block can only become complete at a line end; skip the parse for mid-line deltas.
        if !s.contains('\n') {
            return;
        }
        let n = markdown::stable_prefix(&self.live_text);
        if n > 0 {
            let chunk: String = self.live_text.drain(..n).collect();
            self.commit_text(chunk.trim_end());
        }
    }

    fn ingest_thinking(&mut self, s: &str) {
        if let Some(cap) = self.block_limit {
            if self.thinking.is_some() || !s.trim().is_empty() {
                let (_, text) = self.thinking.get_or_insert_with(|| (Instant::now(), String::new()));
                push_bounded(text, s, cap);
                self.thinking_gen += 1;
            }
            return;
        }
        match self.thinking.as_mut() {
            Some((_, t)) => t.push_str(s),
            None => self.thinking = Some((Instant::now(), s.to_string())),
        }
        self.thinking_gen += 1;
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
        self.thinking_gen += 1;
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

    /// Shows what `now` is due: one step per `REVEAL_EVERY` since the last tick, whatever the frame
    /// rate, and a step at once when a backlog starts.
    pub fn tick(&mut self, now: Instant) {
        if self.reveal_chars == 0 {
            self.last_tick = None;
            return;
        }
        let steps = match self.last_tick {
            None => 1,
            Some(t) => (now.saturating_duration_since(t).as_millis() / REVEAL_EVERY.as_millis()) as usize,
        };
        if steps == 0 {
            return;
        }
        for _ in 0..steps.min(REVEAL_MAX_STEPS) {
            self.step_reveal();
        }
        self.last_tick = Some(match self.last_tick {
            Some(t) if steps <= REVEAL_MAX_STEPS => t + REVEAL_EVERY * steps as u32,
            _ => now,
        });
    }

    fn step_reveal(&mut self) {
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
            self.commit_text(if self.block_limit.is_some() { &t } else { t.trim_end() });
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
    }

    /// A turn ended: finish thinking and commit any text still open.
    pub fn end_turn(&mut self) {
        self.finish_thinking();
        if !self.live_text.trim().is_empty() {
            let t = std::mem::take(&mut self.live_text);
            self.commit_text(if self.block_limit.is_some() { &t } else { t.trim_end() });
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
        self.md_refs.clear();
        self.thinking = None;
        self.thinking_gen += 1;
        self.thinking_shown = false;
        self.reveal.clear();
        self.reveal_chars = 0;
    }

    /// Whether thinking is shown as it streams (otherwise it ends as one marker).
    pub fn show_thinking(&self) -> bool {
        self.show_thinking
    }

    /// Show or hide thinking from now on. Showing it commits what is already stable.
    pub fn set_show_thinking(&mut self, show: bool) {
        self.show_thinking = show;
        if show {
            self.commit_stable_thinking();
        }
    }

    pub fn set_smooth(&mut self, smooth: bool) {
        self.smooth = smooth;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prose(e: &Block) -> Option<&str> {
        match e {
            Block::Prose { md, linked: true } => Some(&md.src),
            _ => None,
        }
    }

    #[test]
    fn text_commits_at_complete_blocks_and_ends_cleanly() {
        let mut s = Stream::new(true, false);
        s.queue_reveal(Kind::Text, "first\n\nsecond".into());
        let out = s.take();
        assert_eq!(out.iter().filter_map(prose).collect::<Vec<_>>(), ["first"]);
        assert_eq!(s.live_prose(), Some(Block::prose("second", true)));
        s.end_block();
        let out = s.take();
        assert_eq!(out.iter().filter_map(prose).collect::<Vec<_>>(), ["second"]);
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
    fn a_later_chunk_resolves_earlier_references_without_carrying_them_in_its_source() {
        let mut s = Stream::new(true, false);
        for delta in ["see [d]\n\n", "[d]: http://x/\n\n", "then [d] again\n\n", "last"] {
            s.queue_reveal(Kind::Text, delta.into());
        }
        s.end_block();
        let blocks = s.take();
        assert!(blocks.len() >= 2, "{blocks:?}");
        let Some(Block::Prose { md, .. }) = blocks.last() else { panic!("{blocks:?}") };
        assert!(md.src.contains("last") && !md.src.contains("]:"), "{}", md.src);
        assert!(md.refs.contains("[d]: http://x/"), "the definitions are carried beside the source");
        let text = md.render(&crate::layout::LayoutCx::new(40, &crate::text::highlight::Syntax::new()), true);
        assert!(!text.is_empty());
    }

    #[test]
    fn control_characters_are_made_harmless_as_text_arrives_and_copy_keeps_the_original() {
        let mut s = Stream::new(true, false);
        s.queue_reveal(Kind::Text, "a\u{1b}[2Jb\n\n".into());
        s.end_block();
        let blocks = s.take();
        let Some(Block::Prose { md, .. }) = blocks.first() else { panic!("{blocks:?}") };
        assert!(!md.src.contains('\u{1b}') && md.src.contains('\u{241b}'));
        assert!(s.replies[0].contains('\u{1b}'), "/copy gets what the model wrote");
    }

    #[test]
    fn smooth_reveal_paces_text_and_flush_shows_everything() {
        let mut s = Stream::new(true, true);
        s.queue_reveal(Kind::Text, "x".repeat(40));
        assert!(s.revealing());
        let t0 = Instant::now();
        s.tick(t0);
        assert!(s.revealing(), "a step shows only part of the backlog");
        let shown = |s: &Stream| s.live_text.chars().count();
        let first = shown(&s);
        assert!(first > 0, "a backlog starts with a step at once");
        s.tick(t0 + std::time::Duration::from_millis(10));
        assert_eq!(shown(&s), first, "no step is due yet");
        s.tick(t0 + std::time::Duration::from_millis(34));
        let second = shown(&s);
        assert!(second > first, "one step is due after 33 ms");
        s.tick(t0 + std::time::Duration::from_millis(34 + 99));
        assert!(shown(&s) > second + 3, "a late frame makes up the steps it missed");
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
        assert_eq!(s.take(), [Block::thinking("first", None)]);
        let live = s.live_thinking().unwrap();
        assert!(live.continued && live.md == Some(Markdown::new("second")));
        s.finish_thinking();
        assert_eq!(s.take(), [Block::thinking("second", None)]);
        assert!(!s.thinking_active());
    }

    #[test]
    fn hidden_thinking_is_one_marker() {
        let mut s = Stream::new(false, false);
        s.queue_reveal(Kind::Thinking, "pondering\n\n".into());
        assert!(s.live_thinking().unwrap().md.is_none());
        s.finish_thinking();
        assert_eq!(s.take(), [Block::thinking("pondering", Some(0))], "the marker keeps its text");
    }

    #[test]
    fn showing_thinking_commits_what_is_already_stable() {
        let mut s = Stream::new(false, false);
        s.queue_reveal(Kind::Thinking, "a\n\nb\n".into());
        s.set_show_thinking(true);
        assert_eq!(s.take(), [Block::thinking("a", None)]);
    }
}
