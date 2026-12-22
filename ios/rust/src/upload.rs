//! Sending one file from the device into a host folder through the host's `write_bytes` call.

use base64::Engine as _;
use mu_front::host::files::{WRITE_BYTES, WriteBytes};

use crate::{MobileClient, MobileError};

/// The most raw bytes one upload carries. Its base64 (about 5.4 MiB) is far under the host's 64 MiB line
/// limit and finishes inside the 20 s host-call timeout on an ordinary mobile link.
pub const UPLOAD_MAX: u64 = 4 << 20;
/// The longest file name sent, in bytes; longer names are cut before their extension.
const NAME_MAX: usize = 200;
/// Names tried by `upload_file_unique`: the plain name, then `-2` … `-20`.
const UNIQUE_TRIES: u32 = 20;

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct UploadedFile {
    /// Absolute path the file was created at.
    pub path: String,
    pub size: u64,
    /// The chosen name differs from the requested one.
    pub renamed: bool,
}

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum UploadError {
    #[error("{path} already exists")]
    Exists { path: String },
    #[error("{message}")]
    Failed { message: String },
}

impl From<MobileError> for UploadError {
    fn from(e: MobileError) -> Self {
        Self::Failed { message: e.to_string() }
    }
}

fn refuse(message: impl Into<String>) -> UploadError {
    UploadError::Failed { message: message.into() }
}

/// One path component: separators and control characters become `_`, the ends are trimmed.
fn clean_name(name: &str) -> Result<String, UploadError> {
    let name: String = name.chars().map(|c| if c == '/' || c == '\\' || c.is_control() { '_' } else { c }).collect();
    let name = name.trim();
    if name.is_empty() || name == "." || name == ".." {
        return Err(refuse("Choose a file name"));
    }
    if name.len() <= NAME_MAX {
        return Ok(name.to_owned());
    }
    let (stem, ext) = split_ext(name);
    let keep = NAME_MAX.saturating_sub(ext.len()).max(1);
    let cut = (0..=keep.min(stem.len())).rev().find(|&i| stem.is_char_boundary(i)).unwrap_or(0);
    Ok(format!("{}{ext}", &stem[..cut]))
}

/// `("a", ".txt")`; a leading dot alone is part of the stem.
fn split_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 && name.len() - i <= 16 => name.split_at(i),
        _ => (name, ""),
    }
}

fn check_dir(dir: &str) -> Result<&str, UploadError> {
    if !dir.starts_with('/') || dir.contains('\0') {
        return Err(refuse("The destination folder must be an absolute path"));
    }
    Ok(dir.trim_end_matches('/'))
}

fn check_data(data: &[u8]) -> Result<(), UploadError> {
    if data.is_empty() {
        return Err(refuse("The file is empty"));
    }
    if data.len() as u64 > UPLOAD_MAX {
        return Err(refuse(format!("The file is larger than {} MiB", UPLOAD_MAX >> 20)));
    }
    Ok(())
}

impl MobileClient {
    fn write_new(&self, path: &str, data: &[u8]) -> Result<(), UploadError> {
        let args = WriteBytes { path: path.into(), data_b64: base64::engine::general_purpose::STANDARD.encode(data) };
        let args = serde_json::to_value(args).map_err(|e| refuse(e.to_string()))?;
        match self.host_answer::<serde_json::Value>(WRITE_BYTES, args) {
            Ok(_) => Ok(()),
            Err(e) if e.to_string().ends_with(" already exists") => Err(UploadError::Exists { path: path.into() }),
            Err(e) => Err(e.into()),
        }
    }
}

#[uniffi::export]
impl MobileClient {
    /// The largest file `upload_file` accepts, in bytes.
    pub fn upload_limit(&self) -> u64 {
        UPLOAD_MAX
    }

    /// Creates `name` in `dir` on the host; an existing file is `UploadError::Exists`, never replaced.
    pub fn upload_file(&self, dir: String, name: String, data: Vec<u8>) -> Result<UploadedFile, UploadError> {
        let base = check_dir(&dir)?;
        let name = clean_name(&name)?;
        check_data(&data)?;
        let path = format!("{base}/{name}");
        self.write_new(&path, &data)?;
        Ok(UploadedFile { path, size: data.len() as u64, renamed: false })
    }

    /// Like `upload_file`, but keeps both files: a taken name gets `-2`, `-3`, … before its extension.
    pub fn upload_file_unique(&self, dir: String, name: String, data: Vec<u8>) -> Result<UploadedFile, UploadError> {
        let base = check_dir(&dir)?;
        let name = clean_name(&name)?;
        check_data(&data)?;
        let (stem, ext) = split_ext(&name);
        for n in 1..=UNIQUE_TRIES {
            let candidate = if n == 1 { name.clone() } else { format!("{stem}-{n}{ext}") };
            let path = format!("{base}/{candidate}");
            match self.write_new(&path, &data) {
                Ok(()) => return Ok(UploadedFile { path, size: data.len() as u64, renamed: n > 1 }),
                Err(UploadError::Exists { .. }) => {}
                Err(e) => return Err(e),
            }
        }
        Err(refuse(format!("{name} and {} similar names already exist there", UNIQUE_TRIES - 1)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIR: &str = "/home/demo/code/notes-ios";

    fn upload_text(client: &MobileClient, name: &str, text: &str) -> Result<UploadedFile, UploadError> {
        client.upload_file(DIR.into(), name.into(), text.as_bytes().to_vec())
    }

    #[test]
    fn an_uploaded_file_lists_and_reads_back() {
        let client = MobileClient::sample_workspace().unwrap();
        let done = upload_text(&client, "  notes.txt ", "héllo\n").unwrap();
        assert_eq!(done, UploadedFile { path: format!("{DIR}/notes.txt"), size: 7, renamed: false });
        assert!(client.outline(DIR.into()).unwrap().iter().any(|e| e.path == done.path && !e.dir));
        assert_eq!(client.read_file(done.path).unwrap().text.as_deref(), Some("héllo\n"));
    }

    #[test]
    fn an_existing_name_is_refused_then_kept_alongside() {
        let client = MobileClient::sample_workspace().unwrap();
        upload_text(&client, "a.txt", "one").unwrap();
        let err = upload_text(&client, "a.txt", "two").unwrap_err();
        assert!(matches!(&err, UploadError::Exists { path } if path == &format!("{DIR}/a.txt")), "{err}");
        assert_eq!(client.read_file(format!("{DIR}/a.txt")).unwrap().text.as_deref(), Some("one"));
        let bytes = |s: &str| s.as_bytes().to_vec();
        let second = client.upload_file_unique(DIR.into(), "a.txt".into(), bytes("two")).unwrap();
        let third = client.upload_file_unique(DIR.into(), "a.txt".into(), bytes("three")).unwrap();
        assert_eq!((second.path.as_str(), second.renamed), (&*format!("{DIR}/a-2.txt"), true));
        assert_eq!(third.path, format!("{DIR}/a-3.txt"));
        assert_eq!(client.read_file(third.path).unwrap().text.as_deref(), Some("three"));
        let fresh = client.upload_file_unique(DIR.into(), "b.txt".into(), bytes("x")).unwrap();
        assert!(!fresh.renamed);
    }

    #[test]
    fn unique_naming_gives_up_after_a_bounded_number_of_tries() {
        let client = MobileClient::sample_workspace().unwrap();
        for _ in 0..UNIQUE_TRIES {
            client.upload_file_unique(DIR.into(), "x".into(), b"1".to_vec()).unwrap();
        }
        let err = client.upload_file_unique(DIR.into(), "x".into(), b"1".to_vec()).unwrap_err();
        assert!(matches!(err, UploadError::Failed { .. }), "{err}");
    }

    #[test]
    fn empty_oversized_and_misplaced_uploads_are_refused() {
        let client = MobileClient::sample_workspace().unwrap();
        let go = |dir: &str, name: &str, data: Vec<u8>| client.upload_file(dir.into(), name.into(), data).unwrap_err();
        assert!(go(DIR, "a", Vec::new()).to_string().contains("empty"));
        let big = vec![1u8; UPLOAD_MAX as usize + 1];
        assert!(go(DIR, "a", big).to_string().contains("larger than 4 MiB"));
        assert!(go("relative", "a", vec![1]).to_string().contains("absolute"));
        assert!(go("", "a", vec![1]).to_string().contains("absolute"));
        let limit = vec![1u8; UPLOAD_MAX as usize];
        assert_eq!(client.upload_file(DIR.into(), "limit".into(), limit).unwrap().size, UPLOAD_MAX);
    }

    #[test]
    fn names_are_one_clean_component() {
        let client = MobileClient::sample_workspace().unwrap();
        for bad in ["", "   ", ".", "..", " .. "] {
            assert!(upload_text(&client, bad, "x").unwrap_err().to_string().contains("file name"), "{bad:?}");
        }
        assert_eq!(upload_text(&client, "../up\0\n/x", "x").unwrap().path, format!("{DIR}/.._up___x"));
        assert_eq!(clean_name("a\\b").unwrap(), "a_b");
        let long = format!("{}.txt", "é".repeat(300));
        let cut = clean_name(&long).unwrap();
        assert!(cut.len() <= NAME_MAX && cut.ends_with(".txt") && cut.starts_with('é'));
        assert_eq!(split_ext(".bashrc"), (".bashrc", ""));
        assert_eq!(split_ext("a.tar.gz"), ("a.tar", ".gz"));
    }

    #[test]
    fn without_a_host_the_error_says_so() {
        let client = MobileClient::new().unwrap();
        assert!(matches!(upload_text(&client, "a", "x"), Err(UploadError::Failed { .. })));
    }
}
