//! The provider contract: the request and stream types, errors, how a route authenticates, and
//! the decoder a wire hands its response bytes to.

use super::providers::{AuthStyle, ProviderDef};
use mu_base::message::{Message, Usage};
use mu_base::models::{ModelSpec, Thinking};
use mu_base::tool::ToolDef;
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

/// How a request authenticates.
pub(crate) enum Auth {
    Bearer(String),
    XApiKey(String),
    /// A keyless custom endpoint: no auth header at all.
    None,
}

impl Auth {
    pub fn for_def(def: &ProviderDef, key: &str) -> Self {
        match def.auth {
            AuthStyle::XApiKey => Self::XApiKey(key.into()),
            AuthStyle::Bearer => Self::Bearer(key.into()),
        }
    }

    /// The key goes in a header marked sensitive, so it never shows in debug output.
    pub fn apply(&self, rb: reqwest::RequestBuilder) -> Result<reqwest::RequestBuilder, ProviderError> {
        Ok(match self {
            Self::None => rb,
            Self::Bearer(t) => rb.bearer_auth(t),
            Self::XApiKey(k) => {
                let mut v = reqwest::header::HeaderValue::from_str(k).map_err(|_| {
                    ProviderError::Fatal("the API key contains characters a header cannot carry".into())
                })?;
                v.set_sensitive(true);
                rb.header("x-api-key", v)
            }
        })
    }
}

pub struct Request<'a> {
    pub model: &'a ModelSpec,
    /// Shared so retries and later requests of a turn pick up a level the user set mid-turn.
    pub thinking: Rc<Cell<Thinking>>,
    pub system: &'a str,
    pub tools: &'a [ToolDef],
    pub messages: &'a [Message],
    pub max_tokens: Option<u32>,
    /// Session used for prompt-cache routing, normally the conversation's id.
    pub session_id: Option<&'a str>,
}

impl Request<'_> {
    pub(super) fn cache_session(&self) -> Option<&str> {
        self.session_id.filter(|id| !id.is_empty())
    }
}

pub enum StreamEvent<'a> {
    Text(&'a str),
    Thinking(&'a str),
    ToolCallStart {
        id: &'a str,
        name: &'a str,
    },
    /// Raw fragment of the call's JSON arguments.
    ToolCallDelta {
        id: &'a str,
        json: &'a str,
    },
    Retry {
        attempt: u32,
        max_attempts: u32,
        delay: Duration,
        reason: String,
    },
    /// A note for the user about the reply (e.g. the model declined to continue).
    Notice(String),
    /// The response headers of a successful request arrived.
    Headers {
        status: u16,
    },
    /// Data arrived that produced no other event; at most once a second.
    Progress,
    /// Tokens a failed attempt was billed for before it failed; the retry is billed separately.
    FailedAttemptUsage(Usage),
}

#[derive(Debug, Clone)]
pub enum ProviderError {
    Retryable {
        msg: String,
        retry_after: Option<Duration>,
    },
    RateLimit {
        msg: String,
        retry_after: Option<Duration>,
    },
    Overflow(String),
    Fatal(String),
    /// The stream was cut and the failover chain's next model should take over.
    Dropped(String),
    /// Anthropic stopped after streaming reasoning, with no text or tool calls. Other classifier
    /// refusals are fatal, not candidates for recovery.
    ReasoningRefusal,
    Aborted,
}

impl std::fmt::Display for ProviderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Retryable { msg, .. }
            | Self::RateLimit { msg, .. }
            | Self::Overflow(msg)
            | Self::Fatal(msg)
            | Self::Dropped(msg) => f.write_str(msg),
            Self::ReasoningRefusal => f.write_str("the model refused after reasoning only"),
            Self::Aborted => f.write_str("aborted"),
        }
    }
}

impl std::error::Error for ProviderError {}

/// Turns the bytes of one response stream into events and, at the end, the assistant message.
pub(crate) trait Decoder {
    fn feed(&mut self, chunk: &[u8], ev: &mut dyn FnMut(StreamEvent)) -> Result<Option<Message>, ProviderError>;
    fn saw_data(&self) -> bool;
    /// The message when the stream ended without its own end marker, if the content is complete enough.
    fn finish(&mut self) -> Option<Message> {
        None
    }
    /// Usage seen so far, for billing an attempt that fails before its message completes.
    fn usage(&self) -> Usage {
        Usage::default()
    }
}
