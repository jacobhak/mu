//! Web search setup: the seven backends in fixed order, the approval of a
//! keyless one, and the done state. Opened by `/web`, or as the agent's request, in the same panel.
#[cfg(feature = "shots")]
use super::{Buttons, Facts, login::row};
use super::{Common, List, Panel, Row, Status, Tone};

#[cfg(feature = "shots")]
pub const BACKENDS: [(&str, &str); 7] = [
    ("Parallel (no key)", "approve next"),
    ("Parallel (API key)", "add a key next"),
    ("Exa (no key)", "approve next"),
    ("Exa (API key)", "key saved"),
    ("Anthropic web search (API key)", "add a key next"),
    ("OpenAI web search (API key)", "add a key next"),
    ("Off", "nothing is contacted"),
];

pub const CONTEXT: &str = "mu sends the query the model writes, never your files or conversation, to the backend you choose. Nothing is contacted until you choose. Change this any time with /web.";

/// The backend picker: `lead` is the agent's request when it asked, and Esc then cancels the request (else closes).
pub fn picker(rows: Vec<Row>, selected: usize, lead: Option<&str>, host: Option<String>) -> Panel {
    let status = lead.map(|l| Status { tone: Tone::Info, line: l.into() });
    let esc = if lead.is_some() { "Cancel" } else { "Close" };
    Panel::List(List {
        common: Common {
            title: "Web search: choose where searches go".into(),
            host,
            status,
            notes: vec![
                CONTEXT.into(),
                "Parallel's free endpoint: queries go to it without a key, after you approve it.".into(),
            ],
        },
        rows,
        selected,
        blocks: Vec::new(),
        filter: String::new(),
        hints: vec![("↩", "Choose"), ("Esc", esc)],
    })
}

/// Parallel's keyless endpoint, approved before it is used.
#[cfg(feature = "shots")]
pub fn approve(host: Option<String>) -> Panel {
    Panel::List(List {
        common: Common {
            title: "Approve Parallel's free endpoint?".into(),
            host,
            status: None,
            notes: vec![
                "Queries go to Parallel's free endpoint, which needs no key. The approval is saved on this host."
                    .into(),
            ],
        },
        rows: vec![row("Approve", "", false), row("Back", "", false), row("Cancel", "", false)],
        selected: 0,
        blocks: Vec::new(),
        filter: String::new(),
        hints: vec![("↩", "Choose"), ("Esc", "Cancel")],
    })
}

/// Done: the backend is written on the host.
#[cfg(feature = "shots")]
pub fn done(line: &str, host: Option<String>) -> Panel {
    Panel::Facts(Facts {
        common: Common {
            title: "Web search".into(),
            host,
            status: Some(Status { tone: Tone::Ok, line: line.into() }),
            notes: Vec::new(),
        },
        blocks: Vec::new(),
        rows: Vec::new(),
        buttons: Buttons { leading: Vec::new(), primary: Some("Done"), ..Buttons::default() },
    })
}

/// The sample screens the scenes draw.
#[cfg(feature = "shots")]
pub mod sample {
    use super::*;

    pub fn backend_rows() -> Vec<Row> {
        BACKENDS.iter().map(|&(label, detail)| row(label, detail, false)).collect()
    }

    pub fn picker_panel() -> Panel {
        picker(backend_rows(), 0, None, None)
    }

    pub fn agent_request_panel() -> Panel {
        picker(backend_rows(), 0, Some("The agent asked to search the web, and no backend is set up."), None)
    }

    pub fn approve_panel() -> Panel {
        approve(None)
    }

    pub fn done_panel() -> Panel {
        done("Web search uses Parallel (no key), approved 2026-11-28.", None)
    }
}
