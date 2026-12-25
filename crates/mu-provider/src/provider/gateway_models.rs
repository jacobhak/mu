//! The gateway's model list: its `/v1/models` rows, cached on disk per profile so the first status
//! line shows real context windows without starting the gateway.

use super::client::Providers;
use anyhow::{Result, anyhow};
use mu_base::models::GatewayModel;
use serde_json::Value;

impl Providers {
    /// The last known model list (from the on-disk cache or the latest fetch); never touches the network.
    pub fn cached_models(&self) -> Vec<GatewayModel> {
        self.gw_models.borrow().clone().unwrap_or_default()
    }

    /// Makes the next `gateway_models` or gateway request read the list again: a sign-in changes what the
    /// gateway serves.
    pub fn invalidate_gateway_models(&self) {
        self.gw_fresh.set(false);
    }

    /// Gateway `/v1/models` rows (context windows). `None` when the gateway is not running or unreachable.
    pub async fn gateway_models(&self) -> Result<Vec<GatewayModel>> {
        if self.gw_fresh.get()
            && let Some(m) = self.gw_models.borrow().as_ref()
        {
            return Ok(m.clone());
        }
        let ep = self.endpoint().await.map_err(|e| anyhow!("{e}"))?;
        let text = self
            .client()?
            .get(format!("{}/v1/models", ep.base))
            .bearer_auth(&ep.token)
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        let v: Value = serde_json::from_str(&text)?;
        let mut rows: Vec<GatewayModel> =
            v["data"].as_array().map(|a| a.iter().filter_map(model_row).collect()).unwrap_or_default();
        if rows.is_empty() {
            return Err(anyhow!("the gateway lists no models: no provider is signed in on it; /login adds one"));
        }
        // The OpenAI-shaped list does not carry effort ladders. The extended list is optional.
        if rows.iter().any(|m| m.id.starts_with("openai-codex/")) {
            let fetch = async {
                self.client()?
                    .get(format!("{}/v1/pi/models", ep.base))
                    .bearer_auth(&ep.token)
                    .send()
                    .await?
                    .error_for_status()?
                    .text()
                    .await
            };
            if let Ok(Ok(text)) = tokio::time::timeout(std::time::Duration::from_secs(2), fetch).await
                && let Ok(v) = serde_json::from_str(&text)
            {
                add_codex_efforts(&mut rows, &v);
            }
        }
        save_cache(&rows);
        *self.gw_models.borrow_mut() = Some(rows.clone());
        self.gw_fresh.set(true);
        Ok(rows)
    }
}

/// One model as the listing and the cache file both write it: `id`, `context_length`, `max_output_tokens`.
fn model_row(m: &Value) -> Option<GatewayModel> {
    Some(GatewayModel {
        id: m["id"].as_str()?.into(),
        context_length: m["context_length"].as_u64().map(|n| n as u32),
        max_output_tokens: m["max_output_tokens"].as_u64().map(|n| n as u32),
        codex_efforts: Vec::new(),
    })
}

fn add_codex_efforts(rows: &mut [GatewayModel], data: &Value) {
    let Some(models) = data["models"].as_array() else { return };
    for m in models.iter().filter(|m| m["api"] == "openai-codex-responses" && m["provider"] == "openai-codex") {
        let Some(id) = m["id"].as_str() else { continue };
        let id = format!("openai-codex/{id}");
        let Some(row) = rows.iter_mut().find(|r| r.id == id) else { continue };
        let Some(ladder) = m["thinking"]["efforts"].as_array() else { continue };
        if ladder.iter().any(|e| e == "persistent") {
            row.codex_efforts = ladder.iter().filter_map(Value::as_str).map(str::to_owned).collect();
        }
    }
}

/// Per profile: each profile's gateway serves its own models.
fn cache() -> mu_base::jsoncache::JsonCache {
    mu_base::jsoncache::JsonCache::new(mu_common::paths::profile_home().join("gateway-models.json"))
}

pub(super) fn load_cache() -> Option<Vec<GatewayModel>> {
    cache().load(|text| {
        let v: Value = serde_json::from_str(text).ok()?;
        Some(
            v.as_array()?
                .iter()
                .filter_map(|m| {
                    let mut row = model_row(m)?;
                    if row.id.starts_with("openai-codex/")
                        && let Some(ladder) = m["codex_efforts"].as_array()
                    {
                        row.codex_efforts = ladder.iter().filter_map(Value::as_str).map(str::to_owned).collect();
                    }
                    Some(row)
                })
                .collect(),
        )
    })
}

fn save_cache(rows: &[GatewayModel]) {
    if rows.is_empty() {
        return;
    }
    let v: Vec<Value> = rows
        .iter()
        .map(|m| serde_json::json!({"id": m.id, "context_length": m.context_length, "max_output_tokens": m.max_output_tokens, "codex_efforts": m.codex_efforts}))
        .collect();
    cache().save(&Value::Array(v).to_string());
}
