//! Windows on different profiles: each draws its own profile's theme and zoom, Settings is one window per profile and
//! writes that profile's `config.toml`, and the app's keys and menus are those of the window the user is in.
use super::model::Msg;
use super::{Open, Settings};
use crate::e2e::{App, Env, text_reply};
use crate::{keys, menus};
use gpui::{TestAppContext, WindowHandle};
use mu_common::paths::Home;
use std::sync::Arc;

fn env() -> Env {
    Env::new("[permissions]\nmode = \"ask\"\n", Arc::new(|_| text_reply("hello")))
}

fn write(home: &Home, text: &str) {
    crate::guard::background(|| std::fs::write(home.config_path(), text)).expect("config.toml");
}

fn config_of(home: &Home) -> String {
    crate::guard::background(|| std::fs::read_to_string(home.config_path())).expect("config.toml")
}

/// Brings `app`'s window to the front, as the user does by clicking it.
fn bring_forward(app: &mut App) {
    app.vcx.update(|window, _| window.activate_window());
    app.wait_for("the window to come forward", |app| app.vcx.update(|window, _| window.is_window_active()));
}

/// The rem size a frame of `app`'s window is laid out with.
fn rem(app: &mut App) -> f32 {
    app.vcx.update(|window, cx| {
        window.draw(cx).clear(cx);
        f32::from(window.rem_size())
    })
}

fn tabs(app: &mut App) -> usize {
    app.shell.read_with(&app.vcx, |s, _| s.tab_count())
}

/// The open Settings windows, with the profile each edits, in the order of their profiles' folders.
fn settings_windows(app: &mut App) -> Vec<(Option<String>, WindowHandle<Settings>)> {
    app.vcx.update(|_, cx| {
        let open: Vec<_> = cx.default_global::<Open>().0.values().copied().collect();
        let mut out: Vec<_> = open
            .into_iter()
            .map(|h| (h.update(cx, |s, _, _| s.home.profile().map(str::to_string)).expect("an open window"), h))
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    })
}

fn settings_of(app: &mut App, profile: Option<&str>) -> Option<WindowHandle<Settings>> {
    settings_windows(app).into_iter().find(|(p, _)| p.as_deref() == profile).map(|(_, h)| h)
}

const SETTINGS_KEY: &str = "ctrl-shift-,";

#[test]
fn a_profiles_settings_window_says_which_profile_it_edits() {
    assert_eq!(crate::windows::settings_title(&Home::from_env().with_profile(None)), "Settings");
    let work = Home::from_env().with_profile(Some("work".into()));
    assert_eq!(crate::windows::settings_title(&work), "Settings — work");
}

/// Two windows on two profiles draw each its own profile's theme and zoom.
#[gpui::test]
fn each_window_draws_its_profiles_theme_and_zoom(cx: &mut TestAppContext) {
    let env = env();
    let other = env.profile("other");
    write(&other, "[theme]\nsource = \"catppuccin\"\n[gui]\nzoom = 150\n");
    let mut a = App::launch(cx);
    let mut b = a.open_window(cx, Some("other"));
    let seen = |app: &mut App| app.shell.read_with(&app.vcx, |s, _| (s.theme_name(), s.zoom_percent()));
    assert_eq!(seen(&mut a), ("noir", 100));
    assert_eq!(seen(&mut b), ("catppuccin", 150));
    assert_eq!(rem(&mut a), 16.0, "100% draws a point as a pixel");
    assert_eq!(rem(&mut b), 24.0, "150% draws it as one and a half");
    assert_eq!(rem(&mut a), 16.0, "the other window's draw left this one alone");
}

/// A zoom key zooms the windows of its profile and writes that profile's config; another profile's windows stay.
#[gpui::test]
fn a_zoom_key_zooms_the_windows_of_its_profile_only(cx: &mut TestAppContext) {
    let env = env();
    let other = env.profile("other");
    write(&other, "[gui]\nzoom = 150\n");
    let mut a = App::launch(cx);
    let a2 = a.open_window(cx, None);
    let mut b = a.open_window(cx, Some("other"));
    bring_forward(&mut a);
    a.press("ctrl-shift-=");
    a.wait_for("both windows of the profile to zoom and the config to be written", |a| {
        let zoomed = |app: &App| app.shell.read_with(&app.vcx, |s, _| s.zoom_percent()) == 110;
        zoomed(a) && zoomed(&a2) && config_of(&env.home()).contains("zoom = 110")
    });
    assert!((rem(&mut a) - 17.6).abs() < 1e-3);
    assert_eq!(b.shell.read_with(&b.vcx, |s, _| s.zoom_percent()), 150);
    assert_eq!(rem(&mut b), 24.0);
    assert!(!config_of(&other).contains("110"), "the other profile's config is not written");
}

/// Settings is a window for each profile: opening it from a window on another profile opens a second one, and from
/// a profile that has one it brings that one forward.
#[gpui::test]
fn each_profile_has_one_settings_window_that_opening_again_brings_forward(cx: &mut TestAppContext) {
    let env = env();
    env.profile("other");
    let mut a = App::launch(cx);
    let mut b = a.open_window(cx, Some("other"));
    bring_forward(&mut a);
    a.press(SETTINGS_KEY);
    a.wait_for("the default profile's Settings", |a| settings_windows(a).len() == 1);
    bring_forward(&mut b);
    b.press(SETTINGS_KEY);
    b.wait_for("a second Settings window", |b| settings_windows(b).len() == 2);
    let profiles: Vec<_> = settings_windows(&mut a).into_iter().map(|(p, _)| p).collect();
    assert_eq!(profiles, [None, Some("other".to_string())]);

    let first = settings_of(&mut a, None).expect("the default profile's window");
    bring_forward(&mut a);
    a.press(SETTINGS_KEY);
    a.wait_for("the default profile's Settings to come forward", |a| {
        first.update(&mut a.vcx, |_, window, _| window.is_window_active()).expect("the window")
    });
    assert_eq!(settings_windows(&mut a).len(), 2, "a profile's window is not opened twice");
}

/// A Settings edit applies to every window on that profile and to none on another, and writes that profile's config.
#[gpui::test]
fn a_settings_edit_applies_to_its_profiles_windows_only(cx: &mut TestAppContext) {
    let env = env();
    let other = env.profile("other");
    write(&other, "[theme]\nsource = \"catppuccin\"\n");
    let mut a = App::launch(cx);
    let a2 = a.open_window(cx, None);
    let b = a.open_window(cx, Some("other"));
    bring_forward(&mut a);
    a.press(SETTINGS_KEY);
    a.wait_for("the default profile's Settings", |a| settings_of(a, None).is_some());
    let settings = settings_of(&mut a, None).expect("the window");
    settings
        .update(&mut a.vcx, |s, window, cx| s.on_msg(Msg::Theme("tokyo-night"), window, cx))
        .expect("the window takes the edit");
    let theme = |app: &App| app.shell.read_with(&app.vcx, |s, _| s.theme_name());
    a.wait_for("both windows of the profile to take the theme", |a| {
        theme(a) == "tokyo-night" && theme(&a2) == "tokyo-night"
    });
    assert_eq!(theme(&b), "catppuccin", "the other profile's window is not touched");
    assert!(config_of(&env.home()).contains("tokyo-night"), "{}", config_of(&env.home()));
    assert!(!config_of(&other).contains("tokyo-night"), "{}", config_of(&other));
}

#[gpui::test]
fn changing_fit_to_new_tab_places_the_next_new_session_in_its_own_tab(cx: &mut TestAppContext) {
    use super::model::Choice;
    use crate::views::settings::Pane;

    let env = env();
    let home = env.home();
    write(&home, "[gui]\nopen_session = \"fit\"\nmin_tile_width = 200\n");
    let mut app = App::launch(cx);
    let sessions = |app: &App| app.shell.read_with(&app.vcx, |s, _| s.session_views().len());
    app.press("ctrl-x enter");
    assert_eq!((tabs(&mut app), sessions(&app)), (1, 2), "Fit makes room beside the first draft");
    app.press("ctrl-x 0");
    assert_eq!((tabs(&mut app), sessions(&app)), (1, 1), "leave only the untouched initial draft");

    app.press(SETTINGS_KEY);
    app.wait_for("the Settings window", |app| settings_of(app, None).is_some());
    let settings = settings_of(&mut app, None).expect("the Settings window");
    let mut prefs = gpui::VisualTestContext::from_window(settings.into(), cx);
    prefs.simulate_keystrokes("ctrl-tab ctrl-tab ctrl-tab ctrl-tab ctrl-tab");
    let row = settings
        .update(&mut prefs, |s, _, _| {
            assert_eq!(s.pane, Pane::Appearance);
            assert_eq!(s.prefs.word(Choice::OpenSession), "fit");
            s.pane_actions().iter().position(|msg| *msg == Msg::Cycle(Choice::OpenSession)).expect("Open a session")
        })
        .expect("Settings is open");
    prefs.simulate_keystrokes(&"down ".repeat(row));
    for word in ["replace", "split", "tab"] {
        prefs.simulate_keystrokes("enter");
        app.wait_for("Settings to apply the selected placement", |_| {
            settings.update(&mut prefs, |s, _, _| s.prefs.word(Choice::OpenSession) == word).unwrap()
        });
    }
    assert!(config_of(&home).contains("open_session = \"tab\""));
    prefs.simulate_keystrokes("escape");
    bring_forward(&mut app);

    app.press("ctrl-x enter");
    assert_eq!((tabs(&mut app), sessions(&app)), (2, 2), "New tab does not split or replace the current draft");
    let draft = app.newest_session();
    assert!(draft.read_with(&app.vcx, |v, _| v.is_draft()));
    assert!(env.agents().is_empty(), "creating drafts does not start agents");
    app.type_text("hello from the new tab");
    app.press("enter");
    app.wait_for("the new tab's agent to reply", |app| {
        draft.read_with(&app.vcx, |v, _| v.transcript_text().lines().any(|line| line == "hello"))
    });
}

#[gpui::test]
fn an_explicit_directional_split_stays_in_the_tab_with_new_tab_placement(cx: &mut TestAppContext) {
    let env = env();
    write(&env.home(), "[gui]\nopen_session = \"tab\"\n");
    let mut app = App::launch(cx);
    app.press("ctrl-x 3");
    let sessions = app.shell.read_with(&app.vcx, |s, _| s.session_views().len());
    assert_eq!((tabs(&mut app), sessions), (1, 2), "Split Right makes a draft in the same tab");
    assert!(env.agents().is_empty());
}

/// The app's keys are those of the window the user is in: another profile's `[keys]` bind and unbind as its window
/// comes forward and goes back.
#[gpui::test]
fn the_keys_follow_the_window_the_user_is_in(cx: &mut TestAppContext) {
    let env = env();
    let other = env.profile("other");
    write(&other, "[keys.window]\nnew_tab = \"ctrl+alt+q\"\n");
    let mut a = App::launch(cx);
    let mut b = a.open_window(cx, Some("other"));
    bring_forward(&mut a);
    a.press("ctrl-alt-q");
    a.wait_for("a settled window", |_| true);
    assert_eq!(tabs(&mut a), 1, "the default profile does not bind that key");
    a.press("cmd-t");
    a.wait_for("a new tab", |a| tabs(a) == 2);

    bring_forward(&mut b);
    b.press("cmd-t");
    b.wait_for("a settled window", |_| true);
    assert_eq!(tabs(&mut b), 1, "the other profile unbinds the default key");
    b.press("ctrl-alt-q");
    b.wait_for("a new tab", |b| tabs(b) == 2);

    bring_forward(&mut a);
    a.press("ctrl-alt-q");
    a.wait_for("a settled window", |_| true);
    assert_eq!(tabs(&mut a), 2, "the default profile's window is bound as it was");
    a.press("cmd-t");
    a.wait_for("a new tab", |a| tabs(a) == 3);
}

/// Keys are bound again only when a window's differ from the ones in effect.
#[gpui::test]
fn the_same_keys_are_not_bound_again(cx: &mut TestAppContext) {
    let env = env();
    let other = env.profile("other");
    write(&other, "[keys.window]\nnew_tab = \"ctrl+alt+q\"\n");
    let mut a = App::launch(cx);
    let mut b = a.open_window(cx, Some("other"));
    let a2 = a.open_window(cx, None);
    let (ka, kb, ka2) = (
        a.shell.read_with(&a.vcx, |s, _| s.keymap()),
        b.shell.read_with(&b.vcx, |s, _| s.keymap()),
        a2.shell.read_with(&a2.vcx, |s, _| s.keymap()),
    );
    bring_forward(&mut a);
    a.vcx.update(|_, cx| {
        assert!(!keys::follow(cx, &ka), "the keys in effect are the window's");
        assert!(!keys::follow(cx, &ka2), "two windows on a profile have the same keys");
        assert!(keys::follow(cx, &kb), "another profile's keys differ");
        assert!(!keys::follow(cx, &kb));
        assert!(keys::follow(cx, &ka), "and back");
    });
    bring_forward(&mut b);
    b.vcx.update(|_, cx| assert!(!keys::follow(cx, &kb), "a window coming forward binds its keys"));
}

/// The menu bar's check marks are those of the window the user is in.
#[gpui::test]
fn the_menu_bar_shows_the_window_the_user_is_in(cx: &mut TestAppContext) {
    let env = env();
    env.profile("other");
    let mut a = App::launch(cx);
    let mut b = a.open_window(cx, Some("other"));
    let shown = |app: &mut App| app.vcx.update(|_, cx| menus::shown(cx)).expect("the menus are set");
    bring_forward(&mut a);
    a.wait_for("a settled window", |_| true);
    let here = shown(&mut a);
    bring_forward(&mut b);
    b.press("ctrl-shift-b");
    b.wait_for("the sidebar's mark to change", |b| shown(b) != here);
    bring_forward(&mut a);
    a.wait_for("the first window's marks", |a| shown(a) == here);
}
