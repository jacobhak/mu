//! Self-hosted mobile push broker. One broker serves one user on one network:
//! publishers (mu hosts) post events, the broker sends a generic Web Push or
//! APNs alert carrying only opaque `registration` and `event` IDs, and the app
//! resolves the event back to a source and session over SSH.

mod apns;
pub mod broker;
pub mod config;
pub mod error;
pub mod http;
pub mod pwa;
pub mod store;
pub mod web_push;

pub use broker::{Broker, Deliver, Publisher};
pub use config::Config;
pub use error::OpError;
pub use store::{Store, Target};

use anyhow::{Result, bail};
pub use apns::Apns as ApnsDelivery;
pub use web_push::WebPush as WebPushDelivery;

pub struct MultiDelivery {
    pub apns: Option<ApnsDelivery>,
    pub web: Option<WebPushDelivery>,
}

impl Deliver for MultiDelivery {
    async fn send(&self, target: &Target, registration: &str, event: &str, kind: &str) -> Result<bool> {
        match target {
            Target::Apns { token } => {
                let Some(apns) = &self.apns else {
                    bail!("APNs is not configured on this broker");
                };
                apns.send(token, registration, event, kind).await
            }
            Target::Web { endpoint, p256dh, auth } => {
                let Some(web) = &self.web else {
                    bail!("Web Push is not configured on this broker");
                };
                web.send(endpoint, p256dh, auth, registration, event, kind).await
            }
        }
    }
}
