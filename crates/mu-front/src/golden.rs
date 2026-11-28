//! Golden files for pinning tests: `check` compares text with a committed file, and
//! `MU_BLESS=1 cargo test` rewrites the file instead.

use std::path::PathBuf;

/// Asserts `actual` equals `golden/<name>`; with `MU_BLESS` set it writes the file instead.
pub(crate) fn check(name: &str, actual: &str) {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("golden").join(name);
    if std::env::var_os("MU_BLESS").is_some() {
        std::fs::create_dir_all(p.parent().expect("golden dir")).expect("create golden dir");
        std::fs::write(&p, actual).expect("write golden");
        return;
    }
    let want = std::fs::read_to_string(&p).unwrap_or_default();
    if want != actual {
        let first = want.lines().zip(actual.lines()).position(|(a, b)| a != b).unwrap_or(want.lines().count());
        panic!(
            "golden {name} differs (first at row {}); regenerate with MU_BLESS=1 and review the diff.\n--- actual ---\n{actual}",
            first + 1
        );
    }
}
