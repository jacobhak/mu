//! Log in and log out (gui-wireframes 7c, "Log in: API keys"): the login picker's rows, a stored key's menu, the key
//! flow's steps (where to get a key, paste masked, `$VAR` or a command, checking, no answer, chat use), the removal
//! picker. The rows are built from the host's key facts; the flow's screens (`mu_front::flow::key`) map to the
//! screens here.
use super::{Buttons, Common, Field, List, Panel, Row, Status, Tone};
use mu_base::custom::KeyState;
use mu_front::host::gateway_login::LoginRow;
use mu_front::host::keys::{KeyFacts, KeyInfo, KeyRow, TargetKind};

/// A row of the login picker, and what choosing it opens.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// "Continue with ChatGPT": the account's menu when signed in, else the sign-in.
    ChatGpt,
    /// A provider's or search service's key (`KEY_TARGET` resolves it).
    ApiKey(String),
    /// A custom endpoint, to edit (its id).
    EditCustom(String),
    /// "+ Add a custom endpoint…".
    NewCustom,
    /// A gateway plugin's sign-in (`None`: its program asks which provider).
    Gateway(Option<String>),
}

/// The gateway's sign-in rows, which go after the ChatGPT row as in the TUI's `/login`.
pub fn with_gateway(mut rows: Vec<(Row, Target)>, gateway: Vec<LoginRow>) -> Vec<(Row, Target)> {
    let at = rows.len().min(1);
    let extra = gateway
        .into_iter()
        .map(|g| (row(&g.label, "signs in here, through the gateway", false), Target::Gateway(g.id)));
    rows.splice(at..at, extra);
    rows
}

/// The login picker's rows, ChatGPT first, as `api_key_items` and `chatgpt::login_item` build them in the TUI.
pub fn rows(facts: &KeyFacts) -> Vec<(Row, Target)> {
    let mut out = vec![(row("Continue with ChatGPT", &chatgpt_detail(facts), false), Target::ChatGpt)];
    for r in &facts.rows {
        out.push((row(&api_label(r), &key_detail(r), false), Target::ApiKey(r.id.clone())));
    }
    for c in &facts.customs {
        let label =
            if c.keyless { format!("Custom endpoint: {}", c.label) } else { format!("API key: {} (custom)", c.label) };
        out.push((row(&label, state_word(c.state), false), Target::ApiKey(c.id.clone())));
        let edit = format!("Edit custom endpoint: {}", c.label);
        out.push((row(&edit, "address, key, models, reasoning", false), Target::EditCustom(c.id.clone())));
    }
    out.push((row("+ Add a custom endpoint…", "guided: address, key, models", false), Target::NewCustom));
    out
}

/// The picker as a panel: the key facts' error above the rows when the file did not read.
pub fn picker(rows: Vec<(Row, Target)>, selected: usize, error: Option<&str>, host: Option<String>) -> Panel {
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
        hints: vec![("↩", "Choose"), ("Esc", "Back")],
    })
}

/// Where to get a key, then the ways to give one (the key flow's picker).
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
        hints: vec![("↩", "Choose"), ("Esc", "Back")],
    })
}

/// A pasted key: masked, the field takes the keys. The text is the composer's bullets, never the key.
pub fn paste(label: &str, typed: &str, host: Option<String>) -> Panel {
    Panel::Field(Field {
        common: Common {
            title: format!("{label} API key"),
            host,
            status: None,
            notes: vec![format!("paste the {label} key and press Enter (Esc cancels)")],
        },
        label: "Key".into(),
        value: typed.into(),
        placeholder: "sk-…".into(),
        masked: true,
        buttons: Buttons { leading: vec!["Cancel"], primary: Some("Continue") },
    })
}

/// A command that prints the key: typed as shown, not masked, kept out of history.
pub fn command(label: &str, typed: &str, host: Option<String>) -> Panel {
    Panel::Field(Field {
        common: Common {
            title: format!("{label} API key"),
            host,
            status: None,
            notes: vec!["type the command that prints the key and press Enter (Esc cancels)".into()],
        },
        label: "Command".into(),
        value: typed.into(),
        placeholder: "a command".into(),
        masked: false,
        buttons: Buttons { leading: vec!["Cancel"], primary: Some("Continue") },
    })
}

/// The key is being checked with the provider; nothing is saved yet.
pub fn checking(label: &str, host: Option<String>) -> Panel {
    Panel::Loading(Common {
        title: format!("{label} API key"),
        host,
        status: Some(Status { tone: Tone::Working, line: format!("checking the key with {label}…") }),
        notes: Vec::new(),
    })
}

/// The provider did not answer: the key is not confirmed, and the user decides.
pub fn no_answer(label: &str, rows: Vec<Row>, host: Option<String>) -> Panel {
    Panel::List(List {
        common: Common {
            title: format!("{label} did not answer"),
            host,
            status: Some(Status {
                tone: Tone::Warn,
                line: format!("no answer from {label}; the key is not confirmed"),
            }),
            notes: Vec::new(),
        },
        rows,
        selected: 0,
        blocks: Vec::new(),
        hints: vec![("↩", "Choose"), ("Esc", "Cancel")],
    })
}

/// Whether chat models use the key, once a key that works is in hand.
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
        hints: vec![("↩", "Choose"), ("Esc", "Cancel")],
    })
}

/// The rows of `chat_use` and of a stored key's menu: "Yes" and "No", the current one marked.
pub fn chat_rows(id: &str, current: Option<bool>) -> Vec<Row> {
    let yes = if current == Some(true) { "current" } else { "billed per token instead of your gateway login" };
    let no = if current == Some(false) { "current" } else { "anthropic/* chat keeps going through the gateway" };
    vec![
        row(&format!("Yes: {id}/* chat models use this key"), yes, current == Some(true)),
        row("No: web search and other chosen uses only", no, current == Some(false)),
    ]
}

/// `/logout`: the stored keys and the ChatGPT sign-in. A picked row is removed at once.
pub fn logout(rows: Vec<Row>, host: Option<String>) -> Panel {
    menu("Remove a key or sign out", rows, host)
}

/// A row with its label and detail; `check` draws the checkmark column.
pub fn row(label: &str, detail: &str, check: bool) -> Row {
    Row { label: label.into(), detail: detail.into(), check }
}

fn api_label(r: &KeyRow) -> String {
    match r.kind {
        TargetKind::Search => format!("API key: {} (web search)", r.label),
        _ => format!("API key: {}", r.label),
    }
}

fn key_detail(r: &KeyRow) -> String {
    let mut detail = if r.stored {
        "key saved".to_string()
    } else if r.env_set {
        format!("${} is set", r.env_hint)
    } else {
        "not set".to_string()
    };
    if r.kind == TargetKind::Provider && r.stored {
        detail.push_str(if r.routes_chat { " · chat" } else { " · not for chat" });
    }
    detail
}

fn chatgpt_detail(facts: &KeyFacts) -> String {
    match facts.chatgpt.as_ref() {
        Some(a) if a.plan_usage => format!("signed in as {} · chat on your plan", a.label),
        Some(a) if a.signed_in => "signed in · plan usage not enabled".into(),
        _ => "not signed in".into(),
    }
}

/// The word a custom endpoint's key state shows (`labels::key_state_word` in the TUI).
pub fn state_word(state: KeyState) -> &'static str {
    match state {
        KeyState::NotNeeded => "no auth",
        KeyState::Saved => "key",
        KeyState::Disabled => "key not for chat",
        KeyState::Missing => "key missing",
    }
}

/// A key's label for the screens: the provider's name.
pub fn label_of(info: &KeyInfo) -> &str {
    &info.label
}

/// The sample screens the scenes draw, in the sketch's states.
pub mod sample {
    use super::*;

    pub const KEY_URL: &str = "https://console.anthropic.com/settings/keys";

    pub fn login_rows() -> Vec<(Row, Target)> {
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
        rows(&facts)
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
        paste("Anthropic", "sk-ant-api03-k7Qp2x", None)
    }

    pub fn command_panel() -> Panel {
        command("Anthropic", "op read op://Private/Anthropic/key", None)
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

    pub fn status_line(line: &str) -> Status {
        Status { tone: Tone::Err, line: line.into() }
    }
}
