//! `/memory`: the memory plugin's files, notes, history, a commit's diff and its revert, with the plugin calls the TUI
//! makes (`plugin_request`). A file opens in the app's memory editor (a tile, which saves through the host's files).
use super::{Act, Ask, Pending, Pick, Setup, login};
use crate::ux::Confirmed;
use crate::views::setup::{Row, memory};
use mu_front::host::memory::{PLUGIN_REQUEST, PluginRequest};
use serde_json::{Value, json};
use std::path::PathBuf;

/// Git and the plugin's writes can take a moment; a request that runs longer is reported.
const TIMEOUT_SECS: u64 = 10;
const LOG_LIMIT: u64 = 50;

/// The screen on show, and what its rows stand for.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Screen {
    /// A file or note to open, or History.
    Files(Vec<Target>),
    /// The commits, newest first, by id.
    History(Vec<String>),
    /// One commit's diff.
    Diff(String),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Target {
    File(PathBuf),
    History,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Call {
    Files,
    Log,
    Show(String),
    Revert(String),
}

fn text(v: &Value, key: &str) -> String {
    // gate: allow(swallowed-error) a field the plugin left out is shown blank
    v[key].as_str().unwrap_or_default().to_string()
}

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

fn trunc(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n.saturating_sub(1)).collect::<String>())
    }
}

impl Setup {
    fn plugin(&mut self, call: Call, method: &'static str, params: Value) -> Vec<Act> {
        let args = PluginRequest { plugin: "memory".into(), method: method.into(), params, timeout_secs: TIMEOUT_SECS };
        let args = serde_json::to_value(args).unwrap_or(Value::Null);
        self.ask(Pending::Memory(call), PLUGIN_REQUEST, args)
    }

    /// `/memory`: the entry files and notes, then History.
    pub(super) fn memory_start(&mut self) -> Vec<Act> {
        let cwd = self.cwd.clone();
        self.plugin(Call::Files, "memory/files", json!({ "cwd": cwd }))
    }

    fn memory_history(&mut self) -> Vec<Act> {
        self.plugin(Call::Log, "memory/log", json!({ "limit": LOG_LIMIT }))
    }

    /// The memory plugin's failure, said as the TUI says it.
    fn memory_failed(&mut self, e: String) -> Vec<Act> {
        vec![Act::Fail(format!("memory: {e}"))]
    }

    pub(super) fn memory_reply(&mut self, call: Call, r: Result<Value, String>) -> Vec<Act> {
        match call {
            Call::Files => match r {
                Ok(v) => {
                    self.show_memory(&v);
                    Vec::new()
                }
                Err(e) => self.memory_failed(e),
            },
            Call::Log => match r {
                Ok(v) => self.show_history(&v),
                Err(e) => self.memory_failed(e),
            },
            Call::Show(sha) => match r {
                Ok(v) => {
                    self.show_commit(&sha, &text(&v, "text"));
                    Vec::new()
                }
                Err(e) => self.memory_failed(e),
            },
            Call::Revert(sha) => match r {
                Ok(_) => {
                    let mut acts = vec![Act::Say(format!("reverted commit {}", short(&sha)))];
                    acts.extend(self.memory_history());
                    acts
                }
                Err(e) => self.memory_failed(format!("could not revert {}: {e}", short(&sha))),
            },
        }
    }

    /// The picker: the two entry files, the notes, then History, with the review state above.
    fn show_memory(&mut self, v: &Value) {
        let (mut rows, mut targets): (Vec<Row>, Vec<Target>) = (Vec::new(), Vec::new());
        for f in v["files"].as_array().into_iter().flatten() {
            let (size, cap) = (f["size"].as_u64().unwrap_or(0), f["cap"].as_u64().unwrap_or(0));
            rows.push(login::row(&text(f, "label"), &format!("{size}/{cap}"), false));
            targets.push(Target::File(text(f, "path").into()));
        }
        for n in v["notes"].as_array().into_iter().flatten() {
            rows.push(login::row(&text(n, "slug"), &text(n, "description"), false));
            targets.push(Target::File(text(n, "path").into()));
        }
        let detail = if v["history"].as_bool().unwrap_or(false) {
            // gate: allow(plural-count) LOG_LIMIT is a constant above one
            format!("last {LOG_LIMIT} commits")
        } else {
            "no commits yet".into()
        };
        rows.push(login::row("History", &detail, false));
        targets.push(Target::History);
        let review = if v["review"].as_bool() == Some(true) { "on" } else { "off" };
        let context = format!("review {review} · {} queued", v["queue"].as_u64().unwrap_or(0));
        self.show(memory::picker(rows, &context, None), Pick::Memory(Screen::Files(targets)));
    }

    fn show_history(&mut self, v: &Value) -> Vec<Act> {
        if !v["history"].as_bool().unwrap_or(false) {
            return vec![Act::Say("no memory history yet: nothing has been written, or git is missing".into())];
        }
        let (mut rows, mut shas) = (Vec::new(), Vec::new());
        for c in v["commits"].as_array().into_iter().flatten() {
            let sha = text(c, "sha");
            let message = text(c, "message");
            // gate: allow(swallowed-error) a commit without a message shows an empty subject
            let first = message.lines().next().unwrap_or_default();
            let files: Vec<&str> = c["files"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            let detail = format!("{} · {}", text(c, "time"), trunc(&files.join(", "), 60));
            rows.push(login::row(&format!("{} {}", short(&sha), trunc(first, 70)), &detail, false));
            shas.push(sha);
        }
        if rows.is_empty() {
            return vec![Act::Say("no memory history yet".into())];
        }
        self.show(memory::history(rows, None), Pick::Memory(Screen::History(shas)));
        Vec::new()
    }

    /// `git show --format=%s%n%aI%n --stat --patch`: the subject, the date, the stat, then the patch.
    fn show_commit(&mut self, sha: &str, shown: &str) {
        // gate: allow(swallowed-error) a commit without a subject, stat or file name shows those blank
        let subject = shown.lines().next().unwrap_or_default();
        let stat = shown
            .lines()
            .find(|l| l.contains(" changed"))
            .map(|l| l.trim().replace("(+)", "").replace("(-)", ""))
            // gate: allow(swallowed-error) a commit without a stat line shows it blank
            .unwrap_or_default();
        let at = shown.lines().position(|l| l.starts_with("--- ")).unwrap_or(0);
        let diff: String = shown.lines().skip(at).map(|l| format!("{l}\n")).collect();
        // gate: allow(swallowed-error) a commit without a file header shows the name blank
        let name = shown.lines().find_map(|l| l.strip_prefix("+++ b/")).map(str::to_string).unwrap_or_default();
        let title = format!("{} {}", short(sha), subject);
        self.show(memory::commit(&title, &stat, &name, &diff, None), Pick::Memory(Screen::Diff(sha.into())));
    }

    /// A row chosen: a file opens in the editor, History reads the log, a commit shows its diff, and the diff's Done
    /// goes back to the commits.
    pub(super) fn memory_choose(&mut self, screen: Screen, i: usize) -> Vec<Act> {
        match screen {
            Screen::Files(targets) => match targets.get(i) {
                Some(Target::File(path)) => vec![Act::OpenMemory(path.clone())],
                Some(Target::History) => self.memory_history(),
                None => Vec::new(),
            },
            Screen::History(shas) => match shas.get(i).cloned() {
                Some(sha) => self.plugin(Call::Show(sha.clone()), "memory/show", json!({ "sha": sha })),
                None => Vec::new(),
            },
            Screen::Diff(_) => self.memory_history(),
        }
    }

    /// Esc: a diff goes back to the commits, the commits to the files; the files close.
    pub(super) fn memory_back(&mut self, screen: Screen) -> Vec<Act> {
        match screen {
            Screen::Diff(_) => self.memory_history(),
            Screen::History(_) => self.memory_start(),
            Screen::Files(_) => {
                self.screen = None;
                Vec::new()
            }
        }
    }

    /// The commits and a diff take letters as keys (`r`), so their list is not filtered by typing.
    pub(super) fn memory_keys(&self) -> bool {
        matches!(self.pick, Some(Pick::Memory(Screen::History(_) | Screen::Diff(_))))
    }

    /// `r` on the commits or in a diff reverts the commit shown or highlighted.
    pub(super) fn memory_key(&mut self, c: &str) -> Vec<Act> {
        if c != "r" {
            return Vec::new();
        }
        let sha = match (&self.pick, &self.screen) {
            (Some(Pick::Memory(Screen::History(shas))), Some(crate::views::setup::Panel::List(l))) => {
                shas.get(l.selected).cloned()
            }
            (Some(Pick::Memory(Screen::Diff(sha))), _) => Some(sha.clone()),
            _ => None,
        };
        match sha {
            Some(sha) => {
                let title = format!("Revert commit {}?", short(&sha));
                let detail = "A new commit undoes it. The memory files change.".to_string();
                self.ask_alert(Ask::RevertMemory(sha), title, detail, "Revert")
            }
            None => Vec::new(),
        }
    }

    pub(super) fn memory_revert(&mut self, sha: String, _: Confirmed) -> Vec<Act> {
        self.plugin(Call::Revert(sha.clone()), "memory/revert", json!({ "sha": sha }))
    }
}
