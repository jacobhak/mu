//! The offer to trust the directories context files import from, over a fake host.
use super::tests::{answer, driver, only_call};
use super::*;
use crate::views::setup::Panel;
use serde_json::json;

fn refused(importer: &str, path: &str, dir: &str) -> RefusedImport {
    RefusedImport { importer: importer.into(), path: path.into(), dir: dir.into() }
}

fn offered(s: &mut Setup) {
    s.show_offer(
        "laptop".into(),
        Offer::ContextTrust(vec![
            refused("/h/.omp/AGENTS.md", "/h/a/x.md", "/h/a"),
            refused("/p/AGENTS.md", "/h/b/y.md", "/h/b"),
            refused("/p/CLAUDE.md", "/h/a/z.md", "/h/a"),
        ]),
    );
}

#[test]
fn the_offer_lists_each_import_and_each_directory_once() {
    let mut s = driver();
    offered(&mut s);
    let Some(Panel::List(l)) = s.panel() else { panic!("not a list: {:?}", s.panel()) };
    assert_eq!(l.common.title, "Allow imports from outside the project?");
    assert_eq!(l.blocks.len(), 3);
    assert_eq!(l.blocks[0], ["/h/.omp/AGENTS.md".to_string(), "  @/h/a/x.md".to_string()]);
    assert_eq!(l.rows[0].label, "Trust");
    assert_eq!(l.rows[0].detail, "/h/a, /h/b");
    assert_eq!(l.rows[1].label, "Not now");
}

#[test]
fn trust_covers_every_listed_directory_and_reloads_the_context() {
    let mut s = driver();
    offered(&mut s);
    let acts = s.choose(Some(0));
    let (_, name, args) = only_call(&acts);
    assert_eq!((name, args), (CONTEXT_TRUST, json!(["/h/a", "/h/b"])));
    let done = answer(&mut s, &acts, json!({"dirs": ["/h/a", "/h/b"], "refused": []}));
    assert!(done.iter().any(|a| matches!(a, Act::Say(t) if t.contains("/h/a, /h/b"))), "{done:?}");
    assert!(done.iter().any(|a| matches!(a, Act::ReloadContext)), "{done:?}");
    assert!(done.iter().any(|a| matches!(a, Act::RefreshCommands)), "{done:?}");
}

#[test]
fn a_refused_grant_is_an_error_and_reloads_nothing() {
    let mut s = driver();
    offered(&mut s);
    let acts = s.choose(Some(0));
    let (tag, _, _) = only_call(&acts);
    let done = s.reply(tag, Err("/h: too broad to trust".into()));
    assert!(done.iter().any(|a| matches!(a, Act::Fail(t) if t.contains("too broad"))), "{done:?}");
    assert!(!done.iter().any(|a| matches!(a, Act::ReloadContext)), "{done:?}");
}

#[test]
fn not_now_calls_nothing() {
    let mut s = driver();
    offered(&mut s);
    assert!(s.choose(Some(1)).is_empty());
}
