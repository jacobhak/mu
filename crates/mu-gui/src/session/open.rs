//! `/open`: a copy of a file of the agent's machine, in the editor when it is text and in the system's app otherwise.
//! Changes to the copy are not sent back.

use super::SessionView;
use crate::guard;
use crate::ux;
use base64::Engine as _;
use gpui::{Context, Window};
use mu_front::child::{ChildThen, RunChild};
use mu_front::host::files::{READ_BYTES, ReadBytes, ReadReply, STREAM_FILE_MAX};
use mu_front::host::{decode, encode};
use std::path::{Path, PathBuf};

use mu_base::artifact::SNIFF;
pub(crate) use mu_front::open::NEVER_OPEN;

/// The first 8 KiB has no NUL and is UTF-8, allowing the cut to fall inside a character.
fn is_text(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(SNIFF)];
    if head.contains(&0) {
        return false;
    }
    match std::str::from_utf8(head) {
        Ok(_) => true,
        Err(e) => e.error_len().is_none() && head.len() < bytes.len(),
    }
}

/// `path:12` and `path:12:3` name the file.
fn without_line(arg: &str) -> &str {
    let mut rest = arg;
    for _ in 0..2 {
        match rest.rsplit_once(':') {
            Some((head, tail)) if !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()) => rest = head,
            _ => break,
        }
    }
    rest
}

/// A copy of the file in a private directory, and whether it is text.
pub(super) struct Copy {
    pub(super) dir: PathBuf,
    pub(super) file: PathBuf,
    text: bool,
}

pub(super) fn make_copy(remote: &Path, bytes: &[u8]) -> Result<Copy, String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    guard::blocking("writing the copy of a file");
    let name = remote.file_name().and_then(|n| n.to_str()).filter(|n| !n.is_empty()).unwrap_or("file");
    let dir = std::env::temp_dir().join(format!("mu-open-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
    mu_common::fs::create_private_dir(&dir).map_err(|e| format!("cannot make a temp directory: {e}"))?;
    let file = dir.join(name);
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&file)
        .and_then(|mut f| f.write_all(bytes))
        .map_err(|e| format!("cannot write {}: {e}", file.display()))?;
    Ok(Copy { dir, file, text: is_text(bytes) })
}

impl SessionView {
    /// `/open <path>`, or a row of the list `/open` shows: the path is the agent's machine's, relative to its
    /// working directory.
    pub(super) fn open_file(&mut self, arg: &str, window: &mut Window, cx: &mut Context<Self>) {
        let arg = arg.trim();
        let path = without_line(arg);
        let line = match arg[path.len()..].split(':').nth(1).map(str::parse::<u32>).transpose() {
            Ok(line) => line.filter(|&n| n > 0),
            Err(e) => return self.error(&format!("Invalid line number: {e}")),
        };
        self.open_file_at(path, line, None, window, cx);
    }

    pub(super) fn open_file_at(
        &mut self,
        arg: &str,
        line: Option<u32>,
        source_cwd: Option<&Path>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(host) = self.host.clone() else { return self.notice("Not connected: the file cannot be read") };
        // gate: allow(swallowed-error) an unknown home leaves `~` unexpanded: the path then fails to read, and says so
        let home = PathBuf::from(self.agent.home().unwrap_or_default());
        let path =
            mu_common::paths::expand_tilde(arg, &home).unwrap_or_else(|| source_cwd.unwrap_or(&self.cwd).join(arg));
        let args = ReadBytes { path: path.clone(), max: STREAM_FILE_MAX };
        let executor = cx.background_executor().clone();
        cx.spawn_in(window, async move |this, cx| {
            let read = decode::<ReadReply>(host.call(READ_BYTES, encode(&args)).await);
            let made = match read {
                Ok(reply) => {
                    let remote = path.clone();
                    guard::spawn(&executor, move || {
                        let bytes = base64::engine::general_purpose::STANDARD
                            .decode(reply.data_b64)
                            .map_err(|e| format!("{}: {e}", remote.display()))?;
                        make_copy(&remote, &bytes)
                    })
                    .await
                }
                Err(e) => Err(format!("{}: {e}", path.display())),
            };
            ux::gone::update_in(&this, cx, |this, window, cx| match made {
                Ok(copy) => this.show_copy(copy, line, window, cx),
                Err(e) => {
                    this.error(&e);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn show_copy(&mut self, copy: Copy, line: Option<u32>, window: &mut Window, cx: &mut Context<Self>) {
        if copy.text {
            self.notice("Opened a copy; changes are not sent back");
            let run = RunChild {
                argv: vec![copy.file.into_os_string()],
                env: Vec::new(),
                cwd: None,
                then: ChildThen::OpenCopy(copy.dir),
            };
            return self.run_program_at_line(run, line, window, cx);
        }
        let ext = copy.file.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if NEVER_OPEN.contains(&ext.as_str()) {
            self.error(&format!("Refusing to open a {ext} file; the copy is at {}", copy.file.display()));
        } else {
            cx.open_with_system(&copy.file);
            self.notice(&format!("Opened {}", copy.file.file_name().and_then(|n| n.to_str()).unwrap_or("the file")));
        }
        self.opened.push(copy.dir);
        cx.notify();
    }
}

impl Drop for SessionView {
    fn drop(&mut self) {
        let dirs = std::mem::take(&mut self.opened);
        if dirs.is_empty() {
            return;
        }
        // Private copies in a temporary directory: one that stays is the OS's to clean.
        std::thread::spawn(move || {
            guard::background(|| {
                for dir in dirs {
                    // gate: allow(destructive-without-confirmed) the app's own temporary copies, made for this view
                    ux::best_effort(std::fs::remove_dir_all(dir));
                }
            })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_suffix_is_not_part_of_the_name() {
        assert_eq!(without_line("src/a.rs:12"), "src/a.rs");
        assert_eq!(without_line("src/a.rs:12:3"), "src/a.rs");
        assert_eq!(without_line("src/a.rs"), "src/a.rs");
        assert_eq!(without_line("C:\\x"), "C:\\x");
    }

    #[test]
    fn a_copy_is_private_and_keeps_the_files_name() {
        use std::os::unix::fs::PermissionsExt;
        let copy = make_copy(Path::new("/remote/dir/notes.md"), b"# notes").unwrap();
        assert_eq!(copy.file.file_name().unwrap(), "notes.md");
        assert!(copy.text);
        assert_eq!(std::fs::read(&copy.file).unwrap(), b"# notes");
        assert_eq!(std::fs::metadata(&copy.file).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(&copy.dir).unwrap().permissions().mode() & 0o777, 0o700);
        std::fs::remove_dir_all(copy.dir).unwrap();
    }

    #[test]
    fn text_is_told_from_binary_by_its_head() {
        assert!(is_text(b"fn main() {}"));
        assert!(!is_text(b"\x89PNG\0\0"));
    }
}
