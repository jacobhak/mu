//! The client's half of an agent's encrypted state: when it attaches to an agent whose state is locked,
//! it unwraps the data key with its SSH private key and returns it in `state_unlock`; to an agent that has
//! no state key yet, it offers to set one up for its public key. The calls and the terminal are traits so
//! the flow runs the same before the UI (a prompt), on a reconnect (no prompt), from a dialog and in tests.

use crate::host::state::{InitArgs, STATE_INIT, STATE_STATUS, STATE_UNLOCK, STATE_WRAPPED, StateStatus};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use mu_common::sealed::{self, Kind, SealedError, Wrapped};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

/// Passphrase attempts before the agent is left locked.
const TRIES: usize = 3;

/// Host calls on the agent. Driven on one thread, so the futures need not be `Send`.
#[allow(async_fn_in_trait)]
pub trait Calls {
    async fn call(&mut self, name: &str, args: Value) -> Result<Value, String>;
}

/// Where the user is asked. The questions are async so a UI can answer from a dialog.
#[allow(async_fn_in_trait)]
pub trait Terminal {
    /// Whether the user can be asked something now.
    fn interactive(&self) -> bool;
    fn say(&mut self, text: &str);
    async fn confirm(&mut self, question: &str) -> bool;
    /// A line typed without echo; `None` when none can be read.
    async fn secret(&mut self, prompt: &str) -> Option<Zeroizing<String>>;
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing to do: no state key, or it is open already.
    Open,
    Unlocked,
    Initialised,
    /// The agent is still locked, or still has no state key; the user was told why.
    Pending,
}

pub fn public_key_path(private: &Path) -> PathBuf {
    let mut s = private.as_os_str().to_owned();
    s.push(".pub");
    PathBuf::from(s)
}

pub async fn settle(calls: &mut impl Calls, key: Option<&Path>, term: &mut impl Terminal) -> Outcome {
    // An agent from before state encryption has no such call: nothing to settle.
    let Ok(status) = calls.call(STATE_STATUS, Value::Null).await else { return Outcome::Open };
    let Ok(status) = serde_json::from_value::<StateStatus>(status) else { return Outcome::Open };
    if status.locked {
        return match status.kind {
            Some(Kind::Recipients) => unlock(calls, key, term).await,
            Some(Kind::Raw) => {
                term.say(
                    "the agent's state is locked, and its key comes from the agent's own configuration: \
                     it cannot be unlocked from here",
                );
                Outcome::Pending
            }
            None => Outcome::Open,
        };
    }
    if status.needs_init() {
        return init(calls, key, term).await;
    }
    Outcome::Open
}

async fn unlock(calls: &mut impl Calls, key: Option<&Path>, term: &mut impl Terminal) -> Outcome {
    const LOCKED: &str = "the agent's state is locked";
    let Some(path) = key else {
        term.say(&format!("{LOCKED} and no SSH key is set for it: attach with --state-key to unlock"));
        return Outcome::Pending;
    };
    let private = match std::fs::read_to_string(path) {
        Ok(t) => Zeroizing::new(t),
        Err(e) => {
            term.say(&format!(
                "{LOCKED}, and {} cannot be read ({e}): pass --state-key with the key that unlocks it",
                path.display()
            ));
            return Outcome::Pending;
        }
    };
    let wrapped = match calls.call(STATE_WRAPPED, Value::Null).await {
        Ok(v) => match serde_json::from_value::<Wrapped>(v) {
            Ok(w) => w,
            Err(e) => {
                term.say(&format!("{LOCKED}: the agent's wrapped key is unreadable: {e}"));
                return Outcome::Pending;
            }
        },
        Err(e) => {
            term.say(&format!("{LOCKED}: {e}"));
            return Outcome::Pending;
        }
    };
    let needs_passphrase = sealed::identity_needs_passphrase(&private);
    let mut passphrase: Option<Zeroizing<String>> = None;
    let mut wrong = 0;
    let dk = loop {
        match sealed::unwrap_with_identity(&wrapped, &private, passphrase.as_deref().map(String::as_str)) {
            Ok(dk) => break dk,
            Err(SealedError::NotARecipient) => {
                let accepted: Vec<&str> = wrapped.entries.iter().map(|e| e.fingerprint.as_str()).collect();
                term.say(&format!(
                    "{LOCKED}, and {} is not one of the keys that unlock it: the agent accepts {}",
                    path.display(),
                    accepted.join(", ")
                ));
                return Outcome::Pending;
            }
            // The key is a recipient but encrypted: ask once, or again after a wrong passphrase.
            Err(SealedError::Format(_)) if needs_passphrase && passphrase.is_none() => {
                if !term.interactive() {
                    term.say(&format!(
                        "{LOCKED}: attach again with a terminal to unlock it ({} needs its passphrase)",
                        path.display()
                    ));
                    return Outcome::Pending;
                }
                match term.secret(&format!("passphrase for {}: ", path.display())).await {
                    Some(p) => passphrase = Some(p),
                    None => {
                        term.say(&format!("{LOCKED}: no passphrase could be read"));
                        return Outcome::Pending;
                    }
                }
            }
            Err(SealedError::WrongKey) if needs_passphrase => {
                wrong += 1;
                term.say("wrong passphrase");
                if wrong >= TRIES {
                    term.say(&format!("{LOCKED}: too many wrong passphrases"));
                    return Outcome::Pending;
                }
                match term.secret(&format!("passphrase for {}: ", path.display())).await {
                    Some(p) => passphrase = Some(p),
                    None => return Outcome::Pending,
                }
            }
            Err(e) => {
                term.say(&format!("{LOCKED}: {}: {e}", path.display()));
                return Outcome::Pending;
            }
        }
    };
    let text = Zeroizing::new(STANDARD.encode(dk.as_bytes()));
    drop(dk);
    let args = json!({ "dk": text.as_str() });
    drop(text);
    match calls.call(STATE_UNLOCK, args).await {
        Ok(_) => {
            term.say("the agent's state is unlocked");
            Outcome::Unlocked
        }
        Err(e) => {
            term.say(&format!("{LOCKED}: the agent refused the key: {e}"));
            Outcome::Pending
        }
    }
}

async fn init(calls: &mut impl Calls, key: Option<&Path>, term: &mut impl Terminal) -> Outcome {
    const NONE: &str = "the agent has no state key yet, so its credentials are not encrypted";
    if !term.interactive() {
        term.say(&format!("{NONE}: attach with a terminal to set one up"));
        return Outcome::Pending;
    }
    let Some(private) = key else {
        term.say(&format!("{NONE}: no SSH key is set for it (--state-key)"));
        return Outcome::Pending;
    };
    let public = public_key_path(private);
    let line = match std::fs::read_to_string(&public) {
        Ok(t) => t.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default().to_string(),
        Err(e) => {
            term.say(&format!("{NONE}, and {} cannot be read ({e})", public.display()));
            return Outcome::Pending;
        }
    };
    if !line.starts_with("ssh-ed25519 ") {
        term.say(&format!(
            "{NONE}: {} is not an ssh-ed25519 key (make one with `ssh-keygen -t ed25519`)",
            public.display()
        ));
        return Outcome::Pending;
    }
    term.say(&format!("{NONE}.\nThe key {} would be the one that unlocks it:\n  {line}", public.display()));
    if !term.confirm("Encrypt the agent's credentials so only that key unlocks them? [y/N] ").await {
        term.say("left unencrypted");
        return Outcome::Pending;
    }
    match calls.call(STATE_INIT, json!(InitArgs { recipients: vec![line] })).await {
        Ok(_) => {
            term.say(&format!("the agent's credentials are now encrypted; {} unlocks them", private.display()));
            Outcome::Initialised
        }
        Err(e) => {
            term.say(&format!("{NONE}: it refused: {e}"));
            Outcome::Pending
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Script {
        interactive: bool,
        said: Vec<String>,
    }

    impl Terminal for Script {
        fn interactive(&self) -> bool {
            self.interactive
        }

        fn say(&mut self, text: &str) {
            self.said.push(text.to_string());
        }

        async fn confirm(&mut self, _: &str) -> bool {
            false
        }

        async fn secret(&mut self, _: &str) -> Option<Zeroizing<String>> {
            None
        }
    }

    #[tokio::test]
    async fn an_agent_without_the_state_calls_asks_nothing() {
        struct Old;
        impl Calls for Old {
            async fn call(&mut self, name: &str, _: Value) -> Result<Value, String> {
                Err(format!("the host has no call {name}"))
            }
        }
        let mut t = Script { interactive: true, ..Default::default() };
        assert_eq!(settle(&mut Old, None, &mut t).await, Outcome::Open);
        assert!(t.said.is_empty());
    }

    #[test]
    fn the_public_key_sits_beside_the_private_one() {
        assert_eq!(public_key_path(Path::new("/h/.ssh/id_ed25519")), Path::new("/h/.ssh/id_ed25519.pub"));
    }
}
