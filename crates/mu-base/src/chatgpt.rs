//! Names a client shows for signing in with ChatGPT.

/// The provider id of models that run on the plan: `openai-chatgpt/gpt-6.1-sol`. A separate id from
/// `openai` (API key) so the model picker, not a precedence rule, chooses the credential.
pub const PROVIDER_ID: &str = "openai-chatgpt";
/// Shown after `· ` in the status line and next to models in pickers.
pub const LABEL: &str = "ChatGPT plan";
pub const USAGE_URL: &str = "https://chatgpt.com/settings/usage";
pub const AUTH_BASE: &str = "https://auth.openai.com";
