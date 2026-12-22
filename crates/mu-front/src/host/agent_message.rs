//! A message to another live session in the controlling attachment's profile.
use serde::{Deserialize, Serialize};

pub const SEND: &str = "agent_message";
pub const WIRE: u32 = 46;
pub const MAX_TEXT: usize = 16 << 10;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Message {
    pub recipient: String,
    pub text: String,
}

pub fn validate(args: &Message, sender: &str) -> Result<(), String> {
    if args.recipient.is_empty()
        || args.recipient.len() > 128
        || !args.recipient.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    {
        return Err("Choose an agent from the live list".into());
    }
    if args.recipient == sender {
        return Err("Choose a different agent".into());
    }
    if args.text.trim().is_empty() || args.text.len() > MAX_TEXT || args.text.contains('\0') {
        return Err(format!("Enter a message of at most {MAX_TEXT} bytes"));
    }
    Ok(())
}

pub fn authorize(wire: u32, controlling: bool) -> Result<(), String> {
    if !controlling {
        return Err("Only a controlling attachment can send an agent message".into());
    }
    if wire < WIRE {
        return Err("Update and restart the host agent to send agent messages".into());
    }
    Ok(())
}
