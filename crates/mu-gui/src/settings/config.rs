//! The Settings window's writes to `config.toml`: one key group at a time, through mu-base's `edit_config`, so
//! comments and unknown keys stay. The validators are the bounds the loader enforces (`check_status`), and a cut-off
//! needs at least one line.
use super::keys::Change;
use super::model::{Choice, Field, Switch};
use mu_base::config::{Edit, MuNotify, NotifyKind, Setting, edit_config};
use std::path::Path;

const MIN_TILE_WIDTH: i64 = 200;

/// Sets one `[display]`, `[status]` or other number from a typed field. Refuses, writing nothing, a value the
/// validator rejects, with its message.
pub fn write_field(path: &Path, field: Field, text: &str) -> Result<(), String> {
    let text = text.trim();
    let (table, key, value) = match field {
        Field::BashTail => ("display", "bash_tail", Setting::Int(lines(text)?)),
        Field::DiffCut => ("display", "diff_cut", Setting::Int(lines(text)?)),
        Field::TextCut => ("display", "text_cut", Setting::Int(lines(text)?)),
        Field::WarnPercent => ("status", "warn_percent", Setting::Float(percent(text)?)),
        Field::ErrPercent => ("status", "err_percent", Setting::Float(percent(text)?)),
        Field::WarnTokens => ("status", "warn_tokens", Setting::Int(tokens(text)?)),
        Field::ErrTokens => ("status", "err_tokens", Setting::Int(tokens(text)?)),
        Field::ProjectRows => ("gui", "project_rows", Setting::Int(rows(text)?)),
        Field::MinTileWidth => ("gui", "min_tile_width", Setting::Int(tile_width(text)?)),
        Field::Zoom => ("gui", "zoom", Setting::Int(zoom(text)?)),
    };
    write(path, &[Edit { table: &[table], key, value: Some(value) }])
}

/// `edit_config`, for the background: it reads and writes the file.
fn write(path: &Path, edits: &[Edit]) -> Result<(), String> {
    crate::guard::blocking("writing config.toml");
    edit_config(path, edits)
}

/// Writes a switch, reading the file first. A notification switch writes its own `[notify]` key; with no `[notify]`
/// table yet it writes all five, from what `[bell]` implies, so the first edit does not change the others.
pub fn write_switch(path: &Path, sw: Switch, on: bool) -> Result<(), String> {
    let edits = match sw {
        Switch::HideThinking => {
            vec![Edit { table: &["display"], key: "hide_thinking_block", value: Some(Setting::Bool(on)) }]
        }
        Switch::Smooth => vec![Edit { table: &["display"], key: "smooth_streaming", value: Some(Setting::Bool(on)) }],
        Switch::Fold => vec![Edit {
            table: &["display"],
            key: "fold",
            value: Some(Setting::Str(if on { "folded" } else { "expanded" })),
        }],
        Switch::StatusWrap => vec![Edit { table: &["status"], key: "wrap", value: Some(Setting::Bool(on)) }],
        Switch::NumberHints => vec![Edit { table: &["gui"], key: "number_hints", value: Some(Setting::Bool(on)) }],
        Switch::CloseTileOnStop => {
            vec![Edit { table: &["gui"], key: "close_tile_on_stop", value: Some(Setting::Bool(on)) }]
        }
        Switch::ShortcutHints => {
            vec![Edit { table: &["gui"], key: "shortcut_hints", value: Some(Setting::Bool(on)) }]
        }
        Switch::Notify(kind) => notify_edits(path, kind, on)?,
    };
    write(path, &edits)
}

fn notify_key(kind: NotifyKind) -> &'static str {
    match kind {
        NotifyKind::Request => "request",
        NotifyKind::TurnEnd => "turn_end",
        NotifyKind::TurnFailed => "turn_failed",
        NotifyKind::JobDone => "job_done",
        NotifyKind::Locked => "locked",
        NotifyKind::PrChecksFailed => "pr_checks_failed",
        NotifyKind::PrReview => "pr_review",
        NotifyKind::PrMerged => "pr_merged",
    }
}

fn notify_edits(path: &Path, kind: NotifyKind, on: bool) -> Result<Vec<Edit<'static>>, String> {
    crate::guard::blocking("reading config.toml");
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let table: toml::Table = toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    if table.contains_key("notify") {
        return Ok(vec![Edit { table: &["notify"], key: notify_key(kind), value: Some(Setting::Bool(on)) }]);
    }
    let bell = match table.get("bell") {
        Some(b) => b.clone().try_into().map_err(|e| format!("{}: [bell] is not readable: {e}", path.display()))?,
        None => Default::default(),
    };
    Ok(all_notify_edits(MuNotify::from_bell(bell), kind, on))
}

fn all_notify_edits(n: MuNotify, kind: NotifyKind, on: bool) -> Vec<Edit<'static>> {
    let is = |k: NotifyKind, now: bool| if k == kind { on } else { now };
    [
        (notify_key(NotifyKind::Request), is(NotifyKind::Request, n.request)),
        ("turn_end", is(NotifyKind::TurnEnd, n.turn_end)),
        ("turn_failed", is(NotifyKind::TurnFailed, n.turn_failed)),
        ("job_done", is(NotifyKind::JobDone, n.job_done)),
        ("locked", is(NotifyKind::Locked, n.locked)),
        ("pr_checks_failed", is(NotifyKind::PrChecksFailed, n.pr_checks_failed)),
        ("pr_review", is(NotifyKind::PrReview, n.pr_review)),
        ("pr_merged", is(NotifyKind::PrMerged, n.pr_merged)),
    ]
    .into_iter()
    .map(|(key, v)| Edit { table: &["notify"], key, value: Some(Setting::Bool(v)) })
    .collect()
}

/// Sets a choice's word (a key of `[gui]`, `Choice::key`).
pub fn write_choice(path: &Path, c: Choice, word: &'static str) -> Result<(), String> {
    write(path, &[Edit { table: &["gui"], key: c.key(), value: Some(Setting::Str(word)) }])
}

/// Sets `[gui] zoom`, in percent.
pub fn write_zoom(path: &Path, percent: u16) -> Result<(), String> {
    write(path, &[Edit { table: &["gui"], key: "zoom", value: Some(Setting::Int(i64::from(percent))) }])
}

/// Sets `[theme] source`, which the app reads at its next start.
pub fn write_theme(path: &Path, name: &str) -> Result<(), String> {
    write(path, &[Edit { table: &["theme"], key: "source", value: Some(Setting::Str(name)) }])
}

/// Writes one keys entry: `[keys.<ctx>] <name>` replaced, or removed.
pub fn write_keys(path: &Path, c: &Change) -> Result<(), String> {
    let table = ["keys", c.ctx];
    let value = c.chords.as_deref().map(Setting::List);
    write(path, &[Edit { table: &table, key: c.name, value }])
}

/// A cut-off in lines: a whole number, at least 1.
pub fn lines(text: &str) -> Result<i64, String> {
    let Ok(n) = text.parse::<i64>() else { return Err(format!("\"{text}\" is not a whole number of lines.")) };
    if n >= 1 { Ok(n) } else { Err("Enter at least 1 line.".into()) }
}

/// A count of rows: a whole number, 0 for all of them.
pub fn rows(text: &str) -> Result<i64, String> {
    let Ok(n) = text.parse::<i64>() else { return Err(format!("\"{text}\" is not a whole number of rows.")) };
    if n >= 0 { Ok(n) } else { Err("Enter 0 (all of them) or more.".into()) }
}

/// The narrowest a tile may be before a session opens in a new tab: a whole number of points, at least 200.
pub fn tile_width(text: &str) -> Result<i64, String> {
    let Ok(n) = text.parse::<i64>() else { return Err(format!("\"{text}\" is not a whole number of points.")) };
    if n >= MIN_TILE_WIDTH {
        return Ok(n);
    }
    Err(format!("Enter at least {}.", crate::ux::copy::count(MIN_TILE_WIDTH as usize, "point", "points")))
}

/// The app's zoom: a whole percentage within `zoom::MIN..=zoom::MAX`.
pub fn zoom(text: &str) -> Result<i64, String> {
    let Ok(n) = text.trim_end_matches('%').trim().parse::<i64>() else {
        return Err(format!("\"{text}\" is not a whole percentage."));
    };
    let (min, max) = (i64::from(crate::zoom::MIN), i64::from(crate::zoom::MAX));
    if (min..=max).contains(&n) { Ok(n) } else { Err(format!("Enter {min} to {max}.")) }
}

/// A level as a percentage of the context window: above 0 and up to 100.
pub fn percent(text: &str) -> Result<f64, String> {
    let Ok(p) = text.parse::<f64>() else { return Err(format!("\"{text}\" is not a percentage.")) };
    if p.is_finite() && p > 0.0 && p <= 100.0 { Ok(p) } else { Err("Enter a percentage above 0 and up to 100.".into()) }
}

/// A level as a token count: a whole number, at least 1.
pub fn tokens(text: &str) -> Result<i64, String> {
    let Ok(n) = text.parse::<i64>() else { return Err(format!("\"{text}\" is not a whole number of tokens.")) };
    if n >= 1 { Ok(n) } else { Err("Enter at least 1 token.".into()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mu_base::config::MuConfig;

    fn file(name: &str, text: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("mu-gui-settings-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, text).unwrap();
        path
    }

    fn read(path: &Path) -> (String, MuConfig) {
        let text = std::fs::read_to_string(path).unwrap();
        let cfg = toml::from_str(&text).unwrap();
        (text, cfg)
    }

    fn done(path: &Path) {
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_switch_keeps_the_file_around_it() {
        let path = file("switch", "# my settings\n[display]\nbash_tail = 20 # long\nfuture = true\n");
        write_switch(&path, Switch::Smooth, false).unwrap();
        write_switch(&path, Switch::Fold, false).unwrap();
        let (text, cfg) = read(&path);
        assert!(text.contains("# my settings") && text.contains("# long") && text.contains("future = true"), "{text}");
        assert_eq!(cfg.display.smooth_streaming, Some(false));
        assert_eq!(cfg.display.fold, Some(mu_base::config::DisplayFold::Expanded));
        assert_eq!(cfg.display.bash_tail, Some(20));
        done(&path);
    }

    #[test]
    fn the_agent_lists_settings_write_gui_keys_and_a_choice_steps_through_its_words() {
        use super::super::model::Choice;
        use mu_base::config::{AgentGroup, AgentScope, JumpCount};
        let path = file("gui", "");
        write_choice(&path, Choice::AgentList, Choice::AgentList.next("all")).unwrap();
        write_choice(&path, Choice::AgentGroup, Choice::AgentGroup.next("state")).unwrap();
        write_choice(&path, Choice::JumpCounts, Choice::JumpCounts.next("shown")).unwrap();
        write_field(&path, Field::ProjectRows, "0").unwrap();
        write_switch(&path, Switch::NumberHints, false).unwrap();
        write_switch(&path, Switch::ShortcutHints, false).unwrap();
        write_switch(&path, Switch::CloseTileOnStop, false).unwrap();
        write_choice(&path, Choice::OpenSession, Choice::OpenSession.next("fit")).unwrap();
        write_choice(&path, Choice::AskLayout, Choice::AskLayout.next("tile")).unwrap();
        write_field(&path, Field::MinTileWidth, " 640 ").unwrap();
        let (_, cfg) = read(&path);
        assert_eq!((cfg.gui.open_session, cfg.gui.min_tile_width), (mu_base::config::OpenSession::Replace, 640));
        assert_eq!(cfg.gui.ask_layout, mu_base::config::AskLayout::Beside);
        assert_eq!(Choice::AskLayout.next("beside"), "tile", "the last word wraps to the first");
        assert!(write_field(&path, Field::MinTileWidth, "199").unwrap_err().contains("200"));
        assert!(write_field(&path, Field::MinTileWidth, "wide").unwrap_err().contains("not a whole number"));
        write_field(&path, Field::Zoom, " 125% ").unwrap();
        assert_eq!(read(&path).1.gui.zoom, 125);
        assert!(write_field(&path, Field::Zoom, "20").unwrap_err().contains("50 to 300"));
        assert!(write_field(&path, Field::Zoom, "big").unwrap_err().contains("not a whole percentage"));
        assert_eq!(cfg.gui.agent_list, AgentScope::Live);
        assert_eq!(cfg.gui.agent_group, AgentGroup::Project);
        assert_eq!(cfg.gui.jump_counts, JumpCount::OnScreen);
        assert_eq!((cfg.gui.project_rows, cfg.gui.number_hints, cfg.gui.shortcut_hints), (0, false, false));
        assert!(!cfg.gui.close_tile_on_stop);
        assert_eq!(Choice::AgentList.next("project"), "all", "the last word wraps to the first");
        assert!(write_field(&path, Field::ProjectRows, "-1").unwrap_err().contains("0"));
        done(&path);
    }

    #[test]
    fn every_scope_and_group_the_list_can_be_in_reads_back_as_written() {
        use super::super::model::Choice;
        use mu_base::config::{AgentGroup, AgentScope, Word};
        let path = file("shape", "");
        for (word, scope) in AgentScope::WORDS {
            write_choice(&path, Choice::AgentList, scope.word()).unwrap();
            assert_eq!((read(&path).1.gui.agent_list, scope.word()), (*scope, *word));
        }
        for (word, group) in AgentGroup::WORDS {
            write_choice(&path, Choice::AgentGroup, group.word()).unwrap();
            let (_, cfg) = read(&path);
            assert_eq!((cfg.gui.agent_group, group.word()), (*group, *word));
            assert_eq!(cfg.gui.agent_list, AgentScope::Project, "the scope written last is untouched");
        }
        done(&path);
    }

    #[test]
    fn a_first_notification_switch_writes_the_others_as_they_are_in_effect() {
        let path = file("notify", "[bell]\nturn_end = false\n");
        // With no [notify] table, [bell] decides: turn_end is off, request is on.
        write_switch(&path, Switch::Notify(NotifyKind::JobDone), true).unwrap();
        let (text, _) = read(&path);
        assert!(text.contains("[bell]") && text.contains("[notify]"), "{text}");
        // `MuConfig` skips [notify] (the loader fills it), so read the table itself.
        let table: toml::Table = toml::from_str(&text).unwrap();
        let notify: MuNotify = table["notify"].clone().try_into().unwrap();
        assert_eq!(notify, MuNotify { turn_end: false, job_done: true, ..MuNotify::default() });
        done(&path);
    }

    #[test]
    fn a_later_notification_switch_writes_its_own_key_only() {
        let path = file("notify-own", "[notify]\nrequest = false\nturn_end = true\n");
        // Another client changed the file after the window read it: only the one key changes.
        write_switch(&path, Switch::Notify(NotifyKind::Locked), true).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let table: toml::Table = toml::from_str(&text).unwrap();
        let notify = table["notify"].as_table().unwrap();
        assert_eq!(notify.len(), 3, "{text}");
        assert_eq!(notify["request"].as_bool(), Some(false));
        assert_eq!(notify["locked"].as_bool(), Some(true));
        done(&path);
    }

    #[test]
    fn a_number_is_written_after_its_validator_and_a_refused_one_writes_nothing() {
        let path = file("number", "[status]\nwrap = true\n");
        write_field(&path, Field::WarnPercent, " 40 ").unwrap();
        write_field(&path, Field::ErrTokens, "600000").unwrap();
        write_field(&path, Field::TextCut, "5").unwrap();
        let (text, cfg) = read(&path);
        assert!(text.contains("wrap = true"));
        assert_eq!((cfg.status.warn_percent, cfg.status.err_tokens), (40.0, 600_000));
        assert_eq!(cfg.display.text_cut, Some(5));

        let before = text;
        assert_eq!(
            write_field(&path, Field::ErrPercent, "150").unwrap_err(),
            "Enter a percentage above 0 and up to 100."
        );
        assert_eq!(write_field(&path, Field::WarnTokens, "0").unwrap_err(), "Enter at least 1 token.");
        assert!(write_field(&path, Field::DiffCut, "forty").unwrap_err().contains("not a whole number of lines"));
        assert!(write_field(&path, Field::BashTail, "0").unwrap_err().contains("at least 1 line"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        done(&path);
    }

    #[test]
    fn a_theme_and_a_keys_entry_are_written_and_removed() {
        let path = file("keys", "[theme]\nsource = \"nord\"\n");
        write_theme(&path, "tokyo-night").unwrap();
        write_keys(&path, &Change { ctx: "chat", name: "reply", chords: Some(vec!["ctrl+j".into()]) }).unwrap();
        write_keys(&path, &Change { ctx: "jobs", name: "kill", chords: Some(vec![]) }).unwrap();
        let (_, cfg) = read(&path);
        assert_eq!(cfg.theme.source, "tokyo-night");
        assert_eq!(cfg.keys.0["chat"]["reply"].chords(), ["ctrl+j"]);
        assert!(cfg.keys.0["jobs"]["kill"].chords().is_empty());
        write_keys(&path, &Change { ctx: "chat", name: "reply", chords: None }).unwrap();
        let (text, cfg) = read(&path);
        assert!(!cfg.keys.0.get("chat").is_some_and(|t| t.contains_key("reply")), "{text}");
        assert!(text.contains("[theme]"));
        done(&path);
    }

    #[test]
    fn the_validators_take_only_the_bounds_the_loader_takes() {
        assert_eq!(percent("100"), Ok(100.0));
        assert!(percent("0").is_err() && percent("-1").is_err() && percent("NaN").is_err() && percent("inf").is_err());
        assert_eq!(tokens("1"), Ok(1));
        assert!(tokens("0").is_err() && tokens("1.5").is_err());
        assert_eq!(lines("1"), Ok(1));
        assert!(lines("0").is_err());
    }
}
