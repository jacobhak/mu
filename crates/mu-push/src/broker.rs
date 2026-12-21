//! Credentials, pairing, and the publish path.

use crate::error::{BAD_REQUEST, DELIVERY_FAILED, NOT_FOUND, OpError};
use crate::store::{self, PAIR_TTL_SECS, Store, Target, uuid_v4};
use crate::web_push;
use anyhow::Result;
use aws_lc_rs::digest;
use serde::Deserialize;
use std::future::Future;
use subtle::ConstantTimeEq;

const MAX_SESSION_LEN: usize = 512;

/// Sends one alert. `Ok(false)` means the token/subscription is permanently
/// invalid; `Err` is transient and retried by the publisher.
pub trait Deliver: Send + Sync + 'static {
    fn send(
        &self,
        target: &Target,
        registration: &str,
        event: &str,
        kind: &str,
    ) -> impl Future<Output = Result<bool>> + Send;
}

pub struct Publisher {
    pub name: String,
    /// Reported by `resolve`; empty means the broker's own host.
    pub source: String,
    secret: [u8; 32],
}

impl Publisher {
    pub fn new(name: &str, source: &str, secret: &str) -> Self {
        Self { name: name.into(), source: source.into(), secret: hash(secret) }
    }
}

fn hash(s: &str) -> [u8; 32] {
    let d = digest::digest(&digest::SHA256, s.as_bytes());
    let mut out = [0u8; 32];
    out.copy_from_slice(d.as_ref());
    out
}

pub struct WebMeta {
    pub public_key: String,
    pub public_url: Option<String>,
}

pub struct Broker<D> {
    pub store: Store,
    publishers: Vec<Publisher>,
    enroll_secret: [u8; 32],
    deliver: D,
    apns_enabled: bool,
    web: Option<WebMeta>,
    /// Serializes publishes so a publisher retry cannot race its original.
    publish_lock: tokio::sync::Mutex<()>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PublishReq {
    event: String,
    session: String,
    kind: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PairReq {
    registration: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WebSubscribeReq {
    code: String,
    endpoint: String,
    p256dh: String,
    auth: String,
}

impl<D: Deliver> Broker<D> {
    pub fn new(store: Store, publishers: Vec<Publisher>, enroll_secret: &str, deliver: D) -> Self {
        Self {
            store,
            publishers,
            enroll_secret: hash(enroll_secret),
            deliver,
            apns_enabled: true,
            web: None,
            publish_lock: tokio::sync::Mutex::new(()),
        }
    }

    pub fn with_apns_enabled(mut self, enabled: bool) -> Self {
        self.apns_enabled = enabled;
        self
    }

    pub fn with_web_push(mut self, public_key: String, public_url: Option<String>) -> Self {
        self.web = Some(WebMeta { public_key, public_url });
        self
    }

    pub fn apns_enabled(&self) -> bool {
        self.apns_enabled
    }

    pub fn web_vapid_key(&self) -> Option<&str> {
        self.web.as_ref().map(|w| w.public_key.as_str())
    }

    /// The publisher whose credential `authorization` carries.
    pub fn publisher(&self, authorization: Option<&str>) -> Option<&Publisher> {
        let h = hash(bearer(authorization)?);
        let mut found = None;
        for p in &self.publishers {
            if bool::from(p.secret.ct_eq(&h)) {
                found = Some(p);
            }
        }
        found
    }

    pub fn is_enroller(&self, authorization: Option<&str>) -> bool {
        bearer(authorization).is_some_and(|t| bool::from(self.enroll_secret.ct_eq(&hash(t))))
    }

    /// Mint a short-lived Web Push pairing code for `registration`.
    pub fn pair(&self, body: &[u8], now: i64) -> Result<String, OpError> {
        let Some(web) = &self.web else {
            return Err(NOT_FOUND);
        };
        let req: PairReq = serde_json::from_slice(body).map_err(|_| BAD_REQUEST)?;
        let reg = uuid_v4(&req.registration).ok_or(BAD_REQUEST)?;
        let code = self.store.create_pairing(&reg, now)?;
        let mut out = serde_json::json!({ "code": code, "expires_in": PAIR_TTL_SECS });
        if let Some(url) = &web.public_url {
            out["url"] = serde_json::Value::String(url.clone());
        }
        Ok(out.to_string())
    }

    /// Redeem a pairing code from the PWA and save its PushSubscription.
    pub fn web_subscribe(&self, body: &[u8], now: i64) -> Result<String, OpError> {
        if self.web.is_none() {
            return Err(NOT_FOUND);
        }
        let req: WebSubscribeReq = serde_json::from_slice(body).map_err(|_| BAD_REQUEST)?;
        web_push::validate_subscription(&req.endpoint, &req.p256dh, &req.auth).map_err(|_| BAD_REQUEST)?;
        self.store.complete_pairing(&req.code, &req.endpoint, &req.p256dh, &req.auth, now)?;
        Ok(r#"{"ok":true}"#.into())
    }

    /// Send the event to every device not yet delivered to. Any transient
    /// failure fails the call so the publisher retries; devices already
    /// delivered to are not sent again.
    pub async fn publish(&self, publisher: &Publisher, body: &[u8]) -> Result<String, OpError> {
        let req: PublishReq = serde_json::from_slice(body).map_err(|_| BAD_REQUEST)?;
        let event = uuid_v4(&req.event).ok_or(BAD_REQUEST)?;
        if req.session.is_empty() || req.session.len() > MAX_SESSION_LEN {
            return Err(BAD_REQUEST);
        }
        if !matches!(req.kind.as_str(), "input" | "idle") {
            return Err(BAD_REQUEST);
        }
        let _guard = self.publish_lock.lock().await;
        let pending = self.store.begin_publish_for(
            &event,
            &publisher.source,
            &req.session,
            &req.kind,
            self.apns_enabled,
            self.web.is_some(),
            store::now(),
        )?;
        let mut failed = false;
        for p in pending {
            match self.deliver.send(&p.target, &p.registration, &event, &req.kind).await {
                Ok(true) => self.store.mark_delivered(&p.registration, &event)?,
                Ok(false) => {
                    eprintln!("mu-push: target rejected for registration {}", p.registration);
                    self.store.invalidate_target(&p.registration, &p.target, &event)?;
                }
                Err(e) => {
                    eprintln!("mu-push: delivery to registration {} failed: {e:#}", p.registration);
                    failed = true;
                }
            }
        }
        if failed { Err(DELIVERY_FAILED) } else { Ok("{}".into()) }
    }
}

fn bearer(authorization: Option<&str>) -> Option<&str> {
    let (scheme, token) = authorization?.split_once(' ')?;
    (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty()).then_some(token.trim())
}
