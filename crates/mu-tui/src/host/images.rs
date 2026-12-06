//! `image_bytes`: the stored bytes of an image, for a client that holds only its metadata.

use super::local::{Local, Registry};
use super::{Answer, ready};
use std::rc::Rc;

pub use mu_front::host::images::{IMAGE_BYTES, ImageBytes, ImageReply};

pub(super) fn register(r: &mut Registry) {
    r.add(IMAGE_BYTES, |_: &Rc<Local>, args| -> Answer { ready(args, image_bytes) });
}

fn image_bytes(a: ImageBytes) -> Result<ImageReply, String> {
    mu_base::image::blob_bytes(&a.blob)
        .map(|data_b64| ImageReply { data_b64 })
        .ok_or_else(|| "the image is gone".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stored_image_is_read_by_its_hash_and_a_missing_one_says_so() {
        mu_testutil::home();
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        let img = mu_base::image::from_bytes(png).unwrap();
        let hash = mu_base::image::blob_hash(&img.data).unwrap().to_string();
        let got = image_bytes(ImageBytes { blob: hash }).unwrap();
        assert_eq!(Some(got.data_b64), mu_base::image::resolve(&img.data));
        assert!(image_bytes(ImageBytes { blob: "0".repeat(64) }).is_err());
    }
}
