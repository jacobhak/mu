//! Kitty graphics for committed transcript images.

use std::fs::{File, OpenOptions};
use std::io::{self, Cursor, IsTerminal, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use crossterm::cursor::{MoveDown, MoveUp};
use crossterm::queue;
use crossterm::terminal::{Clear, ClearType};
use image::{ImageFormat, ImageReader, Limits};
use mu_front::block::ImageRef;
use uuid::Uuid;

const PROBE_TIMEOUT: Duration = Duration::from_secs(1);
const MAX_BYTES: usize = 5 * 1024 * 1024;
const MAX_TEMP_FILES: usize = 32;
const ROW_MARKS: [char; 8] = ['\u{305}', '\u{30d}', '\u{30e}', '\u{310}', '\u{312}', '\u{33d}', '\u{33e}', '\u{33f}'];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Medium {
    #[default]
    None,
    Direct,
    TempFile,
    Tmux,
}

#[derive(Default)]
pub(crate) struct Graphics {
    medium: Medium,
    files: Vec<TempImage>,
}

impl Graphics {
    pub(crate) fn detect() -> Self {
        if !io::stdout().is_terminal() {
            return Self::default();
        }
        let medium = detect(
            |k| std::env::var(k).ok(),
            |query, id| acknowledged(&super::probe::exchange(query, PROBE_TIMEOUT), id),
            tmux_passthrough,
        );
        Self { medium, ..Self::default() }
    }

    #[cfg(test)]
    pub(crate) fn direct_for_test() -> Self {
        Self { medium: Medium::Direct, ..Self::default() }
    }

    pub(crate) fn enabled(&self) -> bool {
        self.medium != Medium::None
    }

    pub(crate) fn append(&mut self, out: &mut Vec<u8>, image: &ImageRef, cols: usize, rows: usize) -> io::Result<()> {
        if !self.enabled() || cols < 2 || rows < 2 {
            return Ok(());
        }
        let Some(png) = Png::load(image) else { return Ok(()) };
        let (cols, rows) = png.cells(cols, rows);
        if self.medium == Medium::Tmux {
            return append_tmux(out, &png.bytes, cols, rows);
        }

        // Reserve rows before placing: the cursor may be at the bottom of the terminal already.
        for _ in 0..rows {
            queue!(out, Clear(ClearType::CurrentLine))?;
            out.extend_from_slice(b"\r\n");
        }
        queue!(out, MoveUp(rows as u16))?;
        let control = format!("a=T,f=100,q=2,C=1,c={cols},r={rows}");
        self.transmit(out, &png.bytes, &control)?;
        queue!(out, MoveDown(rows as u16))
    }

    fn transmit(&mut self, out: &mut Vec<u8>, png: &[u8], control: &str) -> io::Result<()> {
        if self.medium == Medium::TempFile {
            // A terminal that stops reading must not leave an unbounded number of files behind.
            self.files.retain(|file| !file.consumed());
            if self.files.len() < MAX_TEMP_FILES
                && let Ok(file) = TempImage::new(png)
            {
                write!(out, "\x1b_G{control},t=t;{}\x1b\\", file.payload())?;
                self.files.push(file);
                return Ok(());
            }
        }
        transmit_direct(out, png, control, false)
    }
}

fn detect(
    env: impl Fn(&str) -> Option<String>,
    mut query: impl FnMut(String, u32) -> bool,
    tmux_passthrough: impl FnOnce() -> bool,
) -> Medium {
    let set = |key| env(key).filter(|v| !v.is_empty());
    let no_files = set("PI_NO_KITTY_FILES").as_deref() == Some("1")
        || ["SSH_CLIENT", "SSH_TTY", "SSH_CONNECTION", "MOSH_CONNECTION", "STY"].iter().any(|key| set(key).is_some())
        || set("TERM").is_some_and(|term| term.starts_with("screen") || term.starts_with("tmux"));
    let tmux = set("TMUX").is_some();
    let id = random_id();
    let controls = |id| format!("\x1b_Ga=q,f=24,s=1,v=1,i={id}");
    if !query(format!("{},t=d;AAAA\x1b\\", controls(id)), id) {
        // tmux doesn't relay Kitty replies. Only use its passthrough when there is a known
        // placeholder-capable outer terminal; an unknown one should keep the text labels.
        return if tmux && tmux_passthrough() { Medium::Tmux } else { Medium::None };
    }
    if !no_files
        && !tmux
        && let Ok(file) = TempImage::new(&[0, 0, 0])
    {
        let id = random_id();
        if query(format!("{},t=t;{}\x1b\\", controls(id), file.payload()), id) && file.consumed() {
            return Medium::TempFile;
        }
    }
    Medium::Direct
}

fn tmux_passthrough() -> bool {
    let Some(pane) = std::env::var_os("TMUX_PANE") else { return false };
    std::process::Command::new("tmux")
        .args(["display-message", "-p", "-t"])
        .arg(pane)
        .arg("#{allow-passthrough} #{client_termname} #{client_termfeatures}")
        .output()
        .is_ok_and(|out| out.status.success() && tmux_can_place(&String::from_utf8_lossy(&out.stdout)))
}

fn tmux_can_place(info: &str) -> bool {
    let mut fields = info.split_whitespace();
    matches!(fields.next(), Some("on" | "all"))
        && matches!(fields.next(), Some("xterm-kitty" | "xterm-ghostty"))
        && fields.next().is_some_and(|features| features.split(',').any(|f| f == "RGB"))
}

fn random_id() -> u32 {
    Uuid::new_v4().as_u128() as u32 | 1
}

fn acknowledged(reply: &[u8], id: u32) -> bool {
    let expected = format!("\x1b_Gi={id};OK\x1b\\");
    reply.windows(expected.len()).any(|part| part == expected.as_bytes())
}

struct TempImage(PathBuf);

impl TempImage {
    fn new(bytes: &[u8]) -> io::Result<Self> {
        // The terminal must be able to access and delete this copy without touching the original.
        let path = Path::new("/tmp").join(format!("tty-graphics-protocol-mu-{}", Uuid::new_v4()));
        let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?;
        let tmp = Self(path);
        file.write_all(bytes)?;
        Ok(tmp)
    }

    fn payload(&self) -> String {
        STANDARD.encode(self.0.as_os_str().as_encoded_bytes())
    }

    fn consumed(&self) -> bool {
        matches!(self.0.try_exists(), Ok(false))
    }
}

impl Drop for TempImage {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

struct Png {
    bytes: Vec<u8>,
    width: u32,
    height: u32,
}

impl Png {
    fn load(image: &ImageRef) -> Option<Self> {
        let bytes = if let Some(path) =
            mu_base::image::blob_file(&image.data).or_else(|| mu_base::image::blob_path(&image.blob))
        {
            let mut bytes = Vec::new();
            File::open(path).ok()?.take((MAX_BYTES + 1) as u64).read_to_end(&mut bytes).ok()?;
            bytes
        } else if image.data.len() <= MAX_BYTES.div_ceil(3) * 4 {
            STANDARD.decode(&image.data).ok()?
        } else {
            return None;
        };
        if bytes.len() > MAX_BYTES {
            return None;
        }
        let format = match mu_base::image::sniff(&bytes)? {
            "image/png" => ImageFormat::Png,
            "image/jpeg" => ImageFormat::Jpeg,
            "image/gif" => ImageFormat::Gif,
            "image/webp" => ImageFormat::WebP,
            _ => return None,
        };
        let mut reader = ImageReader::with_format(Cursor::new(bytes.as_slice()), format);
        let mut limits = Limits::default();
        limits.max_image_width = Some(4096);
        limits.max_image_height = Some(4096);
        limits.max_alloc = Some(64 * 1024 * 1024);
        reader.limits(limits);
        if format == ImageFormat::Png {
            let (width, height) = reader.into_dimensions().ok()?;
            return Some(Self { bytes, width, height });
        }
        let image = reader.decode().ok()?;
        let image = if image.width().max(image.height()) > 1024 { image.thumbnail(1024, 1024) } else { image };
        let mut png = Cursor::new(Vec::new());
        image.write_to(&mut png, ImageFormat::Png).ok()?;
        Some(Self { bytes: png.into_inner(), width: image.width(), height: image.height() })
    }

    fn cells(&self, cols: usize, rows: usize) -> (usize, usize) {
        // Estimate the preview using cells twice as tall as they are wide.
        let cols = (cols - 1).min(60);
        let rows = (rows - 1).min(ROW_MARKS.len());
        let natural_cols = self.width.div_ceil(8);
        let natural_rows = self.height.div_ceil(16);
        let scale = (cols as f64 / f64::from(natural_cols)).min(rows as f64 / f64::from(natural_rows)).min(1.0);
        let fit = |n, cap| (f64::from(n) * scale).ceil().clamp(1.0, cap as f64) as usize;
        (fit(natural_cols, cols), fit(natural_rows, rows))
    }
}

fn transmit_direct(out: &mut Vec<u8>, bytes: &[u8], control: &str, tmux: bool) -> io::Result<()> {
    // Kitty limits each encoded chunk to 4096 bytes (3072 bytes before base64).
    let mut chunks = bytes.chunks(3072).peekable();
    let mut first = true;
    while let Some(chunk) = chunks.next() {
        let more = u8::from(chunks.peek().is_some());
        let params = if first { format!("{control},t=d,") } else { String::new() };
        let payload = STANDARD.encode(chunk);
        if tmux {
            write!(out, "\x1bPtmux;\x1b\x1b_G{params}m={more};{payload}\x1b\x1b\\\x1b\\")?;
        } else {
            write!(out, "\x1b_G{params}m={more};{payload}\x1b\\")?;
        }
        first = false;
    }
    Ok(())
}

fn append_tmux(out: &mut Vec<u8>, png: &[u8], cols: usize, rows: usize) -> io::Result<()> {
    // The pane can scroll and redraw these cells without knowing about the image.
    let id = random_id() & 0x00ff_ffff;
    transmit_direct(out, png, &format!("a=T,f=100,q=2,U=1,i={id},c={cols},r={rows}"), true)?;
    for mark in &ROW_MARKS[..rows] {
        queue!(out, Clear(ClearType::CurrentLine))?;
        write!(out, "\x1b[38;2;{};{};{}m\u{10eeee}{mark}", id >> 16, (id >> 8) & 255, id & 255)?;
        for _ in 1..cols {
            write!(out, "\u{10eeee}")?;
        }
        out.extend_from_slice(b"\x1b[39m\r\n");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |key| pairs.iter().find(|(k, _)| *k == key).map(|(_, v)| v.to_string())
    }

    fn path(command: &str) -> PathBuf {
        let (_, payload) = command.split_once(';').unwrap();
        let name = STANDARD.decode(payload.strip_suffix("\x1b\\").unwrap()).unwrap();
        PathBuf::from(String::from_utf8(name).unwrap())
    }

    #[test]
    fn locality_and_opt_out_never_offer_a_file() {
        for flag in [("PI_NO_KITTY_FILES", "1"), ("SSH_CONNECTION", "remote"), ("TMUX", "pane"), ("TERM", "screen")] {
            assert_eq!(
                detect(
                    env(&[flag]),
                    |command, _| {
                        assert!(command.contains(",t=d;"));
                        true
                    },
                    || false,
                ),
                Medium::Direct
            );
        }
        assert_eq!(detect(env(&[]), |_, _| false, || false), Medium::None);
        let tmux = env(&[("TMUX", "pane")]);
        assert_eq!(detect(&tmux, |_, _| false, || tmux_can_place("off xterm-kitty RGB")), Medium::None);
        assert_eq!(detect(&tmux, |_, _| false, || tmux_can_place("on xterm-kitty clipboard,RGB")), Medium::Tmux);
    }

    #[test]
    fn temporary_medium_requires_matching_reply_and_terminal_unlink() {
        assert!(acknowledged(b"\x1b_Gi=99;OK\x1b\\\x1b[?1;2c", 99));
        assert!(!acknowledged(b"\x1b_Gi=99;OK\x1b\\", 9));
        let mut probe_path = None;
        for remove in [false, true] {
            let medium = detect(
                env(&[]),
                |command, _| {
                    if command.contains(",t=t;") {
                        let path = path(&command);
                        assert_eq!(std::fs::read(&path).unwrap(), [0, 0, 0]);
                        if remove {
                            std::fs::remove_file(&path).unwrap();
                        }
                        probe_path = Some(path);
                    }
                    true
                },
                || false,
            );
            assert_eq!(medium, if remove { Medium::TempFile } else { Medium::Direct });
            assert!(!probe_path.as_ref().unwrap().exists());
        }
    }

    #[test]
    fn file_transfer_uses_a_private_scratch_copy_and_has_a_cleanup_owner() {
        let mut graphics = Graphics { medium: Medium::TempFile, ..Graphics::default() };
        let mut out = Vec::new();
        graphics.transmit(&mut out, b"png bytes", "a=T,f=100,q=2,C=1,c=3,r=2").unwrap();
        let command = std::str::from_utf8(&out).unwrap();
        assert!(command.starts_with("\x1b_Ga=T,f=100,q=2,C=1,c=3,r=2,t=t;"));
        let path = path(command);
        assert!(path.starts_with("/tmp"));
        assert!(path.file_name().unwrap().to_str().unwrap().starts_with("tty-graphics-protocol-mu-"));
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read(&path).unwrap(), b"png bytes");
        drop(graphics);
        assert!(!path.exists());
    }

    #[test]
    fn direct_data_chunks_and_tmux_passthrough_never_send_a_path() {
        let png = vec![0xAB; 3080];
        let mut out = Vec::new();
        transmit_direct(&mut out, &png, "a=T,q=2", false).unwrap();
        let out = String::from_utf8(out).unwrap();
        let (first, last) = out.split_once("\x1b\\").unwrap();
        let first = first.strip_prefix("\x1b_Ga=T,q=2,t=d,m=1;").unwrap();
        let last = last.strip_prefix("\x1b_Gm=0;").unwrap().strip_suffix("\x1b\\").unwrap();
        assert_eq!(first.len(), 4096);
        assert_eq!(STANDARD.decode(format!("{first}{last}")).unwrap(), png);
        let mut out = Vec::new();
        append_tmux(&mut out, &png, 3, 2).unwrap();
        let out = String::from_utf8(out).unwrap();
        assert!(out.starts_with("\x1bPtmux;\x1b\x1b_Ga=T,f=100,q=2,U=1,"));
        assert!(out.contains(",t=d,m=1;"));
        assert!(out.contains("\u{10eeee}\u{305}\u{10eeee}\u{10eeee}\x1b[39m\r\n"));
        assert!(out.contains("\u{10eeee}\u{30d}\u{10eeee}\u{10eeee}\x1b[39m\r\n"));
    }
}
