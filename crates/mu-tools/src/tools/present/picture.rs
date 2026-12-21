//! A picture snapshotted for `present`: the original and a bounded thumbnail, both in the blob store.

use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use mu_base::image as blobs;
use mu_base::present::{MAX_PIXELS, THUMB_EDGE, THUMB_MAX_BYTES, Thumb};
use mu_common::paths::Home;
use std::io::Cursor;
use std::path::Path;

/// Longest edges tried, largest first, until a thumbnail is small enough.
const EDGES: [u32; 5] = [THUMB_EDGE, 480, 360, 240, 160];
/// Memory the decoder may allocate for one picture.
const DECODE_ALLOC: u64 = 384 * 1024 * 1024;
/// Above this many pixels a cheaper filter does the downscale.
const FAST_ABOVE: u64 = 8_000_000;

pub(super) struct Pic {
    pub blob: String,
    pub bytes: u64,
    pub mime: &'static str,
    /// As shown, after the file's orientation is applied.
    pub width: u32,
    pub height: u32,
    pub thumb: Thumb,
}

/// The file's bytes: a regular file of at most `max` bytes, read without trusting its size.
pub(super) fn read_capped(path: &Path, max: u64) -> Result<Vec<u8>, String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let shown = path.display();
    let meta = std::fs::metadata(path).map_err(|e| format!("{shown}: {e}"))?;
    if !meta.is_file() {
        return Err(format!("{shown}: not a file"));
    }
    // A pipe swapped in after the check would block an open for reading.
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| format!("{shown}: {e}"))?;
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err(format!("{shown}: not a file"));
    }
    let mut bytes = Vec::new();
    file.take(max + 1).read_to_end(&mut bytes).map_err(|e| format!("{shown}: {e}"))?;
    if bytes.len() as u64 > max {
        return Err(format!("{shown}: too large (max {:.0} MB)", max as f64 / 1_048_576.0));
    }
    Ok(bytes)
}

fn format_of(mime: &str) -> ImageFormat {
    match mime {
        "image/png" => ImageFormat::Png,
        "image/jpeg" => ImageFormat::Jpeg,
        "image/gif" => ImageFormat::Gif,
        _ => ImageFormat::WebP,
    }
}

/// Stores `bytes` and a thumbnail of the picture they hold.
pub(super) fn make(home: &Home, bytes: &[u8]) -> Result<Pic, String> {
    let mime = blobs::sniff(bytes).ok_or("not a png, jpeg, gif or webp image")?;
    let format = format_of(mime);
    let reader = || ImageReader::with_format(Cursor::new(bytes), format);
    let (w, h) = reader().into_dimensions().map_err(|e| format!("not a readable {mime} image: {e}"))?;
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err(format!("{w}×{h} pixels is out of range (at most {} megapixels)", MAX_PIXELS / 1_000_000));
    }
    let mut decoder = reader().into_decoder().map_err(|e| format!("not a readable {mime} image: {e}"))?;
    let mut limits = Limits::no_limits();
    limits.max_alloc = Some(DECODE_ALLOC);
    decoder.set_limits(limits).map_err(|e| e.to_string())?;
    let orientation = decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder).map_err(|e| format!("not a readable {mime} image: {e}"))?;
    img.apply_orientation(orientation);
    let (thumb_bytes, tw, th, thumb_mime) = thumbnail(&img)?;
    let hash = blobs::hash_of(bytes);
    let thumb_hash = blobs::hash_of(&thumb_bytes);
    blobs::store_blob_in(home, &hash, bytes).map_err(|e| format!("cannot store the image: {e}"))?;
    blobs::store_blob_in(home, &thumb_hash, &thumb_bytes).map_err(|e| format!("cannot store the thumbnail: {e}"))?;
    Ok(Pic {
        blob: hash,
        bytes: bytes.len() as u64,
        mime,
        width: img.width(),
        height: img.height(),
        thumb: Thumb { blob: thumb_hash, width: tw, height: th, mime: thumb_mime.into() },
    })
}

fn thumbnail(img: &DynamicImage) -> Result<(Vec<u8>, u32, u32, &'static str), String> {
    let alpha = img.color().has_alpha();
    let fast = u64::from(img.width()) * u64::from(img.height()) > FAST_ABOVE;
    for edge in EDGES {
        let scaled;
        let small = if img.width().max(img.height()) > edge {
            let filter =
                if fast { image::imageops::FilterType::Triangle } else { image::imageops::FilterType::Lanczos3 };
            scaled = img.resize(edge, edge, filter);
            &scaled
        } else {
            img
        };
        let mut out = Vec::new();
        let (mime, written) = if alpha {
            ("image/png", small.write_to(&mut Cursor::new(&mut out), ImageFormat::Png))
        } else {
            let rgb = small.to_rgb8();
            let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 80);
            ("image/jpeg", rgb.write_with_encoder(enc))
        };
        written.map_err(|e| format!("cannot make a thumbnail: {e}"))?;
        if out.len() <= THUMB_MAX_BYTES {
            return Ok((out, small.width(), small.height(), mime));
        }
    }
    Err("cannot make a thumbnail under the size limit".into())
}

#[cfg(test)]
pub(super) fn test_png(w: u32, h: u32) -> Vec<u8> {
    let img =
        image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x % 251) as u8, (y % 241) as u8, ((x + y) % 239) as u8]));
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png).unwrap();
    out
}
