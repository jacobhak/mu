//! Startup offers: importing omp's or pi's setup, and trusting a project's MCP
//! servers. Each shows once per app start, per host that reports it.
use super::{Common, List, Panel, Row};

/// The import offer: what each tool has, the choice, and "Not now", which asks again at the next start.
pub fn import(blocks: Vec<Vec<String>>, rows: Vec<Row>, host: Option<String>) -> Panel {
    Panel::List(List {
        common: Common {
            title: "Import setup from omp or pi?".into(),
            host,
            status: None,
            notes: vec!["mu now keeps model roles in ~/.mu/models.toml.".into()],
        },
        rows,
        selected: 0,
        blocks,
        filter: String::new(),
        hints: vec![("↩", "Choose"), ("Esc", "Not now")],
    })
}

/// The offer to trust the directories that context files import from: each file and its refused import. Trusting
/// allows every file under the listed directories, for any context file.
pub fn context_trust(blocks: Vec<Vec<String>>, rows: Vec<Row>, host: Option<String>) -> Panel {
    Panel::List(List {
        common: Common {
            title: "Allow imports from outside the project?".into(),
            host,
            status: None,
            notes: vec!["Trusting a directory allows every file under it, for any context file.".into()],
        },
        rows,
        selected: 0,
        blocks,
        filter: String::new(),
        hints: vec![("↩", "Choose"), ("Esc", "Not now")],
    })
}

/// The trust offer: each project file and its servers as written. "Not now" leaves them off.
pub fn trust(blocks: Vec<Vec<String>>, rows: Vec<Row>, host: Option<String>) -> Panel {
    Panel::List(List {
        common: Common { title: "Trust this project's MCP servers?".into(), host, status: None, notes: Vec::new() },
        rows,
        selected: 0,
        blocks,
        filter: String::new(),
        hints: vec![("↩", "Choose"), ("Esc", "Not now")],
    })
}
