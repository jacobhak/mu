//! mu's desktop app: one process with any number of windows, each on a profile, and the tiles in them. A second
//! launch hands off to the running app (`handoff.rs`). The views draw mu-front's state.

// The tests start `mu` and helpers with an environment of their own, not the app's profile.
#![cfg_attr(test, allow(clippy::disallowed_methods))]

mod app;
mod assets;
mod binding;
mod bridge;
mod child;
mod cursor;
mod decorations;
#[cfg(test)]
mod e2e;
#[cfg(test)]
mod gates;
mod guard;
mod handoff;
mod history;
mod hosts;
mod hub;
mod io;
mod keys;
mod launch;
mod layouts;
mod lifecycle;
mod limits;
mod menus;
mod notify;
mod palette;
mod pane;
mod places;
mod pr_act;
mod pr_diff;
mod pr_panel;
mod quit;
#[cfg(test)]
mod reach;
#[cfg(feature = "shots")]
mod scenes;
mod session;
mod settings;
mod setup;
mod shell;
#[cfg(feature = "shots")]
mod shots;
mod theme;
mod tile_views;
mod tiling;
mod updates;
mod usage_panel;
mod ux;
mod views;
mod watch;
mod windows;
mod workspace;
mod zoom;

use gpui::App;

fn main() {
    // `--shots <dir> [filter]`: the scenes rendered headless. Without the feature it must not fall through to
    // opening a window.
    #[cfg(feature = "shots")]
    if let Some(i) = std::env::args().position(|a| a == "--shots") {
        let args: Vec<String> = std::env::args().skip(i + 1).collect();
        let Some(dir) = args.first() else {
            eprintln!("shots: --shots <dir> [filter]");
            std::process::exit(2);
        };
        if let Err(e) = shots::run(std::path::Path::new(dir), args.get(1).map_or("", String::as_str)) {
            eprintln!("shots: {e:#}");
            std::process::exit(1);
        }
        return;
    }
    #[cfg(not(feature = "shots"))]
    if std::env::args().any(|a| a == "--shots") {
        eprintln!("shots: build with `--features shots`");
        std::process::exit(2);
    }
    // Started from the Dock or a launcher, the app has the system's `PATH` and none of the variables the shell's
    // startup files set (`MU_PROFILE`, where `mu` and `agy` live): the agents it starts would inherit that.
    if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        match mu_common::login_env::load() {
            Some(vars) => {
                for (k, v) in vars {
                    // SAFETY: nothing else runs yet: no window, runtime or worker thread has started.
                    unsafe { std::env::set_var(k, v) };
                }
            }
            None => eprintln!(
                "mu-gui: the login shell gave no environment (failed or took over 5 s); keeping the launcher's"
            ),
        }
    }
    // `--profile <name>` / `--profile=<name>`: start under that profile.
    let mut home = mu_common::paths::Home::from_env();
    let chosen = parse_profile_arg(std::env::args().skip(1));
    let chosen_profile = chosen.is_some();
    if let Some(name) = chosen {
        match name {
            Ok(p) => home = home.with_profile(Some(p)),
            Err(why) => {
                eprintln!("mu-gui: {why}");
                std::process::exit(2);
            }
        }
    }
    // An app already running takes this launch: it opens or brings forward the window of the profile asked for (the
    // front one when none was) and this process ends. The environment is imported first, as `MU_HOME` and
    // `MU_PROFILE` may come from the shell's startup files, and they decide which app and which profile this is.
    let socket = home.gui_socket();
    let request = handoff::Request::open(chosen_profile.then(|| home.profile().map(str::to_string)).flatten());
    let launches = match handoff::start(&socket, &request, limits::HANDOFF_WAIT) {
        Ok(handoff::Start::Handed) => return,
        Ok(handoff::Start::Serving(bound)) => {
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            handoff::serve(bound, tx);
            Some(rx)
        }
        Ok(handoff::Start::Alone(why)) => {
            eprintln!(
                "mu-gui: a second launch will open another app, as {} cannot be listened on: {why}",
                socket.display()
            );
            None
        }
        Err(why) => {
            eprintln!("mu-gui: {why}");
            std::process::exit(1);
        }
    };
    // What the app reads from disk is read here, before the window exists: the UI thread reads nothing after.
    let launch = app::Launch::read(home, chosen_profile);
    let application = gpui_platform::application().with_assets(assets::Assets);
    // macOS: the Dock icon clicked while no window is open.
    application.on_reopen(app::reopen);
    application.run(move |cx: &mut App| {
        gpui_component::init(cx);
        theme::resolve_fonts(&cx.text_system().all_font_names());
        app::start(cx, launch);
        if let Some(launches) = launches {
            app::listen_for_launches(cx, socket, launches);
        }
    });
}

fn parse_profile_arg(mut args: impl Iterator<Item = String>) -> Option<Result<String, String>> {
    while let Some(arg) = args.next() {
        let value = if arg == "--profile" {
            match args.next() {
                Some(v) => v,
                None => return Some(Err("--profile requires a profile name".into())),
            }
        } else if let Some(v) = arg.strip_prefix("--profile=") {
            v.to_string()
        } else {
            continue;
        };
        if !mu_common::paths::valid_profile_name(&value) {
            return Some(Err(format!("invalid profile name: {value:?}")));
        }
        return Some(Ok(value));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_profile_arg_accepts_separate_and_equals_forms_and_rejects_invalid_names() {
        let parse = |args: &[&str]| parse_profile_arg(args.iter().map(|s| s.to_string()));
        assert_eq!(parse(&[]), None);
        assert_eq!(parse(&["--profile", "work"]), Some(Ok("work".into())));
        assert_eq!(parse(&["--profile=personal"]), Some(Ok("personal".into())));
        assert!(parse(&["--profile"]).unwrap().is_err());
        assert!(parse(&["--profile", "../bad"]).unwrap().is_err());
        assert!(parse(&["--profile="]).unwrap().is_err());
    }
}
