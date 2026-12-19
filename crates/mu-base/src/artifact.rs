//! The artifact an ask option names (`ask`'s `artifact`): a path or a URL, told apart and checked when the tool is
//! called. A picture or a text document is copied into the blob store, so a front end on another machine asks for it
//! as it asks for a transcript image (`image_bytes`); anything else is only where to find it.

use crate::events::{Artifact, ArtifactKind};
use crate::image;
use std::path::Path;

/// The largest document an ask artifact may be, in bytes. A front end pages it from disk, so this bounds what a
/// remote front end is sent once, not what it holds.
pub const DOC_MAX_BYTES: u64 = 8 * 1024 * 1024;

/// How much of a file says whether it is text.
pub const SNIFF: usize = 8 * 1024;

/// A web address (`http` or `https`).
pub fn is_url(s: &str) -> bool {
    let s = s.trim().as_bytes();
    ["http://", "https://"].iter().any(|p| s.len() > p.len() && s[..p.len()].eq_ignore_ascii_case(p.as_bytes()))
}

/// The MIME type of a document that a front end renders, from the file's extension.
fn document_mime(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "md" | "markdown" | "mdown" => Some("text/markdown"),
        "txt" | "text" => Some("text/plain"),
        _ => None,
    }
}

/// The artifact `arg` names. `abs` gives the path an argument that is not a URL stands for (`~` and the working
/// directory are the caller's). A path that is missing, is not a file or cannot be read is an error, as is an image
/// the model could not be sent, a URL with no address, or a document over `DOC_MAX_BYTES`.
pub fn load(arg: &str, abs: impl FnOnce(&str) -> std::path::PathBuf) -> Result<Artifact, String> {
    let arg = arg.trim();
    if arg.is_empty() {
        return Err("artifact: empty".into());
    }
    if is_url(arg) {
        if arg.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(format!("artifact {arg:?}: a URL has no spaces or control characters"));
        }
        return Ok(Artifact {
            kind: ArtifactKind::Link,
            target: arg.to_string(),
            blob: String::new(),
            bytes: 0,
            mime_type: String::new(),
        });
    }
    let path = abs(arg);
    let shown = path.display();
    let meta = std::fs::metadata(&path).map_err(|e| format!("artifact {shown}: {e}"))?;
    if !meta.is_file() {
        return Err(format!("artifact {shown}: not a file"));
    }
    let mut head = vec![0u8; SNIFF];
    let n = {
        use std::io::Read;
        std::fs::File::open(&path).and_then(|mut f| f.read(&mut head)).map_err(|e| format!("artifact {shown}: {e}"))?
    };
    head.truncate(n);
    let target = path.to_string_lossy().into_owned();
    if let Some(mime) = image::sniff(&head) {
        let img = image::load(&path).map_err(|e| format!("artifact {e}"))?;
        let blob = image::blob_hash(&img.data).ok_or_else(|| format!("artifact {shown}: cannot store the image"))?;
        return Ok(Artifact {
            kind: ArtifactKind::Image,
            target,
            blob: blob.to_string(),
            bytes: meta.len(),
            mime_type: mime.into(),
        });
    }
    if let Some(mime) = document_mime(&path).filter(|_| !head.contains(&0)) {
        let (blob, bytes) = image::store_file(&path, DOC_MAX_BYTES).map_err(|e| format!("artifact {e}"))?;
        return Ok(Artifact { kind: ArtifactKind::Document, target, blob, bytes, mime_type: mime.into() });
    }
    Ok(Artifact { kind: ArtifactKind::Link, target, blob: String::new(), bytes: 0, mime_type: String::new() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

    fn dir() -> PathBuf {
        mu_testutil::home();
        let d = std::env::temp_dir().join(format!("mu-artifact-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn at(d: &Path) -> impl Fn(&str) -> PathBuf + '_ {
        move |a| d.join(a)
    }

    #[test]
    fn unicode_paths_are_not_web_links() {
        assert!(!is_url("/work/📄.md"));
        assert!(!is_url("/notes/春.png"));
        assert!(is_url("HTTPS://example.org/春"));
    }

    #[test]
    fn a_url_is_a_link_and_a_bad_one_is_refused() {
        let a = load("https://example.com/a b", |p| PathBuf::from(p)).unwrap_err();
        assert!(a.contains("no spaces"), "{a}");
        let ok = load(" https://example.com/x ", |p| PathBuf::from(p)).unwrap();
        assert_eq!((ok.kind, ok.target.as_str(), ok.is_url()), (ArtifactKind::Link, "https://example.com/x", true));
        assert!(load("https://", |p| PathBuf::from(p)).is_err(), "no address is a path that is not there");
        assert!(load("", |p| PathBuf::from(p)).unwrap_err().contains("empty"));
    }

    #[test]
    fn an_image_is_stored_as_a_blob_and_named_by_its_hash() {
        let d = dir();
        let mut png = PNG.to_vec();
        png.extend([3u8; 100]);
        std::fs::write(d.join("a.png"), &png).unwrap();
        let a = load("a.png", at(&d)).unwrap();
        assert_eq!((a.kind, a.bytes, a.mime_type.as_str()), (ArtifactKind::Image, png.len() as u64, "image/png"));
        assert_eq!(std::fs::read(image::blob_path(&a.blob).unwrap()).unwrap(), png);
        // The type is the bytes', not the name's.
        std::fs::write(d.join("b.txt"), &png).unwrap();
        assert_eq!(load("b.txt", at(&d)).unwrap().kind, ArtifactKind::Image);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn markdown_and_text_are_documents_in_the_blob_store() {
        let d = dir();
        std::fs::write(d.join("n.md"), "# notes\n\nhello").unwrap();
        std::fs::write(d.join("n.TXT"), "plain").unwrap();
        let md = load("n.md", at(&d)).unwrap();
        assert_eq!((md.kind, md.mime_type.as_str(), md.bytes), (ArtifactKind::Document, "text/markdown", 14));
        assert_eq!(std::fs::read_to_string(image::blob_path(&md.blob).unwrap()).unwrap(), "# notes\n\nhello");
        assert_eq!(load("n.TXT", at(&d)).unwrap().mime_type, "text/plain");
        assert_eq!(md.name(), "n.md");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn other_files_are_links_and_a_document_that_is_binary_is_one_too() {
        let d = dir();
        std::fs::write(d.join("p.html"), "<h1>x</h1>").unwrap();
        std::fs::write(d.join("bin.md"), b"a\0b").unwrap();
        for name in ["p.html", "bin.md"] {
            let a = load(name, at(&d)).unwrap();
            assert_eq!((a.kind, a.blob.as_str()), (ArtifactKind::Link, ""), "{name}");
            assert!(a.target.ends_with(name) && !a.is_url());
        }
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_missing_unreadable_or_oversized_path_fails_loudly() {
        let d = dir();
        let e = load("nope.png", at(&d)).unwrap_err();
        assert!(e.starts_with("artifact ") && e.contains("nope.png"), "{e}");
        assert!(load(".", at(&d)).unwrap_err().contains("not a file"));
        std::fs::write(d.join("big.md"), "a".repeat(SNIFF + 1)).unwrap();
        let big = std::fs::OpenOptions::new().write(true).open(d.join("big.md")).unwrap();
        big.set_len(DOC_MAX_BYTES + 1).unwrap();
        assert!(load("big.md", at(&d)).unwrap_err().contains("too large"));
        std::fs::write(d.join("odd.png"), b"not a picture").unwrap();
        assert_eq!(load("odd.png", at(&d)).unwrap().kind, ArtifactKind::Link, "a name is not a type");
        let secret = d.join("secret.md");
        std::fs::write(&secret, "x").unwrap();
        std::fs::set_permissions(&secret, std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();
        if std::fs::File::open(&secret).is_ok() {
            // Privileged runners bypass mode bits; a symlink loop still fails lookup.
            std::fs::remove_file(&secret).unwrap();
            std::os::unix::fs::symlink("secret.md", &secret).unwrap();
        }
        assert!(load("secret.md", at(&d)).unwrap_err().contains("secret.md"));
        let _ = std::fs::remove_dir_all(d);
    }
}
