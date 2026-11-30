//! Images and files into the composer: an image on the clipboard (Ctrl+V, Cmd+V), files dropped on the tile, and
//! `/image` and `/upload` (the OS file chooser when bare). Reading and storing are off the UI thread.

use super::SessionView;
use crate::guard;
use gpui::{ClipboardEntry, Context, PathPromptOptions, Window};
use mu_base::message::Image;
use std::path::PathBuf;

/// What a file became: a picture the composer attaches, a path it quotes, or why it could not be read.
enum Taken {
    Image(Image),
    Path(PathBuf),
    Failed(String),
}

fn is_picture(path: &std::path::Path) -> bool {
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
    matches!(ext.as_deref(), Some("png" | "jpg" | "jpeg" | "gif" | "webp"))
}

impl SessionView {
    /// Cmd+V or Ctrl+V with a picture and no text on the clipboard: attaches the picture. `false` when the
    /// clipboard holds anything else, and the paste is the composer's.
    pub(super) fn paste_image(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.composer.read(cx).has_focus(window, cx) {
            return false;
        }
        let Some(item) = cx.read_from_clipboard() else { return false };
        if item.text().is_some() {
            return false;
        }
        let Some(bytes) = item.into_entries().find_map(|e| match e {
            ClipboardEntry::Image(i) => Some(i.bytes),
            _ => None,
        }) else {
            return false;
        };
        let stored = guard::spawn(cx.background_executor(), move || mu_base::image::from_bytes(bytes));
        cx.spawn_in(window, async move |this, cx| {
            let stored = stored.await;
            let _ = this.update_in(cx, |this, window, cx| match stored {
                Ok(img) => this.composer.update(cx, |c, cx| c.attach_image(img, window, cx)),
                Err(e) => this.error(&format!("image: {e}")),
            });
        })
        .detach();
        true
    }

    /// Files from a drop, the chooser or a command: pictures are attached and other files are quoted by path, which
    /// an agent on this machine reads where they are.
    pub(super) fn attach_files(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        let remote = self.host_name != mu_common::host::name();
        let taken = guard::spawn(cx.background_executor(), move || {
            paths
                .into_iter()
                .map(|p| {
                    if is_picture(&p) {
                        match mu_base::image::load(&p) {
                            Ok(img) => Taken::Image(img),
                            Err(e) => Taken::Failed(format!("{}: {e}", p.display())),
                        }
                    } else {
                        Taken::Path(p)
                    }
                })
                .collect::<Vec<_>>()
        });
        cx.spawn_in(window, async move |this, cx| {
            let taken = taken.await;
            let _ = this.update_in(cx, |this, window, cx| {
                for t in taken {
                    match t {
                        Taken::Image(img) => this.composer.update(cx, |c, cx| c.attach_image(img, window, cx)),
                        Taken::Path(p) if remote => this.error(&format!(
                            "{} is a file on this machine; sending it to an agent on {} is not in the app yet",
                            p.display(),
                            this.host_name
                        )),
                        Taken::Path(p) => {
                            let text = format!("{} ", p.display());
                            this.composer.update(cx, |c, cx| c.paste(&text, window, cx));
                        }
                        Taken::Failed(e) => this.error(&format!("image: {e}")),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The OS file chooser; what it returns is attached.
    pub(super) fn choose_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            match chosen.await {
                Ok(Ok(Some(paths))) => {
                    let _ = this.update_in(cx, |this, window, cx| this.attach_files(paths, window, cx));
                }
                Ok(Err(e)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.error(&format!("cannot open the file chooser: {e}"));
                        cx.notify();
                    });
                }
                // Cancelled, or the chooser went away.
                Ok(Ok(None)) | Err(_) => {}
            }
        })
        .detach();
    }

    /// `/image` and `/upload`: the files named, or the chooser when none is.
    pub(super) fn attach_command(&mut self, arg: &str, window: &mut Window, cx: &mut Context<Self>) {
        if arg.is_empty() {
            return self.choose_files(window, cx);
        }
        let home = mu_common::paths::home();
        let path = mu_common::paths::expand_tilde(arg, &home).unwrap_or_else(|| self.cwd.join(arg));
        self.attach_files(vec![path], window, cx);
    }
}
