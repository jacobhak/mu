//! The streamed conversation as the terminal shows it: committed lines waiting to be printed, and
//! the rows of the open (uncommitted) text and thinking. mu-front's `Stream` owns the stream state
//! and the reducer commits blocks; the app lays them out at the width of the moment they are
//! committed and never re-wraps them.

use crate::chat::blocks;
use crate::text::line::Line;
use mu_front::block::ImageRef;
use mu_front::stream::Stream;

/// `((width, live generation, theme), rendered lines)`.
type LiveCache = ((usize, u64, usize), Vec<Line>);

/// `((width, thinking generation, theme), rendered body)`.
type ThinkingCache = ((usize, u64, usize), Vec<Line>);

#[derive(Default)]
pub struct Transcript {
    /// Lines committed since the last draw; the renderer prints them into scrollback.
    pub pending: Vec<Line>,
    /// Images inserted after printing the given number of pending lines.
    pub images: Vec<(usize, ImageRef)>,
    /// Rendered lines of the open (uncommitted) text.
    live_cache: std::cell::RefCell<Option<LiveCache>>,
    /// Rendered body of the open thinking, without its spinner row.
    thinking_cache: std::cell::RefCell<Option<ThinkingCache>>,
    /// Layouts of the running tool and job cards.
    pub cards: std::cell::RefCell<blocks::LiveCards>,
}

impl Transcript {
    pub fn commit(&mut self, lines: Vec<Line>) {
        self.pending.extend(lines);
    }

    pub fn commit_images(&mut self, images: &[ImageRef]) {
        self.images.extend(images.iter().cloned().map(|img| (self.pending.len(), img)));
    }

    /// Viewport rows for the open text and thinking. `spin` is the spinner glyph.
    pub fn live_lines(&self, stream: &Stream, w: usize, spin: char) -> Vec<Line> {
        let mut out: Vec<Line> = Vec::new();
        if stream.live_open() {
            // The open block is rendered (and its fence highlighted) once per change, not per frame.
            let mut cache = self.live_cache.borrow_mut();
            let key = (w, stream.live_gen(), blocks::theme_key());
            if cache.as_ref().is_none_or(|(k, _)| *k != key)
                && let Some(b) = stream.live_prose()
            {
                *cache = Some((key, blocks::block_lines(&b, w)));
            }
            if let Some((_, lines)) = cache.as_ref() {
                out.extend(lines.iter().cloned());
            }
        }
        if let Some(t) = stream.live_thinking() {
            if let Some(md) = t.md {
                if t.continued {
                    out.push(blocks::thinking_gap());
                }
                let mut cache = self.thinking_cache.borrow_mut();
                let key = (w, stream.thinking_gen(), blocks::theme_key());
                if cache.as_ref().is_none_or(|(k, _)| *k != key) {
                    let b = mu_front::block::Block::Thinking { md, secs: None };
                    *cache = Some((key, blocks::block_lines(&b, w)));
                }
                if let Some((_, lines)) = cache.as_ref() {
                    out.extend(lines.iter().cloned());
                }
            }
            out.push(blocks::thinking_live(spin, t.secs));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::line::line_text;
    use mu_front::stream::Kind;

    fn text(lines: &[Line]) -> String {
        lines.iter().map(line_text).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn open_thinking_is_laid_out_again_only_when_it_or_the_width_changes() {
        let tr = Transcript::default();
        let mut stream = Stream::new(true, false);
        stream.queue_reveal(Kind::Thinking, "pondering".into());
        assert!(text(&tr.live_lines(&stream, 40, 'a')).contains("pondering"));
        let mark = vec![crate::text::line::styled("cached", |s| s)];
        tr.thinking_cache.borrow_mut().as_mut().unwrap().1 = mark;

        let next = text(&tr.live_lines(&stream, 40, 'b'));
        assert!(next.contains("cached") && next.contains("b Thinking"), "a spinner tick reuses the body: {next}");
        assert!(text(&tr.live_lines(&stream, 30, 'b')).contains("pondering"), "another width");

        stream.queue_reveal(Kind::Thinking, " more".into());
        assert!(text(&tr.live_lines(&stream, 30, 'b')).contains("pondering more"), "new text");

        stream.reset_stream();
        stream.queue_reveal(Kind::Thinking, "retry".into());
        assert!(text(&tr.live_lines(&stream, 30, 'b')).contains("retry"));
    }
}
