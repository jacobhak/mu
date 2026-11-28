use crate::keymap::{self, Keymap, KeymapExt as _};
use crate::status::format_number;
use crate::text::accent;
use crate::text::line::{self, Line, dim, span, styled};
use crate::text::markdown;
use crate::theme::{self, Role};
use crate::widgets::frame::Frame;
use crate::widgets::select::clean_paste;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::style::ContentStyle;
use mu_base::events::{ActionChoice, ActionInput, ReviewRequest};
use std::path::PathBuf;

pub use mu_front::host::models::Tier;

pub enum ReviewResult {
    Pending,
    Cancelled,
    Copy,
    Edit,
    Decided(ActionChoice),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Focus {
    Body,
    Actions,
}

struct Row {
    id: String,
    label: String,
    off: bool,
    input: ActionInput,
    approves: bool,
}

pub struct DocReview {
    pub file: Option<PathBuf>,
    pub cancel_turn: bool,
    pub cancel_notice: String,
    header: String,
    title: String,
    uri: Option<String>,
    content: String,
    lines: Vec<Line>,
    cache_w: usize,
    scroll: usize,
    body_h: usize,
    focus: Focus,
    actions: Vec<Row>,
    note: Option<String>,
    sel: usize,
    models: bool,
    tiers: Vec<Tier>,
    tier: usize,
    editing: bool,
    text: String,
}

impl DocReview {
    pub fn new(req: ReviewRequest, context: Option<(u64, u64)>, tiers: Vec<Tier>) -> Self {
        let tier = tiers.iter().position(|t| t.role == "default").unwrap_or(0);
        let actions: Vec<Row> = req
            .actions
            .into_iter()
            .map(|a| {
                let (label, off) = match context.filter(|_| a.keeps_context) {
                    Some((t, w)) => {
                        (format!("{} (~{} / {})", a.label, format_number(t), format_number(w)), t * 100 > 95 * w)
                    }
                    None => (a.label, false),
                };
                Row { id: a.id, label, off: off || a.disabled, input: a.input, approves: a.approves }
            })
            .collect();
        let sel = if actions.get(req.default).is_some_and(|r| !r.off) {
            req.default
        } else {
            actions.iter().position(|r| !r.off).unwrap_or(0)
        };
        Self {
            file: req.file,
            cancel_turn: req.cancel_turn,
            cancel_notice: req.cancel_notice,
            header: req.header,
            title: req.title,
            uri: req.uri,
            content: req.content,
            lines: Vec::new(),
            cache_w: 0,
            scroll: 0,
            body_h: 10,
            focus: Focus::Actions,
            actions,
            note: req.note,
            sel,
            models: req.models,
            tiers,
            tier,
            editing: false,
            text: String::new(),
        }
    }

    pub fn content(&self) -> &str {
        &self.content
    }

    pub fn set_content(&mut self, content: String) {
        self.content = content;
        self.cache_w = 0;
    }

    pub fn on_paste(&mut self, s: &str) {
        if self.editing {
            self.text.push_str(&clean_paste(s));
        }
    }

    fn slider(&self) -> bool {
        self.models && self.tiers.len() > 1
    }

    fn model(&self) -> Option<String> {
        if self.slider() { self.tiers[self.tier].model.clone() } else { None }
    }

    fn choice(&self, text: Option<String>) -> ReviewResult {
        let row = &self.actions[self.sel];
        let model = if row.approves { self.model() } else { None };
        ReviewResult::Decided(ActionChoice { id: row.id.clone(), text, model })
    }

    fn selected_input(&self) -> Option<ActionInput> {
        self.actions.get(self.sel).map(|r| r.input)
    }

    fn max_scroll(&self) -> usize {
        self.lines.len().saturating_sub(self.body_h)
    }

    fn scroll_by(&mut self, d: isize) {
        self.scroll = self.scroll.saturating_add_signed(d).min(self.max_scroll());
    }

    fn enabled(&self, i: usize) -> bool {
        !self.actions[i].off
    }

    pub fn on_key(&mut self, k: KeyEvent, km: &Keymap) -> ReviewResult {
        if k.kind == KeyEventKind::Release {
            return ReviewResult::Pending;
        }
        let plain = !k.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        if self.editing {
            if km.hit_event(&keymap::REVIEW_FEEDBACK_BACK, &k) {
                self.editing = false;
                self.text.clear();
            } else if km.hit_event(&keymap::SUBMIT, &k) && self.selected_input() == Some(ActionInput::Optional) {
                let text = self.text.trim();
                let text = (!text.is_empty()).then(|| self.text.clone());
                return self.choice(text);
            } else if km.hit_event(&keymap::SUBMIT, &k) && !self.text.trim().is_empty() {
                return self.choice(Some(self.text.clone()));
            } else if km.hit_event(&keymap::BACKSPACE, &k) {
                self.text.pop();
            } else if km.hit_event(&keymap::REVIEW_CANCEL, &k) {
                return ReviewResult::Cancelled;
            } else if km.hit_event(&keymap::KILL_BOL, &k) {
                self.text.clear();
            } else if let KeyCode::Char(c) = k.code
                && plain
            {
                self.text.push(c);
            }
            return ReviewResult::Pending;
        }
        let page = self.body_h.saturating_sub(1).max(1) as isize;
        if km.hit_event(&keymap::REVIEW_CANCEL, &k) {
            return ReviewResult::Cancelled;
        } else if km.hit_event(&keymap::REVIEW_EDIT, &k) && self.file.is_some() {
            return ReviewResult::Edit;
        } else if km.hit_event(&keymap::REVIEW_COPY, &k) {
            return ReviewResult::Copy;
        } else if km.hit_event(&keymap::REVIEW_NOTE, &k)
            && self.focus == Focus::Actions
            && self.selected_input() == Some(ActionInput::Optional)
        {
            self.editing = true;
        } else if km.hit_event(&keymap::REVIEW_TOGGLE_FOCUS, &k) {
            self.focus = if self.focus == Focus::Body { Focus::Actions } else { Focus::Body };
        } else if km.hit_event(&keymap::REVIEW_PAGE_UP, &k) {
            self.scroll_by(-page);
        } else if km.hit_event(&keymap::REVIEW_PAGE_DOWN, &k) {
            self.scroll_by(page);
        } else if km.hit_event(&keymap::REVIEW_TOP, &k) {
            self.scroll = 0;
        } else if km.hit_event(&keymap::REVIEW_BOTTOM, &k) {
            self.scroll = self.max_scroll();
        } else if self.focus == Focus::Body {
            if km.hit_event(&keymap::REVIEW_SCROLL_UP, &k) {
                self.scroll_by(-1);
            } else if km.hit_event(&keymap::REVIEW_SCROLL_DOWN, &k) {
                if self.scroll >= self.max_scroll() {
                    self.focus = Focus::Actions;
                } else {
                    self.scroll_by(1);
                }
            } else if km.hit_event(&keymap::REVIEW_DOC_TOP, &k) {
                self.scroll = 0;
            } else if km.hit_event(&keymap::REVIEW_DOC_BOTTOM, &k) {
                self.scroll = self.max_scroll();
            } else if km.hit_event(&keymap::REVIEW_TO_ACTIONS, &k) {
                self.focus = Focus::Actions;
            }
        } else if km.hit_event(&keymap::REVIEW_SELECT_PREV, &k) {
            match (0..self.sel).rev().find(|&i| self.enabled(i)) {
                Some(i) => self.sel = i,
                None => self.focus = Focus::Body,
            }
        } else if km.hit_event(&keymap::REVIEW_SELECT_NEXT, &k) {
            if let Some(i) = (self.sel + 1..self.actions.len()).find(|&i| self.enabled(i)) {
                self.sel = i;
            }
        } else if km.hit_event(&keymap::REVIEW_TIER_PREV, &k)
            || (km.hit_event(&keymap::REVIEW_SLIDER_PREV, &k) && self.slider())
        {
            self.tier = self.tier.saturating_sub(1);
        } else if km.hit_event(&keymap::REVIEW_TIER_NEXT, &k) {
            self.tier = (self.tier + 1).min(self.tiers.len().saturating_sub(1));
        } else if km.hit_event(&keymap::REVIEW_SLIDER_NEXT, &k) && self.slider() {
            self.tier = (self.tier + 1).min(self.tiers.len() - 1);
        } else if km.hit_event(&keymap::REVIEW_CONFIRM, &k) {
            let Some(row) = self.actions.get(self.sel) else { return ReviewResult::Pending };
            if row.off {
                return ReviewResult::Pending;
            }
            if row.input == ActionInput::Required {
                self.editing = true;
                return ReviewResult::Pending;
            }
            return self.choice(None);
        }
        ReviewResult::Pending
    }

    pub fn render(&mut self, width: usize, max_rows: usize, km: &Keymap) -> (Vec<Line>, (usize, usize)) {
        if self.cache_w != width {
            self.lines = markdown::render(&self.content, width).iter().flat_map(|l| line::wrap(l, width)).collect();
            self.cache_w = width;
        }
        let n = self.lines.len();
        let (footer, first_action, edit_cursor) = self.footer(width, km);
        let mut frame = Frame { header: vec![Vec::new()], footer };
        if let Some(note) = &self.note {
            frame.header.push(styled(note.clone(), |_| dim()));
        }
        self.body_h = n.max(1).min(frame.body_rows(max_rows, 3));
        self.scroll = self.scroll.min(n.saturating_sub(self.body_h));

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
        let cancel = format!("{} cancel", km.label(&keymap::REVIEW_CANCEL));
        let copy = format!("{} copy", km.label(&keymap::REVIEW_COPY));
        let edit = format!("{} edit", km.label(&keymap::REVIEW_EDIT));
        let toggle = km.label(&keymap::REVIEW_TOGGLE_FOCUS);
        let help: Vec<String> = if self.editing {
            vec![
                format!("{} send", km.label(&keymap::SUBMIT)),
                format!("{} back", km.label(&keymap::REVIEW_FEEDBACK_BACK)),
            ]
        } else if self.focus == Focus::Body {
            let mut h = vec!["↑↓ scroll".to_string(), "PgUp/PgDn page".into(), "g/G ends".into(), copy];
            if self.file.is_some() {
                h.push(edit);
            }
            h.extend([format!("{toggle} actions"), cancel]);
            h
        } else {
            let mut h = vec!["↑↓ select".to_string(), format!("{} confirm", km.label(&keymap::REVIEW_CONFIRM))];
            if self.slider() {
                h.push("←→ model".into());
            }
            h.push(copy);
            if self.file.is_some() {
                h.push(edit);
            }
            h.push(format!("{toggle} document"));
            if self.selected_input() == Some(ActionInput::Optional) {
                h.push(format!("{} note", km.label(&keymap::REVIEW_NOTE)));
            }
            h.push(cancel);
            h
        };
        out.push(styled(help.join(" · "), |_| dim()));
        (out, first_action, edit_cursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_base::events::ActionSpec;
    use mu_testutil::key;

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
