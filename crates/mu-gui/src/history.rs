//! The prompt history, once per app: `history.jsonl` is read in the background when the app starts into one store that
//! every tile's composer reads from and appends to, so tiles never diverge and no tile reads the file itself.
//! Appends are written in the background, in order.

use crate::guard;
use crate::ux;
use gpui::{App, BackgroundExecutor, Global};
use mu_front::composer::history::{self, HISTORY_MAX};
use std::cell::RefCell;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

/// The store, shared by the composers: a global the app sets at start (`install`).
#[derive(Clone)]
pub struct Store(Rc<RefCell<Inner>>);

impl Global for Store {}

struct Inner {
    path: Option<PathBuf>,
    prompts: Vec<String>,
    /// Counts the changes, so a composer finds out that its copy is old.
    version: u64,
    /// Prompts written before the file was read: they go after what it holds.
    loaded: bool,
    /// Appends wait for each other, so the file keeps the order the prompts were written in.
    writing: Arc<Mutex<()>>,
}

impl Store {
    /// A store over `path`, empty until `fill`. `None` keeps nothing on disk (a scene, a test).
    pub fn new(path: Option<PathBuf>) -> Self {
        Self(Rc::new(RefCell::new(Inner {
            path,
            prompts: Vec::new(),
            version: 0,
            loaded: false,
            writing: Arc::new(Mutex::new(())),
        })))
    }

    /// The app's store: the one `install` set, else one that keeps nothing.
    pub fn of(cx: &App) -> Self {
        cx.try_global::<Store>().cloned().unwrap_or_else(|| Store::new(None))
    }

    /// Sets the store and starts reading the file in the background.
    pub fn install(cx: &mut App, path: PathBuf) {
        let store = Store::new(Some(path.clone()));
        cx.set_global(store.clone());
        let read = guard::spawn(cx.background_executor(), move || history::read(Some(&path)));
        cx.spawn(async move |cx| {
            let prompts = read.await;
            cx.update(|cx| {
                store.fill(prompts);
                // gate: allow(whole-window-redraw) once, when the history file has been read, so every composer sees it
                cx.refresh_windows();
            });
        })
        .detach();
    }

    /// The file's prompts arrived: what was written meanwhile goes after them.
    pub fn fill(&self, mut prompts: Vec<String>) {
        let mut s = self.0.borrow_mut();
        if s.loaded {
            return;
        }
        prompts.append(&mut s.prompts);
        let skip = prompts.len().saturating_sub(HISTORY_MAX);
        prompts.drain(..skip);
        s.prompts = prompts;
        s.loaded = true;
        s.version += 1;
    }

    /// The prompts and their version, when the caller's `seen` version is not the current one.
    pub fn since(&self, seen: u64) -> Option<(Vec<String>, u64)> {
        let s = self.0.borrow();
        (s.version != seen).then(|| (s.prompts.clone(), s.version))
    }

    /// Records a prompt submitted in `cwd`, and appends it to the file in the background.
    pub fn record(&self, text: &str, cwd: &str, executor: &BackgroundExecutor) {
        let (path, lock) = {
            let mut s = self.0.borrow_mut();
            if s.prompts.last().is_some_and(|p| p == text) {
                return;
            }
            s.prompts.push(text.to_owned());
            if s.prompts.len() > HISTORY_MAX {
                s.prompts.remove(0);
            }
            s.version += 1;
            (s.path.clone(), s.writing.clone())
        };
        let Some(path) = path else { return };
        let row = {
            let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            serde_json::json!({ "text": text, "cwd": cwd, "ts": ts })
        };
        guard::spawn(executor, move || {
            let _turn = lock.lock().unwrap_or_else(|e| e.into_inner());
            append(&path, &row);
        })
        .detach();
    }
}

/// One row, best effort: history must not get in the way of the prompt. Prompts are private text.
fn append(path: &Path, row: &serde_json::Value) {
    guard::blocking("appending to the prompt history");
    // gate: allow(swallowed-error) history is best effort: a failed write must not get in the way of the prompt
    if let Ok(mut file) = mu_common::fs::open_private_append(path) {
        ux::best_effort(writeln!(file, "{row}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompts_written_before_the_file_arrives_go_after_it_and_a_second_fill_changes_nothing() {
        let store = Store::new(None);
        let seen = store.since(u64::MAX).unwrap().1;
        {
            let mut s = store.0.borrow_mut();
            s.prompts.push("new".into());
            s.version += 1;
        }
        store.fill(vec!["old".into(), "older".into()]);
        let (prompts, version) = store.since(seen).unwrap();
        assert_eq!(prompts, ["old", "older", "new"]);
        store.fill(vec!["again".into()]);
        assert!(store.since(version).is_none(), "the file is read once");
    }
}
