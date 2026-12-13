//! `/roles` (the roles editor) and `/modelset` over a fake host.
use super::tests::{answer, calls, driver, only_call};
use super::*;
use crate::views::setup::{Control, Panel};
use mu_base::roles::{self, RoleView};
use mu_front::host::models::{
    EDIT_CUSTOM_ROLE, EDIT_CUSTOM_ROLE_WITH_FAILOVER, EDIT_ROLE_WITH_FAILOVER, MODEL_ROWS, NEW_SET, REFRESH_SOURCE,
    REFRESH_SOURCES, ROLE_TABLE, RoleTable, SET_TABLE, SWITCH_SET,
};
use serde_json::json;
use std::path::Path;

fn view(name: &str, value: Option<&str>, custom: bool) -> RoleView {
    let mut r = roles::unsaved(name);
    r.value = value.map(Into::into);
    r.custom = custom;
    r.purpose = "a purpose".into();
    r
}

fn table(roles: Vec<RoleView>) -> Value {
    serde_json::to_value(RoleTable {
        set: "main".into(),
        path: "/m/models.toml".into(),
        roles,
        failover: Default::default(),
        wait_threshold: String::new(),
    })
    .unwrap()
}

fn open(s: &mut Setup, roles: Vec<RoleView>) {
    let acts = s.start(Start::Models, Some("laptop".into()), Path::new("/w"));
    assert_eq!(only_call(&acts).1, ROLE_TABLE);
    assert!(answer(s, &acts, table(roles)).is_empty());
}

fn list(s: &Setup) -> Vec<(String, String)> {
    match s.panel() {
        Some(Panel::List(l)) => l.rows.iter().map(|r| (r.label.clone(), r.detail.clone())).collect(),
        other => panic!("not a list: {other:?}"),
    }
}

fn form(s: &Setup) -> crate::views::setup::Form {
    match s.panel() {
        Some(Panel::Form(f)) => f,
        other => panic!("not a form: {other:?}"),
    }
}

/// The text of the form's row labelled `label`.
fn control(s: &Setup, label: &str) -> Control {
    let f = form(s);
    f.groups
        .iter()
        .flat_map(|g| g.rows.iter())
        .find(|r| r.label == label)
        .unwrap_or_else(|| panic!("{label}"))
        .control
        .clone()
}

fn shown(c: Control) -> String {
    match c {
        Control::Popup(t) | Control::Value { text: t, .. } => t,
        Control::Switch(on) => on.to_string(),
    }
}

fn say(acts: &[Act], text: &str) -> bool {
    acts.iter().any(|a| matches!(a, Act::Say(t) if t.contains(text)))
}

fn model_rows() -> Value {
    json!({
        "roles": [],
        "rows": [
            {"id": "anthropic/opus", "kind": {"Direct": {"provider": "anthropic", "key": "Saved"}}},
            {"id": "gw/x", "kind": {"Gateway": {"native": null, "context_length": 128000}}},
        ],
        "error": null,
    })
}

#[test]
fn the_roles_list_names_the_set_and_the_file_and_ends_with_new_role() {
    let mut s = driver();
    open(&mut s, vec![view("default", Some("anthropic/opus:high"), false), view("task", None, false)]);
    let rows = list(&s);
    assert_eq!(rows[0].0, "@default");
    assert!(rows[0].1.starts_with("anthropic/opus:high"), "{rows:?}");
    assert_eq!(rows.last().unwrap().0, "Failover settings…");
    let Some(Panel::List(l)) = s.panel() else { panic!() };
    assert_eq!(l.common.notes, ["Saved configuration · set main", "/m/models.toml"]);
    assert_eq!(l.common.host.as_deref(), Some("laptop"));
}

#[test]
fn a_roles_form_has_its_model_and_thinking_and_clear_when_assigned() {
    let mut s = driver();
    open(&mut s, vec![view("default", Some("anthropic/opus:high"), false)]);
    s.choose(Some(0));
    let f = form(&s);
    assert_eq!(f.common.title, "Edit @default");
    assert_eq!(shown(control(&s, "Model")), "anthropic/opus");
    assert_eq!(shown(control(&s, "Thinking")), "high");
    assert!(matches!(control(&s, "Clear assignment"), Control::Value { chevron: false, .. }));
    assert_eq!(f.stops(), 6, "model, thinking, failover, clear, Cancel, Save");
}

#[test]
fn choosing_a_model_keeps_the_thinking_suffix_and_save_writes_it() {
    let mut s = driver();
    open(&mut s, vec![view("default", Some("anthropic/opus:high"), false)]);
    s.choose(Some(0));
    let acts = s.choose(Some(0));
    assert_eq!(only_call(&acts).1, MODEL_ROWS);
    let refresh = answer(&mut s, &acts, model_rows());
    assert_eq!(only_call(&refresh).1, REFRESH_SOURCES);
    let rows = list(&s);
    assert_eq!(rows[0], ("anthropic/opus".to_string(), "key".to_string()));
    assert_eq!(rows[1], ("gw/x".to_string(), "128k ctx".to_string()));
    let Some(Panel::List(l)) = s.panel() else { panic!() };
    assert!(l.rows[0].check && l.selected == 0, "the current model is ticked and highlighted");
    s.choose(Some(1));
    assert_eq!(shown(control(&s, "Model")), "gw/x");
    assert_eq!(shown(control(&s, "Thinking")), "high");

    let save = form(&s).stops() - 1;
    let acts = s.choose(Some(save));
    let (_, name, args) = only_call(&acts);
    assert_eq!(name, EDIT_ROLE_WITH_FAILOVER);
    assert_eq!(args, json!({"set": "main", "role": "default", "model": "gw/x:high", "chain": []}));
    let acts = answer(&mut s, &acts, Value::Null);
    assert_eq!(only_call(&acts).1, ROLE_TABLE, "the table is read again after a write");
    let acts = answer(&mut s, &acts, table(vec![view("default", Some("gw/x:high"), false)]));
    assert!(say(&acts, "saved @default in set main") && acts.iter().any(|a| matches!(a, Act::RefreshCommands)));
    assert!(matches!(s.panel(), Some(Panel::List(_))), "back on the roles");
}

#[test]
fn model_picker_refreshes_sources_and_adds_discovered_runtime_models() {
    let mut s = driver();
    open(&mut s, vec![view("default", Some("anthropic/opus"), false)]);
    s.choose(Some(0));
    let acts = s.choose(Some(0));
    let refresh = answer(&mut s, &acts, model_rows());
    assert_eq!(only_call(&refresh).1, REFRESH_SOURCES);

    let sources = answer(&mut s, &refresh, json!(["antigravity"]));
    assert_eq!(only_call(&sources).1, REFRESH_SOURCE);
    assert_eq!(only_call(&sources).2, json!("antigravity"));

    let reload = answer(&mut s, &sources, Value::Null);
    assert_eq!(only_call(&reload).1, MODEL_ROWS);

    let updated = serde_json::to_value(mu_front::host::models::ModelRows {
        roles: Vec::new(),
        rows: vec![
            mu_front::host::models::ModelRow {
                id: "anthropic/opus".into(),
                kind: mu_front::host::models::ModelKind::Direct {
                    provider: "anthropic".into(),
                    key: Some(mu_base::custom::KeyState::Saved),
                },
            },
            mu_front::host::models::ModelRow {
                id: "antigravity/gemini-4".into(),
                kind: mu_front::host::models::ModelKind::Runtime {
                    runtime: "Antigravity".into(),
                    detail: "Gemini 4".into(),
                },
            },
        ],
        error: None,
    })
    .unwrap();
    assert!(answer(&mut s, &reload, updated).is_empty());
    let rows = list(&s);
    assert!(rows.iter().any(|(id, detail)| id == "antigravity/gemini-4" && detail == "Antigravity · Gemini 4"));
}

#[test]
fn thinking_needs_a_model_first_and_then_sets_the_level() {
    let mut s = driver();
    open(&mut s, vec![view("scout", None, false)]);
    s.choose(Some(0));
    assert!(s.choose(Some(1)).is_empty());
    let Some(Panel::Form(f)) = s.panel() else { panic!("still the form") };
    assert_eq!(f.common.status.as_ref().map(|s| s.line.as_str()), Some("Choose a model first"));

    let acts = s.choose(Some(0));
    answer(&mut s, &acts, model_rows());
    s.choose(Some(0));
    s.choose(Some(1));
    let names: Vec<String> = list(&s).into_iter().map(|r| r.0).collect();
    assert_eq!(names, ["No override", "off", "low", "medium", "high", "xhigh", "max"]);
    s.choose(Some(3));
    assert_eq!(shown(control(&s, "Thinking")), "medium");
    assert_eq!(shown(control(&s, "Model")), "anthropic/opus");
}

#[test]
fn clearing_an_assignment_saves_a_null_model_and_says_cleared() {
    let mut s = driver();
    open(&mut s, vec![view("task", Some("a/b"), false)]);
    s.choose(Some(0));
    s.choose(Some(3));
    let save = form(&s).stops() - 1;
    let acts = s.choose(Some(save));
    let (_, name, args) = only_call(&acts);
    assert_eq!((name, args["model"].clone()), (EDIT_ROLE_WITH_FAILOVER, Value::Null));
    let acts = answer(&mut s, &acts, Value::Null);
    let acts = answer(&mut s, &acts, table(vec![view("task", None, false)]));
    assert!(say(&acts, "cleared @task in set main"));
}

#[test]
fn an_unchanged_role_is_not_written_and_cancel_discards_the_draft() {
    let mut s = driver();
    open(&mut s, vec![view("task", Some("a/b"), false)]);
    s.choose(Some(0));
    let n = form(&s).stops();
    assert!(s.choose(Some(n - 1)).is_empty(), "Save with nothing changed writes nothing");
    assert!(matches!(s.panel(), Some(Panel::List(_))));
    s.choose(Some(0));
    s.choose(Some(3));
    assert!(s.cancel().is_empty(), "Esc leaves the form");
    s.choose(Some(0));
    assert_eq!(shown(control(&s, "Model")), "a/b", "the draft was dropped");
}

#[test]
fn a_custom_role_edits_its_fallbacks_description_and_delegation_and_saves_them_together() {
    let mut s = driver();
    open(&mut s, vec![view("default", Some("a/b"), false), view("review", Some("c/d"), true)]);
    s.choose(Some(1));
    assert_eq!(shown(control(&s, "Fallbacks")), "None · nothing is tried before @task's chain");
    // Fallbacks: add @default, back.
    s.choose(Some(3));
    let names: Vec<String> = list(&s).into_iter().map(|r| r.0).collect();
    assert_eq!(names, ["@default", "Done"]);
    s.choose(Some(0));
    assert!(list(&s)[0].1.starts_with("Fallback 1"));
    s.choose(Some(1));
    assert_eq!(shown(control(&s, "Fallbacks")), "@default");
    // Delegate toggles in place.
    s.choose(Some(5));
    assert_eq!(shown(control(&s, "Delegate")), "true");
    // Description is a field.
    s.choose(Some(4));
    let Some(Panel::Field(f)) = s.panel() else { panic!("a field") };
    assert_eq!((f.label.as_str(), f.common.title.as_str()), ("Description", "Describe @review"));
    for c in "Reviews a diff".chars() {
        s.type_text(Some(&c.to_string()));
    }
    s.choose(None);
    assert_eq!(shown(control(&s, "Description")), "Reviews a diff");

    let save = form(&s).stops() - 1;
    let acts = s.choose(Some(save));
    let (_, name, args) = only_call(&acts);
    assert_eq!(name, EDIT_CUSTOM_ROLE_WITH_FAILOVER);
    assert_eq!(args["meta"], json!({"description": "Reviews a diff", "fallback": ["default"], "delegate": true}),);
}

#[test]
fn esc_in_the_description_field_goes_back_to_the_form_unchanged() {
    let mut s = driver();
    open(&mut s, vec![view("review", Some("c/d"), true)]);
    s.choose(Some(0));
    s.choose(Some(4));
    s.type_text(Some("x"));
    s.cancel();
    assert_eq!(shown(control(&s, "Description")), "None");
}

#[test]
fn deleting_a_custom_role_asks_the_alert_and_writes_an_empty_role_when_confirmed() {
    let mut s = driver();
    let mut r = view("review", Some("c/d"), true);
    r.other_sets = vec!["cheap".into()];
    open(&mut s, vec![r]);
    s.choose(Some(0));
    let delete = form(&s).stops() - 3;
    let acts = s.choose(Some(delete));
    let [Act::Confirm { title, detail, ok: "Delete" }] = acts.as_slice() else { panic!("{acts:?}") };
    assert_eq!(title, "Delete @review?");
    assert!(detail.contains("It stays set in cheap"), "{detail}");
    assert!(matches!(s.panel(), Some(Panel::Form(_))), "the form stays behind the alert");
    assert!(s.confirmed(None).is_empty());
    assert!(matches!(s.panel(), Some(Panel::Form(_))));

    s.choose(Some(delete));
    let acts = s.confirmed(Some(Confirmed::yes()));
    let (_, name, args) = only_call(&acts);
    assert_eq!(name, EDIT_CUSTOM_ROLE);
    assert_eq!(args["model"], Value::Null);
    assert_eq!(args["meta"], json!({"description": null, "fallback": [], "delegate": false}));
    let acts = answer(&mut s, &acts, Value::Null);
    let acts = answer(&mut s, &acts, table(vec![]));
    assert!(say(&acts, "deleted @review from set main"));
}

#[test]
fn a_new_role_is_named_in_a_field_and_vanishes_if_the_edit_is_left() {
    let mut s = driver();
    open(&mut s, vec![view("default", Some("a/b"), false)]);
    s.choose(Some(1));
    let Some(Panel::Field(f)) = s.panel() else { panic!("a field") };
    assert_eq!(f.common.title, "New role");
    for c in "9bad".chars() {
        s.type_text(Some(&c.to_string()));
    }
    s.choose(None);
    let Some(Panel::List(l)) = s.panel() else { panic!("the roles again") };
    assert!(l.common.status.as_ref().is_some_and(|s| s.line.as_str().contains("a letter")), "{:?}", l.common.status);

    s.choose(Some(1));
    for c in "@writer".chars() {
        s.type_text(Some(&c.to_string()));
    }
    s.choose(None);
    assert_eq!(form(&s).common.title, "Edit @writer");
    assert!(shown(control(&s, "Model")).starts_with("Not assigned"));
    s.cancel();
    assert_eq!(list(&s).len(), 3, "only @default and the two actions remain");
}

#[test]
fn a_late_roles_table_is_dropped_once_the_panel_is_cancelled() {
    let mut s = driver();
    let acts = s.start(Start::Models, Some("laptop".into()), Path::new("/w"));
    let (tag, _, _) = only_call(&acts);
    s.cancel();
    assert!(s.reply(tag, Ok(table(vec![]))).is_empty());
    assert!(!s.open());
}

#[test]
fn a_late_model_listing_is_dropped_once_the_form_was_left() {
    let mut s = driver();
    open(&mut s, vec![view("default", Some("a/b"), false)]);
    s.choose(Some(0));
    let acts = s.choose(Some(0));
    let (tag, _, _) = only_call(&acts);
    s.cancel();
    s.cancel();
    assert!(s.reply(tag, Ok(model_rows())).is_empty());
    assert!(!s.open(), "{:?}", s.panel());
}

// ---------------------------------------------------------------------------------------------- the sets

fn sets(s: &mut Setup) {
    let acts = s.start(Start::ModelSets, Some("laptop".into()), Path::new("/w"));
    assert_eq!(only_call(&acts).1, SET_TABLE);
    let t = json!({"sets": [
        {"name": "main", "default": "a/b", "active": true},
        {"name": "cheap", "default": null, "active": false},
    ], "import_offer": false});
    assert!(answer(s, &acts, t).is_empty());
}

#[test]
fn the_sets_are_listed_with_the_active_one_ticked_then_new_set() {
    let mut s = driver();
    sets(&mut s);
    assert_eq!(
        list(&s),
        [
            ("main".to_string(), "Default: a/b · active".to_string()),
            ("cheap".to_string(), "Default: (none)".to_string()),
            ("New set…".to_string(), String::new()),
        ]
    );
    let Some(Panel::List(l)) = s.panel() else { panic!() };
    assert!(l.rows[0].check && !l.rows[1].check);
}

#[test]
fn a_set_row_switches_to_it_for_the_sessions_mode_and_sets_the_model() {
    let mut s = driver();
    s.mode_is(Some("plan".into()));
    sets(&mut s);
    let acts = s.choose(Some(1));
    let (_, name, args) = only_call(&acts);
    assert_eq!((name, args), (SWITCH_SET, json!(["cheap", "plan"])));
    let acts = answer(&mut s, &acts, json!({"mode_model": "@plan", "default": "a/b"}));
    assert!(matches!(acts.as_slice(), [Act::SetModel(m)] if m == "@plan"), "{acts:?}");

    sets(&mut s);
    let acts = s.choose(Some(1));
    let acts = answer(&mut s, &acts, json!({"mode_model": null, "default": "a/b"}));
    assert!(
        matches!(&acts[0], Act::SetModel(m) if m == "@default") && say(&acts, "Model set cheap: default model = a/b")
    );

    sets(&mut s);
    let acts = s.choose(Some(1));
    let acts = answer(&mut s, &acts, json!({"mode_model": null, "default": null}));
    assert!(say(&acts, "has no default model; this session keeps its model") && calls(&acts).is_empty());
}

#[test]
fn new_set_takes_a_name_and_esc_goes_back_to_the_list() {
    let mut s = driver();
    sets(&mut s);
    s.choose(Some(2));
    let Some(Panel::Field(f)) = s.panel() else { panic!("a field") };
    assert_eq!((f.label.as_str(), f.common.title.as_str()), ("Set name", "New model set"));
    let acts = s.cancel();
    assert_eq!(only_call(&acts).1, SET_TABLE, "the list is read again");

    let acts = answer(&mut s, &acts, json!({"sets": [], "import_offer": false}));
    assert!(acts.is_empty());
    s.choose(Some(0));
    for c in "lab".chars() {
        s.type_text(Some(&c.to_string()));
    }
    let acts = s.choose(None);
    let (_, name, args) = only_call(&acts);
    assert_eq!((name, args), (NEW_SET, json!("lab")));
    let acts = answer(&mut s, &acts, json!("main"));
    assert!(say(&acts, "model set lab created from main and active"), "{acts:?}");
}
