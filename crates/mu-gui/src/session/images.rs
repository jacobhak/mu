//! Images and files into the composer: an image on the clipboard (Ctrl+V, Cmd+V), files dropped on the tile, and
//! `/image` and `/upload` (the OS file chooser when bare). Reading and storing are off the UI thread.
//! (`let _ = this.update_in(..)`: the error is the session having closed while the file was read.)

use super::SessionView;
use crate::guard;
use crate::ux;
use base64::Engine as _;
use gpui::{ClipboardEntry, Context, PathPromptOptions, Window};
use mu_base::message::Image;
use mu_front::host::files::{STREAM_FILE_MAX, WRITE_BYTES, WriteBytes};
use mu_front::host::{decode, encode};
use std::path::PathBuf;

/// What a file became: a picture the composer attaches, a path it quotes, or why it could not be read.
enum Taken {
    Image(Image),
    Path(PathBuf),
    Failed(String),
}

pub(crate) fn is_picture(path: &std::path::Path) -> bool {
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
        let home = self.home.clone();
        let stored = guard::spawn(cx.background_executor(), move || mu_base::image::from_bytes_in(&home, bytes));
        cx.spawn_in(window, async move |this, cx| {
            let stored = stored.await;
            ux::gone::update_in(&this, cx, |this, window, cx| match stored {
                Ok(img) => this.composer.update(cx, |c, cx| c.attach_image(img, window, cx)),
                Err(e) => this.error(&format!("Image: {e}")),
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
        let home = self.home.clone();
        let taken = guard::spawn(cx.background_executor(), move || {
            paths
                .into_iter()
                .map(|p| {
                    if is_picture(&p) {
                        match mu_base::image::load_in(&home, &p) {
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
            ux::gone::update_in(&this, cx, |this, window, cx| {
                for t in taken {
                    match t {
                        Taken::Image(img) => this.composer.update(cx, |c, cx| c.attach_image(img, window, cx)),
                        Taken::Path(p) if remote => this.upload(p, window, cx),
                        Taken::Path(p) => {
                            let text = format!("{} ", p.display());
                            this.composer.update(cx, |c, cx| c.paste(&text, window, cx));
                        }
                        Taken::Failed(e) => this.error(&format!("Image: {e}")),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// A file of this machine for an agent on another one: it is written to the session's `local://uploads/`, and
    /// its `local://` name goes into the composer.
    fn upload(&mut self, file: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(host) = self.host.clone() else { return self.error("Not connected: the file cannot be sent") };
        let Some(local_dir) = self.agent.status.local_dir.clone() else {
            return self.error("No session directory: send a message first");
        };
        let clean: String = file
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '-' })
            .collect();
        let name = format!("{}-{}", &uuid::Uuid::new_v4().simple().to_string()[..8], clean.trim_start_matches('.'));
        let dest = PathBuf::from(local_dir).join("uploads").join(&name);
        let uri = format!("local://uploads/{name}");
        let source = file.clone();
        let read = guard::spawn(cx.background_executor(), move || -> Result<String, String> {
            guard::blocking("reading a file to send");
            let meta = std::fs::metadata(&source).map_err(|e| format!("{}: {e}", source.display()))?;
            if !meta.is_file() {
                return Err(format!("{} is not a file", source.display()));
            }
            if meta.len() > STREAM_FILE_MAX {
                return Err(format!("{} is larger than {} MiB", source.display(), STREAM_FILE_MAX >> 20));
            }
            let bytes = std::fs::read(&source).map_err(|e| format!("{}: {e}", source.display()))?;
            Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
        });
        cx.spawn_in(window, async move |this, cx| {
            let sent = match read.await {
                Ok(data_b64) => {
                    let args = WriteBytes { path: dest, data_b64 };
                    decode::<()>(host.call(WRITE_BYTES, encode(&args)).await)
                }
                Err(e) => Err(e),
            };
            ux::gone::update_in(&this, cx, |this, window, cx| {
                match sent {
                    Ok(()) => {
                        let text = format!("{uri} ");
                        this.composer.update(cx, |c, cx| c.paste(&text, window, cx));
                        this.notice(&format!("Uploaded {}", file.display()));
                    }
                    Err(e) => this.error(&format!("Upload: {e}")),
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
                    ux::gone::update_in(&this, cx, |this, window, cx| this.attach_files(paths, window, cx));
                }
                Ok(Err(e)) => {
                    ux::gone::update(&this, cx, |this, cx| {
                        this.error(&format!("Cannot open the file chooser: {e}"));
                        cx.notify();
                    });
                }
                // Cancelled, or the chooser went away.
                // gate: allow(swallowed-error) a cancel is a choice, and a chooser that went away has no one to tell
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
