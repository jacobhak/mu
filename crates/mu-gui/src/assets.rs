//! `assets/` next to this crate: the Lucide icons (`assets/icons/LICENSE`). Read from disk at run time for now;
//! packaging (plan Phase 8) embeds them.

use gpui::{AssetSource, SharedString};
use std::borrow::Cow;
use std::path::PathBuf;

pub struct Assets;

fn dir(path: &str) -> PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets").join(path)
}

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(std::fs::read(dir(path)).ok().map(Cow::Owned))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(std::fs::read_dir(dir(path))
            .map(|d| d.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned().into()).collect())
            .unwrap_or_default())
    }
}
