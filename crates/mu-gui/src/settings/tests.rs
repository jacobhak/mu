//! The Settings window's rows that open a setup flow: which flow each opens, and the notes when none can start.
use super::model::{Row, open_row};
use crate::setup::Start;
use std::cell::RefCell;

const ROWS: [(Row, Option<Start>); 16] = [
    (Row::ChatGpt, Some(Start::ChatGpt)),
    (Row::ApiKey, Some(Start::Login)),
    (Row::Custom, Some(Start::Login)),
    (Row::AddCustom, Some(Start::Login)),
    (Row::LogIn, Some(Start::Login)),
    (Row::LogOut, Some(Start::Logout)),
    (Row::Role, Some(Start::Models)),
    (Row::Sets, Some(Start::ModelSets)),
    (Row::ImportOmp, None),
    (Row::WebBackend, Some(Start::Web)),
    (Row::McpServer, Some(Start::Mcp)),
    (Row::McpAdd, Some(Start::McpAdd)),
    (Row::McpImport, Some(Start::McpImport)),
    (Row::McpTrust, None),
    (Row::MemoryFile, Some(Start::Memory)),
    (Row::MemoryHistory, Some(Start::Memory)),
];

#[test]
fn each_row_opens_its_flow_on_the_selected_host() {
    for (row, start) in ROWS {
        assert_eq!(row.start(), start, "{row:?}");
        let calls = RefCell::new(Vec::new());
        let r = open_row(
            |h, s| {
                calls.borrow_mut().push((h.to_string(), s));
                Ok(())
            },
            Some("far"),
            row,
        );
        match start {
            Some(s) => {
                assert_eq!(r, Ok(()), "{row:?}");
                assert_eq!(*calls.borrow(), vec![("far".to_string(), s)], "{row:?}");
            }
            None => {
                assert!(r.is_err() && calls.borrow().is_empty(), "{row:?} has no flow to start");
            }
        }
    }
}

#[test]
fn no_session_is_a_note_and_starts_nothing() {
    let r = open_row(|_, _| panic!("no host, no call"), None, Row::LogIn);
    assert_eq!(r, Err("Open a session first.".into()));
}

#[test]
fn the_shells_refusal_is_the_note() {
    let r = open_row(|h, _| Err(format!("Open a session on {h} first.")), Some("far"), Row::Role);
    assert_eq!(r, Err("Open a session on far first.".into()));
}
