//! Sign in with ChatGPT (table row "ChatGPT sign-in"): the flow runs on the host; the URL and the
//! pasted redirect cross the wire. The tokens never do: a finished sign-in waits on the host until
//! `chatgpt_save`, and a signed-out account until `chatgpt_revoke`.

use serde::{Deserialize, Serialize};

/// Whether an account is saved, and whether it is signed in: `Option<bool>`.
pub const CHATGPT_STATUS: &str = "chatgpt_status";
/// `()` -> `Flow`: starts the sign-in; the id the host keys it by, which its pushes and calls carry.
pub const CHATGPT_START: &str = "chatgpt_start";
pub const CHATGPT_PASTE: &str = "chatgpt_paste";
pub const CHATGPT_CANCEL: &str = "chatgpt_cancel";
pub const CHATGPT_SAVE: &str = "chatgpt_save";
pub const CHATGPT_SIGN_OUT: &str = "chatgpt_sign_out";
pub const CHATGPT_FORGET: &str = "chatgpt_forget";
pub const CHATGPT_REVOKE: &str = "chatgpt_revoke";

/// Pushed: the authorization URL of a waiting sign-in (`Url`).
pub const URL: &str = "chatgpt_url";
/// Pushed: a line the waiting sign-in reports (`Notice`).
pub const NOTICE: &str = "chatgpt_notice";
/// Pushed: the sign-in ended (`Done`).
pub const DONE: &str = "chatgpt_done";

/// Names one sign-in by the id the host minted for it at `CHATGPT_START`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Flow {
    pub flow: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Url {
    pub flow: u64,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Notice {
    pub flow: u64,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Done {
    pub flow: u64,
    /// Why the sign-in did not finish; none when it did (and waits for `chatgpt_save`).
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Paste {
    pub flow: u64,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    pub label: String,
    pub plan_usage: bool,
    pub welcome: bool,
}

/// The account a sign-out or a forget dropped.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Gone {
    pub label: String,
    /// Names the tokens the host keeps for `chatgpt_revoke`; none when the account was not signed in.
    pub revoke: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Revoke {
    pub revoke: u64,
}
