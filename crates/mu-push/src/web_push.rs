//! RFC 8291 (`aes128gcm` payload encryption) and RFC 8292 (VAPID) Web Push sender.

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use aws_lc_rs::aead::{AES_128_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use aws_lc_rs::agreement::{self, ECDH_P256, UnparsedPublicKey};
use aws_lc_rs::hkdf::{HKDF_SHA256, KeyType, Salt};
use aws_lc_rs::rand::{SecureRandom, SystemRandom};
use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD as B64};

const RECORD_SIZE: u32 = 4096;
const MAX_PLAINTEXT: usize = RECORD_SIZE as usize - 17 - 1;
const VAPID_LIFETIME_SECS: i64 = 12 * 3600;
const TTL_SECS: u64 = 60 * 60;
pub const MAX_ENDPOINT_LEN: usize = 2048;

/// PKCS#8 v1 DER prefix for a P-256 ECPrivateKey without the optional public key field.
const P256_PKCS8_PREFIX: [u8; 35] = [
    0x30, 0x41, 0x02, 0x01, 0x00, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a,
    0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x04, 0x27, 0x30, 0x25, 0x02, 0x01, 0x01, 0x04, 0x20,
];

#[derive(Clone, Copy)]
struct Len(usize);

impl KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}

pub struct Vapid {
    key: EcdsaKeyPair,
    public: String,
    subject: String,
    rng: SystemRandom,
}

impl Vapid {
    /// Load a VAPID private key from a file containing either a 32-byte base64url
    /// P-256 scalar (the standard Web Push format) or a PKCS#8 PEM key.
    pub fn from_file(path: &Path, subject: &str) -> Result<Self> {
        let text = std::fs::read_to_string(path).with_context(|| format!("read VAPID key {}", path.display()))?;
        Self::parse(&text, subject)
    }

    pub fn parse(text: &str, subject: &str) -> Result<Self> {
        let trimmed = text.trim();
        let der = if trimmed.starts_with("-----") {
            let b64: String =
                trimmed.lines().filter(|l| !l.starts_with("-----")).flat_map(|l| l.split_whitespace()).collect();
            STANDARD.decode(b64).context("VAPID PEM is not valid base64")?
        } else {
            let raw = B64.decode(trimmed).context("VAPID private key is not valid base64url")?;
            if raw.len() != 32 {
                bail!("VAPID private key must be a 32-byte P-256 scalar");
            }
            pkcs8_from_scalar(&raw)
        };
        let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &der)
            .map_err(|_| anyhow!("VAPID key is not a valid P-256 key"))?;
        let public = B64.encode(key.public_key().as_ref());
        Ok(Self { key, public, subject: subject.to_owned(), rng: SystemRandom::new() })
    }

    /// Generate a fresh random P-256 VAPID keypair, returning `(private_b64url, public_b64url)`.
    pub fn generate() -> Result<(String, String)> {
        let rng = SystemRandom::new();
        for _ in 0..16 {
            let mut scalar = [0u8; 32];
            rng.fill(&mut scalar).map_err(|_| anyhow!("random bytes unavailable"))?;
            let der = pkcs8_from_scalar(&scalar);
            if let Ok(key) = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &der) {
                return Ok((B64.encode(scalar), B64.encode(key.public_key().as_ref())));
            }
        }
        bail!("failed to generate P-256 VAPID key")
    }

    pub fn public_key(&self) -> &str {
        &self.public
    }

    pub fn authorization(&self, endpoint: &str, now: i64) -> Result<String> {
        let parsed = reqwest::Url::parse(endpoint).context("parse push endpoint")?;
        if parsed.scheme() != "https" || parsed.host_str().is_none() {
            bail!("endpoint has no https origin");
        }
        let audience = parsed.origin().ascii_serialization();
        let header = B64.encode(br#"{"typ":"JWT","alg":"ES256"}"#);
        let claims = B64.encode(
            serde_json::json!({
                "aud": audience,
                "exp": now + VAPID_LIFETIME_SECS,
                "sub": self.subject,
            })
            .to_string(),
        );
        let signing_input = format!("{header}.{claims}");
        let sig = self.key.sign(&self.rng, signing_input.as_bytes()).map_err(|_| anyhow!("sign VAPID JWT"))?;
        Ok(format!("vapid t={signing_input}.{}, k={}", B64.encode(sig.as_ref()), self.public))
    }
}

fn pkcs8_from_scalar(scalar: &[u8]) -> Vec<u8> {
    let mut der = Vec::with_capacity(P256_PKCS8_PREFIX.len() + scalar.len());
    der.extend_from_slice(&P256_PKCS8_PREFIX);
    der.extend_from_slice(scalar);
    der
}

fn is_allowed_push_host(host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    h == "web.push.apple.com"
        || h.ends_with(".push.apple.com")
        || h == "fcm.googleapis.com"
        || h == "updates.push.services.mozilla.com"
        || h.ends_with(".notify.windows.com")
}

pub fn encrypt(payload: &[u8], p256dh: &str, auth: &str) -> Result<Vec<u8>> {
    let rng = SystemRandom::new();
    let mut salt = [0u8; 16];
    rng.fill(&mut salt).map_err(|_| anyhow!("random salt unavailable"))?;
    let as_secret = agreement::PrivateKey::generate(&ECDH_P256).map_err(|_| anyhow!("ECDH keygen failed"))?;
    encrypt_with(&as_secret, salt, payload, p256dh, auth)
}

fn encrypt_with(
    as_secret: &agreement::PrivateKey,
    salt: [u8; 16],
    payload: &[u8],
    p256dh: &str,
    auth: &str,
) -> Result<Vec<u8>> {
    if payload.len() > MAX_PLAINTEXT {
        bail!("payload exceeds one record");
    }
    let ua_bytes = B64.decode(p256dh).context("p256dh is not valid base64url")?;
    if ua_bytes.len() != 65 || ua_bytes[0] != 0x04 {
        bail!("p256dh is not an uncompressed P-256 point");
    }
    let auth_bytes = B64.decode(auth).context("auth is not valid base64url")?;
    if auth_bytes.len() != 16 {
        bail!("auth secret must be 16 bytes");
    }

    let as_public = as_secret.compute_public_key().map_err(|_| anyhow!("compute public key"))?;
    let peer = UnparsedPublicKey::new(&ECDH_P256, &ua_bytes);
    let shared: Vec<u8> = agreement::agree(as_secret, peer, anyhow!("ECDH agreement failed"), |s| Ok(s.to_vec()))?;

    let mut ikm = [0u8; 32];
    let ikm_prk = Salt::new(HKDF_SHA256, &auth_bytes).extract(&shared);
    ikm_prk
        .expand(&[b"WebPush: info\0", &ua_bytes, as_public.as_ref()], Len(32))
        .map_err(|_| anyhow!("HKDF expand ikm"))?
        .fill(&mut ikm)
        .map_err(|_| anyhow!("HKDF fill ikm"))?;

    let prk = Salt::new(HKDF_SHA256, &salt).extract(&ikm);
    let mut cek = [0u8; 16];
    let mut nonce = [0u8; 12];
    prk.expand(&[b"Content-Encoding: aes128gcm\0"], Len(16))
        .map_err(|_| anyhow!("HKDF expand cek"))?
        .fill(&mut cek)
        .map_err(|_| anyhow!("HKDF fill cek"))?;
    prk.expand(&[b"Content-Encoding: nonce\0"], Len(12))
        .map_err(|_| anyhow!("HKDF expand nonce"))?
        .fill(&mut nonce)
        .map_err(|_| anyhow!("HKDF fill nonce"))?;

    let mut in_out = Vec::with_capacity(payload.len() + 1 + AES_128_GCM.tag_len());
    in_out.extend_from_slice(payload);
    in_out.push(0x02);
    let key = LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &cek).map_err(|_| anyhow!("AES key"))?);
    key.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::empty(), &mut in_out)
        .map_err(|_| anyhow!("AES-128-GCM encrypt"))?;

    let pub_bytes = as_public.as_ref();
    let mut body = Vec::with_capacity(16 + 4 + 1 + pub_bytes.len() + in_out.len());
    body.extend_from_slice(&salt);
    body.extend_from_slice(&RECORD_SIZE.to_be_bytes());
    body.push(pub_bytes.len() as u8);
    body.extend_from_slice(pub_bytes);
    body.extend_from_slice(&in_out);
    Ok(body)
}

/// Validate a browser PushSubscription before storing it.
pub fn validate_subscription(endpoint: &str, p256dh: &str, auth: &str) -> Result<()> {
    if endpoint.is_empty() || endpoint.len() > MAX_ENDPOINT_LEN {
        bail!("invalid endpoint length");
    }
    let url = reqwest::Url::parse(endpoint).context("invalid endpoint URL")?;
    let Some(host) = url.host_str() else {
        bail!("endpoint has no host");
    };
    if url.scheme() != "https"
        || url.port().is_some_and(|p| p != 443)
        || !url.username().is_empty()
        || url.password().is_some()
        || !is_allowed_push_host(host)
    {
        bail!("endpoint must be an HTTPS URL on an approved push service");
    }
    encrypt(b"", p256dh, auth)?;
    Ok(())
}

pub struct WebPush {
    client: reqwest::Client,
    vapid: Vapid,
}

impl WebPush {
    pub fn new(subject: &str, key_path: &Path) -> Result<Self> {
        let vapid = Vapid::from_file(key_path, subject)?;
        Self::from_vapid(vapid)
    }

    pub fn from_vapid(vapid: Vapid) -> Result<Self> {
        let client = reqwest::Client::builder()
            .https_only(true)
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(20))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .context("build Web Push client")?;
        Ok(Self { client, vapid })
    }

    pub fn public_key(&self) -> &str {
        self.vapid.public_key()
    }

    /// `Ok(false)`: the push service reports the subscription is gone (404/410).
    /// `Err`: transient failure, retried by the publisher.
    pub(crate) async fn send(
        &self,
        endpoint: &str,
        p256dh: &str,
        auth: &str,
        registration: &str,
        event: &str,
        kind: &str,
    ) -> Result<bool> {
        let body_text = match kind {
            "input" => "A session needs your attention",
            "idle" => "A session is now idle",
            _ => bail!("unknown event kind"),
        };
        let payload = serde_json::json!({
            "title": "mu",
            "body": body_text,
            "registration": registration,
            "event": event,
            "tag": event,
        })
        .to_string();
        let encrypted = encrypt(payload.as_bytes(), p256dh, auth)?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        let authorization = self.vapid.authorization(endpoint, now)?;
        let resp = self
            .client
            .post(endpoint)
            .header("Content-Encoding", "aes128gcm")
            .header("Content-Type", "application/octet-stream")
            .header("TTL", TTL_SECS.to_string())
            .header("Urgency", "high")
            .header("Authorization", authorization)
            .body(encrypted)
            .send()
            .await
            .map_err(|e| anyhow!("Web Push request failed: {}", e.without_url()))?;
        let status = resp.status().as_u16();
        if (200..300).contains(&status) {
            return Ok(true);
        }
        if matches!(status, 404 | 410) {
            return Ok(false);
        }
        Err(anyhow!("Web Push service returned HTTP {status}"))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey as VerifyKey};

    fn b64(s: &str) -> Vec<u8> {
        B64.decode(s).unwrap()
    }

    fn decrypt(body: &[u8], ua_secret: &agreement::PrivateKey, auth: &[u8; 16]) -> Vec<u8> {
        let salt = &body[..16];
        assert_eq!(u32::from_be_bytes(body[16..20].try_into().unwrap()), RECORD_SIZE);
        let id_len = body[20] as usize;
        let as_pub = &body[21..21 + id_len];
        let mut buf = body[21 + id_len..].to_vec();
        let ua_pub = ua_secret.compute_public_key().unwrap();
        let peer = UnparsedPublicKey::new(&ECDH_P256, as_pub);
        let shared: Vec<u8> = agreement::agree(ua_secret, peer, (), |s| Ok(s.to_vec())).unwrap();

        let mut ikm = [0u8; 32];
        Salt::new(HKDF_SHA256, auth)
            .extract(&shared)
            .expand(&[b"WebPush: info\0", ua_pub.as_ref(), as_pub], Len(32))
            .unwrap()
            .fill(&mut ikm)
            .unwrap();
        let prk = Salt::new(HKDF_SHA256, salt).extract(&ikm);
        let mut cek = [0u8; 16];
        let mut nonce = [0u8; 12];
        prk.expand(&[b"Content-Encoding: aes128gcm\0"], Len(16)).unwrap().fill(&mut cek).unwrap();
        prk.expand(&[b"Content-Encoding: nonce\0"], Len(12)).unwrap().fill(&mut nonce).unwrap();

        let key = LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &cek).unwrap());
        let plain = key.open_in_place(Nonce::assume_unique_for_key(nonce), Aad::empty(), &mut buf).unwrap();
        assert_eq!(plain.last(), Some(&0x02));
        plain[..plain.len() - 1].to_vec()
    }

    #[test]
    fn rfc_8291_appendix_a_vector() {
        let as_secret =
            agreement::PrivateKey::from_private_key(&ECDH_P256, &b64("yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw"))
                .unwrap();
        let salt: [u8; 16] = b64("DGv6ra1nlYgDCS1FRnbzlw").try_into().unwrap();
        let body = encrypt_with(
            &as_secret,
            salt,
            b"When I grow up, I want to be a watermelon",
            "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4",
            "BTBZMqHH6r4Tts7J_aSIgg",
        )
        .unwrap();
        assert_eq!(
            B64.encode(body),
            "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN"
        );
    }

    #[test]
    fn encrypted_payload_round_trips_to_subscriber() {
        let ua_secret = agreement::PrivateKey::generate(&ECDH_P256).unwrap();
        let ua_pub = B64.encode(ua_secret.compute_public_key().unwrap().as_ref());
        let auth = [0x42u8; 16];
        let body = encrypt(b"hello mu", &ua_pub, &B64.encode(auth)).unwrap();
        assert_eq!(decrypt(&body, &ua_secret, &auth), b"hello mu");
    }

    #[test]
    fn oversize_payload_is_rejected() {
        let ua_secret = agreement::PrivateKey::generate(&ECDH_P256).unwrap();
        let ua_pub = B64.encode(ua_secret.compute_public_key().unwrap().as_ref());
        let auth = B64.encode([0x11u8; 16]);
        assert!(encrypt(&vec![b'x'; MAX_PLAINTEXT + 1], &ua_pub, &auth).is_err());
    }

    #[test]
    fn generated_vapid_jwt_verifies_against_public_key() {
        let (priv_b64, pub_b64) = Vapid::generate().unwrap();
        let vapid = Vapid::parse(&priv_b64, "mailto:ops@example.com").unwrap();
        assert_eq!(vapid.public_key(), pub_b64);
        let header = vapid.authorization("https://web.push.apple.com/abc/def?x=1", 1_000).unwrap();
        let token = header.strip_prefix("vapid t=").unwrap().split(", k=").next().unwrap();
        let (signing_input, signature) = token.rsplit_once('.').unwrap();
        let key = VerifyKey::new(&ECDSA_P256_SHA256_FIXED, b64(vapid.public_key()));
        key.verify(signing_input.as_bytes(), &b64(signature)).unwrap();
        let claims: serde_json::Value = serde_json::from_slice(&b64(signing_input.split('.').nth(1).unwrap())).unwrap();
        assert_eq!(claims["aud"], "https://web.push.apple.com");
        assert_eq!(claims["sub"], "mailto:ops@example.com");
        assert_eq!(claims["exp"], 1_000 + VAPID_LIFETIME_SECS);
    }

    #[test]
    fn validates_subscription_endpoint_and_keys() {
        let ua_secret = agreement::PrivateKey::generate(&ECDH_P256).unwrap();
        let ua_pub = B64.encode(ua_secret.compute_public_key().unwrap().as_ref());
        let auth = B64.encode([0x11u8; 16]);
        validate_subscription("https://web.push.apple.com/sub/123", &ua_pub, &auth).unwrap();
        validate_subscription("https://fcm.googleapis.com/fcm/send/abc", &ua_pub, &auth).unwrap();
        assert!(validate_subscription("http://web.push.apple.com/sub/123", &ua_pub, &auth).is_err());
        assert!(validate_subscription("https://web.push.apple.com:8443/sub/123", &ua_pub, &auth).is_err());
        assert!(validate_subscription("https://internal.example.com/hook", &ua_pub, &auth).is_err());
        assert!(validate_subscription("https://user@web.push.apple.com/sub/123", &ua_pub, &auth).is_err());
        assert!(validate_subscription("https://web.push.apple.com/sub/123", "bad", &auth).is_err());
    }
}
