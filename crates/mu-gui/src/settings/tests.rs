//! The Settings window's rows that open a setup flow: which flow each opens, and the notes when none can start.
use super::model::{Row, open_row};
use crate::setup::Start;
use std::cell::RefCell;

const ROWS: [(Row, Start); 16] = [
    (Row::ChatGpt, Start::ChatGpt),
    (Row::ApiKey, Start::Login),
    (Row::Custom, Start::Login),
    (Row::AddCustom, Start::Login),
    (Row::LogIn, Start::Login),
    (Row::LogOut, Start::Logout),
    (Row::Role, Start::Models),
    (Row::Sets, Start::ModelSets),
    (Row::WebBackend, Start::Web),
    (Row::McpServer, Start::Mcp),
    (Row::McpAdd, Start::McpAdd),
    (Row::McpImport, Start::McpImport),
    (Row::MemoryFile, Start::Memory),
    (Row::MemoryHistory, Start::Memory),
    (Row::ImportOffer, Start::ImportOffer),
    (Row::TrustOffer, Start::TrustOffer),
];

#[test]
fn each_row_opens_its_flow_on_the_selected_host() {
    for (row, start) in ROWS {
        assert_eq!(row.start(), start, "{row:?}");
        let calls = RefCell::new(Vec::new());
        let r = open_row(
            |h, s, item| {
                assert_eq!(item, None);
                calls.borrow_mut().push((h.to_string(), s));
                Ok(())
            },
            Some("far"),
            row,
            None,
        );
        assert_eq!(r, Ok(()), "{row:?}");
        assert_eq!(*calls.borrow(), vec![("far".to_string(), start)], "{row:?}");
    }
}

#[test]
fn no_session_is_a_note_and_starts_nothing() {
    let r = open_row(|_, _, _| panic!("no host, no call"), None, Row::LogIn, None);
    assert_eq!(r, Err("Open a session first.".into()));
}

#[test]
fn the_shells_refusal_is_the_note() {
    let r = open_row(|h, _, _| Err(format!("Open a session on {h} first.")), Some("far"), Row::Role, None);
    assert_eq!(r, Err("Open a session on far first.".into()));
}

#[test]
fn an_items_row_passes_its_label_on() {
    let seen = RefCell::new(None);
    let r = open_row(
        |_, _, item| {
            *seen.borrow_mut() = item;
            Ok(())
        },
        Some("far"),
        Row::McpServer,
        Some("github".into()),
    );
    assert_eq!(r, Ok(()));
    assert_eq!(seen.into_inner().as_deref(), Some("github"));
}
