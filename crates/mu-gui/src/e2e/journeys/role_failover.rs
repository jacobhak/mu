use super::*;
use mu_base::model_config::ModelConfig;

const PRIMARY: &str = "anthropic/claude-sonnet-5-5:high";
const FIRST: &str = "anthropic/backup-first";
const SECOND: &str = "anthropic/backup-second";
const ADDED: &str = "anthropic/backup-added";

fn models_home() -> Env {
    let env = env();
    let models = format!(
        r#"[sets.main]
default = "anthropic/claude-sonnet-5-5"
writer = "{PRIMARY}"

[roles.writer]
description = "Write docs"
fallback = ["default"]
delegate = true

[models."{ADDED}"]
context_window = 100000

[failover]
wait_threshold = "30s"

[failover.sets.main]
writer = ["{FIRST}", "{SECOND}"]
"#
    );
    std::fs::write(env.home.join("models.toml"), models).expect("models.toml fixture");
    env
}

fn saved_models(env: &Env) -> ModelConfig {
    let text = std::fs::read_to_string(env.home.join("models.toml")).expect("saved models.toml");
    toml::from_str(&text).expect("valid models.toml")
}

fn rows(app: &App) -> Vec<String> {
    app.shell.read_with(&app.vcx, |s, _| s.setup_rows())
}

fn open_roles(app: &mut App) {
    send(app, "/roles");
    app.wait_for("the roles list", |app| rows(app).iter().any(|r| r == "@writer"));
}

fn choose_row(app: &mut App, label: &str) {
    let rows = rows(app);
    let at = rows
        .iter()
        .position(|row| row.trim_end_matches('…') == label)
        .unwrap_or_else(|| panic!("{label:?} not in {rows:?}"));
    app.press(&format!("home {}enter", "down ".repeat(at)));
}

fn open_chain(app: &mut App) {
    choose_row(app, "@writer");
    app.wait_for("the role editor's third row", |app| app.bounds("setup-row-2").is_some());
    app.click("setup-row-2");
}

fn chain_rows(app: &App, models: &[&str]) -> Vec<String> {
    let rows = rows(app);
    let labels: Vec<_> = rows.iter().map(|r| r.trim_end_matches('…')).collect();
    assert_eq!(labels.len(), models.len() + 2, "{rows:?}");
    assert_eq!(labels.first(), Some(&"Add model"), "{rows:?}");
    assert_eq!(labels.last(), Some(&"Done"), "{rows:?}");
    for (row, model) in labels[1..labels.len() - 1].iter().zip(models) {
        assert!(row.ends_with(*model), "expected {model} in {row:?}");
    }
    rows
}

#[gpui::test]
fn a_roles_rate_limit_failover_chain_is_saved_in_the_edited_order(cx: &mut TestAppContext) {
    let env = models_home();
    let before = saved_models(&env);
    let mut app = App::launch(cx);
    open_roles(&mut app);
    open_chain(&mut app);
    chain_rows(&app, &[FIRST, SECOND]);

    choose_row(&mut app, "Add model");
    app.wait_for("the alternative model picker", |app| rows(app).iter().any(|r| r == ADDED));
    choose_row(&mut app, ADDED);
    let chain = chain_rows(&app, &[FIRST, SECOND, ADDED]);

    choose_row(&mut app, &chain[3]);
    assert_eq!(rows(&app), ["Move up", "Remove"]);
    choose_row(&mut app, "Move up");
    let chain = chain_rows(&app, &[FIRST, ADDED, SECOND]);

    choose_row(&mut app, &chain[1]);
    assert_eq!(rows(&app), ["Move down", "Remove"]);
    choose_row(&mut app, "Move down");
    let chain = chain_rows(&app, &[ADDED, FIRST, SECOND]);

    choose_row(&mut app, &chain[2]);
    assert_eq!(rows(&app), ["Move up", "Move down", "Remove"]);
    choose_row(&mut app, "Remove");
    chain_rows(&app, &[ADDED, SECOND]);
    choose_row(&mut app, "Done");
    app.wait_for("the role's Save button", |app| app.bounds("setup-primary").is_some());
    assert_eq!(saved_models(&env), before, "Done leaves the changes in the role draft");
    app.click("setup-primary");
    app.wait_for("the roles list after saving", |app| rows(app).iter().any(|r| r == "@writer"));

    let mut expected = before;
    expected.failover.sets.get_mut("main").unwrap().insert("writer".into(), vec![ADDED.into(), SECOND.into()]);
    assert_eq!(saved_models(&env), expected, "only the ordered failover chain changes");
    open_chain(&mut app);
    let chain = chain_rows(&app, &[ADDED, SECOND]);
    choose_row(&mut app, &chain[1]);
    choose_row(&mut app, "Remove");
    app.press("escape escape");
    open_chain(&mut app);
    chain_rows(&app, &[ADDED, SECOND]);
}

fn threshold_text(app: &App) -> Option<String> {
    app.shell.read_with(&app.vcx, |s, cx| s.setup_line_text(cx))
}

#[gpui::test]
fn failover_settings_save_the_global_wait_threshold_without_changing_roles(cx: &mut TestAppContext) {
    let env = models_home();
    let mut expected = saved_models(&env);
    let mut app = App::launch(cx);
    open_roles(&mut app);
    let roles = rows(&app);
    assert!(roles.len() >= 2, "{roles:?}");
    let tail: Vec<_> = roles[roles.len() - 2..].iter().map(|r| r.trim_end_matches('…')).collect();
    assert_eq!(tail, ["New role", "Failover settings"]);

    choose_row(&mut app, "Failover settings");
    app.wait_for("the threshold prompt prefilled with 30s", |app| threshold_text(app).as_deref() == Some("30s"));
    app.press("secondary-a");
    app.type_text("invalid");
    app.press("enter");
    assert_eq!(threshold_text(&app).as_deref(), Some("invalid"));
    assert_eq!(saved_models(&env), expected);
    app.press("secondary-a");
    app.type_text("2m");
    assert_eq!(threshold_text(&app).as_deref(), Some("2m"));
    app.press("enter");
    app.wait_for("the roles list after saving the threshold", |app| rows(app) == roles);

    expected.failover.wait_threshold = "2m".into();
    assert_eq!(saved_models(&env), expected, "only the global threshold changes");
    choose_row(&mut app, "Failover settings");
    app.wait_for("the threshold prompt showing the saved value", |app| threshold_text(app).as_deref() == Some("2m"));
}
