//! The wording and formats every surface shares: key hints, durations, and the one word for each thing the user sees.
//! A label, a menu item, a palette entry and the docs name a thing with the same `term`.

use std::borrow::Cow;
use std::fmt;
use std::time::{Duration, SystemTime};

/// Notes that begin in lowercase on purpose: a command, a file or a unit.
pub const LOWERCASE_OK: &[&str] = &["mu ", "mu-", "mu:", "config.toml", "http"];

/// `text` as a sentence: its first letter in upper case, unless it starts with a `LOWERCASE_OK` prefix or a word
/// that is code (a path, a command with an option or a `name.ext`).
pub fn sentence(text: &str) -> Cow<'_, str> {
    let Some(first) = text.chars().next() else { return Cow::Borrowed(text) };
    let word = text.split_whitespace().next().unwrap_or("");
    let code = word.contains(['/', '.', '_', '`', '~', '=', '@']) && !word.ends_with(['.', ',', ':', ';']);
    if !first.is_lowercase() || code || LOWERCASE_OK.iter().any(|p| text.starts_with(p)) {
        return Cow::Borrowed(text);
    }
    Cow::Owned(first.to_uppercase().chain(text.chars().skip(1)).collect())
}

/// Text shown to the user as a line: a note, a status, a notice, an error. Only `sentence` makes one (the field is
/// private), so a renderer that takes a `Sentence` cannot be handed the lowercase text the shared crates send
/// (`connection lost; reconnecting in 3s`, `retrying in 11s (overloaded)`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sentence(String);

impl Sentence {
    pub fn new(text: &str) -> Self {
        Self(sentence(text).into_owned())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for Sentence {
    fn from(text: &str) -> Self {
        Self::new(text)
    }
}

impl From<String> for Sentence {
    fn from(text: String) -> Self {
        match sentence(&text) {
            Cow::Borrowed(_) => Self(text),
            Cow::Owned(s) => Self(s),
        }
    }
}

impl From<&String> for Sentence {
    fn from(text: &String) -> Self {
        Self::new(text)
    }
}

impl fmt::Display for Sentence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<Sentence> for String {
    fn from(s: Sentence) -> Self {
        s.0
    }
}

/// One word per concept. The menu, the palette, the tooltips and `docs/desktop-app.md` use these, never a synonym.
pub mod term {
    /// The command list opened from the keyboard.
    pub const PALETTE: &str = "Command Palette";
    /// The list of agents and sessions to attach to.
    pub const AGENT_PALETTE: &str = "Agent Palette";
    /// A tool server an agent can use; named by its own name, never `mcp:name`.
    pub const MCP_SERVER: &str = "MCP server";
    /// The model a role such as `default` picks when none is chosen.
    pub const DEFAULT_MODEL: &str = "default model";
}

/// A tool server by its name: `MCP server linear`.
pub fn mcp_server(name: &str) -> String {
    format!("{} {name}", term::MCP_SERVER)
}

/// A model role by its name: `@review`.
pub fn role(name: &str) -> String {
    format!("@{name}")
}

/// A chord in Emacs-style names (`C-x 3`, `M-x`, `S-Up`, `Enter`) for this platform: macOS glyphs on macOS, words
/// (`Ctrl+`, `Alt+`, `Enter`) elsewhere.
pub fn keys(keys: &str) -> String {
    keys_for(cfg!(target_os = "macos"), keys)
}

/// `keys` for macOS (`mac`) or for the other platforms. Modifiers read in Control, Option, Shift, Command order on
/// macOS (HIG keyboards#Custom-keyboard-shortcuts).
pub fn keys_for(mac: bool, keys: &str) -> String {
    keys.split(' ').map(|chord| chord_for(mac, chord)).collect::<Vec<_>>().join(" ")
}

fn chord_for(mac: bool, chord: &str) -> String {
    let mut mods = String::new();
    let mut rest = chord;
    loop {
        let (glyph, word, tail) = if let Some(r) = rest.strip_prefix("C-") {
            ('⌃', "Ctrl+", r)
        } else if let Some(r) = rest.strip_prefix("M-") {
            ('⌥', "Alt+", r)
        } else if let Some(r) = rest.strip_prefix("S-") {
            ('⇧', "Shift+", r)
        } else if let Some(r) = rest.strip_prefix("s-") {
            ('⌘', "Super+", r)
        } else {
            break;
        };
        if mac {
            mods.push(glyph);
        } else {
            mods.push_str(word);
        }
        rest = tail;
    }
    let named = |mac_glyph: &str, plain: &str| if mac { mac_glyph.to_string() } else { plain.to_string() };
    let key = match rest {
        "RET" | "Enter" | "enter" => named("↩", "Enter"),
        "Esc" | "esc" => named("⎋", "Esc"),
        "Tab" | "tab" => named("⇥", "Tab"),
        "Up" | "up" => "↑".to_string(),
        "Down" | "down" => "↓".to_string(),
        "Left" | "left" => "←".to_string(),
        "Right" | "right" => "→".to_string(),
        k if k.chars().count() == 1 && (mac || !mods.is_empty()) => k.to_uppercase(),
        k => k.to_string(),
    };
    format!("{mods}{key}")
}

/// A count with its noun in the right number: `1 line`, `2 lines`.
pub fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// A size: `512 B`, `12 KB`, `3.4 MB`.
pub fn bytes(n: u64) -> String {
    const KB: u64 = 1024;
    match n {
        0..KB => format!("{n} B"),
        KB..=0xF_FFFF => format!("{} KB", (n + KB / 2) / KB),
        _ => format!("{:.1} MB", n as f64 / (KB * KB) as f64),
    }
}

/// A time span: `38s`, `4m 12s`, `1h 2m`.
pub fn duration(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..=59 => format!("{s}s"),
        60..=3599 => format!("{}m {}s", s / 60, s % 60),
        _ => format!("{}h {}m", s / 3600, s % 3600 / 60),
    }
}

/// A short relative age: `just now`, `8m ago`, `2d ago`.
pub fn relative_age(iso: &str, now: SystemTime) -> Result<String, jiff::Error> {
    let then = iso.parse::<jiff::Timestamp>()?;
    let now = jiff::Timestamp::try_from(now)?;
    let seconds = (now.as_nanosecond() - then.as_nanosecond()) / 1_000_000_000;
    Ok(match seconds {
        ..=59 => "just now".to_string(),
        60..=3_599 => format!("{}m ago", seconds / 60),
        3_600..=86_399 => format!("{}h ago", seconds / 3_600),
        _ => format!("{}d ago", seconds / 86_400),
    })
}

/// Elapsed time between two GitHub timestamps, absent when either is missing or they are out of order.
pub fn elapsed(started: &str, completed: &str) -> Result<Option<Duration>, jiff::Error> {
    if started.is_empty() || completed.is_empty() {
        return Ok(None);
    }
    let start = started.parse::<jiff::Timestamp>()?;
    let end = completed.parse::<jiff::Timestamp>()?;
    let seconds = end.duration_since(start).as_secs();
    Ok((end >= start).then(|| Duration::from_secs(seconds.unsigned_abs())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_use_glyphs_on_macos_and_words_elsewhere() {
        assert_eq!(keys_for(true, "C-x 3"), "⌃X 3");
        assert_eq!(keys_for(false, "C-x 3"), "Ctrl+X 3");
        assert_eq!(keys_for(true, "M-S-Up"), "⌥⇧↑");
        assert_eq!(keys_for(false, "Enter"), "Enter");
        assert_eq!(keys_for(true, "Enter"), "↩");
        assert_eq!(keys_for(false, "Esc"), "Esc");
        assert!(!keys_for(false, "C-M-S-s-RET Esc Tab").chars().any(|c| "⌃⌥⇧⌘↩⎋⇥".contains(c)));
    }

    #[test]
    fn sizes_read_in_the_unit_that_fits() {
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(12 * 1024), "12 KB");
        assert_eq!(bytes(3 * 1024 * 1024 + 400 * 1024), "3.4 MB");
    }

    #[test]
    fn shared_text_reads_as_a_sentence() {
        for (from, to) in [
            ("connection lost; reconnecting in 3s", "Connection lost; reconnecting in 3s"),
            ("retrying in 11s (overloaded)", "Retrying in 11s (overloaded)"),
            ("élan", "Élan"),
            ("Already a sentence", "Already a sentence"),
            ("mu: not found", "mu: not found"),
            ("/roles takes a role name", "/roles takes a role name"),
            ("config.toml is invalid", "config.toml is invalid"),
            ("src/main.rs failed", "src/main.rs failed"),
            ("~/.mu is missing", "~/.mu is missing"),
            ("", ""),
        ] {
            assert_eq!(sentence(from), to);
            assert_eq!(Sentence::new(from).as_str(), to);
            assert_eq!(Sentence::from(from.to_string()).as_str(), to);
        }
    }

    #[test]
    fn a_server_is_named_by_its_name() {
        assert_eq!(mcp_server("linear"), "MCP server linear");
    }

    #[test]
    fn a_count_agrees_with_its_noun() {
        assert_eq!(count(0, "line", "lines"), "0 lines");
        assert_eq!(count(1, "line", "lines"), "1 line");
        assert_eq!(count(2, "line", "lines"), "2 lines");
    }

    #[test]
    fn relative_ages_use_the_supplied_clock() {
        let now = SystemTime::from("2026-01-03T00:00:00Z".parse::<jiff::Timestamp>().unwrap());
        for (then, age) in [
            ("2026-01-01T00:00:00Z", "2d ago"),
            ("2026-01-02T22:52:00Z", "1h ago"),
            ("2026-01-02T23:52:00Z", "8m ago"),
            ("2026-01-03T00:00:05Z", "just now"),
        ] {
            assert_eq!(relative_age(then, now).unwrap(), age);
        }
        assert!(relative_age("", now).is_err());
    }

    #[test]
    fn elapsed_time_needs_both_timestamps_in_order() {
        let start = "2026-01-01T23:59:50Z";
        let end = "2026-01-02T00:00:05Z";
        assert_eq!(elapsed(start, end).unwrap(), Some(Duration::from_secs(15)));
        assert_eq!(elapsed(end, start).unwrap(), None);
        assert_eq!(elapsed(start, "").unwrap(), None);
    }

    #[test]
    fn durations_read_seconds_minutes_hours() {
        assert_eq!(duration(Duration::from_secs(38)), "38s");
        assert_eq!(duration(Duration::from_secs(252)), "4m 12s");
        assert_eq!(duration(Duration::from_secs(3720)), "1h 2m");
    }
}
