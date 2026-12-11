//! Log in and log out: the login picker's rows, a stored key's menu, the key
//! flow's steps (where to get a key, paste masked, `$VAR` or a command, checking, no answer, chat use), the removal
//! picker. The rows are built from the host's key facts; the flow's screens (`mu_front::flow::key`) map to the
//! screens here.
use super::{Buttons, Common, Field, List, Panel, Row, Status, Tone};
use crate::ux::secret::Entry;
use mu_front::host::gateway_login::LoginRow;
use mu_front::host::keys::{KeyFacts, LoginTarget, login_items};

pub use mu_front::host::keys::key_state_word as state_word;

/// The login picker's rows and what each opens, as the TUI's `/login` lists them.
pub fn rows(facts: &KeyFacts, gateway: Vec<LoginRow>) -> Vec<(Row, LoginTarget)> {
    login_items(facts, gateway).into_iter().map(|i| (row(&i.label, &i.detail, false), i.target)).collect()
}

/// The picker as a panel: the key facts' error above the rows when the file did not read.
pub fn picker(rows: Vec<(Row, LoginTarget)>, selected: usize, error: Option<&str>, host: Option<String>) -> Panel {
    Panel::List(List {
        common: Common {
            title: "Log in".into(),
            host,
            status: error.map(|e| Status { tone: Tone::Err, line: e.into() }),
            notes: Vec::new(),
        },
        rows: rows.into_iter().map(|(r, _)| r).collect(),
        selected,
        blocks: Vec::new(),
        filter: String::new(),
        hints: vec![("↩", "Choose"), ("Esc", "Close")],
    })
}

/// A stored key's menu, or a key's answers: the rows the flow sent with its title.
pub fn menu(title: &str, rows: Vec<Row>, host: Option<String>) -> Panel {
    Panel::List(List {
        common: Common { title: title.into(), host, status: None, notes: Vec::new() },
        rows,
        selected: 0,
        blocks: Vec::new(),
        filter: String::new(),
        hints: vec![("↩", "Choose"), ("Esc", "Back")],
    })
}

/// Where to get a key, then the ways to give one (the key flow's picker).
#[cfg(feature = "shots")]
pub fn choose(label: &str, key_url: &str, rows: Vec<Row>, host: Option<String>) -> Panel {
    let mut notes = Vec::new();
    if !key_url.is_empty() {
        notes.push(format!("{label} API keys: create one at {key_url}"));
    }
    Panel::List(List {
        common: Common { title: format!("{label} API key"), host, status: None, notes },
        rows,
        selected: 0,
        blocks: Vec::new(),
        filter: String::new(),
        hints: vec![("↩", "Choose"), ("Esc", "Back")],
    })
}

/// A pasted key: always drawn as bullets, whatever `typed` is; the field takes the keys.
pub fn paste(label: &str, typed: &Entry, host: Option<String>) -> Panel {
    Panel::Field(Field {
        common: Common {
            title: format!("{label} API key"),
            host,
            status: None,
            notes: vec![format!("paste the {label} key and press Enter (Esc cancels)")],
        },
        label: "Key".into(),
        value: typed.hide(),
        placeholder: "sk-…".into(),
        buttons: Buttons { leading: vec!["Cancel"], primary: Some("Continue"), ..Buttons::default() },
    })
}

/// A command that prints the key: typed as shown, not masked, kept out of history.
pub fn command(label: &str, typed: &Entry, host: Option<String>) -> Panel {
    Panel::Field(Field {
        common: Common {
            title: format!("{label} API key"),
            host,
            status: None,
            notes: vec!["type the command that prints the key and press Enter (Esc cancels)".into()],
        },
        label: "Command".into(),
        value: typed.clone(),
        placeholder: "a command".into(),
        buttons: Buttons { leading: vec!["Cancel"], primary: Some("Continue"), ..Buttons::default() },
    })
}

/// The key is being checked with the provider; nothing is saved yet.
#[cfg(feature = "shots")]
pub fn checking(label: &str, host: Option<String>) -> Panel {
    Panel::Loading(Common {
        title: format!("{label} API key"),
        host,
        status: Some(Status { tone: Tone::Working, line: format!("Checking the key with {label}…").into() }),
        notes: Vec::new(),
    })
}

/// The provider did not answer: the key is not confirmed, and the user decides.
#[cfg(feature = "shots")]
pub fn no_answer(label: &str, rows: Vec<Row>, host: Option<String>) -> Panel {
    Panel::List(List {
        common: Common {
            title: format!("{label} did not answer"),
            host,
            status: Some(Status {
                tone: Tone::Warn,
                line: format!("No answer from {label}; the key is not confirmed").into(),
            }),
            notes: Vec::new(),
        },
        rows,
        selected: 0,
        blocks: Vec::new(),
        filter: String::new(),
        hints: vec![("↩", "Choose"), ("Esc", "Cancel")],
    })
}

/// Whether chat models use the key, once a key that works is in hand.
#[cfg(feature = "shots")]
pub fn chat_use(label: &str, rows: Vec<Row>, host: Option<String>) -> Panel {
    Panel::List(List {
        common: Common {
            title: format!("Use this {label} key for chat models?"),
            host,
            status: None,
            notes: Vec::new(),
        },
        rows,
        selected: 0,
        blocks: Vec::new(),
        filter: String::new(),
        hints: vec![("↩", "Choose"), ("Esc", "Cancel")],
    })
}

/// The rows of `chat_use` and of a stored key's menu: "Yes" and "No", the current one marked.
#[cfg(feature = "shots")]
pub fn chat_rows(provider: &str, current: Option<bool>) -> Vec<Row> {
    let yes = if current == Some(true) { "current" } else { "billed per token instead of your gateway login" };
    let no = if current == Some(false) { "current" } else { "anthropic/* chat keeps going through the gateway" };
    vec![
        row(&format!("Yes: {provider}/* chat models use this key"), yes, current == Some(true)),
        row("No: web search and other chosen uses only", no, current == Some(false)),
    ]
}

/// `/logout`: the stored keys and the ChatGPT sign-in. A picked row is removed at once.
pub fn logout(rows: Vec<Row>, host: Option<String>) -> Panel {
    let mut p = menu("Remove a key or sign out", rows, host);
    if let Panel::List(l) = &mut p {
        l.hints = vec![("↩", "Choose"), ("Esc", "Close")];
    }
    p
}

/// A row with its label and detail; `check` draws the checkmark column.
pub fn row(label: &str, detail: &str, check: bool) -> Row {
    Row { label: label.into(), detail: detail.into(), check }
}

/// The sample screens the scenes draw, in the sketch's states.
#[cfg(feature = "shots")]
pub mod sample {
    use super::*;
    use mu_front::host::keys::{KeyRow, TargetKind};

    pub const KEY_URL: &str = "https://console.anthropic.com/settings/keys";

    pub fn login_rows() -> Vec<(Row, LoginTarget)> {
        let facts = KeyFacts {
            rows: vec![
                KeyRow {
                    id: "anthropic".into(),
                    label: "Anthropic".into(),
                    kind: TargetKind::Provider,
                    env_hint: "ANTHROPIC_API_KEY".into(),
                    stored: true,
                    env_set: false,
                    routes_chat: true,
                },
                KeyRow {
                    id: "openai".into(),
                    label: "OpenAI".into(),
                    kind: TargetKind::Provider,
                    env_hint: "OPENAI_API_KEY".into(),
                    stored: false,
                    env_set: true,
                    routes_chat: false,
                },
                KeyRow {
                    id: "exa".into(),
                    label: "Exa".into(),
                    kind: TargetKind::Search,
                    env_hint: "EXA_API_KEY".into(),
                    stored: false,
                    env_set: false,
                    routes_chat: false,
                },
            ],
            chatgpt: None,
            customs: Vec::new(),
            error: None,
        };
        rows(&facts, Vec::new())
    }

    pub fn picker_panel() -> Panel {
        super::picker(login_rows(), 0, None, Some("this Mac".into()))
    }

    pub fn rejected() -> Panel {
        let mut p = super::picker(login_rows(), 2, Some("401 Unauthorized. Nothing was saved. Try another key."), None);
        if let Panel::List(l) = &mut p
            && let Some(s) = l.common.status.as_mut()
        {
            s.tone = Tone::Err;
        }
        p
    }

    pub fn menu_panel() -> Panel {
        menu(
            "Anthropic API key",
            vec![
                row("Yes: anthropic/* chat models use this key", "current", true),
                row(
                    "No: web search and other chosen uses only",
                    "anthropic/* chat keeps going through the gateway",
                    false,
                ),
                row("Replace the key", "paste, use a variable or a command", false),
                row("Cancel", "nothing changes", false),
            ],
            None,
        )
    }

    pub fn choose_panel() -> Panel {
        choose(
            "Anthropic",
            KEY_URL,
            vec![
                row("Paste a key", "shown as bullets", false),
                row("Use $ANTHROPIC_API_KEY", "already set", false),
                row("Use a command", "a command that prints the key", false),
            ],
            None,
        )
    }

    pub fn paste_panel() -> Panel {
        paste("Anthropic", &Entry::hidden("sk-ant-api03-k7Qp2x"), None)
    }

    pub fn command_panel() -> Panel {
        command("Anthropic", &Entry::plain("op read op://Private/Anthropic/key"), None)
    }

    pub fn checking_panel() -> Panel {
        checking("Anthropic", None)
    }

    pub fn no_answer_panel() -> Panel {
        no_answer(
            "Anthropic",
            vec![
                row("Save anyway", "use the key without checking it", false),
                row("Cancel", "nothing is saved", false),
            ],
            None,
        )
    }

    pub fn chat_use_panel() -> Panel {
        chat_use("Anthropic", chat_rows("anthropic", None), None)
    }

    pub fn logout_panel() -> Panel {
        logout(
            vec![
                row("ChatGPT sign-in", "sign out and revoke", false),
                row("Anthropic", "remove this key", false),
                row("Exa (web search)", "remove this key", false),
            ],
            Some("this Mac".into()),
        )
    }
}
