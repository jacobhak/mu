//! Role-fallback completion: the one-shot text internal calls such as titles and summaries use.

use super::client::Providers;
use super::types::{ProviderError, Request};
use anyhow::{Result, anyhow};
use mu_base::config::CacheRetention;
use mu_base::message::{Block, Message};
use mu_base::models::{self, Thinking};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// Time allowed for a one-shot completion: 60 s, or 20 tokens/s of the requested output when that is
/// longer (titles and summaries also take their own cancel token).
fn ceiling(max_tokens: u32) -> Duration {
    Duration::from_secs(60u64.max(u64::from(max_tokens) / 20))
}

/// No model serves the role asked for; callers (the plugin host) branch on it by downcast.
#[derive(Debug)]
pub struct NoModel(String);

impl std::fmt::Display for NoModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "no model configured for role {}", self.0)
    }
}

impl std::error::Error for NoModel {}

impl Providers {
    /// One-shot completion without tools or thinking. `role_or_model` is a model id, or a role
    /// (optionally `@`-prefixed) whose fallback chain is tried until one model answers.
    /// A failed request's error downcasts to its `ProviderError`.
    /// `session_id` is the parent conversation's, so the request takes its prompt-cache route.
    pub async fn complete(
        &self,
        role_or_model: &str,
        system: &str,
        prompt: &str,
        max_tokens: u32,
        session_id: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<String> {
        let sels: Vec<String> = if role_or_model.contains('/') {
            vec![role_or_model.to_string()]
        } else {
            let cfg = self.cfg();
            models::role_chain_for(role_or_model.trim_start_matches('@'), &cfg)
                .into_iter()
                .filter(|r| cfg.role(r).is_some())
                .map(|r| format!("@{r}"))
                .collect()
        };
        if sels.is_empty() {
            return Err(NoModel(role_or_model.to_string()).into());
        }
        let session_id = session_id.filter(|id| !id.is_empty());
        let isolated = (session_id.is_some() && self.cfg().mu.providers.cache_retention == CacheRetention::None)
            .then(|| uuid::Uuid::new_v4().to_string());
        let session_id = isolated.as_deref().or(session_id);
        let limit = ceiling(max_tokens);
        let mut last = anyhow!("no model");
        for sel in sels {
            let (spec, _) = match self.resolve(&sel) {
                Ok(r) => r,
                Err(e) => {
                    last = e;
                    continue;
                }
            };
            let msgs = [Message::user(prompt)];
            let req = Request {
                model: &spec,
                thinking: Rc::new(Cell::new(Thinking::Off)),
                system,
                tools: &[],
                messages: &msgs,
                max_tokens: Some(max_tokens.min(spec.max_output)),
                session_id,
            };
            let attempt = tokio::time::timeout(limit, self.stream_unwatched(&req, cancel));
            let attempt = attempt.await.unwrap_or_else(|_| {
                Err(ProviderError::Retryable {
                    msg: format!("timed out after {}s", limit.as_secs()),
                    retry_after: None,
                })
            });
            match attempt {
                Ok(Message::Assistant { content, .. }) => {
                    return Ok(content
                        .iter()
                        .filter_map(|b| match b {
                            Block::Text { text, .. } => Some(text.as_str()),
                            _ => None,
                        })
                        .collect());
                }
                Ok(_) => {}
                Err(ProviderError::Aborted) => return Err(anyhow!("aborted")),
                Err(mut e) => {
                    if let ProviderError::Retryable { msg, .. }
                    | ProviderError::RateLimit { msg, .. }
                    | ProviderError::Overflow(msg)
                    | ProviderError::Fatal(msg)
                    | ProviderError::Dropped(msg) = &mut e
                    {
                        *msg = format!("{sel}: {msg}");
                    }
                    last = e.into();
                }
            }
        }
        Err(last)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ceiling_scales_with_the_requested_output() {
        assert_eq!(ceiling(64), Duration::from_secs(60));
        assert_eq!(ceiling(13_107), Duration::from_secs(655));
    }
}
