//! The memory editor tile: one memory file open in the app, edited in the text engine
//! (`composer::input`), saved to the host with `write_file`, and opened in an external program by an action. The file
//! is read and written through the host's files (`plans`), and the usage line comes from the memory plugin.
use super::composer::input::Input;
use super::plan::call;
use super::{ViewCtx, button, card, dim, meta, separator, ui};
use crate::bridge::HostProxy;
use crate::theme::{Theme, metrics, ty};
use crate::ux::press;
use crate::zoom::pt;
use gpui::prelude::*;
use gpui::{AnyElement, App, Window, div};
use mu_front::host::memory::{PLUGIN_REQUEST, PluginRequest};
use mu_front::host::plans::{READ_FILE, ReadFile, WRITE_FILE, WriteFile};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Git and the plugin's writes can take a moment (the TUI's timeout).
const TIMEOUT_SECS: u64 = 10;

/// What a button of the editor asks the session to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Write the editor's text to the file on the host.
    Save,
    /// Open the file in the OS's editor (or a GUI `$VISUAL`) and read it back when that program quits.
    OpenExternal,
}

/// The caller's answer to a button press.
pub type Press = Rc<dyn Fn(Outcome, &mut Window, &mut App)>;

/// The file open in the editor: its name, and the line above its text (where it lives and how full it is).
pub struct Doc {
    pub name: String,
    pub place: String,
}

/// A memory file as the plugin lists it (`memory/files`): its label, its path, and its size against its cap in bytes.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct MemoryFile {
    pub label: String,
    pub path: PathBuf,
    pub size: u64,
    pub cap: u64,
}

impl Doc {
    /// The editor's heading for `path`, with its usage from `files` when the plugin listed it.
    pub fn of(path: &Path, files: &[MemoryFile]) -> Doc {
        // gate: allow(swallowed-error) a path without a name or parent shows none: an empty string
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        // gate: allow(swallowed-error) a path without a name or parent shows none: an empty string
        let dir = path.parent().map(|p| p.display().to_string()).unwrap_or_default();
        let usage = files.iter().find(|f| f.path == path).map(|f| format!(" · {}/{}", f.size, f.cap));
        // gate: allow(swallowed-error) a file the plugin did not list shows no usage: an empty string
        let usage = usage.unwrap_or_default();
        Doc { name, place: format!("{dir}{usage}") }
    }
}

pub fn view(c: &ViewCtx, doc: &Doc, input: &Input, press: &Press) -> AnyElement {
    let t: &Theme = c.t;
    let heading = div()
        .flex()
        .items_center()
        .gap(pt(metrics::GRID))
        .min_w_0()
        .child(ui(t).flex_none().font_weight(ty::BODY.emphasized).child("Memory"))
        .child(press::truncated("memory-name", ui(t).child(doc.name.clone()), doc.name.clone()));
    let header = div()
        .flex()
        .flex_col()
        .gap(pt(metrics::GRID))
        .p(pt(metrics::PAD))
        .child(heading)
        .child(meta(t).child(doc.place.clone()));
    let page =
        card(t).id("memory-editor").flex_1().min_h_0().m(pt(metrics::PAD)).p(pt(metrics::PAD)).child(input.element(
            true,
            |_| div(),
            |_, _, _| false,
        ));
    let (external, save) = (press.clone(), press.clone());
    let save_key = if cfg!(target_os = "macos") { "s-s" } else { "C-s" };
    let external_key = match c.hint_label(&mu_front::keymap::EDIT_EXTERNAL) {
        Some(label) => super::key_hint_inline(t, &label),
        None => super::shortcut(t, "C-g"),
    };
    let save_hint = match c.hint_label(&mu_front::keymap::MEMORY_SAVE) {
        Some(label) => super::key_hint_inline(t, &label),
        None => super::shortcut(t, save_key),
    };
    let footer = div()
        .flex()
        .justify_end()
        .items_center()
        .gap(pt(metrics::STACK))
        .px(pt(metrics::PAD))
        .pb(pt(metrics::PAD))
        .child(press::pressable_fill(
            "memory-external",
            // gate: allow(raw-button) full-page text editor footer where Tab edits text; buttons carry explicit shortcuts
            button(t, "Open in External Editor", false).gap(pt(metrics::GRID)).child(external_key),
            None,
            press::KeyRoute::Bind(&mu_front::keymap::EDIT_EXTERNAL),
            move |_, w, cx| external(Outcome::OpenExternal, w, cx),
        ))
        .child(press::pressable_fill(
            "memory-save",
            // gate: allow(raw-button) full-page text editor footer where Tab edits text; buttons carry explicit shortcuts
            button(t, "Save", true).gap(pt(metrics::GRID)).child(save_hint.text_color(t.on_selection)),
            None,
            press::KeyRoute::Nav("Cmd+S / Ctrl+S"),
            move |_, w, cx| save(Outcome::Save, w, cx),
        ));
    let root = div().flex().flex_col().size_full().child(header).child(separator(t)).child(page).child(footer);
    dim(c, root).into_any_element()
}

/// The file's text, from the host (a file nothing was written to yet reads as empty).
pub async fn load(host: &HostProxy, path: &Path) -> Result<String, String> {
    call(host, READ_FILE, &ReadFile { path: path.into(), missing_ok: true }).await
}

/// Writes the file's text on the host.
pub async fn save(host: &HostProxy, path: &Path, text: String) -> Result<(), String> {
    call::<_, Value>(host, WRITE_FILE, &WriteFile { path: path.into(), text }).await.map(drop)
}

/// The memory files and their usage, as the plugin lists them for `cwd`.
pub async fn files(host: &HostProxy, cwd: &Path) -> Result<Vec<MemoryFile>, String> {
    let req = PluginRequest {
        plugin: "memory".into(),
        method: "memory/files".into(),
        params: json!({ "cwd": cwd }),
        timeout_secs: TIMEOUT_SECS,
    };
    let reply: Value = call(host, PLUGIN_REQUEST, &req).await?;
    parse_files(reply)
}

/// The `files` of a `memory/files` reply.
fn parse_files(reply: Value) -> Result<Vec<MemoryFile>, String> {
    serde_json::from_value(reply["files"].clone()).map_err(|e| format!("memory/files: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_lists_the_files_with_their_usage() {
        let reply = json!({
            "files": [
                {"label": "User memory", "path": "/m/user.md", "size": 1204, "cap": 8000},
                {"label": "This repository", "path": "/m/repo.md", "size": 3390, "cap": 8000}
            ],
            "notes": [],
            "history": true,
            "review": false,
            "queue": 0
        });
        let files = parse_files(reply).unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!((files[0].label.as_str(), files[0].size), ("User memory", 1204));
    }

    #[test]
    fn a_reply_without_files_is_an_error_not_an_empty_list() {
        assert!(parse_files(json!({"notes": []})).is_err());
    }

    #[test]
    fn the_heading_names_the_file_and_shows_its_usage_when_listed() {
        let files = [MemoryFile { label: "User".into(), path: "/m/user.md".into(), size: 1204, cap: 8000 }];
        let listed = Doc::of(Path::new("/m/user.md"), &files);
        assert_eq!((listed.name.as_str(), listed.place.as_str()), ("user.md", "/m · 1204/8000"));
        let unlisted = Doc::of(Path::new("/m/notes/x.md"), &files);
        assert_eq!(unlisted.place, "/m/notes");
    }
}
