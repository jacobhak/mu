//! The Keys pane's model: every bind of the app's contexts with the binding it has now, its default,
//! and whether the config overrides it. A search narrows the rows. Recording a chord makes a change to one
//! `[keys.<context>]` entry; reset removes it. The window writes the change and reads the table again.
use crate::keys::{key_of, live};
use crate::ux::{Confirmed, Outcome, Refusal};
use gpui::Keystroke;
use mu_base::config::MuKeys;
use mu_front::keymap::{self, Chord, Keymap};
use mu_front::keys::{KeyCode, Mods};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub ctx: &'static str,
    pub name: &'static str,
    /// The binding in use, as a hint shows it (`Ctrl+T`, `unbound`).
    pub label: String,
    /// The default binding, shown the same way.
    pub default: String,
    /// The config's `[keys.<ctx>]` entry replaces the default.
    pub overridden: bool,
}

/// A change to one action's entry: `chords` replace it (`[]` unbinds it); `None` removes the entry, so the default
/// applies again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub ctx: &'static str,
    pub name: &'static str,
    pub chords: Option<Vec<String>>,
}

#[derive(Default)]
pub struct Table {
    rows: Vec<Row>,
    query: String,
    /// The highlighted row, as a position among `shown()`.
    selected: usize,
    recording: bool,
    /// What `Keymap::build` said about the config: unknown actions, chords mu cannot read, and clashes.
    pub warnings: Vec<String>,
}

impl Table {
    pub fn new(cfg: &MuKeys) -> Self {
        let mut t = Self::default();
        t.apply(cfg);
        t
    }

    /// Reads the rows again from the config, after a write. The search and the highlight stay.
    pub fn apply(&mut self, cfg: &MuKeys) {
        let (km, warnings) = crate::keys::build(cfg);
        let defaults = crate::keys::defaults();
        self.rows = keymap::all()
            .filter(|b| live(&km, b))
            .map(|b| Row {
                ctx: b.ctx,
                name: b.name,
                label: spelt(&km, b),
                default: spelt(&defaults, b),
                overridden: cfg.0.get(b.ctx).is_some_and(|t| t.contains_key(b.name)),
            })
            .collect();
        self.warnings = crate::keys::plain_warnings(warnings);
        self.recording = false;
        self.clamp();
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    /// The indices into `rows()` that the search keeps, in order. The search matches the context, the action's name
    /// and its binding, without case.
    pub fn shown(&self) -> Vec<usize> {
        let q = self.query.to_lowercase();
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                q.is_empty()
                    || format!("{} {} {}", r.ctx, r.name.replace('_', " "), r.label).to_lowercase().contains(&q)
            })
            .map(|(i, _)| i)
            .collect()
    }

    pub fn set_query(&mut self, q: &str) {
        self.query = q.to_string();
        self.selected = 0;
    }

    pub fn type_text(&mut self, s: &str) {
        self.query.push_str(s);
        self.selected = 0;
    }

    pub fn backspace(&mut self) {
        self.query.pop();
        self.selected = 0;
    }

    fn clamp(&mut self) {
        self.selected = self.selected.min(self.shown().len().saturating_sub(1));
    }

    /// The highlighted row, as an index into `rows()`.
    pub fn selected(&self) -> Option<usize> {
        self.shown().get(self.selected).copied()
    }

    /// Moves the highlight by `delta` rows, stopping at the ends.
    pub fn move_by(&mut self, delta: isize) {
        let n = self.shown().len();
        if n > 0 {
            self.selected = (self.selected as isize + delta).clamp(0, n as isize - 1) as usize;
        }
    }

    /// Highlights the row at `row` (an index into `rows()`), when the search keeps it.
    pub fn select(&mut self, row: usize) {
        if let Some(p) = self.shown().iter().position(|&i| i == row) {
            self.selected = p;
        }
    }

    pub fn recording(&self) -> bool {
        self.recording
    }

    pub fn start_recording(&mut self) {
        self.recording = self.selected().is_some();
    }

    pub fn cancel_recording(&mut self) {
        self.recording = false;
    }

    /// The change that binds the highlighted row to the key pressed. A key mu cannot bind keeps the recording open.
    pub fn record(&mut self, ks: &Keystroke) -> Result<Change, String> {
        let Some(row) = self.selected() else { return Err("no action is highlighted".into()) };
        let Some(key) = key_of(ks) else { return Err(format!("{} is not a key mu can bind", ks.key)) };
        self.recording = false;
        let r = &self.rows[row];
        Ok(Change { ctx: r.ctx, name: r.name, chords: Some(vec![config_chord(&Chord::of_key(&key))]) })
    }

    /// The highlighted row, when the config has an entry for it to drop.
    pub fn resettable(&self) -> Outcome<&Row> {
        let Some(i) = self.selected() else { return Err(Refusal::new("No action is highlighted.")) };
        let r = &self.rows[i];
        if r.overridden {
            Ok(r)
        } else {
            Err(Refusal::new(format!("{} already uses its default binding.", r.name.replace('_', " "))))
        }
    }

    /// The change that drops `ctx`'s entry for `name`, when the config has one.
    pub fn reset(&self, ctx: &str, name: &str, _: Confirmed) -> Option<Change> {
        let r = self.rows.iter().find(|r| r.ctx == ctx && r.name == name)?;
        r.overridden.then_some(Change { ctx: r.ctx, name: r.name, chords: None })
    }
}

/// The binding a row shows, spelt for the platform as every other hint is (`⌘P`, `Ctrl+Shift+P`).
fn spelt(km: &Keymap, b: &keymap::Bind) -> String {
    let label = crate::keys::primary(km, b);
    if label.is_empty() { "unbound".to_string() } else { label }
}

/// A chord in the syntax `[keys]` takes (docs/keys.md): the modifiers joined by `+`, then the key.
pub fn config_chord(c: &Chord) -> String {
    let key = c.key();
    let (code, mods) = (key.code, key.mods);
    let shift = mods.contains(Mods::SHIFT) || code == KeyCode::BackTab;
    let mut out = String::new();
    for (on, name) in [
        (mods.contains(Mods::CTRL), "ctrl+"),
        (mods.contains(Mods::ALT), "alt+"),
        (shift, "shift+"),
        (mods.contains(Mods::SUPER), "cmd+"),
    ] {
        if on {
            out.push_str(name);
        }
    }
    out.push_str(&match code {
        KeyCode::Char(' ') => "space".to_string(),
        KeyCode::Char('+') => "plus".to_string(),
        KeyCode::Char(c) => c.to_string(),
        KeyCode::Enter => "enter".into(),
        KeyCode::Esc => "esc".into(),
        KeyCode::Tab | KeyCode::BackTab => "tab".into(),
        KeyCode::Backspace => "backspace".into(),
        KeyCode::Delete => "delete".into(),
        KeyCode::Insert => "insert".into(),
        KeyCode::Home => "home".into(),
        KeyCode::End => "end".into(),
        KeyCode::PageUp => "pageup".into(),
        KeyCode::PageDown => "pagedown".into(),
        KeyCode::Up => "up".into(),
        KeyCode::Down => "down".into(),
        KeyCode::Left => "left".into(),
        KeyCode::Right => "right".into(),
        KeyCode::F(n) => format!("f{n}"),
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::Modifiers;
    use mu_base::config::KeySpec;

    fn cfg(entries: &[(&str, &str, &[&str])]) -> MuKeys {
        let mut cfg = MuKeys::default();
        for (ctx, name, chords) in entries {
            cfg.0
                .entry((*ctx).to_string())
                .or_default()
                .insert((*name).to_string(), KeySpec::Many(chords.iter().map(|s| (*s).to_string()).collect()));
        }
        cfg
    }

    fn keystroke(ctrl: bool, key: &str) -> Keystroke {
        Keystroke { modifiers: Modifiers { control: ctrl, ..Modifiers::none() }, key: key.into(), key_char: None }
    }

    fn index(t: &Table, ctx: &str, name: &str) -> usize {
        t.rows().iter().position(|r| r.ctx == ctx && r.name == name).expect("a row")
    }

    #[test]
    fn a_config_chord_reads_back_as_the_same_chord() {
        for s in [
            "ctrl+t",
            "alt+enter",
            "ctrl+shift+up",
            "f5",
            "?",
            "K",
            "ctrl+shift+1",
            "shift+tab",
            "cmd+,",
            "ctrl+space",
            "ctrl+plus",
            "alt+backspace",
            "pageup",
            "shift+enter",
            "cmd+alt+left",
        ] {
            let c = Chord::parse(s).unwrap_or_else(|e| panic!("{s}: {e}"));
            let written = config_chord(&c);
            assert_eq!(Chord::parse(&written).expect("a chord"), c, "{s} wrote as {written}");
        }
        assert_eq!(config_chord(&Chord::parse("shift+tab").unwrap()), "shift+tab");
        assert_eq!(config_chord(&Chord::parse("K").unwrap()), "K");
    }

    #[test]
    fn the_table_lists_every_app_bind_once_with_its_default() {
        let t = Table::new(&MuKeys::default());
        let km = Keymap::defaults();
        let binds = keymap::all().filter(|b| live(&km, b)).count();
        assert_eq!(t.rows().len(), binds);
        assert!(!t.rows().iter().any(|r| (r.ctx, r.name) == ("chat", "job_mark_cancel") || r.ctx == "app"));
        assert!(t.rows().iter().all(|r| !r.overridden && r.label == r.default));
        assert!(t.warnings.is_empty());
    }

    #[test]
    fn search_keeps_the_rows_whose_context_name_or_binding_match() {
        let mut t = Table::new(&MuKeys::default());
        t.set_query("THINKING");
        let shown = t.shown();
        assert!(!shown.is_empty());
        assert!(shown.iter().all(|&i| t.rows()[i].name.contains("thinking")));
        t.set_query("zzz");
        assert!(t.shown().is_empty() && t.selected().is_none());
        t.set_query("toggle thinking");
        assert!(t.shown().iter().any(|&i| t.rows()[i].name == "toggle_thinking"));
        t.backspace();
        assert_eq!(t.query(), "toggle thinkin");
    }

    #[test]
    fn recording_a_key_changes_the_highlighted_row_only() {
        let mut t = Table::new(&MuKeys::default());
        t.select(index(&t, "chat", "toggle_thinking"));
        assert!(!t.recording());
        t.start_recording();
        assert!(t.recording());
        let change = t.record(&keystroke(true, "f")).unwrap();
        assert_eq!(change, Change { ctx: "chat", name: "toggle_thinking", chords: Some(vec!["ctrl+f".into()]) });
        assert!(!t.recording());
        let c = cfg(&[("chat", "toggle_thinking", &["ctrl+f"])]);
        t.apply(&c);
        let r = &t.rows()[index(&t, "chat", "toggle_thinking")];
        let ctrl_f = if crate::keys::mac() { "⌃F" } else { "Ctrl+F" };
        assert_eq!((r.label.as_str(), r.overridden), (ctrl_f, true));
        assert_ne!(r.default, r.label);
    }

    #[test]
    fn a_clash_is_a_warning_from_the_keymap_and_the_key_is_still_written() {
        let mut t = Table::new(&cfg(&[("chat", "toggle_thinking", &["ctrl+o"])]));
        assert!(
            t.warnings.iter().any(|w| w.contains("Ctrl+O") && w.contains("toggle expanded") && !w.contains("chat.")),
            "{:?}",
            t.warnings
        );
        t.apply(&MuKeys::default());
        assert!(t.warnings.is_empty());
    }

    #[test]
    fn a_key_mu_cannot_bind_keeps_the_recording_open() {
        let mut t = Table::new(&MuKeys::default());
        t.select(0);
        t.start_recording();
        let odd = Keystroke { modifiers: Modifiers::none(), key: "f99".into(), key_char: None };
        assert!(t.record(&odd).is_err());
        assert!(t.recording());
        t.cancel_recording();
        assert!(!t.recording());
    }

    #[test]
    fn reset_drops_the_override_and_refuses_a_default_row() {
        let mut t = Table::new(&cfg(&[("chat", "toggle_thinking", &["ctrl+f"])]));
        t.select(index(&t, "chat", "toggle_thinking"));
        assert!(t.resettable().is_ok());
        assert_eq!(
            t.reset("chat", "toggle_thinking", Confirmed::yes()),
            Some(Change { ctx: "chat", name: "toggle_thinking", chords: None })
        );
        t.select(index(&t, "chat", "reply"));
        assert_eq!(t.resettable().unwrap_err().reason(), "reply already uses its default binding.");
        assert_eq!(t.reset("chat", "reply", Confirmed::yes()), None);
    }

    #[test]
    fn selection_moves_within_the_search_and_stops_at_the_ends() {
        let mut t = Table::new(&MuKeys::default());
        t.set_query("chat");
        let n = t.shown().len();
        t.move_by(-5);
        assert_eq!(t.selected(), t.shown().first().copied());
        t.move_by(1000);
        assert_eq!(t.selected(), t.shown().last().copied());
        assert_eq!(t.shown().len(), n);
    }
}
