//! The state key (unlock and setup): the passphrase panel, a wrong passphrase's retry,
//! the host's refusal, and the set-up offer for an agent with no state key yet. The passphrase is not echoed, and no
//! masked field is drawn: only a pasted key is masked. The dock holds the unlock in the app today (Phase 3); this
//! panel is not driven yet.
use super::{Buttons, Common, Facts, Field, Panel, Status, Tone};
use crate::ux::secret::Entry;

/// The passphrase's field: its text is never shown, so `typed` stays empty in every state.
pub fn passphrase(status: Option<Status>, host: Option<String>) -> Panel {
    Panel::Field(Field {
        common: Common {
            title: "The agent's state is locked".into(),
            host,
            status,
            notes: vec!["passphrase for ~/.ssh/id_ed25519:".into()],
        },
        label: "Passphrase".into(),
        value: Entry::blank(true),
        placeholder: String::new(),
        buttons: Buttons { leading: vec!["Leave Locked"], primary: Some("Unlock"), ..Buttons::default() },
    })
}

/// A wrong passphrase: the tries left (three in all, as the TUI takes them).
pub fn retry(tries_left: usize, host: Option<String>) -> Panel {
    let left = crate::ux::copy::count(tries_left, "try", "tries");
    passphrase(Some(Status { tone: Tone::Warn, line: format!("Wrong passphrase · {left} left").into() }), host)
}

/// An agent with no state key: its public key, and whether to encrypt its credentials to it.
pub fn offer(public_key: &str, host: Option<String>) -> Panel {
    Panel::Facts(Facts {
        common: Common {
            title: "The agent has no state key yet".into(),
            host,
            status: None,
            notes: vec![
                "The agent's credentials are not encrypted. Its public key:".into(),
                "Encrypt the agent's credentials so only that key unlocks them?".into(),
            ],
        },
        blocks: vec![vec![public_key.into()]],
        rows: Vec::new(),
        buttons: Buttons { leading: vec!["Leave Unencrypted"], primary: Some("Encrypt"), ..Buttons::default() },
    })
}

/// The host refused further passphrases after too many wrong keys.
pub fn refused(host: Option<String>) -> Panel {
    passphrase(
        Some(Status { tone: Tone::Err, line: "The host refused: too many wrong keys. Wait a minute.".into() }),
        host,
    )
}
