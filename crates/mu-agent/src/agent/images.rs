//! Images for the external runtimes (Antigravity ACP, Claude Code CLI): an image's `data` may be a blob
//! reference, which those runtimes cannot read, so their requests carry the bytes read back from the store.

use mu_base::message::Image;

/// The base64 of `img`, read back from the blob store when `data` is a reference; `None` if the blob is gone.
pub(super) fn base64_of(img: &Image) -> Option<String> {
    mu_base::image::resolve(&img.data)
}

/// The text that stands in for an image whose bytes the blob store no longer has.
pub(super) fn unavailable(img: &Image) -> String {
    format!("[image unavailable: {}]", img.mime_type)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::{antigravity, claude};
    use base64::Engine;
    use mu_base::message::{Block, Message};

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest-of-the-picture";

    fn user_with(img: Image) -> Message {
        Message::User { content: vec![Block::Image(img)], timestamp: 0, synthetic: false, command: None }
    }

    #[test]
    fn a_stored_image_reaches_the_runtimes_as_base64_not_as_its_reference() {
        mu_testutil::home();
        let img = mu_base::image::from_bytes(PNG.to_vec()).unwrap();
        assert!(img.data.starts_with("blob:"), "the message keeps a reference: {}", img.data);
        let b64 = base64::engine::general_purpose::STANDARD.encode(PNG);

        let blocks = antigravity::user_message_to_acp_blocks(&user_with(img.clone()));
        let sent = blocks[0].to_wire();
        assert_eq!(sent["data"], b64, "{sent}");

        let sent = claude::user_message_to_claude(&user_with(img), None);
        assert_eq!(sent.content[0]["source"]["data"], b64, "{:?}", sent.content);
    }

    #[test]
    fn a_missing_blob_is_sent_as_a_note_not_as_a_broken_image() {
        mu_testutil::home();
        let gone = Image {
            data: format!("blob:sha256:{}", "0".repeat(64)),
            mime_type: "image/png".into(),
            ..Default::default()
        };
        let sent = antigravity::user_message_to_acp_blocks(&user_with(gone.clone()))[0].to_wire();
        assert_eq!(sent["type"], "text", "{sent}");
        assert_eq!(sent["text"], "[image unavailable: image/png]");
        let sent = claude::user_message_to_claude(&user_with(gone), None);
        assert_eq!(sent.content[0]["type"], "text", "{:?}", sent.content);
    }

    #[test]
    fn inline_data_is_kept_and_a_missing_blob_is_none() {
        let inline = Image { data: "QUJD".into(), mime_type: "image/png".into(), ..Default::default() };
        assert_eq!(base64_of(&inline).as_deref(), Some("QUJD"));
        let gone = Image { data: format!("blob:sha256:{}", "0".repeat(64)), ..inline };
        assert_eq!(base64_of(&gone), None);
        assert_eq!(unavailable(&gone), "[image unavailable: image/png]");
    }
}
