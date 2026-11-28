use std::ops::{Deref, DerefMut};

use crate::keymap::Keymap;
use crate::term::input::key_of;
use crate::text::accent;
use crate::text::line::{self, Line, dim, span, styled};
use crate::text::markdown;
use crate::theme::{self, Role};
use crate::widgets::frame::Frame;
use crate::widgets::select::hint_text;
use crossterm::event::KeyEvent;
use crossterm::style::ContentStyle;
use mu_base::events::ReviewRequest;
use mu_front::review::{Focus, Review, Row};

pub use mu_front::host::models::Tier;
pub use mu_front::review::ReviewResult;

/// mu-front's `Review` with the document's wrapped rows, which the width decides.
pub struct DocReview {
    st: Review,
    lines: Vec<Line>,
    cache_w: usize,
}

impl Deref for DocReview {
    type Target = Review;
    fn deref(&self) -> &Review {
        &self.st
    }
}

impl DerefMut for DocReview {
    fn deref_mut(&mut self) -> &mut Review {
        &mut self.st
    }
}

impl DocReview {
    pub fn new(req: ReviewRequest, context: Option<(u64, u64)>, tiers: Vec<Tier>) -> Self {
        Self { st: Review::new(req, context, tiers), lines: Vec::new(), cache_w: 0 }
    }

    pub fn set_content(&mut self, content: String) {
        self.st.content = content;
        self.cache_w = 0;
    }

    pub fn on_key(&mut self, k: KeyEvent, km: &Keymap) -> ReviewResult {
        key_of(&k).map_or(ReviewResult::Pending, |k| self.st.on_key(k, km))
    }

    pub fn render(&mut self, width: usize, max_rows: usize, km: &Keymap) -> (Vec<Line>, (usize, usize)) {
        if self.cache_w != width {
            self.lines = markdown::render(&self.content, width).iter().flat_map(|l| line::wrap(l, width)).collect();
            self.cache_w = width;
        }
        let n = self.lines.len();
        self.st.body_len = n;
        let (footer, first_action, edit_cursor) = self.footer(width, km);
        let mut frame = Frame { header: vec![Vec::new()], footer };
        if let Some(note) = &self.note {
            frame.header.push(styled(note.clone(), |_| dim()));
        }
        self.st.body_h = n.max(1).min(frame.body_rows(max_rows, 3));
        self.st.scroll = self.scroll.min(n.saturating_sub(self.body_h));

        let pos = if n == 0 {
            " · (empty)".to_string()
        } else {
            let uri = self.uri.as_ref().map(|u| format!(" · {u}")).unwrap_or_default();
            format!("{uri} · {}–{}/{}", self.scroll + 1, (self.scroll + self.body_h).min(n), n)
        };
        frame.header[0] = vec![span(format!("{}: {}", self.header, self.title), accent()), span(pos, dim())];
        let body: Vec<Line> = self.lines.iter().skip(self.scroll).take(self.body_h).cloned().collect();
        let first_action = frame.header.len() + body.len() + first_action;
        let cur = match edit_cursor.filter(|_| self.editing) {
            Some((row, col)) => (frame.header.len() + body.len() + row, col),
            None => (first_action + self.sel, 0),
        };
        (frame.finish(body, width), cur)
    }

    /// The rows under the plan: a rule, the model slider, the actions and the key line. Also the row
    /// of the first action in them and, while feedback is typed, where the text cursor goes
    /// (measured as the row is built, so it cannot drift from what is drawn).
    fn footer(&self, width: usize, km: &Keymap) -> (Vec<Line>, usize, Option<(usize, usize)>) {
        let mut out: Vec<Line> = vec![styled("─".repeat(width), |_| dim())];
        if self.slider() {
            let accent = theme::get().fg(Role::Accent);
            let arrow = |on: bool| if on { accent } else { dim() };
            let last = self.tiers.len() - 1;
            out.push(line::truncate(
                &vec![
                    span("continue with  ", dim()),
                    span("◂", arrow(self.tier > 0)),
                    span(format!("  {}  ", self.tiers[self.tier].role), ContentStyle::default()),
                    span("▸", arrow(self.tier < last)),
                ],
                width,
            ));
            out.push(line::truncate(&styled(format!("  ↳ {}", self.tiers[self.tier].detail), |_| dim()), width));
        }
        let first_action = out.len();
        let mut edit_cursor: Option<(usize, usize)> = None;
        for (i, Row { label, off, .. }) in self.actions.iter().enumerate() {
            let selected = i == self.sel;
            let focused = selected && self.focus == Focus::Actions;
            let marker_style = if focused { theme::get().fg(Role::Accent) } else { dim() };
            let mut l: Line = vec![span(if selected { "❯ " } else { "  " }, marker_style)];
            if selected && self.editing {
                l.push(span(
                    format!("{label}: {}", self.text),
                    if focused { line::bold() } else { ContentStyle::default() },
                ));
                edit_cursor = Some((out.len(), line::line_width(&l).min(width.saturating_sub(1))));
                if self.text.is_empty() {
                    l.push(span("type feedback", dim()));
                }
            } else {
                let style = if *off {
                    dim()
                } else if focused {
                    line::bold()
                } else {
                    ContentStyle::default()
                };
                l.push(span(label.clone(), style));
            }
            let mut l = line::truncate(&l, width);
            if focused {
                l = line::fill(&l, width, theme::get().color(Role::Selected));
            }
            out.push(l);
        }
        out.push(styled(hint_text(&self.help(), km), |_| dim()));
        (out, first_action, edit_cursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyModifiers};
    use mu_base::events::{ActionChoice, ActionInput, ActionSpec};
    use mu_testutil::key;
    use std::path::PathBuf;

    const REFINE_LABEL: &str = "Refine plan";

    fn spec(id: &str, label: &str, input: ActionInput, keeps: bool, approves: bool) -> ActionSpec {
        ActionSpec { id: id.into(), label: label.into(), disabled: false, input, keeps_context: keeps, approves }
    }

    fn request(content: &str, stored: bool) -> ReviewRequest {
        let n = ActionInput::None;
        ReviewRequest {
            header: "Plan review".into(),
            title: "T".into(),
            uri: Some("local://t-plan.md".into()),
            file: Some(PathBuf::new()),
            content: content.into(),
            note: None,
            actions: vec![
                spec("execute", "Approve and execute", n, false, true),
                spec("compact", "Approve and compact context", n, false, true),
                spec("keep", "Approve and keep context", n, true, true),
                if stored {
                    spec("drop", "Drop plan", n, false, false)
                } else {
                    spec("park", "Park plan", n, false, false)
                },
                spec("refine", REFINE_LABEL, ActionInput::Required, false, false),
            ],
            default: 0,
            models: true,
            cancel_turn: !stored,
            cancel_notice: String::new(),
        }
    }

    fn review(content: &str, ctx: Option<(u64, u64)>, tiers: Vec<Tier>) -> DocReview {
        DocReview::new(request(content, false), ctx, tiers)
    }

    fn decided(r: ReviewResult) -> ActionChoice {
        match r {
            ReviewResult::Decided(c) => c,
            _ => panic!("not decided"),
        }
    }

    fn tiers() -> Vec<Tier> {
        ["smol", "default"]
            .iter()
            .map(|r| Tier { role: r.to_string(), detail: "d".into(), model: Some(format!("@{r}")) })
            .collect()
    }

    #[test]
    fn the_review_fits_the_rows_it_was_given() {
        let km = Keymap::defaults();
        let body = (0..80).map(|i| format!("line {i}\n")).collect::<String>();
        for (tiers, note) in [(vec![], false), (tiers(), false), (tiers(), true)] {
            let mut r = review(&body, None, tiers);
            r.note = note.then(|| "a note".to_string());
            for max in [14, 20, 40] {
                let (rows, cur) = r.render(60, max, &km);
                assert!(rows.len() <= max, "{} rows in {max}", rows.len());
                assert!(cur.0 < rows.len());
            }
        }
    }

    #[test]
    fn keep_label_and_disable() {
        let km = Keymap::defaults();
        let r = review("x", Some((42_000, 200_000)), vec![]);
        assert_eq!(r.actions[2].label, "Approve and keep context (~42K / 200K)");
        assert!(!r.actions[2].off);
        let mut r = review("x", Some((196_000, 200_000)), vec![]);
        assert!(r.actions[2].off);
        r.sel = 1;
        r.on_key(key(KeyCode::Down), &km);
        assert_eq!(r.sel, 3);
    }

    #[test]
    fn scroll_and_focus() {
        let km = Keymap::defaults();
        let body = (0..80).map(|i| format!("line {i}\n")).collect::<String>();
        let mut r = review(&body, None, vec![]);
        let (l, _) = r.render(60, 20, &km);
        assert!(l.len() <= 20);
        r.on_key(key(KeyCode::Tab), &km);
        assert_eq!(r.focus, Focus::Body);
        r.on_key(key(KeyCode::End), &km);
        assert_eq!(r.scroll, r.lines.len() - r.body_h);
        r.on_key(key(KeyCode::Down), &km);
        assert_eq!(r.focus, Focus::Actions);
        r.on_key(key(KeyCode::Up), &km);
        assert_eq!(r.focus, Focus::Body);
        assert!(r.render(60, 20, &km).0.len() <= 20);
    }

    #[test]
    fn refine_flow() {
        let km = Keymap::defaults();
        let mut r = review("x", None, vec![]);
        for _ in 0..4 {
            r.on_key(key(KeyCode::Down), &km);
        }
        r.on_key(key(KeyCode::Enter), &km);
        assert!(r.editing);
        r.on_key(key(KeyCode::Char('a')), &km);
        r.on_key(key(KeyCode::Char('b')), &km);
        assert!(matches!(r.on_key(key(KeyCode::Esc), &km), ReviewResult::Pending));
        assert!(!r.editing);
        r.on_key(key(KeyCode::Enter), &km);
        r.on_key(key(KeyCode::Char('x')), &km);
        let (rows, (row, col)) = r.render(60, 30, &km);
        let text = line::line_text(&rows[row]);
        assert!(text.starts_with(&format!("❯ {REFINE_LABEL}: x")), "{text:?}");
        assert_eq!(col, line::line_width(&vec![span(format!("❯ {REFINE_LABEL}: x"), ContentStyle::default())]));
        let c = decided(r.on_key(key(KeyCode::Enter), &km));
        assert_eq!((c.id.as_str(), c.text.as_deref()), ("refine", Some("x")));
    }

    #[test]
    fn labels_come_from_the_request() {
        let r = review("x", None, vec![]);
        let labels: Vec<&str> = r.actions.iter().map(|a| a.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Approve and execute",
                "Approve and compact context",
                "Approve and keep context",
                "Park plan",
                REFINE_LABEL
            ]
        );
    }

    #[test]
    fn enter_on_a_required_row_opens_the_text_line() {
        let km = Keymap::defaults();
        let mut r = review("x", None, vec![]);
        r.sel = 4;
        assert!(matches!(r.on_key(key(KeyCode::Enter), &km), ReviewResult::Pending));
        assert!(r.editing);
        assert!(matches!(r.on_key(key(KeyCode::Enter), &km), ReviewResult::Pending));
    }

    #[test]
    fn n_adds_a_note_on_an_optional_row() {
        let km = Keymap::defaults();
        let mut req = request("x", false);
        req.actions[0].input = ActionInput::Optional;
        let mut r = DocReview::new(req, None, vec![]);
        r.on_key(key(KeyCode::Char('n')), &km);
        assert!(r.editing);
        r.on_key(key(KeyCode::Char('h')), &km);
        r.on_key(key(KeyCode::Char('i')), &km);
        let c = decided(r.on_key(key(KeyCode::Enter), &km));
        assert_eq!((c.id.as_str(), c.text.as_deref()), ("execute", Some("hi")));
        let mut req = request("x", false);
        req.actions[0].input = ActionInput::Optional;
        let mut r = DocReview::new(req, None, vec![]);
        r.on_key(key(KeyCode::Char('n')), &km);
        assert_eq!(decided(r.on_key(key(KeyCode::Enter), &km)).text, None);
    }

    #[test]
    fn tier_model() {
        let km = Keymap::defaults();
        let mut r = review("x", None, tiers());
        let c = decided(r.on_key(key(KeyCode::Enter), &km));
        assert_eq!((c.id.as_str(), c.model.as_deref()), ("execute", Some("@default")));
        let mut r = review("x", None, tiers());
        r.on_key(key(KeyCode::Left), &km);
        assert_eq!(decided(r.on_key(key(KeyCode::Enter), &km)).model.as_deref(), Some("@smol"));
        let mut r = review("x", None, tiers().into_iter().take(1).collect());
        assert_eq!(decided(r.on_key(key(KeyCode::Enter), &km)).model, None);
    }

    #[test]
    fn park_and_drop_actions() {
        let km = Keymap::defaults();
        let live = review("x", None, vec![]);
        assert_eq!(live.actions[3].label, "Park plan");
        let mut r = review("x", None, tiers());
        for _ in 0..3 {
            r.on_key(key(KeyCode::Down), &km);
        }
        let c = decided(r.on_key(key(KeyCode::Enter), &km));
        assert_eq!((c.id.as_str(), c.model), ("park", None));
        let mut r = DocReview::new(request("x", true), None, vec![]);
        assert_eq!(r.actions[3].label, "Drop plan");
        for _ in 0..3 {
            r.on_key(key(KeyCode::Down), &km);
        }
        assert_eq!(decided(r.on_key(key(KeyCode::Enter), &km)).id, "drop");
    }

    #[test]
    fn rebinding_moves_the_keys_and_the_hints() {
        let esc = key(KeyCode::Esc);
        let f5 = key(KeyCode::F(5));
        let km = Keymap::defaults();
        assert!(matches!(review("x", None, vec![]).on_key(esc, &km), ReviewResult::Cancelled));
        let km = Keymap::with_overrides(&[("review", "cancel", &["f5"]), ("review", "select_next", &["ctrl+n"])]);
        let mut r = review("x", None, vec![]);
        assert!(matches!(r.on_key(esc, &km), ReviewResult::Pending));
        assert!(matches!(r.on_key(f5, &km), ReviewResult::Cancelled));
        r.on_key(key(KeyCode::Down), &km);
        assert_eq!(r.sel, 0);
        r.on_key(mu_testutil::key_mods(KeyCode::Char('n'), KeyModifiers::CONTROL), &km);
        assert_eq!(r.sel, 1);
        let (rows, _) = r.render(80, 30, &km);
        assert!(line::line_text(rows.last().unwrap()).ends_with("F5 cancel"));
    }

    #[test]
    fn note_is_the_second_row() {
        let km = Keymap::defaults();
        let mut req = request("x", true);
        req.note = Some("N".into());
        let mut r = DocReview::new(req, None, vec![]);
        let (rows, _) = r.render(60, 30, &km);
        assert_eq!(line::line_text(&rows[1]), "N");
    }
}
