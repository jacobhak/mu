//! Debug-build guards for what must not happen on the UI thread:
//! a frame's render sends nothing to a host, and the UI thread blocks on no file and no program. The calls that
//! would are made through the helpers of this crate, which ask here first; a violation panics in a debug build and in
//! the tests, so the test that draws a window finds it, and costs nothing in a release build.
//!
//! GPUI's test executor runs a background task on the test's own thread, so "the UI thread" is not told by the thread
//! alone: work meant for the background runs under `background` (or is started with `spawn`), which says so.

use gpui::{BackgroundExecutor, Task};
use std::cell::Cell;

thread_local! {
    /// Inside a render (`Render`): how many are open.
    static RENDERING: Cell<u32> = const { Cell::new(0) };
    /// This thread is the UI thread: it never blocks (`mark_ui_thread`).
    static UI: Cell<bool> = const { Cell::new(false) };
    /// Inside work that belongs on a background thread (`background`): how many are open.
    static BACKGROUND: Cell<u32> = const { Cell::new(0) };
}

/// A render is running until this is dropped.
pub struct Render(());

impl Render {
    pub fn begin() -> Self {
        RENDERING.with(|r| r.set(r.get() + 1));
        Render(())
    }
}

impl Drop for Render {
    fn drop(&mut self) {
        RENDERING.with(|r| r.set(r.get().saturating_sub(1)));
    }
}

/// A host call or a send to an agent: not from a render.
pub fn host_send() {
    debug_assert!(RENDERING.with(Cell::get) == 0, "a host call or a command was sent from inside a render");
}

/// This thread is the one the windows run on.
pub fn mark_ui_thread() {
    UI.with(|u| u.set(true));
}

/// The caller reads or writes a file, or starts a program, and waits for it: not on the UI thread, and never inside
/// a render (which is on it, and also in the tests that draw a window).
#[track_caller]
pub fn blocking(what: &str) {
    debug_assert!(
        RENDERING.with(Cell::get) == 0,
        "{what} blocks a render: a frame reads no file and starts no program"
    );
    debug_assert!(
        !UI.with(Cell::get) || BACKGROUND.with(Cell::get) > 0,
        "{what} blocks the UI thread: run it on the background executor (`guard::spawn`)"
    );
}

/// `path.is_file()`, asked from background work.
#[track_caller]
pub fn is_file(path: &std::path::Path) -> bool {
    blocking("probing a path");
    path.is_file()
}

/// `path.is_dir()`, asked from background work.
#[track_caller]
pub fn is_dir(path: &std::path::Path) -> bool {
    blocking("probing a path");
    path.is_dir()
}

/// Runs `f`, which blocks, as background work: on a thread of the background executor, or in a test, on the test's.
pub fn background<T>(f: impl FnOnce() -> T) -> T {
    struct Leave;
    impl Drop for Leave {
        fn drop(&mut self) {
            BACKGROUND.with(|b| b.set(b.get().saturating_sub(1)));
        }
    }
    BACKGROUND.with(|b| b.set(b.get() + 1));
    let _leave = Leave;
    f()
}

/// `f` on the background executor.
pub fn spawn<T: Send + 'static>(executor: &BackgroundExecutor, f: impl FnOnce() -> T + Send + 'static) -> Task<T> {
    executor.spawn(async move { background(f) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[should_panic(expected = "inside a render")]
    fn a_send_inside_a_render_is_found() {
        let _frame = Render::begin();
        host_send();
    }

    #[test]
    fn a_send_outside_one_is_fine() {
        {
            let _frame = Render::begin();
        }
        host_send();
    }

    #[test]
    #[should_panic(expected = "blocks the UI thread")]
    fn blocking_on_the_ui_thread_is_found() {
        mark_ui_thread();
        blocking("a read");
    }

    #[test]
    #[should_panic(expected = "blocks a render")]
    fn blocking_inside_a_render_is_found() {
        let _frame = Render::begin();
        blocking("a read");
    }

    #[test]
    fn a_path_probe_is_guarded_like_a_read() {
        mark_ui_thread();
        assert!(std::panic::catch_unwind(|| is_dir(std::path::Path::new("."))).is_err());
        assert!(background(|| is_dir(std::path::Path::new("."))));
    }

    #[test]
    fn blocking_as_background_work_is_fine() {
        mark_ui_thread();
        background(|| blocking("a read"));
    }
}
