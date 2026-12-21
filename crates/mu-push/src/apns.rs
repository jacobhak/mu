//! APNs (sandbox) sender: ES256 provider-token JWT over HTTP/2.

use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};

const HOST: &str = "https://api.sandbox.push.apple.com";
const JWT_TTL: Duration = Duration::from_secs(45 * 60);
const EXPIRY_SECS: u64 = 60 * 60;

pub struct Apns {
    client: reqwest::Client,
    topic: String,
    team: String,
    key_id: String,
    key: EcdsaKeyPair,
    rng: SystemRandom,
    jwt: Mutex<Option<(String, Instant)>>,
}

impl Apns {
    pub fn new(topic: &str, team: &str, key_id: &str, key_path: &Path) -> Result<Self> {
        let pem = std::fs::read_to_string(key_path).with_context(|| format!("read APNs key {}", key_path.display()))?;
        Self::from_key(topic, team, key_id, parse_p8(&pem)?)
    }

    fn from_key(topic: &str, team: &str, key_id: &str, key: EcdsaKeyPair) -> Result<Self> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(20))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .context("build APNs client")?;
        Ok(Self {
            client,
            topic: topic.into(),
            team: team.into(),
            key_id: key_id.into(),
            key,
            rng: SystemRandom::new(),
            jwt: Mutex::new(None),
        })
    }

    /// `Ok(false)`: the token is invalid and must be dropped. `Err`: retry.
    pub(crate) async fn send(&self, token: &str, registration: &str, event: &str, kind: &str) -> Result<bool> {
        if token.is_empty() || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
            bail!("device token is not hex");
        }
        let body = payload(registration, event, kind)?;
        let jwt = self.provider_token()?;
        let expiration = now_secs() + EXPIRY_SECS;
        let resp = self
            .client
            .post(format!("{HOST}/3/device/{token}"))
            .bearer_auth(&jwt)
            .header("apns-topic", &self.topic)
            .header("apns-push-type", "alert")
            .header("apns-priority", "10")
            .header("apns-expiration", expiration.to_string())
            .header("apns-collapse-id", event)
            .json(&body)
            .send()
            .await
            .map_err(|e| anyhow!("APNs request failed: {}", e.without_url()))?;
        let status = resp.status().as_u16();
        let text = resp.text().await.unwrap_or_default();
        classify(status, &text)
    }

    fn provider_token(&self) -> Result<String> {
        let mut cached = self.jwt.lock().map_err(|_| anyhow!("APNs token cache unavailable"))?;
        if let Some((jwt, at)) = cached.as_ref()
            && at.elapsed() < JWT_TTL
        {
            return Ok(jwt.clone());
        }
        let jwt = make_jwt(&self.key, &self.rng, &self.key_id, &self.team, now_secs())?;
        *cached = Some((jwt.clone(), Instant::now()));
        Ok(jwt)
    }
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn parse_p8(pem: &str) -> Result<EcdsaKeyPair> {
    let b64: String = pem.lines().filter(|l| !l.starts_with("-----")).flat_map(|l| l.split_whitespace()).collect();
    let der = STANDARD.decode(b64).context("APNs key is not valid PEM")?;
    EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &der)
        .map_err(|_| anyhow!("APNs key is not a P-256 PKCS#8 key"))
}

fn make_jwt(key: &EcdsaKeyPair, rng: &SystemRandom, key_id: &str, team: &str, iat: u64) -> Result<String> {
    let header = serde_json::json!({"alg": "ES256", "kid": key_id});
    let claims = serde_json::json!({"iss": team, "iat": iat});
    let signing_input = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(&header)?),
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims)?),
    );
    let sig = key.sign(rng, signing_input.as_bytes()).map_err(|_| anyhow!("sign APNs provider token"))?;
    Ok(format!("{signing_input}.{}", URL_SAFE_NO_PAD.encode(sig.as_ref())))
}

fn payload(registration: &str, event: &str, kind: &str) -> Result<serde_json::Value> {
    let text = match kind {
        "input" => "A session needs your attention",
        "idle" => "A session is now idle",
        _ => bail!("unknown event kind"),
    };
    Ok(serde_json::json!({
        "aps": {"alert": text},
        "registration": registration,
        "event": event,
    }))
}

fn classify(status: u16, body: &str) -> Result<bool> {
    if status == 200 {
        return Ok(true);
    }
    let reason = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("reason").and_then(|r| r.as_str().map(String::from)))
        .unwrap_or_default();
    match (status, reason.as_str()) {
        (410, _) => Ok(false),
        (400, "BadDeviceToken" | "DeviceTokenNotForTopic") => Ok(false),
        (_, "Unregistered") => Ok(false),
        (403, "ExpiredProviderToken" | "InvalidProviderToken") => {
            Err(anyhow!("APNs rejected provider token ({reason})"))
        }
        _ => Err(anyhow!("APNs returned {status} {reason}")),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED, KeyPair, UnparsedPublicKey};

    fn pem() -> String {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let b64 = STANDARD.encode(pkcs8.as_ref());
        format!("-----BEGIN PRIVATE KEY-----\n{b64}\n-----END PRIVATE KEY-----\n")
    }

    fn sender() -> Apns {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        Apns::from_key("com.example.mu", "TEAM", "KEY", parse_p8(&pem()).unwrap()).unwrap()
    }

    #[test]
    fn jwt_is_verifiable_es256_with_kid_and_iss() {
        let key = parse_p8(&pem()).unwrap();
        let jwt = make_jwt(&key, &SystemRandom::new(), "KEY123", "TEAM456", 1700000000).unwrap();
        let parts: Vec<&str> = jwt.split('.').collect();
        assert_eq!(parts.len(), 3);
        let header: serde_json::Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[0]).unwrap()).unwrap();
        let claims: serde_json::Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
        assert_eq!(header["alg"], "ES256");
        assert_eq!(header["kid"], "KEY123");
        assert_eq!(claims["iss"], "TEAM456");
        assert_eq!(claims["iat"], 1700000000);
        let sig = URL_SAFE_NO_PAD.decode(parts[2]).unwrap();
        assert_eq!(sig.len(), 64);
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, key.public_key().as_ref())
            .verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &sig)
            .unwrap();
    }

    #[test]
    fn caches_token() {
        let apns = sender();
        let a = apns.provider_token().unwrap();
        assert_eq!(a, apns.provider_token().unwrap());
    }

    #[test]
    fn rejects_garbage_key() {
        assert!(parse_p8("-----BEGIN PRIVATE KEY-----\nnot base64!!\n-----END PRIVATE KEY-----").is_err());
        assert!(parse_p8("-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----").is_err());
    }

    #[test]
    fn payload_is_generic_with_opaque_ids() {
        let reg = "11111111-1111-4111-8111-111111111111";
        let ev = "22222222-2222-4222-8222-222222222222";
        let p = payload(reg, ev, "input").unwrap();
        assert_eq!(p["aps"]["alert"], "A session needs your attention");
        assert_eq!(p["registration"], reg);
        assert_eq!(p["event"], ev);
        assert_eq!(p.as_object().unwrap().len(), 3);
        let p = payload(reg, ev, "idle").unwrap();
        assert_eq!(p["aps"]["alert"], "A session is now idle");
        assert!(payload(reg, ev, "other").is_err());
    }

    #[test]
    fn response_handling() {
        assert!(classify(200, "").unwrap());
        assert!(!classify(410, r#"{"reason":"Unregistered"}"#).unwrap());
        assert!(!classify(400, r#"{"reason":"BadDeviceToken"}"#).unwrap());
        assert!(!classify(400, r#"{"reason":"DeviceTokenNotForTopic"}"#).unwrap());
        assert!(classify(403, r#"{"reason":"ExpiredProviderToken"}"#).is_err());
        assert!(classify(429, r#"{"reason":"TooManyRequests"}"#).is_err());
        assert!(classify(503, "").is_err());
        assert!(classify(400, r#"{"reason":"PayloadEmpty"}"#).is_err());
    }

    #[tokio::test]
    async fn send_rejects_non_hex_token_without_echoing_it() {
        let err = sender().send("zz/../secret", "r", "e", "input").await.unwrap_err();
        assert!(!err.to_string().contains("secret"));
    }
}
