//! Whole-file download over the `read_bytes` host call, for sharing, opening and saving on the device.

use base64::Engine as _;
use mu_front::host::files::{READ_BYTES, ReadBytes, ReadReply};

use crate::{MobileClient, MobileError, failed};

/// The largest download. One host reply is a single JSON line capped at 8 MiB by the reply reader, and
/// base64 adds a third: 5 MiB of file is 6.7 MiB on the wire, which leaves room for the envelope.
pub const DOWNLOAD_MAX: u64 = 5 << 20;
const NAME_MAX: usize = 120;

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct DownloadedFile {
    /// The last path component, safe to use as a local file name.
    pub name: String,
    pub size: u64,
    pub mime: String,
    pub data: Vec<u8>,
}

/// A local file name taken from a host path: no directories, control characters or leading dots.
pub fn safe_name(path: &str) -> String {
    let last = path.trim_end_matches('/').rsplit('/').next().unwrap_or_default();
    let clean: String =
        last.chars().map(|c| if c.is_control() || matches!(c, '\\' | ':' | '\0') { '_' } else { c }).collect();
    let clean = clean.trim().trim_start_matches('.').to_owned();
    if clean.is_empty() {
        return "download".into();
    }
    if clean.len() <= NAME_MAX {
        return clean;
    }
    let (stem, ext) = match clean.rfind('.') {
        Some(i) if clean.len() - i <= 16 => clean.split_at(i),
        _ => (clean.as_str(), ""),
    };
    let keep = NAME_MAX - ext.len();
    let cut = (0..=keep).rev().find(|&i| stem.is_char_boundary(i)).unwrap_or(0);
    format!("{}{ext}", &stem[..cut])
}

pub fn mime_for(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "txt" | "log" => "text/plain",
        "md" | "markdown" => "text/markdown",
        "json" => "application/json",
        "html" | "htm" => "text/html",
        "csv" => "text/csv",
        "xml" => "application/xml",
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "svg" => "image/svg+xml",
        "zip" => "application/zip",
        "gz" | "tgz" => "application/gzip",
        "mp3" => "audio/mpeg",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "rs" | "swift" | "py" | "js" | "ts" | "c" | "h" | "cpp" | "go" | "sh" | "toml" | "yaml" | "yml" | "rb"
        | "java" => "text/plain",
        _ => "application/octet-stream",
    }
}

fn refuse_large(path: &str, error: String, max: u64) -> MobileError {
    if error.contains("larger than") {
        failed(format!("{} is larger than {} and cannot be downloaded", safe_name(path), human(max)))
    } else {
        failed(error)
    }
}

fn human(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 20 => format!("{} MiB", b >> 20),
        b if b >= 1 << 10 => format!("{} KiB", b >> 10),
        b => format!("{b} bytes"),
    }
}

fn downloaded(path: &str, reply: ReadReply, max: u64) -> Result<DownloadedFile, MobileError> {
    let data = base64::engine::general_purpose::STANDARD
        .decode(&reply.data_b64)
        .map_err(|e| failed(format!("{}: bad file data: {e}", safe_name(path))))?;
    if data.len() as u64 > max {
        return Err(failed(format!(
            "{} is {} and larger than the {} limit",
            safe_name(path),
            human(data.len() as u64),
            human(max)
        )));
    }
    let name = safe_name(path);
    Ok(DownloadedFile { size: data.len() as u64, mime: mime_for(&name).into(), name, data })
}

impl MobileClient {
    pub(crate) fn download_capped(&self, path: &str, max: u64) -> Result<DownloadedFile, MobileError> {
        if !path.starts_with('/') {
            return Err(failed(format!("{path} is not an absolute path")));
        }
        let args = serde_json::to_value(ReadBytes { path: path.into(), max }).map_err(failed)?;
        let reply: ReadReply =
            self.host_answer(READ_BYTES, args).map_err(|e| refuse_large(path, e.to_string(), max))?;
        downloaded(path, reply, max)
    }
}

#[uniffi::export]
impl MobileClient {
    /// The whole file, at most `DOWNLOAD_MAX` bytes.
    pub fn download_file(&self, path: String) -> Result<DownloadedFile, MobileError> {
        self.download_capped(&path, DOWNLOAD_MAX)
    }

    pub fn download_limit(&self) -> u64 {
        DOWNLOAD_MAX
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(bytes: &[u8]) -> ReadReply {
        ReadReply { size: bytes.len() as u64, data_b64: base64::engine::general_purpose::STANDARD.encode(bytes) }
    }

    #[test]
    fn names_lose_directories_control_characters_and_leading_dots() {
        assert_eq!(safe_name("/a/b/report.pdf"), "report.pdf");
        assert_eq!(safe_name("/a/../.hidden"), "hidden");
        assert_eq!(safe_name("/a/we:ird\\na\nme.txt"), "we_ird_na_me.txt");
        assert_eq!(safe_name("/"), "download");
        assert_eq!(safe_name("/a/.."), "download");
        let long = format!("/a/{}.tar.gz", "é".repeat(200));
        let name = safe_name(&long);
        assert!(name.len() <= NAME_MAX && name.ends_with(".gz"), "{name}");
    }

    #[test]
    fn binary_bytes_and_the_type_survive_decoding() {
        let bytes: Vec<u8> = (0..=255).collect();
        let file = downloaded("/x/Photo.PNG", reply(&bytes), DOWNLOAD_MAX).unwrap();
        assert_eq!((file.name.as_str(), file.mime.as_str(), file.size), ("Photo.PNG", "image/png", 256));
        assert_eq!(file.data, bytes);
        assert_eq!(downloaded("/x/blob", reply(&[1]), DOWNLOAD_MAX).unwrap().mime, "application/octet-stream");
        assert!(downloaded("/x/a", ReadReply { size: 1, data_b64: "!!".into() }, DOWNLOAD_MAX).is_err());
    }

    #[test]
    fn a_reply_over_the_cap_names_the_size_and_the_limit() {
        let error = downloaded("/x/big.zip", reply(&[0; 2048]), 1024).unwrap_err().to_string();
        assert_eq!(error, "big.zip is 2 KiB and larger than the 1 KiB limit");
    }

    #[test]
    fn the_cap_fits_one_host_reply_line() {
        let wire = DOWNLOAD_MAX.div_ceil(3) * 4;
        assert!(wire + 4096 < 8 << 20);
    }

    #[test]
    fn the_sample_host_round_trips_text_and_refuses_what_is_not_a_file() {
        let client = MobileClient::sample_workspace().unwrap();
        let files = client.outline("/home/demo/code/notes-ios".into()).unwrap();
        let readme = files.iter().find(|f| f.name == "README.md").unwrap();
        let file = client.download_file(readme.path.clone()).unwrap();
        let text = client.read_file(readme.path.clone()).unwrap();
        assert_eq!((file.name.as_str(), file.mime.as_str()), ("README.md", "text/markdown"));
        assert_eq!(String::from_utf8(file.data.clone()).unwrap(), text.text.unwrap());
        assert_eq!(file.size, file.data.len() as u64);

        let capped = client.download_capped(&readme.path, 4).unwrap_err().to_string();
        assert_eq!(capped, "README.md is larger than 4 bytes and cannot be downloaded");
        let missing = client.download_file("/home/demo/code/notes-ios/nope.txt".into()).unwrap_err().to_string();
        assert!(missing.contains("no such file"), "{missing}");
        let dir = client.download_file("/home/demo/code/notes-ios".into()).unwrap_err().to_string();
        assert!(dir.contains("no such file") || dir.contains("not a file"), "{dir}");
        assert!(client.download_file("relative.txt".into()).unwrap_err().to_string().contains("absolute"));
    }
}
