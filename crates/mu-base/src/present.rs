//! The `present` tool's record: what the user was shown, as an immutable snapshot. The files are copied
//! into the blob store when the tool runs, so the record names blobs, never paths to read again; a front end
//! on any machine asks the agent's host for a blob with `image_bytes`. The record travels in the tool
//! result's `details` under `KEY`: stored with the session, sent live and replayed from it.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Key of the record in a tool result's `details`.
pub const KEY: &str = "muPresent";

pub const MAX_ITEMS: usize = 8;
pub const MAX_TITLE_CHARS: usize = 80;
pub const MAX_CAPTION_CHARS: usize = 240;
/// Images embedded in one report, and in one call.
pub const MAX_EMBEDDED_PER_REPORT: usize = 6;
pub const MAX_EMBEDDED: usize = 12;
/// One picture, in bytes.
pub const MAX_IMAGE_BYTES: u64 = 5 * 1024 * 1024;
/// A report's Markdown, in bytes.
pub const REPORT_MAX_BYTES: u64 = 1024 * 1024;
/// Longest edge of a thumbnail, in pixels, and the most bytes one takes.
pub const THUMB_EDGE: u32 = 640;
pub const THUMB_MAX_BYTES: usize = 160 * 1024;
/// Largest picture the tool decodes, in pixels.
pub const MAX_PIXELS: u64 = 40_000_000;
/// All originals of one call, in bytes.
pub const MAX_TOTAL_BYTES: u64 = 40 * 1024 * 1024;
/// The serialized record, in bytes; under what a catch-up snapshot keeps of a tool result.
pub const MAX_RECORD_BYTES: usize = 7 * 1024;
/// Notes about what was left out, and their length.
pub const MAX_NOTES: usize = 6;
pub const MAX_NOTE_CHARS: usize = 120;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemKind {
    Image,
    /// A Markdown document; `blob` holds its text.
    Report,
}

/// A downscaled copy of a picture, at most `THUMB_EDGE` on a side and `THUMB_MAX_BYTES` big.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Thumb {
    /// Hash of the blob holding the bytes.
    pub blob: String,
    pub width: u32,
    pub height: u32,
    /// `image/jpeg`, or `image/png` for a picture with transparency.
    pub mime: String,
}

/// A picture a report's Markdown names.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Embedded {
    /// The image's address exactly as the Markdown parser reports it (not percent-decoded).
    pub src: String,
    pub blob: String,
    pub bytes: u64,
    pub mime: String,
    pub width: u32,
    pub height: u32,
    pub thumb: Thumb,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub kind: ItemKind,
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub caption: String,
    /// The path as the model wrote it, for display only: nothing is read from it again.
    pub path: String,
    /// Hash of the blob holding the original: the picture's bytes or the report's text.
    pub blob: String,
    pub bytes: u64,
    /// `image/png`, `image/jpeg`, `image/gif`, `image/webp` or `text/markdown`.
    pub mime: String,
    /// Pixels of an image; 0 for a report.
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumb: Option<Thumb>,
    /// A report's pictures that were found and read, in order of appearance.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<Embedded>,
}

/// What one `present` call showed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Presented {
    pub items: Vec<Item>,
    /// Pictures a report names that were not shown, and why.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

impl Presented {
    /// The record as stored in a result's `details`.
    pub fn details(&self) -> Value {
        serde_json::json!({ KEY: self })
    }

    /// The record in a result's `details`; `None` when there is none or it does not read.
    pub fn from_details(details: Option<&Value>) -> Option<Self> {
        serde_json::from_value(details?.get(KEY)?.clone()).ok()
    }

    /// Bytes of the serialized record.
    pub fn record_bytes(&self) -> usize {
        serde_json::to_vec(self).map_or(usize::MAX, |v| v.len())
    }
}

/// A picture a report's Markdown names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageRef {
    /// The address as the Markdown parser reports it (not percent-decoded): what `Embedded::src` holds.
    pub src: String,
    pub alt: String,
    /// The picture sits in a plain paragraph, so `segments` shows it; one inside a link, heading, list, quote,
    /// table or emphasis stays in its Markdown chunk, where a client shows its alt text.
    pub shown: bool,
}

struct Found {
    range: std::ops::Range<usize>,
    image: ImageRef,
}

fn scan(md: &str) -> Vec<Found> {
    use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
    let mut out = Vec::new();
    // Open containers other than a paragraph, and how deep inside an image the parser is.
    let (mut others, mut inside) = (0usize, 0usize);
    let mut open: Option<Found> = None;
    for (event, range) in Parser::new_ext(md, Options::ENABLE_TABLES).into_offset_iter() {
        match event {
            Event::Start(Tag::Image { dest_url, .. }) => {
                if inside == 0 {
                    let image = ImageRef { src: dest_url.to_string(), alt: String::new(), shown: others == 0 };
                    open = Some(Found { range, image });
                }
                inside += 1;
            }
            Event::End(TagEnd::Image) => {
                inside = inside.saturating_sub(1);
                if inside == 0 {
                    out.extend(open.take());
                }
            }
            Event::Text(t) | Event::Code(t) if inside > 0 => {
                if let Some(f) = open.as_mut() {
                    f.image.alt.push_str(&t);
                }
            }
            Event::SoftBreak | Event::HardBreak if inside > 0 => {
                if let Some(f) = open.as_mut() {
                    f.image.alt.push(' ');
                }
            }
            Event::Start(Tag::Paragraph) | Event::End(TagEnd::Paragraph) => {}
            Event::Start(_) if inside == 0 => others += 1,
            Event::End(_) if inside == 0 => others = others.saturating_sub(1),
            _ => {}
        }
    }
    out
}

/// The pictures a Markdown text names, each address once (shown if any use of it is), in order of appearance.
/// Code spans and code blocks name none.
pub fn image_refs(md: &str) -> Vec<ImageRef> {
    let mut out: Vec<ImageRef> = Vec::new();
    for Found { image, .. } in scan(md) {
        match out.iter_mut().find(|r| r.src == image.src) {
            Some(r) => r.shown |= image.shown,
            None => out.push(image),
        }
    }
    out
}

/// A piece of a report in reading order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Segment {
    /// Markdown exactly as written, to render as Markdown without loading anything: raw HTML shows as text, and a
    /// link or an image outside `Image` segments is never fetched. A link reference definition counts only within
    /// its own chunk.
    Markdown { text: String },
    /// A picture in a plain paragraph. `image` indexes the item's `images` when the picture was snapshotted
    /// (its `Embedded::src` equals `src`); `None` means it was not (external, unreadable, left out), and the
    /// client shows `alt` as text and never fetches `src`.
    Image { alt: String, src: String, image: Option<usize> },
}

/// A report cut into Markdown chunks and the pictures between them, matched to the item's snapshotted pictures
/// by the address the parser reports. Chunks that hold only whitespace are dropped.
pub fn segments(md: &str, images: &[Embedded]) -> Vec<Segment> {
    fn chunk(out: &mut Vec<Segment>, text: &str) {
        if !text.trim().is_empty() {
            out.push(Segment::Markdown { text: text.to_string() });
        }
    }
    let mut out = Vec::new();
    let mut at = 0;
    for Found { range, image } in scan(md).into_iter().filter(|f| f.image.shown) {
        if range.start < at || range.end > md.len() {
            continue;
        }
        chunk(&mut out, &md[at..range.start]);
        let index = images.iter().position(|e| e.src == image.src);
        out.push(Segment::Image { alt: image.alt, src: image.src, image: index });
        at = range.end;
    }
    chunk(&mut out, &md[at..]);
    out
}

impl crate::tool::ToolOutput {
    /// What the call showed, for a `present` result.
    pub fn presented(&self) -> Option<Presented> {
        Presented::from_details(self.details.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thumb() -> Thumb {
        Thumb { blob: "a".repeat(64), width: 640, height: 360, mime: "image/jpeg".into() }
    }

    #[test]
    fn the_record_survives_stored_details() {
        let p = Presented {
            items: vec![Item {
                kind: ItemKind::Image,
                title: "T".into(),
                caption: String::new(),
                path: "/x/a.png".into(),
                blob: "b".repeat(64),
                bytes: 10,
                mime: "image/png".into(),
                width: 1280,
                height: 720,
                thumb: Some(thumb()),
                images: vec![],
            }],
            notes: vec![],
        };
        let mut out = crate::tool::ToolOutput::ok("shown");
        out.details = Some(p.details());
        let back = crate::tool::ToolOutput::from_stored("shown".into(), false, out.stored_details(), vec![]);
        assert_eq!(back.presented(), Some(p));
        assert_eq!(crate::tool::ToolOutput::ok("x").presented(), None);
    }

    fn embedded(src: &str) -> Embedded {
        Embedded {
            src: src.into(),
            blob: "c".repeat(64),
            bytes: 1,
            mime: "image/png".into(),
            width: 1,
            height: 1,
            thumb: thumb(),
        }
    }

    #[test]
    fn a_report_is_cut_at_its_pictures_and_matched_by_address() {
        let md = "# Title\n\nIntro ![chart *one*](a%20b.png) after.\n\n![two](https://x.test/p.png)\n\nEnd";
        let parts = segments(md, &[embedded("a%20b.png")]);
        assert_eq!(
            parts,
            [
                Segment::Markdown { text: "# Title\n\nIntro ".into() },
                Segment::Image { alt: "chart one".into(), src: "a%20b.png".into(), image: Some(0) },
                Segment::Markdown { text: " after.\n\n".into() },
                Segment::Image { alt: "two".into(), src: "https://x.test/p.png".into(), image: None },
                Segment::Markdown { text: "\n\nEnd".into() },
            ]
        );
        let json = serde_json::to_value(&parts[1]).unwrap();
        assert_eq!(json, serde_json::json!({"type": "image", "alt": "chart one", "src": "a%20b.png", "image": 0}));
        assert_eq!(parts.iter().filter(|p| matches!(p, Segment::Markdown { .. })).count(), 3);
    }

    #[test]
    fn code_names_no_pictures_and_nested_ones_stay_in_their_chunk() {
        let md = "```\n![in a block](a.png)\n```\n\nInline `![in a span](b.png)` text.\n\n- ![in a list](c.png)\n\n[![linked](d.png)](https://x.test)\n\n# ![head](e.png)\n\n*![em](f.png)*";
        assert!(image_refs(md).iter().all(|r| !r.shown));
        assert_eq!(
            image_refs(md).iter().map(|r| r.src.as_str()).collect::<Vec<_>>(),
            ["c.png", "d.png", "e.png", "f.png"]
        );
        assert_eq!(segments(md, &[]), [Segment::Markdown { text: md.into() }]);
    }

    #[test]
    fn pictures_in_a_table_stay_in_its_markdown_chunk() {
        let md = "| ![header](a.png) |\n| --- |\n| ![cell](b.png) |";
        let refs = image_refs(md);
        assert_eq!(
            refs.iter().map(|r| (r.src.as_str(), r.shown)).collect::<Vec<_>>(),
            [("a.png", false), ("b.png", false)]
        );
        assert_eq!(segments(md, &[]), [Segment::Markdown { text: md.into() }]);
    }

    #[test]
    fn repeated_addresses_are_listed_once_and_a_report_without_pictures_is_one_chunk() {
        let refs = image_refs("![a](x.png) and ![b](x.png)\n\n- ![c](y.png)");
        assert_eq!(
            refs.iter().map(|r| (r.src.as_str(), r.shown)).collect::<Vec<_>>(),
            [("x.png", true), ("y.png", false)]
        );
        assert_eq!(segments("plain *text*", &[]), [Segment::Markdown { text: "plain *text*".into() }]);
        assert!(segments("  \n", &[]).is_empty());
    }
}
