//! Terminal layout and event adapter for the shared reply picker.

use crossterm::event::{KeyEvent, KeyEventKind};
use crossterm::style::{Attribute, ContentStyle};
use mu_front::reply::{CELL_SEP, Kind, ReplyPicker as Picker, runs};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub use mu_front::reply::ReplyResult;

use crate::keymap::{self, Keymap};
use crate::term::input::key_of;
use crate::text::accent;
use crate::text::line::{self, Line, dim, span};
use crate::theme::{self, Role};
use crate::widgets::frame::Frame;

const GUTTER: usize = 2;

struct Layout {
    top: usize,
    unit_starts: Vec<usize>,
    body_h: usize,
}

pub struct ReplyPicker {
    core: Picker,
    layouts: Vec<Layout>,
}

impl ReplyPicker {
    pub fn open(replies: &[String]) -> Option<Self> {
        let core = Picker::open(replies)?;
        let layouts = (0..core.len()).map(|_| Layout { top: 0, unit_starts: Vec::new(), body_h: 1 }).collect();
        Some(Self { core, layouts })
    }

    pub fn on_key(&mut self, k: KeyEvent, km: &Keymap) -> ReplyResult {
        if k.kind == KeyEventKind::Release {
            return ReplyResult::Pending;
        }
        let layout = &self.layouts[self.core.index()];
        if let Some(key) = key_of(&k) {
            self.core.on_key(&key, km, layout.body_h, &layout.unit_starts)
        } else {
            self.core.run("", layout.body_h)
        }
    }

    fn word_style(&self, u: usize, k: usize, base: ContentStyle) -> ContentStyle {
        let mut s = base;
        if self.core.marked(u, k) {
            s = theme::get().fg(Role::Accent);
            s.attributes.set(Attribute::Underlined);
        }
        if self.core.selected(u, k) {
            s.attributes.set(Attribute::Reverse);
        }
        if u == self.core.current_unit() {
            if self.core.word_mode() {
                if k == self.core.current_word() {
                    s.attributes.set(Attribute::Reverse);
                    s.attributes.set(Attribute::Bold);
                }
            } else {
                s.attributes.set(Attribute::Bold);
            }
        }
        s
    }

    /// The styled words of a unit, with spaces between them and cell separators shown as `│`.
    fn pieces(&self, u: usize) -> Vec<Piece> {
        let unit = &self.core.units()[u];
        let base = match unit.kind {
            Kind::Heading => {
                let mut s = theme::get().fg(Role::Strong);
                s.attributes.set(Attribute::Bold);
                s
            }
            Kind::Code => theme::get().fg(Role::Literal),
            _ => ContentStyle::default(),
        };
        let rs = runs(&unit.text);
        let mut out = Vec::new();
        if unit.kind == Kind::Code
            && let Some(&(a, _)) = rs.first()
            && a > 0
        {
            out.push(Piece { text: unit.text[..a].to_string(), style: base, word: None, gap: false });
        }
        let mut k = 0;
        for (i, &(a, b)) in rs.iter().enumerate() {
            if i > 0 {
                out.push(Piece { text: " ".into(), style: base, word: None, gap: true });
            }
            let t = &unit.text[a..b];
            if unit.kind == Kind::Row && t == CELL_SEP {
                out.push(Piece { text: "│".into(), style: dim(), word: None, gap: false });
            } else {
                out.push(Piece { text: t.to_string(), style: self.word_style(u, k, base), word: Some(k), gap: false });
                k += 1;
            }
        }
        out
    }

    /// Wraps unit `u` to `w` columns. Returns its rows and the row of each word (offset in the unit).
    fn layout(&self, u: usize, w: usize) -> (Vec<Line>, Vec<(usize, usize)>) {
        let unit = &self.core.units()[u];
        let mut wr = Wrap {
            cont: &unit.cont,
            cont_w: UnicodeWidthStr::width(unit.cont.as_str()),
            rows: Vec::new(),
            cur: vec![span(unit.lead.clone(), dim())],
            cw: UnicodeWidthStr::width(unit.lead.as_str()),
            pw: UnicodeWidthStr::width(unit.lead.as_str()),
            words: Vec::new(),
        };
        let mut gap = false;
        for p in self.pieces(u) {
            if p.gap {
                gap = true;
                continue;
            }
            let tw = UnicodeWidthStr::width(p.text.as_str());
            let sp = usize::from(gap && wr.cw > wr.pw);
            gap = false;
            if wr.cw + sp + tw <= w {
                if sp == 1 {
                    wr.cur.push(span(" ", ContentStyle::default()));
                    wr.cw += 1;
                }
                if let Some(g) = p.word {
                    wr.words.push((g, wr.rows.len()));
                }
                wr.cur.push(span(p.text, p.style));
                wr.cw += tw;
                continue;
            }
            if wr.cw > wr.pw {
                wr.newline();
            }
            if tw <= w.saturating_sub(wr.pw) {
                if let Some(g) = p.word {
                    wr.words.push((g, wr.rows.len()));
                }
                wr.cur.push(span(p.text, p.style));
                wr.cw += tw;
                continue;
            }
            let mut first = true;
            for c in p.text.chars() {
                let cwid = UnicodeWidthChar::width(c).unwrap_or(0);
                if wr.cw + cwid > w && wr.cw > wr.pw {
                    wr.newline();
                }
                if first && let Some(g) = p.word {
                    wr.words.push((g, wr.rows.len()));
                }
                first = false;
                wr.cur.push(span(c.to_string(), p.style));
                wr.cw += cwid;
            }
        }
        wr.rows.push(wr.cur);
        (wr.rows, wr.words)
    }

    /// Renders the reply: a titled rule, the window of body rows that keeps the cursor's unit
    /// visible, a closing rule and a two-row footer when there is room.
    pub fn render(&mut self, width: usize, max_rows: usize, km: &Keymap) -> (Vec<Line>, (usize, usize)) {
        let at = self.core.index();
        let mut frame = Frame::default();
        if max_rows >= 3 {
            let selecting = if self.core.selecting() { " · selecting" } else { "" };
            let n = self.core.len();
            let switch = if n > 1 { " · [ ] Tab replies" } else { "" };
            let title = format!("reply {}/{n} · {} marked{selecting}{switch}", at + 1, self.core.mark_count());
            frame.header.push(rule(Some(&title), width));
        }
        if max_rows >= 5 {
            frame.footer.push(rule(None, width));
        }
        if max_rows >= 9 {
            let mark = km.label(&keymap::REPLY_MARK);
            let quote = km.label(&keymap::REPLY_QUOTE);
            let cancel = km.label(&keymap::REPLY_CANCEL);
            let (a, b) = if self.core.selecting() {
                (
                    format!("Shift+←→ word · Shift+↑↓ unit · {mark} mark"),
                    format!("{quote} quote · {cancel} drop selection · Ctrl+G close"),
                )
            } else {
                (
                    "↑↓ jk unit · ←→ hl word · Shift+move select · gg G { } ^D ^U ^N ^P ^F ^B".to_string(),
                    format!(
                        "{mark} mark · {} clear · {quote} quote · [ ] Tab reply (3[ jumps) · {cancel} close",
                        km.label(&keymap::REPLY_CLEAR)
                    ),
                )
            };
            frame.footer.push(line::styled(&a, |_| dim()));
            frame.footer.push(line::styled(&b, |_| dim()));
        }
        let h = frame.body_rows(max_rows, 1);
        let w = width.saturating_sub(GUTTER).max(1);
        let units = self.core.units();
        let cu = self.core.current_unit();
        let cw = self.core.current_word();
        let mut cr = 0;
        let mut current_rows = (0, 0);
        let mut all: Vec<Line> = Vec::new();
        let mut unit_starts = Vec::with_capacity(units.len());
        let mut prev_block = None;
        for (u, unit) in units.iter().enumerate() {
            let block = unit.block;
            if prev_block.is_some_and(|b| b != block) {
                all.push(Vec::new());
            }
            prev_block = Some(block);
            let (rows, words) = self.layout(u, w);
            let start = all.len();
            unit_starts.push(start);
            let gutter = if u == cu {
                current_rows = (start, start + rows.len());
                cr = start + words.iter().find(|&&(k, _)| k == cw).map_or(0, |&(_, row)| row);
                span("❯ ", accent())
            } else if (0..unit.words.len()).any(|k| self.core.marked(u, k)) {
                span("▌ ", accent())
            } else if (0..unit.words.len()).any(|k| self.core.selected(u, k)) {
                span("┃ ", dim())
            } else {
                span("  ", ContentStyle::default())
            };
            for mut row in rows {
                row.insert(0, gutter.clone());
                all.push(row);
            }
        }

        let total = all.len();
        let (s, e) = current_rows;
        // A unit that fits the window is kept whole; a taller one keeps its cursor row.
        let (lo, hi) = if e - s <= h { (s, e) } else { (cr, cr + 1) };
        let layout = &mut self.layouts[at];
        if lo < layout.top {
            layout.top = lo;
        }
        if hi > layout.top + h {
            layout.top = hi - h;
        }
        layout.top = layout.top.min(total.saturating_sub(h));
        layout.body_h = h;
        layout.unit_starts = unit_starts;

        let header = frame.header.len();
        let end = (layout.top + h).min(total);
        let body = all[layout.top..end].to_vec();
        let cursor_row = if cr >= layout.top && cr < layout.top + h { header + cr - layout.top } else { header };
        (frame.finish(body, width), (cursor_row, 0))
    }
}

/// A full-width rule, with the title set into its left end.
pub(crate) fn rule(title: Option<&str>, width: usize) -> Line {
    let edge = theme::get().fg(Role::Line);
    let Some(t) = title else { return vec![span("─".repeat(width), edge)] };
    let used = 4 + UnicodeWidthStr::width(t);
    vec![
        span("── ", edge),
        span(t.to_string(), accent()),
        span(format!(" {}", "─".repeat(width.saturating_sub(used))), edge),
    ]
}

/// A styled word or gap, before wrapping.
struct Piece {
    text: String,
    style: ContentStyle,
    word: Option<usize>,
    /// A space between words: it is dropped where a row breaks.
    gap: bool,
}

struct Wrap<'a> {
    cont: &'a str,
    cont_w: usize,
    rows: Vec<Line>,
    cur: Line,
    /// Width of the current row, and of its prefix.
    cw: usize,
    pw: usize,
    /// `(word within the unit, row within the unit)` of each word placed.
    words: Vec<(usize, usize)>,
}

impl Wrap<'_> {
    fn newline(&mut self) {
        let next = vec![span(self.cont, dim())];
        self.rows.push(std::mem::replace(&mut self.cur, next));
        self.cw = self.cont_w;
        self.pw = self.cont_w;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::line::line_text;
    use crossterm::event::{KeyCode, KeyModifiers};
    use mu_front::reply::{parse, split_sentences};
    use mu_testutil::key;

    fn press(p: &mut ReplyPicker, c: KeyCode) -> ReplyResult {
        p.on_key(key(c), &Keymap::defaults())
    }

    fn shift(p: &mut ReplyPicker, c: KeyCode) -> ReplyResult {
        p.on_key(KeyEvent::new(c, KeyModifiers::SHIFT), &Keymap::defaults())
    }

    fn picker(md: &str) -> ReplyPicker {
        ReplyPicker::open(&[md.to_string()]).expect("has units")
    }

    struct View<'a> {
        core: &'a Picker,
        cur: usize,
        word_mode: bool,
        marks: Vec<(usize, usize)>,
    }

    impl View<'_> {
        fn span(&self, unit: usize) -> (usize, usize) {
            let start: usize = self.core.units()[..unit].iter().map(|u| u.words.len()).sum();
            (start, start + self.core.units()[unit].words.len())
        }

        fn words(&self) -> usize {
            self.core.units().iter().map(|u| u.words.len()).sum()
        }

        fn sel(&self) -> Option<(usize, usize)> {
            ranges(self.core, Picker::selected).into_iter().next()
        }
    }

    fn ranges(core: &Picker, contains: fn(&Picker, usize, usize) -> bool) -> Vec<(usize, usize)> {
        let mut out: Vec<(usize, usize)> = Vec::new();
        let mut g = 0;
        for (u, unit) in core.units().iter().enumerate() {
            for k in 0..unit.words.len() {
                if contains(core, u, k) {
                    match out.last_mut() {
                        Some(last) if g == last.1 => last.1 += 1,
                        _ => out.push((g, g + 1)),
                    }
                }
                g += 1;
            }
        }
        out
    }

    fn view(p: &ReplyPicker) -> View<'_> {
        let core = &p.core;
        let mut view = View { core, cur: 0, word_mode: core.word_mode(), marks: ranges(core, Picker::marked) };
        view.cur = view.span(core.current_unit()).0 + core.current_word();
        view
    }

    const ALPHA: &str = "Alpha one. Beta two.\n\nGamma three.";

    #[test]
    fn sentence_splitting_is_conservative() {
        let cases: &[(&str, &[&str])] = &[
            ("Use e.g. this and i.e. that. Done.", &["Use e.g. this and i.e. that.", "Done."]),
            ("Ask vs. the rest. Next one.", &["Ask vs. the rest.", "Next one."]),
            ("Mr. Smith arrived. He sat.", &["Mr. Smith arrived.", "He sat."]),
            ("The value is 78.97% today. Then 78.97 more.", &["The value is 78.97% today.", "Then 78.97 more."]),
            ("Edit src/tui/x.rs. Then run it.", &["Edit src/tui/x.rs. Then run it."]),
            ("Open https://example.com. Then read.", &["Open https://example.com. Then read."]),
            ("Bump to v1.2. Next release is later.", &["Bump to v1.2. Next release is later."]),
            ("It works! Really? Yes. Done", &["It works!", "Really?", "Yes.", "Done"]),
            ("He said \"stop.\" Then left.", &["He said \"stop.\"", "Then left."]),
            ("Done. the next is lower.", &["Done. the next is lower."]),
            ("Costs 3. Then 4.", &["Costs 3. Then 4."]),
            ("J. Smith wrote it. Yes.", &["J. Smith wrote it.", "Yes."]),
            ("Wait... really? Yes.", &["Wait... really?", "Yes."]),
            ("Run `a. B` now. Ok.", &["Run `a. B` now.", "Ok."]),
            ("A list: first item (see docs.) Second.", &["A list: first item (see docs.)", "Second."]),
            ("No terminator here", &["No terminator here"]),
            ("It ran. 2 tests failed.", &["It ran.", "2 tests failed."]),
        ];
        for (s, want) in cases {
            assert_eq!(split_sentences(s), *want, "{s}");
        }
    }

    #[test]
    fn units_cover_lists_headings_tables_and_code() {
        let md = "Intro sentence. Second *one*.\n\n- First item\n  - nested **bold** item\n- Second `code.` item\n\n1. one\n2. [two](http://x.y)\n\n## Heading *here*\n\n| a | b |\n|---|---|\n| 1 | [link](http://x.y) |\n\n```rust\nfn main() {\n\n    let x = 1;\n}\n```\n";
        let got: Vec<(String, Kind, String, String)> =
            parse(md).into_iter().map(|u| (u.text, u.kind, u.lead, u.cont)).collect();
        let s = |a: &str, k, l: &str, c: &str| (a.to_string(), k, l.to_string(), c.to_string());
        assert_eq!(
            got,
            vec![
                s("Intro sentence.", Kind::Para, "", ""),
                s("Second one.", Kind::Para, "", ""),
                s("First item", Kind::Item, "• ", "  "),
                s("nested bold item", Kind::Item, "  • ", "    "),
                s("Second `code.` item", Kind::Item, "• ", "  "),
                s("one", Kind::Item, "1. ", "   "),
                s("two", Kind::Item, "2. ", "   "),
                s("Heading here", Kind::Heading, "", ""),
                s("a · b", Kind::Row, "", ""),
                s("1 · link", Kind::Row, "", ""),
                s("fn main() {", Kind::Code, "", ""),
                s("    let x = 1;", Kind::Code, "", ""),
                s("}", Kind::Code, "", ""),
            ]
        );
    }

    #[test]
    fn long_items_split_into_sentences_and_short_ones_do_not() {
        let long = "This list item goes on for quite a while so that it passes the length limit for splitting. \
                    It has a second sentence that carries on for a good while longer than the first one did.";
        let units = parse(&format!("- {long}\n- Short one. Two sentences.\n"));
        let got: Vec<&str> = units.iter().map(|u| u.lead.as_str()).collect();
        assert_eq!(got.len(), 3, "{got:?}");
        assert_eq!(got[0], "• ");
        assert_eq!(got[1], "  ", "a long item's second sentence hangs under the bullet");
        assert_eq!(units[2].text, "Short one. Two sentences.");
    }

    #[test]
    fn adjacent_marks_merge_into_one_quote() {
        let mut p = picker(ALPHA);
        press(&mut p, KeyCode::Char(' '));
        press(&mut p, KeyCode::Down);
        press(&mut p, KeyCode::Char(' '));
        assert_eq!(view(&p).marks, [(0, 4)]);
        assert_eq!(press(&mut p, KeyCode::Enter), ReplyResult::Quote(vec!["> Alpha one. Beta two.".into()]));
    }

    #[test]
    fn marks_quote_in_document_order_each_as_a_blockquote() {
        let mut p = picker(ALPHA);
        press(&mut p, KeyCode::Down);
        press(&mut p, KeyCode::Down);
        press(&mut p, KeyCode::Char(' '));
        press(&mut p, KeyCode::Up);
        press(&mut p, KeyCode::Up);
        press(&mut p, KeyCode::Char(' '));
        assert_eq!(
            press(&mut p, KeyCode::Enter),
            ReplyResult::Quote(vec!["> Alpha one.".into(), "> Gamma three.".into()])
        );
    }

    #[test]
    fn a_selection_across_blocks_quotes_each_line_with_its_own_prefix() {
        let mut p = picker(ALPHA);
        press(&mut p, KeyCode::Down);
        press(&mut p, KeyCode::Char(' '));
        press(&mut p, KeyCode::Down);
        press(&mut p, KeyCode::Char(' '));
        assert_eq!(
            press(&mut p, KeyCode::Enter),
            ReplyResult::Quote(vec!["> Beta two.\n>\n> Gamma three.".into()]),
            "a blank quoted line keeps the paragraphs apart"
        );
    }

    #[test]
    fn enter_without_marks_quotes_the_current_unit() {
        let mut p = picker(ALPHA);
        press(&mut p, KeyCode::Down);
        assert_eq!(press(&mut p, KeyCode::Enter), ReplyResult::Quote(vec!["> Beta two.".into()]));
    }

    #[test]
    fn space_toggles_a_unit_mark_and_c_clears_all() {
        let mut p = picker(ALPHA);
        press(&mut p, KeyCode::Char(' '));
        assert_eq!(view(&p).marks, [(0, 2)]);
        press(&mut p, KeyCode::Char(' '));
        assert!(view(&p).marks.is_empty());
        press(&mut p, KeyCode::Char(' '));
        press(&mut p, KeyCode::Down);
        press(&mut p, KeyCode::Char(' '));
        press(&mut p, KeyCode::Char('c'));
        assert!(view(&p).marks.is_empty());
    }

    #[test]
    fn space_on_a_partly_marked_unit_completes_it_and_a_second_space_clears_it() {
        let mut p = picker("One two three.");
        press(&mut p, KeyCode::Right);
        press(&mut p, KeyCode::Right);
        shift(&mut p, KeyCode::Right);
        press(&mut p, KeyCode::Char(' '));
        assert_eq!(view(&p).marks, [(1, 3)], "a word mark from the selection");
        press(&mut p, KeyCode::Left);
        press(&mut p, KeyCode::Char(' '));
        assert_eq!(view(&p).marks, [(0, 3)]);
        press(&mut p, KeyCode::Char(' '));
        assert!(view(&p).marks.is_empty());
    }

    #[test]
    fn shift_left_and_right_grow_and_shrink_the_selection_by_word() {
        let mut p = picker(ALPHA);
        shift(&mut p, KeyCode::Right);
        assert_eq!(view(&p).sel(), Some((0, 2)));
        shift(&mut p, KeyCode::Right);
        assert_eq!(view(&p).sel(), Some((0, 3)), "a word past the unit joins the next one");
        shift(&mut p, KeyCode::Left);
        assert_eq!(view(&p).sel(), Some((0, 2)));
        shift(&mut p, KeyCode::Left);
        shift(&mut p, KeyCode::Left);
        assert_eq!(view(&p).sel(), Some((0, 1)), "never shrinks below one word");
    }

    #[test]
    fn selecting_backwards_works_and_a_plain_arrow_drops_the_selection() {
        let mut p = picker(ALPHA);
        press(&mut p, KeyCode::Right);
        press(&mut p, KeyCode::Right);
        press(&mut p, KeyCode::Right);
        shift(&mut p, KeyCode::Left);
        assert_eq!(view(&p).sel(), Some((1, 3)));
        press(&mut p, KeyCode::Left);
        assert!(view(&p).sel().is_none() && view(&p).marks.is_empty());
    }

    #[test]
    fn a_selection_crossing_units_quotes_the_words() {
        let mut p = picker(ALPHA);
        press(&mut p, KeyCode::Right);
        press(&mut p, KeyCode::Right);
        shift(&mut p, KeyCode::Right);
        assert_eq!(press(&mut p, KeyCode::Enter), ReplyResult::Quote(vec!["> one. Beta".into()]));
    }

    #[test]
    fn shift_up_and_down_go_to_the_unit_edge_then_by_whole_units() {
        let mut p = picker(ALPHA);
        shift(&mut p, KeyCode::Down);
        assert_eq!(view(&p).sel(), Some((0, 2)));
        shift(&mut p, KeyCode::Down);
        assert_eq!(view(&p).sel(), Some((0, 4)));
        shift(&mut p, KeyCode::Up);
        assert_eq!(view(&p).sel(), Some((0, 3)));
        shift(&mut p, KeyCode::Up);
        assert_eq!(view(&p).sel(), Some((0, 1)));
    }

    #[test]
    fn esc_drops_the_selection_without_marking_and_esc_again_closes() {
        let mut p = picker(ALPHA);
        shift(&mut p, KeyCode::Right);
        assert_eq!(press(&mut p, KeyCode::Esc), ReplyResult::Pending);
        assert!(view(&p).sel().is_none() && view(&p).marks.is_empty());
        assert_eq!(press(&mut p, KeyCode::Esc), ReplyResult::Close);
    }

    #[test]
    fn enter_quotes_the_selection_together_with_the_marks() {
        let mut p = picker(ALPHA);
        press(&mut p, KeyCode::Down);
        press(&mut p, KeyCode::Down);
        press(&mut p, KeyCode::Char(' '));
        press(&mut p, KeyCode::Up);
        press(&mut p, KeyCode::Up);
        shift(&mut p, KeyCode::Down);
        assert_eq!(
            press(&mut p, KeyCode::Enter),
            ReplyResult::Quote(vec!["> Alpha one.".into(), "> Gamma three.".into()])
        );
    }

    #[test]
    fn list_items_keep_their_markers_and_stay_on_separate_lines() {
        let mut p = picker("Intro here.\n\n- first item\n- second item\n\nOutro.");
        press(&mut p, KeyCode::Char('G'));
        for _ in 0..4 {
            shift(&mut p, KeyCode::Up);
        }
        assert_eq!(
            press(&mut p, KeyCode::Enter),
            ReplyResult::Quote(vec!["> Intro here.\n>\n> - first item\n> - second item\n>\n> Outro.".into()])
        );
    }

    #[test]
    fn code_lines_are_fenced_inside_the_quote() {
        let mut p = picker("Run:\n\n```sh\nls -l\ncd x\n```\n");
        shift(&mut p, KeyCode::Down);
        shift(&mut p, KeyCode::Down);
        shift(&mut p, KeyCode::Down);
        assert_eq!(
            press(&mut p, KeyCode::Enter),
            ReplyResult::Quote(vec!["> Run:\n>\n> ```\n> ls -l\n> cd x\n> ```".into()])
        );
    }

    #[test]
    fn the_window_keeps_the_current_unit_visible_at_tiny_heights() {
        let md: String = (1..=10).map(|k| format!("Para {k} sentence.\n\n")).collect();
        let mut p = picker(&md);
        for _ in 0..7 {
            press(&mut p, KeyCode::Down);
        }
        for h in 1..=12 {
            let (lines, cur) = p.render(40, h, &Keymap::defaults());
            let t: Vec<String> = lines.iter().map(line_text).collect();
            assert!(lines.len() <= h, "h={h}: {t:?}");
            assert!(t.iter().any(|l| l.starts_with("❯ ") && l.contains("Para 8")), "h={h}: {t:?}");
            assert!(cur.0 < h, "h={h}: {cur:?}");
        }
    }

    #[test]
    fn a_unit_taller_than_the_window_keeps_the_cursor_row() {
        let md = vec!["word"; 60].join(" ");
        let mut p = picker(&md);
        for _ in 0..30 {
            press(&mut p, KeyCode::Right);
        }
        let (lines, cur) = p.render(20, 4, &Keymap::defaults());
        assert!(lines.len() <= 4);
        assert!(cur.0 < 4, "{cur:?}");
        assert!(lines.iter().any(|l| line_text(l).starts_with("❯ ")));
    }

    #[test]
    fn wide_characters_wrap_within_the_width() {
        let md = "日本語の文章です。次の文章です。最後の文です。";
        let mut p = picker(md);
        let (lines, _) = p.render(12, 12, &Keymap::defaults());
        assert!(
            lines.iter().all(|l| line::line_width(l) <= 12),
            "{:?}",
            lines.iter().map(line_text).collect::<Vec<_>>()
        );
        assert!(lines.iter().any(|l| line_text(l).contains("日本語")));
    }

    #[test]
    fn opens_on_the_newest_reply_with_text_or_not_at_all() {
        assert!(ReplyPicker::open(&[]).is_none());
        assert!(ReplyPicker::open(&["```\n```".into(), "   ".into()]).is_none());
        let p = ReplyPicker::open(&["first one.".into(), "second one.".into(), String::new()]).unwrap();
        assert_eq!(p.core.index(), 1);
        assert_eq!(p.core.units()[0].text, "second one.");
    }

    #[test]
    fn brackets_switch_replies_and_keep_each_replies_marks() {
        let mut p = ReplyPicker::open(&["first one.".into(), "second one. more.".into()]).unwrap();
        press(&mut p, KeyCode::Char(' '));
        assert_eq!(press(&mut p, KeyCode::Char('[')), ReplyResult::Pending);
        assert_eq!(p.core.index(), 0);
        let (lines, _) = p.render(60, 10, &Keymap::defaults());
        assert!(line_text(&lines[0]).starts_with("── reply 1/2 · 0 marked"), "{:?}", line_text(&lines[0]));
        press(&mut p, KeyCode::Char('['));
        assert_eq!(p.core.index(), 0, "stops at the oldest");
        press(&mut p, KeyCode::Char(']'));
        press(&mut p, KeyCode::Char(']'));
        assert_eq!(p.core.index(), 1, "stops at the newest");
        let (lines, _) = p.render(60, 10, &Keymap::defaults());
        assert!(line_text(&lines[0]).starts_with("── reply 2/2 · 1 marked"), "{:?}", line_text(&lines[0]));
        assert!(lines.iter().any(|l| line_text(l).contains("Enter quote")));
    }

    #[test]
    fn rebinding_moves_keys_and_frees_the_old_ones() {
        let km = Keymap::with_overrides(&[
            ("reply", "down", &["f5"]),
            ("reply", "next_reply", &["f6"]),
            ("reply", "quote", &["f7"]),
        ]);
        let press = |p: &mut ReplyPicker, c: KeyCode| p.on_key(key(c), &km);
        let mut p = picker(ALPHA);
        press(&mut p, KeyCode::F(5));
        assert_eq!(at_unit(&p), 1);
        press(&mut p, KeyCode::Char('j'));
        press(&mut p, KeyCode::Down);
        assert_eq!(at_unit(&p), 1, "the old chords are free");
        assert_eq!(press(&mut p, KeyCode::Enter), ReplyResult::Pending);
        assert!(matches!(press(&mut p, KeyCode::F(7)), ReplyResult::Quote(_)));
        let mut p = five();
        press(&mut p, KeyCode::Char('['));
        press(&mut p, KeyCode::Tab);
        assert_eq!(p.core.index(), 3, "Tab no longer switches");
        press(&mut p, KeyCode::F(6));
        assert_eq!(p.core.index(), 4);
        let (lines, _) = p.render(80, 10, &km);
        assert!(lines.iter().any(|l| line_text(l).contains("F7 quote")));
    }

    fn five() -> ReplyPicker {
        let r: Vec<String> = (1..=5).map(|i| format!("reply number {i}.")).collect();
        ReplyPicker::open(&r).unwrap()
    }

    #[test]
    fn tab_and_shift_tab_switch_replies() {
        let mut p = five();
        assert_eq!(p.core.index(), 4);
        press(&mut p, KeyCode::BackTab);
        assert_eq!(p.core.index(), 3);
        shift(&mut p, KeyCode::Tab);
        assert_eq!(p.core.index(), 2);
        press(&mut p, KeyCode::Tab);
        assert_eq!(p.core.index(), 3);
    }

    #[test]
    fn a_count_jumps_that_many_replies_and_clamps() {
        let mut p = five();
        press(&mut p, KeyCode::Char('3'));
        press(&mut p, KeyCode::Char('['));
        assert_eq!(p.core.index(), 1);
        press(&mut p, KeyCode::Char('9'));
        press(&mut p, KeyCode::Char('['));
        assert_eq!(p.core.index(), 0, "stops at the oldest");
        press(&mut p, KeyCode::Char('2'));
        press(&mut p, KeyCode::Char(']'));
        assert_eq!(p.core.index(), 2);
        assert_eq!(press(&mut p, KeyCode::Esc), ReplyResult::Close, "the count is spent");
    }

    #[test]
    fn altgr_brackets_switch_replies_but_ctrl_or_alt_alone_do_not() {
        let mut p = five();
        let both = KeyModifiers::CONTROL | KeyModifiers::ALT;
        let km = Keymap::defaults();
        p.on_key(KeyEvent::new(KeyCode::Char('['), both), &km);
        assert_eq!(p.core.index(), 3);
        p.on_key(KeyEvent::new(KeyCode::Char('['), KeyModifiers::ALT), &km);
        p.on_key(KeyEvent::new(KeyCode::Char('['), KeyModifiers::CONTROL), &km);
        assert_eq!(p.core.index(), 3);
    }

    #[test]
    fn the_title_names_the_switch_keys_only_with_several_replies() {
        let km = Keymap::defaults();
        let (lines, _) = five().render(80, 10, &km);
        assert!(line_text(&lines[0]).contains("[ ] Tab replies"), "{:?}", line_text(&lines[0]));
        let (lines, _) = picker(ALPHA).render(80, 10, &km);
        assert!(!line_text(&lines[0]).contains("Tab"), "{:?}", line_text(&lines[0]));
    }

    fn many() -> ReplyPicker {
        picker("One. Two. Three.\n\nFour. Five.\n\nSix. Seven.")
    }

    fn ctrl(p: &mut ReplyPicker, c: char) -> ReplyResult {
        p.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL), &Keymap::defaults())
    }

    fn alt(p: &mut ReplyPicker, c: char) -> ReplyResult {
        p.on_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT), &Keymap::defaults())
    }

    fn ch(p: &mut ReplyPicker, c: char) -> ReplyResult {
        press(p, KeyCode::Char(c))
    }

    fn at_unit(p: &ReplyPicker) -> usize {
        p.core.current_unit()
    }

    #[test]
    fn emacs_keys_move_by_unit_word_and_edge() {
        let mut p = many();
        ctrl(&mut p, 'n');
        ctrl(&mut p, 'n');
        assert_eq!(at_unit(&p), 2);
        ctrl(&mut p, 'p');
        assert_eq!(at_unit(&p), 1);
        ctrl(&mut p, 'f');
        assert!(view(&p).word_mode && view(&p).cur == view(&p).span(1).0, "the first one reveals the word");
        ctrl(&mut p, 'f');
        assert_eq!(view(&p).cur, view(&p).span(1).0 + 1);
        alt(&mut p, 'b');
        assert_eq!(view(&p).cur, view(&p).span(1).0);
        ctrl(&mut p, 'e');
        assert_eq!(view(&p).cur, view(&p).span(1).1 - 1);
        ctrl(&mut p, 'a');
        assert_eq!(view(&p).cur, view(&p).span(1).0);
        alt(&mut p, '>');
        assert_eq!(view(&p).cur, view(&p).words() - 1);
        alt(&mut p, '<');
        assert_eq!(view(&p).cur, 0);
    }

    #[test]
    fn vim_keys_word_edge_top_bottom_and_blocks() {
        let mut p = many();
        ch(&mut p, 'w');
        ch(&mut p, 'w');
        assert_eq!(view(&p).cur, 1, "the first w reveals the word, the next moves");
        ch(&mut p, 'b');
        assert_eq!(view(&p).cur, 0);
        ch(&mut p, '$');
        assert_eq!(view(&p).cur, view(&p).span(0).1 - 1);
        ch(&mut p, '0');
        assert_eq!(view(&p).cur, 0);
        ch(&mut p, '}');
        assert_eq!(at_unit(&p), 3, "the next block starts at its first unit");
        ch(&mut p, '}');
        assert_eq!(at_unit(&p), 5);
        ch(&mut p, '{');
        assert_eq!(at_unit(&p), 3);
        ch(&mut p, 'G');
        assert_eq!(view(&p).cur, view(&p).words() - 1);
        ch(&mut p, 'g');
        assert_eq!(view(&p).cur, view(&p).words() - 1, "a single g waits for the second");
        ch(&mut p, 'g');
        assert_eq!(view(&p).cur, 0);
        ch(&mut p, 'g');
        ch(&mut p, 'j');
        assert_eq!(at_unit(&p), 1, "g then another key is not gg");
    }

    #[test]
    fn counts_repeat_a_motion_and_zero_without_a_count_is_the_unit_start() {
        let mut p = many();
        ch(&mut p, '3');
        ch(&mut p, 'j');
        assert_eq!(at_unit(&p), 3);
        ch(&mut p, '1');
        ch(&mut p, '0');
        ch(&mut p, 'k');
        assert_eq!(at_unit(&p), 0, "clamped at the top");
        ch(&mut p, '3');
        ch(&mut p, 'l');
        assert_eq!(view(&p).cur, 3, "a counted word move starts moving at once");
        ch(&mut p, '2');
        assert_eq!(press(&mut p, KeyCode::Esc), ReplyResult::Pending, "Esc drops a pending count first");
        ch(&mut p, 'j');
        assert_eq!(at_unit(&p), 4, "the dropped count does not apply");
    }

    #[test]
    fn q_and_ctrl_g_close_and_ctrl_g_drops_a_selection_first() {
        let mut p = many();
        shift(&mut p, KeyCode::Right);
        assert_eq!(ctrl(&mut p, 'g'), ReplyResult::Pending);
        assert!(view(&p).sel().is_none());
        assert_eq!(ctrl(&mut p, 'g'), ReplyResult::Close);
        assert_eq!(ch(&mut many(), 'q'), ReplyResult::Close);
    }

    #[test]
    fn half_and_full_pages_move_by_the_body_height() {
        let md: String = (1..=30).map(|k| format!("Para {k} sentence.\n\n")).collect();
        let mut p = picker(&md);
        p.render(40, 12, &Keymap::defaults());
        ctrl(&mut p, 'd');
        let half = at_unit(&p);
        assert!(half > 0, "{half}");
        ctrl(&mut p, 'u');
        assert_eq!(at_unit(&p), 0);
        ctrl(&mut p, 'v');
        assert!(at_unit(&p) > half);
        alt(&mut p, 'v');
        assert_eq!(at_unit(&p), 0);
    }

    #[test]
    fn the_window_gets_a_rule_above_and_below_and_uses_all_the_rows_it_is_given() {
        let md: String = (1..=40).map(|k| format!("Para {k} sentence.\n\n")).collect();
        let mut p = picker(&md);
        let (lines, _) = p.render(100, 30, &Keymap::defaults());
        let t: Vec<String> = lines.iter().map(line_text).collect();
        assert_eq!(t.len(), 30, "{t:?}");
        assert!(t[0].starts_with("── reply 1/1") && t[0].ends_with('─'), "{:?}", t[0]);
        assert!(t[27].chars().all(|c| c == '─'), "{:?}", t[27]);
        assert!(t[29].contains("Esc close"), "{t:?}");
    }
}
