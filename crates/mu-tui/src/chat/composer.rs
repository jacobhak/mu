//! Multi-line prompt buffer: the TUI's editor with mu-front's composer state (history, the `/`
//! menu, ghost text, pastes and images, the locks) beside it.

mod draw;
pub use draw::{render, render_hinted};

use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};

use crate::keymap::Keymap;
use crate::term::input::key_of;
use crate::widgets::complete::Entry;
use crate::widgets::editor::Editor;
#[cfg(test)]
use crossterm::event::{KeyCode, KeyModifiers};
use crossterm::event::{KeyEvent, KeyEventKind};
use mu_base::message::{Image, UserInput};
use mu_common::secret::Secret;
pub use mu_front::composer::Action;
use mu_front::composer::Composer as State;
use mu_front::keys::{Key, KeyCode as FrontCode};

pub struct Composer {
    buf: Editor,
    st: State,
}

impl Deref for Composer {
    type Target = State;
    fn deref(&self) -> &State {
        &self.st
    }
}

impl DerefMut for Composer {
    fn deref_mut(&mut self) -> &mut State {
        &mut self.st
    }
}

impl Composer {
    pub fn new(history_path: Option<PathBuf>) -> Self {
        Self { buf: Editor::default(), st: State::new(history_path) }
    }

    /// Records `cwd` with each prompt written to the history file.
    pub fn with_cwd(mut self, cwd: &Path) -> Self {
        self.st.set_cwd(cwd);
        self
    }

    pub fn set_closed(&mut self, on: bool) {
        self.st.set_closed(on, &mut self.buf);
    }

    pub fn set_masked(&mut self, on: bool) {
        self.st.set_masked(on, &mut self.buf);
    }

    pub fn secret_text(&self) -> Secret {
        self.st.secret_text(&self.buf)
    }

    pub fn take_secret(&mut self) -> Secret {
        self.st.take_secret(&mut self.buf)
    }

    pub fn on_key(&mut self, ev: KeyEvent, running: bool, commands: &[Entry], km: &Keymap) -> Action {
        if ev.kind == KeyEventKind::Release {
            return Action::None;
        }
        // A key no bind can name still ends the ghost text and a Tab's space, as any other key does.
        let key = key_of(&ev).unwrap_or(Key::plain(FrontCode::F(0)));
        self.st.on_key(&key, running, commands, &mut self.buf, km)
    }

    pub fn set_ghost(&mut self, text_for: &str, g: String) {
        self.st.set_ghost(text_for, g, &self.buf);
    }

    pub fn predict_query(&self) -> Option<String> {
        self.st.predict_query(&self.buf)
    }

    pub fn refresh(&mut self, commands: &[Entry]) {
        self.st.refresh(commands, &self.buf);
    }

    pub fn on_paste(&mut self, s: &str, commands: &[Entry]) -> Result<(), String> {
        self.st.on_paste(s, commands, &mut self.buf)
    }

    /// The editor as drawn: paste tokens replaced by their markers, the cursor column moved to match.
    fn shown(&self) -> Editor {
        let mut ed = self.buf.clone();
        let before: String = self.buf.cur().chars().take(self.buf.col).collect();
        ed.col = self.st.swap_tokens(&before, false).chars().count();
        ed.lines = self.buf.lines.iter().map(|l| self.st.swap_tokens(l, false)).collect();
        ed
    }

    /// Raw buffer text; paste markers are unexpanded.
    pub fn text(&self) -> String {
        self.st.text(&self.buf)
    }

    pub fn set_text(&mut self, s: &str) {
        self.st.set_text(s, &mut self.buf);
    }

    pub fn append_quotes(&mut self, quotes: &[String]) {
        self.st.append_quotes(quotes, &mut self.buf);
    }

    pub fn is_empty(&self) -> bool {
        self.st.is_empty(&self.buf)
    }

    #[cfg(test)]
    pub fn take_for_submit(&mut self) -> UserInput {
        self.st.take_for_submit(&mut self.buf)
    }

    pub fn attach_image(&mut self, img: Image) {
        self.st.attach_image(img, &mut self.buf);
    }

    pub fn restore(&mut self, items: Vec<UserInput>) -> Result<(), Vec<UserInput>> {
        self.st.restore(items, &mut self.buf)
    }
}

#[cfg(test)]
mod pinned;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::line::{self, plain};
    use mu_testutil::key_mods as key;

    fn km() -> Keymap {
        Keymap::defaults()
    }

    #[test]
    fn the_composer_stays_inside_the_terminal_for_long_wide_and_multiline_input() {
        let inputs = [
            String::new(),
            "a question".to_string(),
            "word ".repeat(60),
            "x".repeat(300),
            "日本語のとても長い質問です。".repeat(8),
            "first line\n\nthird line after a blank one\n".repeat(3),
        ];
        for w in crate::layout_check::WIDTHS {
            // Text one short of, exactly at and one past a full row: the cursor then takes its own row.
            let avail = w - super::draw::PAD - super::draw::PREFIX_W;
            let edge = [avail - 1, avail, avail + 1].map(|n| "x".repeat(n));
            for text in inputs.iter().chain(&edge) {
                let mut c = Composer::new(None);
                c.set_text(text);
                let (lines, cursor) = render(&c, w);
                crate::layout_check::assert_fits("the composer", &lines, w);
                crate::layout_check::assert_cursor_inside("the composer", &lines, cursor, w);
            }
        }
    }

    fn press(c: &mut Composer, code: KeyCode, mods: KeyModifiers) -> Action {
        c.on_key(key(code, mods), false, &[], &km())
    }

    fn ctrl(c: &mut Composer, ch: char) -> Action {
        press(c, KeyCode::Char(ch), KeyModifiers::CONTROL)
    }

    #[test]
    fn alt_j_opens_the_jobs_panel_and_plain_or_ctrl_j_do_not() {
        let mut c = Composer::new(None);
        assert_eq!(press(&mut c, KeyCode::Char('j'), KeyModifiers::ALT), Action::Jobs);
        assert_ne!(press(&mut c, KeyCode::Char('j'), KeyModifiers::CONTROL), Action::Jobs);
        assert_ne!(press(&mut c, KeyCode::Char('j'), KeyModifiers::NONE), Action::Jobs);
        assert_eq!(c.text(), "\nj", "Ctrl+J is still a newline");
    }

    #[test]
    fn alt_k_cancels_a_job_and_alt_down_moves_the_marker() {
        let mut c = Composer::new(None);
        assert_eq!(press(&mut c, KeyCode::Char('k'), KeyModifiers::ALT), Action::JobCancel);
        let alt_shift = KeyModifiers::ALT | KeyModifiers::SHIFT;
        assert_ne!(press(&mut c, KeyCode::Char('K'), alt_shift), Action::JobCancel, "no key cancels every job");
        assert_ne!(press(&mut c, KeyCode::Char('k'), alt_shift), Action::JobCancel);
        assert_eq!(press(&mut c, KeyCode::Down, KeyModifiers::ALT), Action::JobFocus(1));
        assert_eq!(press(&mut c, KeyCode::Up, KeyModifiers::ALT), Action::JobFocus(-1));
        assert_eq!(c.text(), "", "none of them type or move in the buffer");
    }

    fn type_str(c: &mut Composer, s: &str) {
        for ch in s.chars() {
            press(c, KeyCode::Char(ch), KeyModifiers::NONE);
        }
    }

    fn entry(name: &str, needs_arg: bool, args: &[&str]) -> Entry {
        Entry {
            name: name.into(),
            desc: format!("{name} desc"),
            needs_arg,
            args: args.iter().map(|s| s.to_string()).collect(),
            arg_descs: vec![],
            paths: false,
            sub: vec![],
        }
    }

    #[test]
    fn a_second_word_completes_from_what_the_first_allows() {
        use crate::widgets::complete::SubArgs;
        let mut remote = entry("remote", false, &["new", "stop"]);
        remote.sub = vec![
            SubArgs {
                arg: "stop".into(),
                items: vec!["abc1".into(), "abd2".into()],
                descs: vec!["far · fix it".into()],
            },
            SubArgs { arg: "new".into(), items: vec!["far".into()], descs: vec![] },
        ];
        let cmds = vec![remote];
        let press_cmds = |c: &mut Composer, code| c.on_key(key(code, KeyModifiers::NONE), false, &cmds, &km());
        let mut c = Composer::new(None);
        for ch in "/remote stop ab".chars() {
            press_cmds(&mut c, KeyCode::Char(ch));
        }
        press_cmds(&mut c, KeyCode::Down);
        press_cmds(&mut c, KeyCode::Tab);
        assert_eq!(c.text(), "/remote stop abd2 ", "Tab takes the second id");

        c.set_text("/remote new ");
        c.refresh(&cmds);
        assert_eq!(press_cmds(&mut c, KeyCode::Tab), Action::Redraw);
        assert_eq!(c.text(), "/remote new far ");

        c.set_text("/remote stop abd2 more");
        c.refresh(&cmds);
        assert!(c.menu.is_none(), "a third word has no menu");
        c.set_text("/remote notify ");
        c.refresh(&cmds);
        assert!(c.menu.is_none(), "a verb with nothing to offer has no menu");
    }

    fn cmds() -> Vec<Entry> {
        vec![
            entry("exit", false, &[]),
            entry("model", false, &[]),
            entry("rename", true, &[]),
            entry("thinking", false, &["off", "low", "medium", "high"]),
        ]
    }

    fn tab(c: &mut Composer) -> Action {
        c.on_key(key(KeyCode::Tab, KeyModifiers::NONE), false, &cmds(), &km())
    }

    fn pr(c: &mut Composer, code: KeyCode) -> Action {
        c.on_key(key(code, KeyModifiers::NONE), false, &cmds(), &km())
    }

    fn typ(c: &mut Composer, s: &str) {
        for ch in s.chars() {
            pr(c, KeyCode::Char(ch));
        }
    }

    #[test]
    fn a_path_argument_is_gone_into_with_tab_and_a_typed_directory_runs_with_enter() {
        let mut cd = entry("cd", false, &["a/", "a/b/", "a/c/", "z/"]);
        cd.paths = true;
        let cmds = vec![cd];
        let press_cmds = |c: &mut Composer, code| c.on_key(key(code, KeyModifiers::NONE), false, &cmds, &km());
        let mut c = Composer::new(None);
        for ch in "/cd z".chars() {
            press_cmds(&mut c, KeyCode::Char(ch));
        }
        press_cmds(&mut c, KeyCode::Tab);
        assert_eq!(c.text(), "/cd z/", "a directory takes no space, so the next name continues it");

        c.set_text("/cd a/");
        c.refresh(&cmds);
        assert_eq!(press_cmds(&mut c, KeyCode::Enter), Action::Submit("/cd a/".into()), "the typed directory runs");

        c.set_text("/cd a/");
        c.refresh(&cmds);
        press_cmds(&mut c, KeyCode::Down);
        assert_eq!(
            press_cmds(&mut c, KeyCode::Enter),
            Action::Submit("/cd a/b/".into()),
            "a selection moved by key is taken"
        );
    }

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mu-composer-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("history.jsonl")
    }

    #[test]
    fn word_kill_and_join_edits() {
        let mut c = Composer::new(None);
        type_str(&mut c, "foo bar baz");
        ctrl(&mut c, 'w');
        assert_eq!(c.text(), "foo bar ");
        ctrl(&mut c, 'w');
        assert_eq!(c.text(), "foo ");

        let mut c = Composer::new(None);
        type_str(&mut c, "x");
        press(&mut c, KeyCode::Enter, KeyModifiers::SHIFT);
        type_str(&mut c, "y");
        assert_eq!(c.text(), "x\ny");
        assert_eq!(press(&mut c, KeyCode::Enter, KeyModifiers::CONTROL), Action::Redraw, "Ctrl+Enter is a newline");
        assert_eq!(c.text(), "x\ny\n");
        press(&mut c, KeyCode::Backspace, KeyModifiers::NONE);
        press(&mut c, KeyCode::Backspace, KeyModifiers::NONE);
        press(&mut c, KeyCode::Backspace, KeyModifiers::NONE);
        assert_eq!(c.text(), "x");

        let mut c = Composer::new(None);
        c.set_text("ab\ncd");
        press(&mut c, KeyCode::Char('a'), KeyModifiers::CONTROL);
        ctrl(&mut c, 'k');
        assert_eq!(c.text(), "ab\n", "Ctrl+K at col 0 kills the line");

        let mut c = Composer::new(None);
        c.set_text("ab\ncd");
        for _ in 0..4 {
            press(&mut c, KeyCode::Left, KeyModifiers::NONE);
        }
        assert_eq!((c.buf.row, c.buf.col), (0, 1));
        ctrl(&mut c, 'k');
        assert_eq!(c.text(), "a\ncd", "Ctrl+K mid-line kills to end of line");
        ctrl(&mut c, 'k');
        assert_eq!(c.text(), "acd", "Ctrl+K at EOL joins the next line");

        let mut c = Composer::new(None);
        c.set_text("hello world");
        ctrl(&mut c, 'u');
        assert_eq!(c.text(), "", "Ctrl+U kills to line start");

        let mut c = Composer::new(None);
        c.set_text("one two");
        ctrl(&mut c, 'a');
        press(&mut c, KeyCode::Char('f'), KeyModifiers::ALT);
        type_str(&mut c, "X");
        assert_eq!(c.text(), "oneX two", "Alt+F stops at word end");
    }

    #[test]
    fn history_browse_restores_draft() {
        let path = temp_path("browse");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "\"first\"\n\"second\"\nnot json\n").unwrap();
        let mut c = Composer::new(Some(path));
        type_str(&mut c, "dra");
        press(&mut c, KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(c.text(), "second");
        press(&mut c, KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(c.text(), "first");
        press(&mut c, KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(c.text(), "first", "stops at oldest");
        press(&mut c, KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(c.text(), "second");
        press(&mut c, KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(c.text(), "dra", "past newest restores draft");
        press(&mut c, KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(c.text(), "dra");
    }

    #[test]
    fn edit_exits_history_browsing() {
        let mut c = Composer::new(None);
        c.history = vec!["old".into()];
        type_str(&mut c, "dr");
        press(&mut c, KeyCode::Up, KeyModifiers::NONE);
        type_str(&mut c, "!");
        assert_eq!(c.text(), "old!");
        press(&mut c, KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(c.text(), "old!", "Down is a cursor move, not history, once edited");
    }

    #[test]
    fn submit_appends_history_file_and_reloads() {
        let path = temp_path("submit");
        let mut c = Composer::new(Some(path.clone()));
        type_str(&mut c, "hello \"there\"");
        assert_eq!(press(&mut c, KeyCode::Enter, KeyModifiers::NONE), Action::Submit("hello \"there\"".into()));
        assert!(c.is_empty());
        let c2 = Composer::new(Some(path));
        assert_eq!(c2.history, vec!["hello \"there\"".to_owned()]);
    }

    #[test]
    fn secrets_stay_out_of_the_history() {
        let path = temp_path("private");
        let mut c = Composer::new(Some(path.clone()));
        for line in ["/mcp add h --url http://x/mcp -H \"Authorization: Bearer s3cret\"", "  /mcp   add"] {
            type_str(&mut c, line);
            assert!(matches!(press(&mut c, KeyCode::Enter, KeyModifiers::NONE), Action::Submit(_)));
        }
        c.set_private(true);
        type_str(&mut c, "Bearer s3cret");
        assert!(matches!(press(&mut c, KeyCode::Enter, KeyModifiers::NONE), Action::Submit(_)));
        c.set_private(false);
        for line in ["/mcp list", "/mcp remove h", "hello"] {
            type_str(&mut c, line);
            press(&mut c, KeyCode::Enter, KeyModifiers::NONE);
        }
        assert_eq!(c.history, ["/mcp list", "/mcp remove h", "hello"]);
        let file = std::fs::read_to_string(&path).unwrap();
        assert!(!file.contains("s3cret") && !file.contains("add"), "{file}");
        assert_eq!(Composer::new(Some(path)).history.len(), 3);
    }

    #[test]
    fn slash_menu() {
        let mut c = Composer::new(None);
        typ(&mut c, "/mo");
        assert_eq!(c.menu.as_ref().unwrap().items[0], "model");
        let (lines, _) = render(&c, 40);
        assert!(crate::text::line::line_text(&lines[lines.len() - 1]).contains("/model  model desc"));
        pr(&mut c, KeyCode::Down);
        assert_eq!(c.text(), "/mo");
        assert_eq!(pr(&mut c, KeyCode::Enter), Action::Submit("/model".into()));

        let mut c = Composer::new(None);
        typ(&mut c, "/ren");
        assert_eq!(pr(&mut c, KeyCode::Enter), Action::Redraw);
        assert_eq!(c.text(), "/rename ");

        let mut c = Composer::new(None);
        typ(&mut c, "/thinking h");
        tab(&mut c);
        assert_eq!(c.text(), "/thinking high ");
        assert!(c.menu.is_none());

        let mut c = Composer::new(None);
        typ(&mut c, "/thin");
        tab(&mut c);
        assert_eq!(c.text(), "/thinking ");
        assert_eq!(c.menu.as_ref().and_then(|m| m.arg.as_deref()), Some("thinking"));

        let mut c = Composer::new(None);
        typ(&mut c, "/thinking h");
        assert_eq!(pr(&mut c, KeyCode::Enter), Action::Submit("/thinking high".into()));

        let mut c = Composer::new(None);
        typ(&mut c, "/model");
        assert_eq!(pr(&mut c, KeyCode::Enter), Action::Submit("/model".into()), "exact name submits");

        let mut c = Composer::new(None);
        typ(&mut c, "/mo");
        assert_eq!(c.on_key(key(KeyCode::Esc, KeyModifiers::NONE), true, &cmds(), &km()), Action::Redraw);
        assert!(c.menu.is_none());
        c.on_key(key(KeyCode::Down, KeyModifiers::NONE), false, &cmds(), &km());
        assert!(c.menu.is_none(), "stays closed until an edit");
        typ(&mut c, "d");
        assert!(c.menu.is_some());

        let mut c = Composer::new(None);
        typ(&mut c, "hello");
        assert!(c.menu.is_none());
        assert_eq!(tab(&mut c), Action::None);
        assert_eq!(c.text(), "hello");
    }

    #[test]
    fn ghost_text() {
        let mut c = Composer::new(None);
        typ(&mut c, "fix the bu");
        c.set_ghost("fix the b", "ug".into());
        assert!(c.ghost.is_none(), "stale text_for is ignored");
        c.set_ghost("fix the bu", "g".into());
        typ(&mut c, "g");
        assert!(c.ghost.is_none());
        assert_eq!(c.text(), "fix the bug");

        c.set_text("fix the bu");
        c.set_ghost("fix the bu", "gfix".into());
        typ(&mut c, "g");
        assert_eq!(c.ghost.as_deref(), Some("fix"), "typing the ghost's first char projects it");
        typ(&mut c, "x");
        assert!(c.ghost.is_none());

        c.set_text("please com");
        c.set_ghost("please com", "mit".into());
        tab(&mut c);
        assert_eq!(c.text(), "please commit ");

        c.set_text("please com");
        c.set_ghost("please com", "mit".into());
        pr(&mut c, KeyCode::Right);
        assert_eq!(c.text(), "please commit");

        c.set_text("a b");
        c.set_ghost("a b", " c d".into());
        let (lines, _) = render(&c, 40);
        assert!(crate::text::line::line_text(&lines[1]).ends_with("a b c d"));
        tab(&mut c);
        assert_eq!(c.text(), "a b c d ");

        let mut c = Composer::new(None);
        c.history = vec!["old".into()];
        typ(&mut c, "x");
        c.set_ghost("x", "yz".into());
        pr(&mut c, KeyCode::Up);
        assert!(c.ghost.is_none());
        assert_eq!(c.predict_query(), None, "browsing history");
        let mut c = Composer::new(None);
        typ(&mut c, "hi");
        assert_eq!(c.predict_query().as_deref(), Some("hi"));
        c.set_text("/x");
        assert_eq!(c.predict_query(), None);
    }

    #[test]
    fn tab_completion_adds_a_space_that_punctuation_takes_back() {
        let ghost_tab = |text: &str, g: &str| {
            let mut c = Composer::new(None);
            c.set_text(text);
            c.set_ghost(text, g.into());
            tab(&mut c);
            c
        };
        let mut c = ghost_tab("please com", "mit");
        assert_eq!(c.text(), "please commit ");
        typ(&mut c, ",");
        assert_eq!(c.text(), "please commit,");
        typ(&mut c, " ok");
        assert_eq!(c.text(), "please commit, ok");

        let mut c = ghost_tab("please com", "mit");
        typ(&mut c, "x");
        assert_eq!(c.text(), "please commit x", "a letter keeps the space");
        typ(&mut c, ".");
        assert_eq!(c.text(), "please commit x.", "only the completion's space is magic");

        let mut c = ghost_tab("please com", "mit");
        typ(&mut c, " ");
        typ(&mut c, ".");
        assert_eq!(c.text(), "please commit  .", "a typed space is not taken back");

        let mut c = ghost_tab("please com", "mit");
        pr(&mut c, KeyCode::Left);
        pr(&mut c, KeyCode::Right);
        typ(&mut c, "!");
        assert_eq!(c.text(), "please commit !", "moving the cursor ends the magic");

        let mut c = ghost_tab("a b", " c ");
        assert_eq!(c.text(), "a b c ", "no second space when the ghost ends in one");
        typ(&mut c, ".");
        assert_eq!(c.text(), "a b c .");

        let mut c = ghost_tab("please com", "mit");
        assert_eq!(pr(&mut c, KeyCode::Enter), Action::Submit("please commit".into()));

        let mut c = Composer::new(None);
        c.set_text("please com");
        c.set_ghost("please com", "mit".into());
        pr(&mut c, KeyCode::Right);
        assert_eq!(c.text(), "please commit", "→ adds no space");

        let mut c = Composer::new(None);
        typ(&mut c, "/thin");
        tab(&mut c);
        typ(&mut c, "?");
        assert_eq!(c.text(), "/thinking?");
    }

    #[test]
    fn masked_input_draws_bullets_and_never_leaves_the_composer() {
        let mut c = Composer::new(None);
        c.set_masked(true);
        type_str(&mut c, "sk-secret");
        let (lines, _) = render(&c, 60);
        let drawn: String = lines.iter().map(crate::text::line::line_text).collect();
        assert!(drawn.contains(&"•".repeat(9)), "{drawn}");
        assert!(!drawn.contains("secret"), "{drawn}");
        assert_eq!(c.text(), "sk-secret", "the buffer keeps the text");
        assert_eq!(c.predict_query(), None, "nothing reaches the predict plugin");
        c.set_ghost("sk-secret", "x".into());
        assert!(!c.has_ghost());
        press(&mut c, KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(c.text(), "sk-secret", "no history browsing");
        assert_eq!(press(&mut c, KeyCode::Enter, KeyModifiers::NONE), Action::None, "submitting is the app's");
        assert_eq!(ctrl(&mut c, 'g'), Action::None, "no external editor");
        assert_eq!(press(&mut c, KeyCode::Esc, KeyModifiers::NONE), Action::Redraw);
        assert!(c.is_empty(), "Esc clears the secret");
        type_str(&mut c, "k2");
        assert_eq!(c.take_secret().expose(), "k2");
        assert!(c.is_empty());
    }

    #[test]
    fn paste_normalizes_and_marks_pasted_blocks() {
        let mut c = Composer::new(None);
        c.on_paste("a\r\nb\rc\td\u{7}e", &[]).unwrap();
        assert_eq!(c.text(), "[Paste #1, +2 lines]");
        assert_eq!(c.take_for_submit().text, "a\nb\nc   de");

        let mut c = Composer::new(None);
        let body: Vec<String> = (0..12).map(|i| format!("line {i}")).collect();
        let original = body.join("\n");
        c.on_paste(&original, &[]).unwrap();
        assert_eq!(c.text(), "[Paste #1, +11 lines]");
        assert_eq!(
            press(&mut c, KeyCode::Enter, KeyModifiers::NONE),
            Action::Submit(UserInput { pasted: std::iter::once(0..original.len()).collect(), ..original.into() }),
        );

        let mut c = Composer::new(None);
        c.on_paste(&"x".repeat(1500), &[]).unwrap();
        assert_eq!(c.text(), "[Paste #1, 1500 chars]");
        c.on_paste("tail", &[]).unwrap();
        assert_eq!(c.text(), "[Paste #1, 1500 chars]tail");
        // Two pastes get distinct numbers.
        c.on_paste(&"y".repeat(1500), &[]).unwrap();
        assert_eq!(c.text(), "[Paste #1, 1500 chars]tail[Paste #2, 1500 chars]");
    }

    #[test]
    fn a_paste_marker_is_one_unit_in_the_editor() {
        // One Backspace removes the whole marker and its content.
        let mut c = Composer::new(None);
        c.on_paste(&"z".repeat(1500), &[]).unwrap();
        press(&mut c, KeyCode::Backspace, KeyModifiers::NONE);
        assert_eq!(c.text(), "");
        assert_eq!(press(&mut c, KeyCode::Enter, KeyModifiers::NONE), Action::None);

        // The cursor steps over the marker in one key, and typing beside it keeps the content.
        let mut c = Composer::new(None);
        c.on_paste(&"z".repeat(1500), &[]).unwrap();
        press(&mut c, KeyCode::Left, KeyModifiers::NONE);
        type_str(&mut c, "a");
        press(&mut c, KeyCode::End, KeyModifiers::NONE);
        type_str(&mut c, "b");
        assert_eq!(c.text(), "a[Paste #1, 1500 chars]b");
        match press(&mut c, KeyCode::Enter, KeyModifiers::NONE) {
            Action::Submit(s) => assert_eq!(s.text, format!("a{}b", "z".repeat(1500))),
            other => panic!("unexpected {other:?}"),
        }

        // Marker text inside one paste is not expanded as another paste's marker.
        let mut c = Composer::new(None);
        c.on_paste(&"y".repeat(1500), &[]).unwrap();
        c.on_paste(&format!("[Paste #2, 1501 chars]{}", "x".repeat(1500)), &[]).unwrap();
        let inner = format!("[Paste #2, 1501 chars]{}", "x".repeat(1500));
        match press(&mut c, KeyCode::Enter, KeyModifiers::NONE) {
            Action::Submit(s) => assert_eq!(s.text, format!("{}{inner}", "y".repeat(1500))),
            other => panic!("unexpected {other:?}"),
        }

        // The cursor is drawn after the marker's displayed text; an edited-outside marker still expands.
        let mut c = Composer::new(None);
        c.on_paste(&"z".repeat(1500), &[]).unwrap();
        let (_, cur) = render(&c, 60);
        assert_eq!(cur.1, draw::PAD + draw::PREFIX_W + "[Paste #1, 1500 chars]".len());
        c.set_text("see [Paste #1, 1500 chars]");
        assert_eq!(c.take_for_submit().text, format!("see {}", "z".repeat(1500)));
    }

    #[test]
    fn soft_wrap_cursor_with_wide_chars() {
        let mut c = Composer::new(None);
        type_str(&mut c, "日本語日本");
        // width 11 => 6 cells of text per row after the 1-cell pad and 4-cell prompt.
        let (lines, cur) = render(&c, 11);
        let texts: Vec<String> = lines.iter().map(crate::text::line::line_text).collect();
        assert_eq!(texts, ["─".repeat(11), " μ ❯ 日本語".into(), "     日本".into()]);
        assert_eq!(cur, (2, 9));

        press(&mut c, KeyCode::Left, KeyModifiers::NONE);
        press(&mut c, KeyCode::Left, KeyModifiers::NONE);
        assert_eq!(render(&c, 11).1, (2, 5), "before 日 at char index 3");

        press(&mut c, KeyCode::Right, KeyModifiers::NONE);
        assert_eq!(render(&c, 11).1, (2, 7), "after 日");
    }

    #[test]
    fn render_empty_and_enter_guard() {
        let mut c = Composer::new(None);
        let (lines, cur) = render(&c, 20);
        assert_eq!(lines.len(), 2, "rule, one input row");
        assert_eq!(line::line_text(&lines[0]), "─".repeat(20));
        assert_eq!(cur, (1, 5));
        type_str(&mut c, "   ");
        assert_eq!(press(&mut c, KeyCode::Enter, KeyModifiers::NONE), Action::None);
        assert_eq!(c.text(), "   ");
    }

    #[test]
    fn queue_and_abort_keys() {
        let mut c = Composer::new(None);
        type_str(&mut c, "a");
        assert_eq!(
            c.on_key(key(KeyCode::Char('q'), KeyModifiers::CONTROL), true, &[], &km()),
            Action::QueueFollowUp("a".into())
        );
        type_str(&mut c, "b");
        let km = km();
        assert_eq!(
            c.on_key(key(KeyCode::Char('q'), KeyModifiers::CONTROL), false, &[], &km),
            Action::Submit("b".into())
        );
        assert_eq!(c.on_key(key(KeyCode::Up, KeyModifiers::SHIFT), true, &[], &km), Action::PopQueue);
        assert_eq!(c.on_key(key(KeyCode::Esc, KeyModifiers::NONE), true, &[], &km), Action::Abort);
        assert_eq!(c.on_key(key(KeyCode::Esc, KeyModifiers::NONE), false, &[], &km), Action::None);
        assert_eq!(c.on_key(key(KeyCode::BackTab, KeyModifiers::SHIFT), false, &[], &km), Action::CycleThinking);
    }

    fn png() -> Image {
        Image { data: "QUJD".into(), mime_type: "image/png".into(), ..Default::default() }
    }

    #[test]
    fn submit_keeps_only_images_whose_markers_remain_in_order() {
        let mut c = Composer::new(None);
        c.attach_image(png());
        type_str(&mut c, " mid ");
        let mut second = png();
        second.data = "REVG".into();
        c.attach_image(second.clone());
        c.attach_image(png());
        // Delete the third marker by editing it.
        press(&mut c, KeyCode::Backspace, KeyModifiers::NONE);
        let Action::Submit(input) = press(&mut c, KeyCode::Enter, KeyModifiers::NONE) else { panic!() };
        assert_eq!(input.text, "[Image #1] mid [Image #2][Image #3");
        assert_eq!(input.images, vec![png(), second]);
        assert!(c.is_empty());
    }

    #[test]
    fn command_entry_takes_no_editor_clipboard_reply_completion_or_prediction() {
        let mut c = Composer::new(None);
        c.set_private(true);
        c.set_closed(true);
        type_str(&mut c, "!op read");
        assert_eq!(ctrl(&mut c, 'g'), Action::None, "no external editor");
        assert_eq!(ctrl(&mut c, 'r'), Action::None, "no reply search");
        assert_eq!(ctrl(&mut c, 'v'), Action::None, "no clipboard image");
        assert_eq!(ctrl(&mut c, 'q'), Action::None, "not submitted");
        press(&mut c, KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(c.text(), "!op read", "no history browsing");
        assert_eq!(c.predict_query(), None);
        assert!(c.on_paste("/no/such/file.png", &[]).is_ok());
        assert_eq!(c.text(), "!op read/no/such/file.png", "pasted paths stay text");
        assert_eq!(c.take_secret().expose(), "!op read/no/such/file.png");
        assert!(c.is_empty());
    }

    #[test]
    fn wide_and_combining_text_wraps_by_width() {
        let mut c = Composer::new(None);
        c.set_text("日本語日本語日本語");
        let (rows, cur) = render(&c, 14);
        assert!(rows.len() > 2);
        assert!(cur.1 <= 14);
        let lay = line::layout(&plain("e\u{301}e\u{301}e\u{301}"), 2);
        assert_eq!(lay.rows.len(), 2, "each accented e is one column");
    }
}
