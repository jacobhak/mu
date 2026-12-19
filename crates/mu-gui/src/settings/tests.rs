//! The Settings window's rows that open a setup flow: which flow each opens, and the notes when none can start.
use super::model::{Row, open_row};
use crate::setup::Start;
use std::cell::RefCell;

const ROWS: [(Row, Start); 17] = [
    (Row::ChatGpt, Start::ChatGpt),
    (Row::ApiKey, Start::Login),
    (Row::Custom, Start::Login),
    (Row::AddCustom, Start::Login),
    (Row::LogIn, Start::Login),
    (Row::Dependencies, Start::Dependencies),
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

/// The window opens at a size no smaller than its minimum, and both follow the profile's zoom.
#[test]
fn the_window_opens_no_smaller_than_its_minimum() {
    let at = |percent| {
        let min = super::min_size(percent);
        let (w, h) =
            (crate::zoom::px_at(percent, super::view::WIDTH), crate::zoom::px_at(percent, super::view::HEIGHT));
        assert!(min.width <= w && min.height <= h);
        w
    };
    assert_eq!(at(200), at(100) * 2.0, "the window opens twice as wide at 200%");
}

fn settings(cx: &mut gpui::TestAppContext) -> (gpui::Entity<super::Settings>, &mut gpui::VisualTestContext) {
    use std::rc::Rc;
    cx.update(gpui_component::init);
    let launch: super::Launch = Rc::new(|_, _, _, _| Ok(()));
    let apply: super::Apply = Rc::new(|_, _| {});
    cx.add_window_view(|_, cx| {
        let home = mu_common::paths::Home::from_env();
        super::Settings::new(
            super::Pane::Accounts,
            Vec::new(),
            launch,
            apply,
            mu_base::config::Configs::default(),
            home,
            cx,
        )
    })
}

/// The keyboard highlight is a row the pane has, after every pane change and whenever the rows shrink.
#[gpui::test]
fn the_highlight_stays_on_a_row_of_the_pane(cx: &mut gpui::TestAppContext) {
    use super::model::Msg;
    let (view, vcx) = settings(cx);
    for pane in super::Pane::ALL {
        view.update_in(vcx, |s, window, cx| {
            s.on_msg(Msg::Pane(pane), window, cx);
            if pane != super::Pane::Keys {
                assert!(s.pane_at < s.pane_actions().len(), "{pane:?}: the first row");
            }
            s.pane_at = usize::MAX / 2;
            s.clamp_pane_at();
            if pane != super::Pane::Keys {
                let rows = s.pane_actions().len();
                assert!(s.pane_at < rows.max(1), "{pane:?}: {} of {rows}", s.pane_at);
            }
        });
    }
}

/// A click on a Keys row selects it; recording needs a second click on the same row.
#[gpui::test]
fn a_click_on_a_keys_row_selects_it_and_a_second_one_records(cx: &mut gpui::TestAppContext) {
    use super::model::Msg;
    let (view, vcx) = settings(cx);
    view.update_in(vcx, |s, window, cx| {
        s.on_msg(Msg::Pane(super::Pane::Keys), window, cx);
        let row = s.keys.shown()[3];
        s.on_msg(Msg::Record(row), window, cx);
        assert_eq!(s.keys.selected(), Some(row));
        assert!(!s.keys.recording(), "one click only selects");
        s.on_msg(Msg::Record(row), window, cx);
        assert!(s.keys.recording(), "the second one on the same row records");
    });
}

/// A number typed and not saved is not dropped by a click elsewhere: the click says what to do.
#[gpui::test]
fn a_click_elsewhere_keeps_a_typed_number(cx: &mut gpui::TestAppContext) {
    use super::model::{Field, Msg};
    let (view, vcx) = settings(cx);
    view.update_in(vcx, |s, window, cx| {
        s.on_msg(Msg::Pane(super::Pane::Status), window, cx);
        s.on_msg(Msg::Begin(Field::WarnPercent), window, cx);
        s.on_msg(Msg::Begin(Field::WarnPercent), window, cx);
        assert!(s.editing.is_some(), "the same field again keeps its editor");
        s.editing.as_mut().unwrap().draft = "42".into();
        s.on_msg(Msg::Begin(Field::ErrPercent), window, cx);
        s.on_msg(Msg::Pane(super::Pane::Keys), window, cx);
        let e = s.editing.as_ref().expect("the editor is still open");
        assert_eq!((e.field, e.draft.as_str()), (Field::WarnPercent, "42"));
        assert_eq!(s.pane, super::Pane::Status);
        let note = s.note.as_ref().expect("and the click is answered");
        assert!(note.note.text.contains("Enter") && note.note.text.contains("Esc"), "{:?}", note.note);
    });
}

/// Cmd+W in the Settings window closes that window, and is not the app's Quit.
#[gpui::test]
fn close_closes_the_settings_window_and_not_the_app(cx: &mut gpui::TestAppContext) {
    use super::{Pane, Settings};
    use crate::keys::Run;
    use std::rc::Rc;
    cx.update(gpui_component::init);
    let reached_app = Rc::new(RefCell::new(0));
    let sink = reached_app.clone();
    cx.update(|cx| {
        cx.on_action(move |_: &Run, _: &mut gpui::App| *sink.borrow_mut() += 1);
    });
    let launch: super::Launch = Rc::new(|_, _, _, _| Ok(()));
    let apply: super::Apply = Rc::new(|_, _| {});
    let (view, vcx) = cx.add_window_view(|_, cx| {
        let home = mu_common::paths::Home::from_env();
        Settings::new(Pane::Accounts, Vec::new(), launch, apply, mu_base::config::Configs::default(), home, cx)
    });
    // `open_with` focuses the view as the window opens.
    vcx.update(|window, cx| window.focus(&view.read(cx).focus.clone(), cx));
    assert_eq!(vcx.windows().len(), 1);
    vcx.update(|window, cx| window.dispatch_action(Box::new(Run { ctx: "window", name: "close_tile" }), cx));
    vcx.run_until_parked();
    assert_eq!(*reached_app.borrow(), 0, "the app's listener is not reached");
    assert!(vcx.windows().is_empty(), "the window is closed");
}
