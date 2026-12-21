//! The `present` tool: shows the user pictures and Markdown reports. Everything shown is copied into the
//! blob store when the call runs, so what the user sees cannot change afterwards; the record of it
//! (`mu_base::present`) rides in the result's `details`, and the model gets back a short summary.

mod picture;

use super::Tools;
use super::uri::{Resolved, Scheme, physical};
use crate::permissions::Gate;
use mu_base::image as blobs;
use mu_base::present::{
    Embedded, Item, ItemKind, MAX_CAPTION_CHARS, MAX_EMBEDDED, MAX_EMBEDDED_PER_REPORT, MAX_IMAGE_BYTES, MAX_ITEMS,
    MAX_NOTE_CHARS, MAX_NOTES, MAX_RECORD_BYTES, MAX_TITLE_CHARS, MAX_TOTAL_BYTES, Presented, REPORT_MAX_BYTES,
    image_refs,
};
use mu_base::tool::ToolOutput;
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Component, Path, PathBuf};
use tokio_util::sync::CancellationToken;

pub fn description() -> &'static str {
    include_str!("../../prompts/present-tool.md")
}

pub fn schema() -> Value {
    json!({"type":"object","properties":{
        "items":{"type":"array","minItems":1,"maxItems":MAX_ITEMS,"items":{"type":"object","properties":{
            "title":{"type":"string","maxLength":MAX_TITLE_CHARS},
            "path":{"type":"string","description":"An image (png, jpeg, gif, webp) or a Markdown file"},
            "caption":{"type":"string","maxLength":MAX_CAPTION_CHARS}},
            "required":["title","path"]}}},
        "required":["items"]})
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Args {
    items: Vec<ItemArg>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ItemArg {
    title: String,
    path: String,
    caption: Option<String>,
}

impl Args {
    /// The paths the call names, as the model wrote them.
    pub(crate) fn paths(&self) -> Vec<String> {
        self.items.iter().map(|i| i.path.clone()).collect()
    }
}

/// What one call may still take.
struct Budget {
    bytes: u64,
    embedded: usize,
}

fn clean(s: &str, max: usize, what: &str) -> Result<String, String> {
    let t = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>();
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    match t.chars().count() {
        n if n > max => Err(format!("{what} is {n} characters; at most {max}")),
        _ => Ok(t),
    }
}

fn note(notes: &mut Vec<String>, text: String) {
    let text: String = clean(&text, usize::MAX, "").unwrap_or_default().chars().take(MAX_NOTE_CHARS).collect();
    if notes.len() < MAX_NOTES {
        notes.push(text);
    } else {
        notes[MAX_NOTES - 1] = "more pictures were left out".into();
    }
}

/// An address that is not a path next to the report: it has a scheme or is protocol-relative.
fn external(src: &str) -> bool {
    let s = src.trim_start();
    s.starts_with("//")
        || s.split_once(':').is_some_and(|(scheme, _)| {
            scheme.starts_with(|c: char| c.is_ascii_alphabetic())
                && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
        })
}

/// How a picture reads on a phone, for the model: its shape and what is wrong with it.
fn shape(w: u32, h: u32) -> String {
    let ratio = f64::from(w) / f64::from(h);
    let (word, warn) = match ratio {
        r if r > 2.0 => ("very wide", Some("too wide to read on a phone: make it at most 2:1")),
        r if r > 1.2 => ("landscape", None),
        r if r >= 0.8 => ("square", None),
        r if r >= 0.5 => ("portrait", None),
        _ => ("very tall", Some("too tall for one screen: split it or make it at most 1:2")),
    };
    let small = w.max(h) < 600;
    let mut s = format!("{w}×{h}, {word}");
    for w in warn.into_iter().chain(small.then_some("small: it will look soft, use at least 1000 px on the long edge"))
    {
        s.push_str("; ");
        s.push_str(w);
    }
    s
}

fn size(bytes: u64) -> String {
    if bytes < 10_000 { format!("{bytes} B") } else { format!("{:.0} KB", bytes as f64 / 1000.0) }
}

impl Tools {
    pub async fn present(&self, a: Args, cancel: &CancellationToken) -> ToolOutput {
        match self.present_snapshot(a, cancel).await {
            Ok(presented) => {
                let mut out = ToolOutput::ok(summary(&presented));
                out.details = Some(presented.details());
                out
            }
            Err(e) => ToolOutput::err(format!("Not shown: {e}")),
        }
    }

    async fn present_snapshot(&self, a: Args, cancel: &CancellationToken) -> Result<Presented, String> {
        if a.items.is_empty() || a.items.len() > MAX_ITEMS {
            return Err(format!("`items` takes 1 to {MAX_ITEMS} entries, got {}", a.items.len()));
        }
        let items = a
            .items
            .into_iter()
            .map(|arg| {
                let resolved = self.resolve_read(&arg.path);
                (arg, resolved)
            })
            .collect();
        let mut snapshot = Snapshot {
            home: self.home.clone(),
            cwd: self.cwd.clone(),
            gate: self.permissions.gate(&self.cwd),
            local_root: self.local_root(),
            cancel: cancel.clone(),
        };
        tokio::task::spawn_blocking(move || {
            snapshot.local_root = physical(&snapshot.local_root);
            snapshot.run(items)
        })
        .await
        .map_err(|e| format!("present failed: {e}"))?
    }
}

struct Snapshot {
    home: mu_common::paths::Home,
    cwd: PathBuf,
    gate: Gate,
    local_root: PathBuf,
    cancel: CancellationToken,
}

impl Snapshot {
    fn check_cancelled(&self) -> Result<(), String> {
        if self.cancel.is_cancelled() { Err("presentation cancelled".into()) } else { Ok(()) }
    }

    fn run(&self, items: Vec<(ItemArg, Result<Resolved, String>)>) -> Result<Presented, String> {
        let mut budget = Budget { bytes: MAX_TOTAL_BYTES, embedded: MAX_EMBEDDED };
        let mut presented = Presented::default();
        for (i, (arg, resolved)) in items.into_iter().enumerate() {
            self.check_cancelled()?;
            let item = resolved
                .and_then(|resolved| self.item(&arg, resolved, &mut budget, &mut presented.notes))
                .map_err(|e| format!("item {}: {e}", i + 1))?;
            presented.items.push(item);
        }
        self.check_cancelled()?;
        if presented.record_bytes() > MAX_RECORD_BYTES {
            return Err(
                "the titles, captions and paths are too long for this many items: present fewer or shorten them".into(),
            );
        }
        Ok(presented)
    }

    fn item(
        &self,
        arg: &ItemArg,
        resolved: Resolved,
        budget: &mut Budget,
        notes: &mut Vec<String>,
    ) -> Result<Item, String> {
        let title = clean(&arg.title, MAX_TITLE_CHARS, "title")?;
        if title.is_empty() {
            return Err("`title` is empty".into());
        }
        let caption = clean(arg.caption.as_deref().unwrap_or(""), MAX_CAPTION_CHARS, "caption")?;
        let authored = clean(&arg.path, 200, "path")?;
        // The file the gate judged, after links.
        let phys = physical(&resolved.path);
        let head = picture::read_capped(&phys, MAX_IMAGE_BYTES.max(REPORT_MAX_BYTES))?;
        budget.bytes = budget
            .bytes
            .checked_sub(head.len() as u64)
            .ok_or_else(|| format!("the files are over {} MB in all", MAX_TOTAL_BYTES / 1_048_576))?;
        let base = Item {
            kind: ItemKind::Image,
            title,
            caption,
            path: authored,
            blob: String::new(),
            bytes: head.len() as u64,
            mime: String::new(),
            width: 0,
            height: 0,
            thumb: None,
            images: Vec::new(),
        };
        if blobs::sniff(&head).is_some() {
            if head.len() as u64 > MAX_IMAGE_BYTES {
                return Err(format!("image too large ({:.1} MB, max 5 MB)", head.len() as f64 / 1_048_576.0));
            }
            let pic = picture::make(&self.home, &head)?;
            return Ok(Item {
                blob: pic.blob,
                mime: pic.mime.into(),
                width: pic.width,
                height: pic.height,
                thumb: Some(pic.thumb),
                ..base
            });
        }
        let markdown = phys
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| ["md", "markdown", "mdown"].iter().any(|m| e.eq_ignore_ascii_case(m)));
        if !markdown {
            return Err("not an image (png, jpeg, gif, webp) or a Markdown file (.md)".into());
        }
        if head.len() as u64 > REPORT_MAX_BYTES {
            return Err(format!("report too large ({:.1} MB, max 1 MB)", head.len() as f64 / 1_048_576.0));
        }
        if head.contains(&0) {
            return Err("the Markdown file is binary".into());
        }
        let text = std::str::from_utf8(&head).map_err(|_| "the Markdown file is not UTF-8")?;
        if !mu_base::secrets::redact(text, &self.cwd).hits.is_empty() {
            return Err("the Markdown contains a recognized secret: remove it before presenting the report".into());
        }
        // Pictures sit next to the report as it was named, not next to a link's target.
        let dir = resolved.path.parent().unwrap_or_else(|| Path::new(""));
        let local_report = (resolved.scheme == Some(Scheme::Local)).then_some(arg.path.as_str());
        let mut images = Vec::new();
        self.check_cancelled()?;
        for mu_base::present::ImageRef { src, shown, .. } in image_refs(text) {
            self.check_cancelled()?;
            if !shown {
                note(notes, format!("{src}: only pictures in a plain paragraph are shown"));
                continue;
            }
            if images.len() >= MAX_EMBEDDED_PER_REPORT || budget.embedded == 0 {
                note(notes, format!("{src}: left out, too many pictures"));
                continue;
            }
            match self.embedded(dir, &src, local_report, budget) {
                Ok(e) => {
                    budget.embedded -= 1;
                    images.push(e);
                }
                Err(why) => note(notes, format!("{src}: {why}")),
            }
        }
        self.check_cancelled()?;
        let hash = blobs::hash_of(&head);
        blobs::store_blob_in(&self.home, &hash, &head).map_err(|e| format!("cannot store the report: {e}"))?;
        Ok(Item { kind: ItemKind::Report, blob: hash, mime: "text/markdown".into(), images, ..base })
    }

    /// A picture a report names, read only where `read` would be let.
    fn embedded(
        &self,
        dir: &Path,
        src: &str,
        local_report: Option<&str>,
        budget: &mut Budget,
    ) -> Result<Embedded, String> {
        if src.trim().is_empty() {
            return Err("empty address".into());
        }
        if src.len() > 200 {
            return Err("address too long".into());
        }
        if external(src) {
            return Err("external address, never loaded".into());
        }
        let decoded = blobs::percent_decode(src);
        let relative = Path::new(&decoded);
        if decoded.contains('\0') || decoded.starts_with('~') || relative.is_absolute() {
            return Err("not a path relative to the report".into());
        }
        let phys = physical(&dir.join(relative));
        let local_uri = local_report.and_then(|report| local_picture_uri(report, relative));
        let resolved_uri = local_report
            .and_then(|_| phys.strip_prefix(&self.local_root).ok())
            .map(|p| format!("local://{}", p.display()));
        self.gate.check_embedded_read(&phys, local_uri, resolved_uri)?;
        let bytes = picture::read_capped(&phys, MAX_IMAGE_BYTES)?;
        budget.bytes = budget.bytes.checked_sub(bytes.len() as u64).ok_or("over the size limit for one call")?;
        let pic = picture::make(&self.home, &bytes)?;
        Ok(Embedded {
            src: src.to_string(),
            blob: pic.blob,
            bytes: pic.bytes,
            mime: pic.mime.into(),
            width: pic.width,
            height: pic.height,
            thumb: pic.thumb,
        })
    }
}

fn local_picture_uri(report: &str, relative: &Path) -> Option<String> {
    let path = report.strip_prefix("local://")?.trim_start_matches('/');
    let joined = Path::new(path).parent()?.join(relative);
    let mut name = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::Normal(part) => name.push(part),
            Component::CurDir => (),
            Component::ParentDir if name.pop() => (),
            _ => return None,
        }
    }
    Some(format!("local://{}", name.display()))
}

/// What the model is told: what was shown, how each item reads, and what was left out.
fn summary(p: &Presented) -> String {
    let n = p.items.len();
    let mut s = format!("Presented {n} item{}.", if n == 1 { "" } else { "s" });
    for (i, it) in p.items.iter().enumerate() {
        let what = match it.kind {
            ItemKind::Image => format!("image {}", shape(it.width, it.height)),
            ItemKind::Report => {
                let pics = it.images.len();
                format!("report, {}, {pics} picture{}", size(it.bytes), if pics == 1 { "" } else { "s" })
            }
        };
        s.push_str(&format!("\n{}. \"{}\": {what}", i + 1, it.title));
    }
    if !p.notes.is_empty() {
        s.push_str("\nNot shown:");
        for n in &p.notes {
            s.push_str(&format!("\n- {n}"));
        }
    }
    s
}

#[cfg(test)]
mod tests;
